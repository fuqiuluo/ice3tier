//! Linux 单线路透明上网。只使用本程序拥有的表和规则。不修改宿主机 main 表和 sysctl。
//! 客户端阻断规则跨 TUN 重建保留，明确退出公司模式才撤销。
use crate::{CommandError, Machine, Plan, Program};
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

#[must_use]
pub fn valid_interface(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && !matches!(name, "lo" | "." | "..")
        && !crate::is_device_name(name)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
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

fn owned(machine: &mut impl Machine) -> Result<bool, CommandError> {
    Ok(current(machine)?.is_some())
}

/// 直接检查本网络命名空间中的保护链。不能仅凭配置文件或上次运行留下的标记报告已阻断。
pub fn protected(machine: &mut impl Machine) -> Result<bool, CommandError> {
    Ok(current(machine)?.is_some_and(|table| {
        table.contains("chain protect {") && table.lines().any(|line| line.contains("hook output") && line.contains("policy drop;"))
    }))
}

fn replace(machine: &mut impl Machine, rules: &str) -> Result<(), CommandError> {
    let delete = if owned(machine)? { format!("delete table inet {TABLE}\n") } else { String::new() };
    let script = format!("{delete}table inet {TABLE} {{\ncomment \"{OWNER}\"\n{rules}\n}}\n");
    machine.run(Program::Nft, &["-f".into(), "-".into()], Some(&script))?;
    Ok(())
}

fn client_rules(mark: u32, permit: Option<(&Plan, Option<Ipv4Addr>)>) -> String {
    let mut allow = String::new();
    let mut redirect = String::new();
    if let Some((plan, dns)) = permit {
        allow = format!("oifname \"{}\" ip saddr {} accept", plan.device, plan.own);
        if let Some(dns) = dns {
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
}}"#
    )
}

fn ours_local(rule: &serde_json::Value) -> bool {
    rule["iif"] == "lo" && (rule["protocol"] == "213" || rule["protocol"] == 213) && rule["src"] == "all" && rule.get("not").is_none()
}

#[derive(Default)]
struct Policy {
    lookup: bool,
    bypass: bool,
    legacy: bool,
    emergency: bool,
    block: bool,
    tunnel: bool,
}

fn in_table(entry: &serde_json::Value) -> bool {
    entry["table"] == ROUTES || entry["table"] == 52913
}

fn rules(machine: &mut impl Machine, family: &str) -> Result<Vec<serde_json::Value>, CommandError> {
    let raw = run(machine, Program::Ip, &format!("-j {family} rule show"))?;
    serde_json::from_str(&raw).map_err(|e| error(e.to_string()))
}

fn emergency(rule: &serde_json::Value) -> bool {
    rule["priority"] == 1 && rule["action"] == "prohibit" && ours_local(rule) && rule.get("fwmark").is_none()
}

fn policy(machine: &mut impl Machine, family: &str, plan: Option<&Plan>, mark: u32, installing: bool) -> Result<Policy, CommandError> {
    let mut out = Policy::default();
    inspect_rules(machine, family, mark, installing, &mut out)?;
    inspect_routes(machine, family, plan, installing, &mut out)?;
    Ok(out)
}

fn inspect_rules(machine: &mut impl Machine, family: &str, mark: u32, installing: bool, out: &mut Policy) -> Result<(), CommandError> {
    for rule in rules(machine, family)? {
        if emergency(&rule) {
            out.emergency = true;
        } else if rule["priority"] == PRIORITY - 1 {
            if out.bypass || !ours_local(&rule) || rule["table"] != "main" || rule["fwmark"] != format!("{mark:#x}") {
                if !installing {
                    continue;
                }
                return Err(error(format!("{family} rule priority 15912 already in use")));
            }
            out.bypass = true;
        } else if rule["priority"] == PRIORITY || in_table(&rule) {
            if rule["priority"] != PRIORITY || !in_table(&rule) || !ours_local(&rule) {
                if !installing {
                    continue;
                }
                return Err(error(format!("{family} rule priority 15913 or table 52913 already in use")));
            }
            if rule.get("fwmark").is_none() && !out.lookup {
                out.lookup = true;
            } else if rule["fwmark"] == "0" && !out.legacy {
                out.legacy = true;
            } else if installing {
                return Err(error(format!("{family} conflicting policy for table 52913")));
            }
        }
    }
    Ok(())
}

