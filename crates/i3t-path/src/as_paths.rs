//! 到公网下一跳的 AS 信息。控制任务只在需要安排复测时读取快照，不执行 I/O。
//! 只比较同类证据。AS 重合无法定位丢包，也不能证明另一条路一定更好。

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use i3t_model::control::{AS_ROUTE_TTL_SECS, AS_SAMPLE_TTL_SECS, AsSegment, AsSource, MAX_AS_SEGMENTS, RelayAsLeg};
use i3t_model::local::live::{LocalBgp, TraceAs};
use i3t_proto::NodeId;

use crate::Origins;
use crate::routing::PathId;

const REFRESH: Duration = Duration::from_secs(15 * 60);
const EXPIRY: Duration = Duration::from_secs(AS_SAMPLE_TTL_SECS as u64);
const MAX_RECENT: usize = 4096;

/// 目标会按窗口整批替换。仅按全局 IP 游标轮询会让每一批都从最小 IP 重头开始。
/// 一轮主动探测可能长于证据的有效期，单独保留每个来源最近的尝试时间，不保留旧路径。
#[derive(Default)]
struct Rotation(Mutex<HashMap<IpAddr, Turn>>);

struct Turn {
    started: Instant,
    completed: bool,
}

impl Turn {
    /// 已完成的查询从刷新期结束时开始排队，取消的查询从上次尝试时开始排队。
    /// 每次取消都推进这个时间，不能反复排在已经等候的目标之前。
    fn due_since(&self) -> Instant {
        if self.completed { self.started + REFRESH } else { self.started }
    }
}

impl Rotation {
    /// 一旦开始查询就轮到下一个目标。窗口切换取消的查询没有结果，也应算作尝试。
    fn take_due(&self, ips: &[IpAddr], last: Option<IpAddr>, at: Instant, due: impl Fn(IpAddr) -> bool) -> Option<IpAddr> {
        let mut recent = self.0.lock().expect("AS rotation lock poisoned");
        let ip = ips
            .iter()
            .map(IpAddr::to_canonical)
            .filter(|ip| Origins::is_public(*ip) && due(*ip))
            .min_by_key(|&ip| (recent.get(&ip).map(Turn::due_since), last.is_some_and(|cursor| ip <= cursor), ip))?;
        if recent.len() == MAX_RECENT
            && !recent.contains_key(&ip)
            && let Some((&oldest, _)) = recent.iter().min_by_key(|&(&addr, turn)| (turn.started, addr))
        {
            recent.remove(&oldest);
        }
        recent.insert(ip, Turn { started: at, completed: false });
        Some(ip)
    }

    fn complete(&self, ip: IpAddr, at: Instant) -> bool {
        let mut recent = self.0.lock().expect("AS rotation lock poisoned");
        if let Some(turn) = recent.get_mut(&ip)
            && turn.started == at
            && !turn.completed
        {
            turn.completed = true;
            return true;
        }
        false
    }
}

/// 每种来源独立计时。查询失败也要限频，不能重置其他来源的年龄。
#[derive(Clone)]
struct Attempt<T> {
    at: Instant,
    result: Option<T>,
}

impl<T> Attempt<T> {
    fn fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < EXPIRY
    }

    fn get(&self, now: Instant) -> Option<(&T, u16)> {
        let age = now.checked_duration_since(self.at)?;
        if age >= EXPIRY {
            return None;
        }
        Some((self.result.as_ref()?, u16::try_from(age.as_secs()).ok()?))
    }
}

#[derive(Clone, Default)]
struct Sample {
    bgp: Option<Attempt<LocalBgp>>,
    // 换表后不能用旧映射证明绕开了某个 AS，也不因缓存延长旧表的生命周期。
    trace: Option<(Weak<Origins>, Attempt<TraceAs>)>,
}

impl Sample {
    fn bgp(&self, now: Instant) -> Option<(&LocalBgp, u16)> {
        self.bgp.as_ref()?.get(now)
    }

    fn trace(&self, table: Option<&Origins>, now: Instant) -> Option<(&TraceAs, u16)> {
        let (previous, sample) = self.trace.as_ref()?;
        std::ptr::eq(previous.as_ptr(), table?).then(|| sample.get(now))?
    }
}

