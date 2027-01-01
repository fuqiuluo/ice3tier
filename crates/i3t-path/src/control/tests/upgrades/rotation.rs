use super::*;
use crate::control::pacer::Stream;

async fn forwarded(socket: &Socket) -> probe::Ping {
    let mut buf = [0; 2048];
    let n = tokio::time::timeout(Duration::from_secs(1), socket.0.recv(&mut buf)).await.unwrap().unwrap();
    let Ok(i3t_proto::Datagram::Relayed { packet, .. }) = i3t_proto::Datagram::parse(&buf[..n]) else { panic!("缺少中继探测") };
    probe::Ping::parse(packet).unwrap()
}

/// R3 仍能转发但过载，R4、R5、R6 只能应答首跳。轮到 R7 前 R4 已结束退避。
#[tokio::test]
async fn overload_tries_every_eligible_path_before_retrying_failed_ones() {
    let mut harness = Harness::new(&[(2, &[])]);
    let id = node(2);
    let active = HashSet::from([id]);
    let mut map = (*harness.control.netmap).clone();
    map.network.max_relay_hops = 1;
    let mut relays = HashMap::new();
    for raw in 3..=7 {
        let socket = Socket::new().await;
        let key = NodeKey::generate().unwrap();
        map.peers[0].attached.push(Attachment { relay: node(raw), rtt_ms: (raw - 2) * 10, shared: false });
        map.relays.push(i3t_model::netmap::Relay {
            id: node(raw),
            key: key.public(),
            name: format!("relay-{raw}"),
            udp: vec![socket.addr()],
            tcp: vec![],
        });
        relays.insert(node(raw), (socket, key));
    }
    let begin = Instant::now();
    harness.control.apply_netmap(Arc::new(map), begin);
    harness.control.peers[&id].slot.last_demand.touch(&harness.control.shared.clock);
    harness.control.poll_relays(begin, &active);
    for (&relay, (socket, key)) in &relays {
        accept_relay(&mut harness, relay, socket, key, begin).await;
    }

    let start = begin + EVAL_WINDOW + Duration::from_secs(1);
    let mut tried = Vec::new();
    for tick in 0..=600 {
        let now = start + tick * TICK;
        if tick % 100 == 0 {
            harness.control.poll_relays(now, &active);
            for (&relay, (socket, _)) in &relays {
                assert!(answer_keepalive(&mut harness, relay, socket, now).await.is_empty());
            }
        }
        let now = now + 20 * MS;
        if tick == 100 {
            harness.control.relays.get_mut(&node(3)).unwrap().state = RelayState::Overloaded;
            harness.control.peers.get_mut(&id).unwrap().hint = Some(RouteHint::RelayOverloaded);
        }
        harness.control.update_routes(now, tick % 100 == 0);
        let peer = &harness.control.peers[&id];
        let RouteKey::Relay { path, .. } = peer.route else { panic!("应保持中继路径") };
        if path.first() == node(7) {
            assert_eq!(tried, [4, 5, 6, 7, 7].map(node));
            return;
        }
        assert_eq!(path.first(), node(3));
        let standby = peer.verifier.ordinary().filter(|_| peer.pacer.last(Stream::Standby) == Some(now));
        if peer.pacer.last(Stream::InUse) == Some(now) {
            let ping = forwarded(&relays[&path.first()].0).await;
            answer(&mut harness, &ping, now + 30 * MS);
        }
        if let Some(PathId::Relays(path)) = standby.map(|basis| basis.key.path) {
            tried.push(path.first());
            let ping = forwarded(&relays[&path.first()].0).await;
            if path.first() == node(7) {
                answer(&mut harness, &ping, now + 30 * MS);
            }
        }
    }
    panic!("仍未切到能转发的 R7，已探测 {tried:?}");
}
