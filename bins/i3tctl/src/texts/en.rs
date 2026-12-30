//! English.

use i3t_lang::Lang;
use i3t_model::admin::{LogEntry, action};
use i3t_model::control::LaneCounts;
use i3t_model::update::UpdateCause;

use super::{Help, Params, Texts, Ui, Values};

pub(super) static TEXTS: Texts = Texts { help: HELP, values: VALUES, ui: UI, log };

const HELP: Help = Help {
    about: "ice3tier admin CLI",
    url: "Admin API address",
    token: "Admin token",
    network: "Network (name or ID). Optional with only one network",
    json: "Print the API's JSON",
    status: "Controller status",
    overview: "Network overview",
    log: "Activity log",
    log_limit: "Number of entries",
    log_action: "Action, or its prefix (e.g. node)",
    log_ref: "Item mentioned, e.g. node:3",
    log_before: "Only entries before this ID (paging)",
    network_group: "Networks",
    network_list: "List networks",
    network_create: "Create a network",
    network_name: "Can't be changed later",
    network_show: "Network settings",
    network_set: "Change network settings",
    network_delete: "Delete a network (its nodes first)",
    network_cidr: "Address range. Can only grow once nodes join",
    network_max_relay_hops: "Max relay hops, 1 to 4",
    network_ack_eliciting_threshold: "ACK threshold, 1 to 100, default 3: a peer sends an ACK of its own only after more than this many packets. Above 3, throughput depends on how precise the peer's timer is. Applies to new connections",
    network_max_ack_delay_ms: "Max ACK delay, 1 to 25 ms: how long a peer waits below the threshold. Applies to new connections",
    network_bundle_small_packets: "Bundle small packets, default on: on a direct route, small packets going to the same node at the same moment leave in one packet, so far fewer packets are sent. When small packets come thick, one may wait a millisecond or two",
    network_vnet_offload: "Segmentation offload on the virtual adapter, default on: Linux nodes exchange large blocks with the kernel, which saves CPU under load. off turns it off for the whole network; nodes reinstall their adapter by themselves",
    network_vnet_mtu: "Default MTU of the virtual adapter, 576 to 1500 bytes, default 1280: used by nodes that set none of their own; they reinstall their adapter by themselves",
    routing: "direct-first (default) favors direct paths when quality is similar. lowest-cost prioritizes latency using overall cost",
    reach: "Path restriction",
    class: "QoS: auto (Auto), interactive (Low latency), reliable (No loss), bulk (Background)",
    node_group: "Nodes",
    node_list: "List nodes",
    node_show: "Node details",
    node_rename: "Rename a node",
    node_groups: "Set the node's groups. None leaves it only in All",
    node_set: "Change node settings",
    node_ip: "Virtual IP. Settings using the old address stop working",
    node_dial_out_only: "Dial out only",
    node_routing: "Outbound routing mode. Use direct-first for auto routing, lowest-cost to prioritize latency or default to inherit the network setting",
    node_reach: "Path restriction; default uses the network's",
    node_profile: "Performance profile; default uses the node's local configuration file",
    node_forward_target: "Can be a port forward target: other nodes reach its loopback and LAN through forwards",
    node_auto_update: "Update this node automatically; needs automatic updates on for all nodes too",
    node_pin: "Pinned relay; repeatable",
    node_unpin: "Clear pinned relays",
    node_delete: "Delete a node. Its name and virtual IP stay reserved for 90 days",
    node_succeed: "Make a node replace an offline node",
    node_routes: "Node routes",
    node_access: "Node access",
    node_listeners: "Node listeners",
    relay_group: "Relays",
    relay_enable: "Enable or change a relay. The node declares it first: i3t set can-relay on",
    relay_disable: "Disable a relay",
    relay_list: "Relays and how many nodes reach them",
    bandwidth: "Bandwidth limit",
    exit_group: "Exits",
    internet_interface: "Public uplink reported by the Linux gateway. See node show",
    internet_subnets: "Private company IPv4 subnet. Repeat for more subnets",
    internet_domains: "Company DNS suffix for subnets mode. Repeat for more suffixes",
    internet_dns: "Public or company IPv4 DNS server. Defaults to the managed gateway's system resolver",
    internet_groups: "Grant this group access to the internet and all company subnets. Repeat for more groups. Omission clears grants",
    exit_enable: "Enable or change an exit. The node declares it first: i3t set can-exit on",
    exit_ports: "Allowed internet and company subnet ports. Default is any. Example list 80,443",
    exit_lan: "Allow its LAN",
    exit_upstream: "Upstream SOCKS5 proxy",
    exit_quota: "Traffic quota per period, e.g. 500G",
    exit_reset_day: "Period start day (UTC), 1 to 28",
    exit_family: "Address family",
    exit_connects: "New connections per minute (per source node and target)",
    exit_disable: "Disable an exit",
    exit_list: "List exits",
    exit_test: "Have an exit try a target under its own policy: resolve, connect, TLS handshake on port 443",
    exit_test_target: "host[:port], port defaults to 443",
    exit_confirm: "After reviewing each exit's groups, subnets, ports and DNS, resume company exit grants with the current settings (grants pause when the database was restored from an older backup)",
    split_group: "Split routing (controller preview only, nodes do not enforce these rules yet)",
    split_show: "Show the revision and split routes in match order. Use --json to export",
    split_set: "Replace all split routes. A nonempty list must end with a default rule",
    split_file: "JSON from show --json. Use - for standard input. A rules-only file uses the current version. Use --revision and --etag together to override the file's version",
    split_revision: "Apply only at revision N. Requires --etag",
    split_etag: "Table identifier read alongside --revision",
    split_clear: "Clear the split routes for this network. Defaults to the current revision",
    split_preview: "Preview the first matching rule and exit for a node and target on the controller",
    split_target: "Destination IPv4 address or domain without a port",
    split_via: "Check permissions for a virtual adapter or a proxy",
    split_application: "Application identifier to match",
    group_group: "Groups",
    group_list: "List groups",
    group_show: "Show a group's members and rules",
    group_create: "Create a group",
    group_rename: "Rename a group",
    group_delete: "Delete a group and the rules using it",
    group_add: "Add nodes to a group",
    group_remove: "Remove nodes from a group",
    token_group: "Enrollment tokens",
    token_list: "List enrollment tokens",
    token_all: "Include used and expired",
    token_create: "Create an enrollment token. Shown only once",
    token_expires: "Lifetime, e.g. 30m, 24h, 7d",
    token_groups: "Group for the joining node; repeatable",
    token_ip: "Preset virtual IP",
    token_successor_of: "Offline node to replace",
    token_delete: "Delete an enrollment token",
    mcp_group: "The MCP server for AI agents",
    mcp_token_group: "MCP tokens: the JWT an agent presents at the controller's MCP endpoint",
    mcp_token_list: "List MCP tokens",
    mcp_token_create: "Issue an MCP token. The JWT is shown only once. With --network it is limited to that network, otherwise to none",
    mcp_token_name: "Who it is for; recorded with every change it makes",
    mcp_token_scope: "Scopes, comma-separated or repeated: read, nodes:enroll, nodes:write, config:write, tests:run, updates:write, networks:write",
    mcp_token_expires_in: "Lifetime, e.g. 12h, 30d; at most 90d",
    mcp_token_revoke: "Revoke an MCP token: its next call is refused",
    rule_group: "Access rules",
    rule_list: "List rules",
    rule_add: "Create a rule: nodes in the two groups can reach each other",
    rule_one_way: "Only the source group can initiate",
    rule_enable: "Enable a rule",
    rule_disable: "Disable a rule",
    rule_delete: "Delete a rule",
    name: "Name",
    create_disabled: "Create disabled",
    proxy_group: "Proxies: listen on a node, leave through an exit node",
    proxy_list: "List proxies",
    proxy_list_node: "Only the ones listening on this node",
    proxy_show: "One proxy, with its user name and password",
    proxy_add: "Create a proxy. Off loopback, a user name and password are generated when not given",
    proxy_bind: "Listen address; the port can't be 0",
    proxy_exit: "Exit node: another node enabled as an exit",
    proxy_name: "Name; <node name>-<port> when not given",
    proxy_protocol: "Protocol, default mixed (SOCKS5 and HTTP on one port)",
    proxy_username: "User name, together with the password",
    proxy_password: "Password, together with the user name",
    allow_from: "Allowed source; repeatable",
    proxy_optimistic: "Optimistic reply: on doesn't wait for the peer",
    exit_optimistic: "Optimistic reply: on doesn't wait for the exit (a proxy's own setting wins)",
    proxy_set: "Change a proxy: only what's given",
    proxy_set_node: "Move it to another node",
    proxy_set_credentials: "New user name, password; both empty: no authentication on loopback, regenerated elsewhere",
    proxy_set_allow_from: "New allowed sources; --allow-from alone means no restriction",
    proxy_set_class: "QoS: auto, interactive, reliable, bulk; default clears it",
    proxy_set_optimistic: "Optimistic reply: on, off; default clears it",
    proxy_enabled: "Enable or disable",
    proxy_ice3proxy: "Carry TCP streams on ice3proxy (one TCP to the exit each). Asked once on a terminal when not given",
    proxy_set_ice3proxy: "Use ice3proxy or not",
    proxy_delete: "Delete a proxy",
    forward_group: "Port forwards",
    forward_list: "List port forwards",
    forward_add: "Create a port forward. Port 0 lets the listening node pick; switch the target on first: i3tctl node set <node> --forward-target on",
    forward_udp: "UDP (default TCP)",
    forward_proxy_protocol: "send a PROXY protocol header so the service sees the initiating node's virtual IP (TCP only)",
    forward_enable: "Enable a port forward",
    forward_disable: "Disable a port forward",
    forward_delete: "Delete a port forward",
    pair_group: "Node pairs",
    pair_list: "List node pairs: every pair in the network, default where nothing is set",
    pair_show: "Show a node pair",
    pair_set: "Set a node pair",
    pair_keep_alive: "Keep alive",
    pair_congestion: "Congestion control; default goes back to the node's default (bbr). Applies to connections made afterwards",
    pair_unset: "Reset a node pair to defaults",
    access_group: "Access",
    access_graph: "Groups and rules",
    access_check: "Check whether FROM can reach TO",
    update_group: "Node updates",
    update_show: "Update settings and status",
    update_set: "Change update settings",
    update_auto: "Automatic updates for all nodes; for one node: node set --auto-update",
    update_source: "Release source: URL, directory or default",
    update_check: "Check the release source",
    update_nodes: "Updates per node",
    update_node: "Update a node now. Restarts at once; flows break",
    update_drain: "Update after draining",
    update_all: "Update all nodes now. Relays go one at a time",
    update_resume: "Resume a paused version",
    path: "Path diagnosis: routes and candidates both ways",
    routes: "Route matrix",
    backbone: "Backbone: latency between relays",
    stats: "Time series: a point per 5 minutes kept 24 hours; older, a point per hour kept 7 days",
    stats_series: "Which series",
    stats_node: "Required for node, relay and exit series",
    stats_since: "How far back",
    test: "Run an active test and wait",
    test_a: "Initiator",
    test_throughput: "Measure throughput: up to 5 s or 20 MB each way",
    test_via: "Relay path to test, comma-separated; repeatable",
    test_only: "Only these items",
    no_wait: "Don't wait",
    tests_group: "Active tests",
    tests_list: "List tests",
    tests_limit: "Number of tests",
    tests_show: "Test result",
    tests_cancel: "Cancel a test",
    tests_matrix: "Test matrix: direct and latency for every pair",
    tests_matrix_show: "Show the latest only",
    tests_matrix_cancel: "Cancel the running one",
};

