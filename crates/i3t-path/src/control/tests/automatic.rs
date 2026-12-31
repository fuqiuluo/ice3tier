use super::*;
use crate::direct::Action;

const DIRECT_RTT: Duration = Duration::from_millis(240);

/// 每个评估窗口都回答一次直连保活，即使当前业务走中继也继续测直连。
fn answer_keepalive(control: &mut Control, sent: Instant) {
    answer_keepalive_after(control, sent, DIRECT_RTT);
}

fn answer_keepalive_after(control: &mut Control, sent: Instant, rtt: Duration) {
    let peer = control.peers.get_mut(&node(2)).unwrap();
    let policy = direct_policy(&control.shared, true, false, control.mode, &[], peer, sent);
    let step = peer.direct.poll(sent, &policy);
    let [Action::Ping { to, nonce, size }] = step.actions.as_slice() else { panic!("缺少直连保活") };
    let now = sent + rtt;
    match size {
        probe::Size::Small => assert!(peer.direct.on_small_pong(*to, nonce, now).is_none()),
        probe::Size::Large => assert!(peer.direct.on_large_pong(*to, nonce, now).is_none()),
    }
    assert_eq!(peer.direct.last_answer(), Some(now));
}

/// 走中继时另外给直连发的一组探测包列，全部回答。它们只补丢包的样本，不刷新保活。
fn answer_train(control: &mut Control, start: Instant) {
    for tick in 1..=u32::from(crate::timing::TRAIN_PROBES) {
        let sent = start + tick * TICK;
        let peer = control.peers.get_mut(&node(2)).unwrap();
        let confirmed = peer.direct.last_answer();
        let policy = direct_policy(&control.shared, true, false, control.mode, &[], peer, sent);
        let step = peer.direct.poll(sent, &policy);
        let [Action::Ping { to, nonce, size }] = step.actions.as_slice() else { panic!("缺少第 {tick} 个包列探测") };
        match size {
            probe::Size::Small => assert!(peer.direct.on_small_pong(*to, nonce, sent + DIRECT_RTT).is_none()),
            probe::Size::Large => assert!(peer.direct.on_large_pong(*to, nonce, sent + DIRECT_RTT).is_none()),
        }
        assert_eq!(peer.direct.last_answer(), confirmed);
    }
}

/// 在对端验签后沿中继回包。切换前后，同一条会话上的探测分别属于备选复核和在用路径测量。
fn answer_relay(harness: &mut Harness, relay: &OwnRelay, sent: Instant, rtt: Duration, standby: bool) {
    let pings = probes_sent(relay);
    let [ping] = pings.as_slice() else { panic!("应当恰好收到一个中继探测，收到 {} 个", pings.len()) };
    assert_eq!((ping.src, ping.dst), (node(ME), node(2)));
    let message = probe::Ping::signed_message(ping.src, ping.dst, &ping.nonce);
    i3t_crypto::verify(&harness.control.key.public(), ping.size.ping_purpose(), &message, &Signature::from_bytes(ping.signature)).unwrap();
    let peer = &harness.control.peers[&ping.dst];
    assert_eq!(peer.standby.expected_size(&ping.nonce, sent), standby.then_some(ping.size));
    assert_eq!(peer.paths.local.expected_size(&ping.nonce), (!standby).then_some(ping.size));
    let pong = harness.signed_pong(ping.dst, ping.nonce, addr("0.0.0.0:0"), ping.size);
    harness.control.on_path_pong(ping.dst, &pong, sent + rtt);
}

