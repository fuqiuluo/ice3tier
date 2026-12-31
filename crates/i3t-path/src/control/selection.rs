//! 从此刻的候选和证据里决定走哪条路。诊断和实际选路用同一套规则，只有提交建议时才推进连续观察和停留计时。

use std::time::Instant;

use i3t_model::control::RouteHint;
use i3t_model::netmap::RoutingMode;
use i3t_proto::NodeId;

use super::ledger::Loss;
use super::route::View;
use super::{PeerState, random_below};
use crate::routing::{Automatic, Candidate, Detour, Measured, PathId, PathQuality, Proposal, Reliable, Why};
use crate::timing::EVIDENCE_TTL;

impl View<'_> {
    /// 把账本里属于各条候选此刻身份的证据写到候选上。首跳保活和挂靠报告可以估价，不能确认完整的备选转发链。
    /// 路中断过、又重新成为候选的，只认那之后测的。
    pub(super) fn assess(&self, id: NodeId, peer: &PeerState, candidates: &mut [Candidate]) {
        let now = self.now;
        let link = peer.direct.link();
        let direct = candidates.iter().find(|c| matches!(c.path, PathId::Direct(_)));
        let limit = direct.map(Candidate::rtt_ms);
        let direct = direct.and_then(|c| self.identity(id, peer, c.path));
        for c in candidates {
            c.quality = PathQuality::default();
            if matches!(c.path, PathId::Direct(_)) {
                c.quality.measured = self.direct_answer(peer).map(|at| Measured { at, no_slower: true });
                continue;
            }
            let Some(key) = self.identity(id, peer, c.path) else { continue };
            if !c.settled || peer.ledger.blocked(key, now) || !self.alive(id, peer, c.path) {
                continue;
            }
            let Some(since) = peer.paths.present_since(c.path) else { continue };
            let loss = direct.and_then(|direct| peer.ledger.loss(key, direct, now)).filter(|loss| loss.at >= since);
            c.quality.lossier = loss.is_some_and(|loss| loss.direct_is_reliable());
            c.quality.reliable =
                loss.filter(Loss::relay_is_reliable).map(|loss| Reliable { direct_lost: loss.direct_lost, relay_lost: loss.relay_lost });
            if peer.ledger.answered_since(key).is_none_or(|at| at < since) {
                continue;
            }
            c.quality.measured = peer
                .ledger
                .confirmed(key, now, f64::INFINITY, link)
                .map(|at| Measured { at, no_slower: limit.is_some_and(|limit| peer.ledger.confirmed(key, now, limit, link).is_some()) });
        }
    }

    /// 直连最近一次按时的回答，太久以前的不算。
    fn direct_answer(&self, peer: &PeerState) -> Option<Instant> {
        peer.direct.last_answer().filter(|at| self.now.saturating_duration_since(*at) <= EVIDENCE_TTL)
    }

    /// 直连好到可以离开中继回去。
    ///
    /// 只看此刻的证据：最近有回答，没有在丢保活，并且丢包不多。局域网直连不看丢包。因为丢包离开的，要有成对复测证明恢复了；
    /// 别的情况下包列的统计就够，但样本不够时没看到丢包不等于没有丢包。
    fn direct_is_healthy(&self, id: NodeId, peer: &PeerState) -> bool {
        if peer.direct.in_doubt() || self.direct_answer(peer).is_none() {
            return false;
        }
        if peer.direct.is_lan_active() {
            return true;
        }
        let key = peer.direct.active().and_then(|(addr, _)| self.identity(id, peer, PathId::Direct(addr)));
        match key.and_then(|key| peer.ledger.latest_loss(key, self.now)) {
            Some(loss) => loss.direct_is_clean(),
            None => !matches!(peer.selector.detour(), Detour::Lossy { .. }) && peer.direct.loss_measured() && !peer.direct.loss_suspected(),
        }
    }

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
            RoutingMode::DirectFirst => {
                let fallback = self.default_route(id, peer, candidates, current);
                let auto = Automatic {
                    immediate: self.takes_default(id, peer, fallback).then_some(fallback),
                    healthy: self.direct_is_healthy(id, peer),
                    overloaded: &|path| self.overloaded(path),
                };
                peer.selector.automatic(candidates, &auto, pick)
            }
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

    /// 自动选路此刻是不是直接采用默认顺序选的 `fallback`，不和现在的路比较：现在的路不能走了，或者还在建路。
    ///
    /// 建路时直连一通就用。中继会话前后脚建立时，头一秒里按对端的顺序换到首选的那个；TCP 会话可能更晚才建立，
    /// 所以只要还没有按质量选过路，能直接交给对端的会话就取代经第三方的绕行。
    fn takes_default(&self, id: NodeId, peer: &PeerState, fallback: Option<PathId>) -> bool {
        let Some(current) = peer.selector.current().filter(|&path| self.alive(id, peer, path)) else { return true };
        let (PathId::Relays(old), Some(new)) = (current, fallback) else { return false };
        if fallback == Some(current) {
            return false;
        }
        let startup = peer.selector.detour() == Detour::Startup;
        let PathId::Relays(new) = new else { return startup };
        let endpoint = |relay| relay == id || relay == self.shared.me;
        let shorter = new.as_slice().len() == 1 && (old.as_slice().len() > 1 || (!endpoint(old.first()) && endpoint(new.first())));
        let settling = super::route::relay_in_use(peer, self.now).is_none();
        (settling || (startup && shorter)) && !self.overloaded(current) && !self.overloaded(PathId::Relays(new))
    }

    /// 换路状态里到点的、条件已经不在了的先退出来（见 [`Selector::review`](crate::routing::Selector::review)）。
    pub(super) fn review_detour(&self, id: NodeId, peer: &mut PeerState) {
        let pairing = self.mode == RoutingMode::DirectFirst && self.allow_direct && self.allow_relay && peer.quality_probes;
        let direct = peer.direct.active().and_then(|(addr, _)| self.identity(id, peer, PathId::Direct(addr)));
        let checked = direct.and_then(|direct| peer.ledger.latest_loss(direct, self.now)).map(|loss| loss.at);
        peer.selector.review(self.now, pairing, checked);
    }

    /// 让候选跟上此刻的情况，再从里面决定走哪条路。两步紧挨着：决定用的候选和账本永远是同一版，前面的超时也都处理过了。
    ///
    /// `window`：这一轮是不是一个评估窗口的开始。比较只在窗口开始时推进，窗口之间只处理必须马上换的。
    /// 什么都没有变就不重新决定。返回换路的原因。
    pub(super) fn decide(&self, id: NodeId, peer: &mut PeerState, window: bool) -> Option<Why> {
        if !self.refresh_paths(id, peer) {
            return None;
        }
        let why = self.select(id, peer, window);
        debug_assert!(peer.paths.is_current(&peer.ledger), "决定用的候选不是按现在的账本评估的");
        // 过载没有引起换路，就不能算到以后别的换路头上。
        if why.is_none() && self.mode == RoutingMode::DirectFirst && peer.hint == Some(RouteHint::RelayOverloaded) {
            peer.hint = None;
        }
        why
    }

    fn select(&self, id: NodeId, peer: &mut PeerState, window: bool) -> Option<Why> {
        let current = peer.selector.current();
        let other = match self.mode {
            RoutingMode::DirectFirst => RoutingMode::LowestCost,
            RoutingMode::LowestCost => RoutingMode::DirectFirst,
        };
        peer.other_mode = Some(self.propose(id, peer, &peer.paths.candidates, other, &mut |_| 0).path(current));
        let proposal = self.propose(id, peer, &peer.paths.candidates, self.mode, &mut random_below);
        let sides = match (current, proposal) {
            (Some(current), Proposal::Compare(target, _)) => {
                let measured = peer.paths.candidates.iter().find(|c| c.path == target).and_then(|c| c.quality.measured_at());
                self.identity(id, peer, current)
                    .zip(self.identity(id, peer, target))
                    .map(|(old, new)| [(old, self.measured_at(peer, current)), (new, measured)])
            }
            _ => None,
        };
        peer.selector.apply(self.now, &peer.paths.candidates, proposal, window, sides)
    }
}
