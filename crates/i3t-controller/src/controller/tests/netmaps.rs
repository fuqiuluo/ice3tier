//! 每个节点拿到的 netmap：最小权限，内容变了才动版本号，只发给受影响的节点。

use i3t_model::admin::{Direction, ForwardInput, LaneBlock, NetworkId, PairInput, PairSetting, RelaySettings, UpdateNode, UpdateProxy};
use i3t_model::control::{Declared, Hello, InternetTip, PROTOCOL_REVISION, Report, ToController};
use i3t_model::netmap::{self, Attachment, Congestion, ExitRole, ForwardProtocol, LaneMode, ListenerProtocol, Reach, Verifier};

use super::super::Controller;
use super::super::testing::{CAN_DO_ALL, Lab, Member, REMOTE, proxy};
use super::{add_rule, drop_default_rule, peer_ids, relations, rename};

/// 启用 relay 的设置：只有带宽上限，地址由 controller 自己找出来。
fn relay_settings() -> RelaySettings {
    RelaySettings { bandwidth_mbps: Some(100) }
}

#[test]
fn internet_grants_are_independent_of_access_rules_and_revoked_at_both_ends() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let group = lab.group(network, "travel");
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let mut other = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut old = join_speaking(&mut lab, network, i3t_model::control::INTERNET_REVISION - 1);
    let member = |groups| UpdateNode { groups: Some(groups), ..UpdateNode::default() };
    lab.controller.update_node(network, client.id, &member(vec![group])).unwrap();
    lab.controller.update_node(network, old.id, &member(vec![group])).unwrap();
    lab.settle(&mut [&mut client, &mut other, &mut gateway, &mut old]);

    let dns = "11.0.0.14".parse().unwrap();
    let role = ExitRole { internet_groups: vec![group], internet_dns: Some(dns), ..ExitRole::default() };
    for invalid in [
        ExitRole { internet_dns: Some("192.168.1.1".parse().unwrap()), ..role.clone() },
        ExitRole { ports: Some(vec![443]), ..role.clone() },
    ] {
        assert!(lab.controller.enable_exit(network, gateway.id, invalid).is_err());
    }
    lab.controller.enable_exit(network, gateway.id, role).unwrap();
    lab.settle(&mut [&mut client, &mut other, &mut gateway, &mut old]);
    assert_eq!(client.netmap().internet.gateways, vec![gateway.id]);
    let frame = i3t_model::control::ToNode::Snapshot(Box::new(client.netmap().clone()));
    let encoded = serde_json::to_vec(&frame).unwrap();
    let i3t_model::control::ToNode::Snapshot(decoded) = serde_json::from_slice(&encoded).unwrap() else { panic!() };
    assert!(decoded.internet.revision >= 1 && !decoded.internet.tag.is_empty(), "授权带着版本和凭据");
    assert_eq!(*decoded, *client.netmap());
    assert_eq!(decoded.exit_dns(gateway.id, Some("11.0.0.5".parse().unwrap())), Some(dns));
    assert!(other.netmap().internet.dns.is_empty() && old.netmap().internet.dns.is_empty());
    // 网关一侧的授权只看配置：旧版本的节点也在分组里，网关认它；它自己说不懂透明上网，看不到网关，也不会发这种帧。
    assert_eq!(gateway.netmap().internet.clients, vec![client.id, old.id]);
    assert!(gateway.netmap().me.exit.as_ref().unwrap().internet_groups.is_empty());
    assert_eq!(relations(client.netmap()), vec![(gateway.id, false, false)]);
    assert_eq!(relations(gateway.netmap()), vec![(client.id, false, false), (old.id, false, false)]);
    assert!(other.netmap().peers.is_empty() && old.netmap().peers.is_empty() && old.netmap().internet.gateways.is_empty());

    lab.controller.update_node(network, client.id, &member(vec![])).unwrap();
    lab.controller.update_node(network, old.id, &member(vec![])).unwrap();
    lab.settle(&mut [&mut client, &mut gateway, &mut old]);
    assert!(client.netmap().internet.dns.is_empty());
    assert!(client.netmap().internet.gateways.is_empty() && gateway.netmap().internet.clients.is_empty());
    assert!(client.netmap().peers.is_empty() && gateway.netmap().peers.is_empty());
    lab.controller.update_node(network, other.id, &member(vec![group])).unwrap();
    lab.settle(&mut [&mut other, &mut gateway]);
    assert_eq!(gateway.netmap().internet.clients, vec![other.id]);
    lab.controller.delete_group(network, group).unwrap();
    lab.settle(&mut [&mut other, &mut gateway]);
    assert!(other.netmap().internet.gateways.is_empty() && gateway.netmap().internet.clients.is_empty());
}

#[test]
fn managed_exit_reports_validates_distributes_and_revokes_the_entire_policy() {
    use i3t_model::control::{GatewayInterface, INTERNET_REVISION};
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let group = lab.group(network, "travel");
    let hello = Hello { protocol: PROTOCOL_REVISION, declared: Declared { internet_managed: true, ..CAN_DO_ALL }, ..gateway_hello() };
    let mut gateway = lab.join_as(network, &hello);
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let mut other = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let mut legacy = join_speaking(&mut lab, network, INTERNET_REVISION);
    for id in [client.id, legacy.id] {
        lab.controller.update_node(network, id, &UpdateNode { groups: Some(vec![group]), ..UpdateNode::default() }).unwrap();
    }
    let eth = GatewayInterface { name: "eth1".to_owned(), address: "10.42.0.1".parse().unwrap() };
    let report = |interfaces| ToController::Report(Box::new(Report { internet_interfaces: interfaces, ..Report::default() }));
    gateway.send(
        &lab.controller,
        report(vec![
            GatewayInterface { name: "i3t0".to_owned(), ..eth.clone() },
            GatewayInterface { address: "127.0.0.1".parse().unwrap(), ..eth.clone() },
            eth.clone(),
            eth.clone(),
        ]),
    );
    assert_eq!(lab.controller.node(network, gateway.id).unwrap().internet_interfaces, [eth]);
    let subnet = "10.42.0.0/16".parse().unwrap();
    let dns = "10.42.0.53".parse().unwrap();
    let role = ExitRole {
        internet_groups: vec![group],
        internet_interface: Some("eth1".to_owned()),
        internet_dns: Some(dns),
        internet_subnets: vec![subnet, subnet],
        internet_domains: vec!["Corp.Example.".to_owned(), "corp.example".to_owned()],
        ports: Some(vec![443]),
        ..ExitRole::default()
    };
    for invalid in [
        ExitRole { internet_interface: None, ..role.clone() },
        ExitRole { internet_interface: Some("eth9".to_owned()), ..role.clone() },
        ExitRole { internet_dns: Some("192.168.200.1".parse().unwrap()), ..role.clone() },
        ExitRole { internet_domains: vec!["*.example".to_owned()], ..role.clone() },
        ExitRole { internet_domains: vec!["office.i3t".to_owned()], ..role.clone() },
    ] {
        assert!(lab.controller.enable_exit(network, gateway.id, invalid).is_err());
    }
    for cidr in ["0.0.0.0/0", "172.16.0.0/11", "10.42.0.1/16", "10.0.0.0/8", "127.0.0.0/8", "169.254.0.0/16"] {
        let invalid = ExitRole { internet_subnets: vec![cidr.parse().unwrap()], internet_dns: None, ..role.clone() };
        assert!(lab.controller.enable_exit(network, gateway.id, invalid).is_err(), "{cidr}");
    }
    lab.controller.enable_exit(network, gateway.id, role.clone()).unwrap();
    lab.settle(&mut [&mut client, &mut gateway, &mut legacy, &mut other]);
    assert_eq!(gateway.netmap().me.exit.as_ref().unwrap().internet_interface.as_deref(), Some("eth1"));
    assert!(client.netmap().exit_managed(gateway.id));
    assert_eq!(client.netmap().exit_subnets(gateway.id), [subnet]);
    assert_eq!(client.netmap().exit_domains(gateway.id), ["corp.example"]);
    assert_eq!(client.netmap().exit_dns(gateway.id, None), Some(dns));
    let first_grant = client.netmap().internet.revision;
    assert!(first_grant >= 1 && !client.netmap().internet.tag.is_empty());
    assert_eq!(legacy.netmap().internet, netmap::Internet::default());
    assert_eq!(gateway.netmap().internet.clients, [client.id]);
    lab.controller.disconnect(legacy.session);
    assert_eq!(other.netmap().internet, netmap::Internet::default());
    gateway.send(&lab.controller, report(vec![]));
    let changed = ExitRole { internet_dns: None, internet_domains: vec![], internet_subnets: vec![], ..role.clone() };
    lab.controller.enable_exit(network, gateway.id, changed).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(client.netmap().exit_managed(gateway.id));
    assert!(client.netmap().exit_subnets(gateway.id).is_empty());
    assert!(client.netmap().exit_domains(gateway.id).is_empty());
    assert_eq!(client.netmap().exit_dns(gateway.id, Some(dns)), None);
    let updated = client.netmap().internet.revision;
    assert!(updated > first_grant, "授权的内容变了，版本往上走");
    assert_eq!(gateway.netmap().internet.clients, [client.id], "旧客户端离线后仍不能使用新授权");
    gateway.send(&lab.controller, ToController::Hello(Hello { declared: CAN_DO_ALL, ..hello.clone() }));
    lab.settle(&mut [&mut client, &mut gateway]);
    let revoked = client.netmap().internet.revision;
    assert!(revoked > updated);
    assert!(!client.netmap().internet.grants_anything());
    assert!(gateway.netmap().internet.clients.is_empty());
    assert!(gateway.netmap().me.exit.as_ref().unwrap().internet_interface.is_none());
    gateway.send(&lab.controller, ToController::Hello(hello));
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(client.netmap().exit_managed(gateway.id));
    let renewed = client.netmap().internet.revision;
    assert!(renewed > revoked);
    // 客户端降级时两端都不能转发。它升回来之后授权照旧：管理员的配置没有变过。
    let hello = super::super::testing::modern_hello("0.1.19");
    client.send(&lab.controller, ToController::Hello(Hello { protocol: INTERNET_REVISION, ..hello.clone() }));
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(client.netmap().internet.gateways.is_empty() && gateway.netmap().internet.clients.is_empty());
    client.send(&lab.controller, ToController::Hello(hello));
    lab.settle(&mut [&mut client, &mut gateway]);
    assert_eq!(client.netmap().internet.gateways, [gateway.id]);
    assert_eq!(gateway.netmap().internet.clients, [client.id]);
    let restored = client.netmap().internet.revision;
    assert!(restored > renewed);
    lab.controller.enable_exit(network, gateway.id, ExitRole { internet_groups: vec![], ..role }).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    let revoked = client.netmap().internet.revision;
    assert!(revoked > restored, "撤回最后一项授权也是一个新版本");
    assert!(!client.netmap().internet.grants_anything() && !client.netmap().internet.tag.is_empty());
    assert!(gateway.netmap().internet.clients.is_empty());
}

