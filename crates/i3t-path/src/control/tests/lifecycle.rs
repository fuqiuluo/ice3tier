//! 证据和复核的生命周期：发不出去要轮到下一条，换网后不用旧证据，两个窗口之间没有变化就不重新枚举候选。

use i3t_proto::Datagram;
use i3t_proto::session::{Accepted, Challenge, Frame, Pong};

use super::automatic::paired_local_relay;
use super::*;

/// 对端 2 或者中继 `relay` 对本节点发到 `to` 的一个包的回答，在 `at` 到达。
fn reply(harness: &mut Harness, to: SocketAddr, data: &[u8], (relay, key): (NodeId, &NodeKey), at: Instant) {
    let (id, me) = (node(2), harness.me());
    match Datagram::parse(data) {
        Ok(Datagram::Probe(probe::Frame::Ping(ping))) => {
            let pong = harness.signed_pong(id, ping.nonce, me, ping.size);
            harness.control.on_pong(to, &pong, at);
        }
        Ok(Datagram::Relayed { packet, .. }) => {
            let ping = probe::Ping::parse(packet).unwrap();
            let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
            harness.control.on_path_pong(id, &pong, at);
        }
        Ok(Datagram::Session(frame)) => {
            let answer = match frame {
                Frame::Init(init) => Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] }),
                Frame::Auth(auth) => {
                    let message = Accepted::signed_message(relay, auth.node, &auth.nonce, 30, me);
                    let signature = *key.sign(Accepted::PURPOSE, &message).as_bytes();
                    Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 30, observed: me, signature })
                }
                Frame::Ping(ping) => Frame::Pong(Pong { nonce: ping.nonce, size: ping.size, observed: me }),
                other => panic!("节点不会发 {other:?}"),
            };
            harness.control.on_relay_frame(to, &answer, at);
        }
        _ => {}
    }
}

/// 本节点自己的 relay 上那条最便宜，但它的发送队列一直是满的：第二便宜的要轮得到，而且照样能换过去。
#[tokio::test]
async fn a_relay_that_cannot_be_sent_to_does_not_keep_the_next_one_from_being_checked() {
    let (mut harness, own) = own_relay_harness();
    let (id, remote) = (node(2), node(3));
    let key = NodeKey::generate().unwrap();
    let start = Instant::now();
    let direct = addr("203.0.113.2:20330");
    let relay = addr("198.51.100.3:20330");
    let mut map = (*harness.control.netmap).clone();
    map.me.routing = Some(RoutingMode::DirectFirst);
    map.me.reach = None;
    map.network.max_relay_hops = 1;
    map.peers[0].endpoints = vec![direct];
    map.peers[0].attached =
        vec![Attachment { relay: node(ME), rtt_ms: 20, shared: false }, Attachment { relay: remote, rtt_ms: 40, shared: false }];
    map.relays.push(i3t_model::netmap::Relay { id: remote, key: key.public(), name: "remote".into(), udp: vec![relay], tcp: vec![] });
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&sent);
    harness.control.shared.port.divert(Arc::new(move |to, data: &[u8]| {
        sink.lock().unwrap().push((to, data.to_vec()));
        true
    }));
    harness.control.apply_netmap(Arc::new(map), start);
    own.full.store(true, Ordering::Relaxed);

    // 直连 240 毫秒，中继的首跳 20 毫秒，都随问随答；只有本节点的 relay 发不出去。
    let mut now = start;
    let mut answers: Vec<(Instant, SocketAddr, Vec<u8>)> = Vec::new();
    while now < start + Duration::from_secs(60) {
        now += TICK;
        harness.control.poll_directs(now);
        if (now - start).as_millis().is_multiple_of(1000) {
            harness.control.poll_relays(now, &HashSet::from([id]));
        }
        harness.control.update_routes(now, (now - start).as_millis().is_multiple_of(EVAL_WINDOW.as_millis()));
        for (to, data) in std::mem::take(&mut *sent.lock().unwrap()) {
            answers.push((now + if to == direct { 240 * MS } else { 20 * MS }, to, data));
        }
        let (due, later) = std::mem::take(&mut answers).into_iter().partition(|(at, ..)| *at <= now + TICK);
        answers = later;
        for (at, to, data) in due {
            reply(&mut harness, to, &data, (remote, &key), at);
        }
        let route = harness.control.peers[&id].route;
        if let RouteKey::Relay { path, .. } = route
            && path.first() == remote
            && harness.control.peers[&id].direct.active().is_some()
        {
            let cause = &harness.control.peers[&id].reason.cause;
            assert!(matches!(cause, RouteCause::AutoFaster { .. }), "{cause:?}");
            assert!(own.refused.load(Ordering::Relaxed) > 0, "先试的是最便宜的那条");
            return;
        }
    }
    panic!("一分钟都没有换到能用的中继，现在走 {}", harness.control.peers[&id].route);
}

/// 换网之前刚测出直连丢包、中继不丢。换网之后这份结果说的是另一个网络，不能拿它换路。
#[tokio::test]
async fn evidence_from_before_an_uplink_change_does_not_move_traffic() {
    for moved in [false, true] {
        let (mut harness, _relay, socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
        let ctrl = &mut harness.control;
        if moved {
            // 第一次见到的地址只作基线。
            ctrl.uplink.local(["192.168.1.2".parse().unwrap()]);
            assert!(ctrl.uplink.local(["10.0.0.2".parse().unwrap()]));
            ctrl.uplink_changed();
        }
        ctrl.update_routes(now + EVAL_WINDOW, true);
        let direct = ctrl.peers[&node(2)].route == RouteKey::Direct(socket.addr());
        assert_eq!(direct, moved, "没换网时这份证据足够离开直连，换了就不行");
    }
}

/// 一个窗口一百步里什么都没有发生：候选只在窗口开始时枚举一次，对端很多时也不会每一步都组合一遍多跳路径。
#[tokio::test]
async fn candidates_are_only_rebuilt_when_something_changed_or_a_window_starts() {
    let (mut harness, _relay, _socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
    let ctrl = &mut harness.control;
    let built = |ctrl: &Control| ctrl.peers[&node(2)].paths.generation();
    let start = now + EVAL_WINDOW;
    ctrl.update_routes(start, true);
    ctrl.update_routes(start + TICK, false);
    let before = built(ctrl);
    for tick in 2..100 {
        ctrl.update_routes(start + tick * TICK, false);
    }
    assert_eq!(built(ctrl), before);
    ctrl.update_routes(start + EVAL_WINDOW, true);
    assert_eq!(built(ctrl), before + 1);
    ctrl.uplink_changed();
    ctrl.update_routes(start + EVAL_WINDOW + TICK, false);
    assert_eq!(built(ctrl), before + 2, "换网马上重新枚举，不等下一个窗口");
}
