//! 在用路的端到端存活性。保活与候选比价使用不同的时钟。
//! 直连由 DirectPath 验证，本机中继复用会话采样，远端中继沿实际转发条目探测。
//! 探测没有回答只说明端到端不可用，不能据此推断某个方向的丢包率。

use std::time::{Duration, Instant};

use i3t_crypto::NodeKey;
use i3t_model::control::RouteHint;
use i3t_proto::session::Nonce;
use i3t_proto::{NodeId, probe};

use super::route::{RouteKey, Via, View};
use super::{LOCAL_PROBE_APART, PeerState};
use crate::routing::PathId;
use crate::table::{self, Hop, Shared};
use crate::timing::{MAX_TIMEOUTS, PROBE_INTERVAL, PROBE_TIMEOUT_MAX};

const BUSY: Duration = Duration::from_secs(1);
const HOLD: Duration = Duration::from_secs(20);

#[derive(Debug, Default)]
pub(super) struct Monitor {
    pub(super) pending: Option<(Nonce, Instant)>,
    pub(super) last_sent: Option<Instant>,
    pub(super) size: probe::Size,
    missed: u8,
    // 回答别人的请求有独立的限频，不受本端换路影响。
    pub(super) answered: Option<Instant>,
    // 保留刚离开的失败路径。相同中继链换了入口连接后是另一条路。
    held: Vec<(RouteKey, Instant)>,
}

impl Monitor {
    pub(super) fn reset(&mut self) {
        self.pending = None;
        self.last_sent = None;
        self.missed = 0;
        self.size = probe::Size::Large;
    }

    pub(super) fn rebound(&mut self, current: RouteKey) {
        let local = |key| matches!(key, RouteKey::Relay { via: Via::Local, .. });
        self.held.retain(|&(key, _)| !local(key));
        if local(current) {
            self.reset();
        }
    }

    pub(super) fn suspended(&self, route: RouteKey, now: Instant) -> bool {
        self.held.iter().any(|&(key, until)| route == key && now < until)
    }

    pub(super) fn held_path(&self, path: PathId, now: Instant, resolve: impl FnOnce() -> Option<RouteKey>) -> bool {
        self.held.iter().any(|(key, _)| key.path() == Some(path)) && resolve().is_some_and(|key| self.suspended(key, now))
    }

    pub(super) fn in_doubt(&self) -> bool {
        self.missed != 0
    }

    pub(super) fn confirmed(&mut self, route: RouteKey, pong: &probe::Pong) {
        self.size = pong.size.alternate();
        self.pending = None;
        self.missed = 0;
        self.held.retain(|&(key, _)| key != route);
    }

    fn expire(&mut self, route: RouteKey, now: Instant, timeout: Duration) -> bool {
        if self.pending.is_none_or(|(_, sent)| now.saturating_duration_since(sent) < timeout) {
            return false;
        }
        self.pending = None;
        self.missed += 1;
        if self.missed < MAX_TIMEOUTS {
            return false;
        }
        self.missed = 0;
        self.held.retain(|&(key, _)| key != route);
        self.held.push((route, now + HOLD));
        true
    }

    fn submitted(&mut self, nonce: Nonce, now: Instant) {
        self.pending = Some((nonce, now));
        self.last_sent = Some(now);
    }
}

fn send(shared: &Shared, key: &NodeKey, id: NodeId, hop: &Hop, nonce: Nonce, size: probe::Size) -> bool {
    let message = probe::Ping::signed_message(shared.me, id, &nonce);
    let signature = *key.sign(size.ping_purpose(), &message).as_bytes();
    table::send_frame_via(shared, id, hop, &probe::Ping { size, src: shared.me, dst: id, nonce, signature }.to_bytes())
}

impl View<'_> {
    /// 本批推进仅在已提交的在用探测上累计超时。无可用备选时仍保留原路并继续验证。
    pub(super) fn poll_health(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey, compare_local: bool) {
        let now = self.now;
        let active = peer.slot.is_active(&self.shared.clock);
        let route = peer.route;
        let held = peer.probe.held.len();
        peer.probe.held.retain(|&(_, until)| now < until);
        peer.paths.changed |= peer.probe.held.len() != held;
        // 备选可能在刚刚完成换路的窗口里又发过一包，下一次保活不能撞上对端验签限频。
        let apart = |at: Option<Instant>| at.is_none_or(|at| now.saturating_duration_since(at) >= LOCAL_PROBE_APART);
        let standby_clear = apart(peer.standby.last_try());
        let local = matches!(route, RouteKey::Relay { via: Via::Local, .. });
        if let RouteKey::Relay { path, .. } = route
            && active
            // 对端就是首跳时，RelayLink 的保活已覆盖整条路径。
            && path.as_slice() != [id]
        {
            let multi = path.as_slice().len() > 1;
            let timeout = if multi { BUSY } else { PROBE_TIMEOUT_MAX };
            if peer.probe.expire(route, now, timeout) {
                // 过载时普通探测也会被限速。已有明确的过载通告时保留这个更具体的原因。
                peer.hint =
                    Some(if self.overloaded(PathId::Relays(path)) { RouteHint::RelayOverloaded } else { RouteHint::PathProbeSilent });
                peer.quality.forwarding_failed(route, now);
                peer.selector.clear();
            }
            // 单跳在丢包期间也维持五秒间隔，避免向已饱和的中继追加密集重试。
            // 多跳沿用原有的快速故障检测。
            let busy = multi && (peer.probe.in_doubt() || peer.slot.last_tx.within(&self.shared.clock, BUSY));
            let interval = if busy { BUSY } else { PROBE_INTERVAL };
            if !local
                && standby_clear
                && apart(peer.paths.local.last_sent())
                && peer.probe.pending.is_none()
                && peer.probe.last_sent.is_none_or(|at| now.saturating_duration_since(at) >= interval)
                && let Some((resolved, hop)) = self.resolve(id, peer, PathId::Relays(path))
                && resolved == route
            {
                let nonce = i3t_underlay::random_bytes();
                // 本地队列满时只限频重试，不记一次路径超时。
                peer.probe.last_sent = Some(now);
                if send(self.shared, key, id, &hop, nonce, peer.probe.size) {
                    peer.probe.submitted(nonce, now);
                }
            }
        } else {
            peer.probe.reset();
        }

        // 在用的本机会话只发一份探测，同时提供 RTT 和存活证据。
        let can_sample = standby_clear && peer.probe.pending.is_none() && apart(peer.probe.last_sent);
        let competing = (self.allow_direct && peer.direct.active().is_some()) || peer.paths.candidates.len() > 1;
        let wanted = self.allow_relay
            && active
            && can_sample
            && (local || self.needs_local_probe(id, peer) || (compare_local && competing && self.local_session(id)));
        if let Some(nonce) = peer.paths.local.poll(now, wanted, PROBE_INTERVAL)
            && send(self.shared, key, id, &Hop::Local, nonce, peer.paths.local.size())
            && local
        {
            peer.probe.size = peer.paths.local.size();
            peer.probe.submitted(nonce, now);
        }
    }
}