#[test]
fn the_default_network_is_fully_connected() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    let nodes: Vec<_> = (0..4).map(|_| lab.join_offline(network.id, &[], Declared::default())).collect();
    for &node in &nodes {
        let netmap = lab.netmap(node);
        let others: Vec<_> = nodes.iter().copied().filter(|other| *other != node).collect();
        assert_eq!(peer_ids(&netmap), others);
        assert!(netmap.peers.iter().all(|peer| peer.inbound && peer.outbound));
        assert_eq!(netmap.me.id, node);
        assert_eq!((netmap.network.name.as_str(), netmap.network.domain.as_str()), ("home", "home.i3t"));
        assert!(netmap.relays.is_empty() && netmap.relay_clients.is_empty() && netmap.me.proxies.is_empty());
        assert!(netmap.me.relay.is_none() && netmap.me.exit.is_none(), "能力默认全关");
    }
    let first = lab.controller.node(network.id, nodes[0]).unwrap().node;
    let seen = lab.netmap(nodes[1]).peer(nodes[0]).cloned().unwrap();
    assert_eq!((seen.key, seen.name, seen.virtual_ip), (first.key, first.name, first.virtual_ip));
    assert_eq!(seen.endpoints, vec![std::net::SocketAddr::new(REMOTE, 20330)], "来源 IP 加自报的端口是一个候选端点");
}

#[test]
fn a_one_way_rule_gives_inbound_to_one_side_and_outbound_to_the_other() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    drop_default_rule(&lab, network.id);
    add_rule(&lab, network.id, "laptops", "servers", Direction::OneWay);
    let laptop = lab.join_offline(network.id, &["laptops"], Declared::default());
    let server = lab.join_offline(network.id, &["servers"], Declared::default());
    assert_eq!(relations(&lab.netmap(laptop)), vec![(server, false, true)]);
    assert_eq!(relations(&lab.netmap(server)), vec![(laptop, true, false)]);
}

#[test]
fn nodes_in_groups_no_rule_connects_do_not_see_each_other_at_all() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    drop_default_rule(&lab, network.id);
    add_rule(&lab, network.id, "a", "c", Direction::Both);
    let a = lab.join_offline(network.id, &["a"], CAN_DO_ALL);
    let b = lab.join_offline(network.id, &["b"], CAN_DO_ALL);
    let c = lab.join_offline(network.id, &["c"], CAN_DO_ALL);
    rename(&lab, network.id, b, "hidden-b");
    lab.controller.enable_exit(network.id, b, ExitRole::default()).unwrap();

    assert_eq!(peer_ids(&lab.netmap(a)), vec![c]);
    assert_eq!(peer_ids(&lab.netmap(c)), vec![a]);
    assert!(lab.netmap(b).peers.is_empty());
    let b_key = lab.controller.node(network.id, b).unwrap().node.key.to_string();
    for node in [a, c] {
        let json = serde_json::to_string(&lab.netmap(node)).unwrap();
        assert!(!json.contains(&b_key) && !json.contains("hidden-b"), "没有规则连通的节点连公钥和名字都不该出现");
    }
    let graph = lab.controller.access_graph(network.id).unwrap();
    assert_eq!(graph.unconnected.iter().map(|node| node.id).collect::<Vec<_>>(), vec![b]);
}

#[test]
fn two_networks_never_see_each_other() {
    let mut lab = Lab::new();
    let (home, office) = (lab.network("home"), lab.network("office"));
    let ours = lab.join_offline(home.id, &["shared"], CAN_DO_ALL);
    let theirs = lab.join_offline(office.id, &["shared"], CAN_DO_ALL);
    let their_relay = lab.join_offline(office.id, &["shared"], CAN_DO_ALL);
    lab.controller.enable_relay(office.id, their_relay, relay_settings()).unwrap();
    lab.controller.enable_exit(office.id, their_relay, ExitRole::default()).unwrap();
    lab.controller.create_proxy(office.id, proxy(theirs, "127.0.0.1:1080", their_relay)).unwrap();
    add_rule(&lab, home.id, "shared", "shared", Direction::Both);

    let netmap = lab.netmap(ours);
    assert!(netmap.peers.is_empty() && netmap.relays.is_empty() && netmap.relay_clients.is_empty() && netmap.me.proxies.is_empty());
    assert_eq!(netmap.network.name, "home");
    assert_eq!(peer_ids(&lab.netmap(theirs)), vec![their_relay]);
    assert_eq!(lab.netmap(their_relay).relay_clients.iter().map(|client| client.id).collect::<Vec<_>>(), vec![theirs]);
    assert!(home.cidr.contains(&netmap.me.virtual_ip) && !office.cidr.contains(&netmap.me.virtual_ip));
}

#[test]
fn relays_are_listed_for_everyone_but_relay_clients_only_for_relays() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    drop_default_rule(&lab, network.id);
    let relay = lab.join_offline(network.id, &[], CAN_DO_ALL);
    let a = lab.join_offline(network.id, &["a"], Declared::default());
    let b = lab.join_offline(network.id, &["b"], Declared::default());
    lab.controller.enable_relay(network.id, relay, relay_settings()).unwrap();
    let relay_view = lab.controller.node(network.id, relay).unwrap().node;

    for node in [a, b] {
        let netmap = lab.netmap(node);
        assert!(netmap.peers.is_empty(), "没有任何规则：relay 不是对端");
        assert_eq!(netmap.relays.len(), 1);
        let listed = &netmap.relays[0];
        assert_eq!((listed.id, listed.key, listed.name.as_str()), (relay, relay_view.key, relay_view.name.as_str()));
        let observed = std::net::SocketAddr::new(REMOTE, 20330);
        assert_eq!(listed.udp, vec![observed], "controller 看到的地址，UDP 和 TCP 是同一组");
        assert_eq!(listed.tcp, vec![observed]);
        assert!(netmap.relay_clients.is_empty(), "全网的公钥只给 relay");
        assert!(netmap.me.relay.is_none());
    }
    let netmap = lab.netmap(relay);
    assert_eq!(netmap.relay_clients.iter().map(|client| client.id).collect::<Vec<_>>(), vec![a, b]);
    assert_eq!(netmap.me.relay.as_ref().unwrap().bandwidth_mbps, Some(100));
    assert!(netmap.relays.is_empty(), "relay 的列表里没有它自己");

    // 节点可以固定挂靠到 relay；relay 停用之后固定的那一项不再下发。
    lab.controller.update_node(network.id, a, &UpdateNode { pinned_relays: Some(vec![relay]), ..UpdateNode::default() }).unwrap();
    assert_eq!(lab.netmap(a).me.pinned_relays, vec![relay]);
    let not_a_relay = UpdateNode { pinned_relays: Some(vec![b]), ..UpdateNode::default() };
    assert!(lab.controller.update_node(network.id, a, &not_a_relay).is_err());
    lab.controller.disable_relay(network.id, relay).unwrap();
    assert!(lab.netmap(a).relays.is_empty() && lab.netmap(a).me.pinned_relays.is_empty());
    assert!(lab.netmap(relay).relay_clients.is_empty());
}

#[test]
fn a_proxy_goes_only_to_its_node_with_a_verifier_and_never_the_password() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    let gateway = lab.join_offline(network.id, &[], Declared::default());
    let exit = lab.join_offline(network.id, &[], CAN_DO_ALL);
    lab.controller.enable_exit(network.id, exit, ExitRole::default()).unwrap();
    let mut input = proxy(gateway, "192.168.1.5:8080", exit);
    input.protocol = ListenerProtocol::Http;
    input.allow_from = vec!["192.168.1.0/24".parse().unwrap()];
    let created = lab.controller.create_proxy(network.id, input).unwrap();
    let local = lab.controller.create_proxy(network.id, proxy(gateway, "127.0.0.1:8080", exit)).unwrap();

    let netmap = lab.netmap(gateway);
    let [lan, open] = &netmap.me.proxies[..] else { panic!("{:?}", netmap.me.proxies) };
    assert_eq!(
        (lan.id, lan.bind, lan.protocol, lan.exit, lan.allow_from.len()),
        (created.id, created.bind, ListenerProtocol::Http, exit, 1)
    );
    let verifier = lan.auth.expect("不在回环上的代理一定要认证");
    assert_eq!(verifier.hash_of(created.username.as_bytes(), created.password.as_bytes()), verifier.hash.0);
    let text = serde_json::to_string(&netmap).unwrap();
    assert!(!text.contains(&created.password) && !text.contains(&created.username), "用户名和密码都不下发，只有校验值");
    assert_eq!((open.id, open.auth), (local.id, None), "回环上没有写用户名和密码的不认证");
    assert!(lab.netmap(exit).me.proxies.is_empty(), "出口拿不到经它出去的代理");

    // 改了密码，盐跟着换。
    let before: Verifier = verifier;
    let changed = UpdateProxy { password: Some("another".into()), ..UpdateProxy::default() };
    lab.controller.update_proxy(network.id, created.id, changed).unwrap();
    let after = lab.netmap(gateway).me.proxies[0].auth.unwrap();
    assert_ne!(after.salt, before.salt);
    assert_eq!(after.hash_of(created.username.as_bytes(), b"another"), after.hash.0);

    // 停用的不下发，删掉的也没了。
    let off = UpdateProxy { enabled: Some(false), ..UpdateProxy::default() };
    lab.controller.update_proxy(network.id, local.id, off).unwrap();
    assert_eq!(lab.netmap(gateway).me.proxies.iter().map(|proxy| proxy.id).collect::<Vec<_>>(), [created.id]);
    lab.controller.delete_proxy(network.id, created.id).unwrap();
    assert!(lab.netmap(gateway).me.proxies.is_empty());
}

