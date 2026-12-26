//! 分流表随 netmap 下发，不能给节点增加访问关系或公司出口授权。

use i3t_model::admin::{CreateEnrollToken, Direction, NetworkId, SplitPreviewInput, SplitReason, SplitResult, SplitRouteTable, SplitVia};
use i3t_model::control::{Declared, Hello, ToController, ToNode};
use i3t_model::netmap::ExitRole;
use i3t_model::split::{SplitAction, SplitDecision, SplitMatch, SplitRoutes, SplitRule};
use i3t_proto::NodeId;

use super::super::testing::{CAN_DO_ALL, Lab, modern_hello};
use super::{add_rule, drop_default_rule, rename};

fn preview(lab: &Lab, network: NetworkId, node: NodeId, via: SplitVia, target: &str) -> SplitDecision {
    let input = SplitPreviewInput { node, via, target: target.into(), application: None };
    lab.controller.preview_split_routes(network, &input).unwrap().decision
}

fn edit(lab: &Lab, network: NetworkId, routes: &SplitRoutes) -> SplitRouteTable {
    SplitRouteTable { rules: routes.rules.clone(), ..lab.controller.split_routes(network).unwrap() }
}

fn blocked(revision: u64, rule: u32, node: NodeId, reason: SplitReason) -> SplitDecision {
    SplitDecision { revision, rule: Some(rule), result: SplitResult::Block, gateway: Some(node), reason: Some(reason) }
}

fn direct() -> SplitRule {
    SplitRule { matcher: SplitMatch::Default, action: SplitAction::Direct }
}

#[test]
fn concurrent_edits_of_the_same_revision_only_commit_once() {
    let lab = Lab::new();
    let network = lab.network("office").id;
    let start = std::sync::Barrier::new(2);
    let edit = |action| {
        let mut table = lab.controller.split_routes(network).unwrap();
        table.rules.push(SplitRule { matcher: SplitMatch::Default, action });
        start.wait();
        lab.controller.set_split_routes(network, table)
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| edit(SplitAction::Direct));
        let b = edit(SplitAction::Block);
        (a.join().unwrap(), b)
    });
    let (saved, conflict) = match (a, b) {
        (Ok(saved), Err(conflict)) | (Err(conflict), Ok(saved)) => (saved, conflict),
        other => panic!("同一版本只能提交一次，实际为 {other:?}"),
    };
    assert_eq!(conflict.field(), Some("revision"));
    assert_eq!(saved.revision, 1);
    assert_eq!(lab.controller.split_routes(network).unwrap(), saved);
}

#[test]
fn after_restore_an_old_draft_cannot_overwrite_another_table_at_the_same_revision() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let source = lab.join_offline(network, &[], CAN_DO_ALL);
    let initial = lab.controller.split_routes(network).unwrap();
    super::netmaps::backup(&lab);
    let old = lab.controller.set_split_routes(network, SplitRouteTable { rules: vec![direct()], ..initial.clone() }).unwrap();
    let query = SplitPreviewInput { node: source, via: SplitVia::Proxy, target: "example.org".into(), application: None };
    let old_preview = lab.controller.preview_split_routes(network, &query).unwrap();
    assert_eq!(old_preview.etag, old.etag);
    assert_eq!(old_preview.decision.result, SplitResult::Direct);

    super::netmaps::restore(&lab);
    assert_eq!(lab.controller.split_routes(network).unwrap(), initial);
    let block = SplitRule { matcher: SplitMatch::Default, action: SplitAction::Block };
    let current = lab.controller.set_split_routes(network, SplitRouteTable { rules: vec![block], ..initial }).unwrap();
    let preview = lab.controller.preview_split_routes(network, &query).unwrap();
    assert_eq!(old.revision, current.revision);
    assert_ne!(old.etag, current.etag);
    assert_eq!(preview.etag, current.etag);
    assert_eq!(preview.decision.result, SplitResult::Block);
    // 旧草稿、清空、甚至内容碰巧相同的重复提交都必须先核对版本标识。
    for rules in [old.rules.clone(), Vec::new(), current.rules.clone()] {
        let stale = SplitRouteTable { rules, ..old.clone() };
        assert_eq!(lab.controller.set_split_routes(network, stale).unwrap_err().field(), Some("revision"));
    }
    assert_eq!(lab.controller.split_routes(network).unwrap(), current);
}

