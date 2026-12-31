use std::time::Duration;

use i3t_model::admin::NetworkId;
use i3t_model::control::{AS_SAMPLE_TTL_SECS, AsSource};
use i3t_proto::PublicKey;
use serde_json::json;
use tokio::sync::mpsc;

use super::*;

fn node(raw: u32) -> NodeId {
    NodeId::new(raw).unwrap()
}

// 1 到 2 只有 4 可以当末跳。4 本身也是 1 的对端。3 和 4 都能作中继。
fn map(id: u32) -> Netmap {
    let key = PublicKey::from_bytes([1; PublicKey::LEN]);
    let mut map: Netmap = serde_json::from_value(json!({
        "version": 1,
        "network": { "name": "n", "domain": "n.i3t", "cidr": "10.66.0.0/16", "max_relay_hops": 2 },
        "me": { "id": id, "name": "me", "virtual_ip": format!("10.66.0.{id}") },
        "peers": ([1, 2, 4]).map(|peer| json!({
            "id": peer, "key": key, "name": "peer", "virtual_ip": format!("10.66.0.{peer}"),
            "inbound": true, "outbound": false, "endpoints": ["11.0.0.2:100"],
            "attached": [{ "relay": 4, "rtt_ms": 10 }]
        })),
        "relays": ([3, 4]).map(|relay| json!({ "id": relay, "name": "relay", "key": key }))
    }))
    .unwrap();
    map.peers.retain(|p| p.id != node(id));
    map.relays.retain(|r| r.id != node(id));
    if id >= 3 {
        map.me.relay = Some(serde_json::from_value(json!({})).unwrap());
    }
    map
}

fn lab() -> (Switchboard, [mpsc::Receiver<ToNode>; 4]) {
    let mut board = Switchboard::default();
    let inbox = [1, 2, 3, 4].map(|id| {
        let (outbox, mut inbox) = mpsc::channel(8);
        board.connect(node(id), 1, NetworkId(1), outbox);
        board.send_netmap(node(id), map(id)).unwrap();
        assert!(matches!(inbox.try_recv(), Ok(ToNode::Snapshot(_))));
        inbox
    });
    (board, inbox)
}

fn request(peer: u32, chain: &[u32]) -> AsRequest {
    AsRequest { peer: node(peer), relays: chain.iter().copied().map(node).collect() }
}

fn segment(to: u32) -> AsSegment {
    AsSegment { to: node(to), kind: AsSource::Bgp, asns: vec![1, 2, 2, 3], age_secs: 15 }
}

fn reported(board: &mut Switchboard, from: u32, requests: Vec<AsRequest>, paths: Vec<AsSegment>, now: Instant) {
    board.as_report(node(from), AS_ROUTES_REVISION, Some(&AsReport { version: 1, requests, paths }), now);
}

fn answer(inbox: &mut mpsc::Receiver<ToNode>) -> (Vec<NodeId>, Vec<RelayAsLeg>) {
    let Ok(ToNode::AsRoutes { version: 1, targets, legs }) = inbox.try_recv() else { panic!("未收到对应的 AS 路径快照") };
    (targets, legs)
}

