use super::*;
use crate::diag::HopSource;
use crate::timing::ESTIMATE_TTL;

#[tokio::test]
async fn local_relay_pricing_status_and_sample_time_agree_when_the_report_disagrees() {
    let (mut harness, _) = own_relay_harness();
    let mut map = (*harness.control.netmap).clone();
    let id = node(2);
    let path = PathId::Relays(RelayPath::new(&[node(ME)]).unwrap());
    map.peers[0].attached = vec![Attachment { relay: node(ME), rtt_ms: 150, shared: false }];
    let start = Instant::now();
    let check = |harness: &Harness, now, expected, source, measured| {
        let control = &harness.control;
        let peer = &control.peers[&id];
        let view = control.view(&[], now);
        assert_eq!(view.local_leg(id, peer).unwrap().1, source);
        assert_eq!(view.measured_at(peer, path), measured);
        assert_eq!(control.route_rtt_ms(id, peer, now), Some(expected));
        assert!((own_relay_candidate(harness).rtt_ms() - f64::from(expected)).abs() < 1e-6);
    };
    harness.control.apply_netmap(Arc::new(map), start);
    harness.control.update_routes(start, true);
    check(&harness, start, 150, HopSource::Reported, None);

    let session = harness.control.view(&[], start).local_key(id, &harness.control.peers[&id]).unwrap();
    let sampler = &mut harness.control.peers.get_mut(&id).unwrap().local;
    let nonce = sampler.poll(session, start, true).nonce.unwrap();
    let size = sampler.size();
    let pong = harness.signed_pong(id, nonce, addr("0.0.0.0:0"), size);
    let answered = start + 400 * MS;
    harness.control.on_path_pong(id, &pong, answered);
    harness.control.update_routes(answered, true);
    check(&harness, answered, 400, HopSource::Measured, Some(answered));

    let later = answered + ESTIMATE_TTL;
    harness.control.update_routes(later, true);
    check(&harness, later, 150, HopSource::Reported, None);
}

#[tokio::test]
async fn a_busy_policy_route_keeps_its_multihop_entry_outside_the_nearest_set() {
    let mut harness = Harness::new(&[(2, &[])]);
    let ctrl = &mut harness.control;
    let remote = Socket::new().await;
    let entry = node(3);
    let id = node(2);
    let start = Instant::now();
    let mut map = (*ctrl.netmap).clone();
    map.network.max_relay_hops = 2;
    map.relays.push(i3t_model::netmap::Relay {
        id: entry,
        key: NodeKey::generate().unwrap().public(),
        name: "entry".into(),
        udp: vec![remote.addr()],
        tcp: vec![],
    });
    ctrl.apply_netmap(Arc::new(map), start);
    ctrl.attached.clear();
    ctrl.shared_relays.clear();
    assert!(ctrl.relays[&entry].link.estimate(start).is_none());
    let active = HashSet::from([id]);
    let path = RelayPath::new(&[entry, node(4)]).unwrap();
    ctrl.peers.get_mut(&id).unwrap().policy_route = RouteKey::Relay { path, via: Via::Udp(1) };
    ctrl.poll_relays(start, &active);
    assert!(ctrl.relays[&entry].link.is_wanted());
    ctrl.peers.get_mut(&id).unwrap().policy_route = RouteKey::None;
    ctrl.poll_relays(start + MS, &active);
    assert!(!ctrl.relays[&entry].link.is_wanted(), "换路后可以释放旧入口");
}
