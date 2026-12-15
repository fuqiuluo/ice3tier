//! Linux 公司内网与公网出口。只使用本程序拥有的表和规则。不修改宿主机 main 表和 sysctl。
//! 客户端阻断规则跨 TUN 重建保留，明确退出公司模式才撤销。
mod client_policy;
mod subnets;
use crate::engine::GatewayPaths;
use crate::{CommandError, Machine, Plan, Program};
pub use client_policy::residual;
pub use i3t_model::internet::valid_interface;
use ipnet::Ipv4Net;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::sync::Arc;

const TABLE: &str = "i3t_internet";
const OWNER: &str = "ice3tier-internet-v1";
const ROUTES: &str = "52913";
const PRIORITY: u64 = 15913;
// TUN 默认路由消失时仍命中这个高 metric 的禁止路由。不能用无条件 prohibit 规则，
// 否则 Linux 校验新默认网关的链路可达性时也会被阻断，断线后无法重新配置物理网络。
const BLOCK: &str = "prohibit default table 52913 metric 32000 protocol 213";
const RULE: &str = "pref 15913 iif lo table 52913 protocol 213";
const LEGACY: &str = "pref 15913 iif lo fwmark 0x0/0xffffffff table 52913 protocol 213";
// 主表、优先级或防火墙被占用时不接管别人的规则。专用表不可用时暂时拒绝所有本机业务，
// 只有专用表恢复或用户明确退出才拆除。这条规则也可能影响链路配置，所以不用于正常工作。
const EMERGENCY: &str = "pref 1 iif lo prohibit protocol 213";

/// 网关转发查的专用表和它的策略规则：从虚拟网卡进来的包查这张表，表里照抄出口网卡在 main 表里的默认路由，所以转发
/// 只走指定的网卡，不管 main 表首选哪一块。转发的包做反向路径检查（rp_filter）时，内核按"从转发出去的那块网卡进来"
/// 查，也走这条规则：经非首选网卡回来的包在严格模式下照样收下。和客户端的表、优先级分开：一个节点只做一种角色，
/// 但上一次的角色可能还没清理完。
const LINE_TABLE: &str = "52911";
const LINE_PRIORITY: u64 = 15911;
const FALLBACK_METRIC: u64 = 4_294_967_295;
/// 出口网卡没有能用的默认路由时命中它：答"不可达"，不落到 main 表改走别的网卡。
const LINE_FALLBACK: &str = "unreachable default table 52911 metric 4294967295 protocol 213";

fn bypass(mark: u32) -> String {
    format!("pref 15912 iif lo fwmark {mark:#x}/0xffffffff table main protocol 213")
}

fn error(detail: impl Into<String>) -> CommandError {
    CommandError::Io { program: Program::Ip, detail: detail.into() }
}

fn run(machine: &mut impl Machine, program: Program, args: &str) -> Result<String, CommandError> {
    machine.run(program, &args.split_whitespace().map(str::to_owned).collect::<Vec<_>>(), None)
}

fn read_table(machine: &mut impl Machine) -> Result<Option<String>, CommandError> {
    match run(machine, Program::Nft, &format!("list table inet {TABLE}")) {
        Err(e) if e.says("no such file") || e.says("does not exist") => Ok(None),
        Err(e) => Err(e),
        Ok(table) => Ok(Some(table)),
    }
}

fn ours(table: &str) -> bool {
    table.lines().nth(1).is_some_and(|line| line.trim() == format!("comment \"{OWNER}\""))
}

fn current(machine: &mut impl Machine) -> Result<Option<String>, CommandError> {
    match read_table(machine)? {
        Some(table) if !ours(&table) => Err(error("nft table i3t_internet already in use")),
        other => Ok(other),
    }
}

fn client_table(table: &str) -> bool {
    table.contains("chain protect {") || table.contains("chain dns {")
}

/// 直接检查本网络命名空间中的保护链。不能仅凭配置文件或上次运行留下的标记报告已阻断。
pub fn protected(machine: &mut impl Machine) -> Result<bool, CommandError> {
    Ok(current(machine)?.is_some_and(|table| {
        table.contains("chain protect {") && table.lines().any(|line| line.contains("hook output") && line.contains("policy drop;"))
    }))
}

fn replace(machine: &mut impl Machine, rules: &str) -> Result<(), CommandError> {
    let delete = match current(machine)? {
        Some(table) if client_table(&table) != client_table(rules) => return Err(error("previous company exit role still active")),
        Some(_) => format!("delete table inet {TABLE}\n"),
        None => String::new(),
    };
    let script = format!("{delete}table inet {TABLE} {{\ncomment \"{OWNER}\"\n{rules}\n}}\n");
    machine.run(Program::Nft, &["-f".into(), "-".into()], Some(&script))?;
    Ok(())
}

// 只有当前在物理网卡上直连的私网才可能成为例外。路由失效时 nft 还会核对实际出接口。
fn local_lans(scope: &crate::ExitScope) -> Result<BTreeSet<(ipnet::Ipv4Net, String)>, CommandError> {
    let mut lans = BTreeSet::new();
    if !scope.subnets_only && scope.allow_lan {
        for link in if_addrs::get_if_addrs().map_err(|e| error(e.to_string()))? {
            let if_addrs::IfAddr::V4(addr) = link.addr else { continue };
            if !valid_interface(&link.name) || !addr.ip.is_private() {
                continue;
            }
            let Ok(net) = ipnet::Ipv4Net::with_netmask(addr.ip, addr.netmask) else { continue };
            let net = net.trunc();
            if net.network().is_private()
                && net.broadcast().is_private()
                && !scope.subnets.iter().any(|company| company.contains(&net.network()) && company.prefix_len() <= net.prefix_len())
            {
                lans.insert((net, link.name));
            }
        }
    }
    Ok(lans)
}

fn client_rules(
    mark: u32,
    scope: &crate::ExitScope,
    lans: &BTreeSet<(ipnet::Ipv4Net, String)>,
    permit: Option<(&Plan, Option<Ipv4Addr>)>,
) -> String {
    let mut allow = String::new();
    let mut redirect = String::new();
    let mut exceptions = String::new();
    // 任何允许直出的地址例外之前都要拦下未成功重定向的 DNS，包括 IPv6 DNS。
    if !scope.subnets_only || !scope.domains.is_empty() {
        exceptions.push_str("meta l4proto { udp, tcp } th dport 53 drop\n");
    }
    for net in &scope.subnets {
        exceptions.push_str(&format!("ip daddr {net} drop\n"));
    }
    for (net, device) in lans {
        exceptions.push_str(&format!("oifname \"{device}\" ip daddr {net} accept\n"));
    }
    if scope.subnets_only {
        exceptions.push_str("accept\n");
    }

    if let Some((plan, dns)) = permit {
        allow = format!("oifname \"{}\" ip saddr {} accept", plan.device, plan.own);
        if let Some(dns) = dns {
            // OUTPUT 的 oif 可能仍是重定向前的物理网卡。只有目的地址仍属本机时，
            // 才放行刚刚改送本机解析器的请求，网卡消失后不允许它落到物理网络。
            if dns == plan.own {
                allow.push_str(&format!(
                    "\n ct status dnat ip daddr {dns} fib daddr type local meta l4proto {{ udp, tcp }} th dport 53 accept"
                ));
            }
            // 包括系统解析器发往酒店 DNS 的 UDP 与 TCP 请求。保留本机 stub 和节点名解析。
            redirect = format!(
                r#"chain dns {{
 type nat hook output priority -100; policy accept;
 meta mark != {mark} ip daddr != 127.0.0.0/8 ip daddr != {} meta l4proto {{ udp, tcp }} th dport 53 dnat ip to {dns}
}}"#,
                plan.cidr
            );
        }
    }
    format!(
        r#"{redirect}
chain protect {{
 type filter hook output priority filter; policy drop;
 oifname "lo" accept
 meta mark {mark} accept
 ip protocol udp udp sport 68 udp dport 67 accept
 icmpv6 type {{ nd-router-solicit, nd-neighbor-solicit, nd-neighbor-advert }} ip6 hoplimit 255 accept
 {allow}
 {exceptions}
}}"#
    )
}

/// 客户端的阻断在本网络命名空间里的样子。巡检每一轮调用 [`Self::protect`]、[`Self::route`]、[`Self::permit`]：
/// 基础阻断不看网卡和解析器，网卡的参数错了、路由装不上，都不妨碍它；经网卡的放行只在这一轮其余各项都确认之后才加上，
/// 否则收回。
pub struct ClientRules {
    scope: crate::ExitScope,
    lans: BTreeSet<(ipnet::Ipv4Net, String)>,
    mark: u32,
    /// 上次装好之后从 nft 读回来的规范写法。读到的不一样（被别的工具删了、改了）就按基础阻断重装，放行等这一轮确认之后再加。
    table: Option<String>,
    /// 表里现在放行的网卡和解析器。
    permitted: Option<(Plan, Option<Ipv4Addr>)>,
}