const VALUES: Values = Values {
    node: "NODE",
    name: "NAME",
    id: "ID",
    group: "GROUP",
    src: "SRC-GROUP",
    dst: "DST-GROUP",
    address: "ADDR",
    bind: "LISTEN-ADDR",
    cidr: "CIDR",
    ip: "IP",
    url: "URL",
    token: "TOKEN",
    network: "NETWORK",
    count: "N",
    size: "SIZE",
    duration: "DURATION",
    scope: "SCOPE",
    day: "DAY",
    ports: "PORTS",
    action: "ACTION",
    password: "PASSWORD",
    reference: "KIND:ID",
    predecessor: "OLD-NODE",
    listen_node: "LISTEN-NODE",
    target_node: "TARGET-NODE",
    target_addr: "TARGET-ADDR",
    relays: "RELAY,…",
    version: "VERSION",
    source: "SOURCE",
    file: "FILE",
    target: "TARGET",
};

const UI: Ui = Ui {
    yes: "yes",
    no: "no",
    on: "on",
    off: "off",
    online: "online",
    offline: "offline",
    enabled: "enabled",
    disabled: "disabled",
    unlimited: "unlimited",
    never: "never",
    default: "default",
    none_found: "None",
    clauses: "; ",

    key: "Public key",
    public_addr: "Node address",
    networks: "Networks",
    nodes: "Nodes",
    newer_version: "New version",
    of_online: |total, online| format!("{total} ({online} online)"),
    relays: "Relays",
    exits: "Exits",
    rules: "Rules",
    proxies: "Proxies",
    forwards: "Port forwards",
    pending_tokens: "Pending tokens",
    flows: "Flows",
    traffic: "Traffic",
    unreachable_pairs: "Unreachable node pairs:",
    no_relay_hint: "No relay yet. On a machine other nodes can reach run 'i3t set can-relay on', then 'i3tctl relay enable'.",
    log_header: ["ID", "TIME", "NETWORK", "ACTION", "DETAIL"],

    node_offline: |name| format!("{name} offline"),
    node_listeners_header: ["ID", "NAME", "LISTEN", "PROTOCOL", "CONNECTIONS", "TRAFFIC", "STATE"],
    builtin: "built-in",
    forward_name: |id| format!("forward #{id}"),

    no_exits: "No exits yet",
    health: "Health",
    recent: "Last 5 minutes",
    recent_requests: |requests, failures| format!("requests {requests}, exit failures {failures}"),
    ports: "Ports",
    lan: "LAN",
    family: "Address family",
    connects: "Connection rate",
    per_minute: |count| format!("{count} per minute"),
    requests: "Requests",
    exit_requests: |total, target, refused, exit| format!("{total}, target failures {target}, refused {refused}, exit failures {exit}"),
    state: "State",
    draining: "Draining",
    quota: "Traffic quota",
    seen_by: |name| format!("Seen by {name}"),
    resolve_step: "Resolve",
    connect_step: "Connect",
    tls_step: "TLS",
    exit_refused: "Exit refuses",
    exit_busy: |name| format!("{name} is busy: another test is running or just ran. Try again later"),
    tls_done: "Handshake done (certificate not checked)",
    family_only: |family| format!("{family} only"),
    exit_unanswered: |name| format!("{name} didn't answer: too old, or not done within 20 seconds"),
    exit_seen: |flows, target, refused, exit, unreachable| {
        format!("flows {flows}, target failures {target}, refused {refused}, exit failures {exit}, exit unreachable {unreachable}")
    },

    networks_header: ["ID", "NAME", "RANGE", "NODES", "ROUTING", "RESTRICTION", "MAX-HOPS"],
    no_networks: "No networks yet",
    domain: "Domain",
    cidr: "Address range",
    routing: "Routing mode",
    reach: "Path restriction",
    max_relay_hops: "Max relay hops",
    class: "QoS",
    ack_eliciting_threshold: "ACK threshold",
    max_ack_delay: "Max ACK delay",
    bundle_small_packets: "Bundle small packets",
    vnet_offload: "Adapter segmentation offload",
    vnet_mtu: "Adapter default MTU",
    default_is: |default| format!(" (default {default})"),
    exit_hold: |node| {
        format!(
            "Company exit grants are paused: node {node} confirmed a grant the controller has no record of, \
             so the database may have been restored from an older backup.\n\
             Review each exit's groups, subnets, ports and DNS, then run i3tctl exit confirm."
        )
    },
    exit_confirmed: "Confirmed. Company exit grants resume with the current settings",
    exit_not_held: "Company exit grants are not paused; nothing to confirm",

    split_read_error: "Cannot read split routes JSON from",
    split_incomplete_version: "Missing revision or etag. Export with show --json and reapply your edits to",
    split_notice: "Controller preview only. Nodes do not enforce these rules yet.",
    split_revision: "Revision",
    split_header: ["ORDER", "MATCH", "VALUE", "ACTION"],
    split_domain: "Domain",
    split_application: "Application",
    split_gateway: "Gateway",
    split_direct: "Direct connection",
    split_block: "Block",
    split_result: "Preview",
    split_mesh: "Use mesh routing",
    split_legacy: "No split routes configured. Use existing routing",
    split_unavailable: "Gateway unavailable",
    split_unauthorized: "No permission to use this gateway",
    split_no_vnet: "Virtual adapter unavailable on the source node or gateway",

    nodes_header: ["ID", "NAME", "VIRTUAL-IP", "STATE", "ROLES", "VERSION", "PLATFORM", "GROUPS"],
    no_nodes: "No nodes yet",
    exit: "exit",
    relay: "relay",
    forward: "forward",
    forward_target: "forward target",
    groups: "Groups",
    roles: "Roles",
    reachability: "Reachability from the controller:",
    reachability_header: ["PROTOCOL", "ADDRESS", "RTT-MS", "RESULT"],
    reachable: "reachable",
    reachability_note: "Advisory only: a relay serves whoever can reach it, whether or not the controller can.",
    fqdn: "DNS name",
    virtual_ip: "Virtual IP",
    last_seen: "last seen",
    version: "Version",
    hostname: "Hostname",
    update: "Update",
    declared: "Declared",
    relay_settings: |addresses, bandwidth| format!("{addresses}; bandwidth limit {bandwidth}"),
    relay_address: |address, source| format!("{address} ({source})"),
    no_address_yet: "no address known yet; waits for it to reach the controller",
    declared_address: "Declared relay address",
    warnings: "Warnings",
    stats_header: ["TIME", "VALUE"],
    exit_settings: |ports, lan, upstream| format!("ports {ports}, LAN {lan}, upstream {upstream}"),
    dial_out_only: "Dial out only",
    from_network: "network's",
    pinned: "Pinned relays",
    profile: "Profile",
    vnet: "Virtual network",
    vnet_traffic: |sent, received, traffic, dropped| format!("packets sent {sent}, received {received}, {traffic}, dropped {dropped}"),
    profile_local: "node's own",
    profile_running: |profile, threads| format!("running {profile}, worker threads: {threads}"),
    restart_pending: "fully applies after a restart",
    local_overrides: |items| format!("local overrides: {items}"),
    netmap_versions: |current, sent, acked| format!("v{current}, sent {sent}, acknowledged {acked}"),
    internet_interfaces: "Available uplinks",
    endpoints: "Endpoints",
    observed: "Observed address",
    egress: "Egress address",
    attached: "Attached",
    shared_attachment: "shared",
    reach_counts: |reached, unreached, unknown| format!("{reached} reached, {unreached} not, {unknown} unknown"),
    relay_reach: "Online nodes",
    reached_by_header: ["NODE", "STATE", "RESULT", "AT"],
    relay_users_header: ["FROM", "TO", "PER-SECOND"],
    relay_users_other: "others",
    switches_of: |from, to| format!("Recent route switches {from} → {to}"),
    relays_header: ["ID", "NAME", "STATE", "ONLINE-NODES", "ADDRESSES", "BANDWIDTH", "FORWARDED/S"],
    nat: "NAT",
    mapping_varies: "Port mapping varies by peer; no hole punching",
    no_udp: "No UDP: every relay it reaches is reached over TCP only",
    reported: "Reported",

    routes_header: ["PEER", "VIRTUAL-IP", "ROUTE", "RTT-MS", "KIND", "DIRECT", "OTHER-MODE", "SINCE", "FLOWS", "TRAFFIC ↑/↓"],
    no_peers: "No peers",
    matrix_header: ["FROM", "TO", "ROUTE", "RTT-MS", "KIND", "REPORTED"],
    stale: "stale",
    never_reported: "Never reported",
    path_header: ["DIRECTION", "ROUTE", "PREDICTED-MS", "MEASURED-MS", "KIND", "SOURCE", "DATA"],
    switched_ago: |ago| format!("Switched {ago}"),
    path_from_report: |name| format!("{name} didn't answer; showing its last report"),
    path_no_data: "No data",
    path_not_peers: "No rule connects these nodes",
    candidates_of: |from, to, mode| format!("Candidates {from} → {to} ({mode})"),
    why_this_route: "Why",
    no_measurements: "No measurements yet",
    candidates_header: ["", "ROUTE", "COST-MS", "LOAD-%", "LEGS"],
    segment: |from, to, rtt, jitter, loss| format!("{from}→{to} {rtt} ms ±{jitter} loss {loss}%"),
    no_relays: "No relays yet",
    backbone_header: ["RELAY", "ONLINE", "STATE", "LOAD-%", "AGE-MS", "FROM", "REACHED", "LINKS"],
    backbone_link: |to, rtt, jitter, loss| format!("{to} {rtt} ms ±{jitter} loss {loss}%"),
    backbone_down: |to| format!("{to} down"),
    backbone_nobody: "No node answered: none online and new enough.",

    auto_update: "Automatic updates",
    source: "Release source",
    latest: "Latest version",
    security: "Security",
    security_floor: |floor| format!("versions below {floor} have a known security problem"),
    not_found_yet: "none found yet",
    checked: "Last checked",
    check_failed: "Check failed",
    update_counts: |total, updating, outdated, manual, failed, up_to_date| {
        format!("{total}: updating {updating}, outdated {outdated}, manual {manual}, failed {failed}, up to date {up_to_date}")
    },
    controller_too_old: |min| format!("This version needs controller {min} or newer. Update the controller first."),
    controller_newer: |version| format!("Controller {version} is available too. Update it by hand."),
    packages_header: ["PLATFORM", "SIZE", "STATE", "REASON"],
    deleted_node: "a deleted node",
    paused: |version, node, at, why| format!("{version} paused: {node} failed at {at}, {why}"),
    resume_hint: |version| format!("Resume: i3tctl update resume {version}"),
    node_updates_header: ["ID", "NAME", "STATE", "VERSION", "AVAILABLE", "SELF-UPDATE", "AUTO", "UPDATE"],
    too_old: "too old",
    updating_to: |version| format!("Updating to {version}"),
    nothing_to_update: "Nothing to update to",
    ordered: "Ordered",
    queued: "Queued",
    skipped: |name| format!("Skipped {name}"),
    when_idle: "when idle",
    now: "now",
    after_drain: "after draining",
    ordered_to: |version, timing| format!("Ordered: {version} {timing}"),
    available: |version| format!("{version} available"),
    up_to_date: "Up to date",
    security_update: "security update",
    security_problem: "This version has a known security problem",

    access_header: ["DIRECTION", "NODE", "VIRTUAL-IP", "RULES"],
    can_reach: "can reach",
    reachable_by: "reachable by",
    not_acknowledged: |name| format!("{name} hasn't acknowledged the current settings; old rules still apply there"),
    tokens_header: ["ID", "PREFIX", "STATE", "EXPIRES", "USED-BY", "VIRTUAL-IP", "REPLACES", "GROUPS"],
    no_tokens: "No enrollment tokens",
    token_created: |id, expires| format!("Enrollment token #{id}, expires {expires}. Shown only once:"),
    token_use: "On the joining machine: echo <TOKEN> | i3t join",
    mcp_tokens_header: ["ID", "NAME", "STATE", "EXPIRES", "NETWORK", "SCOPES", "JTI"],
    no_mcp_tokens: "No MCP tokens",
    any_network: "any network",
    only_network: |network| format!("network {network} only"),
    mcp_token_created: |id, name, scopes, limit, expires| {
        format!("MCP token #{id} ({name}), scopes {scopes}, {limit}, expires {expires}. Shown only once:")
    },
    mcp_token_use: "Give it to the client as the header Authorization: Bearer <TOKEN>. To add it to Claude Code:",
    mcp_token_revoked: |id, name| format!("MCP token #{id} ({name}) revoked"),
    by_mcp_token: |name, jti| format!("MCP token {name}, jti {jti}"),
    rules_header: ["ID", "SRC", "", "DST", "ENABLED", "NAME"],
    no_rules: "No rules",
    rule: "Rule",
    proxies_header: ["ID", "NODE", "LISTEN", "PROTOCOL", "EXIT", "AUTH", "ICE3PROXY", "STATE", "CONNECTIONS", "NAME"],
    no_proxies: "No proxies",
    proxy: "Proxy",
    listen_node: "Listening node",
    listen_at: "Listen address",
    allowed_from: "Allowed sources",
    username: "User name",
    password: "Password",
    no_authentication: "none (loopback only)",
    usage: "Usage",
    proxy_use: "Use",
    forwards_header: ["ID", "PROTOCOL", "LISTEN", "TARGET", "STATUS", "LISTEN-STATE", "CONNECTIONS", "TRAFFIC", "ALLOWED", "NAME"],
    no_forwards: "No port forwards",
    pairs_header: ["A", "B", "KEEP-ALIVE", "CONGESTION"],
    no_pairs: "No node pairs: the network has fewer than two nodes",
    pair_default: "default",
    keep_alive: "Keep alive",
    lanes: "ice3proxy",
    congestion: "Congestion control",
    congestion_default: "default",
    no_effect: "no effect",
    dialers: "Dials",
    peer_lanes: |dials, control, idle, ready, parked, counts| {
        let dials = if dials { "dials" } else { "dialled" };
        let control = if control { "control up" } else { "control down" };
        format!("{dials}, {control}; idle {idle}/{ready}/{parked}; {counts}")
    },
    lane_counts: |counts: &LaneCounts, bytes| {
        format!(
            "in use {}, dialling {}; claims {} (waited {}, {} ms, failed {}), fallbacks {}, dial failures {}, refused {}; {bytes}",
            counts.in_use,
            counts.dialling,
            counts.claims,
            counts.claims_waited,
            counts.claim_wait_ms,
            counts.claims_failed,
            counts.fallbacks,
            counts.dial_failures,
            counts.refused
        )
    },
    total: "Total",
    handshake_failures: "Handshake failures",
    handshake_failure_counts: |deadline, unknown_key, tls, protocol, busy| {
        format!("timeout {deadline}, unknown key {unknown_key}, TLS {tls}, protocol {protocol}, too many {busy}")
    },
    groups_header: ["ID", "NAME", "NODES", "RULES"],
    no_groups: "No groups",
    graph_groups_header: ["GROUP", "COUNT", "NODES"],
    group_deleted: |name, nodes, rules| format!("Group {name} deleted (nodes: {nodes}, rules deleted: {rules})"),
    unconnected: "Nodes no rule connects",
    unacknowledged: "Nodes without the current settings",
    can_access: |from, to| format!("{from} can reach {to}"),
    cannot_access: |from, to| format!("{from} can't reach {to}: no rule connects them"),

    test: "Test",
    throughput: "throughput",
    test_failed: "Didn't run",
    path_quality: "Path quality",
    quality_header: [
        "ROUTE",
        "PICKED",
        "ANSWERED",
        "LOSS-%",
        "UP-%",
        "DOWN-%",
        "MIN-MS",
        "AVG-MS",
        "P95-MS",
        "JITTER-MS",
        "COST-MS",
        "RESULT",
    ],
    mode_choices: "Choices of the two routing modes",
    choices_header: ["DIRECTION", "MODE", "CURRENT", "AUTO (DEFAULT)", "LOWEST-LATENCY"],
    cheaper_path: |route, ms| format!("; cheaper: {route} {ms} ms"),
    note: "Note",
    hosts_title: "Hosts",
    hosts_header: ["NODE", "SYSTEM", "CORES", "CPU-FIRST-SECOND", "CPU-BUSIEST", "LOAD", "MEMORY-FREE/TOTAL", "PROCESS", "CONNECTIONS"],
    host_process: |memory, threads, uptime| match threads {
        Some(threads) => format!("{memory}, {threads} threads, up {uptime}"),
        None => format!("{memory}, up {uptime}"),
    },
    host_connections: |connections| {
        let relay = connections.relay_clients.map_or_else(String::new, |clients| format!(", {clients} sessions as a relay"));
        format!(
            "{} peers, {} relays attached{relay}, {} streams, ice3proxy {} in use {} idle",
            connections.peers, connections.relays, connections.streams, connections.lanes_in_use, connections.lanes_idle
        )
    },
    cpu_note: "CPU: whole machine / node process. The process is counted against one core and can exceed 100%; near 100% during a throughput test means one core is saturated",
    peer_connection_title: "Connection to the peer (counters cover the test)",
    peer_connection_header: [
        "NODE",
        "ROUTE",
        "RTT-MS",
        "MIN-MS",
        "WINDOW",
        "MTU",
        "CONGESTION",
        "SENT",
        "LOST",
        "LOST-%",
        "OUT / IN",
        "AGE",
    ],
    no_connection: "no connection",
    direct_capability: "Direct",
    already_direct: "already direct",
    reason: "Reason",
    connected: "connected",
    not_connected: "not connected",
    direct_side: |connected, udp, candidates| format!("{connected}, UDP {udp}, candidate addresses {candidates}"),
    other_way_back: |other, answered| format!("Answers that came back on the peer's own route: {other} of {answered}"),
    throughput_title: "Throughput",
    throughput_header: ["ROUTE", "UP-MBIT/S", "UP", "UP-MS", "DOWN-MBIT/S", "DOWN", "DOWN-MS", "PINNED", "RESULT"],
    throughput_note: |transport, congestion, bytes, ms| {
        format!("{transport} + {congestion}, up to {bytes} or {ms} ms each way; the rate leaves out the first quarter")
    },
    tests_header: ["ID", "A", "B", "STATE", "STARTED", "DIRECT", "AVG-MS", "ITEMS"],
    no_tests: "No tests",
    matrix: "Test matrix",
    matrix_progress: |finished, total, concurrency| format!("pairs {finished}/{total}, {concurrency} at a time"),
    cells_header: ["PAIR", "TEST", "DIRECT", "DIRECT-MS", "ROUTE", "AVG-MS", "LOSS-%", "RESULT"],

    no_token: "No admin token: use --token or I3T_ADMIN_TOKEN",
    no_networks_yet: "No networks yet: run 'i3tctl network create <NAME>' first",
    several_networks: |names| format!("Several networks ({names}): pick one with --network or I3T_NETWORK"),
    test_started: |id| format!("Test #{id} started, waiting for the result"),
    matrix_started: "Test matrix started, waiting for the result",
    both_nodes: "Give both nodes",
    wait_timeout: |secs| format!("Not done after {secs} s; check later with 'i3tctl tests show'"),
    no_such_node: |reference| format!("No node {reference}"),
    no_such_group: |reference| format!("No group {reference}"),
    no_such_network: |reference| format!("No network {reference}"),
    no_such_forward: |id| format!("No port forward #{id}"),
    network_deleted: |name| format!("Network {name} deleted"),
    node_deleted: |name| format!("Node {name} deleted"),
    token_deleted: |id| format!("Enrollment token #{id} deleted"),
    rule_deleted: |id| format!("Rule #{id} deleted"),
    proxy_deleted: |id| format!("Proxy #{id} deleted"),
    forward_deleted: |id| format!("Port forward #{id} deleted"),
    pair_unset: |a, b| format!("Node pair #{a} ↔ #{b} reset to defaults"),
    bad_version: |text| format!("Invalid version: {text}"),
    must_be: |values| format!("possible values: {values}"),
    ask_ice3proxy: "Use ice3proxy? [y/N] ",
    answer_unreadable: "Couldn't read the answer",
    too_large: "too large",
    url_scheme: |url| format!("The admin API address must start with http://: {url}"),
    http_client: "Starting the HTTP client",
    cannot_connect: |base| format!("Couldn't reach the admin API at {base}"),
    read_response: "Reading the controller's response",
    not_json: "The controller's response isn't JSON",
    token_rejected: |said| format!("{said}. Check --token or I3T_ADMIN_TOKEN."),
    unexpected_response: |status| format!("The controller answered HTTP {status} in an unexpected format. Is --url the admin API?"),
    version_mismatch: "The controller's response doesn't match this version of i3tctl",
};

