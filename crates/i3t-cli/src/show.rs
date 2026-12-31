//! 节点的状态打印成给人看的样子：`i3t status`（本机的配置，和正在运行的节点现在的情况）、`i3t routes` 与 `i3t ping`。

use std::path::Path;
use std::time::Duration;

use i3t_lang::table::{Fields, Table};
use i3t_lang::{Lang, NONE, optional};
use i3t_model::control::{BindCause, LaneReport, Route, VnetReport, VnetState};
use i3t_model::local::live::{LocalBgp, Origin, TraceAs};
use i3t_model::local::{
    DEFAULT_LANE_POOL, Identity, Link, ListenerState, LiveListener, LiveStatus, PingOutcome, PingReport, RelayName, Settings,
};
use i3t_model::netmap::ExitMode;
use i3t_model::update::UpdateStatus;
use i3t_proto::NodeId;

use crate::texts::Ui;

fn context() -> (&'static Ui, Lang) {
    let lang = i3t_lang::current();
    (&crate::texts::texts_in(lang).ui, lang)
}

/// 本机的配置和加入的网络：节点没有在运行时也有。都是问 Core 问来的；配置读不出来时没有 `settings`。
pub fn local(state_dir: &Path, identity: &Identity, settings: Option<&Settings>) {
    let (t, lang) = context();
    let mut fields = Fields::new(0);
    fields.add(t.state_dir, state_dir.display().to_string());
    if let Some(settings) = settings {
        fields.add(t.port, settings.port.to_string());
        if let Some(id) = settings.exit_node {
            fields.add("exit-node", id.to_string());
            fields.add("exit-mode", settings.exit_mode.clone());
            fields.add("exit-allow-lan", if settings.exit_mode == "subnets" || settings.exit_allow_lan { "on" } else { "off" }.to_owned());
            fields.add("exit-authorization", settings.exit_authorization.clone());
        }
        if !settings.exit_phase.is_empty() && settings.exit_phase != "off" {
            fields.add("exit-phase", settings.exit_phase.clone());
            if !settings.exit_subnets.is_empty() {
                fields.add("exit-subnets", settings.exit_subnets.join(", "));
            }
            if !settings.exit_domains.is_empty() {
                fields.add("exit-domains", settings.exit_domains.join(", "));
            }
        }
        if let Some(error) = &settings.exit_error {
            fields.add("exit-error", error.clone());
        }
        if settings.exit_guard.is_some() || !matches!(settings.exit_phase.as_str(), "" | "off") {
            let guard = match settings.exit_guard {
                Some(true) => "on",
                Some(false) => "incomplete",
                None => "unknown",
            };
            fields.add("exit-guard", guard.to_owned());
        }
        if settings.exit_node.is_some() {
            fields.add("exit-route", if settings.exit_routed { "on" } else { "pending" }.to_owned());
        }
        if let Some(ip) = settings.exit_dns {
            fields.add("exit-dns", ip.to_string());
        }
        if !settings.exit_candidates.is_empty() {
            let listed = |id: &u32| if settings.exit_offline.contains(id) { format!("{id} (offline)") } else { id.to_string() };
            fields.add("exit-nodes", settings.exit_candidates.iter().map(listed).collect::<Vec<_>>().join(", "));
        }
        for (key, value) in exit_control(settings) {
            fields.add(key, value);
        }
        if let Some(name) = &settings.gateway_interface {
            fields.add("gateway", name.clone());
        }
        if !matches!(settings.gateway_phase.as_str(), "" | "off") {
            fields.add("gateway-phase", settings.gateway_phase.clone());
            fields.add("gateway-wan", if settings.gateway_wan { "ready" } else { "pending" }.to_owned());
            fields.add("gateway-subnets", settings.gateway_subnets.join(", "));
        }
        let declared = [(settings.can_exit, t.exit), (settings.can_relay, t.relay)];
        fields.add(t.declared, lang.list(declared.into_iter().filter_map(|(on, name)| on.then_some(name))));
        if let Some(address) = settings.relay_address {
            fields.add(t.relay_address, address.to_string());
        }
        // 和别的调优项一样，没改过的不列。
        if let Some(pool) = settings.lane_pool.filter(|&pool| pool != DEFAULT_LANE_POOL) {
            fields.add(t.lane_pool, pool.to_string());
        }
    }
    if let Some(controller) = &identity.controller {
        fields.add("controller", controller.clone());
    }
    if let Some(network) = &identity.network {
        let cidr = identity.network_cidr.map(|cidr| cidr.to_string());
        fields.add(t.network, cidr.map_or_else(|| network.clone(), |cidr| lang.paren(network, &cidr)));
        fields.add(t.node, identity.node.clone().unwrap_or_default());
        fields.add(t.virtual_ip, optional(identity.virtual_ip));
        if let Some(netmap) = identity.netmap {
            fields.add("netmap", (t.netmap)(netmap.version, netmap.peers, netmap.relays));
        }
    }
    fields.print();
}