#[test]
fn asks_only_the_reporting_relay_and_delivers_only_requested_directional_edges() {
    let (mut board, [mut sender, mut peer, mut r3, mut r4]) = lab();
    let now = Instant::now();
    let ask = || vec![request(2, &[3, 4]), request(2, &[4])];
    reported(&mut board, 1, ask(), vec![segment(4)], now);
    assert!(answer(&mut sender).1.is_empty());
    assert!(r3.try_recv().is_err() && r4.try_recv().is_err());
    reported(&mut board, 3, vec![], vec![segment(4)], now);
    reported(&mut board, 4, vec![], vec![segment(2)], now);
    assert_eq!(answer(&mut r3).0, [node(4)]);
    assert_eq!(answer(&mut r4).0, [node(2)]);
    reported(&mut board, 1, ask(), vec![], now);
    assert!(answer(&mut sender).1.is_empty(), "指派前的观测不能用");
    reported(&mut board, 3, vec![], vec![segment(4), segment(2)], now);
    reported(&mut board, 4, vec![], vec![segment(2)], now);
    let later = now + Duration::from_secs(5);
    reported(&mut board, 1, ask(), vec![], later);
    let (targets, legs) = answer(&mut sender);
    assert!(targets.is_empty() && peer.try_recv().is_err());
    let expected = |relay, to| RelayAsLeg { relay: node(relay), path: AsSegment { age_secs: 20, ..segment(to) }, report_age_secs: 5 };
    assert_eq!(legs, [expected(3, 4), expected(4, 2)]);
    reported(&mut board, 1, vec![request(4, &[3, 4])], vec![], later);
    assert_eq!(answer(&mut sender).1, [expected(3, 4)]);
    reported(&mut board, 4, vec![], vec![segment(2)], later);
    answer(&mut r4);
    assert!(answer(&mut r4).0.is_empty(), "对端本身为中继时撤回原来的末段");
    reported(&mut board, 1, ask(), vec![], now + Duration::from_secs(AS_ROUTE_TTL_SECS.into()));
    assert!(answer(&mut sender).1.is_empty(), "控制消息过期后不得沿用");
}

#[test]
fn checks_issued_membership_role_reach_and_attachments_before_collecting() {
    let (mut board, _inboxes) = lab();
    let allowed = |b: &Switchboard, chain| b.allows_chain(node(1), &request(2, chain));
    assert!(allowed(&board, &[3, 4]));
    assert!(allowed(&board, &[4]));
    for chain in [&[][..], &[3], &[2, 4], &[1, 4], &[4, 4], &[3, 4, 3], &[5, 4]] {
        assert!(!allowed(&board, chain));
    }
    let mut issue = |map: Netmap| {
        board.send_netmap(map.me.id, map).unwrap();
        assert!(!allowed(&board, &[3, 4]));
    };
    let mut hidden = map(1);
    hidden.peers.iter_mut().find(|peer| peer.id == node(2)).unwrap().endpoints.clear();
    issue(hidden);
    let mut direct = map(1);
    direct.me.reach = Some(Reach::DirectOnly);
    issue(direct);
    let mut single = map(1);
    single.network.max_relay_hops = 1;
    issue(single);
    board.send_netmap(node(1), map(1)).unwrap();
    let mut other = map(2);
    other.peers.clear();
    board.send_netmap(node(2), other).unwrap();
    assert!(!allowed(&board, &[3, 4]));
    board.send_netmap(node(2), map(2)).unwrap();
    let mut withdrawn = map(4);
    withdrawn.me.relay = None;
    board.send_netmap(node(4), withdrawn).unwrap();
    assert!(!allowed(&board, &[3, 4]));
    board.send_netmap(node(4), map(4)).unwrap();
    assert!(allowed(&board, &[3, 4]));
    board.lines.get_mut(&node(3)).unwrap().network = NetworkId(2);
    assert!(!allowed(&board, &[3, 4]));
    board.disconnect(node(2));
    assert!(!allowed(&board, &[4]));
}

#[test]
fn stale_requests_samples_and_assignments_are_ignored() {
    let (mut board, [mut sender, _peer, _r3, mut relay]) = lab();
    let now = Instant::now();
    let query = AsReport { version: 1, requests: vec![request(2, &[4])], paths: vec![] };
    board.as_report(node(1), AS_ROUTES_REVISION - 1, Some(&query), now);
    board.as_report(node(1), AS_ROUTES_REVISION, Some(&AsReport { version: 2, ..query.clone() }), now);
    assert!(sender.try_recv().is_err());
    reported(&mut board, 4, vec![], vec![], now);
    assert!(answer(&mut relay).0.is_empty());
    let ask = |b: &mut Switchboard, at| b.as_report(node(1), AS_ROUTES_REVISION, Some(&query), at);
    ask(&mut board, now);
    answer(&mut sender);
    reported(&mut board, 4, vec![], vec![], now);
    assert_eq!(answer(&mut relay).0, [node(2)]);
    for path in [AsSegment { asns: vec![0], ..segment(2) }, AsSegment { age_secs: AS_SAMPLE_TTL_SECS - 1, ..segment(2) }] {
        reported(&mut board, 4, vec![], vec![path], now);
        answer(&mut relay);
        ask(&mut board, now + Duration::from_secs(1));
        assert!(answer(&mut sender).1.is_empty());
    }
    let later = now + Duration::from_secs(u64::from(AS_ROUTE_TTL_SECS) + 1);
    reported(&mut board, 4, vec![], vec![segment(2)], later);
    assert!(answer(&mut relay).0.is_empty());
    ask(&mut board, later);
    answer(&mut sender);
    board.send_netmap(node(1), Netmap { version: 2, ..map(1) }).unwrap();
    ask(&mut board, later);
    reported(&mut board, 4, vec![], vec![segment(2)], later);
    assert!(answer(&mut relay).0.is_empty());
}