impl ClientRules {
    /// `mark` 是底层 socket 的标记：带着它的包绕开阻断。
    #[must_use]
    pub const fn new(mark: u32) -> Self {
        Self {
            mark,
            table: None,
            permitted: None,
            lans: BTreeSet::new(),
            scope: crate::ExitScope { subnets_only: false, allow_lan: false, subnets: Vec::new(), domains: Vec::new() },
        }
    }

    /// 状态查询必须和上次完整安装后的内容逐项一致，不能只看默认策略。
    ///
    /// # Errors
    /// nft 表无法读取或不属于本程序。
    pub fn verified(&self, machine: &mut impl Machine) -> Result<bool, CommandError> {
        Ok(self.table.is_some() && self.table == current(machine)?)
    }

    pub fn set_scope(&mut self, scope: &crate::ExitScope) {
        if self.scope != *scope {
            self.scope.clone_from(scope);
            self.table = None;
        }
    }

    /// 基础阻断：nft 的保护链，IPv4 和 IPv6 的策略规则和禁止路由。别人占了优先级或者专用表时装紧急规则。
    /// `tunnel` 只用来认出本程序装的那条经网卡的默认路由，不装也不放行它。
    ///
    /// # Errors
    ///
    /// 任何一层没能确认。三层各自安装，一层失败不跳过另外两层。
    pub fn protect(&mut self, machine: &mut impl Machine, tunnel: Option<&Plan>) -> Result<(), CommandError> {
        let lans = local_lans(&self.scope).unwrap_or_default();
        if lans != self.lans {
            self.lans = lans;
            self.table = None;
        }
        let firewall = self.firewall(machine);
        let v4 = client_policy::secure(machine, "-4", tunnel, self);
        let v6 = client_policy::secure(machine, "-6", None, self);
        firewall.and(v4).and(v6)
    }

    fn firewall(&mut self, machine: &mut impl Machine) -> Result<(), CommandError> {
        let table = current(machine)?;
        if table.is_some() && table == self.table {
            return Ok(());
        }
        self.install(machine, None)
    }

    fn install(&mut self, machine: &mut impl Machine, permit: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        (self.table, self.permitted) = (None, None);
        replace(machine, &client_rules(self.mark, &self.scope, &self.lans, permit))?;
        self.table = Some(current(machine)?.ok_or_else(|| error("client rules missing"))?);
        self.permitted = permit.map(|(plan, dns)| (plan.clone(), dns));
        Ok(())
    }

    /// 专用表里经网卡的默认路由，缺了就装。不放行：放行之前业务包进了网卡也出不去。
    ///
    /// # Errors
    ///
    /// 网卡的名字不对，或者专用表被别人占了、路由装不上。
    pub fn route(&mut self, machine: &mut impl Machine, plan: &Plan) -> Result<(), CommandError> {
        if !crate::is_device_name(&plan.device) {
            return Err(error("invalid tun"));
        }
        client_policy::tunnel(machine, plan, self)
    }

    /// 放行经网卡的业务（`Some`，带着解析器时把本机发出的 DNS 请求改发给它），或者收回（`None`）。和表里现在的一样就不动。
    ///
    /// # Errors
    ///
    /// nft 装不上，或者装了读不回来。这时内核里可能还是原来那张表，也可能已经放行了：调用方先停止经网关收发，
    /// 下一轮的 [`Self::protect`] 不再认这张表，按不放行重装。
    pub fn permit(&mut self, machine: &mut impl Machine, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        if self.table.is_some() && self.permitted.as_ref().map(|(plan, dns)| (plan, *dns)) == tunnel {
            return Ok(());
        }
        self.install(machine, tunnel)
    }
}

fn addresses(plan: &Plan, wan: &str) -> Result<(BTreeSet<Ipv4Addr>, bool), CommandError> {
    let mut local = BTreeSet::new();
    let mut tunnel = false;
    let mut upstream = false;
    for link in if_addrs::get_if_addrs().map_err(|e| error(e.to_string()))? {
        if let std::net::IpAddr::V4(ip) = link.ip() {
            local.insert(ip);
            tunnel |= link.name == plan.device && ip == plan.own;
            upstream |= link.name == wan && !ip.is_unspecified();
        }
    }
    if !tunnel {
        return Err(error("missing gateway address on tunnel"));
    }
    Ok((local, upstream))
}

fn forwarding_enabled() -> Result<(), CommandError> {
    if std::fs::read_to_string("/proc/sys/net/ipv4/ip_forward").map_err(|e| error(e.to_string()))?.trim() != "1" {
        return Err(error("Linux gateway requires net.ipv4.ip_forward=1"));
    }
    Ok(())
}

fn listed(machine: &mut impl Machine, args: &str) -> Result<Vec<serde_json::Value>, CommandError> {
    serde_json::from_str(&run(machine, Program::Ip, args)?).map_err(|e| error(e.to_string()))
}

fn metric(entry: &serde_json::Value) -> u64 {
    entry["metric"].as_u64().unwrap_or(0)
}

fn flagged(entry: &serde_json::Value, flag: &str) -> bool {
    entry["flags"].as_array().is_some_and(|flags| flags.iter().any(|f| f == flag))
}

fn by_us(entry: &serde_json::Value) -> bool {
    entry["protocol"] == "213" || entry["protocol"] == 213
}

fn line_table(entry: &serde_json::Value) -> bool {
    entry["table"] == LINE_TABLE || entry["table"] == 52911
}

/// 出口网卡上的一条默认路由，照抄进专用表。`mtu` 是路由上设的 MTU（比如上级链路比网卡小）：转发的包按它发
/// "需要分片"，丢了它，大包会在上游被丢掉、没有人告诉客户端。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Uplink {
    via: Option<Ipv4Addr>,
    metric: u64,
    onlink: bool,
    mtu: Option<u64>,
}

impl Uplink {
    /// `ip route` 输出里的一条。只认单一下一跳的 IPv4 单播默认路由，`dev` 是要求的网卡（main 表按网卡查时不写它）。
    fn of(entry: &serde_json::Value, dev: Option<&str>) -> Option<Self> {
        if entry["dst"] != "default"
            || entry.get("type").is_some_and(|kind| kind != "unicast")
            || entry.get("nexthops").is_some()
            || entry.get("via").is_some()
            || dev.is_some_and(|dev| entry["dev"] != dev)
        {
            return None;
        }
        let via = match entry.get("gateway") {
            None => None,
            Some(gateway) => Some(gateway.as_str()?.parse().ok()?),
        };
        let mtu = entry["metrics"].as_array().and_then(|metrics| metrics.iter().find_map(|metric| metric["mtu"].as_u64()));
        Some(Self { via, metric: metric(entry), onlink: flagged(entry, "onlink"), mtu })
    }

    fn spec(&self, interface: &str) -> String {
        let via = self.via.map(|ip| format!(" via {ip}")).unwrap_or_default();
        let onlink = if self.onlink { " onlink" } else { "" };
        let mtu = self.mtu.map(|mtu| format!(" mtu {mtu}")).unwrap_or_default();
        format!("default{via} dev {interface}{onlink} metric {}{mtu} table {LINE_TABLE} protocol 213", self.metric)
    }
}

/// 出口网卡在 main 表里能用的默认路由：链路通着（没有 `linkdown`），同一个 metric 只取第一条（专用表里一个 metric
/// 只能有一条）。多下一跳的、下一跳是 IPv6 地址的不支持。网卡不在时报错。
fn uplinks(machine: &mut impl Machine, interface: &str) -> Result<Vec<Uplink>, CommandError> {
    let mut found: Vec<Uplink> = Vec::new();
    for entry in listed(machine, &format!("-j -4 route show table main dev {interface}"))? {
        if flagged(&entry, "linkdown") || flagged(&entry, "dead") {
            continue;
        }
        if let Some(uplink) = Uplink::of(&entry, None)
            && found.iter().all(|other| other.metric != uplink.metric)
        {
            found.push(uplink);
        }
    }
    Ok(found)
}

/// 专用表里的路由。一条路由也没有过的表，内核答"不存在"：当作空的。只列这一张表，主机上有完整路由表时也不慢。
fn line_routes(machine: &mut impl Machine) -> Result<Vec<serde_json::Value>, CommandError> {
    match listed(machine, &format!("-j -4 route show table {LINE_TABLE}")) {
        Err(e) if e.says("table does not exist") => Ok(Vec::new()),
        listed => listed,
    }
}