/// 经老的状态接口问到的节点：没有本机配置可看，只有它报的那几项。
pub fn from_old_node(state_dir: &Path, live: &LiveStatus) {
    let (t, _) = context();
    println!("{}", crate::texts::texts().core.via_old_interface);
    let mut fields = Fields::new(0);
    fields.add(t.state_dir, state_dir.display().to_string());
    if let Some(controller) = &live.controller {
        fields.add("controller", controller.clone());
    }
    fields.add(t.network, live.network.clone());
    fields.add(t.node, live.name.clone());
    fields.add(t.virtual_ip, optional(live.virtual_ip));
    fields.print();
}

pub fn status(live: &LiveStatus) {
    let (t, lang) = context();
    println!("\n{}", (t.running)(&live.version, &lang.duration(live.uptime_secs)));
    let link = match live.link {
        Link::Static => t.link_static,
        Link::Online => t.link_online,
        Link::Offline => t.link_offline,
        Link::Revoked => t.link_revoked,
        Link::Rejected => t.link_rejected,
        Link::Unknown => t.unknown,
    };
    let mut fields = Fields::new(0);
    fields.add("controller", link.to_owned());
    fields.add("netmap", (t.netmap_version)(live.netmap_version));
    fields.add(t.flows, live.flows.to_string());
    fields.add(t.endpoints, lang.list(&live.endpoints));
    if live.mapping_varies == Some(true) {
        fields.add(t.nat, t.mapping_varies.to_owned());
    }
    let attached =
        live.attached.iter().map(|attachment| format!("{} {} ms", relay_name(&live.relays, attachment.relay), attachment.rtt_ms));
    fields.add(t.attached, lang.list(attached));
    if let Some(relay) = &live.relay {
        fields.add(t.relay, (t.relay_counts)(relay.sessions, relay.forwarded_packets, &lang.bytes(relay.forwarded_bytes), relay.dropped));
    }
    fields.add(t.update, update(live));
    if live.update.draining {
        fields.add(t.state, t.draining.to_owned());
    }
    if let Some(quota) = live.exit.as_ref().and_then(|exit| exit.quota) {
        fields.add(t.quota, format!("{} / {}", lang.bytes(quota.used_bytes), lang.bytes(quota.limit_bytes)));
    }
    if let Some(performance) = &live.performance {
        let mut summary = (t.profile_running)(performance.profile.spelling(), performance.threads);
        if performance.restart_pending {
            summary = lang.paren(&summary, t.restart_pending);
        }
        fields.add(t.profile, summary);
    }
    if let Some(vnet) = &live.vnet {
        fields.add(t.vnet, vnet_line(vnet));
    }
    fields.print();

    println!("\n{}", t.listeners);
    let mut table = Table::new(&t.listeners_header).indented(2);
    for listener in &live.listeners {
        let traffic = format!("↑ {}  ↓ {}", lang.bytes(listener.bytes_up), lang.bytes(listener.bytes_down));
        table.row(vec![listener.name.clone(), listener.bind.to_string(), listener.active.to_string(), traffic, listen_state(listener)]);
    }
    print_table(&table);

    if let Some(lanes) = &live.lanes {
        print_lanes(live, lanes);
    }

    println!("\n{}", t.routes);
    print_table(&route_table(live));
}