#[test]
fn withdrawals_and_replaced_connections_drop_outstanding_requests() {
    let (mut board, [mut sender, _peer, _r3, mut relay]) = lab();
    let now = Instant::now();
    let ask = |b: &mut Switchboard| reported(b, 1, vec![request(2, &[4])], vec![], now);
    ask(&mut board);
    answer(&mut sender);
    reported(&mut board, 4, vec![], vec![], now);
    assert_eq!(answer(&mut relay).0, [node(2)]);
    reported(&mut board, 4, vec![], vec![segment(2), segment(2)], now);
    answer(&mut relay);
    ask(&mut board);
    assert!(answer(&mut sender).1.is_empty(), "重复的段不采信");
    board.as_report(node(1), AS_ROUTES_REVISION, None, now);
    assert_eq!(answer(&mut sender), (vec![], vec![]));
    reported(&mut board, 4, vec![], vec![segment(2)], now);
    assert!(answer(&mut relay).0.is_empty());
    ask(&mut board);
    answer(&mut sender);
    let (outbox, mut new_sender) = mpsc::channel(8);
    board.connect(node(1), 2, NetworkId(1), outbox);
    board.send_netmap(node(1), map(1)).unwrap();
    assert!(matches!(new_sender.try_recv(), Ok(ToNode::Snapshot(_))));
    reported(&mut board, 4, vec![], vec![segment(2)], now);
    assert!(answer(&mut relay).0.is_empty(), "新连接不继承旧连接的请求");
}

#[test]
fn a_slow_consumer_keeps_its_connection_and_room_for_critical_messages() {
    let (mut board, [mut sender, _peer, _r3, _relay]) = lab();
    for _ in 0..6 {
        board.send(node(1), ToNode::Heartbeat).unwrap();
    }
    reported(&mut board, 1, vec![request(2, &[4])], vec![], Instant::now());
    assert_eq!(sender.len(), 6);
    board.revoke(node(1)).unwrap();
    for _ in 0..6 {
        assert_eq!(sender.try_recv().unwrap(), ToNode::Heartbeat);
    }
    assert_eq!(sender.try_recv().unwrap(), ToNode::Revoked);
}

#[test]
fn more_than_128_senders_rotate_through_live_assignments_and_receive_answers() {
    let (mut board, [_old, _peer, _unused, mut relay]) = lab();
    let start = Instant::now();
    let mut inboxes = Vec::new();
    // 每个请求者只有一条经 4 的链，目标互不相同。上报顺序固定时也要轮到最后一个。
    for index in 0..=u32::try_from(MAX_AS_SEGMENTS).unwrap() {
        let from = 10 + index;
        let to = 1000 + index;
        let mut sender_map = map(1);
        sender_map.me.id = node(from);
        sender_map.peers.truncate(1);
        sender_map.peers[0].id = node(to);
        let (outbox, mut inbox) = mpsc::channel(8);
        board.connect(node(from), 1, NetworkId(1), outbox);
        board.send_netmap(node(from), sender_map).unwrap();
        inbox.try_recv().unwrap();
        let mut peer_map = map(2);
        peer_map.me.id = node(to);
        peer_map.peers.truncate(1);
        peer_map.peers[0].id = node(from);
        let (peer_outbox, _peer_inbox) = mpsc::channel(8);
        board.connect(node(to), 1, NetworkId(1), peer_outbox);
        board.send_netmap(node(to), peer_map).unwrap();
        inboxes.push((from, to, inbox));
    }

    let mut answered = BTreeSet::new();
    let mut assigned: Vec<NodeId> = Vec::new();
    for tick in 0..=9 {
        let now = start + Duration::from_secs(10 * tick);
        for (from, to, inbox) in &mut inboxes {
            reported(&mut board, *from, vec![request(*to, &[4])], vec![], now);
            let (_, legs) = answer(inbox);
            if !legs.is_empty() {
                assert_eq!(legs.len(), 1);
                assert_eq!(legs[0].path.to, node(*to));
                answered.insert(*from);
            }
        }
        let paths = assigned.iter().map(|id| segment(id.get())).collect();
        reported(&mut board, 4, vec![], paths, now);
        assigned = answer(&mut relay).0;
        assert_eq!(assigned.len(), MAX_AS_SEGMENTS);
        if tick == 0 {
            assert!(!assigned.contains(&node(1000 + u32::try_from(MAX_AS_SEGMENTS).unwrap())));
        }
    }
    assert_eq!(answered.len(), MAX_AS_SEGMENTS + 1);
}