#[test]
fn two_vnet_gateways_are_selected_without_changing_the_grants() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let mut client = lab.join_as(network, &modern_hello("0.2.6"));
    let hello = Hello { declared: Declared { internet_gateway: true, ..CAN_DO_ALL }, ..modern_hello("0.2.6") };
    let mut a = lab.join_as(network, &hello);
    let mut b = lab.join_as(network, &hello);
    for node in [a.id, b.id] {
        let role = ExitRole { internet_groups: vec![lab.group(network, "all")], ..ExitRole::default() };
        lab.controller.enable_exit(network, node, role).unwrap();
    }
    lab.settle(&mut [&mut client, &mut a, &mut b]);
    let grants = client.netmap().internet.clone();
    let source = client.id;
    let lookup = |target| preview(&lab, network, source, SplitVia::Vnet, target);
    assert_eq!(lookup("10.20.0.1").result, SplitResult::Legacy);
    let initial = serde_json::to_value(client.netmap()).unwrap();
    assert!(initial.get("split_routes").is_none() && initial.get("split_routes_revision").is_none());
    let local = |map: &i3t_model::Netmap, via, target: &str| {
        map.split_decision(via, &target.parse().unwrap(), None, true, |id| !map.exit_offline(id))
    };

    let subnet = |cidr: &str, node| SplitRule { matcher: SplitMatch::Cidr(cidr.parse().unwrap()), action: SplitAction::Gateway(node) };
    let mut routes = SplitRoutes { rules: vec![subnet("10.20.0.0/16", a.id), subnet("10.1.0.0/16", b.id), direct()] };
    lab.controller.set_split_routes(network, edit(&lab, network, &routes)).unwrap();
    lab.settle(&mut [&mut client, &mut a, &mut b]);
    assert_eq!(client.netmap().split_routes_revision, 1);
    assert_eq!(client.netmap().split_routes, routes);
    assert_eq!(client.netmap().internet, grants);
    let frame = ToNode::Snapshot(Box::new(client.netmap().clone()));
    let encoded = serde_json::to_vec(&frame).unwrap();
    assert_eq!(serde_json::from_slice::<ToNode>(&encoded).unwrap(), frame);
    for (target, rule, node) in [("10.20.0.1", 1, a.id), ("10.1.0.1", 2, b.id)] {
        assert_eq!(
            lookup(target),
            SplitDecision { revision: 1, rule: Some(rule), result: SplitResult::Gateway, gateway: Some(node), reason: None }
        );
        assert_eq!(local(client.netmap(), SplitVia::Vnet, target), lookup(target));
    }
    assert_eq!(lookup("8.8.8.8").result, SplitResult::Direct);
    assert_eq!(lookup("10.66.0.200").result, SplitResult::Mesh);
    assert_eq!(lookup("unknown.office.i3t").result, SplitResult::Mesh);
    assert_eq!(preview(&lab, network, source, SplitVia::Proxy, "10.20.0.1"), blocked(1, 1, a.id, SplitReason::Unauthorized));
    assert_eq!(local(client.netmap(), SplitVia::Proxy, "10.20.0.1"), blocked(1, 1, a.id, SplitReason::Unauthorized));

    a.send(&lab.controller, ToController::Report(Box::default()));
    lab.settle(&mut [&mut client, &mut a, &mut b]);
    assert_eq!(lookup("10.20.0.1"), blocked(1, 1, a.id, SplitReason::NoVnet));
    assert_eq!(local(client.netmap(), SplitVia::Vnet, "10.20.0.1"), lookup("10.20.0.1"));
    let version = client.netmap().version;
    lab.controller.set_split_routes(network, edit(&lab, network, &routes)).unwrap();
    lab.settle(&mut [&mut client, &mut a, &mut b]);
    assert_eq!(client.netmap().version, version);
    routes.rules[0].action = SplitAction::Block;
    lab.controller.set_split_routes(network, edit(&lab, network, &routes)).unwrap();
    lab.settle(&mut [&mut client, &mut a, &mut b]);
    assert!(client.netmap().version > version);
    assert_eq!(client.netmap().split_routes_revision, 2);
    assert_eq!(client.netmap().split_routes, routes);
    assert_eq!(client.netmap().internet, grants);
    assert_eq!(lookup("10.20.0.1").result, SplitResult::Block);

    lab.controller.disconnect(b.session);
    lab.settle(&mut [&mut client, &mut a]);
    assert_eq!(lookup("10.1.0.1"), blocked(2, 2, b.id, SplitReason::Offline));
    assert_eq!(local(client.netmap(), SplitVia::Vnet, "10.1.0.1"), lookup("10.1.0.1"));
    assert_eq!(client.netmap().split_routes, routes, "网关离线也不能丢掉这一行");
    assert!(client.netmap().exit_offline(b.id));
    lab.controller.set_split_routes(network, edit(&lab, network, &SplitRoutes::default())).unwrap();
    lab.settle(&mut [&mut client, &mut a]);
    assert!(client.netmap().split_routes.is_empty());
    assert_eq!(client.netmap().split_routes_revision, 3);
    assert_eq!(lookup("10.1.0.1").revision, 3);
    assert!(serde_json::to_value(client.netmap()).unwrap().get("split_routes").is_none());
    assert_eq!(lookup("10.1.0.1").result, SplitResult::Legacy);
}

