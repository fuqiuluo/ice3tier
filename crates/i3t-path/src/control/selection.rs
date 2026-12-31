//! 诊断和实际选路使用同一份候选与准入规则。只有提交建议时推进窗口和停留计时。

use i3t_model::netmap::RoutingMode;
use i3t_proto::NodeId;

use super::route::{RouteKey, Via, View};
use super::{PeerState, random_below};
use crate::routing::{Automatic, Candidate, PathId, Proposal, Why};

impl View<'_> {
    pub(super) fn propose(
        &self,
        id: NodeId,
        peer: &PeerState,
        candidates: &[Candidate],
        mode: RoutingMode,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Proposal {
        let current = peer.selector.current();
        match mode {
            RoutingMode::DirectFirst => self.automatic(id, peer, candidates, pick),
            // 单跳会话在测出 RTT 之前也能发包。测量暂缺不能造成断路。
            RoutingMode::LowestCost
                if !candidates.iter().any(|c| c.lan || Some(c.path) == current)
                    && current.is_some_and(|path| self.alive(id, peer, path)) =>
            {
                Proposal::Keep
            }
            RoutingMode::LowestCost => {
                // 估价列表可能为继续探测而保留暂停的旧路。有可用的未测单跳时，先用它恢复转发。
                if !candidates.iter().any(|c| self.alive(id, peer, c.path)) {
                    let single = self.direct_first(id, peer);
                    if candidates.is_empty() || single.is_some_and(|path| self.alive(id, peer, path)) {
                        return Proposal::Now(single, Why::Default);
                    }
                }
                peer.selector.latency(candidates, pick)
            }
        }
    }

    pub(super) fn select(&self, id: NodeId, peer: &mut PeerState, mode: RoutingMode, window: bool) -> Option<Why> {
        let current = peer.selector.current();
        let other = match mode {
            RoutingMode::DirectFirst => RoutingMode::LowestCost,
            RoutingMode::LowestCost => RoutingMode::DirectFirst,
        };
        peer.other_mode = Some(self.propose(id, peer, &peer.paths.candidates, other, &mut |_| 0).path(current));
        let proposal = self.propose(id, peer, &peer.paths.candidates, mode, &mut random_below);
        // 选路器按逻辑路径累计连胜。即使中继链没变，任一侧更换入口会话也必须重新计数。
        if window && let Proposal::Compare(target, _) = proposal {
            let connection = |path| match self.route_key(id, peer, path)? {
                RouteKey::Relay { via: Via::Udp(conn) | Via::Tcp(conn), .. } => Some(conn),
                _ => None,
            };
            let sessions = [current.and_then(connection), connection(target)];
            if sessions != peer.paths.comparison {
                peer.selector.clear();
                peer.paths.comparison = sessions;
            }
        }
        let from = current.and_then(|path| self.measured_at(peer, path));
        let to = match proposal {
            Proposal::Compare(path, _) => peer.paths.candidates.iter().find(|c| c.path == path).and_then(|c| c.quality.measured_at()),
            _ => None,
        };
        let why = peer.selector.apply(self.now, proposal, window, |path| if Some(path) == current { from } else { to });
        peer.quality.selected(why, peer.selector.current());
        why
    }

    fn automatic(&self, id: NodeId, peer: &PeerState, candidates: &[Candidate], pick: &mut dyn FnMut(usize) -> usize) -> Proposal {
        let current = peer.selector.current();
        let direct = candidates.iter().find(|c| matches!(c.path, PathId::Direct(_)));
        let fallback = self.default_route(id, peer, candidates, current);
        let broken = current.is_none_or(|p| !self.alive(id, peer, p));
        let mut immediate = broken.then_some(fallback);
        if let Some(PathId::Relays(path)) = current {
            let start = super::route::relay_in_use(peer, self.now).is_none();
            // TCP 会话可能在启动宽限期后才建立。建路时一旦能直接交给对端的会话，
            // 就不再经第三方绕行。已按质量选出的路径仍按正常门槛比较。
            let endpoint = |relay| relay == id || relay == self.shared.me;
            let shortcut = !peer.quality.compared
                && matches!(fallback, Some(PathId::Relays(p)) if p.as_slice().len() == 1
                    && (path.as_slice().len() > 1 || (!endpoint(path.first()) && endpoint(p.first()))));
            if (start || shortcut || (!peer.quality.compared && direct.is_some()))
                && fallback != current
                && fallback.is_some_and(|p| !self.overloaded(p))
                && !current.is_some_and(|p| self.overloaded(p))
            {
                immediate = Some(fallback);
            }
        }
        let auto = Automatic { immediate, healthy: peer.quality.healthy(peer, self.now), overloaded: &|p| self.overloaded(p) };
        peer.selector.automatic(candidates, &auto, pick)
    }
}
