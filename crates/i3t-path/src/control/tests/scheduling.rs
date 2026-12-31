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
            assert_eq!(harness.control.peers[&peer].verifier.expected_size(&ping.nonce, now), Some(ping.size));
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
        control.view(&[], retry).poll_verifier(id, &mut peer, &control.key, &mut scheduler);
        assert!(!peer.verifier.in_round());
        assert_eq!(peer.verifier.queued(), full.then_some(retry));
        let pings = probes_sent(&relay);
        assert_eq!(pings.len(), 1, "普通复核应继续发包");
        assert_eq!(peer.verifier.expected_size(&pings[0].nonce, retry), Some(probe::Size::Large));

        if full {
            // 名额释放时及时启动复测，无需等到下个评估窗口，也不再接受备用探测的旧回包。
            let tested = peer.verifier.ordinary().unwrap();
            let now = retry + delay;
            scheduler.begin();
            scheduler.account(id, false, peer.verifier.queued(), None);
            control.view(&[], now).poll_verifier(id, &mut peer, &control.key, &mut scheduler);
            assert!(peer.verifier.ordinary().is_none());
            if delay == TICK {
                assert!(peer.verifier.in_round());
                assert!(matches!(socket.probe().await, Some(probe::Frame::Round(_))));
            } else {
                assert!(!peer.verifier.in_round());
                assert!(peer.ledger.cooling(tested, now));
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
    scheduler.account(node(8), false, None, Some(scheduler::Ordinary::Waiting(now)));
    scheduler.account(node(9), false, None, Some(scheduler::Ordinary::Waiting(start)));
    assert!(!scheduler.take_ordinary(node(7), now, false));
    assert!(scheduler.take_ordinary(node(8), now, false));
    assert!(scheduler.take_ordinary(node(9), now, false));
    assert!(!scheduler.take_ordinary(node(7), now, false));
    for _ in 0..6 {
        assert!(scheduler.take_pair(now));
    }
    assert!(!scheduler.take_pair(now));
}

/// 128 个对端时，单包轮询虽能凑出一对样本，但在三个连续窗口里无法一直保持有效。
/// 到 192 个对端，轮询一遍已超过大小包的十秒有效期。每个对端都应能换到更快的中继。
#[tokio::test]
async fn ordinary_verification_reaches_every_peer_under_sustained_demand() {
    for count in [128, 192] {
        let (mut harness, relay, up) = competing(count, |id| addr(&format!("203.0.113.{}:20330", id.get())));
        let mut pending = Vec::new();
        let mut keepalive = Vec::new();
        let mut switched = HashSet::new();
        for tick in 1..=1600 {
            let now = up + tick * TICK;
            if tick % 100 == 0 {
                let control = &mut harness.control;
                for (&id, peer) in &mut control.peers {
                    // 业务活跃时间来自实际的单调时钟，模拟期间持续保持需求。
                    peer.slot.last_demand.touch(&control.shared.clock);
                    let policy = direct_policy(&control.shared, true, false, control.mode, &[], peer, now);
                    for action in peer.direct.poll(now, &policy).actions {
                        if let Action::Ping { to, nonce, size } = action {
                            keepalive.push((id, to, nonce, size));
                        }
                    }
                }
            }
            if tick % 100 == 5 {
                for (id, to, nonce, size) in keepalive.drain(..) {
                    let direct = &mut harness.control.peers.get_mut(&id).unwrap().direct;
                    let at = now - 5 * TICK + RTT;
                    match size {
                        probe::Size::Small => assert!(direct.on_small_pong(to, &nonce, at).is_none()),
                        probe::Size::Large => assert!(direct.on_large_pong(to, &nonce, at).is_none()),
                    }
                }
            }
            pending.retain(|(at, peer, pong)| {
                if *at > now {
                    return true;
                }
                harness.control.on_path_pong(*peer, pong, *at);
                false
            });
            let window = tick > 5 && tick % 100 == 5;
            harness.control.update_routes(now, window);
            if window {
                for (&id, peer) in &harness.control.peers {
                    assert!(peer.direct.last_answer().is_some_and(|at| now.saturating_duration_since(at) < EVAL_WINDOW));
                    if matches!(peer.policy_route, RouteKey::Relay { .. }) {
                        assert!(matches!(peer.reason.cause, RouteCause::AutoFaster { .. }));
                        switched.insert(id);
                    }
                }
                if switched.len() == count as usize {
                    break;
                }
            }
            for (peer, frame) in std::mem::take(&mut *relay.sent.lock().unwrap()) {
                let i3t_proto::Datagram::Relayed { packet, .. } = i3t_proto::Datagram::parse(&frame).unwrap() else { panic!() };
                let ping = probe::Ping::parse(packet).unwrap();
                let pong = harness.signed_pong(peer, ping.nonce, addr("0.0.0.0:0"), ping.size);
                pending.push((now + 150 * MS, peer, pong));
            }
        }
        assert_eq!(switched.len(), count as usize);
    }
}

/// 成对复测中途占满六轮，普通复核的并发额度从 64 降到 16。所有普通任务持续
/// 参与竞争，第一批结束后排队的对端要能依次完成连续三个观察窗口。
#[tokio::test]
async fn ordinary_slots_rotate_even_when_six_loss_checks_start_midway() {
    use scheduler::Ordinary;

    let (mut harness, relay, up) = competing(80, |id| addr(&format!("203.0.113.{}:20330", id.get())));
    let control = &mut harness.control;
    let mut scheduler = scheduler::Scheduler::new(up);
    let mut windows = HashMap::<NodeId, (Option<Instant>, u8)>::new();
    let mut completed = HashSet::new();
    let mut packets = 0;
    let mut pending = std::collections::VecDeque::<(Instant, NodeId, Nonce)>::new();
    for tick in 1..=2800 {
        let now = up + tick * TICK;
        while pending.front().is_some_and(|&(at, ..)| at <= now) {
            let (at, id, nonce) = pending.pop_front().unwrap();
            let peer = control.peers.get_mut(&id).unwrap();
            let (key, size, sent) = peer.verifier.answered(&nonce, at).unwrap();
            peer.ledger.answered(key, size, crate::estimate::ReturnPath::Relayed, sent, at);
        }
        scheduler.begin();
        if tick >= 100 {
            for raw in 100..106 {
                scheduler.account(node(raw), true, None, None);
            }
        }
        for (&id, peer) in &control.peers {
            scheduler.account(id, false, None, peer.verifier.request(now));
        }
        let mut peers = std::mem::take(&mut control.peers);
        let view = control.view(&[], now);
        for (&id, peer) in &mut peers {
            let key = view.local_key(id, peer).unwrap();
            view.poll_ordinary(id, peer, &control.key, &mut scheduler, Some(key));
            if tick >= 600 && tick % 100 == 0 {
                let sample = peer.ledger.confirmed(key, now, 240., None);
                let (previous, wins) = windows.entry(id).or_default();
                if sample.is_some() && sample != *previous {
                    *wins += 1;
                    if *wins == 3 {
                        completed.insert(id);
                    }
                } else {
                    *wins = 0;
                }
                *previous = sample;
            }
        }
        control.peers = peers;
        if tick == 100 || tick >= 600 {
            let serving = control.peers.values().filter(|peer| matches!(peer.verifier.request(now), Some(Ordinary::Serving(_)))).count();
            if tick == 100 {
                assert_eq!(serving, 64);
            } else {
                assert!(serving <= 16);
            }
        }
        for (id, frame) in std::mem::take(&mut *relay.sent.lock().unwrap()) {
            packets += 1;
            let i3t_proto::Datagram::Relayed { packet, .. } = i3t_proto::Datagram::parse(&frame).unwrap() else { panic!() };
            pending.push_back((now + 150 * MS, id, probe::Ping::parse(packet).unwrap().nonce));
        }
        if tick > 100 && tick % 10 == 0 {
            for _ in 0..6 {
                assert!(scheduler.take_pair(now));
                packets += 1;
            }
        }
        assert!(packets <= 8 + tick * 16 / 20);
    }
    let missing: Vec<_> = control.peers.keys().filter(|id| !completed.contains(id)).collect();
    assert!(missing.is_empty(), "未完成复核的对端 {missing:?}");
}
