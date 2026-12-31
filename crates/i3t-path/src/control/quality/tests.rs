use std::io::IoSliceMut;
use std::sync::Arc;

use i3t_model::netmap::{Attachment, Relay};
use i3t_proto::datagram::RelayPath;
use i3t_proto::probe::{Frame, Size};
use i3t_underlay::{RecvMeta, UdpPort};
use tokio::net::UdpSocket;

use super::*;
use crate::control::scheduler::MAX_ROUNDS;
use crate::control::{Ctrl, Inbound};
use crate::direct::Action;
use crate::table::Shared;

const MS: Duration = Duration::from_millis(1);

fn node(id: u32) -> NodeId {
    NodeId::new(id).unwrap()
}

fn relay() -> RouteKey {
    RouteKey::Relay { path: RelayPath::new(&[node(3)]).unwrap(), via: Via::Tcp(7) }
}

fn request(round: u64, seq: u8, relayed: bool) -> QualityProbe {
    QualityProbe { src: node(1), dst: node(2), round, seq, relayed, received: None, signature: [0; 64] }
}

#[test]
fn waiting_peers_get_the_next_slots_before_recently_finished_peers() {
    // 前两批各占满六个名额。第二批结束时第一批的冷却已经结束，不能再挤掉第十三个对端。
    let start = Instant::now();
    let mut reviews: Vec<_> = (1..=13).map(|id| (node(id), Review::new(start))).collect();
    let mut batches = Vec::new();
    for batch in 0..3 {
        let now = start + batch * (MIN_DWELL + Duration::from_secs(1));
        let mut scheduler = Scheduler::new(now);
        for (id, review) in &mut reviews {
            if review.running() {
                review.finish(now);
            }
            scheduler.account(*id, review.running(), review.waiting_since, None);
        }
        let mut started = Vec::new();
        for (id, review) in &mut reviews {
            if review.retry.is_some_and(|retry| now < retry) {
                continue;
            }
            if scheduler.start(*id) {
                review.waiting_since = None;
                review.outgoing = Some(Outgoing::new(relay(), now));
                started.push(*id);
            } else {
                review.waiting_since.get_or_insert(now);
            }
        }
        assert_eq!(started.len(), MAX_ROUNDS);
        batches.push(started);
    }
    assert!(!batches[0].contains(&node(13)) && !batches[1].contains(&node(13)));
    assert!(batches[2].contains(&node(13)));
}

#[tokio::test]
async fn a_short_pin_and_a_path_reset_preserve_the_receivers_quiet_period() {
    use crate::diag::{Pin, TestPath};

    let key = Arc::new(NodeKey::generate().unwrap());
    let other = Arc::new(NodeKey::generate().unwrap());
    let mut a = control(1, Arc::clone(&key), 2, &other);
    let b = control(2, other, 1, &key);
    let start = Instant::now();
    verify_direct(&mut a, &b, start);
    let id = node(2);
    a.peers[&id].slot.last_demand.touch(&a.shared.clock);
    a.update_routes(start + MS, true);
    let mut outgoing = Outgoing::new(relay(), start + MS);
    outgoing.seq = 1;
    let mut incoming = Incoming { id: outgoing.id, started: start, last: start, seen: [1, 1] };
    a.peers.get_mut(&id).unwrap().quality.outgoing = Some(outgoing);
    let pinned = start + 2 * MS;
    a.pin(id, Pin { id: 1, path: TestPath::Direct, until: pinned + EVAL_WINDOW }, pinned);
    a.update_routes(pinned, false);
    let retry = a.peers[&id].quality.retry.unwrap();
    assert!(!a.peers[&id].quality.running());
    let resumed = pinned + EVAL_WINDOW;
    a.unpin(id, 1);
    a.peers.get_mut(&id).unwrap().quality.reset_path(resumed);
    assert_eq!(a.peers[&id].quality.retry, Some(retry));
    incoming.last = pinned + PROBE_TIMEOUT_MAX;
    let first = request(incoming.id ^ 1, 0, false);
    assert_eq!(incoming.record(&first, resumed), None);
    assert_eq!(incoming.record(&first, retry), Some(1), "第一对样本必须能计入新的一轮");
}

