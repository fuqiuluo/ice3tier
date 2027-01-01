//! 在用的路还通不通，以及本机会话的采样。
//!
//! 直连由 [`DirectPath`](crate::direct::DirectPath) 自己验证。经中继的路沿实际的转发条目发端到端探测，在用的是本节点自己的
//! relay 时和采样共用同一份探测。探测没有回答只说明这条路端到端不通，不能据此推断某个方向的丢包率。

use std::time::{Duration, Instant};

use i3t_crypto::NodeKey;
use i3t_model::control::RouteHint;
use i3t_model::netmap::RoutingMode;
use i3t_proto::session::Nonce;
use i3t_proto::{NodeId, probe};

use super::PeerState;
use super::pacer::Stream;
use super::route::{RouteKey, View};
use crate::identity::{Generation, Key, LinkId};
use crate::routing::PathId;
use crate::table::{self, Hop};
#[cfg(test)]
use crate::timing::Wait;
use crate::timing::{MAX_TIMEOUTS, PROBE_INTERVAL, PROBE_TIMEOUT_MAX};

const BUSY: Duration = Duration::from_secs(1);

/// 在用的那条路，和它从哪一代起没有断过。此刻走不通、又没有别的路可走时，它照样在用，只是没有第二项。
pub(super) type Watched = (Key, Option<Generation>);

/// 在验证的那条路：换了路、重建了会话、换了网、中断过，都从头数，在等的也不算了。证据作废不算中断，不然它暂停一条路，
/// 又会因为暂停而从头来。
#[derive(Debug, Default)]
pub(super) struct Monitor {
    watched: Option<Watched>,
    flight: Option<(Nonce, Instant)>,
    size: probe::Size,
    missed: u8,
}

impl Monitor {
    /// 返回要不要马上验证：换了一条路、或者连接换了才要。只是中断过的照常按间隔来，relay 一直在拒绝时不能越拒绝发得越快。
    fn watch(&mut self, watched: Option<Watched>) -> bool {
        let key = |watched: Option<Watched>| watched.map(|(key, _)| key);
        let moved = key(self.watched) != key(watched);
        if self.watched != watched {
            *self = Self { watched, ..Self::default() };
        }
        moved
    }

    pub(super) const fn watched(&self) -> Option<Watched> {
        self.watched
    }

    pub(super) const fn in_doubt(&self) -> bool {
        self.missed != 0
    }

    const fn is_idle(&self) -> bool {
        self.flight.is_none()
    }

    pub(super) fn expected_size(&self, nonce: &Nonce) -> Option<probe::Size> {
        self.flight.is_some_and(|(flight, _)| flight == *nonce).then_some(self.size)
    }

    /// 在等的探测得到了验过签名的回答。
    pub(super) fn confirmed(&mut self) {
        self.flight = None;
        self.missed = 0;
        self.size = self.size.alternate();
    }

    #[cfg(test)]
    pub(super) fn waits(&self) -> Option<Wait> {
        let Self { watched, flight, size: _, missed: _ } = self;
        let (_, sent) = (*flight)?;
        Some(Wait::from("在用的路的验证", sent, patience(watched.expect("没有在验证的路，却在等应答").0)))
    }

    /// 在等的探测超时了没有。连续 [`MAX_TIMEOUTS`] 次时返回 `true`。
    fn expire(&mut self, now: Instant, timeout: Duration) -> bool {
        if self.flight.take_if(|(_, sent)| now.saturating_duration_since(*sent) >= timeout).is_none() {
            return false;
        }
        self.missed += 1;
        if self.missed < MAX_TIMEOUTS {
            return false;
        }
        self.missed = 0;
        true
    }
}