/// 每个节点共用一份按下一跳 IP 索引的观测。没有后台采集时仍可使用本机导入的前缀表。
#[derive(Default)]
pub struct AsPaths {
    published: RwLock<Arc<Snapshot>>,
}

// 两个采集器共享同一代上联，换网时随快照一起替换。更换观测或接收中继段不会换代。
#[derive(Default)]
struct Uplink {
    bgp: Rotation,
    trace: Rotation,
}

/// 一次 AS 查询的目标、开始时间和网络代次。完成时交回原凭据，取消时直接丢弃。
pub struct AsQuery {
    ip: IpAddr,
    at: Instant,
    uplink: Arc<Uplink>,
}

impl AsQuery {
    /// 本次查询的公网地址。
    #[must_use]
    pub fn ip(&self) -> IpAddr {
        self.ip
    }

    fn publish(self, paths: &AsPaths, write: impl FnOnce(&mut Sample, Instant)) {
        let mut guard = paths.published.write().expect("AS paths lock poisoned");
        if !Arc::ptr_eq(&guard.uplink, &self.uplink) {
            return;
        }
        let now = self.at;
        let samples = &mut Arc::make_mut(&mut guard).samples;
        samples.retain(|_, s| s.bgp.as_ref().is_some_and(|b| b.fresh(now)) || s.trace.as_ref().is_some_and(|(_, t)| t.fresh(now)));
        write(samples.entry(self.ip).or_default(), now);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Snapshot {
    uplink: Arc<Uplink>,
    samples: HashMap<IpAddr, Sample>,
    remote: Option<Arc<Remote>>,
}

/// 每次收到的是一份完整的临时快照。请求与回答都只对下发时的 netmap 有效。
struct Remote {
    version: u64,
    at: Instant,
    targets: Vec<NodeId>,
    legs: HashMap<(NodeId, NodeId), RelayAsLeg>,
}

impl AsPaths {
    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.published.read().expect("AS paths lock poisoned"))
    }

    /// 较慢的采集器可以提前停止旧网络上的查询。提交结果时还会在写锁内复查。
    #[must_use]
    pub fn is_current(&self, query: &AsQuery) -> bool {
        Arc::ptr_eq(&self.snapshot().uplink, &query.uplink)
    }

    /// 只比较同一观察点连续看到的同族公网地址。端口变化、暂时失去观察点都不表示换了上联。
    pub(crate) fn observe_egress(&self, previous: Option<SocketAddr>, current: Option<SocketAddr>) {
        let (Some(previous), Some(current)) = (previous, current) else { return };
        let (a, b) = (previous.ip().to_canonical(), current.ip().to_canonical());
        if a != b && a.is_ipv4() == b.is_ipv4() && Origins::is_public(a) && Origins::is_public(b) {
            self.clear();
        }
    }

    /// 本机路由查询完成后即可发布，无需等待 ICMP。
    pub fn record_bgp(&self, query: AsQuery, result: Option<LocalBgp>) {
        if query.uplink.bgp.complete(query.ip, query.at) {
            query.publish(self, |s, at| s.bgp = Some(Attempt { at, result }));
        }
    }

    /// 只使用生成本次推断的前缀表。不会覆盖同时刷新的本机路由。
    pub fn record_trace(&self, query: AsQuery, table: &Arc<Origins>, result: Option<TraceAs>) {
        if query.uplink.trace.complete(query.ip, query.at) {
            query.publish(self, |s, at| s.trace = Some((Arc::downgrade(table), Attempt { at, result })));
        }
    }

    #[cfg(test)]
    pub(crate) fn record(&self, ip: IpAddr, at: Instant, table: Option<&Arc<Origins>>, bgp: Option<LocalBgp>, trace: Option<TraceAs>) {
        let query = AsQuery { ip: ip.to_canonical(), at, uplink: Arc::clone(&self.snapshot().uplink) };
        query.publish(self, |s, at| {
            s.bgp = Some(Attempt { at, result: bgp });
            if let Some(table) = table {
                s.trace = Some((Arc::downgrade(table), Attempt { at, result: trace }));
            }
        });
    }