#[test]
fn records_each_sequence_once_per_path_and_excludes_queries_from_the_count() {
    let start = Instant::now();
    let mut input = Incoming { id: 11, started: start, last: start, seen: [0; 2] };
    let mut put = |seq, relayed| input.record(&request(11, seq, relayed), start);
    let last = 1u64 << (COUNT - 1);
    assert_eq!(put(COUNT - 1, false), Some(last));
    assert_eq!(put(0, false), Some(last | 1), "先到的高序号仍保留");
    assert_eq!(put(0, false), None, "重复样本");
    assert_eq!(put(0, true), Some(1), "两条路各收一次");
    assert_eq!(put(COUNT, false), Some(last | 1));
    assert_eq!(put(COUNT, false), None, "同一查询不重复回答");
    assert_eq!(put(COUNT, true), Some(1));
    assert_eq!(put(1, false), Some(last | 3), "第一次查询后又有样本到达");
    assert_eq!(put(QualityProbe::SEQUENCES - 1, false), Some(last | 3));
}

#[test]
fn stale_probes_and_foreign_queries_cannot_replace_the_active_round() {
    let start = Instant::now();
    let mut input = Incoming { id: 11, started: start, last: start, seen: [1, 2] };
    assert_eq!(input.record(&request(10, 2, true), start + MS), None);
    let recent = start + MIN_DWELL;
    assert_eq!(input.record(&request(11, 2, false), recent), Some(5));
    assert_eq!(input.record(&request(10, 2, true), recent + MS), None, "复测还在进行，上一轮的迟到样本不能抹掉本轮记录");
    assert_eq!(input.last, recent);
    let later = start + ROUND_LIMIT + MS;
    assert_eq!(input.record(&request(11, 3, false), later), None);
    assert_eq!(input.record(&request(12, COUNT, true), later), None);
    assert_eq!((input.id, input.seen), (11, [5, 2]));
    assert_eq!(input.record(&request(12, 4, true), later), Some(16));
    assert_eq!((input.id, input.seen), (12, [0, 16]));
    assert_eq!(input.record(&request(11, COUNT, false), later), None);
}

#[test]
fn feedback_must_answer_an_outstanding_query_for_the_right_path_and_round() {
    let start = Instant::now();
    let mut round = Outgoing::new(relay(), start);
    let answer = QualityProbe { src: node(2), dst: node(1), received: Some(MASK), ..request(round.id, COUNT, false) };
    round.seq = COUNT;
    assert!(!round.expects(&answer, start), "还没发查询");
    round.seq += 1;
    assert!(!round.expects(&QualityProbe { seq: COUNT - 1, ..answer }, start));
    assert!(!round.expects(&QualityProbe { round: round.id ^ 1, ..answer }, start));
    assert!(!round.expects(&answer, start + ROUND_LIMIT + MS));
    assert!(round.expects(&answer, start));
    round.feedback[0] = Some(MASK);
    assert!(!round.expects(&answer, start));
    assert!(round.expects(&QualityProbe { relayed: true, ..answer }, start));
}

#[test]
fn a_missing_report_is_unknown_and_a_zero_mask_is_an_actual_report() {
    let now = Instant::now();
    let mut round = Outgoing::new(relay(), now);
    round.seq = QualityProbe::SEQUENCES;
    for feedback in [[None, None], [Some(0), None], [None, Some(MASK)]] {
        round.feedback = feedback;
        assert!(round.result(now).is_none());
    }
    round.feedback = [Some(0), Some(MASK)];
    let evidence = round.result(now).unwrap();
    assert_eq!((evidence.direct_lost, evidence.relay_lost, evidence.affected), (60, 0, 6));
}