fn inspect_routes(
    machine: &mut impl Machine,
    family: &str,
    plan: Option<&Plan>,
    installing: bool,
    out: &mut Policy,
) -> Result<(), CommandError> {
    let raw = run(machine, Program::Ip, &format!("-j {family} route show table all"))?;
    let routes: Vec<serde_json::Value> = serde_json::from_str(&raw).map_err(|e| error(e.to_string()))?;
    for route in routes.iter().filter(|r| in_table(r)) {
        let ours = route["dst"] == "default" && (route["protocol"] == "213" || route["protocol"] == 213);
        if ours && !out.block && route["type"] == "prohibit" && route["metric"] == 32000 {
            out.block = true;
        } else if ours
            && !out.tunnel
            && family == "-4"
            && plan.is_some_and(|p| route["dev"] == p.device && route["prefsrc"] == p.own.to_string())
        {
            out.tunnel = true;
        } else if installing {
            return Err(error(format!("{family} route table 52913 already in use")));
        }
    }
    Ok(())
}

// 三层保护各自安装。策略冲突不能跳过防火墙，nft 失败不能撤掉已经生效的禁止路由。`plan` 只用来认出本程序装的那条
// 经网卡的默认路由，这里不装它。
fn routes(machine: &mut impl Machine, family: &str, plan: Option<&Plan>, mark: u32) -> Result<(), CommandError> {
    let existing = policy(machine, family, plan, mark, true)?;
    if !existing.block {
        run(machine, Program::Ip, &format!("{family} route add {BLOCK}"))?;
    }
    if !existing.bypass {
        run(machine, Program::Ip, &format!("{family} rule add {}", bypass(mark)))?;
    }
    if !existing.lookup {
        run(machine, Program::Ip, &format!("{family} rule add {RULE}"))?;
    }
    if existing.legacy {
        run(machine, Program::Ip, &format!("{family} rule del {LEGACY}"))?;
    }
    if existing.emergency {
        run(machine, Program::Ip, &format!("{family} rule del {EMERGENCY}"))?;
    }
    Ok(())
}

fn secure_routes(machine: &mut impl Machine, family: &str, plan: Option<&Plan>, mark: u32) -> Result<(), CommandError> {
    let result = routes(machine, family, plan, mark);
    if result.is_err() && !rules(machine, family).is_ok_and(|list| list.iter().any(emergency)) {
        run(machine, Program::Ip, &format!("{family} rule add {EMERGENCY}"))?;
    }
    result
}

/// 客户端的阻断在本网络命名空间里的样子。巡检每一轮调用 [`Self::protect`]、[`Self::route`]、[`Self::permit`]：
/// 基础阻断不看网卡和解析器，网卡的参数错了、路由装不上，都不妨碍它；经网卡的放行只在这一轮其余各项都确认之后才加上，
/// 否则收回。
pub struct ClientRules {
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
        Self { mark, table: None, permitted: None }
    }

    /// 基础阻断：nft 的保护链，IPv4 和 IPv6 的策略规则和禁止路由。别人占了优先级或者专用表时装紧急规则。
    /// `tunnel` 只用来认出本程序装的那条经网卡的默认路由，不装也不放行它。
    ///
    /// # Errors
    ///
    /// 任何一层没能确认。三层各自安装，一层失败不跳过另外两层。
    pub fn protect(&mut self, machine: &mut impl Machine, tunnel: Option<&Plan>) -> Result<(), CommandError> {
        let firewall = self.firewall(machine);
        let v4 = secure_routes(machine, "-4", tunnel, self.mark);
        let v6 = secure_routes(machine, "-6", None, self.mark);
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
        replace(machine, &client_rules(self.mark, permit))?;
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
        if !policy(machine, "-4", Some(plan), self.mark, true)?.tunnel {
            run(machine, Program::Ip, &format!("-4 route add default dev {} src {} table {ROUTES} protocol 213", plan.device, plan.own))?;
        }
        Ok(())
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

fn addresses() -> Result<BTreeSet<Ipv4Addr>, CommandError> {
    let interfaces = if_addrs::get_if_addrs().map_err(|e| error(e.to_string()))?;
    Ok(interfaces
        .into_iter()
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) => Some(ip),
            std::net::IpAddr::V6(_) => None,
        })
        .collect())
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
        && rule["iif"].is_string()
        && ["not", "fwmark", "oif", "dst", "uidrange", "ipproto", "sport", "dport"].iter().all(|key| rule.get(key).is_none())
}