/// 虚拟网卡的状态，一行：状态本身，装着时加上防火墙规则和收发的计数。
#[must_use]
pub fn vnet_line(report: &VnetReport) -> String {
    let (t, lang) = context();
    let codes = lang.codes();
    let state = (codes.vnet_state)(&report.state);
    match report.state {
        VnetState::Installed { .. } => {
            let traffic = format!("↑ {}  ↓ {}", lang.bytes(report.sent_bytes), lang.bytes(report.received_bytes));
            let counts = (t.vnet_traffic)(report.sent_packets, report.received_packets, &traffic, report.dropped.total());
            lang.list([state, (codes.firewall)(&report.firewall), counts])
        }
        VnetState::Off | VnetState::Failed { .. } | VnetState::Unsupported | VnetState::Unknown => state,
    }
}

fn print_table(table: &Table) {
    let (t, _) = context();
    if table.is_empty() { println!("  {}", t.none) } else { table.print() }
}

/// 一个监听的状态，一短句。节点报了原因的代码时按代码写，否则用系统的原话。
fn listen_state(listener: &LiveListener) -> String {
    let (t, lang) = context();
    let codes = lang.codes();
    let detail = || listener.detail.clone().unwrap_or_default();
    match listener.state {
        ListenerState::Listening => listener.local.map_or_else(|| t.listening.to_owned(), |local| (t.listening_on)(&local.to_string())),
        ListenerState::Virtual => t.on_virtual_ip.to_owned(),
        ListenerState::PortInUse => (codes.bind_cause)(BindCause::AddressInUse).to_owned(),
        ListenerState::Failed | ListenerState::Unsupported => {
            listener.cause.map_or_else(|| lang.labelled(t.not_bound, &detail()), |cause| (codes.bind_cause)(cause).to_owned())
        }
        ListenerState::Unknown => t.unknown.to_owned(),
    }
}

/// ice3proxy：每个打开了它的对端一行。
fn print_lanes(live: &LiveStatus, lanes: &LaneReport) {
    let (t, lang) = context();
    println!("\n{}", t.lanes);
    let name =
        |peer: u32| live.routes.iter().find(|route| route.peer == peer).map_or_else(|| format!("#{peer}"), |route| route.name.clone());
    let mut table = Table::new(&t.lanes_header).indented(2);
    for peer in &lanes.peers {
        let counts = &peer.counts;
        table.row(vec![
            name(peer.peer.get()),
            if peer.dials { t.dial } else { t.accept }.to_owned(),
            if peer.control { t.up } else { t.down }.to_owned(),
            format!("{}/{}/{}", peer.idle, peer.ready, peer.parked_at_peer),
            counts.in_use.to_string(),
            format!("{} ({})", counts.claims, counts.claims_waited),
            counts.fallbacks.to_string(),
            counts.dial_failures.to_string(),
            lang.bytes(counts.sealed_bytes + counts.passthrough_bytes + counts.spliced_bytes),
        ]);
    }
    print_table(&table);
    let failures = &lanes.handshake_failures;
    let failed = failures.deadline + failures.unknown_key + failures.tls + failures.protocol + failures.busy;
    if failed > 0 {
        println!(
            "  {}",
            (t.handshake_failures)(failed, failures.deadline, failures.unknown_key, failures.tls, failures.protocol, failures.busy)
        );
    }
}

pub fn routes(live: &LiveStatus) {
    let (t, _) = context();
    if live.routes.is_empty() {
        println!("{}", t.no_peers);
        return;
    }
    print_table(&route_table(live));
}

/// `i3t ping` 的结果。量到了至少一个往返时返回 `true`。
pub fn ping(asked: &str, report: &PingReport) -> bool {
    let (t, lang) = context();
    let name = report.peer.as_ref().map_or_else(|| asked.to_owned(), |peer| peer.name.clone());
    let failure = match report.outcome {
        PingOutcome::Done => None,
        PingOutcome::UnknownNode => Some((t.ping_unknown_node)(asked)),
        PingOutcome::Myself => Some(t.ping_myself.to_owned()),
        PingOutcome::NotAllowed => Some((t.ping_not_allowed)(&name)),
        PingOutcome::Refused => Some((t.ping_refused)(&name)),
        PingOutcome::Unreachable => Some((t.ping_unreachable)(&name)),
        PingOutcome::ConnectTimeout => Some((t.ping_connect_timeout)(&name)),
        PingOutcome::Unsupported => Some((t.ping_unsupported)(&name)),
        PingOutcome::Busy => Some(t.ping_busy.to_owned()),
        PingOutcome::Unknown => Some((t.ping_unknown)(&name)),
    };
    if let Some(failure) = failure {
        eprintln!("{failure}");
        return false;
    }
    let peer = report.peer.as_ref().map_or_else(|| name.clone(), |peer| lang.paren(&peer.name, &peer.virtual_ip.to_string()));
    println!("{peer}  {}", ping_route(report));
    let (Some(min), Some(max)) = (report.rtts_us.iter().min(), report.rtts_us.iter().max()) else {
        println!("{}", (t.ping_all_lost)(report.sent));
        return false;
    };
    let avg = report.rtts_us.iter().sum::<u64>() / u64::try_from(report.rtts_us.len()).unwrap_or(1).max(1);
    let ms = |micros: u64| format!("{:.1} ms", Duration::from_micros(micros).as_secs_f64() * 1000.0);
    println!("{}", (t.ping_summary)(report.sent, report.received, &ms(*min), &ms(avg), &ms(*max)));
    true
}