#[test]
fn reliable_requires_persistent_losses_and_a_fourfold_reduction() {
    let now = Instant::now();
    let mut round = Outgoing::new(relay(), now);
    round.seq = QualityProbe::SEQUENCES;
    let mut measure = |lost: &[u8], relay_lost: u64| {
        let received = lost.iter().fold(MASK, |mask, seq| mask & !(1u64 << seq));
        round.feedback = [Some(received), Some(MASK & !relay_lost)];
        round.result(now).unwrap()
    };
    let burst = measure(&[0, 1, 2, 3, 4, 5], 0);
    assert_eq!((burst.direct_lost, burst.affected, burst.reliable()), (6, 1, None));
    assert!(measure(&[0, 1, 2, 10, 11, 12], 0).reliable().is_none());
    assert!(measure(&[0, 10, 20, 30, 40], 0).reliable().is_none());
    let spread = [0, 9, 10, 19, 50, 59];
    assert!(measure(&spread, 3).reliable().is_none(), "中继也丢了两个");
    let accepted = measure(&spread, 1);
    assert_eq!(accepted.affected, 3);
    assert_eq!(accepted.reliable(), Some((relay().path().unwrap(), 6, 1)));
    let sustained = [0, 2, 9, 10, 18, 19, 50, 59];
    assert_eq!(measure(&sustained, 3).reliable(), Some((relay().path().unwrap(), 8, 2)));
    assert!(measure(&sustained, 7).reliable().is_none());
}

fn control(me: u32, key: Arc<NodeKey>, other: u32, peer_key: &NodeKey) -> Control {
    let netmap = serde_json::from_value(serde_json::json!({
        "version": 1,
        "network": { "name": "test", "domain": "test.i3t", "cidr": "10.66.0.0/16" },
        "me": { "id": me, "name": "me", "virtual_ip": format!("10.66.0.{me}") },
        "peers": [{ "id": other, "key": peer_key.public(), "name": "peer", "virtual_ip": format!("10.66.0.{other}"),
                    "inbound": true, "outbound": true, "quality_probes": true }],
    }))
    .unwrap();
    let port = UdpPort::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let shared = Shared::for_tests(node(me), Arc::new(port), 16).0;
    Control::new(shared, key, Arc::new(netmap), vec![])
}

fn verify_direct(control: &mut Control, other: &Control, now: Instant) {
    let addr = other.shared.port.local_addr();
    let peer = control.peers.get_mut(&other.shared.me).unwrap();
    let Some(Action::Ping { nonce, .. }) = peer.direct.on_ping(addr, Size::Small, now) else { panic!() };
    let Some(Action::Ping { nonce, .. }) = peer.direct.on_small_pong(addr, &nonce, now) else { panic!() };
    peer.direct.on_large_pong(addr, &nonce, now + MS).unwrap();
    peer.slot.set_hop(Hop::Direct(addr));
}

fn deliver(receiver: &mut Control, from: SocketAddr, probe: &QualityProbe, relayed: bool, now: Instant) {
    let frame = Frame::parse(&probe.to_bytes()).unwrap();
    let frame = if relayed { Inbound::PathProbe { peer: probe.src, frame } } else { Inbound::Probe(frame) };
    receiver.handle(Ctrl::Frame { from, frame }, now);
}

async fn read_reply(sender: &Control) -> (SocketAddr, QualityProbe) {
    let mut buf = [0u8; 1400];
    let mut meta = [RecvMeta::default()];
    let mut bufs = [IoSliceMut::new(&mut buf)];
    let read = sender.shared.port.recv(&mut bufs, &mut meta);
    assert_eq!(tokio::time::timeout(Duration::from_secs(2), read).await.unwrap().unwrap(), 1);
    (meta[0].addr, QualityProbe::parse(&buf[..meta[0].len]).unwrap())
}

