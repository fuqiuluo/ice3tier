use super::*;
use session::{Accepted, Challenge, Frame, Pong};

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

async fn connect_remote(harness: &mut Harness, remote: &Socket, key: &NodeKey, begin: Instant) {
    let relay = node(3);
    let observed = harness.me();
    harness.control.poll_relays(begin, &HashSet::from([node(2)]));
    let Frame::Init(init) = receive(remote).await.0 else { panic!("应开始中继握手") };
    let challenge = Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] });
    harness.control.on_relay_frame(remote.addr(), &challenge, begin + 20 * MS);
    let Frame::Auth(auth) = receive(remote).await.0 else { panic!("应回答中继质询") };
    let message = Accepted::signed_message(relay, node(ME), &auth.nonce, 30, observed);
    let signature = *key.sign(Accepted::PURPOSE, &message).as_bytes();
    let ok = Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 30, observed, signature });
    harness.control.on_relay_frame(remote.addr(), &ok, begin + 40 * MS);
}

async fn answer_first_hop(harness: &mut Harness, remote: &Socket, sent: Instant) -> Vec<probe::Ping> {
    harness.control.poll_relays(sent, &HashSet::from([node(2)]));
    let (Frame::Ping(ping), forwarded) = receive(remote).await else { panic!("缺少中继保活") };
    let pong = Frame::Pong(Pong { nonce: ping.nonce, size: ping.size, observed: harness.me() });
    let now = sent + 20 * MS;
    harness.control.on_relay_frame(remote.addr(), &pong, now);
    assert_eq!(harness.control.relays[&node(3)].link.last_answer(), Some(now));
    forwarded
}

#[tokio::test]
async fn a_cheaper_relay_must_forward_probes_before_taking_traffic() {
    for mode in [RoutingMode::DirectFirst, RoutingMode::LowestCost] {
        let (mut harness, local) = own_relay_harness();
        let remote = Socket::new().await;
        let (id, relay) = (node(2), node(3));
        // 先用本机的 150 ms 会话，随后接入一个估计只需 20 + 10 ms 的中继。
        let start = Instant::now();
        let via_local = RouteKey::Relay { path: RelayPath::new(&[node(ME)]).unwrap(), via: Via::Local };
        let via_remote = RouteKey::Relay { path: RelayPath::new(&[relay]).unwrap(), via: Via::Udp(remote.addr()) };
        let key = configure_remote(&mut harness, &remote, mode, start);
        harness.control.update_routes(start, true);
        assert_eq!(harness.control.peers[&id].route, via_local);
        answer(&mut harness, &probes_sent(&local)[0], start + 150 * MS);

        connect_remote(&mut harness, &remote, &key, start + 150 * MS).await;

        // 前一分钟仅首跳应答，后一分钟恢复转发。两阶段的挂靠报告和保活 RTT 完全相同。
        let mut dropped = 0;
        for window in 1..=24 {
            let now = start + window * EVAL_WINDOW;
            harness.control.update_routes(now, true);
            answer(&mut harness, &probes_sent(&local)[0], now + 150 * MS);
            let sent = now + LOCAL_PROBE_APART;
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
        let (id, relay) = (node(2), node(3));
        let remote = Socket::new().await;
        let via_remote = RouteKey::Relay { path: RelayPath::new(&[relay]).unwrap(), via: Via::Udp(remote.addr()) };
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
        connect_remote(&mut harness, &remote, &key, up + MS).await;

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
                assert!(peer.probe.suspended(via_remote, now));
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
                        assert!(peer.probe.pending.is_none());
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