#[test]
fn a_forward_is_delivered_to_both_ends_only_while_the_listener_may_access_the_target() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    drop_default_rule(&lab, network.id);
    let listen = lab.join_offline(network.id, &["laptops"], Declared::default());
    let target = lab.join_offline(network.id, &["servers"], CAN_DO_ALL);
    let bystander = lab.join_offline(network.id, &["laptops"], CAN_DO_ALL);
    lab.switch_on_forward_target(network.id, target);
    let input = ForwardInput {
        name: "db".to_owned(),
        protocol: ForwardProtocol::Udp,
        listen_node: listen,
        bind: "127.0.0.1:5432".parse().unwrap(),
        target_node: target,
        target_addr: "192.168.1.10:5432".parse().unwrap(),
        allow_from: vec!["127.0.0.0/8".parse().unwrap()],
        enabled: true,
        class: None,
        proxy_protocol: None,
    };
    let created = lab.controller.create_forward(network.id, input.clone()).unwrap();
    assert_eq!(created.status, i3t_model::admin::ForwardStatus::AccessDenied);
    assert!(lab.netmap(listen).me.forwards.is_empty() && lab.netmap(target).me.forward_targets.is_empty(), "转发不绕过访问规则");

    let rule = add_rule(&lab, network.id, "laptops", "servers", Direction::OneWay);
    let listening = lab.netmap(listen).me.forwards;
    assert_eq!(listening.len(), 1);
    assert_eq!(
        (listening[0].id, listening[0].protocol, listening[0].bind, listening[0].target),
        (created.id, ForwardProtocol::Udp, input.bind, target)
    );
    assert_eq!(listening[0].allow_from, input.allow_from);
    let serving = lab.netmap(target).me.forward_targets;
    assert_eq!(
        serving,
        vec![netmap::ForwardTarget {
            id: created.id,
            protocol: ForwardProtocol::Udp,
            addr: input.target_addr,
            listener: listen,
            proxy_protocol: None
        }]
    );
    let bystander_map = lab.netmap(bystander);
    assert!(bystander_map.me.forwards.is_empty() && bystander_map.me.forward_targets.is_empty());

    // 同一个节点既监听又是目标（监听在虚拟 IP 上的用法）不需要规则。
    let own = ForwardInput { listen_node: target, bind: "10.66.0.2:8080".parse().unwrap(), ..input.clone() };
    let own = lab.controller.create_forward(network.id, own).unwrap();
    assert!(lab.netmap(target).me.forwards.iter().any(|forward| forward.id == own.id && forward.target == target));
    assert_eq!(lab.netmap(target).me.forward_targets.len(), 2);

    lab.controller.replace_forward(network.id, created.id, ForwardInput { enabled: false, ..input.clone() }).unwrap();
    assert!(lab.netmap(listen).me.forwards.is_empty());
    lab.controller.replace_forward(network.id, created.id, input).unwrap();
    lab.controller.delete_rule(network.id, rule).unwrap();
    assert!(lab.netmap(listen).me.forwards.is_empty() && lab.netmap(target).me.forward_targets.len() == 1);
}

#[test]
fn peer_details_follow_least_privilege() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    drop_default_rule(&lab, network.id);
    add_rule(&lab, network.id, "users", "exits", Direction::OneWay);
    let mut exit = lab.join_with(network.id, &["exits"], CAN_DO_ALL);
    let relay = lab.join_offline(network.id, &[], CAN_DO_ALL);
    let user = lab.join_offline(network.id, &["users"], Declared::default());
    lab.controller.enable_relay(network.id, relay, relay_settings()).unwrap();
    lab.controller.enable_exit(network.id, exit.id, ExitRole { lan: true, ports: None, ..ExitRole::default() }).unwrap();
    lab.controller.set_pair(network.id, user, exit.id, PairInput { keep_alive: Some(true), congestion: None }).unwrap();
    let report = Report {
        endpoints: vec!["192.168.1.5:20330".parse().unwrap(), "203.0.113.50:20330".parse().unwrap(), "192.168.1.5:20330".parse().unwrap()],
        // 挂靠关系里只有真的是 relay 的才下发，并且按延迟排。
        attached: vec![Attachment { relay: user, rtt_ms: 1, shared: false }, Attachment { relay, rtt_ms: 30, shared: false }],
        ..Report::default()
    };
    lab.controller.handle(exit.session, REMOTE, ToController::Report(Box::new(report))).unwrap();
    lab.settle(&mut [&mut exit]);

    let seen_by_user = lab.netmap(user).peer(exit.id).cloned().unwrap();
    assert_eq!(seen_by_user.exit, Some(netmap::PeerExit { lan: true, class: None, optimistic: None }));
    assert!(seen_by_user.keep_alive);
    assert_eq!(seen_by_user.attached, vec![Attachment { relay, rtt_ms: 30, shared: false }]);
    let expected: Vec<std::net::SocketAddr> =
        vec!["192.168.1.5:20330".parse().unwrap(), "203.0.113.50:20330".parse().unwrap(), std::net::SocketAddr::new(REMOTE, 20330)];
    assert_eq!(seen_by_user.endpoints, expected);
    let me = &exit.netmap().me;
    assert_eq!(me.exit, Some(ExitRole { lan: true, ports: None, ..ExitRole::default() }));

    // 出口只能被 users 访问；它自己看 user 时没有出口的提示，user 也不是出口。
    let seen_by_exit = exit.netmap().peer(user).cloned().unwrap();
    assert!(seen_by_exit.inbound && !seen_by_exit.outbound && seen_by_exit.exit.is_none() && seen_by_exit.keep_alive);

    // 只走 relay 的节点不向对端暴露地址；只主动连接的节点带着标记。
    let hide = UpdateNode { reach: Some(Some(Reach::RelayOnly)), dial_out_only: Some(true), ..UpdateNode::default() };
    lab.controller.update_node(network.id, exit.id, &hide).unwrap();
    lab.settle(&mut [&mut exit]);
    let hidden = lab.netmap(user).peer(exit.id).cloned().unwrap();
    assert!(hidden.endpoints.is_empty() && hidden.dial_out_only);
    assert_eq!((exit.netmap().me.reach, exit.netmap().me.dial_out_only), (Some(Reach::RelayOnly), true));
    lab.controller.update_node(network.id, exit.id, &UpdateNode { reach: Some(None), ..UpdateNode::default() }).unwrap();
    assert_eq!(lab.netmap(user).peer(exit.id).unwrap().endpoints.len(), 3);
}

#[test]
fn the_version_moves_only_when_the_content_changes() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    let mut a = lab.join(network.id, &[]);
    let mut b = lab.join(network.id, &[]);
    lab.settle(&mut [&mut a, &mut b]);
    let (version, received) = (a.netmap().version, a.snapshots.len());
    let node = lab.controller.node(network.id, a.id).unwrap().node;
    assert_eq!((node.netmap_version, node.sent_version, node.acked_version), (version, version, version));

    // 这些操作都不改变 a 的 netmap 的内容。
    rename(&lab, network.id, b.id, &b.netmap().me.name.clone());
    lab.controller.update_node(network.id, b.id, &UpdateNode::default()).unwrap();
    let disabled = i3t_model::admin::CreateRule {
        name: String::new(),
        src: lab.group(network.id, "x"),
        dst: lab.group(network.id, "y"),
        direction: Direction::Both,
        enabled: false,
    };
    // 分组改名也不出节点协议。
    let x = lab.controller.update_group(network.id, disabled.src, &i3t_model::admin::UpdateGroup { name: Some("X2".to_owned()) });
    assert_eq!(x.unwrap().name, "X2");
    lab.controller.create_rule(network.id, &disabled).unwrap();
    lab.controller.update_network(network.id, &i3t_model::admin::UpdateNetwork::default()).unwrap();
    lab.settle(&mut [&mut a, &mut b]);
    assert_eq!((a.netmap().version, a.snapshots.len()), (version, received));
    assert_eq!(lab.netmap(a.id).version, version);

    rename(&lab, network.id, b.id, "renamed");
    lab.settle(&mut [&mut a, &mut b]);
    assert_eq!((a.netmap().version, a.snapshots.len()), (version + 1, received + 1));
    assert_eq!(a.netmap().peer(b.id).unwrap().name, "renamed");
    assert_eq!(a.netmap(), &lab.netmap(a.id), "查到的 netmap 就是发出去的那一份");
}

#[test]
fn only_affected_nodes_get_a_new_netmap() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    drop_default_rule(&lab, network.id);
    add_rule(&lab, network.id, "a", "a", Direction::Both);
    let mut a1 = lab.join(network.id, &["a"]);
    let mut a2 = lab.join(network.id, &["a"]);
    let mut outsider = lab.join(network.id, &["b"]);
    lab.settle(&mut [&mut a1, &mut a2, &mut outsider]);
    let before = (a1.snapshots.len(), a2.snapshots.len(), outsider.snapshots.len());

    rename(&lab, network.id, a1.id, "renamed");
    lab.settle(&mut [&mut a1, &mut a2, &mut outsider]);
    assert_eq!((a1.snapshots.len(), a2.snapshots.len(), outsider.snapshots.len()), (before.0 + 1, before.1 + 1, before.2));

    // 一条不涉及任何现有节点的规则，谁也不用重发。
    add_rule(&lab, network.id, "c", "d", Direction::Both);
    lab.settle(&mut [&mut a1, &mut a2, &mut outsider]);
    assert_eq!((a1.snapshots.len(), a2.snapshots.len(), outsider.snapshots.len()), (before.0 + 1, before.1 + 1, before.2));
}