/// 两个节点分别处理去程采样和回程反馈。模拟去程丢失，反馈走真实的回环 UDP 直连。
#[tokio::test]
async fn signed_reports_follow_the_receivers_route_and_only_count_outbound_losses() {
    let first = Arc::new(NodeKey::generate().unwrap());
    let second = Arc::new(NodeKey::generate().unwrap());
    let mut a = control(1, Arc::clone(&first), 2, &second);
    let mut b = control(2, second, 1, &first);
    let start = Instant::now();
    verify_direct(&mut a, &b, start);
    verify_direct(&mut b, &a, start);
    let from = a.shared.port.local_addr();
    let mut round = Outgoing::new(relay(), start);
    let signed = |seq, relayed| {
        let mut probe = request(round.id, seq, relayed);
        probe.signature = *first.sign(probe.purpose(), &probe.signed_message()).as_bytes();
        probe
    };
    let direct = signed(0, false);
    deliver(&mut b, from, &direct, true, start);
    deliver(&mut b, from, &QualityProbe { signature: [0; 64], ..direct }, false, start);
    deliver(&mut b, from, &signed(COUNT, true), true, start);
    assert!(b.peers[&node(1)].quality.incoming.is_none());
    for seq in 0..COUNT {
        let now = start + INTERVAL * u32::from(seq);
        if ![0, 1, 10, 11, 20, 21].contains(&seq) {
            deliver(&mut b, from, &signed(seq, false), false, now);
        }
        deliver(&mut b, from, &signed(seq, true), true, now);
    }
    let query = [signed(COUNT, true), signed(COUNT, false)];
    round.seq = COUNT + 1;
    a.peers.get_mut(&node(2)).unwrap().quality.outgoing = Some(round);
    let now = start + INTERVAL * u32::from(COUNT) + PROBE_TIMEOUT_MAX;
    for probe in query {
        deliver(&mut b, from, &probe, probe.relayed, now);
        let (source, reply) = read_reply(&a).await;
        assert_eq!((source, reply.relayed), (b.shared.port.local_addr(), probe.relayed));
        let forged = QualityProbe { received: Some(0), ..reply };
        deliver(&mut a, source, &forged, false, now);
        assert!(a.peers[&node(2)].quality.fresh(now).is_none());
        deliver(&mut a, source, &reply, false, now);
        if probe.relayed {
            assert!(a.peers[&node(2)].quality.fresh(now).is_none(), "还缺直连的反馈");
        }
    }
    let review = &a.peers[&node(2)].quality;
    assert!(review.outgoing.is_none());
    assert_eq!(review.fresh(now).unwrap().reliable(), Some((relay().path().unwrap(), 6, 0)));
    assert!(review.fresh(now + MIN_DWELL * 2).is_none(), "旧结果不能反复触发选路");
}

#[tokio::test]
async fn local_verification_limits_do_not_turn_into_reported_path_loss() {
    let a = Arc::new(NodeKey::generate().unwrap());
    let mut b = control(2, Arc::new(NodeKey::generate().unwrap()), 1, &a);
    let start = Instant::now();
    let from = "127.0.0.1:2323".parse().unwrap();
    let send = |b: &mut Control, seq, now| {
        let mut probe = request(41, seq, true);
        probe.signature = *a.sign(probe.purpose(), &probe.signed_message()).as_bytes();
        deliver(b, from, &probe, true, now);
    };
    send(&mut b, 0, start);
    b.quality_verify = Budget::new(0., 0., start);
    send(&mut b, 1, start + INTERVAL);
    b.quality_verify = Budget::new(128., 64., start);
    send(&mut b, COUNT, start + MIN_DWELL);
    let review = &b.peers[&node(1)].quality;
    assert_eq!(review.rejected, Some(41));
    assert_eq!(review.incoming.as_ref().unwrap().seen, [0, 1], "限频过的轮次不能再回答查询");
}

