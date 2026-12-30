//! 保持业务走直连，沿一条有希望的中继路径交替复核大小包。
//! 对端自行选择回程，普通 PONG 只能佐证可达性和往返耗时，无法区分去程和回程的丢包。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use i3t_crypto::NodeKey;
use i3t_proto::NodeId;
use i3t_proto::probe::{Ping, Size};
use i3t_proto::session::Nonce;

use super::route::RouteKey;
use crate::budget::Budget;
use crate::table::{Hop, Shared, send_frame_via};
use crate::timing::PROBE_TIMEOUT_MAX;

// 每个评估窗口都有机会收到新样本。两次探测的间隔也要大于等待应答的最长时间。
const INTERVAL: Duration = Duration::from_secs(3);
const FRESH: Duration = Duration::from_secs(10);

/// 收包时可区分直连和中继回程。普通 PONG 没有携带完整的回程信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReturnPath {
    Direct(SocketAddr),
    Relayed,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    at: Instant,
    rtt: Duration,
    via: ReturnPath,
}

#[derive(Debug, Default)]
pub(super) struct Standby {
    route: Option<RouteKey>,
    last_try: Option<Instant>,
    pending: Option<(Nonce, Instant)>,
    size: Size,
    // 只有收到有效应答才交替大小。超时清空两次记录，避免小包成功掩盖大包丢失。
    previous: Option<Sample>,
    latest: Option<Sample>,
}

impl Standby {
    pub(super) fn poll(&mut self, target: Option<(RouteKey, Hop)>, sender: (&Shared, &NodeKey, NodeId), now: Instant, budget: &mut Budget) {
        let route = target.as_ref().map(|(route, _)| *route);
        if route != self.route || self.expired(now) {
            // 换路或停测后，旧应答不能验证新候选。切换目标也不能绕过探测间隔。
            *self = Self { route, last_try: self.last_try, ..Self::default() };
        }
        let Some((RouteKey::Relay { .. }, hop)) = target else { return };
        if self.last_try.is_some_and(|at| now.saturating_duration_since(at) < INTERVAL) || !budget.take(now) {
            return;
        }
        self.last_try = Some(now);
        let (shared, key, dst) = sender;
        let nonce: Nonce = i3t_underlay::random_bytes();
        let message = Ping::signed_message(shared.me, dst, &nonce);
        let signature = *key.sign(self.size.ping_purpose(), &message).as_bytes();
        let ping = Ping { size: self.size, src: shared.me, dst, nonce, signature };
        if send_frame_via(shared, dst, &hop, &ping.to_bytes()) {
            self.pending = Some((nonce, now));
        }
    }

    pub(super) fn target(&self) -> Option<RouteKey> {
        self.route
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        self.pending.is_some_and(|(_, sent)| now.saturating_duration_since(sent) >= PROBE_TIMEOUT_MAX)
    }

    pub(super) fn expected_size(&self, nonce: &Nonce, now: Instant) -> Option<Size> {
        let (pending, sent) = self.pending?;
        (pending == *nonce && now >= sent && !self.expired(now)).then_some(self.size)
    }

    /// 调用方已核对本轮随机数、包大小、来源和签名。
    pub(super) fn answered(&mut self, via: ReturnPath, now: Instant) {
        let Some((_, sent)) = self.pending.take() else { return };
        self.previous = self.latest;
        self.latest = Some(Sample { at: now, rtt: now.saturating_duration_since(sent), via });
        self.size = self.size.alternate();
    }

    /// 样本不足时继续等。收齐大小包后，回程要一致，实测耗时都不能超过直连。
    fn comparison(&self, now: Instant, direct_ms: f64) -> Option<bool> {
        let (previous, latest) = (self.previous?, self.latest?);
        if now < latest.at || now.checked_duration_since(previous.at)? > FRESH {
            return None;
        }
        Some(previous.via == latest.via && previous.rtt.max(latest.rtt).as_secs_f64() * 1000.0 <= direct_ms)
    }

    /// 对端先切换时，大小包的回程可能不同。若没有其他候选，继续采样即可。
    pub(super) fn should_defer(&self, now: Instant, direct_ms: f64, has_alternative: impl FnOnce() -> bool) -> bool {
        self.expired(now) || (self.comparison(now, direct_ms) == Some(false) && has_alternative())
    }

