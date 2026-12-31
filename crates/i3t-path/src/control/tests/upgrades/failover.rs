use super::*;
use crate::timing::HANDSHAKE_RETRY;

/// INIT 和 AUTH 都重传过，握手建立了会话，但没有可用的 RTT 样本。
async fn connect_unmeasured(harness: &mut Harness, socket: &Socket, key: &NodeKey, start: Instant) -> Instant {
    let active = HashSet::from([node(2)]);
    harness.control.poll_relays(start, &active);
    assert!(matches!(receive(socket).await.0, Frame::Init(_)));
    harness.control.poll_relays(start + HANDSHAKE_RETRY, &active);
    let Frame::Init(init) = receive(socket).await.0 else { panic!("缺少重传的 INIT") };
    let at = start + HANDSHAKE_RETRY + 20 * MS;
    let challenge = Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] });
    harness.control.on_relay_frame(socket.addr(), &challenge, at);
    assert!(matches!(receive(socket).await.0, Frame::Auth(_)));
    harness.control.poll_relays(at + HANDSHAKE_RETRY, &active);
    let Frame::Auth(auth) = receive(socket).await.0 else { panic!("缺少重传的 AUTH") };
    let at = at + HANDSHAKE_RETRY + 20 * MS;
    let observed = harness.me();
    let message = Accepted::signed_message(node(3), node(ME), &auth.nonce, 30, observed);
    let signature = *key.sign(Accepted::PURPOSE, &message).as_bytes();
    let ok = Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 30, observed, signature });
    harness.control.on_relay_frame(socket.addr(), &ok, at);
    assert!(harness.control.relays[&node(3)].link.rtt().is_none());
    at
}

#[tokio::test]
async fn an_available_unmeasured_session_rescues_a_suspended_last_route_in_both_modes() {
    for mode in [RoutingMode::DirectFirst, RoutingMode::LowestCost] {
        let (mut harness, local) = own_relay_harness();
        let remote = Socket::new().await;
        let id = node(2);
        let start = Instant::now();
        let key = configure_remote(&mut harness, &remote, mode, start);
        harness.control.update_routes(start, true);
        let old = harness.control.peers[&id].route;
        let mut now = start;
        for _ in 0..5 {
            now += EVAL_WINDOW;
            harness.control.update_routes(now, true);
            let _ = probes_sent(&local);
            if harness.control.peers[&id].probe.suspended(old, now) {
                break;
            }
        }
        assert!(harness.control.peers[&id].probe.suspended(old, now));
        let ready = connect_unmeasured(&mut harness, &remote, &key, now + TICK).await;
        harness.control.update_routes(ready, false);
        let peer = &harness.control.peers[&id];
        let view = harness.control.view(&[], ready);
        let new = PathId::Relays(RelayPath::new(&[node(3)]).unwrap());
        assert!(view.alive(id, peer, new));
        assert!(!view.alive(id, peer, old.path().unwrap()));
        assert_eq!(peer.paths.candidates.len(), 1);
        assert_eq!(Some(peer.paths.candidates[0].path), old.path());
        assert_eq!(peer.route.path(), Some(new), "{mode:?} 不必等首次保活才换路");
    }
}

#[tokio::test]
async fn empty_snapshots_wait_for_a_window_new_demand_or_a_topology_change() {
    // 只有节点 2 挂靠了中继，其他对端都没有出口。
    let peers: Vec<(u32, &[SocketAddr])> = std::iter::once(2).chain(4..132).map(|id| (id, &[][..])).collect();
    let mut harness = Harness::new(&peers);
    let start = Instant::now();
    let socket = Socket::new().await;
    let key = configure_remote(&mut harness, &socket, RoutingMode::DirectFirst, start);
    let c = &mut harness.control;
    c.peers[&node(2)].slot.last_demand.touch(&c.shared.clock);
    c.update_routes(start, true);
    assert_eq!(c.peers[&node(2)].route, RouteKey::None);
    let route = connect_remote(&mut harness, &socket, &key, start).await;
    let c = &mut harness.control;
    let begin = start + TICK;
    c.update_routes(begin, false);
    assert_eq!(c.peers[&node(2)].route, route, "首跳建立时及时恢复");
    assert_eq!(c.entries(begin).len(), 1);
    let count = |c: &Control| (4..132).map(|raw| c.peers[&node(raw)].paths.refreshes).sum::<usize>();
    let before = count(c);
    for tick in 1..=100 {
        c.update_routes(begin + tick * TICK, tick == 100);
    }
    assert_eq!(count(c) - before, 128, "每个空快照只在评估窗口重算一次");
    let now = begin + EVAL_WINDOW;
    let id = node(4);
    let before = count(c);
    for tick in 1..=5 {
        c.peers[&id].slot.last_demand.touch(&c.shared.clock);
        c.update_routes(now + tick * TICK, false);
    }
    assert_eq!(count(c) - before, 1, "有新需求的对端只额外重查一次");
    assert_eq!(c.peers[&id].route, RouteKey::None);
    let mut map = (*c.netmap).clone();
    map.peers.iter_mut().find(|p| p.id == id).unwrap().attached.push(Attachment { relay: node(3), rtt_ms: 10, shared: false });
    c.apply_netmap(Arc::new(map), now + 6 * TICK);
    c.update_routes(now + 6 * TICK, false);
    assert_eq!(c.peers[&id].route, route, "挂靠更新应立即唤醒无路的对端");
}
