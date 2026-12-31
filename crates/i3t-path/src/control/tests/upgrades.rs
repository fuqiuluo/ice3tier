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

#[tokio::test]
async fn a_cheaper_relay_must_forward_probes_before_taking_traffic() {
    for mode in [RoutingMode::DirectFirst, RoutingMode::LowestCost] {
        let (mut harness, local) = own_relay_harness();
        let remote = Socket::new().await;
        let (id, relay) = (node(2), node(3));
        let active = HashSet::from([id]);
        let observed = harness.me();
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

        // 先用本机的 150 ms 会话，随后接入一个估计只需 20 + 10 ms 的中继。
        let start = Instant::now();
        let via_local = RouteKey::Relay { path: RelayPath::new(&[node(ME)]).unwrap(), via: Via::Local };
        let via_remote = RouteKey::Relay { path: RelayPath::new(&[relay]).unwrap(), via: Via::Udp(remote.addr()) };
        harness.control.apply_netmap(Arc::new(map), start);
        harness.control.update_routes(start, true);
        assert_eq!(harness.control.peers[&id].route, via_local);
        answer(&mut harness, &probes_sent(&local)[0], start + 150 * MS);

        let begin = start + 150 * MS;
        harness.control.poll_relays(begin, &active);
        let Frame::Init(init) = receive(&remote).await.0 else { panic!("应开始中继握手") };
        let challenge = Frame::Challenge(Challenge { nonce: init.nonce, cookie: [3; 16] });
        harness.control.on_relay_frame(remote.addr(), &challenge, begin + 20 * MS);
        let Frame::Auth(auth) = receive(&remote).await.0 else { panic!("应回答中继质询") };
        let message = Accepted::signed_message(relay, node(ME), &auth.nonce, 30, observed);
        let signature = *key.sign(Accepted::PURPOSE, &message).as_bytes();
        let ok = Frame::Ok(Accepted { nonce: auth.nonce, valid_for: 30, observed, signature });
        harness.control.on_relay_frame(remote.addr(), &ok, begin + 40 * MS);

        // 前一分钟仅首跳应答，后一分钟恢复转发。两阶段的挂靠报告和保活 RTT 完全相同。
        let mut dropped = 0;
        for window in 1..=24 {
            let now = start + window * EVAL_WINDOW;
            harness.control.update_routes(now, true);
            answer(&mut harness, &probes_sent(&local)[0], now + 150 * MS);
            let sent = now + LOCAL_PROBE_APART;
            harness.control.update_routes(sent, false);
            harness.control.poll_relays(sent, &active);
            let (Frame::Ping(ping), forwarded) = receive(&remote).await else { panic!("应有中继保活") };
            let pong = Frame::Pong(Pong { nonce: ping.nonce, size: ping.size, observed });
            harness.control.on_relay_frame(remote.addr(), &pong, sent + 20 * MS);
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
