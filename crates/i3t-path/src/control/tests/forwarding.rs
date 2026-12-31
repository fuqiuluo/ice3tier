//! 会话存活与中继能否把包交给对端是两件事。用同一组去程掩码建立中继，再单独改变转发情况。

use super::*;
use crate::direct::Action;
use crate::timing::MAX_TIMEOUTS;

#[tokio::test]
async fn uplink_changes_invalidate_dynamic_as_paths_but_port_changes_do_not() {
    use i3t_model::local::live::LocalBgp;

    let mut harness = Harness::new(&[(2, &[])]);
    let control = &mut harness.control;
    let start = Instant::now();
    control.refresh_endpoints(start);
    let ip = "11.0.0.2".parse().unwrap();
    let paths = &control.shared.as_paths;
    let query = paths.next_bgp(&[ip], None, start).unwrap();
    paths.record_bgp(query, Some(LocalBgp { prefix: "11.0.0.0/24".parse().unwrap(), as_path: vec![64496, 64499], age_secs: 0 }));

    // 测试端口固定绑定到本机回环。先模拟上次采样仅端口不同，再模拟本机上联 IP 改变。
    let port = control.local_candidates[0].port();
    control.local_candidates[0].set_port(port.wrapping_add(1));
    control.local_dirty = true;
    control.refresh_endpoints(start + TICK);
    assert_eq!(control.local_candidates[0].port(), port);
    let before = control.shared.as_paths.snapshot();
    assert!(before.segment(node(2), ip, None, start + TICK).is_some());

    control.local_candidates = vec![addr("192.0.2.1:20330")];
    control.local_dirty = true;
    let now = start + 2 * TICK;
    control.refresh_endpoints(now);
    let paths = &control.shared.as_paths;
    let current = paths.snapshot();
    assert!(current.path(ip, None, now).is_none());
    assert!(current.segment(node(2), ip, None, now).is_none());
    assert_eq!(paths.next_bgp(&[ip], None, now).unwrap().ip(), ip);
}

#[tokio::test]
async fn uplink_changes_only_on_a_matching_observers_public_ip_replacement() {
    async fn answer(control: &mut Control, socket: &Socket, observed: SocketAddr, now: Instant) {
        let mut data = [0u8; 128];
        let len = tokio::time::timeout(Duration::from_secs(1), socket.0.recv(&mut data)).await.unwrap().unwrap();
        let Ok(i3t_proto::Datagram::AddrQuery(query)) = i3t_proto::Datagram::parse(&data[..len]) else { panic!() };
        let reply = i3t_proto::addr::Reply { nonce: query.nonce, observed };
        control.handle(Ctrl::Frame { from: socket.addr(), frame: Inbound::AddrReply(reply) }, now);
    }

    let mut harness = Harness::new(&[]);
    let control = &mut harness.control;
    let a = Socket::new().await;
    let b = Socket::new().await;
    control.addr_query = AddrQuery::new([a.addr(), b.addr()]);
    let start = Instant::now();
    let query = control.shared.as_paths.next_bgp(&["11.0.0.1".parse().unwrap()], None, start).unwrap();
    control.addr_query.poll(&control.shared.port, start);
    answer(control, &a, addr("12.0.0.1:4000"), start).await;
    answer(control, &b, addr("13.0.0.1:4000"), start).await;
    let now = start + Duration::from_secs(30);
    control.addr_query.poll(&control.shared.port, now);
    answer(control, &a, addr("12.0.0.1:5000"), now).await;
    assert!(control.shared.as_paths.is_current(&query));
    answer(control, &b, addr("13.0.0.2:4000"), now).await;
    assert!(!control.shared.as_paths.is_current(&query));

    // 旧观察过期后首次获得的应答只建立基线。
    let query = control.shared.as_paths.next_bgp(&["11.0.0.1".parse().unwrap()], None, now).unwrap();
    let later = now + Duration::from_secs(180);
    control.addr_query.poll(&control.shared.port, later);
    answer(control, &a, addr("12.0.0.2:5000"), later).await;
    assert!(control.shared.as_paths.is_current(&query));
}