/// 删掉本程序的一条规则的参数。带着协议号：同一个优先级、同一块网卡、同一张表上还有别人的规则时，内核只删本程序的。
fn rule_removal(rule: &serde_json::Value) -> String {
    let iif = rule["iif"].as_str().map(|iif| format!(" iif {iif}")).unwrap_or_default();
    format!("-4 rule del pref {LINE_PRIORITY}{iif} table {LINE_TABLE} protocol 213")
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
fn steer(machine: &mut impl Machine, interface: &str, device: &str, uplinks: &[Uplink]) -> Result<(), CommandError> {
    let rules = listed(machine, "-j -4 rule show")?;
    let existing = line_routes(machine)?;
    let related: Vec<&serde_json::Value> = rules.iter().filter(|rule| rule["priority"] == LINE_PRIORITY || line_table(rule)).collect();
    if !related.iter().all(|rule| our_rule(rule)) || !existing.iter().all(by_us) {
        let conflict = error(format!("rule priority {LINE_PRIORITY} or route table {LINE_TABLE} already in use"));
        return remove_steering(machine).and(Err(conflict));
    }
    let fallback =
        |entry: &serde_json::Value| entry["type"] == "unreachable" && entry["dst"] == "default" && metric(entry) == FALLBACK_METRIC;
    if !existing.iter().any(fallback) {
        run(machine, Program::Ip, &format!("-4 route replace {LINE_FALLBACK}"))?;
    }
    let present: Vec<Uplink> = existing.iter().filter_map(|entry| Uplink::of(entry, Some(interface))).collect();
    for uplink in uplinks.iter().filter(|uplink| !present.contains(uplink)) {
        run(machine, Program::Ip, &format!("-4 route replace {}", uplink.spec(interface)))?;
    }
    for entry in existing.iter().filter(|entry| !fallback(entry)) {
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
            for rule in rules.iter().filter(|rule| our_rule(rule)) {
                result = result.and(run(machine, Program::Ip, &rule_removal(rule)).map(|_| ()));
            }
        }
        Err(e) => result = Err(e),
    }
    match line_routes(machine) {
        Ok(routes) => {
            for removal in routes.iter().filter(|entry| by_us(entry)).filter_map(route_removal) {
                result = result.and(run(machine, Program::Ip, &removal).map(|_| ()));
            }
        }
        Err(e) => result = result.and(Err(e)),
    }
    result
}