#[test]
fn a_restart_keeps_identity_versions_and_the_admin_token() {
    let dir = tempfile::tempdir().unwrap();
    let scratch = crate::store::Scratch::new();
    let database = scratch.database();
    let opened = Controller::open(dir.path(), &database, "ctl.example.com:20331".to_owned()).unwrap();
    let admin_token = opened.admin_token.expect("第一次启动要生成管理令牌");
    assert!(opened.controller.is_admin_token(&admin_token) && !opened.controller.is_admin_token("wrong"));
    let controller_key = opened.controller.public_key();
    let mut lab = Lab::around(opened.controller);
    let network = lab.network("home");
    let mut a = lab.join(network.id, &[]);
    let mut b = lab.join(network.id, &[]);
    lab.settle(&mut [&mut a, &mut b]);
    let (version, a_key) = (a.netmap().version, a.key);
    let expected = a.netmap().clone();
    drop(lab);

    let reopened = Controller::open(dir.path(), &database, "ctl.example.com:20331".to_owned()).unwrap();
    assert!(reopened.admin_token.is_none(), "管理令牌只在第一次启动时给出");
    assert!(reopened.controller.is_admin_token(&admin_token));
    assert_eq!(reopened.controller.public_key(), controller_key);
    let mut lab = Lab::around(reopened.controller);
    let node = lab.controller.node(network.id, a.id).unwrap().node;
    assert!(!node.online && node.last_seen_at.is_none(), "只注册过、从来没有带着 Hello 连上来过的节点没有最近在线的时间");
    let a = lab.connect(a_key, Declared::default()).unwrap();
    assert_eq!(a.netmap().version, version, "内容没变，重启之后版本号也不变");
    assert_eq!(a.netmap(), &expected);

    let fresh = lab.controller.issue_admin_token().unwrap();
    assert!(lab.controller.is_admin_token(&fresh) && !lab.controller.is_admin_token(&admin_token));
}

#[test]
fn a_proxy_with_ice3proxy_gives_its_node_and_its_exit_always_and_every_other_pair_off() {
    use i3t_model::admin::CreateProxy;

    let mut lab = Lab::new();
    let network = lab.network("home");
    let entry = lab.join_offline(network.id, &[], CAN_DO_ALL);
    let exit = lab.join_offline(network.id, &[], CAN_DO_ALL);
    let other = lab.join_offline(network.id, &[], CAN_DO_ALL);
    lab.controller.enable_exit(network.id, exit, ExitRole::default()).unwrap();
    let lane = |lab: &Lab, node, peer| lab.netmap(node).peer(peer).unwrap().lane;
    let both = |lab: &Lab| (lane(lab, entry, exit), lane(lab, exit, entry));
    assert_eq!(both(&lab), (LaneMode::Off, LaneMode::Off), "没有代理：没有 ice3proxy");

    lab.controller.create_proxy(network.id, proxy(entry, "127.0.0.1:1080", exit)).unwrap();
    assert_eq!(both(&lab), (LaneMode::Off, LaneMode::Off), "代理没选 ice3proxy");
    let chosen = lab.controller.create_proxy(network.id, CreateProxy { lane: true, ..proxy(entry, "127.0.0.1:1081", exit) }).unwrap();
    assert!(chosen.lane);
    assert_eq!(both(&lab), (LaneMode::Always, LaneMode::Always), "选了：两边的 netmap 里都是 always，路上有没有 UDP 都一样");
    assert!(lab.netmap(entry).me.proxies.iter().any(|proxy| proxy.id == chosen.id && proxy.lane), "监听的节点知道是哪个代理选了它");
    assert_eq!((lane(&lab, entry, other), lane(&lab, exit, other)), (LaneMode::Off, LaneMode::Off), "别的节点对没有");

    // 节点对的设置不碰 ice3proxy。
    lab.controller.set_pair(network.id, entry, exit, PairInput { keep_alive: Some(true), congestion: None }).unwrap();
    assert_eq!(both(&lab), (LaneMode::Always, LaneMode::Always));

    // 关掉选项、停用代理、删掉代理：都回到 off。
    let off = UpdateProxy { lane: Some(false), ..UpdateProxy::default() };
    assert!(!lab.controller.update_proxy(network.id, chosen.id, off).unwrap().lane);
    assert_eq!(both(&lab), (LaneMode::Off, LaneMode::Off));
    lab.controller.update_proxy(network.id, chosen.id, UpdateProxy { lane: Some(true), ..UpdateProxy::default() }).unwrap();
    assert_eq!(both(&lab), (LaneMode::Always, LaneMode::Always));
    lab.controller.update_proxy(network.id, chosen.id, UpdateProxy { enabled: Some(false), ..UpdateProxy::default() }).unwrap();
    assert_eq!(both(&lab), (LaneMode::Off, LaneMode::Off), "停用的代理不算");
    lab.controller.update_proxy(network.id, chosen.id, UpdateProxy { enabled: Some(true), ..UpdateProxy::default() }).unwrap();
    assert_eq!(both(&lab), (LaneMode::Always, LaneMode::Always));
    // 换了出口：旧的一对回到 off，新的一对是 always。
    lab.controller.enable_exit(network.id, other, ExitRole::default()).unwrap();
    lab.controller.update_proxy(network.id, chosen.id, UpdateProxy { exit: Some(other), ..UpdateProxy::default() }).unwrap();
    assert_eq!((both(&lab), lane(&lab, other, entry)), ((LaneMode::Off, LaneMode::Off), LaneMode::Always));
    lab.controller.delete_proxy(network.id, chosen.id).unwrap();
    assert_eq!(lane(&lab, other, entry), LaneMode::Off);
}

#[test]
fn old_nodes_get_always_too_and_a_controller_never_produces_udp_fallback() {
    use i3t_model::admin::CreateProxy;
    use i3t_model::control::LANE_REVISION;

    let mut lab = Lab::new();
    let network = lab.network("home");
    // 懂 ice3proxy、却不懂代理的选项的旧节点：照样拿到 always，它按自己的做法把到出口的 TCP 流都放到 ice3proxy 上。
    let declared = Hello { protocol: LANE_REVISION, ..super::super::testing::hello(CAN_DO_ALL) };
    let mut old = lab.join_as(network.id, &declared);
    let mut exit = join_speaking(&mut lab, network.id, PROTOCOL_REVISION);
    let mut other = join_speaking(&mut lab, network.id, PROTOCOL_REVISION);
    lab.settle(&mut [&mut old, &mut exit, &mut other]);
    lab.controller.enable_exit(network.id, old.id, ExitRole::default()).unwrap();
    lab.controller.create_proxy(network.id, CreateProxy { lane: true, ..proxy(exit.id, "127.0.0.1:1080", old.id) }).unwrap();
    lab.settle(&mut [&mut old, &mut exit, &mut other]);
    assert_eq!((old.netmap().peer(exit.id).unwrap().lane, exit.netmap().peer(old.id).unwrap().lane), (LaneMode::Always, LaneMode::Always));
    for member in [&old, &exit, &other] {
        assert!(
            member.netmap().peers.iter().all(|peer| peer.lane != LaneMode::UdpFallback),
            "没有节点对的设置以后，没有哪一对是 udp_fallback"
        );
    }
}

#[test]
fn the_proxy_view_says_why_ice3proxy_does_not_work_yet_between_its_node_and_its_exit() {
    use i3t_model::admin::CreateProxy;

    let mut lab = Lab::new();
    let network = lab.network("home");
    let entry = lab.join_offline(network.id, &[], CAN_DO_ALL);
    let exit = lab.join_offline(network.id, &[], CAN_DO_ALL);
    lab.controller.enable_exit(network.id, exit, ExitRole::default()).unwrap();

    let plain = lab.controller.create_proxy(network.id, proxy(entry, "127.0.0.1:1080", exit)).unwrap();
    assert_eq!((plain.lane, plain.lane_effect, plain.lanes.len()), (false, None, 0), "没选 ice3proxy：不说它");
    let chosen = lab.controller.create_proxy(network.id, CreateProxy { lane: true, ..proxy(entry, "127.0.0.1:1081", exit) }).unwrap();
    let effect = chosen.lane_effect.unwrap();
    assert!(!effect.effective);
    assert_eq!(effect.blocked, vec![LaneBlock::NoRelay], "两边都没有启用 relay，没有 TCP 端口可拨");

    // entry 启用了 relay：exit 拨它。
    lab.controller.enable_relay(network.id, entry, relay_settings()).unwrap();
    let effect = lab.controller.proxy(network.id, chosen.id).unwrap().lane_effect.unwrap();
    assert!(effect.effective && effect.blocked.is_empty(), "{effect:?}");
    assert_eq!(effect.dialers, vec![exit]);
    assert!(effect.summary.contains("共用的连接"), "要说明共用的连接和它的路照常在：{}", effect.summary);
    let listed = lab.controller.proxies(network.id, None).unwrap();
    assert_eq!(listed.iter().find(|proxy| proxy.id == chosen.id).unwrap().lane_effect, Some(effect), "列表里也有");

    // 在线的旧版本节点不懂 ice3proxy。
    let mut old = lab.join(network.id, &[]);
    lab.settle(&mut [&mut old]);
    let to_old = lab.controller.create_proxy(network.id, CreateProxy { lane: true, ..proxy(old.id, "127.0.0.1:1082", exit) }).unwrap();
    let effect = to_old.lane_effect.unwrap();
    assert_eq!((effect.blocked, effect.dialers), (vec![LaneBlock::NoRelay, LaneBlock::NodeTooOld { node: old.id }], Vec::new()));

    // 访问规则不再让监听的节点访问出口。
    drop_default_rule(&lab, network.id);
    let effect = lab.controller.proxy(network.id, chosen.id).unwrap().lane_effect.unwrap();
    assert_eq!(effect.blocked, vec![LaneBlock::NotConnected]);
    assert!(effect.summary.contains("共用的连接"), "{}", effect.summary);
}

