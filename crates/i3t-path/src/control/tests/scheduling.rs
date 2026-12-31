use super::*;
use crate::direct::Action;

const RTT: Duration = Duration::from_millis(240);

/// 每个对端直连 240 ms，唯一备选是报告耗时 150 ms 的本机中继。
fn competing(count: u32, endpoint: impl Fn(NodeId) -> SocketAddr) -> (Harness, Arc<OwnRelay>, Instant) {
    let ids = 2..=count + 1;
    let peers: Vec<_> = ids.clone().map(|id| (id, &[][..])).collect();
    let mut harness = Harness::new(&peers);
    let control = &mut harness.control;
    let clients = ids.map(|raw| (node(raw), SessionLeg::Accepted(u64::from(raw)))).collect();
    let relay = Arc::new(OwnRelay { clients, ..OwnRelay::default() });
    control.shared.local_relay.set(Arc::clone(&relay) as Arc<dyn crate::LocalRelay>).ok().unwrap();
    let mut map = (*control.netmap).clone();
    for peer in &mut map.peers {
        peer.quality_probes = true;
        peer.attached = vec![Attachment { relay: node(ME), rtt_ms: 150, shared: false }];
    }
    let start = Instant::now();
    control.apply_netmap(Arc::new(map), start);
    for (&id, peer) in &mut control.peers {
        peer.slot.last_demand.touch(&control.shared.clock);
        let addr = endpoint(id);
        let direct = &mut peer.direct;
        let Some(Action::Ping { nonce, .. }) = direct.on_ping(addr, probe::Size::Small, start) else { panic!() };
        let Some(Action::Ping { nonce, .. }) = direct.on_small_pong(addr, &nonce, start + RTT) else { panic!() };
        direct.on_large_pong(addr, &nonce, start + 2 * RTT).unwrap();
    }
    let up = start + 2 * RTT;
    control.update_routes(up, true);
    assert!(control.peers.values().all(|p| matches!(p.route, RouteKey::Direct(_))));
    (harness, relay, up)
}

#[tokio::test]
async fn every_busy_peer_can_verify_both_sizes_even_when_demand_exceeds_the_send_budget() {
    let (mut harness, relay, up) = competing(64, |id| addr(&format!("127.0.0.1:{}", 20330 + id.get())));
    let mut sent: HashMap<NodeId, Vec<(Instant, probe::Size)>> = HashMap::new();
    // 备选实际比直连慢，且没有第二条可用备选，因此每个对端都继续争用额度。
    // 模拟 20 秒，哈希表在整个过程中不增删。16/s 的额度无法满足每人每 3 秒一次。
    for tick in 1..=400 {
        let now = up + tick * TICK;
        harness.control.update_routes(now, tick % 100 == 0);
        for (peer, frame) in std::mem::take(&mut *relay.sent.lock().unwrap()) {
            let i3t_proto::Datagram::Relayed { packet, .. } = i3t_proto::Datagram::parse(&frame).unwrap() else { panic!() };
            let ping = probe::Ping::parse(packet).unwrap();
            assert_eq!(harness.control.peers[&peer].standby.expected_size(&ping.nonce, now), Some(ping.size));
            let pong = harness.signed_pong(peer, ping.nonce, addr("0.0.0.0:0"), ping.size);
            harness.control.on_path_pong(peer, &pong, now + 260 * MS);
            sent.entry(peer).or_default().push((now, ping.size));
        }
    }
    assert_eq!(sent.len(), 64);
    assert!(sent.values().map(Vec::len).sum::<usize>() <= 8 + 16 * 20);
    for samples in sent.values() {
        assert!(samples.len() >= 4, "每个对端至少完成两对大小包，实际为 {samples:?}");
        assert!(samples.windows(2).all(|pair| pair[0].1 != pair[1].1));
        assert!(samples.last().unwrap().0 >= up + Duration::from_secs(15));
    }
}

#[tokio::test]
async fn pending_loss_checks_only_preempt_speed_verification_once_admitted() {
    for (jitter, full, delay) in [(6., false, TICK), (0., true, TICK), (0., true, crate::timing::PROBE_TIMEOUT_MAX)] {
        let socket = Socket::new().await;
        let (mut harness, relay, up) = competing(1, |_| socket.addr());
        let id = node(2);
        let control = &mut harness.control;
        let mut peer = control.peers.remove(&id).unwrap();
        let sent = up + PROBE_INTERVAL;
        let retry = sent + 4 * RTT;
        for now in [sent, retry] {
            let policy = direct_policy(&control.shared, true, false, control.mode, &[], &peer, now);
            peer.direct.poll(now, &policy);
        }
        assert!(peer.direct.loss_suspected());
        // 修改本轮缓存的候选。抖动差为 6ms 时不符合可靠性门槛，但依然满足提速门槛。
        let c = peer.paths.candidates.iter_mut().find(|c| matches!(c.path, PathId::Relays(_))).unwrap();
        c.legs.last_mut().unwrap().segment.jitter_ms = jitter;
        c.cost_ms = crate::cost::path_cost(&c.legs.iter().map(|leg| leg.segment).collect::<Vec<_>>(), 1, 0.);
        let d = peer.paths.candidates.iter().find(|c| matches!(c.path, PathId::Direct(_))).unwrap();
        let r = peer.paths.candidates.iter().find(|c| matches!(c.path, PathId::Relays(_))).unwrap();
        assert!(r.faster_than(d));
        assert_eq!(r.reliable_alternative_to(d), full);
        let mut scheduler = scheduler::Scheduler::new(retry);
        if full {
            for n in 3..9 {
                scheduler.account(node(n), true, None, None);
            }
        }
        control.view(&[], retry).poll_quality(id, &mut peer, &control.key, &mut scheduler, true, false);
        assert!(!peer.quality.running());
        assert_eq!(peer.quality.waiting_since, full.then_some(retry));
        let pings = probes_sent(&relay);
        assert_eq!(pings.len(), 1, "普通复核应继续发包");
        assert_eq!(peer.standby.expected_size(&pings[0].nonce, retry), Some(probe::Size::Large));

        if full {
            // 名额释放时及时启动复测，无需等到下个评估窗口，也不再接受备用探测的旧回包。
            let route = peer.standby.target().unwrap();
            let now = retry + delay;
            scheduler.begin();
            scheduler.account(id, false, peer.quality.waiting_since, None);
            control.view(&[], now).poll_quality(id, &mut peer, &control.key, &mut scheduler, true, false);
            assert!(peer.standby.target().is_none());
            if delay == TICK {
                assert!(peer.quality.running());
                assert!(matches!(socket.probe().await, Some(probe::Frame::Quality(_))));
            } else {
                assert!(!peer.quality.running());
                assert!(peer.quality.cooling(route.path().unwrap(), now));
            }
        }
    }
}

#[test]
fn ordinary_waiters_take_spare_tokens_in_age_order_and_preserve_running_pairs() {
    let start = Instant::now();
    let mut scheduler = scheduler::Scheduler::new(start);
    for id in 1..=6 {
        scheduler.account(node(id), true, None, None);
    }
    let now = start + MS;
    scheduler.account(node(8), false, None, Some(now));
    scheduler.account(node(9), false, None, Some(start));
    assert!(!scheduler.take_ordinary(node(7), now));
    assert!(scheduler.take_ordinary(node(8), now));
    assert!(scheduler.take_ordinary(node(9), now));
    assert!(!scheduler.take_ordinary(node(7), now));
    for _ in 0..6 {
        assert!(scheduler.take_pair(now));
    }
    assert!(!scheduler.take_pair(now));
}
