use super::*;
use crate::control::pacer::Stream;
use crate::routing::PathQuality;
use session::{Accepted, Challenge, Frame, Pong};

mod failover;
mod rotation;

/// 同一 UDP 会话上，转发给对端的探测与中继自己的保活分别应答。
async fn receive(remote: &Socket) -> (Frame, Vec<probe::Ping>) {
    let mut forwarded = Vec::new();
    loop {
        let mut buf = [0; 2048];
        let len = tokio::time::timeout(Duration::from_secs(1), remote.0.recv(&mut buf)).await.unwrap().unwrap();
        if let Ok(i3t_proto::Datagram::Relayed { packet, .. }) = i3t_proto::Datagram::parse(&buf[..len]) {
            forwarded.push(probe::Ping::parse(packet).unwrap());
        } else {
            return (Frame::parse(&buf[..len]).unwrap(), forwarded);
        }
    }
}

fn answer(harness: &mut Harness, ping: &probe::Ping, at: Instant) {
    assert_eq!((ping.src, ping.dst), (node(ME), node(2)));
    let pong = harness.signed_pong(ping.dst, ping.nonce, addr("0.0.0.0:0"), ping.size);
    harness.control.on_path_pong(ping.dst, &pong, at);
}

fn configure_remote(harness: &mut Harness, remote: &Socket, mode: RoutingMode, start: Instant) -> NodeKey {
    let relay = node(3);
    let key = NodeKey::generate().unwrap();
    let mut map = (*harness.control.netmap).clone();
    map.me.routing = Some(mode);
    map.peers[0].attached = vec![Attachment { relay, rtt_ms: 10, shared: false }];
    map.relays.push(i3t_model::netmap::Relay {
        id: relay,
        key: key.public(),
        name: "remote".into(),
        udp: vec![remote.addr()],
        tcp: vec![],
    });
    harness.control.apply_netmap(Arc::new(map), start);
    key
}

async fn connect_remote(harness: &mut Harness, remote: &Socket, key: &NodeKey, begin: Instant) -> RouteKey {
    harness.control.poll_relays(begin, &HashSet::from([node(2)]));
    accept_relay(harness, node(3), remote, key, begin).await
}

async fn accept_relay(harness: &mut Harness, relay: NodeId, remote: &Socket, key: &NodeKey, begin: Instant) -> RouteKey {
    let observed = harness.me();
    let Frame::Init(init) = receive(remote).await.0 else { panic!("应开始中继握手") };
    let challenge = Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] });
    harness.control.on_relay_frame(remote.addr(), &challenge, begin + 20 * MS);
    let Frame::Auth(auth) = receive(remote).await.0 else { panic!("应回答中继质询") };
    let message = Accepted::signed_message(relay, node(ME), &auth.nonce, 30, observed);
    let signature = *key.sign(Accepted::PURPOSE, &message).as_bytes();
    let ok = Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 30, observed, signature });
    harness.control.on_relay_frame(remote.addr(), &ok, begin + 40 * MS);
    RouteKey::Relay { path: RelayPath::new(&[relay]).unwrap(), via: Via::Udp(harness.control.relays[&relay].link.udp_conn().unwrap()) }
}

async fn answer_first_hop(harness: &mut Harness, remote: &Socket, sent: Instant) -> Vec<probe::Ping> {
    harness.control.poll_relays(sent, &HashSet::from([node(2)]));
    answer_keepalive(harness, node(3), remote, sent).await
}

async fn answer_keepalive(harness: &mut Harness, relay: NodeId, remote: &Socket, sent: Instant) -> Vec<probe::Ping> {
    let (Frame::Ping(ping), forwarded) = receive(remote).await else { panic!("缺少中继保活") };
    let pong = Frame::Pong(Pong { nonce: ping.nonce, size: ping.size, observed: harness.me() });
    let now = sent + 20 * MS;
    harness.control.on_relay_frame(remote.addr(), &pong, now);
    assert_eq!(harness.control.relays[&relay].link.last_answer(), Some(now));
    forwarded
}