/// 展示 `i3t ping` 测量期间使用的路径。仅当起止路径不同时显示"开始 → 结束"；若中途切换后又切回原路径，则按未变化展示。
/// 中继与 `i3t routes` 一致显示名称；旧版本节点未提供名称时回退显示编号。
fn ping_route(report: &PingReport) -> String {
    let (t, lang) = context();
    let codes = lang.codes();
    let names = |id: NodeId| relay_name(&report.relays, id);
    let route = |route: &Route| (codes.route)(route, &names);
    match (report.route_start.as_ref(), report.route_end.as_ref()) {
        (Some(start), Some(end)) if start != end => (t.ping_route_changed)(&route(start), &route(end)),
        (Some(known), _) | (None, Some(known)) => route(known),
        (None, None) => t.unknown.to_owned(),
    }
}

/// 一个 relay 写成名字。名字是节点给的（应答里的 `relays`，节点按 netmap 找：relay 列表、对端、它自己），
/// `i3t status` 的挂靠、`i3t routes` 和 `i3t ping` 都用这一个；节点没有给的写 `#编号`。
fn relay_name(relays: &[RelayName], id: NodeId) -> String {
    relays.iter().find(|relay| relay.id == id.get()).map_or_else(|| format!("#{id}"), |relay| relay.name.clone())
}

fn as_path(path: &[u32]) -> String {
    if path.is_empty() {
        return "AS_PATH []".to_owned();
    }
    format!("AS_PATH {}", path.iter().map(u32::to_string).collect::<Vec<_>>().join(" "))
}

fn next_hop_bgp(origin: &Origin) -> String {
    let source = if origin.from_bgp_tools { " [bgp.tools]" } else { "" };
    let label = format!("{} AS{}{source}", origin.prefix, origin.asn);
    if origin.as_path.is_empty() {
        return label;
    }
    format!("{label} ({})", as_path(&origin.as_path))
}

fn trace_as(trace: &TraceAs, source_shown: bool, lang: Lang) -> String {
    let t = &crate::texts::texts_in(lang).ui;
    let hops = trace.hops.iter().map(|asn| asn.map_or_else(|| "?".to_owned(), |n| format!("AS{n}"))).collect::<Vec<_>>().join(" → ");
    let status = if !trace.reached {
        t.trace_unreached
    } else if hops.is_empty() || trace.hops.contains(&None) {
        t.trace_incomplete
    } else {
        t.trace_reached
    };
    let source = if trace.from_bgp_tools && !source_shown { " [bgp.tools]" } else { "" };
    let path = if hops.is_empty() { "?" } else { &hops };
    lang.paren(&format!("{path}{source}"), &status(&lang.ago(trace.age_secs)))
}

fn local_bgp(route: &LocalBgp, lang: Lang) -> String {
    lang.paren(&format!("{} {}", route.prefix, as_path(&route.as_path)), &lang.ago(route.age_secs))
}