fn candidate(path: PathId, rtt_ms: f64, cost_ms: f64) -> Candidate {
    Candidate {
        path,
        legs: vec![crate::routing::Leg { from: node(1), to: node(2), segment: crate::Segment::from_rtt_ms(rtt_ms) }],
        quality: PathQuality::Estimated,
        cost_ms,
        load_percent: 0,
        lan: false,
        settled: true,
    }
}

#[test]
fn a_cheaper_but_ineligible_relay_cannot_occupy_the_only_loss_probe_slot() {
    let direct = candidate(PathId::Direct("8.8.8.8:80".parse().unwrap()), 30., 36.75);
    let first = candidate(relay().path().unwrap(), 52., 53.);
    let mut second = candidate(PathId::Relays(RelayPath::new(&[node(4)]).unwrap()), 45., 58.5);
    second.load_percent = 85;
    let paths = [first, second];
    let target = pick_target(&paths, None, |c| c.reliable_alternative_to(&direct));
    assert_eq!(target, Some(&paths[1]));
    let mut jittery = paths[1].clone();
    jittery.legs[0].segment.jitter_ms = 5.1;
    assert!(!jittery.reliable_alternative_to(&direct));
}

#[test]
fn local_session_changes_only_invalidate_measurements_through_that_session() {
    let now = Instant::now();
    let path = RelayPath::new(&[node(1)]).unwrap();
    let local = RouteKey::Relay { path, via: Via::Local };
    let mut review = Review::new(now);
    review.outgoing = Some(Outgoing::new(local, now));
    review.evidence = Some(Evidence { route: local, at: now, direct_lost: 9, relay_lost: 0, affected: 4 });
    review.defer(Check::Ordinary, local, now, false);
    review.defer(Check::Paired, relay(), now, false);
    review.local_session_changed(now);
    assert!(!review.cooling(local, now));
    assert!(review.cooling(relay(), now));
    assert_eq!(review.tried.len(), 1);
    assert!(!review.cooling(RouteKey::Relay { path: RelayPath::new(&[node(3)]).unwrap(), via: Via::Tcp(8) }, now));
    assert!(!review.running());
    assert!(review.fresh(now).is_none());
    assert!(review.retry.is_some_and(|t| t > now));
    let mut other = Review::new(now);
    other.outgoing = Some(Outgoing::new(relay(), now));
    other.local_session_changed(now);
    assert!(other.running());
}

#[tokio::test]
async fn reopening_the_same_remote_udp_address_invalidates_the_old_loss_report() {
    reopen_remote(false).await;
}

#[tokio::test]
async fn readding_a_relay_at_the_same_address_cannot_reuse_the_removed_session() {
    reopen_remote(true).await;
}

async fn receive_remote(socket: &UdpSocket) -> i3t_proto::session::Frame {
    let mut buf = [0; 1400];
    let len = tokio::time::timeout(Duration::from_secs(1), socket.recv(&mut buf)).await.unwrap().unwrap();
    i3t_proto::session::Frame::parse(&buf[..len]).unwrap()
}

async fn accept_remote(a: &mut Control, socket: &UdpSocket, key: &NodeKey, relay: NodeId, begin: Instant) {
    use i3t_proto::session::{Accepted, Challenge, Frame};

    let addr = socket.local_addr().unwrap();
    let Frame::Init(init) = receive_remote(socket).await else { panic!("应发起握手") };
    let challenge = Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] });
    a.on_relay_frame(addr, &challenge, begin + MS);
    let Frame::Auth(auth) = receive_remote(socket).await else { panic!("应回答中继质询") };
    let observed = a.shared.port.local_addr();
    let message = Accepted::signed_message(relay, node(1), &auth.nonce, 60, observed);
    let signature = *key.sign(Accepted::PURPOSE, &message).as_bytes();
    let ok = Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 60, observed, signature });
    a.on_relay_frame(addr, &ok, begin + 2 * MS);
}

