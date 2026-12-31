//! 按需复测一个出站方向。两条路同时发相同数量的大小包，每个请求都有轮号和序号。
//! 对端沿自己的路回答。只看最后查询返回的收包掩码，避免把回程丢包当成去程丢包。
//! 同一对端最多保留一轮发送、一轮接收，和管理员打开的测试窗口完全独立。

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use i3t_crypto::{NodeKey, Signature};
use i3t_proto::{NodeId, probe::QualityProbe};

use super::route::{RouteKey, Via, View};
use super::scheduler::Scheduler;
use super::topology::probe_target;
use super::{Control, LOCAL_PROBE_APART, PeerState};
use crate::budget::Budget;
use crate::routing::{Candidate, PathId, PathQuality, Why};
use crate::table::{self, Hop};
use crate::timing::{EVAL_WINDOW, MIN_DWELL, PROBE_TIMEOUT_MAX};

const COUNT: u8 = QualityProbe::SAMPLES;
const MASK: u64 = (1 << COUNT) - 1;
const ROUND_LIMIT: Duration = Duration::from_secs(90);
const INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug)]
struct Incoming {
    id: u64,
    started: Instant,
    last: Instant,
    seen: [u64; 2],
}

impl Incoming {
    fn record(&mut self, probe: &QualityProbe, now: Instant) -> Option<u64> {
        if probe.round != self.id {
            // 不允许迟到的旧包把正在采集的掩码清掉。
            if now.saturating_duration_since(self.last) < MIN_DWELL || probe.seq >= COUNT {
                return None;
            }
            *self = Self { id: probe.round, started: now, last: now, seen: [0; 2] };
        }
        let row = &mut self.seen[usize::from(probe.relayed)];
        let bit = 1u64 << probe.seq;
        if *row & bit != 0 || now.saturating_duration_since(self.started) > ROUND_LIMIT {
            return None;
        }
        self.last = now;
        *row |= bit;
        Some(*row & MASK)
    }
}

#[derive(Debug)]
struct Outgoing {
    id: u64,
    route: RouteKey,
    started: Instant,
    next: Instant,
    seq: u8,
    feedback: [Option<u64>; 2],
}

impl Outgoing {
    fn new(route: RouteKey, now: Instant) -> Self {
        Self { id: u64::from_be_bytes(i3t_underlay::random_bytes()), route, started: now, next: now, seq: 0, feedback: [None; 2] }
    }

    fn expects(&self, p: &QualityProbe, now: Instant) -> bool {
        p.round == self.id
            && p.seq >= COUNT
            && p.seq < self.seq
            && self.feedback[usize::from(p.relayed)].is_none()
            && now.saturating_duration_since(self.started) <= ROUND_LIMIT
    }

    fn result(&self, now: Instant) -> Option<Evidence> {
        let [Some(d), Some(r)] = self.feedback else { return None };
        // 位为 1 表示对端确实收到，按十个样本一组看失败是否跨越多个时段。
        let missing = MASK & !d;
        let affected = (0..6).filter(|i| missing & (0x3ff << (10 * i)) != 0).count();
        Some(Evidence { route: self.route, at: now, direct_lost: missing.count_ones(), relay_lost: (MASK & !r).count_ones(), affected })
    }
}

#[derive(Clone, Copy, Debug)]
struct Evidence {
    route: RouteKey,
    at: Instant,
    direct_lost: u32,
    relay_lost: u32,
    affected: usize,
}

impl Evidence {
    // 以相同比例降损为准，保留最低样本数和跨时段要求，避免单次突发触发迁移。
    fn reliable(self) -> Option<(PathId, u32, u32)> {
        if self.direct_lost < 6 || self.affected < 3 || self.relay_lost * 4 > self.direct_lost {
            return None;
        }
        Some((self.route.path()?, self.direct_lost, self.relay_lost))
    }
}

/// 评估窗口之间候选不变。没有可测目标时，只有需求变化、退避到期或名额可用才需要重新筛选。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Demand {
    current: Option<PathId>,
    paired: bool,
    overload: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Check {
    Ordinary,
    Paired,
}