#[test]
fn the_proxy_view_carries_what_both_ends_report_about_their_lanes_and_how_old_it_is() {
    use i3t_model::admin::CreateProxy;
    use i3t_model::control::{LaneReport, PeerLanes};

    let mut lab = Lab::new();
    let network = lab.network("home");
    let hello = Hello { protocol: PROTOCOL_REVISION, ..super::super::testing::hello(CAN_DO_ALL) };
    let mut relay = lab.join_as(network.id, &hello);
    let mut member = lab.join_as(network.id, &hello);
    lab.settle(&mut [&mut relay, &mut member]);
    lab.controller.enable_relay(network.id, relay.id, relay_settings()).unwrap();
    lab.controller.enable_exit(network.id, relay.id, ExitRole::default()).unwrap();
    let plain = lab.controller.create_proxy(network.id, proxy(member.id, "127.0.0.1:1080", relay.id)).unwrap();
    let chosen =
        lab.controller.create_proxy(network.id, CreateProxy { lane: true, ..proxy(member.id, "127.0.0.1:1081", relay.id) }).unwrap();
    let report = |peer| {
        let lanes = PeerLanes {
            peer,
            dials: false,
            control: true,
            idle: 0,
            ready: 0,
            parked_at_peer: 0,
            udp_path: Some(true),
            counts: i3t_model::control::LaneCounts { in_use: 2, ..Default::default() },
        };
        ToController::Report(Box::new(Report {
            lanes: Some(Box::new(LaneReport { peers: vec![lanes], ..LaneReport::default() })),
            ..Report::default()
        }))
    };
    member.send(&lab.controller, report(relay.id));
    relay.send(&lab.controller, report(member.id));

    let view = lab.controller.proxy(network.id, chosen.id).unwrap();
    let mut sides: Vec<_> =
        view.lanes.iter().map(|side| (side.node, side.lanes.peer, side.lanes.counts.in_use, side.reported_secs_ago)).collect();
    sides.sort();
    let mut expected = vec![(member.id, relay.id, 2, Some(0)), (relay.id, member.id, 2, Some(0))];
    expected.sort();
    assert_eq!(sides, expected, "两头各自报的、和对方之间的 lane，刚报的");
    assert!(view.lane_effect.unwrap().effective);
    assert!(lab.controller.proxy(network.id, plain.id).unwrap().lanes.is_empty(), "没选 ice3proxy 的代理不列这一对的 lane");
}

/// 配了公司出口转发接口的节点的自我介绍。
fn gateway_hello() -> Hello {
    Hello { declared: Declared { internet_gateway: true, ..CAN_DO_ALL }, ..super::super::testing::modern_hello("0.2.1") }
}

/// 出口客户端重连时的自我介绍。
fn client_hello() -> Hello {
    super::super::testing::modern_hello("0.1.19")
}

/// 节点最后确认的那一版出口授权：它重连时原样报回 controller。
fn tip(member: &Member) -> InternetTip {
    let internet = &member.netmap().internet;
    InternetTip { revision: internet.revision, tag: internet.tag.clone() }
}

/// 带着确认过的那一版重连，像真的节点那样。
fn reconnect(lab: &mut Lab, member: &Member, hello: &Hello) -> Member {
    lab.connect_as(member.key, &Hello { internet: tip(member), ..hello.clone() }).unwrap()
}

/// 把整个数据库原样留一份，像 `pg_dump` 那样。
pub(super) fn backup(lab: &Lab) {
    lab.controller.lock().store.execute_batch(
        "DO $$ DECLARE t text; BEGIN
             FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = current_schema() AND tablename NOT LIKE 'backup\\_%' LOOP
                 EXECUTE format('DROP TABLE IF EXISTS %I', 'backup_' || t);
                 EXECUTE format('CREATE TABLE %I AS TABLE %I', 'backup_' || t, t);
             END LOOP;
         END $$",
    );
}

/// 把数据库换回 [`backup`] 留下的那一份，controller 照重启那样重新读一遍。之后的一切（授权的改动、签发记录、
/// 停发和确认本身）都没有了。调用之前节点都要先断开：重启之后没有谁还连着。
pub(super) fn restore(lab: &Lab) {
    let mut inner = lab.controller.lock();
    assert!(inner.live.is_empty(), "恢复备份等于重启，节点都要先断开");
    inner.store.execute_batch(
        "DO $$ DECLARE t text; BEGIN
             SET LOCAL session_replication_role = replica;
             FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = current_schema() AND tablename NOT LIKE 'backup\\_%' LOOP
                 EXECUTE format('DELETE FROM %I', t);
                 EXECUTE format('INSERT INTO %I SELECT * FROM %I', t, 'backup_' || t);
             END LOOP;
         END $$",
    );
    inner.load_sync().unwrap();
}

fn disconnect_all(lab: &Lab, members: &[&Member]) {
    for member in members {
        lab.controller.disconnect(member.session);
    }
    lab.settle(&mut []);
}

fn exit_hold(lab: &Lab, network: NetworkId) -> Option<i3t_model::admin::ExitHold> {
    lab.controller.network(network).unwrap().exit_hold
}

fn ports(member: &Member) -> Option<Vec<u16>> {
    member.netmap().me.exit.as_ref().and_then(|role| role.ports.clone())
}

/// 网关原先放行 80、443，后来收紧到只放行 443。数据库恢复到收紧之前的备份，管理员又给一名新成员授了权。
///
/// 以前由节点按每条关系的起点自己判断，新成员的起点连带认可了备份里的旧范围：新成员拿到 80、443。
/// 现在网关一连上来，controller 就认出自己的数据库比它见过的旧：这个网络的出口授权全部停发，没有任何记忆的
/// 新成员也一样，直到管理员核对了配置并确认。
#[test]
fn a_restored_backup_grants_nothing_until_an_administrator_confirms_the_exits() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let group = lab.group(network, "travel");
    let member = |groups| UpdateNode { groups: Some(groups), ..UpdateNode::default() };
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut old = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    lab.controller.update_node(network, old.id, &member(vec![group])).unwrap();
    let wide = ExitRole { internet_groups: vec![group], ports: Some(vec![80, 443]), ..ExitRole::default() };
    lab.controller.enable_exit(network, gateway.id, wide.clone()).unwrap();
    lab.settle(&mut [&mut gateway, &mut old]);
    assert_eq!(ports(&gateway), Some(vec![80, 443]));
    backup(&lab);

    let narrow = ExitRole { ports: Some(vec![443]), ..wide };
    lab.controller.enable_exit(network, gateway.id, narrow.clone()).unwrap();
    lab.settle(&mut [&mut gateway, &mut old]);
    assert_eq!(ports(&gateway), Some(vec![443]));
    let narrowed = gateway.netmap().internet.revision;

    disconnect_all(&lab, &[&gateway, &old]);
    restore(&lab);
    // 恢复之后管理员给新成员授权。网关还没连上来，controller 不知道自己旧了。
    let mut new = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    lab.controller.update_node(network, new.id, &member(vec![group])).unwrap();
    lab.settle(&mut [&mut new]);
    assert_eq!(exit_hold(&lab, network), None);
    // 这时库里给网关记的版本号正好追平了它手上的那一版，内容却是另一份（80、443，两名成员）：只比大小认不出来。
    assert_eq!(lab.netmap(gateway.id).internet.revision, narrowed);
    assert_eq!(lab.netmap(gateway.id).internet.clients, [old.id, new.id]);

    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    lab.settle(&mut [&mut gateway, &mut new]);
    let hold = exit_hold(&lab, network).expect("出口授权应该停发了");
    assert_eq!(hold.node, gateway.id);
    assert_eq!(hold.node_name, Some(lab.controller.node(network, gateway.id).unwrap().node.name));
    assert!(gateway.netmap().internet.clients.is_empty(), "网关不替任何人转发，新成员也不行");
    assert!(gateway.netmap().internet.revision > narrowed, "发给它的比它手上的新，它才会接受这次停发");
    assert!(!new.netmap().internet.grants_anything(), "新成员没有记忆，靠 controller 不发");
    let mut old = reconnect(&mut lab, &old, &client_hello());
    lab.settle(&mut [&mut gateway, &mut new, &mut old]);
    assert!(!old.netmap().internet.grants_anything());

    // 停发期间管理员照常改配置，改了也不下发授权。controller 重启、节点重连都不放开。
    lab.controller.enable_exit(network, gateway.id, narrow).unwrap();
    lab.settle(&mut [&mut gateway, &mut new, &mut old]);
    assert_eq!(ports(&gateway), Some(vec![443]), "网关自己的配置照常下发");
    assert!(gateway.netmap().internet.clients.is_empty());
    disconnect_all(&lab, &[&gateway, &new, &old]);
    lab.controller.lock().load_sync().unwrap();
    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    let mut new = reconnect(&mut lab, &new, &client_hello());
    let mut old = reconnect(&mut lab, &old, &client_hello());
    lab.settle(&mut [&mut gateway, &mut new, &mut old]);
    assert_eq!(exit_hold(&lab, network).map(|hold| hold.node), Some(gateway.id));
    assert!(gateway.netmap().internet.clients.is_empty());
    assert!(!new.netmap().internet.grants_anything() && !old.netmap().internet.grants_anything());

    let confirmed = lab.controller.confirm_exits(network).unwrap();
    assert_eq!(confirmed.exit_hold, None);
    lab.settle(&mut [&mut gateway, &mut new, &mut old]);
    assert_eq!(gateway.netmap().internet.clients, [old.id, new.id]);
    assert_eq!(ports(&gateway), Some(vec![443]), "下发的是管理员核对过的范围");
    assert_eq!(new.netmap().internet.gateways, [gateway.id]);
    assert_eq!(old.netmap().internet.gateways, [gateway.id]);
    let revision = gateway.netmap().internet.revision;
    assert_eq!(revision >> 32, 1, "确认之后签发的版本落在新的一代里");
    // 没有停发时再确认一次，什么也不做。
    lab.controller.confirm_exits(network).unwrap();
    lab.settle(&mut [&mut gateway, &mut new, &mut old]);
    assert_eq!(gateway.netmap().internet.revision, revision);
    let actions: Vec<String> = lab.controller.oplog(50).unwrap().into_iter().map(|entry| entry.action).collect();
    assert_eq!(actions.iter().filter(|action| *action == "network.exit.hold").count(), 1);
    assert_eq!(actions.iter().filter(|action| *action == "network.exit.confirm").count(), 1);
}