#[tokio::test]
async fn a_cheaper_relay_must_forward_probes_before_taking_traffic() {
    for mode in [RoutingMode::DirectFirst, RoutingMode::LowestCost] {
        let (mut harness, local) = own_relay_harness();
        let remote = Socket::new().await;
        let id = node(2);
        // 先用本机的 150 ms 会话，随后接入一个估计只需 20 + 10 ms 的中继。
        let start = Instant::now();
        let via_local = RouteKey::Relay { path: RelayPath::new(&[node(ME)]).unwrap(), via: Via::Local };
        let key = configure_remote(&mut harness, &remote, mode, start);
        harness.control.update_routes(start, true);
        assert_eq!(harness.control.peers[&id].route, via_local);
        answer(&mut harness, &probes_sent(&local)[0], start + 150 * MS);

        let via_remote = connect_remote(&mut harness, &remote, &key, start + 150 * MS).await;

        // 前一分钟仅首跳应答，后一分钟恢复转发。两阶段的挂靠报告和保活 RTT 完全相同。
        let mut dropped = 0;
        for window in 1..=24 {
            let now = start + window * EVAL_WINDOW;
            harness.control.update_routes(now, true);
            for ping in probes_sent(&local) {
                answer(&mut harness, &ping, now + 150 * MS);
            }
            let sent = now + PATH_PROBE_APART;
            harness.control.update_routes(sent, false);
            let forwarded = answer_first_hop(&mut harness, &remote, sent).await;
            if window <= 12 {
                dropped += forwarded.len();
                assert_eq!(harness.control.peers[&id].route, via_local, "{mode:?} 第 {window} 窗，首跳可达但转发无应答");
            } else {
                for ping in forwarded {
                    answer(&mut harness, &ping, sent + 30 * MS);
                }
            }
        }
        assert!(dropped > 0, "{mode:?} 应主动探测远端中继的转发能力");
        assert_eq!(harness.control.peers[&id].route, via_remote, "{mode:?} 持续复核通过后应能切换");
    }
}

#[tokio::test]
async fn a_single_hop_relay_that_stops_forwarding_is_left_even_when_its_session_is_healthy() {
    use crate::timing::MAX_TIMEOUTS;

    async fn answer_direct(harness: &mut Harness, socket: &Socket, now: Instant) {
        let Some(probe::Frame::Ping(ping)) = socket.probe().await else { panic!("缺少直连探测") };
        let pong = harness.signed_pong(ping.dst, ping.nonce, harness.me(), ping.size);
        harness.control.on_pong(socket.addr(), &pong, now);
    }

    for mode in [RoutingMode::DirectFirst, RoutingMode::LowestCost] {
        let endpoint = Socket::new().await;
        let mut harness = Harness::new(&[(2, &[endpoint.addr()])]);
        let id = node(2);
        let remote = Socket::new().await;
        let start = Instant::now();
        let key = configure_remote(&mut harness, &remote, mode, start);
        harness.control.peers[&id].slot.last_demand.touch(&harness.control.shared.clock);

        // 直连 240 ms，第三方中继 20 + 10 ms。先等备选探测通过、正常换路。
        let wan = RouteKey::Direct(endpoint.addr());
        let rtt = 240 * MS;
        let up = start + 2 * rtt;
        harness.control.poll_directs(start);
        answer_direct(&mut harness, &endpoint, start + rtt).await;
        answer_direct(&mut harness, &endpoint, up).await;
        harness.control.update_routes(up, true);
        assert_eq!(harness.control.peers[&id].route, wan);
        let via_remote = connect_remote(&mut harness, &remote, &key, up + MS).await;

        let mut dropped = 0;
        let mut confirmed = false;
        for window in 1..=14 {
            // 直连和中继自己的保活始终正常，只有转发给对端的探测会丢。
            let sent = up + window * EVAL_WINDOW;
            let in_use = harness.control.peers[&id].route == via_remote;
            let now = sent + rtt;
            harness.control.poll_directs(sent);
            answer_direct(&mut harness, &endpoint, now).await;
            assert_eq!(harness.control.peers[&id].direct.last_answer(), Some(now));
            harness.control.update_routes(now, true);
            let forwarded = answer_first_hop(&mut harness, &remote, now).await;

            let peer = &harness.control.peers[&id];
            if in_use && dropped == MAX_TIMEOUTS {
                assert_eq!(peer.route, wan, "{mode:?} 应切回健康直连");
                assert!(suspended(&harness, via_remote, now));
                break;
            }
            if in_use {
                assert_eq!(peer.route, via_remote, "{mode:?} 未连续超时前保留原路");
            }
            for ping in forwarded {
                if in_use && confirmed {
                    dropped += 1;
                    if dropped < MAX_TIMEOUTS {
                        // 单跳可能正在限速。超时先标记可疑，不能在五秒间隔内加速重试。
                        harness.control.update_routes(now + crate::timing::PROBE_TIMEOUT_MAX, false);
                        let peer = &harness.control.peers[&id];
                        assert!(peer.doubt);
                        assert_eq!(peer.health.expected_size(&ping.nonce), None);
                        assert_eq!(peer.route, via_remote);
                    }
                } else {
                    answer(&mut harness, &ping, now + 30 * MS);
                    confirmed |= in_use;
                }
            }
        }
        assert_eq!(dropped, MAX_TIMEOUTS, "{mode:?} 换路后必须继续探测单跳中继的转发能力");
        assert_eq!(harness.control.peers[&id].route, wan);
    }
}

