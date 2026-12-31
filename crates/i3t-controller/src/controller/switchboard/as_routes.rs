//! 只交换活跃候选所需的去程 AS 段。节点按自己的上报节奏取结果，不能向别的连接推送消息。
//! 授权、请求和观测都随当前连接及已下发的 netmap 生效，不落盘，也不触发新一轮 netmap 下发。

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use i3t_model::Netmap;
use i3t_model::control::{
    AS_ROUTE_TTL_SECS, AS_ROUTES_REVISION, AsReport, AsRequest, AsSegment, MAX_AS_REQUESTS, MAX_AS_SEGMENTS, RelayAsLeg, ToNode,
};
use i3t_model::netmap::{Reach, RoutingMode};
use i3t_proto::NodeId;
use i3t_proto::datagram::RelayPath;

use super::Switchboard;

#[derive(Debug, Default)]
pub(super) struct State {
    version: u64,
    relay: bool,
    max_hops: usize,
    relays: BTreeSet<NodeId>,
    /// 当前允许知道末段的 (对端，挂靠中继)。隐藏端点的对端不揭示末段 AS。
    exits: BTreeSet<(NodeId, NodeId)>,
    demand: Demand,
    report: Option<Snapshot>,
}

/// 每段保留最近两名不同的请求者，一方退出时可用另一方的有效报告继续采集。
/// 任一方的记录都不能替代对结果接收者的权限检查。
#[derive(Debug)]
struct Requesters {
    latest: NodeId,
    previous: Option<NodeId>,
}

impl Requesters {
    fn still_needed(&mut self, valid: impl Fn(NodeId) -> bool) -> bool {
        if valid(self.latest) {
            return true;
        }
        let Some(previous) = self.previous.take() else { return false };
        self.latest = previous;
        valid(previous)
    }
}

/// 每个中继最多保存 MAX_AS_SEGMENTS 个目标，内存不随订阅同一目标的人数增长。
#[derive(Debug, Default)]
struct Demand {
    by_target: BTreeMap<NodeId, Requesters>,
    after: Option<NodeId>,
    overflow: bool,
    since: Option<Instant>,
}

impl Demand {
    /// 从上次轮到的最后一个目标之后开始，走到末尾时从头继续。
    fn last(&self) -> Option<NodeId> {
        self.after.and_then(|id| self.by_target.range(..=id).next_back()).or_else(|| self.by_target.last_key_value()).map(|(&id, _)| id)
    }

    fn request(&mut self, to: NodeId, from: NodeId) {
        if let Some(requesters) = self.by_target.get_mut(&to) {
            if requesters.latest != from {
                requesters.previous = Some(requesters.latest);
                requesters.latest = from;
            }
            return;
        }
        if self.by_target.len() == MAX_AS_SEGMENTS {
            self.overflow = true;
            let Some(last) = self.last() else { return };
            let rank = |id| (self.after.is_some_and(|cursor| id <= cursor), id);
            if rank(to) >= rank(last) {
                return;
            }
            self.by_target.remove(&last);
        }
        self.by_target.insert(to, Requesters { latest: from, previous: None });
    }

    /// 发出任务后至少保留几次上报，避免目标刚接到采集请求就被撤回。
    fn issued(&mut self, now: Instant) {
        const WINDOW: Duration = Duration::from_secs(40);
        if self.by_target.is_empty() {
            *self = Self::default();
        } else if self.overflow && now.saturating_duration_since(*self.since.get_or_insert(now)) >= WINDOW {
            self.after = self.last();
            self.since = None;
            self.overflow = false;
        }
    }
}

#[derive(Debug)]
struct Snapshot {
    at: Instant,
    requests: Vec<AsRequest>,
    paths: BTreeMap<NodeId, AsSegment>,
    /// 上次实际放进发送队列的采集目标。未经指派的观测不接受。
    targets: BTreeSet<NodeId>,
}

impl State {
    pub(super) fn issued(map: &Netmap) -> Self {
        let mut state = Self { version: map.version, relay: map.me.relay.is_some(), ..Self::default() };
        if map.me.reach.unwrap_or(map.network.reach) != Reach::DirectOnly
            && map.me.routing.unwrap_or(map.network.routing) == RoutingMode::DirectFirst
        {
            state.max_hops = usize::from(map.network.max_relay_hops);
            state.relays.extend(map.relays.iter().map(|r| r.id));
            for peer in map.peers.iter().filter(|peer| !peer.endpoints.is_empty()) {
                state.exits.extend(peer.attached.iter().map(|a| (peer.id, a.relay)));
            }
        }
        state
    }

    fn fresh(&self, now: Instant) -> Option<(&Snapshot, u16)> {
        let report = self.report.as_ref()?;
        let age = u16::try_from(now.checked_duration_since(report.at)?.as_secs()).ok()?;
        (age < AS_ROUTE_TTL_SECS).then_some((report, age))
    }