/// 两类复测的准入条件不同，各自轮转。先试完仍有资格且本轮未失败的候选，
/// 再从头按代价和 AS 重叠度选择。换轮不清除退避。
fn rotate<T>(peer: &mut PeerState, check: Check, pick: impl Fn(&PeerState) -> Option<T>) -> Option<T> {
    let choice = pick(peer);
    let tried = &mut peer.quality.tried;
    if choice.is_some() || tried.is_empty() {
        return choice;
    }
    let before = tried.len();
    tried.retain(|&(kind, _)| kind != check);
    if tried.len() == before { None } else { pick(peer) }
}

pub(super) struct Review {
    pub(super) enabled: bool,
    verify: Budget,
    // 接收端验签被限频时，不能再用这一轮的缺位向发送端证明去程丢包。
    rejected: Option<u64>,
    incoming: Option<Incoming>,
    outgoing: Option<Outgoing>,
    evidence: Option<Evidence>,
    retry: Option<Instant>,
    pub(super) waiting_since: Option<Instant>,
    planned: Option<Demand>,
    /// 每条复核失败的路径单独退避，避免前两个候选反复占用探测机会。
    failed: Vec<(RouteKey, Instant)>,
    /// 退避到期后仍须给本轮中其他入口会话机会。
    tried: HashSet<(Check, RouteKey)>,
    /// 因直连丢包迁出后要复测恢复，不靠首次收到保活就回去。
    recovering: bool,
    /// 只在首次建路期间按先到的单跳兜底。不能在下一轮覆盖已经做出的质量选择。
    pub(super) compared: bool,
}

impl Review {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            enabled: false,
            rejected: None,
            verify: Budget::new(10., 12., now),
            incoming: None,
            outgoing: None,
            evidence: None,
            retry: None,
            waiting_since: None,
            planned: None,
            failed: Vec::new(),
            tried: HashSet::new(),
            recovering: false,
            compared: false,
        }
    }

    pub(super) fn running(&self) -> bool {
        self.outgoing.is_some()
    }

    // 接收方按对端保留轮号。中途固定路径、换地址或改规则，都要等旧轮次和在途包过期，
    // 否则新轮次开头的样本会被接收方忽略，查询时却算成丢包。
    fn interrupt(&mut self, now: Instant) {
        if self.outgoing.take().is_some() {
            self.retry = Some(now + MIN_DWELL + PROBE_TIMEOUT_MAX);
        }
    }

    /// Via::Local 本身不带连接编号。对端改挂另一条会话时不能沿用前一次验证。
    pub(super) fn local_session_changed(&mut self, now: Instant) {
        self.planned = None;
        let local = |route| matches!(route, RouteKey::Relay { via: Via::Local, .. });
        self.failed.retain(|&(route, _)| !local(route));
        self.tried.retain(|&(_, route)| !local(route));
        if self.outgoing.as_ref().is_some_and(|r| local(r.route)) {
            self.interrupt(now);
        }
        if self.evidence.is_some_and(|e| local(e.route)) {
            self.evidence = None;
        }
    }

    /// 不让同一条已停止转发的路在冷却结束后凭旧的可靠性结果再次获选。
    pub(super) fn forwarding_failed(&mut self, route: RouteKey, now: Instant) {
        if self.outgoing.as_ref().is_some_and(|r| r.route == route) {
            self.interrupt(now);
        }
        if self.evidence.is_some_and(|e| e.route == route) {
            self.evidence = None;
        }
    }

    pub(super) fn reset_path(&mut self, now: Instant) {
        self.interrupt(now);
        self.evidence = None;
        self.waiting_since = None;
        self.planned = None;
        self.failed.clear();
        self.tried.clear();
        self.recovering = false;
    }

    pub(super) fn selected(&mut self, why: Option<Why>, path: Option<PathId>) {
        if why.is_some() {
            self.tried.clear();
        }
        if matches!(why, Some(Why::AutoReliable { .. })) {
            self.recovering = true;
        }
        if matches!(why, Some(Why::Cheaper { .. })) {
            self.compared = true;
        }
        if matches!(path, Some(PathId::Direct(_))) {
            self.recovering = false;
            self.compared = true;
        }
        if path.is_none() {
            self.compared = false;
        }
    }

    fn fresh(&self, now: Instant) -> Option<Evidence> {
        self.evidence.filter(|e| now.saturating_duration_since(e.at) < MIN_DWELL * 2)
    }

    pub(super) fn cooling(&self, route: RouteKey, now: Instant) -> bool {
        self.failed.iter().any(|&(failed, until)| failed == route && now < until)
    }

    fn defer(&mut self, check: Check, route: RouteKey, now: Instant, overload: bool) {
        let backoff = match check {
            Check::Paired => MIN_DWELL * 2,
            // 两侧收到过载通告的时间不完全一致，首次应答可能仍被旧中继丢弃。
            Check::Ordinary if overload => EVAL_WINDOW,
            Check::Ordinary => MIN_DWELL,
        };
        self.failed.push((route, now + backoff));
        self.tried.insert((check, route));
    }

    pub(super) fn healthy(&self, peer: &PeerState, now: Instant) -> bool {
        if peer.direct.last_answer().is_none_or(|at| now.saturating_duration_since(at) > 2 * EVAL_WINDOW) || peer.direct.in_doubt() {
            return false;
        }
        if let Some(e) = self.fresh(now) {
            return e.direct_lost <= 3;
        }
        // 断开后重新验证的地址还没有丢包记录，样本不够时不能算恢复。局域网直连无条件优先，验证通过就用。
        let measured = peer.direct.is_lan_active() || peer.direct.loss_measured();
        measured && !self.recovering && !peer.direct.loss_suspected()
    }

    fn finish(&mut self, now: Instant) {
        self.evidence = self.outgoing.take().and_then(|round| round.result(now));
        if let Some(e) = self.evidence
            && e.relay_lost > 1
            && e.reliable().is_none()
        {
            self.defer(Check::Paired, e.route, now, false);
        }
        self.retry = Some(now + MIN_DWELL);
    }
}