#[tokio::test]
async fn a_suspended_single_hop_yields_to_an_available_overloaded_relay() {
    let (mut harness, local) = own_relay_harness();
    let remote = Socket::new().await;
    let (id, relay) = (node(2), node(3));
    let start = Instant::now();
    let key = configure_remote(&mut harness, &remote, RoutingMode::DirectFirst, start);
    harness.control.update_routes(start, true);
    let via_local = harness.control.peers[&id].route;
    assert!(matches!(via_local, RouteKey::Relay { via: Via::Local, .. }));
    answer(&mut harness, &probes_sent(&local)[0], start + 150 * MS);
    let via_remote = connect_remote(&mut harness, &remote, &key, start + 150 * MS).await;
    harness.control.relays.get_mut(&relay).unwrap().state = RelayState::Overloaded;
    for window in 1..=5 {
        let now = start + window * EVAL_WINDOW;
        harness.control.update_routes(now, true);
        let _ = probes_sent(&local);
        let peer = &harness.control.peers[&id];
        if suspended(&harness, via_local, now) {
            let view = harness.control.view(&[], now);
            assert!(view.alive(id, peer, via_remote.path().unwrap()));
            assert!(!view.alive(id, peer, via_local.path().unwrap()));
            assert_eq!(peer.paths.candidates.len(), 1);
            assert_eq!(peer.paths.candidates[0].path, via_remote.path().unwrap());
            assert_eq!(peer.route, via_remote, "可用的过载中继应优先于已暂停的中继");
            // 即便尚无首跳 RTT，单跳会话也可以用于故障兜底。
            assert_eq!(view.default_route(id, peer, &[], via_local.path()), via_remote.path());
            return;
        }
        assert_eq!(peer.route, via_local);
        answer_first_hop(&mut harness, &remote, now + PATH_PROBE_APART).await;
    }
    panic!("未暂停连续超时的中继");
}

#[tokio::test]
async fn a_new_first_hop_can_rescue_a_suspended_last_route_between_windows() {
    let (mut harness, local) = own_relay_harness();
    let remote = Socket::new().await;
    let id = node(2);
    let start = Instant::now();
    let key = configure_remote(&mut harness, &remote, RoutingMode::DirectFirst, start);
    harness.control.update_routes(start, true);
    let via_local = harness.control.peers[&id].route;
    for window in 1..=5 {
        let now = start + window * EVAL_WINDOW;
        harness.control.update_routes(now, true);
        let _ = probes_sent(&local);
        if suspended(&harness, via_local, now) {
            let via_remote = connect_remote(&mut harness, &remote, &key, now + MS).await;
            harness.control.update_routes(now + TICK, false);
            assert_eq!(harness.control.peers[&id].route, via_remote);
            return;
        }
    }
    panic!("未暂停连续超时的中继");
}