    fn leg(&self, relay: NodeId, to: NodeId, now: Instant) -> Option<RelayAsLeg> {
        let (report, report_age_secs) = self.fresh(now)?;
        let mut path = report.paths.get(&to)?.clone();
        path.age_secs = path.age_secs.checked_add(report_age_secs)?;
        path.valid().then_some(RelayAsLeg { relay, path, report_age_secs })
    }
}

/// 对端本身为最后一个中继时，链在这里结束，没有自己到自己的末段。
fn edges(request: &AsRequest) -> impl Iterator<Item = (NodeId, NodeId)> + '_ {
    request.relays.iter().copied().zip(request.relays.iter().copied().skip(1).chain([request.peer])).filter(|(a, b)| a != b)
}

impl Switchboard {
    fn allows_chain(&self, from: NodeId, request: &AsRequest) -> bool {
        let Some(sender) = self.lines.get(&from) else { return false };
        let scope = &sender.as_routes;
        let peer = request.peer;
        let Some(other) = self.lines.get(&peer) else { return false };
        let Ok(chain) = RelayPath::new(&request.relays) else { return false };
        other.network == sender.network
            && sender.peers.contains(&peer)
            && other.peers.contains(&from)
            && request.relays.len() <= scope.max_hops
            && (chain.last() == peer || scope.exits.contains(&(peer, chain.last())))
            && request.relays.iter().all(|&id| {
                id != from
                    && (id != peer || id == chain.last())
                    && scope.relays.contains(&id)
                    && self.lines.get(&id).is_some_and(|line| line.network == sender.network && line.as_routes.relay)
            })
    }

    /// 只核对有需求的去程段，不在消息队列锁里遍历全部在线节点。
    fn targets(&self, relay: NodeId, demand: &mut Demand, now: Instant) -> BTreeSet<NodeId> {
        demand.by_target.retain(|&to, requesters| {
            requesters.still_needed(|from| {
                let Some((report, _)) = self.lines.get(&from).and_then(|line| line.as_routes.fresh(now)) else { return false };
                report.requests.iter().any(|request| edges(request).any(|edge| edge == (relay, to)) && self.allows_chain(from, request))
            })
        });
        demand.by_target.keys().copied().collect()
    }

    pub(crate) fn as_report(&mut self, id: NodeId, protocol: u32, report: Option<&AsReport>, now: Instant) {
        let Some(line) = self.lines.get_mut(&id) else { return };
        let scope = &mut line.as_routes;
        let space = line.outbox.capacity() * 2 >= line.outbox.max_capacity();
        let Some(report) = report.filter(|_| protocol >= AS_ROUTES_REVISION) else {
            if scope.report.take().is_some() && protocol >= AS_ROUTES_REVISION && space {
                let _ = line.outbox.try_send(ToNode::AsRoutes { version: scope.version, targets: vec![], legs: vec![] });
            }
            return;
        };
        if scope.version == 0 || report.version != scope.version {
            return;
        }

        let mut demand = std::mem::take(&mut scope.demand);
        let previous = scope.fresh(now).map(|(s, _)| s.targets.clone()).unwrap_or_default();
        let targets = self.targets(id, &mut demand, now);
        let mut paths = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for path in report.paths.iter().take(MAX_AS_SEGMENTS) {
            if !seen.insert(path.to) {
                paths.remove(&path.to);
            } else if previous.contains(&path.to) && targets.contains(&path.to) && path.valid() {
                paths.insert(path.to, path.clone());
            }
        }
        let requests: Vec<_> = report.requests.iter().take(MAX_AS_REQUESTS).filter(|q| self.allows_chain(id, q)).cloned().collect();
        let wanted: BTreeSet<_> = requests.iter().flat_map(edges).collect();
        let mut legs = Vec::new();
        for (relay, to) in wanted {
            let Some(line) = self.lines.get_mut(&relay) else { continue };
            line.as_routes.demand.request(to, id);
            if legs.len() < MAX_AS_SEGMENTS
                && let Some(leg) = line.as_routes.leg(relay, to, now)
            {
                legs.push(leg);
            }
        }

        let Some(line) = self.lines.get_mut(&id) else { return };
        // 可丢弃的整份快照，不抢占配置等消息的队列容量。空结果也能及时撤回上次的目标和观测。
        let mut assigned = BTreeSet::new();
        if space {
            let message = ToNode::AsRoutes { version: report.version, targets: targets.iter().copied().collect(), legs };
            if line.outbox.try_send(message).is_ok() {
                demand.issued(now);
                assigned = targets;
            }
        }
        line.as_routes.demand = demand;
        line.as_routes.report = Some(Snapshot { at: now, requests, paths, targets: assigned });
    }
}

#[cfg(test)]
mod tests;