impl Control {
    pub(super) fn on_quality(&mut self, from: SocketAddr, relayed: bool, probe: &QualityProbe, now: Instant) {
        if probe.dst != self.shared.me || !self.allow_direct || !self.allow_relay || (!relayed && self.guard().covers(from.ip())) {
            return;
        }
        let Some(peer) = self.peers.get_mut(&probe.src) else { return };
        let review = &mut peer.quality;
        if !review.enabled || (!relayed && !peer.direct.sources(now).any(|source| source == from)) {
            return;
        }
        if probe.received.is_some() {
            // 普通样本的回包不参与估算，只验最后几个查询的回答。
            if !review.outgoing.as_ref().is_some_and(|s| s.expects(probe, now)) {
                return;
            }
        } else if relayed != probe.relayed || review.rejected == Some(probe.round) {
            return;
        }
        if !review.verify.take(now) || !self.quality_verify.take(now) {
            if probe.received.is_none() {
                review.rejected = Some(
                    review
                        .incoming
                        .as_ref()
                        .filter(|round| now.saturating_duration_since(round.last) < MIN_DWELL)
                        .map_or(probe.round, |round| round.id),
                );
            }
            return;
        }
        if i3t_crypto::verify(&peer.key, probe.purpose(), &probe.signed_message(), &Signature::from_bytes(probe.signature)).is_err() {
            return;
        }
        if let Some(mask) = probe.received {
            if let Some(s) = &mut review.outgoing {
                s.feedback[usize::from(probe.relayed)] = Some(mask);
                if s.feedback.iter().all(Option::is_some) {
                    review.finish(now);
                }
            }
            return;
        }
        if review.incoming.is_none() && probe.seq >= COUNT {
            return;
        }
        let incoming = review.incoming.get_or_insert(Incoming { id: probe.round, started: now, last: now, seen: [0; 2] });
        let Some(received) = incoming.record(probe, now) else { return };
        // 不为每个样本回包。末尾独立查询避免最后一个样本丢失就拿不到统计。
        if probe.seq < COUNT {
            return;
        }
        let mut reply = QualityProbe { src: self.shared.me, dst: probe.src, received: Some(received), ..*probe };
        reply.signature = *self.key.sign(reply.purpose(), &reply.signed_message()).as_bytes();
        self.reply_probe(probe.src, &reply.to_bytes(), now);
    }
}