/// 恢复之后管理员先改了好几次，库里的版本号已经超过节点手上的。节点那一版不在签发记录里，照样认得出来。
#[test]
fn a_fork_is_recognised_after_the_database_has_moved_past_what_the_node_holds() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let group = lab.group(network, "all");
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let role = |ports: &[u16]| ExitRole { internet_groups: vec![group], ports: Some(ports.to_vec()), ..ExitRole::default() };
    lab.controller.enable_exit(network, gateway.id, role(&[80, 443])).unwrap();
    lab.settle(&mut [&mut gateway, &mut client]);
    backup(&lab);
    lab.controller.enable_exit(network, gateway.id, role(&[443])).unwrap();
    lab.settle(&mut [&mut gateway, &mut client]);
    let narrowed = gateway.netmap().internet.revision;

    disconnect_all(&lab, &[&gateway, &client]);
    restore(&lab);
    for port in [8080, 8081, 8082] {
        lab.controller.enable_exit(network, gateway.id, role(&[80, 443, port])).unwrap();
    }
    assert!(lab.netmap(gateway.id).internet.revision > narrowed);
    // 客户端的授权从备份到现在没有变过（端口只写在网关那一份里）：它手上的就是记录里的，不算证据。
    let mut client = reconnect(&mut lab, &client, &client_hello());
    lab.settle(&mut [&mut client]);
    assert_eq!(exit_hold(&lab, network), None);
    assert_eq!(client.netmap().internet.gateways, [gateway.id]);

    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    lab.settle(&mut [&mut gateway, &mut client]);
    assert_eq!(exit_hold(&lab, network).map(|hold| hold.node), Some(gateway.id));
    assert!(gateway.netmap().internet.clients.is_empty() && !client.netmap().internet.grants_anything());
}

/// 只是落后的节点（离线期间管理员改过几次）不是证据。别的节点的凭据、改过的版本号、乱写的凭据也不是：
/// 一个节点不能凭一句话让全网的出口停下来。
#[test]
fn a_node_that_is_merely_behind_or_reports_a_tip_it_was_never_issued_pauses_nothing() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let group = lab.group(network, "all");
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let role = |ports: &[u16]| ExitRole { internet_groups: vec![group], ports: Some(ports.to_vec()), ..ExitRole::default() };
    lab.controller.enable_exit(network, gateway.id, role(&[80, 443])).unwrap();
    lab.settle(&mut [&mut gateway, &mut client]);
    let before = gateway.netmap().internet.revision;

    lab.controller.disconnect(gateway.session);
    lab.controller.enable_exit(network, gateway.id, role(&[443])).unwrap();
    lab.controller.enable_exit(network, gateway.id, role(&[443, 8443])).unwrap();
    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    lab.settle(&mut [&mut gateway, &mut client]);
    assert_eq!(exit_hold(&lab, network), None);
    assert_eq!(gateway.netmap().internet.revision, before + 2);
    assert_eq!((ports(&gateway), gateway.netmap().internet.clients.clone()), (Some(vec![443, 8443]), vec![client.id]));

    let genuine = tip(&client);
    let current = client.netmap().internet.revision;
    for claimed in [
        InternetTip { revision: genuine.revision + 100, ..genuine.clone() },
        InternetTip { revision: 5 << 32, ..genuine.clone() },
        InternetTip { tag: tip(&gateway).tag, ..genuine.clone() },
        tip(&gateway),
        InternetTip { tag: "AAAA".to_owned(), ..genuine.clone() },
        InternetTip { tag: String::new(), ..genuine.clone() },
    ] {
        lab.controller.disconnect(client.session);
        client = lab.connect_as(client.key, &Hello { internet: claimed.clone(), ..client_hello() }).unwrap();
        lab.settle(&mut [&mut gateway, &mut client]);
        assert_eq!(exit_hold(&lab, network), None, "{claimed:?}");
        assert_eq!(client.netmap().internet.gateways, [gateway.id], "{claimed:?}");
        assert_eq!(client.netmap().internet.revision, current, "不认的凭据不改它的版本：{claimed:?}");
        assert_eq!(gateway.netmap().internet.clients, [client.id]);
    }
}

/// 管理员确认之后才回来的节点，手上还是确认之前签发的版本，同样不在签发记录里。那次回退已经核对过，不再停一次：
/// 不然每台晚归的笔记本都会让全网的出口停下来。确认本身也随数据库一起回退时（又恢复了一次），照样认得出来。
#[test]
fn a_node_returning_after_the_confirmation_does_not_pause_the_exits_again() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let group = lab.group(network, "all");
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let mut late = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let role = |dns: Option<&str>| ExitRole {
        internet_groups: vec![group],
        internet_dns: dns.map(|dns| dns.parse().unwrap()),
        ..ExitRole::default()
    };
    lab.controller.enable_exit(network, gateway.id, role(None)).unwrap();
    lab.settle(&mut [&mut gateway, &mut client, &mut late]);
    backup(&lab);
    // 备份之后授权变过两次，每个节点都确认到了备份里没有的版本。
    for dns in ["11.0.0.14", "11.0.0.15"] {
        lab.controller.enable_exit(network, gateway.id, role(Some(dns))).unwrap();
        lab.settle(&mut [&mut gateway, &mut client, &mut late]);
    }
    let held_by_late = tip(&late);

    disconnect_all(&lab, &[&gateway, &client, &late]);
    restore(&lab);
    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    let mut client = reconnect(&mut lab, &client, &client_hello());
    lab.settle(&mut [&mut gateway, &mut client]);
    assert_eq!(exit_hold(&lab, network).map(|hold| hold.node), Some(gateway.id), "记着最先报来的那个");
    lab.controller.confirm_exits(network).unwrap();
    lab.settle(&mut [&mut gateway, &mut client]);
    assert_eq!(client.netmap().internet.gateways, [gateway.id]);
    assert_eq!(client.netmap().internet.revision >> 32, 1);

    let mut late = reconnect(&mut lab, &late, &client_hello());
    lab.settle(&mut [&mut gateway, &mut client, &mut late]);
    assert_eq!(exit_hold(&lab, network), None, "确认之前签发的版本不再让出口停一次");
    assert_eq!(late.netmap().internet.gateways, [gateway.id]);
    assert!(late.netmap().internet.revision > held_by_late.revision, "发给它的比它手上的新");
    assert_eq!(gateway.netmap().internet.clients, [client.id, late.id]);
    assert_eq!(client.netmap().internet.gateways, [gateway.id]);

    // 又恢复了一次同一份备份：上次的确认也没有了。节点手上是第 1 代签发的，库里才第 0 代。
    disconnect_all(&lab, &[&gateway, &client, &late]);
    restore(&lab);
    assert_eq!(exit_hold(&lab, network), None);
    let mut late = reconnect(&mut lab, &late, &client_hello());
    lab.settle(&mut [&mut late]);
    assert_eq!(exit_hold(&lab, network).map(|hold| hold.node), Some(late.id));
    assert!(!late.netmap().internet.grants_anything());
    lab.controller.confirm_exits(network).unwrap();
    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    lab.settle(&mut [&mut gateway, &mut late]);
    assert_eq!(exit_hold(&lab, network), None, "网关手上是第 1 代的版本，这次确认之后已经是第 2 代");
    assert_eq!(late.netmap().internet.revision >> 32, 2, "新的一代比节点见过的都大");
    assert_eq!(gateway.netmap().internet.revision >> 32, 2);
    assert_eq!(gateway.netmap().internet.clients, [client.id, late.id]);
}

/// 备份正好落在管理员的修改提交之后、下发之前：库里的配置是新的，各节点的版本还是旧的。重启之后照配置重新定版本，
/// 定出来的和节点后来确认的是同一版（同一个版本号、同一份内容），所以不算回退。
#[test]
fn a_backup_between_the_admin_commit_and_publication_reissues_the_same_revision() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let group = lab.group(network, "all");
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let role = |ports: &[u16]| ExitRole { internet_groups: vec![group], ports: Some(ports.to_vec()), ..ExitRole::default() };
    lab.controller.enable_exit(network, gateway.id, role(&[80, 443])).unwrap();
    lab.settle(&mut [&mut gateway, &mut client]);
    let before = gateway.netmap().internet.revision;
    // 管理员的修改已经写进了库，节点的版本和签发记录还没有跟上，这时备份。
    {
        let inner = lab.controller.lock();
        let mut node = inner.store.node(gateway.id).unwrap().unwrap();
        node.exit.as_mut().unwrap().ports = Some(vec![443]);
        inner.store.update_node(&node).unwrap();
    }
    backup(&lab);
    lab.controller.enable_exit(network, gateway.id, role(&[443])).unwrap();
    lab.settle(&mut [&mut gateway, &mut client]);
    assert_eq!((gateway.netmap().internet.revision, ports(&gateway)), (before + 1, Some(vec![443])));

    disconnect_all(&lab, &[&gateway, &client]);
    restore(&lab);
    let mut gateway = reconnect(&mut lab, &gateway, &gateway_hello());
    let mut client = reconnect(&mut lab, &client, &client_hello());
    lab.settle(&mut [&mut gateway, &mut client]);
    assert_eq!(exit_hold(&lab, network), None);
    assert_eq!((gateway.netmap().internet.revision, ports(&gateway)), (before + 1, Some(vec![443])));
    assert_eq!(gateway.netmap().internet.clients, [client.id]);
}

