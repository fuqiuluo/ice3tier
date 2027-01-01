//! 会话存活与中继能否把包交给对端是两件事。用同一组去程掩码建立中继，再单独改变转发情况。

use super::*;
use crate::direct::Action;
use crate::timing::MAX_TIMEOUTS;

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
            let peer = &harness.control.peers[&id];
            if peer.route != local {
                assert_eq!(peer.route, RouteKey::Direct(socket.addr()));
                assert_eq!(probes, MAX_TIMEOUTS);
                assert!(suspended(&harness, local, sent));
                assert!(matches!(peer.reason.cause, RouteCause::Failover { hint: RouteHint::PathProbeSilent, .. }));
                back = Some(sent);
                break;
            }
            for ping in probes_sent(&relay) {
                let peer = &harness.control.peers[&id];
                probes += 1;
                // 本机会话上的同一个 PING 同时检查转发能力并提供 RTT。
                assert_eq!(peer.local.expected_size(&ping.nonce), Some(ping.size));
                assert_eq!(peer.health.expected_size(&ping.nonce), Some(ping.size));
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
        if suspended(&harness, local, sent) {
            assert!(peer.doubt, "仍在暂停期，不能当作已恢复并补发暂存包");
            let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
            harness.control.on_path_pong(id, &pong, sent + 40 * MS);
            harness.control.update_routes(sent + 40 * MS, false);
            let peer = &harness.control.peers[&id];
            assert!(!suspended(&harness, local, sent + 40 * MS));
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
        assert_eq!(peer.health.expected_size(&ping.nonce), None);
        assert!(!suspended(&harness, peer.route, sent));
        let key = harness.control.view(&[], sent).local_key(id, peer).unwrap();
        assert!(peer.local.measured(key, peer.direct.link()).is_none());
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
        let mut silent = false;
        for window in 1..=6 {
            let before = harness.control.peers[&id].paths.generation();
            for tick in 1..=100 {
                let now = start + (window - 1) * EVAL_WINDOW + tick * TICK;
                harness.control.update_routes(now, tick == 100);
                let _ = probes_sent(&relay);
                let peer = &harness.control.peers[&id];
                assert_eq!(peer.route, local);
                if !silent && suspended(&harness, local, now) {
                    assert_eq!(peer.paths.generation(), before + 1, "首次失效应立即重新枚举");
                    silent = true;
                }
            }
            // 每三个探测没有回答就暂停一次，在第 3、6 窗；其余的窗口里没有新的变化。
            if matches!(window, 2 | 4 | 5) {
                assert_eq!(harness.control.peers[&id].paths.generation(), before + 1, "{mode:?} 第 {window} 窗只需枚举一次");
            }
        }
        assert!(silent);
    }
}