impl View<'_> {
    pub(super) fn cooling(&self, id: NodeId, peer: &PeerState, path: PathId) -> bool {
        !peer.quality.failed.is_empty() && self.route_key(id, peer, path).is_some_and(|r| peer.quality.cooling(r, self.now))
    }

    fn untried(&self, id: NodeId, peer: &PeerState, path: PathId, check: Check) -> bool {
        let tried = &peer.quality.tried;
        tried.is_empty() || self.route_key(id, peer, path).is_some_and(|route| !tried.contains(&(check, route)))
    }

    /// UDP 重握后入口地址可以不变。检查当前会话在取得反馈时是否已经稳定，
    /// 避免错过重连后的评估窗口时，在稳定期结束后再次采信旧反馈。
    pub(super) fn validate_relay_evidence(&self, id: NodeId, peer: &mut PeerState) {
        peer.quality.evidence = peer.quality.fresh(self.now).filter(|e| {
            let RouteKey::Relay { path, via: Via::Udp(_) | Via::Tcp(_) } = e.route else { return true };
            self.relays.get(&path.first()).is_some_and(|entry| entry.link.is_settled(e.at))
                && self.route_key(id, peer, PathId::Relays(path)) == Some(e.route)
        });
    }

    /// 两种模式共享同一份证据。首跳保活和挂靠报告可以估价，不能确认完整的备选转发链。
    pub(super) fn assess(&self, id: NodeId, peer: &PeerState, candidates: &mut [Candidate]) {
        let direct = candidates.iter().find(|c| matches!(c.path, PathId::Direct(_))).map(Candidate::rtt_ms);
        let reliable = peer.quality.fresh(self.now).filter(|e| e.reliable().is_some());
        for c in candidates {
            if matches!(c.path, PathId::Direct(_)) {
                if let Some(at) = peer.direct.last_answer().filter(|at| self.now.saturating_duration_since(*at) <= EVAL_WINDOW * 2) {
                    c.quality = PathQuality::Measured { at, no_slower: true };
                }
                continue;
            }
            let observed = matches!(c.path, PathId::Relays(path) if path.first() == self.shared.me)
                || peer.standby.target().and_then(RouteKey::path) == Some(c.path)
                || reliable.and_then(|e| e.route.path()) == Some(c.path);
            if !observed || !c.settled || !self.alive(id, peer, c.path) {
                continue;
            }
            let Some(route) = self.route_key(id, peer, c.path) else { continue };
            if peer.quality.cooling(route, self.now) {
                continue;
            }
            if let Some(e) = reliable.filter(|e| e.route == route) {
                c.quality = PathQuality::Reliable { direct_lost: e.direct_lost, relay_lost: e.relay_lost };
                continue;
            }
            let confirmed = |limit| {
                if matches!(route, RouteKey::Relay { via: Via::Local, .. })
                    && let Some(at) = peer.paths.local.confirmed(self.now, limit)
                {
                    return Some(at);
                }
                peer.standby.confirmed(route, self.now, limit)
            };
            if let Some(at) = confirmed(f64::INFINITY) {
                c.quality = PathQuality::Measured { at, no_slower: direct.is_some_and(|ms| confirmed(ms) == Some(at)) };
            }
        }
    }

    /// 计划变动和实际发包分开。健康且没有合格备选的对端不必在每个 tick 重新扫描全部多跳链。
    pub(super) fn poll_quality(
        &self,
        id: NodeId,
        peer: &mut PeerState,
        key: &NodeKey,
        scheduler: &mut Scheduler,
        auto: bool,
        refresh: bool,
    ) {
        let now = self.now;
        let review = &mut peer.quality;
        if !peer.slot.is_active(&self.shared.clock) || peer.pin.is_some() || !self.allow_relay {
            review.interrupt(now);
            review.tried.clear();
            review.waiting_since = None;
            review.planned = None;
            peer.standby = Default::default();
            return;
        }
        let current = peer.policy_route.path();
        let addr = peer.direct.active().filter(|_| self.allow_direct).map(|(addr, _)| addr);
        let can_pair = auto && addr.is_some() && review.enabled;
        if !can_pair {
            review.interrupt(now);
        }
        let apart = |sent: Option<Instant>| sent.is_none_or(|t| now.saturating_duration_since(t) >= LOCAL_PROBE_APART);
        let available = apart(peer.probe.last_sent) && apart(peer.paths.local.last_sent());
        if let Some(round) = &review.outgoing {
            // 一轮只测选定的转发条目。间隔内不重新排名，发包时仍要验证会话。
            if now.saturating_duration_since(round.started) > ROUND_LIMIT || (round.seq == QualityProbe::SEQUENCES && now >= round.next) {
                review.defer(Check::Paired, round.route, now, false);
                review.interrupt(now);
                return;
            }
            if !refresh && (!available || now < round.next) {
                return;
            }
            let route = round.route;
            let target = route.path().and_then(|path| {
                let recovery = peer.quality.recovering && current == Some(path);
                if (!recovery && self.overloaded(path))
                    || (refresh && !peer.paths.candidates.iter().any(|c| c.path == path && c.settled))
                    || !self.alive(id, peer, path)
                {
                    return None;
                }
                self.resolve(id, peer, path).filter(|(actual, _)| *actual == route)
            });
            let Some((_, hop)) = target else {
                peer.quality.interrupt(now);
                return;
            };
            if available && let Some(addr) = addr {
                self.send_pair(id, &mut peer.quality, key, scheduler, addr, &hop);
            }
            return;
        }

        // 拓扑持续替换时也只记一轮的失败集合。候选集缩小时释放旧空间。
        if refresh && review.tried.len() > 2 * peer.paths.candidates.len() {
            review.tried = HashSet::new();
        }
        let paired = can_pair && (peer.direct.loss_suspected() || review.recovering) && review.retry.is_none_or(|at| now >= at);
        let overload = auto && current.is_some_and(|p| self.overloaded(p));
        let demand = Demand { current, paired, overload };
        let failures = review.failed.len();
        review.failed.retain(|(_, until)| now < *until);
        let admitted = review.waiting_since.is_some() && scheduler.can_start(id);
        if !refresh
            && !admitted
            && review.planned == Some(demand)
            && failures == review.failed.len()
            && !peer.standby.needs_poll(id, now, scheduler)
        {
            return;
        }
        review.planned = Some(demand);
        // 名额恰好在普通复核超时时释放，也不能马上用同一条不通的路径开始成对复测。
        if peer.standby.expired(now)
            && let Some(route) = peer.standby.target()
        {
            if route.path().and_then(|path| self.route_key(id, peer, path)) == Some(route) {
                peer.quality.defer(Check::Ordinary, route, now, overload);
            }
            peer.standby.poll(None, (self.shared, key, id), now, scheduler);
        }
        // 想复测不等于正在复测。找不到可靠性候选或名额不足时保留普通复核的进度。
        if !paired {
            peer.quality.waiting_since = None;
        } else if (refresh || admitted || peer.quality.waiting_since.is_none())
            && let Some(addr) = addr
        {
            if let Some((route, hop)) = self.paired_target(id, peer, addr) {
                if scheduler.start(id) {
                    peer.standby = Default::default();
                    peer.quality.planned = None;
                    peer.quality.waiting_since = None;
                    peer.quality.outgoing = Some(Outgoing::new(route, now));
                    if available {
                        self.send_pair(id, &mut peer.quality, key, scheduler, addr, &hop);
                    }
                    return;
                }
                peer.quality.waiting_since.get_or_insert(now);
            } else {
                peer.quality.waiting_since = None;
            }
        }

        if !available {
            peer.quality.planned = None;
            return;
        }
        let target = self.standby_target(id, peer, auto, overload);
        peer.standby.poll(target, (self.shared, key, id), now, scheduler);
    }

    /// 成对复测有单独的延迟和抖动上限。恢复时优先和在用的中继比较。
    fn paired_target(&self, id: NodeId, peer: &mut PeerState, addr: SocketAddr) -> Option<(RouteKey, Hop)> {
        let current = peer.policy_route.path();
        let preferred = current.filter(|p| matches!(p, PathId::Relays(_)));
        rotate(peer, Check::Paired, |peer| {
            let direct = peer.paths.candidates.iter().find(|c| c.path == PathId::Direct(addr))?;
            self.rank_probes(id, peer, &peer.paths.candidates, preferred, current, |c| {
                let recovery = peer.quality.recovering && Some(c.path) == current;
                matches!(c.path, PathId::Relays(_))
                    && c.settled
                    && (recovery
                        || (!self.overloaded(c.path) && c.reliable_alternative_to(direct) && self.untried(id, peer, c.path, Check::Paired)))
                    && !self.cooling(id, peer, c.path)
                    && self.alive(id, peer, c.path)
            })
        })
    }

    /// 普通复核的准入与提速、降价、过载迁移保持一致。候选已排序，未过载时可以跳过更贵的路径。
    fn standby_target(&self, id: NodeId, peer: &mut PeerState, auto: bool, overload: bool) -> Option<(RouteKey, Hop)> {
        let current = peer.policy_route.path();
        let old = current.and_then(|p| peer.paths.candidates.iter().position(|c| c.path == p));
        let previous = old.map(|i| &peer.paths.candidates[i]);
        let speed = auto && matches!(current, Some(PathId::Direct(_)));
        let end = if overload {
            peer.paths.candidates.len()
        } else {
            let cost = previous.filter(|c| !c.lan)?.cost_ms;
            peer.paths.candidates.partition_point(|c| c.cost_ms < cost)
        };
        let eligible = |peer: &PeerState, c: &Candidate| {
            let PathId::Relays(path) = c.path else { return false };
            if !c.settled || Some(c.path) == current || (auto && self.overloaded(c.path)) {
                return false;
            }
            if path.first() == self.shared.me && (!speed || self.needs_local_probe(id, peer)) {
                // 本机会话已有独立采样器，不要让两条探测流互相限频。
                return false;
            }
            (overload
                || old.is_some_and(|i| {
                    let d = &peer.paths.candidates[i];
                    if speed { c.faster_than(d) } else { c.cheaper_than(d) }
                }))
                && !self.cooling(id, peer, c.path)
                && self.alive(id, peer, c.path)
        };
        let preferred = peer.standby.target().filter(|&r| r.path().and_then(|p| self.route_key(id, peer, p)) == Some(r));
        let limit = previous.filter(|_| speed).map_or(f64::INFINITY, Candidate::rtt_ms);
        if let Some(route) = preferred
            && peer.standby.should_defer(self.now, limit, || {
                peer.paths.candidates[..end].iter().any(|c| Some(c.path) != route.path() && eligible(peer, c))
            })
        {
            peer.quality.defer(Check::Ordinary, route, self.now, overload);
        }
        let degraded = current.filter(|_| overload);
        rotate(peer, Check::Ordinary, |peer| {
            self.rank_probes(id, peer, &peer.paths.candidates[..end], preferred.and_then(RouteKey::path), degraded, |c| {
                eligible(peer, c) && self.untried(id, peer, c.path, Check::Ordinary)
            })
        })
    }

    fn rank_probes(
        &self,
        id: NodeId,
        peer: &PeerState,
        candidates: &[Candidate],
        preferred: Option<PathId>,
        degraded: Option<PathId>,
        eligible: impl Fn(&Candidate) -> bool,
    ) -> Option<(RouteKey, Hop)> {
        let observations = degraded.map(|_| self.shared.as_paths.snapshot());
        let relay = probe_target(candidates, preferred, degraded, eligible, |p| {
            let snapshot = observations.as_ref()?;
            let first = snapshot.path(self.next_hop_ip(id, p)?, self.origins, self.now)?;
            Some(snapshot.evidence(first, p, self.shared.me, id, self.version, self.now))
        })?;
        self.resolve(id, peer, relay.path)
    }

    fn send_pair(&self, id: NodeId, review: &mut Review, key: &NodeKey, scheduler: &mut Scheduler, addr: SocketAddr, hop: &Hop) {
        let now = self.now;
        let Some(round) = &mut review.outgoing else { return };
        if now < round.next || round.seq >= QualityProbe::SEQUENCES || !scheduler.take_pair(now) {
            return;
        }
        let send = |relayed: bool, via: &Hop| {
            let mut frame =
                QualityProbe { src: self.shared.me, dst: id, round: round.id, seq: round.seq, relayed, received: None, signature: [0; 64] };
            frame.signature = *key.sign(frame.purpose(), &frame.signed_message()).as_bytes();
            table::send_frame_via(self.shared, id, via, &frame.to_bytes())
        };
        // 只要本地不能保证两份都提交，就放弃整轮，绝不把本地队列不足当成直连丢包。
        if !send(false, &Hop::Direct(addr)) || !send(true, hop) {
            review.interrupt(now);
            return;
        }
        round.seq += 1;
        round.next = now + if round.seq == COUNT || round.seq == QualityProbe::SEQUENCES { PROBE_TIMEOUT_MAX } else { INTERVAL };
    }
}

#[cfg(test)]
mod tests;