/// 本程序的策略规则：优先级 15911、协议号 213、只按进来的网卡选、查专用表。
fn our_rule(rule: &serde_json::Value) -> bool {
    rule["priority"] == LINE_PRIORITY
        && line_table(rule)
        && by_us(rule)
        && rule["src"] == "all"
        && rule["iif"].as_str().is_some_and(crate::is_device_name)
        && rule.as_object().is_some_and(|fields| {
            fields.keys().all(|key| matches!(key.as_str(), "priority" | "src" | "iif" | "iif_detached" | "table" | "protocol"))
        })
}

/// ip rule del 只比较指定的字段。相同协议、表、优先级和 iif 的外部规则如果多了 fwmark 等条件，
/// 而且排在自有规则之前，删除命令会先删掉它。此时保留这条自有规则，报告清理未完成。
fn ambiguous_removal(earlier: &[serde_json::Value], target: &serde_json::Value, ours: impl Fn(&serde_json::Value) -> bool) -> bool {
    let table = |entry: &serde_json::Value| match &entry["table"] {
        serde_json::Value::String(name) if name == "main" => Some(254),
        serde_json::Value::String(name) => name.parse::<u64>().ok(),
        number => number.as_u64(),
    };
    earlier.iter().any(|entry| {
        !ours(entry)
            && by_us(entry)
            && entry["priority"] == target["priority"]
            && entry["iif"] == target["iif"]
            && table(entry) == table(target)
            && entry["action"] == target["action"]
            && (target.get("dst").is_none() || (entry["dst"] == target["dst"] && entry["dstlen"] == target["dstlen"]))
    })
}

/// 删掉本程序的一条规则的参数。带着协议号：同一个优先级、同一块网卡、同一张表上还有别人的规则时，内核只删本程序的。
fn rule_removal(rule: &serde_json::Value) -> String {
    let iif = rule["iif"].as_str().map(|iif| format!(" iif {iif}")).unwrap_or_default();
    format!("-4 rule del pref {LINE_PRIORITY}{iif} table {LINE_TABLE} protocol 213")
}

fn line_fallback(entry: &serde_json::Value) -> bool {
    entry["type"] == "unreachable" && entry["dst"] == "default" && metric(entry) == FALLBACK_METRIC
}

fn our_route(entry: &serde_json::Value) -> bool {
    by_us(entry) && (line_fallback(entry) || (entry["dev"].as_str().is_some_and(valid_interface) && Uplink::of(entry, None).is_some()))
}

/// 删掉专用表里本程序的一条路由的参数。带着协议号，理由同上。
fn route_removal(entry: &serde_json::Value) -> Option<String> {
    let dst = entry["dst"].as_str()?;
    let kind = entry["type"].as_str().map(|kind| format!("{kind} ")).unwrap_or_default();
    let via = entry["gateway"].as_str().map(|ip| format!(" via {ip}")).unwrap_or_default();
    let dev = entry["dev"].as_str().map(|dev| format!(" dev {dev}")).unwrap_or_default();
    Some(format!("-4 route del {kind}{dst}{via}{dev} metric {} table {LINE_TABLE} protocol 213", metric(entry)))
}

/// 让转发只走出口网卡：专用表正好是 `uplinks` 加上兜底的那一条，规则把从虚拟网卡 `device` 进来的包送进这张表。
///
/// 先看有没有冲突，再写：别人的规则查这张表（或者占着这个优先级）、别人的路由在这张表里，表里写进去的路由就会影响
/// 别人的流量——网关本机的流量可能从别的网卡出去，兜底那一条还会让它不可达。有冲突时一样都不写，已经写了的
/// （冲突是后来才有的）全部撤掉，报错，转发暂停。
///
/// 没有冲突时先装兜底，再换上要的路由，再删多余的：表里任何时候都有兜底，从虚拟网卡进来的包不会落到 main 表、
/// 改走别的网卡。最后是规则：虚拟网卡换了名字留下的旧规则删掉，缺了就加。
fn steer(
    machine: &mut impl Machine,
    interface: &str,
    device: &str,
    uplinks: &[Uplink],
    rules: &[serde_json::Value],
) -> Result<(), CommandError> {
    let existing = line_routes(machine)?;
    let related: Vec<&serde_json::Value> = rules.iter().filter(|rule| rule["priority"] == LINE_PRIORITY || line_table(rule)).collect();
    if !related.iter().all(|rule| our_rule(rule)) || !existing.iter().all(our_route) {
        let conflict = error(format!("rule priority {LINE_PRIORITY} or route table {LINE_TABLE} already in use"));
        return remove_steering(machine).and(Err(conflict));
    }
    if !existing.iter().any(line_fallback) {
        run(machine, Program::Ip, &format!("-4 route replace {LINE_FALLBACK}"))?;
    }
    let present: Vec<Uplink> = existing.iter().filter_map(|entry| Uplink::of(entry, Some(interface))).collect();
    for uplink in uplinks.iter().filter(|uplink| !present.contains(uplink)) {
        run(machine, Program::Ip, &format!("-4 route replace {}", uplink.spec(interface)))?;
    }
    for entry in existing.iter().filter(|entry| !line_fallback(entry)) {
        let wanted = Uplink::of(entry, Some(interface)).is_some_and(|uplink| uplinks.contains(&uplink));
        // 同一个 metric 的已经被上面的 `replace` 换掉了。
        let replaced = Uplink::of(entry, None).is_some_and(|old| uplinks.iter().any(|uplink| uplink.metric == old.metric));
        if !wanted && !replaced {
            let removal = route_removal(entry).ok_or_else(|| error(format!("unexpected route in table {LINE_TABLE}")))?;
            run(machine, Program::Ip, &removal)?;
        }
    }
    let mut present = false;
    for rule in related {
        if rule["iif"] == device && !present {
            present = true;
        } else {
            run(machine, Program::Ip, &rule_removal(rule))?;
        }
    }
    if !present {
        run(machine, Program::Ip, &format!("-4 rule add pref {LINE_PRIORITY} iif {device} table {LINE_TABLE} protocol 213"))?;
    }
    Ok(())
}

/// 拆掉网关的选路：本程序的策略规则和专用表里本程序的路由，别人的不碰。一层出错也接着拆另一层，返回第一个错误。
fn remove_steering(machine: &mut impl Machine) -> Result<(), CommandError> {
    let mut result = Ok(());
    match listed(machine, "-j -4 rule show") {
        Ok(rules) => {
            for (pos, rule) in rules.iter().enumerate().filter(|(_, rule)| our_rule(rule)) {
                if ambiguous_removal(&rules[..pos], rule, our_rule) {
                    result = result.and(Err(error(format!("ambiguous gateway rule at priority {LINE_PRIORITY}"))));
                } else {
                    result = result.and(run(machine, Program::Ip, &rule_removal(rule)).map(|_| ()));
                }
            }
        }
        Err(e) => result = Err(e),
    }
    match line_routes(machine) {
        Ok(routes) => {
            for removal in routes.iter().filter(|entry| our_route(entry)).filter_map(route_removal) {
                result = result.and(run(machine, Program::Ip, &removal).map(|_| ()));
            }
        }
        Err(e) => result = result.and(Err(e)),
    }
    result
}

/// 网关每次巡检都核实共享防火墙、TUN 和本机地址，再分别判断公网和每个公司网段。
/// 上游断开、网卡暂时消失或主表缺路由时只暂停对应路径，下一次巡检自动恢复。
pub struct Forwarding {
    plan: Plan,
    interface: String,
    subnets: Vec<Ipv4Net>,
    lan: BTreeSet<(Ipv4Net, String)>,
    /// 上次装好之后从 nft 读回来的规范写法。读到的和它不一样（被别的工具删了、改了）就重装。
    rules: Option<String>,
}

impl Forwarding {
    /// # Errors
    ///
    /// 出口网卡或虚拟网卡的名字不合法。
    pub fn new(plan: &Plan, interface: &str) -> Result<Self, CommandError> {
        if !valid_interface(interface) || !crate::is_device_name(&plan.device) {
            return Err(error("invalid gateway interface"));
        }
        Ok(Self { plan: plan.clone(), interface: interface.to_owned(), subnets: Vec::new(), lan: BTreeSet::new(), rules: None })
    }

    /// 修改公司网段。收窄范围在引擎收到 netmap 时立刻生效，扩展则等下一次巡检核实。
    ///
    /// # Errors
    ///
    /// 网段不在 RFC 1918 内、非规范网段或与覆盖网重叠。
    pub fn set_subnets(&mut self, subnets: &[Ipv4Net]) -> Result<(), CommandError> {
        if !subnets.iter().all(|net| i3t_model::netmap::valid_company_subnet(*net, self.plan.cidr)) {
            return Err(error("invalid company subnet"));
        }
        let mut subnets = subnets.to_vec();
        subnets.sort_unstable();
        subnets.dedup();
        if subnets != self.subnets {
            self.subnets = subnets;
            self.rules = None;
        }
        Ok(())
    }