#[test]
fn a_failed_internet_revision_write_does_not_publish_either_version() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let group = lab.group(network, "all");
    let mut gateway = lab.join_as(network, &gateway_hello());
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    lab.settle(&mut [&mut gateway, &mut client]);
    let id = client.id;
    let stored = || lab.controller.lock().store.node(id).unwrap().unwrap().netmap;
    let before = stored();
    assert_eq!(before.internet_revision, 0);
    super::ordering::block_column_of(&lab, "internet_revision", client.id);
    let role = ExitRole { internet_groups: vec![group], ..ExitRole::default() };
    assert!(lab.controller.enable_exit(network, gateway.id, role).is_err());
    assert_eq!(client.receive(), 0);
    assert_eq!(stored(), before);
    assert_eq!(lab.controller.lock().sync[&client.id].state, before);
    lab.controller.lock().store.unblock("no_internet_revision", "nodes");
    lab.settle(&mut [&mut gateway, &mut client]);
    let after = stored();
    assert_eq!(after.version, before.version + 1);
    assert_eq!(after.internet_revision, client.netmap().internet.revision);
    assert!(after.internet_revision > 0);
    assert_eq!(after.internet_digest, client.netmap().internet_digest());
}

/// 网关和客户端各自和 controller 断开、按任意顺序重连（controller 重启就是这样），两边的授权都不变：
/// 数据面不经过 controller，不能因为谁先连上来就把对方从 netmap 里拿掉。离线只作为显示用的提示下发给客户端。
#[test]
fn internet_grants_do_not_follow_who_is_connected_to_the_controller() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let group = lab.group(network, "travel");
    let mut client = join_speaking(&mut lab, network, PROTOCOL_REVISION);
    let enrolled = lab.join_as(network, &gateway_hello());
    let gateway_key = enrolled.key;
    lab.controller.disconnect(enrolled.session);
    let mut gateway = lab.connect_as(gateway_key, &gateway_hello()).unwrap();
    lab.controller.update_node(network, client.id, &UpdateNode { groups: Some(vec![group]), ..UpdateNode::default() }).unwrap();
    lab.controller.enable_exit(network, gateway.id, ExitRole { internet_groups: vec![group], ..ExitRole::default() }).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    assert_eq!(client.netmap().exit_candidates().collect::<Vec<_>>(), vec![gateway.id]);
    assert!(!client.netmap().exit_offline(gateway.id));
    let client_revision = client.netmap().internet.revision;
    let gateway_revision = gateway.netmap().internet.revision;
    assert!(client_revision >= 1 && gateway_revision >= 1);

    // 网关和 controller 断开：客户端照旧能用它，只多一个"离线"的提示。
    lab.controller.disconnect(gateway.session);
    lab.settle(&mut [&mut client]);
    assert_eq!(client.netmap().internet.gateways, vec![gateway.id]);
    assert!(client.netmap().exit_offline(gateway.id));
    assert_eq!(client.netmap().internet.revision, client_revision);

    // controller 重启后客户端先连上：它拿到的 netmap 里网关还在。
    let client_key = client.key;
    lab.controller.disconnect(client.session);
    lab.controller.lock().load_sync().unwrap();
    rename(&lab, network, gateway.id, "gateway-renamed");
    assert_eq!(lab.netmap(client.id).internet.revision, client_revision, "离线重算不能产生假撤权");
    let mut client = lab.connect_as(client_key, &super::super::testing::modern_hello("0.1.19")).unwrap();
    lab.settle(&mut [&mut client]);
    assert_eq!(client.netmap().internet.gateways, vec![gateway.id]);
    assert!(client.netmap().exit_offline(gateway.id));
    assert_eq!(client.netmap().internet.revision, client_revision);

    // 网关重新连上：客户端的提示随之撤掉。客户端再断开，网关那边的授权也不变。
    let mut gateway = lab.connect_as(gateway_key, &gateway_hello()).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(!client.netmap().exit_offline(gateway.id));
    assert_eq!(gateway.netmap().internet.clients, vec![client.id]);
    assert_eq!(client.netmap().internet.revision, client_revision);
    assert_eq!(gateway.netmap().internet.revision, gateway_revision);
    lab.controller.disconnect(client.session);
    lab.settle(&mut [&mut gateway]);
    assert_eq!(gateway.netmap().internet.clients, vec![client.id]);

    // 网关的新版本不再声明能转发（去掉了 `[gateway]`）：存进数据库，客户端那边的授权跟着撤掉。
    let mut client = lab.connect_as(client_key, &super::super::testing::modern_hello("0.1.19")).unwrap();
    lab.controller.disconnect(gateway.session);
    let mut gateway = lab.connect_as(gateway_key, &Hello { declared: CAN_DO_ALL, ..super::super::testing::modern_hello("0.2.1") }).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(client.netmap().internet.gateways.is_empty() && gateway.netmap().internet.clients.is_empty());
    assert!(client.netmap().internet.revision > client_revision);
    assert!(gateway.netmap().internet.revision > gateway_revision);
}

/// 一个说着指定版本节点协议的节点加入，保持在线。
fn join_speaking(lab: &mut Lab, network: i3t_model::admin::NetworkId, protocol: u32) -> super::super::testing::Member {
    let hello = Hello { protocol, ..super::super::testing::modern_hello("0.1.19") };
    lab.join_as(network, &hello)
}

#[test]
fn directional_probes_require_two_capable_nodes_and_follow_upgrades() {
    let mut lab = Lab::new();
    let network = lab.network("quality").id;
    let revision = i3t_model::control::QUALITY_PROBE_REVISION;
    let mut a = join_speaking(&mut lab, network, revision);
    let mut b = join_speaking(&mut lab, network, revision - 1);
    for protocol in [revision - 1, revision, revision - 1] {
        b = reconnect(&mut lab, &b, &Hello { protocol, ..client_hello() });
        lab.settle(&mut [&mut a, &mut b]);
        assert_eq!(a.netmap().peer(b.id).unwrap().quality_probes, protocol >= revision);
        assert_eq!(b.netmap().peer(a.id).unwrap().quality_probes, protocol >= revision);
    }
}

#[test]
fn the_pair_list_holds_every_pair_and_only_special_settings_are_stored() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    let nodes: Vec<_> = (0..4).map(|_| lab.join_offline(network.id, &[], Declared::default())).collect();
    let other = lab.network("work");
    lab.join_offline(other.id, &[], Declared::default());

    let listed = || lab.controller.pairs(network.id).unwrap();
    let all: Vec<_> = listed().iter().map(|pair| (pair.setting.a, pair.setting.b)).collect();
    let [one, two, three, four] = [0, 1, 2, 3].map(|index| nodes[index]);
    assert_eq!(all, [(one, two), (one, three), (one, four), (two, three), (two, four), (three, four)], "这个网络里的每一对，按编号排");
    assert!(listed().iter().all(|pair| !pair.stored && pair.setting.is_default()), "没有设置过的都是默认");

    let cubic = PairInput { congestion: Some(Some(Congestion::Cubic)), ..PairInput::default() };
    lab.controller.set_pair(network.id, four, two, cubic).unwrap();
    let special: Vec<_> = listed().into_iter().filter(|pair| pair.stored).collect();
    assert_eq!(special.len(), 1);
    assert_eq!(special[0].setting, PairSetting { a: two, b: four, keep_alive: false, congestion: Some(Congestion::Cubic) });
    assert_eq!(listed().len(), 6, "有设置的还是那一行，不多出一行");

    // 改回各项都是默认值：不留着设置，和没有设置过一样。
    let back = PairInput { congestion: Some(None), ..PairInput::default() };
    let view = lab.controller.set_pair(network.id, two, four, back).unwrap();
    assert!(!view.stored && view.setting.is_default());
    assert!(listed().iter().all(|pair| !pair.stored));
    assert_eq!(
        lab.controller.delete_pair(network.id, two, four).unwrap_err().code(),
        i3t_model::admin::ErrorCode::NotFound,
        "已经是默认的一对没有可去掉的设置"
    );
    // 对一对默认的节点写默认值：什么都不留。
    let plain = lab.controller.set_pair(network.id, one, two, PairInput { keep_alive: Some(false), congestion: None }).unwrap();
    assert!(!plain.stored);
}

#[test]
fn the_view_of_a_pair_without_a_setting_says_it_is_the_default() {
    let mut lab = Lab::new();
    let network = lab.network("home");
    let relay = lab.join_offline(network.id, &[], CAN_DO_ALL);
    let member = lab.join_offline(network.id, &[], Declared::default());

    let view = lab.controller.pair(network.id, member, relay).unwrap();
    assert!(!view.stored, "没有存下的设置");
    let setting = view.setting;
    assert_eq!((setting.a, setting.b), (relay.min(member), relay.max(member)), "先后顺序无所谓");
    assert_eq!((setting.keep_alive, setting.congestion), (false, None), "各项都是默认值");
    assert_eq!(lab.controller.pairs(network.id).unwrap(), vec![view], "列表里也有它，是默认的");

    let keep = PairInput { keep_alive: Some(true), congestion: None };
    let view = lab.controller.set_pair(network.id, member, relay, keep).unwrap();
    assert!(view.stored && view.setting.keep_alive);
    assert_eq!(lab.controller.pairs(network.id).unwrap(), vec![view]);
    lab.controller.delete_pair(network.id, relay, member).unwrap();
    assert!(!lab.controller.pair(network.id, member, relay).unwrap().stored);

    assert_eq!(lab.controller.pair(network.id, member, member).unwrap_err().code(), i3t_model::admin::ErrorCode::InvalidRequest);
    let other = lab.network("work");
    assert_eq!(lab.controller.pair(other.id, member, relay).unwrap_err().code(), i3t_model::admin::ErrorCode::NotFound);
}