/// 网关的转发：本程序的 nft 规则、只走出口网卡的选路、出口网卡的上游、本机地址。
///
/// 不跟着虚拟网卡一起装、一起拆：网卡装着时每次巡检对一次账（[`Self::reconcile`]），结果交给引擎决定转不转发。
/// 上游断了（拔线、DHCP 续租失败、PPPoE 重拨时网卡整个消失）、开机时还没拿到默认路由、本机多了一个地址，
/// 都只是暂时不转发，网关自己的组网照常，上游回来后下一次巡检就恢复。
pub struct Forwarding {
    plan: Plan,
    interface: String,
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
        Ok(Self { plan: plan.clone(), interface: interface.to_owned(), rules: None })
    }

    fn script(&self) -> String {
        let (device, interface, own, cidr) = (&self.plan.device, &self.interface, self.plan.own, self.plan.cidr);
        // 不在 FORWARD 链放宽其它管理工具的拒绝策略。只允许指定出接口，禁止宿主机 DNAT 改写目标。
        format!(
            r#"chain input {{
 type filter hook input priority filter; policy accept;
 iifname "{device}" ip daddr != {own} drop
}}
chain forward {{
 type filter hook forward priority filter; policy accept;
 iifname "{device}" ct status dnat drop
 iifname "{device}" oifname "{interface}" ip saddr {cidr} ct state {{ new, established, related }} accept
 iifname "{device}" drop
 iifname "{interface}" oifname "{device}" ip daddr {cidr} ct state {{ established, related }} accept
 oifname "{device}" drop
}}
chain translate {{
 type nat hook postrouting priority 100; policy accept;
 iifname "{device}" oifname "{interface}" ip saddr {cidr} masquerade
}}"#
        )
    }

    /// 让规则是本程序装的那一份，让选路跟着出口网卡（专用表照抄它此刻的默认路由），再看上游和本机地址。能转发时返回
    /// 网关此刻的本机 IPv4 地址（引擎拒绝发往它们的请求），不能时返回原因。上游不通时规则照样留着：它们只放行这块网卡
    /// 和指定的出口之间的转发，留着没有坏处，上游一回来就能用。
    ///
    /// # Errors
    ///
    /// 客户端的阻断还在、规则装不上、专用表或优先级被别人占着、出口网卡不在或没有默认路由、没开转发、虚拟 IP 不在本机。
    pub fn reconcile(&mut self, machine: &mut impl Machine) -> Result<Arc<BTreeSet<Ipv4Addr>>, CommandError> {
        let table = current(machine)?;
        if table.as_ref().is_some_and(|table| table.contains("chain protect {")) {
            return Err(error("client protection still active"));
        }
        if table.is_none() || table != self.rules {
            self.rules = None;
            replace(machine, &self.script())?;
            self.rules = Some(current(machine)?.ok_or_else(|| error("gateway rules missing"))?);
        }
        // 网卡不在、读不出它的路由时，专用表里只留兜底：照样装好规则，不让从虚拟网卡进来的包落到 main 表。
        let uplinks = uplinks(machine, &self.interface);
        let steered = steer(machine, &self.interface, &self.plan.device, uplinks.as_deref().unwrap_or_default());
        let uplinks = uplinks?;
        steered?;
        forwarding_enabled()?;
        if uplinks.is_empty() {
            return Err(error(format!("no active default route on {}", self.interface)));
        }
        let local = addresses()?;
        if !local.contains(&self.plan.own) {
            return Err(error("missing gateway address"));
        }
        Ok(Arc::new(local))
    }
}

/// 首次选择前只读探测清理所需的工具和内核接口。已有保护的恢复不经过这里，缺一项也要装其余各层。
///
/// # Errors
///
/// 无法查询 nft 表或任一地址族的策略规则和路由。
pub fn preflight(machine: &mut impl Machine, mark: u32) -> Result<(), CommandError> {
    read_table(machine)?;
    for family in ["-4", "-6"] {
        policy(machine, family, None, mark, false)?;
    }
    Ok(())
}

fn remove_policy(machine: &mut impl Machine, family: &str, mark: u32) -> Result<(), CommandError> {
    // 一张表读不出来也要撤掉能核实的规则，尤其是装专用路由失败时留下的紧急阻断。
    let mut existing = Policy::default();
    let rules = inspect_rules(machine, family, mark, false, &mut existing);
    let routes = inspect_routes(machine, family, None, false, &mut existing);
    let mut result = rules.and(routes);
    for (present, item, rule) in [
        (existing.legacy, "rule", LEGACY),
        (existing.bypass, "rule", bypass(mark).as_str()),
        (existing.emergency, "rule", EMERGENCY),
        (existing.lookup, "rule", RULE),
        (existing.block, "route", BLOCK),
    ] {
        if present {
            result = result.and(run(machine, Program::Ip, &format!("{family} {item} del {rule}")).map(|_| ()));
        }
    }
    result
}

fn remove_table(machine: &mut impl Machine, client: bool) -> Result<(), CommandError> {
    if read_table(machine)?.is_some_and(|table| ours(&table) && table.contains("chain protect {") == client) {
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
        return table.and(remove_steering(machine));
    };
    let v4 = remove_policy(machine, "-4", mark);
    let v6 = remove_policy(machine, "-6", mark);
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
            let steered = steer(self, "up1", "i3t0", uplinks.as_deref().unwrap_or_default());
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
            r#"{"priority":15911,"src":"all","iif":"i3t0","table":"52911","protocol":"213","fwmark":"0x1"}"#,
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