    fn script(&self) -> String {
        use std::fmt::Write;
        let (device, interface, own, cidr) = (&self.plan.device, &self.interface, self.plan.own, self.plan.cidr);
        let mut requests = String::new();
        let mut replies = String::new();
        // 回包按连接原来的目的地址认，兼容来自中间路由器的 ICMP 差错。
        for (subnet, outgoing) in &self.lan {
            // 防止两个巡检之间外部策略把内网包送到未核实的出口。
            let _ = writeln!(
                requests,
                r#" iifname "{device}" oifname "{outgoing}" ip saddr {cidr} ip daddr {subnet} ct state {{ new, established, related }} accept"#
            );
            let _ = writeln!(
                replies,
                r#" oifname "{device}" ip daddr {cidr} ct original ip daddr {subnet} ct state {{ established, related }} accept"#
            );
        }
        // 仅授权的内网可走 main。对外网和内网都做出接口伪装，不要求公司路由器认识覆盖网。
        format!(
            r#"chain input {{
 type filter hook input priority filter; policy accept;
 iifname "{device}" ip daddr != {own} drop
}}
chain forward {{
 type filter hook forward priority filter; policy accept;
 iifname "{device}" ct status dnat drop
 iifname "{device}" oifname "{device}" drop
{requests} iifname "{device}" ip daddr {{ 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 }} drop
 iifname "{device}" oifname "{interface}" ip saddr {cidr} ct state {{ new, established, related }} accept
 iifname "{device}" drop
{replies} iifname "{interface}" oifname "{device}" ip daddr {cidr} ct state {{ established, related }} accept
 oifname "{device}" drop
}}
chain translate {{
 type nat hook postrouting priority 100; policy accept;
 iifname "{device}" ip saddr {cidr} masquerade
}}"#
        )
    }

    fn paths(&mut self, machine: &mut impl Machine) -> Result<(bool, Vec<Ipv4Net>), CommandError> {
        let rules = listed(machine, "-j -4 rule show")?;
        let available = subnets::available(machine, &self.subnets, &rules, &self.plan);
        // 出口网卡消失也保留不可达兜底。专用表冲突时不能动它，但公司网段完全不需要这张表。
        let upstream = uplinks(machine, &self.interface);
        let wan = steer(machine, &self.interface, &self.plan.device, upstream.as_deref().unwrap_or_default(), &rules);
        let lan = subnets::reconcile(machine, &rules, &self.plan.device, &self.subnets);
        // 初次启用就发现全部路径存在资源冲突，不安装防火墙，不改动其他程序在使用的资源。
        if self.rules.is_none()
            && (lan.is_err() || self.subnets.is_empty())
            && let Err(e) = wan
        {
            return Err(e);
        }
        let wan = match wan.and(upstream) {
            Ok(routes) => !routes.is_empty(),
            Err(error) => {
                tracing::warn!(%error, "公网出口不可用");
                false
            }
        };
        let routes = match lan.and(available) {
            Ok(nets) => nets,
            Err(error) => {
                tracing::warn!(%error, "公司内网选路不可用");
                BTreeSet::new()
            }
        };
        if self.lan != routes {
            self.lan = routes;
            self.rules = None;
        }
        let mut subnets: Vec<_> = self.lan.iter().map(|&(net, _)| net).collect();
        subnets.dedup();
        Ok((wan, subnets))
    }

    /// 公共条件通过才返回本轮结果。出口断开或部分公司网段没有路由时，其余路径继续转发。
    ///
    /// # Errors
    ///
    /// 客户端阻断仍在、系统资源冲突、规则无法核实、没有打开内核转发或虚拟 IP 不在本机。
    pub fn reconcile(&mut self, machine: &mut impl Machine) -> Result<Arc<GatewayPaths>, CommandError> {
        let table = current(machine)?;
        if table.as_deref().is_some_and(client_table) {
            return Err(error("client protection still active"));
        }
        let (wan, subnets) = self.paths(machine)?;
        if table.is_none() || table != self.rules {
            self.rules = None;
            replace(machine, &self.script())?;
            self.rules = Some(current(machine)?.ok_or_else(|| error("gateway rules missing"))?);
        }
        forwarding_enabled()?;
        let (local, has_address) = addresses(&self.plan, &self.interface)?;
        Ok(Arc::new(GatewayPaths { wan: wan && has_address, subnets, local, interface: self.interface.clone() }))
    }
}

/// 首次选择前只读探测清理所需的工具和内核接口。已有保护的恢复不经过这里，缺一项也要装其余各层。
///
/// # Errors
///
/// 无法查询 nft 表或任一地址族的策略规则和路由。
pub fn preflight(machine: &mut impl Machine, mark: u32) -> Result<(), CommandError> {
    if current(machine)?.is_some_and(|table| !client_table(&table)) {
        return Err(error("gateway policy still active"));
    }
    for family in ["-4", "-6"] {
        client_policy::inspect(machine, family, None, mark)?;
    }
    Ok(())
}

fn remove_table(machine: &mut impl Machine, client: bool) -> Result<(), CommandError> {
    if read_table(machine)?.is_some_and(|table| ours(&table) && client_table(&table) == client) {
        run(machine, Program::Nft, &format!("delete table inet {TABLE}"))?;
    }
    Ok(())
}