#[test]
fn a_chosen_profile_reaches_only_that_node_and_its_report_shows_in_the_detail() {
    use i3t_model::control::PerformanceReport;
    use i3t_model::netmap::Profile;

    let mut lab = Lab::new();
    let network = lab.network("home");
    let mut a = lab.join(network.id, &[]);
    let mut b = lab.join(network.id, &[]);
    lab.settle(&mut [&mut a, &mut b]);
    assert_eq!(a.netmap().me.profile, None, "没有选档位时节点用自己的");

    let low = UpdateNode { profile: Some(Some(Profile::LowFootprint)), ..UpdateNode::default() };
    let node = lab.controller.update_node(network.id, a.id, &low).unwrap();
    assert_eq!(node.profile, Some(Profile::LowFootprint));
    let version_of_b = b.netmap().version;
    lab.settle(&mut [&mut a, &mut b]);
    assert_eq!(a.netmap().me.profile, Some(Profile::LowFootprint));
    assert_eq!(b.netmap().version, version_of_b, "别的节点的 netmap 不因为它的档位变");

    let running =
        PerformanceReport { profile: Profile::LowFootprint, threads: 2, restart_pending: true, overrides: vec!["threads".into()] };
    a.send(&lab.controller, ToController::Report(Box::new(Report { performance: Some(Box::new(running.clone())), ..Report::default() })));
    assert_eq!(lab.controller.node(network.id, a.id).unwrap().performance, Some(running));
    assert_eq!(lab.controller.node(network.id, b.id).unwrap().performance, None, "旧版本或者还没报过的节点没有");

    let cleared = lab.controller.update_node(network.id, a.id, &UpdateNode { profile: Some(None), ..UpdateNode::default() }).unwrap();
    assert_eq!(cleared.profile, None);
    lab.settle(&mut [&mut a]);
    assert_eq!(a.netmap().me.profile, None);
}

#[test]
fn the_reported_vnet_state_shows_in_the_node_detail_and_its_peers_learn_when_it_has_no_nic() {
    use i3t_model::control::{Firewall, NameService, RuleState, VnetCause, VnetReport, VnetState};

    let mut lab = Lab::new();
    let network = lab.network("home");
    let mut a = lab.join(network.id, &[]);
    let mut b = lab.join(network.id, &[]);
    lab.settle(&mut [&mut a, &mut b]);
    assert!(b.netmap().no_vnet.is_empty(), "还没报过的节点当作有网卡");

    let installed = VnetReport {
        state: VnetState::Installed { device: "i3t0".into(), mtu: 1280, names: NameService::NoResolver },
        firewall: Firewall { accept: RuleState::On, guard: RuleState::On },
        sent_packets: 3,
        sent_bytes: 300,
        received_packets: 2,
        received_bytes: 200,
        dropped: Default::default(),
    };
    let report = |vnet: Option<VnetReport>| ToController::Report(Box::new(Report { vnet: vnet.map(Box::new), ..Report::default() }));
    a.send(&lab.controller, report(Some(installed.clone())));
    assert_eq!(lab.controller.node(network.id, a.id).unwrap().vnet, Some(installed.clone()));
    assert_eq!(lab.controller.node(network.id, b.id).unwrap().vnet, None, "旧版本或者还没报过的节点没有");
    lab.settle(&mut [&mut a, &mut b]);
    assert!(b.netmap().no_vnet.is_empty());

    let failed = VnetReport {
        state: VnetState::Failed { cause: VnetCause::NoPermission { missing: vec!["CAP_NET_ADMIN".into()] } },
        firewall: Firewall::default(),
        ..installed.clone()
    };
    a.send(&lab.controller, report(Some(failed.clone())));
    assert_eq!(lab.controller.node(network.id, a.id).unwrap().vnet, Some(failed));
    lab.settle(&mut [&mut a, &mut b]);
    assert_eq!(b.netmap().no_vnet, [a.id], "对端知道它没有网卡");
    assert!(a.netmap().no_vnet.is_empty(), "它自己的 netmap 里没有自己");

    a.send(&lab.controller, report(Some(installed)));
    lab.settle(&mut [&mut a, &mut b]);
    assert!(b.netmap().no_vnet.is_empty(), "装上了：对端跟着知道");
    a.send(&lab.controller, report(None));
    lab.settle(&mut [&mut a, &mut b]);
    assert_eq!(b.netmap().no_vnet, [a.id], "不报的是不懂虚拟网卡的旧版本：没有网卡");
}

#[test]
fn a_report_reaches_the_peers_almost_at_once_but_a_burst_of_reports_is_published_at_most_once_a_window() {
    use std::time::{Duration, Instant};

    let window = Duration::from_secs(1);
    let mut lab = Lab::with_timing(super::super::Timing { ack_coalesce: Duration::ZERO, report_coalesce: window, ..Default::default() });
    let network = lab.network("home");
    let mut watcher = lab.join(network.id, &[]);
    let mut first = lab.join(network.id, &[]);
    let mut second = lab.join(network.id, &[]);
    lab.settle(&mut [&mut watcher, &mut first, &mut second]);
    let endpoint = |port: u16| Report { endpoints: vec![std::net::SocketAddr::from(([203, 0, 113, 7], port))], ..Report::default() };
    let due = |lab: &Lab| lab.controller.lock().dirty.get(&watcher.id).map(|deferred| deferred.due);

    let reported = Instant::now();
    lab.controller.handle(first.session, REMOTE, ToController::Report(Box::new(endpoint(1000)))).unwrap();
    let lead = due(&lab).expect("对端的 netmap 要重算");
    assert!(lead < reported + window / 2, "离上一次够久了：不等满一个窗口");

    // 紧接着又一个节点报了：还没发的那一次带上它，不另排。
    lab.controller.handle(second.session, REMOTE, ToController::Report(Box::new(endpoint(2000)))).unwrap();
    assert_eq!(due(&lab), Some(lead));

    // 那一次发出去之后马上又有变化：等到上一次之后满一个窗口，不一阵阵地发。
    lab.controller.lock().dirty.clear();
    lab.controller.handle(first.session, REMOTE, ToController::Report(Box::new(endpoint(3000)))).unwrap();
    assert!(due(&lab).is_some_and(|next| next >= lead + window), "同一个节点两次之间至少隔一个窗口");
}

#[test]
fn a_node_whose_relays_answer_only_over_tcp_is_held_without_udp_after_a_while_and_its_peers_are_told() {
    use std::time::Duration;

    use i3t_crypto::NodeKey;
    use i3t_model::control::{NameService, RelayTry, TryOutcome, VnetReport, VnetState};

    use crate::store::{Scratch, Store};

    let scratch = Scratch::new();
    let database = scratch.database();
    let settle = Duration::from_millis(300);
    let timing =
        super::super::Timing { ack_coalesce: Duration::ZERO, report_coalesce: Duration::ZERO, no_udp_settle: settle, ..Default::default() };
    let open = || {
        Controller::new(Store::open(&database).unwrap(), NodeKey::generate().unwrap(), "ctl.example.com:20331".to_owned(), timing).unwrap()
    };
    let mut lab = Lab::around(open());
    let network = lab.network("home");
    let relay_hello = Hello { protocol: PROTOCOL_REVISION, ..super::super::testing::hello(CAN_DO_ALL) };
    let (mut r, mut s) = (lab.join_as(network.id, &relay_hello), lab.join_as(network.id, &relay_hello));
    let mut y = join_speaking(&mut lab, network.id, PROTOCOL_REVISION);
    for relay in [r.id, s.id] {
        lab.controller.enable_relay(network.id, relay, relay_settings()).unwrap();
    }
    // 这里只看 no_udp，节点都报虚拟网卡装着：虚拟网卡的状况 controller 不存，重启之后到节点再报之前不知道，
    // 没有网卡的节点那时会先从对端 netmap 的 no_vnet 里出去。
    let vnet = VnetReport {
        state: VnetState::Installed { device: "i3t0".into(), mtu: 1280, names: NameService::NoResolver },
        firewall: Default::default(),
        sent_packets: 0,
        sent_bytes: 0,
        received_packets: 0,
        received_bytes: 0,
        dropped: Default::default(),
    };
    let tries = |entries: &[(i3t_proto::NodeId, TryOutcome)]| {
        let relays = entries.iter().map(|&(relay, outcome)| RelayTry { relay, outcome, age_secs: 0, seen_as: None }).collect();
        ToController::Report(Box::new(Report { relays, vnet: Some(Box::new(vnet.clone())), ..Report::default() }))
    };
    // y 经 UDP 连得上 r（r 有 UDP），经 TCP 才连得上 s；s 连 r 也只经 TCP。
    y.send(&lab.controller, tries(&[(r.id, TryOutcome::Udp), (s.id, TryOutcome::Tcp)]));
    s.send(&lab.controller, tries(&[(r.id, TryOutcome::Tcp)]));
    lab.settle(&mut [&mut r, &mut s, &mut y]);
    let flag = |lab: &Lab, node| lab.controller.node(network.id, node).unwrap().node.no_udp;
    assert!(!flag(&lab, s.id), "证据要成立一阵才算数");
    assert!(!y.netmap().peer(s.id).unwrap().no_udp);

    std::thread::sleep(settle);
    lab.settle(&mut [&mut r, &mut s, &mut y]);
    assert!(flag(&lab, s.id), "只经 TCP 连上一个别人经 UDP 连得上的 relay，又没有一个经 UDP：认定 s 用不了 UDP");
    assert!(!flag(&lab, y.id) && !flag(&lab, r.id), "y 经 UDP 连上了 r；r 只报过它自己，没有证据");
    assert!(y.netmap().peer(s.id).unwrap().no_udp && r.netmap().peer(s.id).unwrap().no_udp, "s 的对端都知道");
    assert!(!s.netmap().peer(y.id).unwrap().no_udp);

    // controller 重启：存储里的证据还成立，马上就算数，对端的 netmap 不用先改掉再改回来。
    let version = y.netmap().version;
    drop(lab);
    let mut lab = Lab::around(open());
    assert!(flag(&lab, s.id), "重启之后不重新等");
    let mut y = lab.connect_as(y.key, &Hello { protocol: PROTOCOL_REVISION, ..super::super::testing::modern_hello("0.1.19") }).unwrap();
    assert_eq!(y.netmap().version, version, "netmap 没变");
    let mut s = lab.connect_as(s.key, &relay_hello).unwrap();

    // s 又经 UDP 连上了 r：马上不算，对端随之知道。
    s.send(&lab.controller, tries(&[(r.id, TryOutcome::Udp)]));
    lab.settle(&mut [&mut s, &mut y]);
    assert!(!flag(&lab, s.id));
    assert!(!y.netmap().peer(s.id).unwrap().no_udp);
}