    /// 替换控制连接收到的请求和回答。断开连接时传入空列表。
    pub fn replace_remote(&self, version: u64, mut targets: Vec<NodeId>, legs: Vec<RelayAsLeg>) {
        let mut routes = HashMap::new();
        let valid = targets.len() <= MAX_AS_SEGMENTS
            && legs.len() <= MAX_AS_SEGMENTS
            && legs.into_iter().all(|leg| {
                leg.relay != leg.path.to
                    && leg.path.valid()
                    && leg.report_age_secs < AS_ROUTE_TTL_SECS
                    && routes.insert((leg.relay, leg.path.to), leg).is_none()
            });
        targets.sort_unstable();
        targets.dedup();
        let remote = (valid && (!targets.is_empty() || !routes.is_empty()))
            .then(|| Arc::new(Remote { version, at: Instant::now(), targets, legs: routes }));
        let mut guard = self.published.write().expect("AS paths lock poisoned");
        Arc::make_mut(&mut guard).remote = remote;
    }

    /// 出口变化时同时撤销旧观测、轮转记录和在途查询。手动前缀表由调用方独立管理。
    pub fn clear(&self) {
        *self.published.write().expect("AS paths lock poisoned") = Arc::default();
    }

    /// 选取本机查询目标并登记尝试时间。若查询取消，只推进轮转，不发布观测。
    #[must_use]
    pub fn next_bgp(&self, ips: &[IpAddr], last: Option<IpAddr>, now: Instant) -> Option<AsQuery> {
        let snapshot = self.snapshot();
        let ip = snapshot.uplink.bgp.take_due(ips, last, now, |ip| {
            snapshot.samples.get(&ip).and_then(|s| s.bgp.as_ref()).is_none_or(|b| now.saturating_duration_since(b.at) >= REFRESH)
        })?;
        Some(AsQuery { ip, at: now, uplink: Arc::clone(&snapshot.uplink) })
    }

    /// 选取主动探测目标并登记尝试时间。已有明确 AS_PATH 就不发送 ICMP。
    /// 启用 FRR 时先等本轮查询结束，只有未命中才做主动探测。
    #[must_use]
    pub fn next_trace(&self, ips: &[IpAddr], last: Option<IpAddr>, table: &Origins, local: bool, now: Instant) -> Option<AsQuery> {
        let snapshot = self.snapshot();
        let ip = snapshot.uplink.trace.take_due(ips, last, now, |ip| {
            let sample = snapshot.samples.get(&ip);
            if local
                && sample.and_then(|s| s.bgp.as_ref()).is_none_or(|b| now.saturating_duration_since(b.at) >= REFRESH || b.result.is_some())
            {
                return false;
            }
            if let Some((previous, trace)) = sample.and_then(|s| s.trace.as_ref())
                && std::ptr::eq(previous.as_ptr(), table)
                && now.saturating_duration_since(trace.at) < REFRESH
            {
                return false;
            }
            table.from_bgp_tools() || table.lookup(ip).is_none_or(|origin| origin.as_path.is_empty())
        })?;
        Some(AsQuery { ip, at: now, uplink: Arc::clone(&snapshot.uplink) })
    }

    /// 本机诊断保留原始 AS_PATH 中的重复项、未抵达的 traceroute 和未知段。
    #[must_use]
    pub fn get(&self, ip: IpAddr, table: Option<&Arc<Origins>>) -> (Option<LocalBgp>, Option<TraceAs>) {
        self.snapshot().get(ip, table.map(Arc::as_ref), Instant::now())
    }
}

impl Snapshot {
    fn remote(&self, version: u64, now: Instant) -> Option<(&Remote, u16)> {
        let remote = self.remote.as_deref()?;
        let elapsed = u16::try_from(now.checked_duration_since(remote.at)?.as_secs()).ok()?;
        (remote.version == version && elapsed < AS_ROUTE_TTL_SECS).then_some((remote, elapsed))
    }

    pub(crate) fn targets(&self, version: u64, now: Instant) -> &[NodeId] {
        self.remote(version, now).map_or(&[], |(remote, _)| &remote.targets)
    }