/// 显式关闭逐层尝试清理，保留第一个错误供调用者重试。网关清理绝不拆客户端阻断。
///
/// # Errors
///
/// 任意一层无法核实或删除。
pub fn disable(machine: &mut impl Machine, client_mark: Option<u32>) -> Result<(), CommandError> {
    let Some(mark) = client_mark else {
        let table = remove_table(machine, false);
        return table.and(remove_steering(machine)).and(subnets::remove(machine));
    };
    let v4 = client_policy::remove(machine, "-4", mark);
    let v6 = client_policy::remove(machine, "-6", mark);
    let firewall = remove_table(machine, true);
    v4.and(v6).and(firewall)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct System {
        nft: String,
        rules: Option<String>,
        routes: Option<String>,
        mutations: Vec<String>,
        missing: Option<Program>,
        fail_v4: bool,
    }

    impl Machine for System {
        fn run(&mut self, program: Program, args: &[String], input: Option<&str>) -> Result<String, CommandError> {
            let cmd = args.join(" ");
            if self.missing == Some(program) {
                return Err(CommandError::Missing(program));
            }
            if self.fail_v4 && cmd == "-j -4 rule show" {
                return Err(error("IPv4 unavailable"));
            }
            match (program, cmd.as_str()) {
                (Program::Ip, "-j -4 rule show") => Ok(self.rules.clone().unwrap_or_else(|| "[]".into())),
                (Program::Ip, "-j -4 route show table all") => Ok(self.routes.clone().unwrap_or_else(|| "[]".into())),
                (Program::Ip, "-j -6 rule show") if self.fail_v4 => {
                    Ok(r#"[{"priority":1,"action":"prohibit","iif":"lo","src":"all","protocol":213}]"#.into())
                }
                (Program::Ip, "-j -6 rule show" | "-j -6 route show table all") => Ok("[]".into()),
                (Program::Ip, "-j -4 route show table 52911") => {
                    Err(CommandError::Failed { program, status: Some(2), detail: "Error: ipv4: FIB table does not exist.".into() })
                }
                (Program::Nft, "list table inet i3t_internet") => Ok(self.nft.clone()),
                (Program::Nft, "-f -") if input.is_some() => Err(error("failure while replacing nft rules")),
                _ => {
                    self.mutations.push(cmd);
                    Ok(String::new())
                }
            }
        }
    }

    fn our_table() -> String {
        format!(
            "table inet {TABLE} {{\n comment \"{OWNER}\"\n chain protect {{\n type filter hook output priority filter; policy drop;\n }}\n}}"
        )
    }

    /// 网关这边的 nft：记下装了几次，表的内容就是装进去的那一份。`ip` 命令列出来的都是空的，也就是出口网卡没有默认路由。
    #[derive(Default)]
    struct Kernel {
        table: Option<String>,
        installs: usize,
    }

    impl Machine for Kernel {
        fn run(&mut self, program: Program, args: &[String], input: Option<&str>) -> Result<String, CommandError> {
            match (program, args.join(" ").as_str(), input) {
                (Program::Nft, "list table inet i3t_internet", _) => self.table.clone().ok_or_else(|| CommandError::Failed {
                    program,
                    status: Some(1),
                    detail: "Error: No such file or directory".to_owned(),
                }),
                (Program::Nft, "-f -", Some(script)) => {
                    self.installs += 1;
                    self.table = Some(script.lines().filter(|line| !line.starts_with("delete table")).collect::<Vec<_>>().join("\n"));
                    Ok(String::new())
                }
                (Program::Ip, args, _) if args.starts_with("-j ") => Ok("[]".to_owned()),
                _ => Ok(String::new()),
            }
        }
    }

    /// 网关这边的选路：`main` 是 main 表里出口网卡 `up1` 上的路由，`table` 是专用表，`rules` 是策略规则，
    /// 都是 `ip -j` 答的样子。改东西的命令只记下来。
    #[derive(Default)]
    struct Routing {
        main: &'static str,
        lan: &'static str,
        table: &'static str,
        rules: &'static str,
        missing: bool,
        commands: Vec<String>,
    }

    impl Machine for Routing {
        fn run(&mut self, program: Program, args: &[String], _: Option<&str>) -> Result<String, CommandError> {
            let cmd = args.join(" ");
            let or_empty = |listed: &str| if listed.is_empty() { "[]".to_owned() } else { listed.to_owned() };
            match (program, cmd.as_str()) {
                (Program::Ip, "-j -4 route show table main dev up1") if self.missing => {
                    Err(CommandError::Failed { program, status: Some(1), detail: "Cannot find device \"up1\"".to_owned() })
                }
                (Program::Ip, "-j -4 route show table main dev up1") => Ok(or_empty(self.main)),
                (Program::Ip, "-j -4 route show table main") => Ok(or_empty(self.lan)),
                (Program::Ip, "-j -4 route show table 52911") if self.table.is_empty() => Err(CommandError::Failed {
                    program,
                    status: Some(2),
                    detail: "Error: ipv4: FIB table does not exist.\nDump terminated".to_owned(),
                }),
                (Program::Ip, "-j -4 route show table 52911") => Ok(self.table.to_owned()),
                (Program::Ip, "-j -4 rule show") => Ok(or_empty(self.rules)),
                (Program::Nft, "list table inet i3t_internet") => {
                    Err(CommandError::Failed { program, status: Some(1), detail: "Error: No such file or directory".to_owned() })
                }
                _ => {
                    self.commands.push(cmd);
                    Ok(String::new())
                }
            }
        }
    }

    impl Routing {
        fn steer(&mut self) -> Result<(), CommandError> {
            let uplinks = uplinks(self, "up1");
            let rules = listed(self, "-j -4 rule show")?;
            let steered = steer(self, "up1", "i3t0", uplinks.as_deref().unwrap_or_default(), &rules);
            uplinks?;
            steered
        }
    }

    const UP1: &str = r#"[{"dst":"default","gateway":"12.0.0.1","protocol":"dhcp","prefsrc":"12.0.0.2","metric":50,"flags":[]},
        {"dst":"default","gateway":"12.0.0.9","metric":60,"flags":["onlink"]},
        {"dst":"default","gateway":"12.0.0.7","metric":65,"flags":["linkdown"]},
        {"dst":"default","nexthops":[{"gateway":"12.0.0.3","dev":"up1"}],"metric":66,"flags":[]},
        {"dst":"default","gateway":"12.0.0.8","metric":50,"flags":[]},
        {"dst":"12.0.0.0/30","protocol":"kernel","scope":"link","prefsrc":"12.0.0.2","flags":[]}]"#;
    const STEERED: &str = r#"[{"dst":"default","gateway":"12.0.0.1","dev":"up1","table":"52911","protocol":"213","metric":50,"flags":[]},
        {"dst":"default","gateway":"12.0.0.9","dev":"up1","table":"52911","protocol":"213","metric":60,"flags":["onlink"]},
        {"type":"unreachable","dst":"default","table":"52911","protocol":"213","metric":4294967295,"flags":[]}]"#;
    const RULE_I3T0: &str = r#"[{"priority":0,"src":"all","table":"local"},
        {"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"213"},
        {"priority":32766,"src":"all","table":"main"}]"#;
    /// 撤掉 [`STEERED`] 和 [`RULE_I3T0`] 里本程序的东西：每条都带着协议号。
    const WITHDRAWN: [&str; 4] = [
        "-4 rule del pref 15911 iif i3t0 table 52911 protocol 213",
        "-4 route del default via 12.0.0.1 dev up1 metric 50 table 52911 protocol 213",
        "-4 route del default via 12.0.0.9 dev up1 metric 60 table 52911 protocol 213",
        "-4 route del unreachable default metric 4294967295 table 52911 protocol 213",
    ];

    /// 从虚拟网卡进来的包只走出口网卡：专用表照抄它在 main 表里能用的默认路由（链路断了的、多下一跳的不抄，同一个 metric
    /// 只抄第一条，路由上设的 MTU 一起抄），加上兜底；规则把从虚拟网卡进来的包送进这张表。对上了就不动，DHCP 换了网关、
    /// 改了 MTU 就跟着换。
    #[test]
    fn forwarding_follows_the_chosen_interface_and_only_it() {
        let mut fresh = Routing { main: UP1, ..Routing::default() };
        fresh.steer().unwrap();
        assert_eq!(
            fresh.commands,
            [
                format!("-4 route replace {LINE_FALLBACK}"),
                "-4 route replace default via 12.0.0.1 dev up1 metric 50 table 52911 protocol 213".to_owned(),
                "-4 route replace default via 12.0.0.9 dev up1 onlink metric 60 table 52911 protocol 213".to_owned(),
                "-4 rule add pref 15911 iif i3t0 table 52911 protocol 213".to_owned(),
            ]
        );
        let mut steady = Routing { main: UP1, table: STEERED, rules: RULE_I3T0, ..Routing::default() };
        steady.steer().unwrap();
        assert!(steady.commands.is_empty(), "{:?}", steady.commands);

        let renewed = r#"[{"dst":"default","gateway":"12.0.0.5","metric":50,"flags":[]}]"#;
        let mut moved = Routing { main: renewed, table: STEERED, rules: RULE_I3T0, ..Routing::default() };
        moved.steer().unwrap();
        assert_eq!(
            moved.commands,
            [
                "-4 route replace default via 12.0.0.5 dev up1 metric 50 table 52911 protocol 213",
                "-4 route del default via 12.0.0.9 dev up1 metric 60 table 52911 protocol 213",
            ]
        );

        let limited = r#"[{"dst":"default","gateway":"12.0.0.1","metric":50,"flags":[],"metrics":[{"mtu":1050}]},
            {"dst":"default","gateway":"12.0.0.9","metric":60,"flags":["onlink"]}]"#;
        let mut mtu = Routing { main: limited, table: STEERED, rules: RULE_I3T0, ..Routing::default() };
        mtu.steer().unwrap();
        assert_eq!(mtu.commands, ["-4 route replace default via 12.0.0.1 dev up1 metric 50 mtu 1050 table 52911 protocol 213"]);
        let copied = r#"[{"dst":"default","gateway":"12.0.0.1","dev":"up1","table":"52911","protocol":"213","metric":50,"flags":[],"metrics":[{"mtu":1050}]},
            {"dst":"default","gateway":"12.0.0.9","dev":"up1","table":"52911","protocol":"213","metric":60,"flags":["onlink"]},
            {"type":"unreachable","dst":"default","table":"52911","protocol":"213","metric":4294967295,"flags":[]}]"#;
        let mut kept = Routing { main: limited, table: copied, rules: RULE_I3T0, ..Routing::default() };
        kept.steer().unwrap();
        assert!(kept.commands.is_empty(), "{:?}", kept.commands);

        // 虚拟网卡换了名字：旧的规则换成新的。
        let renamed = r#"[{"priority":15911,"src":"all","iif":"i3t1","table":"52911","protocol":"213"}]"#;
        let mut rule = Routing { main: UP1, table: STEERED, rules: renamed, ..Routing::default() };
        rule.steer().unwrap();
        assert_eq!(
            rule.commands,
            ["-4 rule del pref 15911 iif i3t1 table 52911 protocol 213", "-4 rule add pref 15911 iif i3t0 table 52911 protocol 213"]
        );
    }

    /// 出口网卡不在（PPPoE 重拨）或者没有能用的默认路由：专用表里只剩兜底，规则照样装着，包不会落到 main 表；报告不能转发。
    #[test]
    fn without_an_uplink_only_the_fallback_is_left() {
        let mut gone = Routing { missing: true, table: STEERED, rules: RULE_I3T0, ..Routing::default() };
        assert!(gone.steer().unwrap_err().to_string().contains("Cannot find device"));
        assert_eq!(gone.commands, &WITHDRAWN[1..3]);
        let mut down =
            Routing { main: r#"[{"dst":"default","gateway":"12.0.0.1","metric":50,"flags":["linkdown"]}]"#, ..Routing::default() };
        assert!(uplinks(&mut down, "up1").unwrap().is_empty());
    }

    /// 别人的规则查专用表、占着优先级，或者别人的路由在专用表里：一样都不写（专用表里有了路由，别人查它的规则就会把
    /// 网关本机的流量送到出口网卡上），已经写了的全部撤掉，报错。撤的时候、平常拆的时候都只拆本程序的：删除带着协议号，
    /// 同一个优先级、网卡和表上排在前面的别人的规则不会被删掉。
    #[test]
    fn foreign_routes_and_rules_are_left_alone() {
        // 别人的规则查着一张空的专用表：什么都不写，本机流量照旧走 main 表。
        let looking = r#"[{"priority":100,"src":"all","table":"52911"}]"#;
        let mut untouched = Routing { main: UP1, rules: looking, ..Routing::default() };
        assert!(untouched.steer().unwrap_err().to_string().contains("52911"));
        assert!(untouched.commands.is_empty(), "{:?}", untouched.commands);

        let foreign_route =
            r#"[{"dst":"default","gateway":"12.0.0.1","dev":"up1","table":"52911","protocol":"static","metric":50,"flags":[]}]"#;
        let mut taken = Routing { main: UP1, table: foreign_route, rules: RULE_I3T0, ..Routing::default() };
        assert!(taken.steer().unwrap_err().to_string().contains("52911"));
        assert_eq!(taken.commands, &WITHDRAWN[..1], "撤掉本程序的规则，别人的路由不碰");

        for foreign in [
            r#"{"priority":15911,"src":"all","table":"main"}"#,
            r#"{"priority":100,"src":"all","table":"52911"}"#,
            r#"{"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"static","fwmark":"0x1"}"#,
            r#"{"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"static"}"#,
        ] {
            // 别人的规则排在本程序的前面。
            let rules: &'static str =
                Box::leak(format!(r#"[{foreign},{{"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"213"}}]"#).into());
            let mut conflict = Routing { main: UP1, table: STEERED, rules, ..Routing::default() };
            assert!(conflict.steer().unwrap_err().to_string().contains("15911"), "{rules}");
            assert_eq!(conflict.commands, WITHDRAWN, "{rules}");
            let mut leaving = Routing { table: STEERED, rules, ..Routing::default() };
            disable(&mut leaving, None).unwrap();
            assert_eq!(leaving.commands, WITHDRAWN, "{rules}");
        }
    }

    #[test]
    fn cleanup_refuses_ambiguous_removals_but_still_cleans_other_layers() {
        let mut kernel = Routing {
            table: STEERED,
            rules: r#"[
                {"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"213","fwmark":"0x1"},
                {"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"213"},
                {"priority":15910,"src":"all","dst":"192.168.1.10","iif":"i3t0","action":"unreachable","protocol":213,"fwmark":"0x1"},
                {"priority":15910,"src":"all","dst":"192.168.1.10","iif":"i3t0","action":"unreachable","protocol":213}
            ]"#,
            ..Routing::default()
        };
        assert!(disable(&mut kernel, None).unwrap_err().to_string().contains("ambiguous"));
        assert_eq!(kernel.commands, WITHDRAWN[1..]);
    }

    const LAN_ROUTES: &str = r#"[
        {"dst":"default","dev":"up1"},{"dst":"0.0.0.0/0","dev":"up1"},
        {"dst":"192.168.1.0/24","dev":"office"},{"dst":"192.168.2.0/24","dev":"lan1","flags":["linkdown"]},
        {"dst":"192.168.3.0/24","dev":"i3t0"},{"dst":"192.168.4.2","dev":"office"},
        {"dst":"192.168.5.0/24","dev":"lo"},{"dst":"192.168.6.0/24","dev":"office","type":"unreachable"}
    ]"#;

    #[test]
    fn subnet_routes_and_wan_are_checked_independently() {
        let plan = Plan { device: "i3t0".to_owned(), own: Ipv4Addr::new(10, 66, 0, 1), cidr: "10.66.0.0/16".parse().unwrap() };
        let mut forwarding = Forwarding::new(&plan, "up1").unwrap();
        for bad in ["10.0.0.0/8", "192.168.1.3/24", "127.0.0.1/32", "11.2.0.0/16", "169.254.169.254/32"] {
            assert!(forwarding.set_subnets(&[bad.parse().unwrap()]).is_err(), "{bad}");
        }
        let subnet = "192.168.0.0/16".parse().unwrap();
        forwarding.set_subnets(&[subnet, subnet]).unwrap();
        let expected = vec!["192.168.1.0/24".parse().unwrap(), "192.168.4.2/32".parse().unwrap()];
        let mut kernel = Routing { missing: true, lan: LAN_ROUTES, ..Routing::default() };
        assert_eq!(forwarding.paths(&mut kernel).unwrap(), (false, expected.clone()));
        assert!(kernel.commands.ends_with(&[
            "-4 rule add pref 15910 iif i3t0 to 192.168.0.0/16 unreachable protocol 213".into(),
            "-4 rule add pref 15909 iif i3t0 to 192.168.0.0/16 table main suppress_prefixlength 0 protocol 213".into(),
        ]));
        assert!(forwarding.script().contains("ct original ip daddr 192.168.1.0/24"));
        assert!(forwarding.script().contains(r#"oifname "office" ip saddr 10.66.0.0/16 ip daddr 192.168.1.0/24"#));
        assert!(forwarding.script().contains(r#"iifname "i3t0" ip saddr 10.66.0.0/16 masquerade"#));
        // 外部规则引用空公网表：不写专用表，但内网仍走 main。
        let mut occupied =
            Routing { main: UP1, rules: r#"[{"priority":100,"src":"192.0.2.1","table":"52911"}]"#, lan: LAN_ROUTES, ..Routing::default() };
        assert_eq!(forwarding.paths(&mut occupied).unwrap(), (false, expected));
        assert!(occupied.commands.iter().all(|cmd| !cmd.contains("52911")));
        let mut earlier = Routing {
            main: UP1,
            rules: r#"[{"priority":100,"src":"10.66.0.0","srclen":16,"table":"100"}]"#,
            lan: LAN_ROUTES,
            ..Routing::default()
        };
        assert_eq!(forwarding.paths(&mut earlier).unwrap().1, Vec::<Ipv4Net>::new());
        assert!(!forwarding.script().contains(r#"oifname "office""#));
        // 相同优先级的非本程序内网规则，既不接管也不妨碍公网。
        let mut foreign = Routing {
            main: UP1,
            rules: r#"[{"priority":15909,"src":"all","table":"main","protocol":"static"}]"#,
            lan: LAN_ROUTES,
            ..Routing::default()
        };
        assert_eq!(forwarding.paths(&mut foreign).unwrap(), (true, Vec::new()));
        assert!(foreign.commands.iter().all(|cmd| !cmd.contains("15909") && !cmd.contains("15910")));
        forwarding.set_subnets(&[]).unwrap();
        let mut blocked = Routing { main: UP1, rules: occupied.rules, ..Routing::default() };
        assert!(forwarding.reconcile(&mut blocked).unwrap_err().to_string().contains("52911"));
        assert!(blocked.commands.is_empty(), "一开始所有启用的路径都冲突，不能改动防火墙");
    }

    #[test]
    fn company_rule_identity_survives_detach_and_only_owned_rules_are_removed() {
        let rules = r#"[
            {"priority":15909,"src":"all","dst":"192.168.41.0","dstlen":24,"iif":"i3t0","table":"main","suppress_prefixlen":0,"protocol":"213"},
            {"priority":15910,"src":"all","dst":"192.168.41.0","dstlen":24,"iif":"i3t0","action":"unreachable","protocol":"213"}
        ]"#;
        let mut kernel = Routing { rules, ..Routing::default() };
        let snapshot = listed(&mut kernel, "-j -4 rule show").unwrap();
        subnets::reconcile(&mut kernel, &snapshot, "i3t0", &["192.168.41.0/24".parse().unwrap()]).unwrap();
        assert!(kernel.commands.is_empty());
        kernel.rules = r#"[
            {"priority":15909,"src":"all","dst":"192.168.41.0","dstlen":24,"iif":"i3t0","table":"main","suppress_prefixlen":0,"protocol":"213","iif_detached":null},
            {"priority":15910,"src":"all","dst":"192.168.41.0","dstlen":24,"iif":"i3t0","action":"unreachable","protocol":"213","iif_detached":null},
            {"priority":15910,"src":"all","dst":"192.168.42.7","iif":"i3t0","action":"unreachable","protocol":213},
            {"priority":15910,"src":"all","dst":"192.168.42.8","iif":"eth0","action":"unreachable","protocol":213},
            {"priority":15910,"src":"all","dst":"192.168.42.9","iif":"i3t0","action":"unreachable","protocol":"static"}
        ]"#;
        disable(&mut kernel, None).unwrap();
        assert_eq!(
            kernel.commands,
            [
                "-4 rule del pref 15909 iif i3t0 to 192.168.41.0/24 table main suppress_prefixlength 0 protocol 213",
                "-4 rule del pref 15910 iif i3t0 to 192.168.41.0/24 unreachable protocol 213",
                "-4 rule del pref 15910 iif i3t0 to 192.168.42.7/32 unreachable protocol 213",
            ]
        );
    }

    /// 上游不通时规则照样装好、留着，只是不转发；规则被别的工具删了、改了，下一次对账就装回去，没变就不碰。
    #[test]
    fn forwarding_rules_are_repaired_whether_or_not_the_uplink_is_up() {
        let plan = Plan { device: "i3t0".to_owned(), own: Ipv4Addr::new(10, 66, 0, 1), cidr: "10.66.0.0/16".parse().unwrap() };
        assert!(Forwarding::new(&plan, "eth0; flush ruleset").is_err());
        let mut forwarding = Forwarding::new(&plan, "eth0").unwrap();
        let mut kernel = Kernel::default();
        assert!(forwarding.reconcile(&mut kernel).is_err(), "出口网卡没有默认路由，不能转发");
        assert!(kernel.table.as_deref().is_some_and(|table| table.contains("masquerade")));
        assert!(forwarding.reconcile(&mut kernel).is_err());
        assert_eq!(kernel.installs, 1, "规则没变，不重装");
        kernel.table = None;
        assert!(forwarding.reconcile(&mut kernel).is_err());
        assert_eq!(kernel.installs, 2, "被删了就装回去");
        kernel.table = Some(our_table());
        let refused = forwarding.reconcile(&mut kernel).unwrap_err();
        assert!(refused.to_string().contains("client protection"), "{refused}");
        assert_eq!(kernel.installs, 2, "不替换客户端的阻断");
    }

    /// 客户端那边的一个网络命名空间：nft 表是装进去的那一份，记下经网卡的默认路由和每一条命令。
    /// 策略规则一条也不留（每次都当作缺了重装），`rules6` 是 `ip -6 rule` 答的样子。
    #[derive(Default)]
    struct Namespace {
        table: Option<String>,
        installs: usize,
        tunnel_route: bool,
        rules6: Option<&'static str>,
        commands: Vec<String>,
    }

    impl Namespace {
        fn table(&self) -> &str {
            self.table.as_deref().unwrap_or_default()
        }
        fn permits(&self) -> bool {
            self.table().contains(r#"oifname "i3t0" ip saddr 10.66.0.1 accept"#)
        }
    }

    impl Machine for Namespace {
        fn run(&mut self, program: Program, args: &[String], input: Option<&str>) -> Result<String, CommandError> {
            let cmd = args.join(" ");
            self.commands.push(cmd.clone());
            match (program, cmd.as_str(), input) {
                (Program::Nft, "list table inet i3t_internet", _) => self.table.clone().ok_or_else(|| CommandError::Failed {
                    program,
                    status: Some(1),
                    detail: "Error: No such file or directory".to_owned(),
                }),
                (Program::Nft, "-f -", Some(script)) => {
                    self.installs += 1;
                    self.table = Some(script.lines().filter(|line| !line.starts_with("delete table")).collect::<Vec<_>>().join("\n"));
                    Ok(String::new())
                }
                (Program::Ip, "-j -6 rule show", _) => Ok(self.rules6.unwrap_or("[]").to_owned()),
                (Program::Ip, "-j -4 route show table all", _) if self.tunnel_route => {
                    Ok(r#"[{"dst":"default","dev":"i3t0","table":"52913","protocol":"213","prefsrc":"10.66.0.1"}]"#.to_owned())
                }
                (Program::Ip, s, _) if s.starts_with("-j ") => Ok("[]".to_owned()),
                (Program::Ip, s, _) if s.starts_with("-4 route add default dev i3t0") => {
                    self.tunnel_route = true;
                    Ok(String::new())
                }
                _ => Ok(String::new()),
            }
        }
    }

    fn client_plan() -> Plan {
        Plan { device: "i3t0".to_owned(), own: Ipv4Addr::new(10, 66, 0, 1), cidr: "10.66.0.0/16".parse().unwrap() }
    }

    /// 基础阻断从不放行经网卡的业务，也不装经网卡的路由；放行只在 `permit` 里加上和收回。没变就不重装；
    /// 表被别的工具改过，就按不放行重装，等这一轮确认之后再加回去。
    #[test]
    fn only_permit_opens_the_tunnel() {
        let (plan, dns) = (client_plan(), Some(Ipv4Addr::new(1, 1, 1, 1)));
        let (mut ns, mut rules) = (Namespace::default(), ClientRules::new(1));
        rules.protect(&mut ns, Some(&plan)).unwrap();
        assert!(ns.table().contains("chain protect") && !ns.permits() && !ns.tunnel_route);
        rules.route(&mut ns, &plan).unwrap();
        assert!(ns.tunnel_route && !ns.permits());
        rules.permit(&mut ns, Some((&plan, dns))).unwrap();
        assert!(ns.permits() && ns.table().contains("dnat ip to 1.1.1.1"));
        let installs = ns.installs;
        rules.protect(&mut ns, Some(&plan)).unwrap();
        rules.route(&mut ns, &plan).unwrap();
        rules.permit(&mut ns, Some((&plan, dns))).unwrap();
        assert_eq!(ns.installs, installs, "没变就不重装");
        assert_eq!(ns.commands.iter().filter(|cmd| cmd.starts_with("-4 route add default")).count(), 1, "路由在就不再装");

        ns.table = Some(ns.table().replace(r#"oifname "i3t0" ip saddr 10.66.0.1 accept"#, "accept"));
        rules.protect(&mut ns, Some(&plan)).unwrap();
        assert!(!ns.permits() && !ns.table().contains("accept\n}") && ns.table().contains("policy drop"), "{}", ns.table());
        rules.permit(&mut ns, Some((&plan, dns))).unwrap();
        assert!(ns.permits());
        rules.permit(&mut ns, None).unwrap();
        assert!(!ns.permits() && !ns.table().contains("dnat"));
        assert!(ns.table().contains("policy drop"));
    }

    /// 只有 IPv6 的优先级被别人占了：基础阻断报错并装上紧急规则，表里照样只有阻断，经网卡的路由不碰。
    #[test]
    fn a_conflict_in_either_family_fails_the_base_without_touching_the_tunnel() {
        let plan = client_plan();
        let mut ns = Namespace { rules6: Some(r#"[{"priority":15913,"table":"main"}]"#), ..Namespace::default() };
        assert!(ClientRules::new(1).protect(&mut ns, Some(&plan)).is_err());
        assert!(ns.commands.contains(&format!("-6 rule add {EMERGENCY}")), "{:?}", ns.commands);
        assert!(ns.table().contains("policy drop") && !ns.permits() && !ns.tunnel_route);
    }

    #[test]
    fn missing_tools_fail_before_first_activation_but_do_not_prevent_other_cleanup() {
        for missing in [Program::Nft, Program::Ip] {
            let mut sys = System {
                nft: our_table(),
                routes: Some(r#"[{"type":"prohibit","dst":"default","table":"52913","metric":32000,"protocol":"213"}]"#.into()),
                missing: Some(missing),
                ..System::default()
            };
            assert_eq!(preflight(&mut sys, 1), Err(CommandError::Missing(missing)));
            assert!(sys.mutations.is_empty());
            assert_eq!(disable(&mut sys, Some(1)), Err(CommandError::Missing(missing)));
            let expected = if missing == Program::Nft { format!("-4 route del {BLOCK}") } else { format!("delete table inet {TABLE}") };
            assert_eq!(sys.mutations, [expected]);
        }
    }

    #[test]
    fn cannot_read_routes_but_can_still_withdraw_emergency_block() {
        let mut sys = System {
            rules: Some(r#"[{"priority":1,"action":"prohibit","iif":"lo","src":"all","protocol":213}]"#.into()),
            routes: Some("unreadable".into()),
            nft: our_table(),
            ..System::default()
        };
        assert!(disable(&mut sys, Some(1)).is_err());
        assert_eq!(sys.mutations, [format!("-4 rule del {EMERGENCY}"), format!("delete table inet {TABLE}")]);
    }

    #[test]
    fn ipv4_failure_does_not_strand_ipv6_or_the_firewall() {
        let mut sys = System { nft: our_table(), fail_v4: true, ..System::default() };
        assert!(disable(&mut sys, Some(1)).is_err());
        assert_eq!(sys.mutations, [format!("-6 rule del {EMERGENCY}"), format!("delete table inet {TABLE}")]);
    }

    #[test]
    fn gateway_cleanup_never_releases_a_client_lock() {
        let mut sys = System { nft: our_table(), ..Default::default() };
        disable(&mut sys, None).unwrap();
        assert!(sys.mutations.is_empty());
    }

    #[test]
    fn never_steal_or_delete_foreign_policy() {
        for mut sys in [
            System { rules: Some(r#"[{"priority":15913,"table":"main"}]"#.into()), ..System::default() },
            System { routes: Some(r#"[{"table":"52913","dst":"default","dev":"eth0"}]"#.into()), ..System::default() },
            System { rules: Some(r#"[{"priority":100,"table":52913}]"#.into()), ..System::default() },
        ] {
            sys.nft = our_table();
            assert!(ClientRules::new(1).protect(&mut sys, None).is_err());
            disable(&mut sys, Some(1)).unwrap();
            assert_eq!(
                sys.mutations,
                [
                    format!("-4 rule add {EMERGENCY}"),
                    format!("-6 route add {BLOCK}"),
                    format!("-6 rule add {}", bypass(1)),
                    format!("-6 rule add {RULE}"),
                    format!("delete table inet {TABLE}"),
                ]
            );
        }
    }

    #[test]
    fn residual_is_read_only_and_distinguishes_client_layers_from_foreign_and_gateway_rules() {
        for mut sys in [
            System { nft: our_table(), ..System::default() },
            System { nft: our_table().replace("chain protect", "chain dns"), ..System::default() },
            System {
                rules: Some(r#"[{"priority":15912,"src":"all","iif":"lo","table":"main","protocol":213,"fwmark":"0x13800113"}]"#.into()),
                ..System::default()
            },
            System {
                rules: Some(r#"[{"priority":15913,"src":"all","iif":"lo","table":52913,"protocol":213}]"#.into()),
                ..System::default()
            },
            System {
                rules: Some(
                    r#"[{"priority":1,"src":"all","iif":"lo","action":"prohibit","protocol":213,"dst":"192.168.1.0","dstlen":24}]"#.into(),
                ),
                ..System::default()
            },
            System {
                routes: Some(r#"[{"type":"throw","dst":"192.168.1.0/24","metric":32000,"protocol":"213","table":"52913"}]"#.into()),
                ..System::default()
            },
            System {
                routes: Some(r#"[{"dst":"192.168.1.5","prefsrc":"10.66.0.1","protocol":213,"table":52913,"dev":"i3t0"}]"#.into()),
                ..System::default()
            },
            System { fail_v4: true, ..System::default() }, // v4 查不到，但 v6 确有紧急阻断。
        ] {
            assert_eq!(residual(&mut sys), Ok(true));
            assert!(sys.mutations.is_empty());
        }
        let mut sys = System {
            nft: our_table().replace("chain protect", "chain forward"),
            rules: Some(
                r#"[
                {"priority":15913,"src":"all","iif":"lo","table":52913,"protocol":213,"sport":"80"},
                {"priority":15912,"src":"all","iif":"lo","table":"main","protocol":213,"fwmark":"0x13800113","fwmask":"0xff"},
                {"priority":1,"src":"all","iif":"lo","action":"prohibit","protocol":213,"dst":"11.0.0.0","dstlen":8}
            ]"#
                .into(),
            ),
            routes: Some(
                r#"[
                {"type":"throw","dst":"192.168.1.0/24","metric":32000,"protocol":"static","table":"52913"},
                {"dst":"default","prefsrc":"10.66.0.1","gateway":"10.0.0.1","protocol":213,"table":52913,"dev":"i3t0"},
                {"dst":"default","prefsrc":"10.66.0.1","protocol":213,"table":52913,"dev":"eth0"}
            ]"#
                .into(),
            ),
            ..System::default()
        };
        assert_eq!(residual(&mut sys), Ok(false));
        assert!(preflight(&mut sys, 1).is_err());
        disable(&mut sys, Some(i3t_underlay::BYPASS_MARK)).unwrap();
        assert!(sys.mutations.is_empty());
        for missing in [Program::Nft, Program::Ip] {
            let mut sys = System { missing: Some(missing), ..System::default() };
            assert_eq!(residual(&mut sys), Err(CommandError::Missing(missing)));
            sys.nft = our_table();
            sys.routes = Some(r#"[{"type":"prohibit","dst":"default","table":"52913","metric":32000,"protocol":"213"}]"#.into());
            assert_eq!(residual(&mut sys), Ok(true));
            assert!(sys.mutations.is_empty());
        }
    }

    #[test]
    fn ambiguous_client_rule_cannot_be_removed_but_safe_tunnel_routes_can() {
        let mut sys = System {
            rules: Some(
                r#"[
                {"priority":15913,"src":"all","iif":"lo","table":52913,"protocol":213,"fwmark":"0x1"},
                {"priority":15913,"src":"all","iif":"lo","table":"52913","protocol":213}
            ]"#
                .into(),
            ),
            routes: Some(
                r#"[
                {"dst":"default","prefsrc":"10.66.0.1","dev":"i3t0","protocol":213,"table":52913,"scope":"link"},
                {"dst":"192.168.1.2","prefsrc":"10.66.0.1","dev":"i3t0","protocol":213,"table":52913}
            ]"#
                .into(),
            ),
            ..System::default()
        };
        assert!(disable(&mut sys, Some(1)).unwrap_err().to_string().contains("ambiguous"));
        assert_eq!(
            sys.mutations,
            [
                "-4 route del default dev i3t0 src 10.66.0.1 table 52913 protocol 213",
                "-4 route del 192.168.1.2/32 dev i3t0 src 10.66.0.1 table 52913 protocol 213"
            ]
        );
        sys.mutations.clear();
        sys.rules = Some(
            r#"[
            {"priority":15913,"src":"all","iif":"lo","table":"main","protocol":213},
            {"priority":15913,"src":"all","iif":"lo","table":"52913","protocol":213}
        ]"#
            .into(),
        );
        sys.routes = None;
        disable(&mut sys, Some(1)).unwrap();
        assert_eq!(sys.mutations, [format!("-4 rule del {RULE}")]);
    }

    #[test]
    fn split_mode_only_protects_company_ranges_even_when_policy_table_is_taken() {
        let mut client = ClientRules::new(1);
        client.set_scope(&crate::ExitScope {
            subnets_only: true,
            subnets: vec!["192.168.41.0/24".parse().unwrap()],
            ..crate::ExitScope::default()
        });
        let mut sys = System { rules: Some(r#"[{"priority":100,"src":"all","table":"52913"}]"#.into()), ..System::default() };
        assert!(client_policy::secure(&mut sys, "-4", None, &client).is_err());
        assert_eq!(sys.mutations, ["-4 rule add pref 1 iif lo to 192.168.41.0/24 prohibit protocol 213"]);
        sys.mutations.clear();
        sys.rules = None;
        sys.routes = Some(r#"[{"type":"throw","dst":"192.168.41.0/24","metric":32000,"protocol":"213","table":"52913"}]"#.into());
        client_policy::secure(&mut sys, "-4", None, &client).unwrap();
        assert_eq!(sys.mutations[0], "-4 route replace prohibit 192.168.41.0/24 table 52913 metric 32000 protocol 213");
        assert!(sys.mutations.iter().all(|cmd| !cmd.contains("default") && !cmd.contains("route del")));
    }

    #[test]
    fn failed_firewall_install_keeps_both_policy_blocks() {
        let mut sys = System {
            nft: our_table(),
            routes: Some(r#"[{"type":"prohibit","dst":"default","table":"52913","metric":32000,"protocol":"213"}]"#.into()),
            ..System::default()
        };
        assert!(protected(&mut sys).unwrap());
        assert!(ClientRules::new(1).protect(&mut sys, None).is_err());
        assert_eq!(
            sys.mutations,
            [
                format!("-4 rule add {}", bypass(1)),
                format!("-4 rule add {RULE}"),
                format!("-6 route add {BLOCK}"),
                format!("-6 rule add {}", bypass(1)),
                format!("-6 rule add {RULE}"),
            ]
        );
        sys.nft = "table inet i3t_internet {\n comment \"foreign\"\n}".into();
        assert!(protected(&mut sys).is_err());
        sys.mutations.clear();
        disable(&mut sys, Some(1)).unwrap();
        assert_eq!(sys.mutations, [format!("-4 route del {BLOCK}")]);
    }
}