/// 第三条是唯一能显著减损的中继。复测加静默期超过一分钟，第一条的 60 秒退避会在第三轮前结束。
#[tokio::test]
async fn paired_checks_reach_the_third_relay_after_failed_or_unanswered_rounds() {
    let key = Arc::new(NodeKey::generate().unwrap());
    let other = Arc::new(NodeKey::generate().unwrap());
    let mut a = control(1, Arc::clone(&key), 2, &other);
    let b = control(2, other, 1, &key);
    let id = node(2);
    let addr = b.shared.port.local_addr();
    let start = Instant::now();
    let mut map = (*a.netmap).clone();
    let mut relays = Vec::new();
    for raw in 3..=5 {
        let relay = node(raw);
        let key = NodeKey::generate().unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        map.relays.push(Relay {
            id: relay,
            key: key.public(),
            name: format!("r{raw}"),
            udp: vec![socket.local_addr().unwrap()],
            tcp: vec![],
        });
        map.peers[0].attached.push(Attachment { relay, rtt_ms: 10 * raw, shared: false });
        relays.push((relay, key, socket));
    }
    a.apply_netmap(Arc::new(map), start);
    verify_direct(&mut a, &b, start);
    a.peers[&id].slot.last_demand.touch(&a.shared.clock);
    a.poll_relays(start, &HashSet::from([id]));
    for (relay, key, socket) in &relays {
        accept_remote(&mut a, socket, key, *relay, start).await;
    }
    let mut peer = a.peers.remove(&id).unwrap();
    peer.policy_route = RouteKey::Direct(addr);
    peer.paths.candidates = vec![candidate(PathId::Direct(addr), 200., 200.)];
    for (relay, _, _) in &relays {
        let cost = 200. + 10. * f64::from(relay.get());
        peer.paths.candidates.push(candidate(PathId::Relays(RelayPath::new(&[*relay]).unwrap()), cost, cost));
    }
    for feedback in [true, false] {
        peer.quality = Review::new(start);
        peer.quality.enabled = true;
        let mut scheduler = Scheduler::new(start);
        let mut now = start + EVAL_WINDOW;
        // 绕开上次普通复核失败的路径只影响普通复核，退避期过后成对复测仍从它开始。
        let first = a.view(&[], now).route_key(id, &peer, peer.paths.candidates[1].path).unwrap();
        peer.quality.defer(Check::Ordinary, first, start, true);
        for expected in 3..=5 {
            let (route, _) = a.view(&[], now).paired_target(id, &mut peer, addr).unwrap();
            let RouteKey::Relay { path, .. } = route else { panic!() };
            assert_eq!(path.first(), node(expected));
            let mut round = Outgoing::new(route, now);
            round.seq = QualityProbe::SEQUENCES;
            now += Duration::from_secs(34);
            if feedback || expected == 5 {
                // 直连丢九个，前两条中继各丢六个，第三条不丢。
                let direct = MASK ^ (0..9).fold(0, |bits, i| bits | 1 << (7 * i));
                round.feedback = [Some(direct), Some(if expected == 5 { MASK } else { MASK ^ 63 })];
                peer.quality.outgoing = Some(round);
                peer.quality.finish(now);
            } else {
                peer.quality.outgoing = Some(round);
                a.view(&[], now).poll_quality(id, &mut peer, &a.key, &mut scheduler, true, false);
                assert!(peer.quality.evidence.is_none());
            }
            now = peer.quality.retry.unwrap();
        }
        assert!(peer.quality.evidence.unwrap().reliable().is_some());
    }
    // 恢复时在用中继优先，即使上轮失败过，仍须等本会话退避结束。
    let route = peer.quality.evidence.unwrap().route;
    let now = peer.quality.retry.unwrap();
    peer.quality.reset_path(now);
    peer.policy_route = route;
    peer.quality.recovering = true;
    peer.quality.defer(Check::Paired, route, now, false);
    assert_ne!(a.view(&[], now).paired_target(id, &mut peer, addr).unwrap().0, route);
    assert_eq!(a.view(&[], now + MIN_DWELL * 2).paired_target(id, &mut peer, addr).unwrap().0, route);
}