#[tokio::test]
async fn a_readded_relay_has_to_win_three_windows_on_the_new_session() {
    let (mut harness, local) = own_relay_harness();
    let remote = Socket::new().await;
    let id = node(2);
    let start = Instant::now();
    let key = configure_remote(&mut harness, &remote, RoutingMode::LowestCost, start);
    harness.control.update_routes(start, true);
    let via_local = harness.control.peers[&id].route;
    answer(&mut harness, &probes_sent(&local)[0], start + 150 * MS);
    let mut via_remote = connect_remote(&mut harness, &remote, &key, start + 150 * MS).await;
    for window in 1..=5 {
        let sent = start + window * EVAL_WINDOW;
        if window == 3 {
            let restored = Arc::clone(&harness.control.netmap);
            let mut removed = (*restored).clone();
            removed.relays.clear();
            removed.peers[0].attached.clear();
            let change = sent - Duration::from_secs(1);
            harness.control.apply_netmap(Arc::new(removed), change);
            harness.control.apply_netmap(restored, change + MS);
            let new_session = connect_remote(&mut harness, &remote, &key, change + 2 * MS).await;
            assert_eq!(new_session.path(), via_remote.path());
            assert_ne!(new_session, via_remote);
            via_remote = new_session;
        }
        harness.control.update_routes(sent, false);
        let now = sent + 150 * MS;
        answer(&mut harness, &probes_sent(&local)[0], now);
        // 每窗都提供已完成复核的新样本，确保只有入口编号变化才能清掉连胜。
        let ctrl = &mut harness.control;
        let mut peer = ctrl.peers.remove(&id).unwrap();
        let entries = ctrl.entries(now);
        let view = ctrl.view(&entries, now);
        let basis = view.basis(id, &peer, via_remote.path().unwrap()).unwrap();
        for size in [probe::Size::Large, probe::Size::Small] {
            peer.ledger.answered(basis, size, crate::estimate::ReturnPath::Relayed, sent, now);
        }
        view.decide(id, &mut peer, true);
        assert_eq!(peer.selector.current(), if window < 5 { via_local.path() } else { via_remote.path() }, "第 {window} 窗");
        ctrl.peers.insert(id, peer);
    }
}

/// 首跳之后的中继重启、骨干断过，本节点看不到会话换了编号，只看到这条路有一阵不是候选。那之前测的说的是断开以前的那条链。
#[tokio::test]
async fn evidence_from_before_a_path_stopped_being_a_candidate_does_not_count_when_it_is_back() {
    let (mut harness, _local) = own_relay_harness();
    let (remote, direct) = (Socket::new().await, Socket::new().await);
    let id = node(2);
    let start = Instant::now();
    let key = configure_remote(&mut harness, &remote, RoutingMode::DirectFirst, start);
    let mut map = (*harness.control.netmap).clone();
    map.me.reach = None;
    harness.control.apply_netmap(Arc::new(map), start);
    validate(&mut harness, 2, &direct, start).await;
    let path = connect_remote(&mut harness, &remote, &key, start).await.path().unwrap();
    let ctrl = &mut harness.control;
    let mut now = start + 100 * MS;
    ctrl.update_routes(now, true);
    let basis = |ctrl: &Control, path| ctrl.view(&[], now).basis(id, &ctrl.peers[&id], path).unwrap();
    let tested = basis(ctrl, path);
    let compared = basis(ctrl, PathId::Direct(direct.addr()));
    let ledger = &mut ctrl.peers.get_mut(&id).unwrap().ledger;
    for size in [probe::Size::Large, probe::Size::Small] {
        ledger.answered(tested, size, crate::estimate::ReturnPath::Relayed, now - 20 * MS, now);
    }
    ledger.report_loss(tested, super::super::ledger::Loss { at: now, direct: compared, direct_lost: 20, relay_lost: 0, affected: 6 });

    let mut quality = |ctrl: &mut Control| {
        now += TICK;
        ctrl.update_routes(now, false);
        ctrl.peers[&id].paths.candidates.iter().find(|c| c.path == path).map(|c| c.quality)
    };
    let before = quality(ctrl).unwrap();
    assert!(before.reliable.is_some() && before.measured.is_some(), "{before:?}");
    let attached = Arc::clone(&ctrl.netmap);
    let mut detached = (*attached).clone();
    detached.peers[0].attached.clear();
    ctrl.apply_netmap(Arc::new(detached), start);
    assert_eq!(quality(ctrl), None, "对端没挂在它上面，不是候选");
    ctrl.apply_netmap(attached, start);
    assert_eq!(quality(ctrl), Some(PathQuality::default()));
    assert_eq!(ctrl.view(&[], start).identity(id, &ctrl.peers[&id], path), Some(tested.key), "首跳的会话没有变");
}