fn route_table(live: &LiveStatus) -> Table {
    let (t, lang) = context();
    let codes = lang.codes();
    let name = |id: NodeId| relay_name(&live.relays, id);
    let show_origin = live.routes.iter().any(|entry| entry.origin.is_some());
    let show_trace = live.routes.iter().any(|entry| entry.trace_as.is_some());
    let show_local = live.routes.iter().any(|entry| entry.local_bgp.is_some());
    let mut header = t.routes_header.to_vec();
    if show_origin {
        header.push(t.routes_origin);
    }
    if show_trace {
        header.push(t.routes_trace_as);
    }
    if show_local {
        header.push(t.routes_local_bgp);
    }
    let mut table = Table::new(&header).indented(2);
    for entry in &live.routes {
        let since = entry.since.as_ref().map_or_else(
            || NONE.to_owned(),
            |since| {
                let why = codes.route_reason(since.cause.as_ref(), &since.reason, &name);
                lang.labelled(&lang.ago(since.secs_ago), &why)
            },
        );
        let direct = entry.direct_status.as_ref().map_or_else(|| NONE.to_owned(), codes.direct_status);
        let mut row =
            vec![entry.name.clone(), optional(entry.virtual_ip), (codes.route)(&entry.route, &name), optional(entry.rtt_ms), direct, since];
        if show_origin {
            row.push(entry.origin.as_ref().map_or_else(|| NONE.to_owned(), next_hop_bgp));
        }
        if show_trace {
            let source_shown = entry.origin.as_ref().is_some_and(|origin| origin.from_bgp_tools);
            row.push(entry.trace_as.as_ref().map_or_else(|| NONE.to_owned(), |trace| trace_as(trace, source_shown, lang)));
        }
        if show_local {
            row.push(entry.local_bgp.as_ref().map_or_else(|| NONE.to_owned(), |bgp| local_bgp(bgp, lang)));
        }
        table.row(row);
    }
    table
}

/// 更新的情况，一短句；节点不能自己更新时说为什么。
fn update(live: &LiveStatus) -> String {
    let (t, lang) = context();
    let codes = lang.codes();
    let progress = match &live.update.status {
        UpdateStatus::Unknown => t.unknown.to_owned(),
        status => (codes.update_status)(status),
    };
    match live.update.self_update {
        Some(ability) if !ability.able => {
            let why = ability.blocker.map_or(t.update_record_unreadable, codes.blocker);
            lang.sentences(&format!("{progress}{}", t.period), &lang.labelled(t.cannot_self_update, why))
        }
        _ => progress,
    }
}

