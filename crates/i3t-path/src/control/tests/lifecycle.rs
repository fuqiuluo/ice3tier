//! 证据和复核的生命周期：发不出去要轮到下一条，换网后不用旧证据，两个窗口之间没有变化就不重新枚举候选。

use i3t_proto::Datagram;
use i3t_proto::probe::RoundStep;
use i3t_proto::session::{Accepted, Challenge, Frame, Pong};

use super::automatic::{answer_direct, ask, paired_local_relay, round_steps, suspicious_direct};
use super::*;
use crate::timing::PROBE_TIMEOUT_MAX;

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

/// 按上报的延迟，本节点自己的 relay 上那条最便宜。但它的发送队列一直是满的。
#[tokio::test]
async fn a_relay_that_cannot_be_sent_to_does_not_keep_the_next_one_from_being_checked() {
    assert!(takes_the_second_relay(true).await > 0, "先试的是最便宜的那条");
}

/// 它能转发，实测却比直连还慢。
#[tokio::test]
async fn a_relay_that_turns_out_to_be_slow_does_not_keep_the_next_one_from_being_checked() {
    takes_the_second_relay(false).await;
}

/// 最便宜的那条用不上，第二便宜的一分钟之内要轮得到，而且照样能换过去。返回最便宜的那条拒发了几次。
async fn takes_the_second_relay(full: bool) -> usize {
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
    own.full.store(full, Ordering::Relaxed);

    // 直连 240 毫秒，第二条中继 20 毫秒，本节点的 relay 上的 300 毫秒，都随问随答。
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
        for (_, data) in std::mem::take(&mut *own.sent.lock().unwrap()) {
            answers.push((now + 300 * MS, relay, data));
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
            return own.refused.load(Ordering::Relaxed);
        }
    }
    panic!("一分钟都没有换到能用的中继，现在走 {}", harness.control.peers[&id].route);
}