#[test]
fn a_proxy_route_tracks_outbound_access_and_never_creates_a_peer() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let mut client = lab.join(network, &["users"]);
    let mut gateway = lab.join_with(network, &["servers"], CAN_DO_ALL);
    let node = gateway.id;
    lab.controller.enable_exit(network, node, ExitRole::default()).unwrap();
    let routes = |action| SplitRoutes { rules: vec![SplitRule { matcher: SplitMatch::Domain("*.corp.example".into()), action }, direct()] };
    let configured = routes(SplitAction::Gateway(node));
    let saved = lab.controller.set_split_routes(network, edit(&lab, network, &configured)).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    let other = lab.network("other").id;
    assert!(lab.join(other, &[]).netmap().split_routes.is_empty());
    assert!(client.netmap().peers.is_empty());
    assert_eq!(client.netmap().split_routes, routes(SplitAction::Block));
    assert_eq!(preview(&lab, network, client.id, SplitVia::Proxy, "db.corp.example"), blocked(1, 1, node, SplitReason::Unauthorized));

    let rule = add_rule(&lab, network, "users", "servers", Direction::OneWay);
    lab.settle(&mut [&mut client, &mut gateway]);
    assert_eq!(client.netmap().split_routes, configured);
    assert_eq!(preview(&lab, network, client.id, SplitVia::Proxy, "db.corp.example").result, SplitResult::Gateway);
    let domain = "DB.CORP.EXAMPLE.".parse().unwrap();
    for via in [SplitVia::Proxy, SplitVia::Vnet] {
        let local = client.netmap().split_decision(via, &domain, None, false, |_| true);
        assert_eq!(local, preview(&lab, network, client.id, via, "db.corp.example"));
    }
    let unreachable = client.netmap().split_decision(SplitVia::Proxy, &domain, None, false, |_| false);
    assert_eq!(unreachable, blocked(1, 1, node, SplitReason::Offline), "本机也可以报告网关不可达，不继续匹配直连");
    assert_eq!(preview(&lab, network, client.id, SplitVia::Vnet, "db.corp.example"), blocked(1, 1, node, SplitReason::Unauthorized));
    assert_eq!(preview(&lab, network, node, SplitVia::Proxy, "db.corp.example"), blocked(1, 1, node, SplitReason::Unavailable));
    let reverse = add_rule(&lab, network, "servers", "users", Direction::OneWay);
    lab.controller.delete_rule(network, rule).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(client.netmap().peer(node).unwrap().inbound, "仅允许网关访问本机");
    assert_eq!(client.netmap().split_routes, routes(SplitAction::Block));
    lab.controller.delete_rule(network, reverse).unwrap();
    lab.settle(&mut [&mut client, &mut gateway]);
    assert!(client.netmap().peers.is_empty());
    assert_eq!(lab.controller.split_routes(network).unwrap(), saved);
}