async fn reopen_remote(replace_link: bool) {
    use i3t_proto::session::{Frame, RefusalReason, Refused};

    let first = Arc::new(NodeKey::generate().unwrap());
    let second = Arc::new(NodeKey::generate().unwrap());
    let mut a = control(1, Arc::clone(&first), 2, &second);
    let b = control(2, second, 1, &first);
    let id = node(2);
    let relay = node(3);
    let key = NodeKey::generate().unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let route =
        |a: &Control| RouteKey::Relay { path: RelayPath::new(&[relay]).unwrap(), via: Via::Udp(a.relays[&relay].link.udp_conn().unwrap()) };
    let mut map = (*a.netmap).clone();
    map.relays.push(Relay { id: relay, key: key.public(), name: "remote".into(), udp: vec![addr], tcp: vec![] });
    map.peers[0].attached = vec![Attachment { relay, rtt_ms: 5, shared: false }];
    let start = Instant::now();
    a.apply_netmap(Arc::new(map), start);
    verify_direct(&mut a, &b, start);
    a.peers[&id].slot.last_demand.touch(&a.shared.clock);
    a.update_routes(start + MS, true);
    let direct = RouteKey::Direct(b.shared.port.local_addr());
    assert_eq!(a.peers[&id].route, direct);

    let report = |route, at| Evidence { route, at, direct_lost: 6, relay_lost: 0, affected: 3 };
    for attempt in 1..=2 {
        let begin = start + Duration::from_secs(attempt);
        a.poll_relays(begin, &std::collections::HashSet::from([id]));
        accept_remote(&mut a, &socket, &key, relay, begin).await;
        if attempt == 1 {
            a.peers.get_mut(&id).unwrap().quality.evidence = Some(report(route(&a), begin + 3 * MS));
            if replace_link {
                // 评估窗口之间同一 relay 被移除、重新加入。直连还在，期间不必重新枚举候选。
                let mut restored = (*a.netmap).clone();
                let mut removed = restored.clone();
                removed.version += 1;
                removed.relays.clear();
                removed.peers[0].attached.clear();
                a.apply_netmap(Arc::new(removed), begin + 4 * MS);
                a.update_routes(begin + 4 * MS, false);
                assert!(a.relays.is_empty());
                assert_eq!(a.peers[&id].route, direct);
                restored.version += 2;
                a.apply_netmap(Arc::new(restored), begin + 5 * MS);
                a.update_routes(begin + 5 * MS, false);
                continue;
            }
            // 首跳报告会话丢失。回显保活随机数后才重连。
            let refused = Refused { reason: RefusalReason::NoSession, node: node(1) };
            a.on_relay_refusal(addr, &refused, &[0; 8], begin + 4 * MS);
            let Frame::Ping(ping) = receive_remote(&socket).await else { panic!("应核实会话") };
            a.on_relay_refusal(addr, &refused, &ping.nonce, begin + 5 * MS);
            assert!(a.relays[&relay].link.leg().is_none());
        }
    }
    // 重建的 relay 没有重连历史，下一窗已稳定。旧链接重连时跳过整个稳定期。
    let now = if replace_link { start + EVAL_WINDOW } else { start + Duration::from_secs(3) + crate::timing::SETTLE };
    let route = route(&a);
    assert_ne!(a.peers[&id].quality.evidence.unwrap().route, route);
    assert!(a.relays[&relay].link.is_settled(now));
    assert!(a.peers[&id].quality.fresh(now).is_some());
    a.update_routes(now, true);
    assert_eq!(a.peers[&id].route, direct);
    assert!(a.peers[&id].quality.fresh(now).is_none());
    a.peers.get_mut(&id).unwrap().quality.evidence = Some(report(route, now));
    a.update_routes(now + EVAL_WINDOW, true);
    assert_eq!(a.peers[&id].route, route, "新会话的同样反馈应能触发换路");
}