/// 换网之前刚测出直连丢包、中继不丢。换网之后这份结果说的是另一个网络，在它的有效期里也不能拿来换路。
#[tokio::test]
async fn evidence_from_before_an_uplink_change_does_not_move_traffic() {
    for moved in [false, true] {
        let (mut harness, _relay, socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
        let ctrl = &mut harness.control;
        if moved {
            // 第一次见到的地址只作基线。
            ctrl.uplink.local(["192.168.1.2".parse().unwrap()]);
            assert!(ctrl.uplink.local(["10.0.0.2".parse().unwrap()]));
            ctrl.uplink_changed(now);
        }
        // 换网时延迟也从头测。直连有了新的回答，两条路才又能比较。
        let left = (1..=8).find(|&window| {
            let at = now + window * EVAL_WINDOW;
            let keepalive = ask(ctrl, at);
            answer_direct(ctrl, socket.addr(), keepalive, at + 30 * MS);
            ctrl.update_routes(at + 30 * MS, true);
            ctrl.peers[&node(2)].route != RouteKey::Direct(socket.addr())
        });
        assert_eq!(left, if moved { None } else { Some(1) }, "没换网时这份证据足够离开直连");
        assert!(ctrl.peers[&node(2)].direct.active().is_some());
    }
}

/// 换网时到中继的会话可能还在（只是多了一块网卡），但在旧网络里测的、暂停的，都不再说明它现在的情况。
#[tokio::test]
async fn a_relay_starts_with_a_clean_record_on_a_new_uplink_even_if_its_session_survived() {
    let (mut harness, _relay, _socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
    let ctrl = &mut harness.control;
    let id = node(2);
    let path = PathId::Relays(RelayPath::new(&[node(ME)]).unwrap());
    let key = ctrl.view(&[], now).identity(id, &ctrl.peers[&id], path).unwrap();
    ctrl.peers.get_mut(&id).unwrap().ledger.suspend(key, now);
    assert!(!ctrl.view(&[], now).alive(id, &ctrl.peers[&id], path));

    ctrl.uplink.local(["192.168.1.2".parse().unwrap()]);
    assert!(ctrl.uplink.local(["10.0.0.2".parse().unwrap()]));
    ctrl.uplink_changed(now);
    let view = ctrl.view(&[], now);
    let renewed = view.identity(id, &ctrl.peers[&id], path).unwrap();
    assert_eq!(renewed.link, key.link, "会话没有变");
    assert_ne!(renewed, key);
    assert!(view.alive(id, &ctrl.peers[&id], path), "旧网络里的暂停不带到新网络");
}

/// 同一条中继既有成对复测的结论，又有大小包的往返，两份证据都要写到候选上。不然在用的中继过载时，
/// 这条已经验证过的反而要等到成对复测的结果过期才会被选。
#[tokio::test]
async fn a_paired_result_does_not_hide_the_round_trips_of_the_same_relay() {
    let (mut harness, _relay, _socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
    let ctrl = &mut harness.control;
    let id = node(2);
    let path = PathId::Relays(RelayPath::new(&[node(ME)]).unwrap());
    let basis = ctrl.view(&[], now).basis(id, &ctrl.peers[&id], path).unwrap();
    for size in [probe::Size::Large, probe::Size::Small] {
        ctrl.peers.get_mut(&id).unwrap().ledger.answered(basis, size, crate::estimate::ReturnPath::Relayed, now - 30 * MS, now);
    }
    let candidates = ctrl.view(&[], now).candidates(id, &ctrl.peers[&id]);
    let quality = candidates.iter().find(|c| c.path == path).unwrap().quality;
    assert!(quality.reliable.is_some(), "{quality:?}");
    assert_eq!(quality.measured_at(), Some(now), "{quality:?}");
}

/// 路一直是候选，但每换一次网它就是另一个身份。旧身份的记录没有人再读，不能一直留着。
#[tokio::test]
async fn records_of_former_identities_are_dropped_while_the_path_stays_a_candidate() {
    let (mut harness, _relay, _socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
    let ctrl = &mut harness.control;
    let id = node(2);
    let path = PathId::Relays(RelayPath::new(&[node(ME)]).unwrap());
    let mut at = now;
    for host in 0..20 {
        // 第一次见到的地址只作基线。
        if ctrl.uplink.local([std::net::IpAddr::from([192, 168, 1, host])]) {
            ctrl.uplink_changed(at);
        }
        let key = ctrl.view(&[], at).identity(id, &ctrl.peers[&id], path).unwrap();
        ctrl.peers.get_mut(&id).unwrap().ledger.suspend(key, at);
        at += Duration::from_secs(60);
        ctrl.update_routes(at, true);
        assert!(ctrl.peers[&id].paths.candidates.iter().any(|c| c.path == path));
    }
    let kept = ctrl.peers[&id].ledger.len();
    assert!(kept <= 3, "两分钟没有动过的旧身份都该丢掉了，还留着 {kept} 条");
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
    ctrl.uplink_changed(start + EVAL_WINDOW);
    ctrl.update_routes(start + EVAL_WINDOW + TICK, false);
    assert_eq!(built(ctrl), before + 2, "换网马上重新枚举，不等下一个窗口");
}

/// 一轮成对复测的中途那条路中断过：这一轮说明不了恢复之后的情况，马上结束，不等报告，也不让这条路退避。
#[tokio::test]
async fn a_round_ends_when_its_path_is_interrupted_and_another_may_start_at_once() {
    let (mut harness, relay, socket, begin, _) = suspicious_direct(SessionLeg::Accepted(7)).await;
    let [RoundStep::Open { round: old }, _] = round_steps(&harness, &socket, &relay).await else { panic!("先请求开始一轮") };
    harness.control.matrix.drain(node(ME));
    harness.control.update_routes(begin + TICK, false);
    let [RoundStep::Open { round: new }, _] = round_steps(&harness, &socket, &relay).await else { panic!("应该重新开始一轮") };
    assert_ne!(new, old);
}

/// 本机会话的一次采样还在等的时候，这条路中断过又恢复了，随后测到了新的证据。以前那次采样不管是迟到还是超时，
/// 说的都是中断之前，不能把新的证据作废。
#[tokio::test]
async fn a_sample_from_before_an_interruption_does_not_void_what_was_measured_after_it() {
    for (interrupted, answered) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut harness, relay) = own_relay_harness();
        let (id, start) = (node(2), Instant::now());
        let path = PathId::Relays(RelayPath::new(&[node(ME)]).unwrap());
        harness.control.update_routes(start, true);
        let ping = probes_sent(&relay)[0];
        if interrupted {
            harness.control.matrix.drain(node(ME));
        }
        let at = start + 10 * MS;
        let basis = harness.control.view(&[], at).basis(id, &harness.control.peers[&id], path).unwrap();
        for size in [probe::Size::Large, probe::Size::Small] {
            let ledger = &mut harness.control.peers.get_mut(&id).unwrap().ledger;
            ledger.answered(basis, size, crate::estimate::ReturnPath::Relayed, start, at);
        }
        let late = start + PROBE_TIMEOUT_MAX + TICK;
        if answered {
            let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
            harness.control.on_path_pong(id, &pong, late);
        } else {
            harness.control.update_routes(late, false);
        }
        let view = harness.control.view(&[], late);
        let peer = &harness.control.peers[&id];
        let kept = view.basis(id, peer, path).and_then(|basis| peer.ledger.confirmed(basis, late, f64::INFINITY, None));
        assert_eq!(kept.is_some(), interrupted, "中断过={interrupted}，迟到={answered}");
    }
}

/// 在用的路中断过。中断之前发的探测现在才有回答，说明不了它现在通不通。
#[tokio::test]
async fn an_answer_from_before_an_interruption_does_not_vouch_for_the_path_in_use() {
    for interrupted in [false, true] {
        let (mut harness, relay) = own_relay_harness();
        let (id, start) = (node(2), Instant::now());
        harness.control.update_routes(start, true);
        let ping = probes_sent(&relay)[0];
        harness.control.peers.get_mut(&id).unwrap().hint = Some(RouteHint::PathProbeSilent);
        if interrupted {
            harness.control.matrix.drain(node(ME));
        }
        let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
        harness.control.on_path_pong(id, &pong, start + 20 * MS);
        assert_eq!(harness.control.peers[&id].hint.is_some(), interrupted);
    }
}

/// 本节点自己的 relay 要下线时先停用经它的路。它又正常服务之后，以前测的不再算数。
#[tokio::test]
async fn evidence_on_this_nodes_own_relay_does_not_outlive_its_going_offline() {
    let (mut harness, relay) = own_relay_harness();
    let (id, start) = (node(2), Instant::now());
    let path = PathId::Relays(RelayPath::new(&[node(ME)]).unwrap());
    let mut basis = |state, step: u32| {
        *relay.state.lock().unwrap() = Some(state);
        let now = start + step * TICK;
        harness.control.poll(now);
        harness.control.view(&[], now).basis(id, &harness.control.peers[&id], path)
    };
    let before = basis(RelayState::Serving, 0).unwrap();
    assert_eq!(basis(RelayState::Overloaded, 1), Some(before), "过载不是中断");
    assert_eq!(basis(RelayState::Draining, 2), None);
    let after = basis(RelayState::Serving, 3).unwrap();
    assert!(after.key == before.key && after.generation > before.generation);
}