impl View<'_> {
    /// 沿 `hop` 发一个端到端探测。返回有没有交给首跳。
    pub(super) fn send_ping(&self, id: NodeId, key: &NodeKey, hop: &Hop, nonce: Nonce, size: probe::Size) -> bool {
        let message = probe::Ping::signed_message(self.shared.me, id, &nonce);
        let signature = *key.sign(size.ping_purpose(), &message).as_bytes();
        table::send_frame_via(self.shared, id, hop, &probe::Ping { size, src: self.shared.me, dst: id, nonce, signature }.to_bytes())
    }

    /// 在用的中继路此刻的身份。没有业务、走着直连时没有。
    pub(super) fn in_use(&self, id: NodeId, peer: &PeerState) -> Option<Watched> {
        let RouteKey::Relay { path, .. } = peer.route else { return None };
        // 对端就是首跳时，到它的会话自己的保活已经覆盖了整条路。
        if path.as_slice() == [id] || !peer.slot.is_active(&self.shared.clock) {
            return None;
        }
        let path = PathId::Relays(path);
        if self.route_key(id, peer, path) != Some(peer.route) {
            return None;
        }
        Some((self.identity(id, peer, path)?, self.unbroken(id, peer, path)))
    }

    fn watch(&self, id: NodeId, peer: &mut PeerState) -> Option<Key> {
        let watched = self.in_use(id, peer);
        if peer.health.watch(watched) {
            peer.pacer.hurry(Stream::InUse);
        }
        watched.map(|(key, _)| key)
    }

    /// 等得太久的探测算超时。在选路之前做：在用的路刚被判定不通，这一轮就要换。
    ///
    /// 只有已经发出去的探测才累计超时。没有别的路可走时在用的路照样用，同时继续验证。
    pub(super) fn expire_health(&self, id: NodeId, peer: &mut PeerState) {
        let now = self.now;
        if let Some(watched) = self.watch(id, peer)
            && peer.health.expire(now, patience(watched))
        {
            peer.ledger.suspend(watched, now);
            // 过载时普通探测也会被限速。已有明确的过载通告时保留这个更具体的原因。
            let overloaded = self.overloaded(watched.path);
            peer.hint = Some(if overloaded { RouteHint::RelayOverloaded } else { RouteHint::PathProbeSilent });
        }
        let local = self.local_key(id, peer);
        if let Some(basis) = peer.local.expire(local, now).filter(|&basis| self.current(id, peer, basis)) {
            peer.ledger.unanswered(basis.key, now);
        }
    }

    /// 发下一个探测。在选路之后做：换了路就马上验证新的这一条。
    pub(super) fn send_health(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey) {
        let now = self.now;
        let watched = self.watch(id, peer);
        if let Some(watched) = watched {
            let multi = is_chain(watched);
            // 单跳在丢包期间也维持五秒间隔，避免向已饱和的中继追加密集重试。多跳要更快发现故障。
            let busy = multi && (peer.health.in_doubt() || peer.slot.last_tx.within(&self.shared.clock, BUSY));
            if !matches!(watched.link, LinkId::Local(_))
                && peer.health.is_idle()
                && peer.pacer.ready(Stream::InUse, if busy { BUSY } else { PROBE_INTERVAL }, now)
                && let Some((_, hop)) = self.resolve(id, peer, watched.path)
            {
                // 本地队列满时只按间隔重试，不算一次路径超时。
                peer.pacer.sent(Stream::InUse, now);
                let nonce = i3t_underlay::random_bytes();
                if self.send_ping(id, key, &hop, nonce, peer.health.size) {
                    peer.health.flight = Some((nonce, now));
                }
            }
        }

        let Some(local) = self.local_key(id, peer) else { return };
        let in_use = watched == Some(local);
        let competing = (self.allow_direct && peer.direct.active().is_some()) || peer.paths.candidates.len() > 1;
        let compared = self.mode == RoutingMode::LowestCost || matches!(peer.policy_route, RouteKey::Relay { .. });
        let active = peer.slot.is_active(&self.shared.clock);
        let wanted = active && (in_use || self.needs_local_probe(id, peer) || (compared && competing));
        if !wanted || !peer.health.is_idle() || !peer.pacer.ready(Stream::Local, PROBE_INTERVAL, now) {
            return;
        }
        let basis = self.basis(id, peer, local.path);
        let Some(nonce) = peer.local.ask(local, basis, now) else { return };
        peer.pacer.sent(Stream::Local, now);
        let size = peer.local.size();
        if !self.send_ping(id, key, &Hop::Local, nonce, size) {
            peer.local.unsent();
        } else if in_use {
            peer.health.flight = Some((nonce, now));
            peer.health.size = size;
        }
    }
}

/// 验证一条路的探测等多久算超时。
fn patience(key: Key) -> Duration {
    if is_chain(key) { BUSY } else { PROBE_TIMEOUT_MAX }
}

/// 经不止一个 relay。
fn is_chain(key: Key) -> bool {
    matches!(key.path, PathId::Relays(path) if path.as_slice().len() > 1)
}

#[cfg(test)]
mod tests {
    use i3t_proto::datagram::RelayPath;

    use super::*;
    use crate::identity::Uplink;

    #[test]
    fn three_timeouts_in_a_row_on_the_same_identity_suspend_it() {
        let start = Instant::now();
        let key = |link| {
            let path = PathId::Relays(RelayPath::new(&[NodeId::new(3).unwrap()]).unwrap());
            Some((Key { path, link: LinkId::Remote(link), uplink: Uplink(0) }, Some(Generation::default())))
        };
        let mut monitor = Monitor::default();
        assert!(monitor.watch(key(1)) && !monitor.watch(key(1)));
        let miss = |monitor: &mut Monitor, at: Instant| {
            monitor.flight = Some(([1; 8], at));
            assert!(!monitor.expire(at + BUSY / 2, BUSY));
            monitor.expire(at + BUSY, BUSY)
        };
        assert!(!miss(&mut monitor, start) && monitor.in_doubt());
        assert!(!miss(&mut monitor, start + BUSY));
        monitor.flight = Some(([2; 8], start));
        assert_eq!(monitor.expected_size(&[2; 8]), Some(probe::Size::Large));
        monitor.confirmed();
        assert!(!monitor.in_doubt() && monitor.expected_size(&[2; 8]).is_none());
        assert_eq!(monitor.size, probe::Size::Small, "大小包交替");
        assert!(!miss(&mut monitor, start) && !miss(&mut monitor, start));
        assert!(monitor.watch(key(2)), "重建了会话，从头数");
        assert!(!monitor.in_doubt());
        assert!(!miss(&mut monitor, start) && !miss(&mut monitor, start) && miss(&mut monitor, start));
        assert!(!monitor.in_doubt(), "暂停之后重新开始数");

        assert!(!miss(&mut monitor, start) && !miss(&mut monitor, start));
        let [interrupted, refused] = [Some(Generation::next()), None].map(|since| key(2).map(|(key, _)| (key, since)));
        for watched in [interrupted, refused] {
            monitor.flight = Some(([3; 8], start));
            assert!(!monitor.watch(watched), "中断过：不因此提前发下一个");
            assert!(!monitor.in_doubt() && monitor.is_idle(), "之前发的说的是断开以前");
        }
    }
}