/// 旧会话在探测超时前后被替换，均不能让同地址的新会话背上 30 秒的退避。
#[tokio::test]
async fn replacing_a_remote_session_drops_pending_probes_and_their_backoff() {
    for expired in [false, true] {
        let (mut harness, local) = own_relay_harness();
        let remote = Socket::new().await;
        let id = node(2);
        let start = Instant::now();
        let key = configure_remote(&mut harness, &remote, RoutingMode::LowestCost, start);
        harness.control.update_routes(start, true);
        answer(&mut harness, &probes_sent(&local)[0], start + 150 * MS);
        let old = connect_remote(&mut harness, &remote, &key, start + 150 * MS).await;
        let at = start + EVAL_WINDOW;
        harness.control.update_routes(at, true);
        answer(&mut harness, &probes_sent(&local)[0], at + 150 * MS);
        let sent = at + PATH_PROBE_APART;
        harness.control.update_routes(sent, false);
        let pings = answer_first_hop(&mut harness, &remote, sent).await;
        let [ping] = pings.as_slice() else { panic!("应在旧会话上复核备选中继") };
        let tested = harness.control.peers[&id].verifier.ordinary().unwrap();
        assert_eq!(Some(tested.key.path), old.path());

        let change = if expired { sent + crate::timing::PROBE_TIMEOUT_MAX } else { sent + 150 * MS };
        harness.control.update_routes(change, false);
        assert_eq!(harness.control.peers[&id].ledger.blocked(tested.key, change), expired);
        let restored = Arc::clone(&harness.control.netmap);
        let mut removed = (*restored).clone();
        removed.relays.clear();
        removed.peers[0].attached.clear();
        harness.control.apply_netmap(Arc::new(removed), change);
        harness.control.update_routes(change, false);
        let peer = &harness.control.peers[&id];
        assert!(peer.verifier.expected_size(&ping.nonce, change).is_none());
        assert_eq!(peer.pacer.last(Stream::Standby), Some(sent), "会话重建不能绕过对端级探测间隔");

        harness.control.apply_netmap(restored, change + TICK);
        let new = connect_remote(&mut harness, &remote, &key, change + 2 * TICK).await;
        assert_eq!(old.path(), new.path());
        assert_ne!(old, new);
        let mut now = change + 3 * TICK;
        let window = at + EVAL_WINDOW;
        while now <= window + EVAL_WINDOW {
            harness.control.update_routes(now, now == window || now == window + EVAL_WINDOW);
            let peer = &harness.control.peers[&id];
            assert!(!harness.control.view(&[], now).blocked(id, peer, new.path().unwrap()));
            if peer.verifier.ordinary().is_some_and(|basis| Some(basis.key.path) == new.path())
                && peer.pacer.last(Stream::Standby) == Some(now)
            {
                break;
            }
            for ping in probes_sent(&local) {
                answer(&mut harness, &ping, now + 150 * MS);
            }
            now += TICK;
        }
        assert!(now <= window + EVAL_WINDOW, "新会话迟迟未获复核，旧探测已超时={expired}");
    }
}