#[test]
fn a_successor_takes_over_references_but_needs_its_own_exit_role() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    let mut client = lab.join(network, &[]);
    let old = lab.join_offline(network, &[], CAN_DO_ALL);
    let mut new = lab.join_with(network, &[], CAN_DO_ALL);
    let table = |action| SplitRoutes { rules: vec![SplitRule { matcher: SplitMatch::Application("browser".into()), action }, direct()] };
    lab.controller.enable_exit(network, old, ExitRole::default()).unwrap();
    let saved = lab.controller.set_split_routes(network, edit(&lab, network, &table(SplitAction::Gateway(old)))).unwrap();
    lab.controller.succeed(network, new.id, old).unwrap();
    lab.settle(&mut [&mut client, &mut new]);
    let configured = table(SplitAction::Gateway(new.id));
    assert_eq!(client.netmap().split_routes_revision, 2);
    let input =
        SplitPreviewInput { node: client.id, via: SplitVia::Proxy, target: "example.org".into(), application: Some("browser".into()) };
    let lookup = || lab.controller.preview_split_routes(network, &input).unwrap().decision;
    let inherited = lab.controller.split_routes(network).unwrap();
    assert_ne!(inherited.etag, saved.etag);
    assert_eq!(inherited.revision, 2);
    assert_eq!(inherited.rules, configured.rules);
    assert_eq!(client.netmap().split_routes, table(SplitAction::Block));
    assert_eq!(lookup(), blocked(2, 1, new.id, SplitReason::Unavailable));
    lab.controller.enable_exit(network, new.id, ExitRole::default()).unwrap();
    lab.settle(&mut [&mut client, &mut new]);
    assert_eq!(client.netmap().split_routes, configured);
    assert_eq!(lookup().result, SplitResult::Gateway);
    lab.controller.disable_exit(network, new.id).unwrap();
    lab.settle(&mut [&mut client, &mut new]);
    assert_eq!(client.netmap().split_routes, table(SplitAction::Block));
    assert_eq!(lookup(), blocked(2, 1, new.id, SplitReason::Unavailable));
    lab.controller.delete_node(network, new.id).unwrap();
    lab.settle(&mut [&mut client]);
    assert_eq!(lab.controller.split_routes(network).unwrap(), inherited);
    assert_eq!(client.netmap().split_routes, table(SplitAction::Block));
    assert_eq!(lookup(), blocked(2, 1, new.id, SplitReason::Unavailable));
}

#[test]
fn token_successor_refreshes_clients_with_no_access_to_the_new_node() {
    let mut lab = Lab::new();
    let network = lab.network("office").id;
    drop_default_rule(&lab, network);
    let mut client = lab.join_as(network, &modern_hello("0.2.6"));
    let hello = Hello { declared: Declared { internet_gateway: true, ..CAN_DO_ALL }, ..modern_hello("0.2.6") };
    let mut old = lab.join_as(network, &hello);
    let role = ExitRole { internet_groups: vec![lab.group(network, "all")], ..ExitRole::default() };
    lab.controller.enable_exit(network, old.id, role).unwrap();
    let table = |action| SplitRoutes { rules: vec![SplitRule { matcher: SplitMatch::Default, action }] };
    let saved = lab.controller.set_split_routes(network, edit(&lab, network, &table(SplitAction::Gateway(old.id)))).unwrap();
    lab.settle(&mut [&mut client, &mut old]);
    assert_eq!(client.netmap().split_routes, table(SplitAction::Gateway(old.id)));
    lab.controller.disconnect(old.session);
    // 先等离线通知下发完，确保本次刷新由继任触发。
    lab.settle(&mut [&mut client]);
    assert!(client.netmap().exit_offline(old.id));
    let request = CreateEnrollToken { successor_of: Some(old.id), ..CreateEnrollToken::default() };
    let secret = lab.secret(network, &request);
    let key = lab.fresh_key();
    let mut new = lab.enroll_as(key, &secret, &hello).unwrap();
    lab.settle(&mut [&mut client, &mut new]);
    let inherited = lab.controller.split_routes(network).unwrap();
    assert_ne!(inherited.etag, saved.etag);
    assert_eq!(inherited.revision, 2);
    assert_eq!(inherited.rules, table(SplitAction::Gateway(new.id)).rules);
    assert_eq!(preview(&lab, network, client.id, SplitVia::Vnet, "10.1.0.1"), blocked(2, 1, new.id, SplitReason::Unavailable));
    assert_eq!(client.netmap().split_routes, table(SplitAction::Block));
    assert_eq!(client.netmap().split_routes_revision, 2);
    assert!(client.netmap().internet.gateways.is_empty());
    assert_eq!(lab.controller.set_split_routes(network, saved).unwrap_err().field(), Some("revision"));
}