#[tokio::test]
async fn automatic_confirms_a_faster_local_relay_and_returns_only_after_sustained_recovery() {
    let (mut harness, relay) = own_relay_harness();
    let start = Instant::now();
    let mut netmap = (*harness.control.netmap).clone();
    netmap.me.routing = None;
    netmap.me.reach = None;
    netmap.peers[0].attached = vec![Attachment { relay: node(ME), rtt_ms: 150, shared: false }];
    harness.control.apply_netmap(Arc::new(netmap.clone()), start);
    let endpoint = addr("203.0.113.2:20330");
    let direct = &mut harness.control.peers.get_mut(&node(2)).unwrap().direct;
    let Some(Action::Ping { nonce, .. }) = direct.on_ping(endpoint, probe::Size::Small, start) else { panic!("应当反向验证") };
    let Some(Action::Ping { nonce, .. }) = direct.on_small_pong(endpoint, &nonce, start + DIRECT_RTT) else { panic!("应当验证大包") };
    let up = start + 2 * DIRECT_RTT;
    direct.on_large_pong(endpoint, &nonce, up).unwrap();
    let wan = RouteKey::Direct(endpoint);
    let local = RouteKey::Relay { path: RelayPath::new(&[node(ME)]).unwrap(), via: Via::Local };
    harness.control.update_routes(up, true);
    assert_eq!(harness.control.peers[&node(2)].route, wan);

    // 第一窗之前复核大小包，此后每窗至少一个新应答。直连两次落后时仍须保留业务。
    let first = up + Duration::from_secs(1);
    harness.control.update_routes(first, false);
    answer_relay(&mut harness, &relay, first, 150 * MS, true);
    for window in 1..=3 {
        let sent = up + window * EVAL_WINDOW;
        let probe = sent - Duration::from_secs(1);
        harness.control.update_routes(probe, false);
        assert_eq!(harness.control.peers[&node(2)].route, wan);
        answer_relay(&mut harness, &relay, probe, 150 * MS, true);
        answer_keepalive(&mut harness.control, sent);
        harness.control.update_routes(sent + DIRECT_RTT, true);
        let peer = &harness.control.peers[&node(2)];
        assert_eq!(peer.route, if window == 3 { local } else { wan });
        assert_eq!(peer.policy_route, peer.route);
    }
    assert!(matches!(
        harness.control.peers[&node(2)].reason.cause,
        RouteCause::AutoFaster { previous_rtt_us: 240_000, rtt_us: 150_000, .. }
    ));

    // 中继仍略快。下一 tick 不得因直连仍可用而立即跳回，之后也要在持续测量两条路满 30 秒才回切。
    let switched = up + 3 * EVAL_WINDOW + DIRECT_RTT;
    netmap.peers[0].attached[0].rtt_ms = 232;
    harness.control.apply_netmap(Arc::new(netmap), switched);
    answer_train(&mut harness.control, switched);
    for window in 1..=7 {
        let probe = switched + (window - 1) * EVAL_WINDOW + TICK;
        harness.control.update_routes(probe, false);
        assert_eq!(harness.control.peers[&node(2)].route, local);
        answer_relay(&mut harness, &relay, probe, 232 * MS, false);
        let now = switched + window * EVAL_WINDOW;
        answer_keepalive(&mut harness.control, now - DIRECT_RTT);
        harness.control.update_routes(now, true);
        let peer = &harness.control.peers[&node(2)];
        assert_eq!(peer.route, if window == 7 { wan } else { local });
        assert_eq!(peer.policy_route, peer.route);
    }
    assert_eq!(harness.control.peers[&node(2)].reason.cause, RouteCause::AutoReturn);
    harness.control.update_routes(switched + 7 * EVAL_WINDOW + TICK, false);
    assert_eq!(harness.control.peers[&node(2)].route, wan);
    // 回到直连后同一条活跃的本机会话继续采样，不让旧挂靠报告重新主导比价。
    answer_relay(&mut harness, &relay, switched + 7 * EVAL_WINDOW + TICK, 232 * MS, false);
}