    pub(super) fn confirmed(&self, route: RouteKey, now: Instant, direct_ms: f64) -> Option<Instant> {
        (self.route == Some(route) && !self.expired(now) && self.comparison(now, direct_ms)?).then_some(self.latest?.at)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use i3t_crypto::Signature;
    use i3t_proto::Datagram;
    use i3t_proto::datagram::{RelayHeader, RelayPath};
    use i3t_proto::probe::Pong;
    use i3t_underlay::UdpPort;
    use tokio::net::UdpSocket;

    use super::*;
    use crate::control::{Control, Via};
    use crate::direct::Action;
    use crate::table::{FrameHeader, RelaySlot};

    const MS: Duration = Duration::from_millis(1);

    fn node(id: u32) -> NodeId {
        NodeId::new(id).unwrap()
    }

    fn route(via: Via) -> RouteKey {
        RouteKey::Relay { path: RelayPath::new(&[node(3)]).unwrap(), via }
    }

    fn shared() -> Arc<Shared> {
        let port = UdpPort::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        Shared::for_tests(node(1), Arc::new(port), 16).0
    }

    #[test]
    fn a_slow_responsive_candidate_releases_the_standby_slot_after_a_full_pair() {
        let now = Instant::now();
        let mut standby = Standby { route: Some(route(Via::Local)), ..Standby::default() };
        standby.pending = Some(([1; 8], now));
        standby.answered(ReturnPath::Relayed, now + 260 * MS);
        assert!(!standby.should_defer(now + INTERVAL, 240.0, || true));
        standby.pending = Some(([2; 8], now + INTERVAL));
        let end = now + INTERVAL + 260 * MS;
        standby.answered(ReturnPath::Relayed, end);
        assert!(standby.should_defer(end, 240.0, || true));
        assert!(!standby.should_defer(end, 240.0, || false));
        assert_eq!(standby.confirmed(route(Via::Local), end, 240.0), None);
        assert!(!standby.should_defer(end, 270.0, || true));
    }

    #[tokio::test]
    async fn probes_follow_the_candidate_without_refreshing_traffic_or_bypassing_limits() {
        let shared = shared();
        let key = NodeKey::generate().unwrap();
        let sender = (&*shared, &key, node(2));
        let relay = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = relay.local_addr().unwrap();
        let slot = RelaySlot::new(node(3));
        let header = RelayHeader { src: shared.me, dst: node(2) };
        let target =
            || Some((route(Via::Udp(addr)), Hop::RelayUdp { relay: Arc::clone(&slot), addr, header: FrameHeader::single(header) }));
        let mut standby = Standby::default();
        let now = Instant::now();
        let mut budget = Budget::new(0.0, 2.0, now);
        standby.poll(target(), sender, now, &mut budget);
        let mut buf = [0; 1400];
        let n = tokio::time::timeout(Duration::from_secs(2), relay.recv(&mut buf)).await.unwrap().unwrap();
        let Ok(Datagram::Relayed { header: got, packet }) = Datagram::parse(&buf[..n]) else { panic!("应经指定中继发送") };
        assert_eq!(got, header);
        let ping = Ping::parse(packet).unwrap();
        assert_eq!((ping.src, ping.dst, ping.size), (shared.me, node(2), Size::Large));
        let message = Ping::signed_message(ping.src, ping.dst, &ping.nonce);
        i3t_crypto::verify(&key.public(), ping.size.ping_purpose(), &message, &Signature::from_bytes(ping.signature)).unwrap();
        assert_eq!(standby.expected_size(&ping.nonce, now + MS), Some(Size::Large));
        assert_eq!(slot.last_tx.elapsed(&shared.clock), None);
        standby.answered(ReturnPath::Relayed, now + MS);
        standby.poll(target(), sender, now + INTERVAL - MS, &mut budget);
        assert!(standby.pending.is_none());
        standby.poll(target(), sender, now + INTERVAL, &mut budget);
        assert_eq!(standby.size, Size::Small);
        assert!(standby.pending.is_some());
        standby.answered(ReturnPath::Relayed, now + INTERVAL + MS);
        standby.poll(target(), sender, now + 2 * INTERVAL, &mut budget);
        assert!(standby.pending.is_none(), "额度耗尽，不能再发");
        let mut budget = Budget::new(1.0, 1.0, now);
        standby.poll(Some((route(Via::Local), Hop::Local)), sender, now + 2 * INTERVAL, &mut budget);
        assert!(standby.pending.is_none(), "本地中继不存在，未发送不能计超时");
        assert!(standby.latest.is_none(), "切换中继会话不能沿用原来的应答");
        standby.poll(None, sender, now + 3 * INTERVAL, &mut budget);
        assert_eq!(standby.route, None);
    }

    #[tokio::test]
    async fn only_valid_signed_answers_with_a_consistent_return_path_confirm_a_candidate() {
        let peer_key = NodeKey::generate().unwrap();
        let netmap = serde_json::from_value(serde_json::json!({
            "version": 1,
            "network": { "name": "test", "domain": "test.i3t", "cidr": "10.66.0.0/16" },
            "me": { "id": 1, "name": "me", "virtual_ip": "10.66.0.1" },
            "peers": [{ "id": 2, "key": peer_key.public(), "name": "n2", "virtual_ip": "10.66.0.2", "inbound": true, "outbound": true }],
        }))
        .unwrap();
        let mut control = Control::new(shared(), Arc::new(NodeKey::generate().unwrap()), Arc::new(netmap), vec![]);
        let peer = node(2);
        let addr = "203.0.113.7:20330".parse().unwrap();
        let direct = &mut control.peers.get_mut(&peer).unwrap().direct;
        let start = Instant::now();
        let Some(Action::Ping { nonce, .. }) = direct.on_ping(addr, Size::Small, start) else { panic!() };
        let Some(Action::Ping { nonce, .. }) = direct.on_small_pong(addr, &nonce, start) else { panic!() };
        direct.on_large_pong(addr, &nonce, start + MS).unwrap();
        let candidate = route(Via::Tcp(8));
        let prepare = |ctrl: &mut Control, seq: u8, at: Instant| {
            let standby = &mut ctrl.peers.get_mut(&peer).unwrap().standby;
            let nonce = [seq; 8];
            standby.route = Some(candidate);
            standby.pending = Some((nonce, at));
            let observed = "0.0.0.0:0".parse().unwrap();
            let msg = Pong::signed_message(peer, node(1), &nonce, observed);
            let signature = *peer_key.sign(standby.size.pong_purpose(), &msg).as_bytes();
            Pong { size: standby.size, src: peer, dst: node(1), nonce, observed, signature }
        };
        let now = start + INTERVAL;
        let first = prepare(&mut control, 1, now);
        let at = now + 90 * MS;
        control.on_path_pong(peer, &Pong { nonce: [2; 8], ..first }, at);
        control.on_path_pong(peer, &Pong { signature: [0; 64], ..first }, at);
        control.on_path_pong(peer, &Pong { size: Size::Small, ..first }, at);
        let mut wrong = Pong { observed: addr, ..first };
        let msg = Pong::signed_message(peer, node(1), &wrong.nonce, wrong.observed);
        wrong.signature = *peer_key.sign(wrong.size.pong_purpose(), &msg).as_bytes();
        control.on_path_pong(peer, &wrong, at);
        control.on_pong("203.0.113.8:20330".parse().unwrap(), &first, at);
        assert!(control.peers[&peer].standby.latest.is_none());
        control.on_path_pong(peer, &first, at);
        assert_eq!(control.peers[&peer].standby.confirmed(candidate, at, 100.0), None, "只有一个样本");
        let second = prepare(&mut control, 2, now + INTERVAL);
        assert_eq!(second.size, Size::Small);
        control.on_pong(addr, &second, at + INTERVAL);
        assert_eq!(control.peers[&peer].standby.confirmed(candidate, at + INTERVAL, 100.0), None, "回程不同");
        let standby = &control.peers[&peer].standby;
        assert!(!standby.should_defer(at + INTERVAL, 100.0, || false), "只有一个候选时要继续复核");
        assert!(standby.should_defer(at + INTERVAL, 100.0, || true), "有其他候选时让出探测机会");
        let third = prepare(&mut control, 3, now + 2 * INTERVAL);
        let latest = now + 2 * INTERVAL + 80 * MS;
        control.on_pong(addr, &third, latest);
        let standby = &control.peers[&peer].standby;
        assert_eq!(standby.confirmed(candidate, latest, 100.0), Some(latest));
        assert_eq!(standby.confirmed(candidate, latest, 85.0), None, "两种大小都不能比直连慢");
        assert_eq!(standby.confirmed(route(Via::Tcp(9)), latest, 100.0), None);
        assert_eq!(standby.confirmed(candidate, latest + FRESH, 100.0), None, "较早的样本过期了");
        assert_eq!(control.peers[&peer].direct.last_answer(), Some(start + MS), "备选探测不刷新直连保活");
        let fourth = prepare(&mut control, 4, now + 3 * INTERVAL);
        let late = now + 3 * INTERVAL + PROBE_TIMEOUT_MAX;
        control.on_pong(addr, &fourth, late);
        assert_eq!(control.peers[&peer].standby.confirmed(candidate, late, 100.0), None, "超时使原来的证据失效");
    }
}