#[test]
fn preview_and_node_use_the_same_mesh_scope_for_each_ingress() {
    use SplitResult::{Direct, Legacy, Mesh};
    use SplitVia::{Proxy, Vnet};
    let mut lab = Lab::new();
    let network = lab.network("home").id;
    drop_default_rule(&lab, network);
    let mut client = lab.join(network, &["users"]);
    let mut nas = lab.join(network, &["servers"]);
    let mut hidden = lab.join(network, &[]);
    rename(&lab, network, client.id, "1-2");
    rename(&lab, network, nas.id, "nas");
    rename(&lab, network, hidden.id, "hidden");
    add_rule(&lab, network, "users", "servers", Direction::OneWay);
    lab.settle(&mut [&mut client, &mut nas, &mut hidden]);

    let check = |map: &i3t_model::Netmap, via, target: &str, expected| {
        let answer = preview(&lab, network, map.me.id, via, target);
        assert_eq!(answer.result, expected, "{via:?} {target}");
        let local = map.split_decision(via, &target.parse().unwrap(), None, true, |_| panic!("不需要网关"));
        assert_eq!(answer, local, "{via:?} {target}");
    };
    for via in [Vnet, Proxy] {
        for target in ["nas", "1-2", "hidden"] {
            check(client.netmap(), via, target, Legacy);
        }
        check(client.netmap(), via, "nas.home.i3t", Mesh);
    }
    check(client.netmap(), Vnet, "home.i3t", Mesh);
    check(client.netmap(), Proxy, "home.i3t", Legacy);
    lab.controller
        .set_split_routes(network, SplitRouteTable { rules: vec![direct()], ..lab.controller.split_routes(network).unwrap() })
        .unwrap();
    lab.settle(&mut [&mut client, &mut nas, &mut hidden]);
    check(client.netmap(), Vnet, "HOME.I3T.", Mesh);
    check(client.netmap(), Proxy, "HOME.I3T.", Direct);
    for via in [Vnet, Proxy] {
        for target in ["1-2.home.i3t", "NAS.HOME.I3T.", "hidden.home.i3t", "unknown.home.i3t", "::ffff:10.66.0.99"] {
            check(client.netmap(), via, target, Mesh);
        }
        for target in ["NAS.", "1-2", "hidden", "nas.other.i3t"] {
            check(client.netmap(), via, target, Direct);
        }
    }
}

#[test]
fn wildcard_must_leave_room_for_at_least_one_subdomain_label() {
    let mut lab = Lab::new();
    let network = lab.network("home").id;
    let client = lab.join(network, &[]);
    let suffix = |last| ["a".repeat(63), "b".repeat(63), "c".repeat(63), "d".repeat(last)].join(".");
    let table = |last| SplitRouteTable {
        rules: vec![SplitRule { matcher: SplitMatch::Domain(format!("*.{}.", suffix(last))), action: SplitAction::Block }, direct()],
        ..lab.controller.split_routes(network).unwrap()
    };
    assert_eq!(lab.controller.set_split_routes(network, table(60)).unwrap_err().field(), Some("rules[0]"));
    let saved = lab.controller.set_split_routes(network, table(59)).unwrap();
    assert_eq!(saved.revision, 1);
    let target = format!("x.{}", suffix(59));
    assert_eq!(target.len(), i3t_proto::flow::MAX_DOMAIN_LEN);
    assert_eq!(preview(&lab, network, client.id, SplitVia::Proxy, &target).rule, Some(1));

    // 代理要把原文放进 Host，DNS 查询则没有展示用的尾点。
    let absolute = format!("{target}.");
    assert!(absolute.parse::<i3t_proto::flow::Host>().is_err());
    assert_eq!(preview(&lab, network, client.id, SplitVia::Vnet, &absolute).rule, Some(1));
    let input = SplitPreviewInput { node: client.id, via: SplitVia::Proxy, target: absolute, application: None };
    assert_eq!(lab.controller.preview_split_routes(network, &input).unwrap_err().field(), Some("target"));
}
