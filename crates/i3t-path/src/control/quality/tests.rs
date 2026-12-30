use std::io::IoSliceMut;
use std::sync::Arc;

use i3t_proto::datagram::RelayPath;
use i3t_proto::probe::{Frame, Size};
use i3t_underlay::{RecvMeta, UdpPort};

use super::*;
use crate::control::{Ctrl, Inbound, Via};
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
fn reliable_requires_six_losses_in_three_groups_and_at_most_one_relay_loss() {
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