#[tokio::test]
async fn a_silent_local_relay_cannot_trap_traffic_after_a_reliability_switch() {
    for lost in [MAX_TIMEOUTS - 1, MAX_TIMEOUTS] {
        let (mut harness, relay, socket, now) = super::automatic::paired_local_relay(SessionLeg::Accepted(7)).await;
        let id = node(2);
        let switched = now + EVAL_WINDOW;
        harness.control.update_routes(switched, true);
        let local = harness.control.peers[&id].route;
        assert!(matches!(local, RouteKey::Relay { via: Via::Local, .. }));
        let mut probes = 0;
        let mut back = None;
        for tick in 1..=320 {
            let sent = switched + tick * TICK;
            let ctrl = &mut harness.control;
            let peer = ctrl.peers.get_mut(&id).unwrap();
            let policy = direct_policy(&ctrl.shared, true, false, ctrl.mode, &[], peer, sent);
            for action in peer.direct.poll(sent, &policy).actions {
                let Action::Ping { to, nonce, size } = action else { continue };
                match size {
                    probe::Size::Small => assert!(peer.direct.on_small_pong(to, &nonce, sent + 30 * MS).is_none()),
                    probe::Size::Large => assert!(peer.direct.on_large_pong(to, &nonce, sent + 30 * MS).is_none()),
                }
            }
            ctrl.update_routes(sent, tick % 100 == 0);
            let peer = &ctrl.peers[&id];
            if peer.route != local {
                assert_eq!(peer.route, RouteKey::Direct(socket.addr()));
                assert_eq!(probes, MAX_TIMEOUTS);
                assert!(peer.probe.suspended(local, sent));
                assert!(matches!(peer.reason.cause, RouteCause::Failover { hint: RouteHint::PathProbeSilent, .. }));
                back = Some(sent);
                break;
            }
            for ping in probes_sent(&relay) {
                let peer = &harness.control.peers[&id];
                probes += 1;
                // 本机会话上的同一个 PING 同时检查转发能力并提供 RTT。
                assert_eq!(peer.paths.local.expected_size(&ping.nonce), Some(ping.size));
                assert_eq!(peer.probe.pending, Some((ping.nonce, sent)));
                if probes > lost {
                    let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
                    harness.control.on_path_pong(id, &pong, sent + 45 * MS);
                }
            }
        }
        assert!(probes >= MAX_TIMEOUTS);
        assert_eq!(back.is_some(), lost == MAX_TIMEOUTS);
    }
}

#[tokio::test]
async fn a_silent_last_route_keeps_probing_until_forwarding_resumes() {
    let (mut harness, relay) = own_relay_harness();
    let id = node(2);
    let start = Instant::now();
    harness.control.update_routes(start, true);
    let local = harness.control.peers[&id].route;
    assert!(matches!(local, RouteKey::Relay { via: Via::Local, .. }));
    // 初次测量早于落表。之后保留唯一会话，不能把尚能转发的方向也切断。
    probes_sent(&relay);
    for window in 1..=6 {
        let sent = start + window * EVAL_WINDOW;
        harness.control.update_routes(sent, true);
        let peer = &harness.control.peers[&id];
        assert_eq!(peer.route, local);
        let pings = probes_sent(&relay);
        let [ping] = pings.as_slice() else { panic!("应只有一份保活") };
        if peer.probe.suspended(local, sent) {
            assert!(peer.doubt, "仍在暂停期，不能当作已恢复并补发暂存包");
            let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
            harness.control.on_path_pong(id, &pong, sent + 40 * MS);
            harness.control.update_routes(sent + 40 * MS, false);
            let peer = &harness.control.peers[&id];
            assert!(!peer.probe.suspended(local, sent + 40 * MS));
            assert!(!peer.doubt);
            assert_eq!(peer.hint, None);
            return;
        }
    }
    panic!("连续超时后仍未标记中继转发失效");
}

#[tokio::test]
async fn a_signed_reply_on_a_different_return_path_only_confirms_forwarding() {
    let (mut harness, relay) = own_relay_harness();
    let id = node(2);
    let start = Instant::now();
    let mut netmap = (*harness.control.netmap).clone();
    netmap.me.reach = None;
    harness.control.apply_netmap(Arc::new(netmap), start);
    harness.control.update_routes(start, true);
    probes_sent(&relay);
    let mut previous = None;
    for window in 1..=5 {
        let sent = start + window * EVAL_WINDOW;
        harness.control.update_routes(sent, true);
        let pings = probes_sent(&relay);
        let [ping] = pings.as_slice() else { panic!("每窗只发一份保活") };
        assert_ne!(previous.replace(ping.size), Some(ping.size));
        let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
        harness.control.on_pong(addr("203.0.113.2:20330"), &pong, sent + 40 * MS);
        let peer = &harness.control.peers[&id];
        assert_eq!(peer.probe.pending, None);
        assert!(!peer.probe.suspended(peer.route, sent));
        assert!(peer.paths.local.measured().last_answer().is_none());
        assert!(peer.direct.active().is_none());
    }
}

#[tokio::test]
async fn persistent_failure_of_the_only_relay_does_not_rebuild_candidates_every_tick() {
    for mode in [RoutingMode::DirectFirst, RoutingMode::LowestCost] {
        let (mut harness, relay) = own_relay_harness();
        let id = node(2);
        let start = Instant::now();
        let mut map = (*harness.control.netmap).clone();
        map.me.routing = Some(mode);
        harness.control.apply_netmap(Arc::new(map), start);
        harness.control.update_routes(start, true);
        let local = harness.control.peers[&id].route;
        assert!(matches!(local, RouteKey::Relay { via: Via::Local, .. }));
        let mut suspended = false;
        for window in 1..=6 {
            let before = harness.control.peers[&id].paths.refreshes;
            for tick in 1..=100 {
                let now = start + (window - 1) * EVAL_WINDOW + tick * TICK;
                harness.control.update_routes(now, tick == 100);
                let _ = probes_sent(&relay);
                let peer = &harness.control.peers[&id];
                assert_eq!(peer.route, local);
                if !suspended && peer.probe.suspended(local, now) {
                    assert_eq!(peer.paths.refreshes, before + 1, "首次失效应立即重新枚举");
                    suspended = true;
                }
            }
            if matches!(window, 2 | 5 | 6) {
                assert_eq!(harness.control.peers[&id].paths.refreshes, before + 1, "{mode:?} 第 {window} 窗只需枚举一次");
            }
        }
        assert!(suspended);
    }
}