    /// 会话地址由本机中继查得，绝不接受远端给出的探测地址。起源和残缺的观测都不外发。
    pub(crate) fn segment(&self, to: NodeId, ip: IpAddr, table: Option<&Origins>, now: Instant) -> Option<AsSegment> {
        let (path, age_secs) = self.observation(ip, table, now)?;
        let (kind, asns) = path.sequence()?;
        let segment = AsSegment { to, kind, asns, age_secs };
        segment.valid().then_some(segment)
    }

    pub(crate) fn evidence<'a>(
        &'a self,
        first: AsPath<'a>,
        path: PathId,
        me: NodeId,
        peer: NodeId,
        version: u64,
        now: Instant,
    ) -> Evidence<'a> {
        let whole = self.remote(version, now).and_then(|(remote, elapsed)| {
            if remote.legs.is_empty() {
                return None;
            }
            let (kind, asns) = first.sequence()?;
            let mut set: BTreeSet<u32> = asns.into_iter().collect();
            if let PathId::Relays(chain) = path {
                // 本节点自己充当入口时，first 已经是本机到对端的会话。对端本身是出口时没有额外末段。
                let chain = chain.as_slice();
                for (index, &relay) in chain.iter().enumerate() {
                    if relay == peer || relay == me {
                        break;
                    }
                    let to = chain.get(index + 1).copied().unwrap_or(peer);
                    let leg = remote.legs.get(&(relay, to))?;
                    if leg.path.kind != kind
                        || leg.report_age_secs + elapsed >= AS_ROUTE_TTL_SECS
                        || leg.path.age_secs + elapsed >= AS_SAMPLE_TTL_SECS
                    {
                        return None;
                    }
                    set.extend(leg.path.asns.iter().copied());
                }
            }
            Some(set)
        });
        Evidence { first, whole }
    }

    fn get(&self, ip: IpAddr, table: Option<&Origins>, now: Instant) -> (Option<LocalBgp>, Option<TraceAs>) {
        let Some(sample) = self.samples.get(&ip.to_canonical()) else { return (None, None) };
        let bgp = sample.bgp(now).map(|(route, age)| LocalBgp { age_secs: age.into(), ..route.clone() });
        let trace = sample.trace(table, now).map(|(path, age)| TraceAs { age_secs: age.into(), ..path.clone() });
        (bgp, trace)
    }

    pub(crate) fn path<'a>(&'a self, ip: IpAddr, table: Option<&'a Origins>, now: Instant) -> Option<AsPath<'a>> {
        self.observation(ip, table, now).map(|(path, _)| path)
    }

    fn observation<'a>(&'a self, ip: IpAddr, table: Option<&'a Origins>, now: Instant) -> Option<(AsPath<'a>, u16)> {
        let ip = ip.to_canonical();
        let sample = self.samples.get(&ip);
        if let Some((route, age)) = sample.and_then(|s| s.bgp(now))
            && route.prefix.contains(&ip)
            && !route.as_path.is_empty()
        {
            return Some((AsPath::Bgp(&route.as_path), age));
        }
        let origin = table?.lookup(ip)?;
        if !origin.as_path.is_empty() {
            // 本机手动表一直有效到表被替换。
            return Some((AsPath::Bgp(origin.as_path), 0));
        }
        if let Some((trace, age)) = sample.and_then(|s| s.trace(table, now)) {
            // 丢失的跳点可能正是与原路重合的 AS。不能让残缺或未抵达的路径因看起来更短而获益。
            if !trace.reached || trace.hops.contains(&None) || trace.hops.last() != Some(&Some(origin.asn)) {
                return None;
            }
            return Some((AsPath::Trace(&trace.hops), age));
        }
        Some((AsPath::Origin(origin.asn), 0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AsPath<'a> {
    Bgp(&'a [u32]),
    Trace(&'a [Option<u32>]),
    Origin(u32),
}

/// 先比较共享的不同 ASN 数，平局时沿用优先分散相邻 AS 的规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Overlap {
    pub(crate) shared: usize,
    pub(crate) same_first: bool,
}

/// 同一组候选要么都用完整去程，要么都用本机可见的一段。
pub(crate) struct Evidence<'a> {
    pub(crate) first: AsPath<'a>,
    pub(crate) whole: Option<BTreeSet<u32>>,
}

impl AsPath<'_> {
    fn sequence(self) -> Option<(AsSource, Vec<u32>)> {
        match self {
            Self::Bgp(hops) => Some((AsSource::Bgp, hops.to_vec())),
            Self::Trace(hops) => Some((AsSource::Trace, hops.iter().copied().collect::<Option<_>>()?)),
            Self::Origin(_) => None,
        }
    }

    pub(crate) fn overlap(self, other: AsPath<'_>) -> Option<Overlap> {
        match (self, other) {
            (Self::Bgp(a), AsPath::Bgp(b)) => Some(overlap(a, b)),
            (Self::Trace(a), AsPath::Trace(b)) => Some(overlap(a, b)),
            (Self::Origin(a), AsPath::Origin(b)) => Some(Overlap { shared: usize::from(a == b), same_first: a == b }),
            _ => None,
        }
    }
}

fn overlap<T: Eq>(a: &[T], b: &[T]) -> Overlap {
    // AS_PATH 最多 255 项，traceroute 最多 24 跳。重复通告或重复经过同一个 AS 都只算一次。
    let shared = a.iter().enumerate().filter(|(i, asn)| !a[..*i].contains(asn) && b.contains(asn)).count();
    Overlap { shared, same_first: a.first() == b.first() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_chains_follow_the_traffic_direction_and_stop_at_a_relay_destination() {
        use i3t_proto::datagram::RelayPath;
        let node = |n| NodeId::new(n).unwrap();
        let cache = AsPaths::default();
        let backbone = RelayAsLeg {
            relay: node(2),
            path: AsSegment { to: node(3), kind: AsSource::Trace, asns: vec![11, 12], age_secs: 0 },
            report_age_secs: 0,
        };
        let first = AsPath::Trace(&[Some(10), Some(11)]);
        let whole = |relays: &[NodeId], peer| {
            let path = PathId::Relays(RelayPath::new(relays).unwrap());
            cache.snapshot().evidence(first, path, node(1), peer, 5, Instant::now()).whole
        };
        cache.replace_remote(5, vec![], vec![backbone.clone()]);
        assert_eq!(whole(&[node(2), node(3)], node(3)), Some(BTreeSet::from([10, 11, 12])));
        assert_eq!(whole(&[node(2), node(3)], node(4)), None);
        assert_eq!(whole(&[node(3), node(2)], node(2)), None);
        assert_eq!(whole(&[node(1)], node(4)), Some(BTreeSet::from([10, 11])));
        // 同一段重复出现时无法保证两份观测一致，撤回这组数据。
        cache.replace_remote(5, vec![], vec![backbone.clone(), backbone]);
        assert_eq!(whole(&[node(2), node(3)], node(3)), None);
    }

    #[test]
    fn observations_expire_together_but_table_changes_only_invalidate_inference() {
        let cache = AsPaths::default();
        let ip = "11.0.0.1".parse().unwrap();
        let table = Arc::new(Origins::parse(&b"11.0.0.0/24 456"[..]).unwrap());
        let at = Instant::now();
        let bgp = LocalBgp { prefix: "11.0.0.0/24".parse().unwrap(), as_path: vec![123, 123, 456], age_secs: 0 };
        let trace = TraceAs { hops: vec![Some(234), Some(456)], reached: true, from_bgp_tools: false, age_secs: 0 };
        cache.record(ip, at, Some(&table), Some(bgp), Some(trace.clone()));
        let snapshot = cache.snapshot();
        assert!(snapshot.get("11.0.0.2".parse().unwrap(), Some(&table), at).0.is_none());
        assert_eq!(snapshot.get(ip, Some(&table), at + REFRESH).1.unwrap().age_secs, REFRESH.as_secs());
        let other = Origins::default();
        assert!(snapshot.get(ip, Some(&other), at).1.is_none());
        assert_eq!(snapshot.path(ip, Some(&table), at), Some(AsPath::Bgp(&[123, 123, 456])));
        assert_eq!(snapshot.path(ip, None, at), Some(AsPath::Bgp(&[123, 123, 456])));
        assert_eq!(snapshot.get(ip, Some(&table), at + EXPIRY), (None, None));
        assert_eq!(snapshot.path(ip, None, at + EXPIRY), None);
        cache.record(ip, at, Some(&table), None, Some(trace));
        assert_eq!(cache.snapshot().path(ip, Some(&table), at), Some(AsPath::Trace(&[Some(234), Some(456)])));
        assert_eq!(cache.snapshot().path(ip, Some(&other), at), None);
        assert_eq!(cache.snapshot().path(ip, Some(&table), at + EXPIRY), Some(AsPath::Origin(456)));
        cache.clear();
        assert_eq!(cache.snapshot().path(ip, Some(&table), at), Some(AsPath::Origin(456)));
    }

    #[test]
    fn failed_or_shared_targets_are_throttled_and_round_robin_reaches_later_addresses() {
        let cache = AsPaths::default();
        let a = "11.0.0.1".parse().unwrap();
        let b = "12.0.0.1".parse().unwrap();
        let ips = ["10.0.0.1".parse().unwrap(), a, a, b];
        let now = Instant::now();
        let query = cache.next_bgp(&ips, None, now).unwrap();
        assert_eq!(query.ip(), a);
        assert!(cache.next_bgp(&ips[..1], None, now).is_none());
        cache.record_bgp(query, None);
        assert!(cache.next_bgp(&ips[..3], None, now).is_none());
        let next = now + REFRESH;
        let query = cache.next_bgp(&ips, Some(b), next).unwrap();
        assert_eq!(query.ip(), b, "未测的地址先于刚到刷新时间的地址");
        cache.record_bgp(query, None);
        let query = cache.next_bgp(&ips, Some(b), next).unwrap();
        assert_eq!(query.ip(), a);
        cache.record_bgp(query, None);
        assert_eq!(cache.next_bgp(&ips, Some(a), next + REFRESH).unwrap().ip(), b);
        assert_eq!(cache.next_bgp(&ips, Some(b), next + REFRESH).unwrap().ip(), a);
    }

    #[test]
    fn retries_yield_to_new_targets_and_to_waiting_refreshes() {
        let cache = AsPaths::default();
        let a = "11.0.0.1".parse().unwrap();
        let b = "11.0.0.2".parse().unwrap();
        let ips = [a, b];
        let table = Arc::new(Origins::default());
        let start = Instant::now();
        let query = |at| cache.next_trace(&ips, None, &table, false, at).unwrap();
        assert_eq!(query(start).ip(), a);
        let second = start + Duration::from_secs(50);
        let attempt = query(second);
        assert_eq!(attempt.ip(), b, "取消的地址排在未尝试的地址之后");
        cache.record_trace(attempt, &table, None);
        let next = second + REFRESH + Duration::from_secs(1);
        assert_eq!(query(next).ip(), a, "不能让取消的目标再等一轮刷新期");
        assert_eq!(query(next + Duration::from_secs(50)).ip(), b, "再次取消后应让已过期的目标先试");
        assert!(!cache.snapshot().samples.contains_key(&a), "取消不提交观测");
    }

    #[test]
    fn rotation_evicts_old_attempts_and_forgets_them_on_egress_change() {
        let paths = AsPaths::default();
        let now = Instant::now();
        let ips: Vec<_> = (0..=MAX_RECENT).map(|n| IpAddr::V4(std::net::Ipv4Addr::from(0x0b00_0001 + u32::try_from(n).unwrap()))).collect();
        for (n, &ip) in ips.iter().enumerate() {
            let at = now + Duration::from_secs(u64::try_from(n).unwrap());
            assert_eq!(paths.next_bgp(&[ip], None, at).unwrap().ip(), ip);
        }
        {
            let snapshot = paths.snapshot();
            let recent = snapshot.uplink.bgp.0.lock().unwrap();
            assert_eq!(recent.len(), MAX_RECENT);
            assert!(!recent.contains_key(&ips[0]));
            assert!(recent.contains_key(ips.last().unwrap()));
        }
        assert_eq!(paths.next_trace(&ips, None, &Origins::default(), false, now).unwrap().ip(), ips[0]);
        paths.clear();
        assert!(paths.snapshot().uplink.bgp.0.lock().unwrap().is_empty());
        assert!(paths.snapshot().uplink.trace.0.lock().unwrap().is_empty());
    }

    #[test]
    fn old_uplink_queries_cannot_repopulate_or_overwrite_the_new_snapshot() {
        let paths = AsPaths::default();
        let ip = "11.0.0.1".parse().unwrap();
        let table = Arc::new(Origins::parse(&b"11.0.0.0/24 456"[..]).unwrap());
        let manual = Origins::parse(&b"11.0.0.0/24 456 path=123,456"[..]).unwrap();
        let now = Instant::now();
        let old_bgp = paths.next_bgp(&[ip], None, now).unwrap();
        let old_trace = paths.next_trace(&[ip], None, &table, false, now).unwrap();
        assert!(paths.is_current(&old_bgp) && paths.is_current(&old_trace));
        paths.clear();
        assert!(!paths.is_current(&old_bgp) && !paths.is_current(&old_trace));
        let trace = TraceAs { hops: vec![Some(234), Some(456)], reached: true, from_bgp_tools: false, age_secs: 0 };
        paths.record_trace(old_trace, &table, Some(trace));
        assert!(paths.snapshot().get(ip, Some(&table), now).1.is_none());
        assert_eq!(paths.snapshot().path(ip, Some(&manual), now), Some(AsPath::Bgp(&[123, 456])));

        // 旧请求和新请求的 IP、开始时间完全相同。迟到结果不能覆盖新网络的观测。
        let route = |via| LocalBgp { prefix: ipnet::IpNet::from(ip), as_path: vec![via, 456], age_secs: 0 };
        let current = paths.next_bgp(&[ip], None, now).unwrap();
        paths.record_bgp(current, Some(route(789)));
        paths.record_bgp(old_bgp, Some(route(123)));
        assert_eq!(paths.snapshot().path(ip, None, now), Some(AsPath::Bgp(&[789, 456])));
    }

    #[test]
    fn local_and_active_sources_refresh_independently_without_extra_icmp() {
        let cache = AsPaths::default();
        let ip: IpAddr = "11.0.0.1".parse().unwrap();
        let ips = [ip];
        let origins = Arc::new(Origins::parse(&b"11.0.0.0/24 456"[..]).unwrap());
        let manual = Origins::parse(&b"11.0.0.0/24 456 path=123,456"[..]).unwrap();
        let start = Instant::now();
        assert!(cache.next_trace(&ips, None, &manual, false, start).is_none());
        assert!(cache.next_trace(&ips, None, &origins, true, start).is_none(), "先等本机路由查询完成");
        cache.record_bgp(cache.next_bgp(&ips, None, start).unwrap(), None);
        let trace = TraceAs { hops: vec![Some(234), Some(456)], reached: true, from_bgp_tools: false, age_secs: 0 };
        let trace_at = start + Duration::from_secs(10);
        let query = cache.next_trace(&ips, None, &origins, true, trace_at).unwrap();
        assert_eq!(query.ip(), ip);
        cache.record_trace(query, &origins, Some(trace));
        let query = cache.next_bgp(&ips, None, start + REFRESH).unwrap();
        assert_eq!(query.ip(), ip);
        let route = LocalBgp { prefix: ipnet::IpNet::from(ip), as_path: vec![123, 456], age_secs: 0 };
        cache.record_bgp(query, Some(route));
        let now = trace_at + REFRESH;
        assert!(cache.next_trace(&ips, None, &origins, true, now).is_none());
        let (bgp, trace) = cache.snapshot().get(ip, Some(&origins), now);
        assert_eq!(bgp.unwrap().age_secs, 10);
        assert_eq!(trace.unwrap().age_secs, REFRESH.as_secs());
        let (bgp, trace) = cache.snapshot().get(ip, Some(&origins), trace_at + EXPIRY);
        assert!(bgp.is_some() && trace.is_none());
    }

    #[test]
    fn only_distinct_shared_networks_count_and_only_like_evidence_is_comparable() {
        let bgp = AsPath::Bgp(&[1, 2, 2, 3, 1, 4]);
        assert_eq!(bgp.overlap(AsPath::Bgp(&[3, 2, 2, 3, 5])).unwrap().shared, 2);
        assert_eq!(bgp.overlap(AsPath::Bgp(&[6, 7, 5])).unwrap().shared, 0);
        assert_eq!(bgp.overlap(AsPath::Origin(5)), None);
        assert_eq!(bgp.overlap(AsPath::Trace(&[Some(5)])), None);
    }
}