#[test]
fn a_shared_assignment_survives_a_withdrawal_until_the_last_request_expires() {
    let (mut board, [mut one, mut two, mut relay, _four]) = lab();
    let start = Instant::now();
    let ask = || vec![request(4, &[3, 4])];
    reported(&mut board, 1, ask(), vec![], start);
    answer(&mut one);
    reported(&mut board, 2, ask(), vec![], start);
    answer(&mut two);
    reported(&mut board, 3, vec![], vec![], start);
    assert_eq!(answer(&mut relay).0, [node(4)]);

    // 后请求的一方连续上报再撤回，不能把另一方的请求覆盖掉。
    let later = start + Duration::from_secs(5);
    reported(&mut board, 2, ask(), vec![], later);
    answer(&mut two);
    board.as_report(node(2), AS_ROUTES_REVISION, None, later);
    assert_eq!(answer(&mut two), (vec![], vec![]));
    let next = start + Duration::from_secs(10);
    reported(&mut board, 3, vec![], vec![segment(4)], next);
    assert_eq!(answer(&mut relay).0, [node(4)]);
    reported(&mut board, 1, ask(), vec![], next);
    assert_eq!(answer(&mut one).1, [RelayAsLeg { relay: node(3), path: segment(4), report_age_secs: 0 }]);
    assert!(two.try_recv().is_err());

    // 1 仍是备选请求者，到期前 2 再次请求后断开。过期的备选不能保留采集指派。
    reported(&mut board, 2, ask(), vec![], next);
    answer(&mut two);
    board.disconnect(node(2));
    let expiry = next + Duration::from_secs(AS_ROUTE_TTL_SECS.into());
    reported(&mut board, 3, vec![], vec![segment(4)], expiry);
    assert!(answer(&mut relay).0.is_empty());
}

#[test]
fn a_backup_requester_must_still_have_permission_for_the_chain() {
    let (mut board, [mut one, mut two, mut relay, _four]) = lab();
    let start = Instant::now();
    let ask = || vec![request(4, &[3, 4])];
    reported(&mut board, 1, ask(), vec![], start);
    answer(&mut one);
    reported(&mut board, 2, ask(), vec![], start);
    answer(&mut two);
    reported(&mut board, 3, vec![], vec![], start);
    assert_eq!(answer(&mut relay).0, [node(4)]);
    board.disconnect(node(2));
    let mut changed = map(4);
    changed.peers.retain(|peer| peer.id != node(1));
    board.send_netmap(node(4), changed).unwrap();
    reported(&mut board, 3, vec![], vec![segment(4)], start + Duration::from_secs(10));
    assert!(answer(&mut relay).0.is_empty());
}

#[test]
fn a_popular_target_only_occupies_one_slot() {
    let mut demand = Demand::default();
    for sender in 10..500 {
        demand.request(node(2), node(sender));
    }
    assert_eq!(demand.by_target.len(), 1);
    let requesters = &demand.by_target[&node(2)];
    assert_eq!(requesters.latest, node(499));
    assert_eq!(requesters.previous, Some(node(498)));
    assert!(!demand.overflow);
}