fn log(entry: &LogEntry) -> Option<String> {
    let p = Params::of(entry);
    let lang = Lang::English;
    if entry.action == action::ADMIN_TOKEN {
        return Some("New admin token issued".to_owned());
    }
    if p.is_empty() {
        return None;
    }
    let node = || p.thing("node_name", "node");
    let switch = |key: &str| if p.flag(key) { "on" } else { "off" };
    let arrow = || if p.text("direction") == "one_way" { "->" } else { "<->" };
    let pair = || format!("{} ↔ {}", p.thing("a_name", "a"), p.thing("b_name", "b"));
    let (src, dst, group) = (|| p.thing("src_name", "src"), || p.thing("dst_name", "dst"), || p.thing("group_name", "group"));
    let cause =
        || p.decode::<UpdateCause>("cause").map_or_else(|| "reason not reported".to_owned(), |cause| (lang.codes().update_cause)(&cause));
    let timing = || match p.text("timing").as_str() {
        "now" => "now",
        "after_drain" => "after draining",
        _ => "when idle",
    };
    Some(match entry.action.as_str() {
        action::NETWORK_CREATE => format!("Network {} created ({})", p.thing("network_name", "network"), p.text("cidr")),
        action::NETWORK_UPDATE => format!("Network {} changed", p.thing("network_name", "network")),
        action::NETWORK_DELETE => format!("Network {} deleted", p.thing("network_name", "network")),
        action::NETWORK_EXIT_HOLD => format!(
            "{} confirmed a company exit grant that is not on record; exit grants of network {} paused",
            p.thing("node_name", "node"),
            p.thing("network_name", "network")
        ),
        action::NETWORK_EXIT_CONFIRM => {
            format!("Company exit grants of network {} confirmed and resumed", p.thing("network_name", "network"))
        }
        action::NETWORK_SPLIT_ROUTES_UPDATE => {
            format!("Split routes updated for network {} ({} total)", p.thing("network_name", "network"), p.text("count"))
        }
        action::NODE_ENROLL if p.has("predecessor") => {
            format!("Node {} joined ({}), replacing {}", node(), p.text("virtual_ip"), p.thing("predecessor_name", "predecessor"))
        }
        action::NODE_ENROLL if p.has("login_user") => {
            format!("Node {} joined ({}) through the browser, approved by {}", node(), p.text("virtual_ip"), p.text("login_user"))
        }
        action::NODE_ENROLL => format!("Node {} joined ({})", node(), p.text("virtual_ip")),
        action::NODE_UPDATE => {
            let changes = p.changes().map(|changes| {
                let mut out = Vec::new();
                let get = |key: &str| changes.get(key);
                if let Some(name) = get("name") {
                    out.push(format!("renamed to {}", name["to"].as_str().unwrap_or_default()));
                }
                if let Some(address) = get("virtual_ip") {
                    out.push(format!("virtual IP {}", address["to"].as_str().unwrap_or_default()));
                }
                if get("groups").is_some() {
                    out.push("groups".to_owned());
                }
                if get("dial_out_only").is_some() {
                    out.push("dial out only".to_owned());
                }
                if get("routing").is_some() || get("reach").is_some() {
                    out.push("routing".to_owned());
                }
                if get("pinned_relays").is_some() {
                    out.push("pinned relays".to_owned());
                }
                if let Some(profile) = get("profile") {
                    out.push(format!("performance profile {}", profile.as_str().unwrap_or("default")));
                }
                if let Some(on) = get("forward_target").and_then(serde_json::Value::as_bool) {
                    out.push(if on { "forward target on" } else { "forward target off" }.to_owned());
                }
                if let Some(on) = get("auto_update").and_then(serde_json::Value::as_bool) {
                    out.push(if on { "automatic updates on" } else { "automatic updates off" }.to_owned());
                }
                lang.list(out)
            });
            format!("Node {} changed: {}", node(), changes.unwrap_or_default())
        }
        action::NODE_DELETE => format!("Node {} deleted", node()),
        action::NODE_SUCCEED => format!("Node {} replaced {}", node(), p.thing("predecessor_name", "predecessor")),
        action::NODE_RELAY_ENABLE => format!("Relay enabled on {}", node()),
        action::NODE_RELAY_DISABLE => format!("Relay disabled on {}", node()),
        action::NODE_RELAY_WITHDRAWN => format!("{} withdrew its declaration; relay disabled", node()),
        action::NODE_EXIT_ENABLE => format!("Exit enabled on {}", node()),
        action::NODE_EXIT_DISABLE => format!("Exit disabled on {}", node()),
        action::NODE_EXIT_WITHDRAWN => format!("{} withdrew its declaration; exit disabled", node()),
        action::NODE_FORWARD_WITHDRAWN => format!("{} withdrew its declaration; port forwards disabled: {}", node(), p.text("forwards")),
        action::MCP_TOKEN_CREATE => {
            let limit =
                if p.has("network") { format!("network {} only", p.thing("network_name", "network")) } else { "any network".to_owned() };
            format!("MCP token #{} issued ({}), scopes {}, {limit}", p.text("token"), p.text("name"), p.text("scopes"))
        }
        action::MCP_TOKEN_REVOKE => format!("MCP token #{} revoked ({})", p.text("token"), p.text("name")),
        action::MCP_KEY_ROTATE => format!("MCP signing key changed, tokens issued before are void: {}", p.text("revoked")),
        action::TOKEN_CREATE => format!("Enrollment token #{} created ({}…)", p.text("token"), p.text("prefix")),
        action::TOKEN_DELETE => format!("Enrollment token #{} deleted", p.text("token")),
        action::LOGIN_APPROVE => format!(
            "{} approved device {} ({}) in the browser to join network {}",
            p.text("user"),
            p.text("device"),
            p.text("platform"),
            p.thing("network_name", "network")
        ),
        action::LOGIN_DENY => format!("{} denied device {} ({}) in the browser", p.text("user"), p.text("device"), p.text("platform")),
        action::LOGIN_CANCEL => format!("Browser sign-in request #{} of device {} cancelled", p.text("request"), p.text("device")),
        action::LOGIN_WITHDRAWN => format!(
            "Approval by {} for network {} was withdrawn. Device {} must apply again",
            p.text("user"),
            p.thing("network_name", "network"),
            p.text("device")
        ),
        action::RULE_CREATE => format!("Rule #{} created: {} {} {}", p.text("rule"), src(), arrow(), dst()),
        action::RULE_UPDATE => {
            let state = if p.flag("enabled") { "enabled" } else { "disabled" };
            format!("Rule #{} changed: {} {} {} ({state})", p.text("rule"), src(), arrow(), dst())
        }
        action::RULE_DELETE => format!("Rule #{} deleted", p.text("rule")),
        action::GROUP_CREATE => format!("Group {} created", group()),
        action::GROUP_RENAME => format!("Group {} renamed to {}", p.text("from"), p.text("to")),
        action::GROUP_DELETE => format!("Group {} deleted (nodes: {}, rules: {})", group(), p.text("nodes"), p.text("rules")),
        action::GROUP_MEMBERS => {
            let mut clauses = Vec::new();
            for (key, verb) in [("added", "added"), ("removed", "removed")] {
                let names = p.names(key, "node_name", "node");
                if !names.is_empty() {
                    clauses.push(format!("{verb} {}", lang.list(names)));
                }
            }
            format!("Group {}: {}", group(), clauses.join("; "))
        }
        action::CREDENTIAL_CREATE => format!("Credential {} created", p.thing("credential_name", "credential")),
        action::CREDENTIAL_UPDATE => format!("Credential {} changed", p.thing("credential_name", "credential")),
        action::CREDENTIAL_REVOKE => format!("Credential {} revoked", p.thing("credential_name", "credential")),
        action::CREDENTIAL_DELETE => format!("Credential {} deleted", p.thing("credential_name", "credential")),
        action::CREDENTIAL_EXHAUSTED => format!("Credential {} reached its traffic limit", p.thing("credential_name", "credential")),
        action::LISTENER_CREATE => format!("Listener {} created ({} {})", p.thing("listener_name", "listener"), node(), p.text("bind")),
        action::LISTENER_UPDATE => format!("Listener {} changed ({} {})", p.thing("listener_name", "listener"), node(), p.text("bind")),
        action::LISTENER_DELETE => format!("Listener {} deleted", p.thing("listener_name", "listener")),
        action::PROXY_CREATE => {
            let lane = if p.flag("lane") { ", on ice3proxy" } else { "" };
            format!("Proxy {} created ({} {}){lane}", p.thing("proxy_name", "proxy"), node(), p.text("bind"))
        }
        action::PROXY_UPDATE => format!("Proxy {} changed ({} {})", p.thing("proxy_name", "proxy"), node(), p.text("bind")),
        action::PROXY_DELETE => format!("Proxy {} deleted", p.thing("proxy_name", "proxy")),
        action::FORWARD_CREATE | action::FORWARD_UPDATE | action::FORWARD_DELETE => {
            let verb = match entry.action.as_str() {
                action::FORWARD_CREATE => "created",
                action::FORWARD_UPDATE => "changed",
                _ => "deleted",
            };
            format!(
                "Port forward #{} {verb}: {} {} → {} {}",
                p.text("forward"),
                p.thing("listen_node_name", "listen_node"),
                p.text("bind"),
                p.thing("target_node_name", "target_node"),
                p.text("target_addr")
            )
        }
        action::PAIR_SET => format!("Node pair {}: keep alive {}", pair(), switch("keep_alive")),
        action::PAIR_DELETE => format!("Node pair {} reset to defaults", pair()),
        action::UPDATE_SETTINGS => format!("Automatic updates {}, release source {}", switch("auto_update"), p.text("source")),
        action::UPDATE_RELEASE => format!("New version {} on the release source", p.text("version")),
        action::UPDATE_PAUSE => format!("{} failed to update to {}; version paused: {}", node(), p.text("version"), cause()),
        action::UPDATE_FAILURE => format!("{} reports {} unusable: {}", node(), p.text("version"), cause()),
        action::UPDATE_RESUME => format!("Automatic updates to {} resumed", p.text("version")),
        action::UPDATE_FORCE => format!("Update {} {}", node(), timing()),
        action::UPDATE_FORCE_ALL => format!("Update all nodes {}: {}", timing(), p.text("nodes")),
        action::GEO_INSTALL => format!("Installed the city-level IP database {}", p.text("kind")),
        action::GEO_REMOVE => format!("Removed the city-level IP database {}", p.text("kind")),
        action::TEST_START => format!("Active test #{}: {} → {}", p.text("test"), p.thing("a_name", "a"), p.thing("b_name", "b")),
        action::TEST_CANCEL => format!("Active test #{} cancelled", p.text("test")),
        action::TEST_MATRIX => format!("Test matrix #{} started (pairs: {})", p.text("matrix"), p.text("pairs")),
        action::TEST_MATRIX_CANCEL => "Test matrix cancelled".to_owned(),
        _ => return None,
    })
}