/// 首次保活超时后获得完整的双路反馈，返回查询发出时刻。尚未推进到决定是否迁移的下一窗口。
pub(super) async fn paired_local_relay(leg: SessionLeg) -> (Harness, Arc<OwnRelay>, Socket, Instant) {
    let (mut harness, relay) = own_relay_on(leg);
    let socket = Socket::new().await;
    let ctrl = &mut harness.control;
    let id = node(2);
    let start = Instant::now();
    let mut netmap = (*ctrl.netmap).clone();
    netmap.me.routing = None;
    netmap.me.reach = None;
    netmap.peers[0].quality_probes = true;
    netmap.peers[0].attached = vec![Attachment { relay: node(ME), rtt_ms: 45, shared: false }];
    ctrl.apply_netmap(Arc::new(netmap), start);
    let direct = &mut ctrl.peers.get_mut(&id).unwrap().direct;
    let endpoint = socket.addr();
    let Some(Action::Ping { nonce, .. }) = direct.on_ping(endpoint, probe::Size::Small, start) else { panic!() };
    let Some(Action::Ping { nonce, .. }) = direct.on_small_pong(endpoint, &nonce, start + 30 * MS) else { panic!() };
    let up = start + 60 * MS;
    direct.on_large_pong(endpoint, &nonce, up).unwrap();
    ctrl.update_routes(up, true);
    let wan = RouteKey::Direct(endpoint);
    assert_eq!(ctrl.peers[&id].route, wan);
    assert!(!ctrl.peers[&id].quality.running());
    let ask = |control: &mut Control, now| {
        let peer = control.peers.get_mut(&id).unwrap();
        let policy = direct_policy(&control.shared, true, false, control.mode, &[], peer, now);
        let step = peer.direct.poll(now, &policy);
        let [Action::Ping { nonce, size, .. }] = step.actions.as_slice() else { panic!() };
        (*nonce, *size)
    };
    let answer = |control: &mut Control, (nonce, size): (Nonce, probe::Size), sent| {
        let direct = &mut control.peers.get_mut(&id).unwrap().direct;
        match size {
            probe::Size::Small => assert!(direct.on_small_pong(endpoint, &nonce, sent + 30 * MS).is_none()),
            probe::Size::Large => assert!(direct.on_large_pong(endpoint, &nonce, sent + 30 * MS).is_none()),
        }
    };
    let sent = up + PROBE_INTERVAL;
    ask(ctrl, sent);
    let begin = sent + crate::timing::PROBE_TIMEOUT_MIN;
    let retry = ask(ctrl, begin);
    let count = probe::QualityProbe::SAMPLES;
    let mut round = None;
    let mut now = begin;
    for seq in 0..=count {
        let at = if seq == count { now + crate::timing::PROBE_TIMEOUT_MAX } else { begin + u32::from(seq) * 500 * MS };
        now = at;
        ctrl.update_routes(now, seq % 10 == 0);
        assert_eq!(ctrl.peers[&id].route, wan);
        assert!(ctrl.peers[&id].quality.running());
        let Some(probe::Frame::Quality(d)) = socket.probe().await else { panic!("应有直连样本 {seq}") };
        let frames = std::mem::take(&mut *relay.sent.lock().unwrap());
        assert_eq!(frames.len(), 1);
        let i3t_proto::Datagram::Relayed { packet, .. } = i3t_proto::Datagram::parse(&frames[0].1).unwrap() else { panic!() };
        let r = probe::QualityProbe::parse(packet).unwrap();
        assert_eq!((d.seq, r.seq, d.relayed, r.relayed), (seq, seq, false, true));
        for p in [d, r] {
            assert_eq!(p.round, *round.get_or_insert(d.round));
            i3t_crypto::verify(&ctrl.key.public(), p.purpose(), &p.signed_message(), &Signature::from_bytes(p.signature)).unwrap();
        }
        if seq == 0 {
            answer(ctrl, retry, now);
        } else if seq % 10 == 0 {
            let keepalive = ask(ctrl, now);
            answer(ctrl, keepalive, now);
        }
        if seq == count {
            // 去程在三个时段各丢两包。两份查询都经中继回来，不能把回程混进统计。
            let all = (1u64 << count) - 1;
            for p in [d, r] {
                let mask = if p.relayed { all } else { all & !(3 | (3 << 10) | (3 << 20)) };
                let mut reply = probe::QualityProbe { src: id, dst: node(ME), received: Some(mask), ..p };
                reply.signature = *harness.keys[&id].sign(reply.purpose(), &reply.signed_message()).as_bytes();
                ctrl.on_quality(endpoint, true, &reply, now + 40 * MS);
                if !p.relayed {
                    assert!(ctrl.peers[&id].quality.running());
                    ctrl.update_routes(now + 40 * MS, true);
                    assert_eq!(ctrl.peers[&id].route, wan);
                }
            }
        }
    }
    (harness, relay, socket, now)
}

#[tokio::test]
async fn one_timeout_starts_a_paired_round_but_only_two_reports_allow_a_slower_relay() {
    let (mut harness, _relay, _socket, now) = paired_local_relay(SessionLeg::Accepted(7)).await;
    harness.control.update_routes(now + EVAL_WINDOW, true);
    let peer = &harness.control.peers[&node(2)];
    assert!(!peer.quality.running());
    assert!(matches!(peer.route, RouteKey::Relay { via: Via::Local, .. }));
    assert!(matches!(peer.reason.cause, RouteCause::AutoReliable { direct_lost: 6, relay_lost: 0, probes: 60, .. }));
}