/// controller 能不能替这台设备选出口、它选了什么、为什么还没有起作用。没有出口可选、也没允许过的不显示。
fn exit_control(settings: &Settings) -> Vec<(&'static str, String)> {
    if !settings.exit_control {
        let relevant = settings.exit_node.is_some() || !settings.exit_candidates.is_empty();
        return relevant.then(|| ("exit-control", "off".to_owned())).into_iter().collect();
    }
    let mut lines = vec![("exit-control", "on".to_owned())];
    if let Some(assigned) = settings.exit_assigned {
        let gateway = assigned.gateway.map(NodeId::get);
        let target = match gateway {
            Some(id) => format!("{id} ({})", assigned.mode.as_str()),
            None if assigned.mode == ExitMode::Unknown => "unknown".to_owned(),
            None => "off".to_owned(),
        };
        lines.push(("exit-assigned", target));
        let followed = settings.exit_node == gateway && (gateway.is_none() || settings.exit_mode == assigned.mode.as_str());
        if let Some(problem) = settings.exit_problem {
            lines.push(("exit-problem", problem.as_str().to_owned()));
        } else if assigned.mode != ExitMode::Unknown && !followed {
            lines.push(("exit-problem", "pending".to_owned()));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use i3t_model::control::{ExitProblem, SelfUpdate};
    use i3t_model::local::LiveUpdate;
    use i3t_model::netmap::ExitAssignment;
    use i3t_model::update::SelfUpdateBlocker;

    use super::*;

    #[test]
    fn the_update_line_says_what_is_going_on_and_why_a_node_cannot_update_itself() {
        let (t, lang) = context();
        let codes = lang.codes();
        let with =
            |status, self_update| LiveStatus { update: LiveUpdate { status, self_update, draining: false }, ..LiveStatus::default() };
        assert_eq!(update(&with(UpdateStatus::Idle, Some(SelfUpdate::ABLE))), (codes.update_status)(&UpdateStatus::Idle));
        let blocked = update(&with(UpdateStatus::Idle, Some(SelfUpdate::from(Some(SelfUpdateBlocker::Container)))));
        assert!(blocked.contains(t.cannot_self_update) && blocked.contains((codes.blocker)(SelfUpdateBlocker::Container)), "{blocked}");
        let waiting = update(&with(UpdateStatus::WaitingForIdle { version: "0.2.0".parse().unwrap() }, None));
        assert!(waiting.contains("0.2.0"), "{waiting}");
    }

    #[test]
    fn the_exit_lines_say_who_chooses_and_what_is_in_the_way() {
        let lines =
            |settings: &Settings| exit_control(settings).into_iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>();
        let mut settings = Settings { exit_mode: "full".into(), ..Settings::default() };
        assert!(lines(&settings).is_empty(), "和出口没有关系的机器");
        settings.exit_candidates = vec![5];
        assert_eq!(lines(&settings), ["exit-control=off"]);
        settings.exit_control = true;
        assert_eq!(lines(&settings), ["exit-control=on"], "controller 还没有选");
        settings.exit_assigned = Some(ExitAssignment { gateway: NodeId::new(5), mode: ExitMode::Full });
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=5 (full)", "exit-problem=pending"]);
        settings.exit_problem = Some(ExitProblem::GatewayOffline);
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=5 (full)", "exit-problem=gateway_offline"]);
        (settings.exit_problem, settings.exit_node) = (None, Some(5));
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=5 (full)"]);
        settings.exit_assigned = Some(ExitAssignment { gateway: None, mode: ExitMode::Subnets });
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=off", "exit-problem=pending"]);
        settings.exit_node = None;
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=off"], "没有出口时方式不起作用");

        settings.exit_node = Some(5);
        settings.exit_assigned = Some(ExitAssignment { gateway: None, mode: ExitMode::Unknown });
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=unknown"], "不能把缺字段的指令显示成即将关闭出口");
        settings.exit_problem = Some(ExitProblem::Unsupported);
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=unknown", "exit-problem=unsupported"]);
        settings.exit_assigned = Some(ExitAssignment { gateway: NodeId::new(6), mode: ExitMode::Unknown });
        assert_eq!(lines(&settings), ["exit-control=on", "exit-assigned=6 (unknown)", "exit-problem=unsupported"]);
    }

    #[test]
    fn only_show_next_hop_bgp_when_known_and_as_path_when_provided() {
        let (t, _) = context();
        let mut live: LiveStatus = serde_json::from_value(serde_json::json!({ "routes": [
            { "peer": 2, "name": "nas", "route": { "via": "relay", "relays": [4, 5] },
              "origin": { "prefix": "8.8.8.0/24", "asn": 15169, "as_path": [3356, 15169] } },
            { "peer": 3, "name": "phone", "route": { "via": "none" } }
        ] }))
        .unwrap();
        let shown = route_table(&live).to_string();
        assert!(shown.contains(t.routes_origin));
        assert!(!shown.contains(t.routes_trace_as) && !shown.contains(t.routes_local_bgp));
        assert!(shown.contains("8.8.8.0/24 AS15169 (AS_PATH 3356 15169)"));
        live.routes[0].origin.as_mut().unwrap().as_path.clear();
        let prefix_only = route_table(&live).to_string();
        assert!(prefix_only.contains("8.8.8.0/24 AS15169"));
        assert!(!prefix_only.contains("AS_PATH"));
        assert!(!prefix_only.contains("bgp.tools"));
        live.routes[0].origin.as_mut().unwrap().from_bgp_tools = true;
        assert!(route_table(&live).to_string().contains("8.8.8.0/24 AS15169 [bgp.tools]"));
        live.routes[0].origin = None;
        assert!(!route_table(&live).to_string().contains(t.routes_origin));
    }

    #[test]
    fn traces_and_local_bgp_have_independent_columns_sources_and_ages() {
        let (t, lang) = context();
        let mut live: LiveStatus = serde_json::from_value(serde_json::json!({ "routes": [
            { "peer": 2, "name": "nas", "route": { "via": "relay", "relays": [4] },
              "origin": { "prefix": "8.8.8.0/24", "asn": 15169, "from_bgp_tools": true },
              "trace_as": { "hops": [64500, null, 64502], "reached": false, "from_bgp_tools": true, "age_secs": 65 },
              "local_bgp": { "prefix": "8.8.8.0/24", "as_path": [3356, 3356, 15169], "age_secs": 13 } },
            { "peer": 3, "name": "phone", "route": { "via": "none" } }
        ] }))
        .unwrap();
        let shown = route_table(&live).to_string();
        assert!(shown.contains(t.routes_origin) && shown.contains("8.8.8.0/24 AS15169 [bgp.tools]"));
        assert!(shown.contains(t.routes_trace_as) && shown.contains("AS64500 → ? → AS64502"));
        assert!(shown.contains(&(t.trace_unreached)(&lang.ago(65))));
        assert!(shown.contains(t.routes_local_bgp) && shown.contains("8.8.8.0/24 AS_PATH 3356 3356 15169"));
        assert!(shown.contains(&lang.ago(13)));
        assert_eq!(shown.matches("[bgp.tools]").count(), 1);

        live.routes[0].origin = None;
        live.routes[0].local_bgp = None;
        live.routes[0].trace_as.as_mut().unwrap().reached = true;
        let trace_only = route_table(&live).to_string();
        assert!(trace_only.contains("AS64500 → ? → AS64502 [bgp.tools]") && trace_only.contains(&(t.trace_incomplete)(&lang.ago(65))));
        assert!(!trace_only.contains(t.routes_origin) && !trace_only.contains("FRR") && !trace_only.contains("AS_PATH"));
    }

    #[test]
    fn a_trace_can_reach_the_destination_or_return_no_visible_hops() {
        let mut trace = TraceAs { hops: vec![Some(15169)], reached: true, from_bgp_tools: false, age_secs: 25 };
        assert_eq!(trace_as(&trace, false, Lang::English), "AS15169 (reached 25s ago)");
        assert_eq!(trace_as(&trace, false, Lang::ZhCn), "AS15169（25 秒前抵达）");
        trace.hops.clear();
        trace.reached = false;
        assert_eq!(trace_as(&trace, false, Lang::English), "? (destination not reached, 25s ago)");
    }

    #[test]
    fn ping_names_relays_and_shows_a_change_only_when_the_route_at_the_end_differs() {
        let (t, lang) = context();
        let route = |route: &Route| (lang.codes().route)(route, &|id: NodeId| format!("#{id}"));
        let direct = Route::Direct { addr: "203.0.113.7:20330".parse().unwrap() };
        let via_hk = Route::Relay { relays: vec![NodeId::new(4).unwrap()] };
        let report = |start: Option<&Route>, end: Option<&Route>| PingReport {
            route_start: start.cloned(),
            route_end: end.cloned(),
            relays: vec![RelayName { id: 4, name: "hk".into() }],
            ..PingReport::default()
        };
        assert_eq!(ping_route(&report(Some(&direct), Some(&direct))), route(&direct), "同一条路：不写箭头");
        let changed = ping_route(&report(Some(&direct), Some(&via_hk)));
        assert_eq!(changed, (t.ping_route_changed)(&route(&direct), &ping_route(&report(Some(&via_hk), None))));
        assert!(changed.contains("hk") && !changed.contains("#4"), "relay 写名字：{changed}");
        let nameless = PingReport { relays: Vec::new(), ..report(Some(&via_hk), Some(&via_hk)) };
        assert_eq!(ping_route(&nameless), route(&via_hk), "旧版本的节点不给名字：写编号");
        assert_eq!(ping_route(&report(None, None)), t.unknown);
    }

    #[test]
    fn relays_are_named_from_what_the_node_gave_and_by_number_otherwise() {
        let relays = [RelayName { id: 4, name: "hk".into() }];
        assert_eq!(relay_name(&relays, NodeId::new(4).unwrap()), "hk");
        assert_eq!(relay_name(&relays, NodeId::new(5).unwrap()), "#5");
    }

    #[test]
    fn listen_states_read_from_their_cause_when_the_node_gave_one() {
        let (t, lang) = context();
        let listener = |state, cause, detail: &str| LiveListener {
            name: "socks".into(),
            bind: "127.0.0.1:1080".parse().unwrap(),
            state,
            detail: Some(detail.into()),
            local: None,
            cause,
            active: 0,
            bytes_up: 0,
            bytes_down: 0,
        };
        let denied = listen_state(&listener(ListenerState::Failed, Some(BindCause::PermissionDenied), "Permission denied (os error 13)"));
        assert_eq!(denied, (lang.codes().bind_cause)(BindCause::PermissionDenied));
        let older = listen_state(&listener(ListenerState::Failed, None, "boom"));
        assert!(older.contains("boom") && older.contains(t.not_bound), "旧版本的节点只给原话：{older}");
    }
}