#[tokio::test]
async fn a_udp_rebind_between_windows_invalidates_the_previous_round() {
    let (mut harness, relay, socket, now) = paired_local_relay(SessionLeg::Udp).await;
    let ctrl = &mut harness.control;
    // 旧会话被直接覆盖，控制任务从未见到断开。新会话度过稳定期时，上一轮证据仍在有效期内。
    let reopened = now + 100 * MS;
    for window in 0..=7 {
        let elapsed = window * EVAL_WINDOW;
        *relay.reopened.lock().unwrap() = Some(elapsed);
        if window != 0 {
            answer_keepalive_after(ctrl, reopened + elapsed, 30 * MS);
        }
        ctrl.update_routes(reopened + elapsed + 30 * MS, true);
        let peer = &ctrl.peers[&node(2)];
        assert_eq!(peer.route, RouteKey::Direct(socket.addr()), "新会话尚未完成复测，重握后 {elapsed:?}");
    }
    assert!(own_relay_candidate(&harness).settled);
}

#[tokio::test]
async fn automatic_switches_from_a_remote_relay_to_a_cheaper_reported_local_session() {
    use session::{Accepted, Challenge, Frame, Pong};

    async fn receive(socket: &Socket) -> Frame {
        let mut buf = [0; 2048];
        let (len, _) = tokio::time::timeout(Duration::from_secs(1), socket.0.recv_from(&mut buf)).await.unwrap().unwrap();
        Frame::parse(&buf[..len]).unwrap()
    }

    // 对端也是中继，建路时优先经它自己的 UDP 会话。它同时挂靠在本机，持续上报较低的 RTT。
    let (mut harness, local) = own_relay_harness();
    let remote = Socket::new().await;
    let id = node(2);
    let observed = harness.me();
    let mut netmap = (*harness.control.netmap).clone();
    netmap.me.routing = None;
    netmap.peers[0].attached = vec![Attachment { relay: node(ME), rtt_ms: 20, shared: false }];
    netmap.relays.push(i3t_model::netmap::Relay {
        id,
        key: harness.keys[&id].public(),
        name: "remote".into(),
        udp: vec![remote.addr()],
        tcp: vec![],
    });
    let start = Instant::now();
    let rtt = 100 * MS;
    let active = HashSet::from([id]);
    harness.control.apply_netmap(Arc::new(netmap), start);
    harness.control.poll_relays(start, &active);
    let Frame::Init(init) = receive(&remote).await else { panic!("应开始中继握手") };
    let challenge = Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] });
    harness.control.on_relay_frame(remote.addr(), &challenge, start + rtt);
    let Frame::Auth(auth) = receive(&remote).await else { panic!("应回答中继质询") };
    let message = Accepted::signed_message(id, node(ME), &auth.nonce, 30, observed);
    let signature = *harness.keys[&id].sign(Accepted::PURPOSE, &message).as_bytes();
    let ok = Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 30, observed, signature });
    let up = start + 2 * rtt;
    harness.control.on_relay_frame(remote.addr(), &ok, up);
    harness.control.update_routes(up, true);
    let via_remote =
        RouteKey::Relay { path: RelayPath::new(&[id]).unwrap(), via: Via::Udp(harness.control.relays[&id].link.udp_conn().unwrap()) };
    let via_local = RouteKey::Relay { path: RelayPath::new(&[node(ME)]).unwrap(), via: Via::Local };
    assert_eq!(harness.control.peers[&id].route, via_remote);

    // 第一窗只有一个大小的应答。收齐大小包后，才开始累计连续三窗的实测优势。
    for window in 1..=4 {
        let sent = up + window * EVAL_WINDOW;
        harness.control.poll_relays(sent, &active);
        harness.control.update_routes(sent, false);
        answer_relay(&mut harness, &local, sent, 20 * MS, false);
        let Frame::Ping(ping) = receive(&remote).await else { panic!("应有中继保活") };
        let pong = Frame::Pong(Pong { nonce: ping.nonce, size: ping.size, observed });
        harness.control.on_relay_frame(remote.addr(), &pong, sent + rtt);
        harness.control.update_routes(sent + rtt, true);
        assert_eq!(harness.control.peers[&id].route, if window == 4 { via_local } else { via_remote });
    }
    assert!(matches!(harness.control.peers[&id].reason.cause, RouteCause::Cheaper { windows: 3, .. }));
}

#[tokio::test]
async fn a_direct_path_that_comes_back_lossy_is_not_taken_for_recovered() {
    const RTT: Duration = Duration::from_millis(30);
    let (mut harness, relay) = own_relay_harness();
    let id = node(2);
    let start = Instant::now();
    let mut netmap = (*harness.control.netmap).clone();
    netmap.me.routing = None;
    netmap.me.reach = None;
    // 对端不支持分方向复测，能不能回直连只看直连自己的探测。
    netmap.peers[0].attached = vec![Attachment { relay: node(ME), rtt_ms: 45, shared: false }];
    harness.control.apply_netmap(Arc::new(netmap), start);
    let endpoint = addr("203.0.113.2:20330");
    let wan = RouteKey::Direct(endpoint);
    let local = RouteKey::Relay { path: RelayPath::new(&[node(ME)]).unwrap(), via: Via::Local };
    let verify = |control: &mut Control, now| {
        let direct = &mut control.peers.get_mut(&id).unwrap().direct;
        let Some(Action::Ping { nonce, .. }) = direct.on_ping(endpoint, probe::Size::Small, now) else { panic!("应当反向验证") };
        let Some(Action::Ping { nonce, .. }) = direct.on_small_pong(endpoint, &nonce, now + RTT) else { panic!("应当验证大包") };
        direct.on_large_pong(endpoint, &nonce, now + 2 * RTT).unwrap();
        now + 2 * RTT
    };
    let ask = |control: &mut Control, now| {
        let peer = control.peers.get_mut(&id).unwrap();
        let policy = direct_policy(&control.shared, true, false, control.mode, &[], peer, now);
        let train = policy.train;
        let pings = peer.direct.poll(now, &policy).actions.into_iter().filter_map(|action| match action {
            Action::Ping { nonce, size, .. } => Some((nonce, size)),
            Action::Signal(_) => None,
        });
        (pings.collect::<Vec<_>>(), train)
    };

    let mut now = verify(&mut harness.control, start);
    harness.control.update_routes(now, true);
    assert_eq!(harness.control.peers[&id].route, wan);
    now += PROBE_INTERVAL;
    while harness.control.peers[&id].direct.active().is_some() {
        assert!(!ask(&mut harness.control, now).1, "走直连时不为比价多发探测");
        now += crate::timing::PROBE_TIMEOUT_MAX;
    }
    harness.control.update_routes(now, true);
    assert_eq!(harness.control.peers[&id].route, local, "连续超时后退回中继");

    // 同一个地址重新验证通过，但每五个探测仍丢一个，从不连续丢三个。之后不再丢包。
    let up = verify(&mut harness.control, now + Duration::from_secs(1));
    let (lossy, clean) = (up + Duration::from_secs(120), up + Duration::from_secs(300));
    let (mut sent, mut back) = (0, None);
    for tick in 1u32.. {
        now = up + tick * TICK;
        if back.is_some() || now > clean {
            break;
        }
        for (nonce, size) in ask(&mut harness.control, now).0 {
            sent += 1;
            if now < lossy && sent % 5 == 0 {
                continue;
            }
            let direct = &mut harness.control.peers.get_mut(&id).unwrap().direct;
            match size {
                probe::Size::Small => assert!(direct.on_small_pong(endpoint, &nonce, now + RTT).is_none()),
                probe::Size::Large => assert!(direct.on_large_pong(endpoint, &nonce, now + RTT).is_none()),
            }
        }
        harness.control.update_routes(now, tick % 100 == 0);
        for ping in probes_sent(&relay) {
            let pong = harness.signed_pong(id, ping.nonce, addr("0.0.0.0:0"), ping.size);
            harness.control.on_path_pong(id, &pong, now + 45 * MS);
        }
        let peer = &harness.control.peers[&id];
        if now >= up + Duration::from_secs(1) {
            assert!(peer.direct.loss_measured(), "重新连上后很快就要有足够的样本");
        }
        if peer.route == wan {
            back = Some(now);
        } else {
            assert_eq!(peer.route, local);
        }
    }
    let back = back.expect("不再丢包后应回到直连");
    assert!(back >= lossy + crate::timing::MIN_DWELL, "还在丢包时就回了直连：验证通过后 {:?}", back - up);
    assert_eq!(harness.control.peers[&id].reason.cause, RouteCause::AutoReturn);
}
