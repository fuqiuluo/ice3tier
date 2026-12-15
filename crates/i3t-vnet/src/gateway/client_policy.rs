//! 客户端策略路由。安装、巡检、清理及无记录恢复共用同一个身份判断，不能只凭表号或协议号认领资源。
//! 表 52913 中的禁止路由独立于 TUN 存在，放行时添加同前缀、优先级更高的 TUN 路由。
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

use ipnet::Ipv4Net;
use serde_json::Value;

use super::{BLOCK, ClientRules, CommandError, EMERGENCY, LEGACY, Machine, PRIORITY, Plan, Program, ROUTES, RULE};
use super::{ambiguous_removal, by_us, bypass, client_table, error, listed, ours, read_table, run};

fn in_table(entry: &Value) -> bool {
    entry["table"] == ROUTES || entry["table"] == 52913
}

fn subnet(entry: &Value) -> Option<Ipv4Net> {
    // route show 使用 CIDR，rule show 的掩码在 dstlen 里。二者 /32 都只输出地址。
    let dst = entry["dst"].as_str()?;
    let net = match entry.get("dstlen") {
        Some(len) => Ipv4Net::new(dst.parse().ok()?, u8::try_from(len.as_u64()?).ok()?).ok()?,
        None => dst.parse().ok().or_else(|| dst.parse::<Ipv4Addr>().ok().map(Ipv4Net::from))?,
    };
    (net.network() == net.addr() && net.addr().is_private() && net.broadcast().is_private()).then_some(net)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    Legacy,
    Bypass,
    Emergency(Option<Ipv4Net>),
    Lookup,
}

impl Rule {
    fn of(entry: &Value, mark: u32) -> Option<Self> {
        if !by_us(entry) || entry["iif"] != "lo" || entry["src"] != "all" {
            return None;
        }
        let rule = match entry["priority"].as_u64()? {
            1 if entry["action"] == "prohibit" => Self::Emergency(if entry.get("dst").is_some() { Some(subnet(entry)?) } else { None }),
            p if p == PRIORITY - 1 && (entry["table"] == "main" || entry["table"] == 254) && entry["fwmark"] == format!("{mark:#x}") => {
                Self::Bypass
            }
            PRIORITY if in_table(entry) && entry.get("fwmark").is_none() => Self::Lookup,
            PRIORITY if in_table(entry) && entry["fwmark"] == "0" => Self::Legacy,
            _ => return None,
        };
        entry
            .as_object()?
            .keys()
            .all(|key| {
                matches!(key.as_str(), "priority" | "iif" | "src" | "protocol")
                    || match rule {
                        Self::Emergency(None) => key == "action",
                        Self::Emergency(Some(_)) => matches!(key.as_str(), "action" | "dst" | "dstlen"),
                        Self::Bypass | Self::Legacy => matches!(key.as_str(), "table" | "fwmark"),
                        Self::Lookup => key == "table",
                    }
            })
            .then_some(rule)
    }

    fn spec(self, mark: u32) -> String {
        match self {
            Self::Bypass => bypass(mark),
            Self::Lookup => RULE.to_owned(),
            Self::Legacy => LEGACY.to_owned(),
            Self::Emergency(None) => EMERGENCY.to_owned(),
            Self::Emergency(Some(net)) => format!("pref 1 iif lo to {net} prohibit protocol 213"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Route {
    Block,
    Prohibit(Ipv4Net),
    Throw(Ipv4Net),
    Tunnel { net: Option<Ipv4Net>, device: String, source: Ipv4Addr },
}

impl Route {
    fn of(entry: &Value, family: &str) -> Option<Self> {
        if !in_table(entry) || !by_us(entry) {
            return None;
        }
        let net = if entry["dst"] == "default" { None } else { Some(subnet(entry)?) };
        let route = if entry["metric"] == 32000 {
            match (entry["type"].as_str()?, net) {
                ("prohibit", None) if entry.get("dev").is_none() || (family == "-6" && entry["dev"] == "lo") => Self::Block,
                ("prohibit", Some(net)) if family == "-4" && entry.get("dev").is_none() => Self::Prohibit(net),
                ("throw", Some(net)) if family == "-4" && entry.get("dev").is_none() => Self::Throw(net),
                _ => return None,
            }
        } else {
            let device = entry["dev"].as_str()?;
            if family != "-4" || !crate::is_device_name(device) || entry.get("type").is_some_and(|kind| kind != "unicast") {
                return None;
            }
            Self::Tunnel { net, device: device.to_owned(), source: entry["prefsrc"].as_str()?.parse().ok()? }
        };
        entry
            .as_object()?
            .keys()
            .all(|key| {
                matches!(key.as_str(), "dst" | "protocol" | "flags" | "table" | "type" | "dev")
                    || match route {
                        Self::Tunnel { .. } => key == "prefsrc" || (key == "scope" && entry["scope"] == "link"),
                        _ => key == "metric" || (family == "-6" && key == "pref" && entry["pref"] == "medium"),
                    }
            })
            .then_some(route)
    }

    fn conflicts_with(&self, routes: &BTreeSet<Self>) -> bool {
        match self {
            Self::Throw(net) => routes.contains(&Self::Prohibit(*net)),
            Self::Prohibit(net) => routes.contains(&Self::Throw(*net)),
            _ => false,
        }
    }

    fn spec(&self) -> String {
        match self {
            Self::Block => BLOCK.to_owned(),
            Self::Prohibit(net) => format!("prohibit {net} table {ROUTES} metric 32000 protocol 213"),
            Self::Throw(net) => format!("throw {net} table {ROUTES} metric 32000 protocol 213"),
            Self::Tunnel { net, device, source } => {
                let dst = net.map_or_else(|| "default".to_owned(), |net| net.to_string());
                format!("{dst} dev {device} src {source} table {ROUTES} protocol 213")
            }
        }
    }
}

fn rules(machine: &mut impl Machine, family: &str) -> Result<Vec<Value>, CommandError> {
    listed(machine, &format!("-j {family} rule show"))
}

fn routes(machine: &mut impl Machine, family: &str) -> Result<Vec<Value>, CommandError> {
    listed(machine, &format!("-j {family} route show table all"))
}

/// 仅检查本命名空间中可识别的客户端规则，不依赖状态目录或当前的 TUN 名称，忽略网关和其他程序的资源。
///
/// # Errors
///
/// 未发现残留但至少有一层无法核实（包括缺少 ip 或 nft），此时不能宣称清理完成。
pub fn residual(machine: &mut impl Machine) -> Result<bool, CommandError> {
    let mut result = match read_table(machine) {
        Ok(Some(table)) if ours(&table) && client_table(&table) => return Ok(true),
        Ok(_) => Ok(false),
        Err(err) => Err(err),
    };
    for family in ["-4", "-6"] {
        match rules(machine, family) {
            Ok(entries) if entries.iter().any(|entry| Rule::of(entry, i3t_underlay::BYPASS_MARK).is_some()) => return Ok(true),
            Err(err) => result = result.and(Err(err)),
            Ok(_) => {}
        }
        match routes(machine, family) {
            Ok(entries) if entries.iter().any(|entry| Route::of(entry, family).is_some()) => return Ok(true),
            Err(err) => result = result.and(Err(err)),
            Ok(_) => {}
        }
    }
    result
}

#[derive(Default)]
pub(super) struct Policy {
    rules: BTreeSet<Rule>,
    routes: BTreeSet<Route>,
}

pub(super) fn inspect(machine: &mut impl Machine, family: &str, plan: Option<&Plan>, mark: u32) -> Result<Policy, CommandError> {
    let mut current = Policy::default();
    let entries = rules(machine, family)?;
    for (pos, entry) in entries.iter().enumerate() {
        if let Some(rule) = Rule::of(entry, mark) {
            if ambiguous_removal(&entries[..pos], entry, |r| Rule::of(r, mark).is_some()) || !current.rules.insert(rule) {
                return Err(error(format!("{family} conflicting company exit policy")));
            }
        } else if entry["priority"] == PRIORITY - 1 || entry["priority"] == PRIORITY || in_table(entry) {
            return Err(error(format!("{family} rule priority 15912/15913 or table {ROUTES} already in use")));
        }
    }
    for entry in routes(machine, family)?.iter().filter(|r| in_table(r)) {
        let Some(route) = Route::of(entry, family) else {
            return Err(error(format!("{family} route table {ROUTES} already in use")));
        };
        if let Route::Tunnel { device, source, .. } = &route
            && !plan.is_some_and(|p| device == &p.device && p.own == *source)
        {
            return Err(error(format!("{family} unexpected adapter in table {ROUTES}")));
        }
        current.routes.insert(route);
    }
    Ok(current)
}

fn install(machine: &mut impl Machine, family: &str, plan: Option<&Plan>, client: &ClientRules) -> Result<(), CommandError> {
    let current = inspect(machine, family, plan, client.mark)?;
    let mut wanted = BTreeSet::new();
    if !client.scope.subnets_only {
        wanted.insert(Route::Block);
    }
    if family == "-4" {
        wanted.extend(client.scope.subnets.iter().copied().map(Route::Prohibit));
        wanted.extend(client.lans.iter().map(|(net, _)| Route::Throw(*net)));
    }
    // 先补齐新的阻断，之后才能撤旧的。已经就绪的 TUN 路由在相同范围内继续保留。
    for route in wanted.difference(&current.routes) {
        // 家庭直连网段现在归公司接管，或反过来。相同前缀和 metric 不能先 add，再 del。
        let op = if route.conflicts_with(&current.routes) { "replace" } else { "add" };
        run(machine, Program::Ip, &format!("{family} route {op} {}", route.spec()))?;
    }
    for route in current.routes.difference(&wanted) {
        if route.conflicts_with(&wanted) {
            continue;
        }
        if let Route::Tunnel { net, .. } = route
            && net.map_or(!client.scope.subnets_only, |n| client.scope.subnets.contains(&n))
        {
            continue;
        }
        run(machine, Program::Ip, &format!("{family} route del {}", route.spec()))?;
    }
    let wanted = BTreeSet::from([Rule::Bypass, Rule::Lookup]);
    for rule in wanted.difference(&current.rules) {
        run(machine, Program::Ip, &format!("{family} rule add {}", rule.spec(client.mark)))?;
    }
    for rule in current.rules.difference(&wanted) {
        run(machine, Program::Ip, &format!("{family} rule del {}", rule.spec(client.mark)))?;
    }
    Ok(())
}

pub(super) fn secure(machine: &mut impl Machine, family: &str, plan: Option<&Plan>, client: &ClientRules) -> Result<(), CommandError> {
    let result = install(machine, family, plan, client);
    if result.is_err() {
        // 专用表失效时仍要保护范围内的流量。仅内网不应连带断开公网或 IPv6。
        let list = rules(machine, family).unwrap_or_default();
        let mut add = |net| {
            let rule = Rule::Emergency(net);
            if !list.iter().any(|entry| Rule::of(entry, client.mark) == Some(rule)) {
                run(machine, Program::Ip, &format!("{family} rule add {}", rule.spec(client.mark)))?;
            }
            Ok::<_, CommandError>(())
        };
        if !client.scope.subnets_only {
            add(None)?;
        } else if family == "-4" {
            for &net in &client.scope.subnets {
                add(Some(net))?;
            }
        }
    }
    result
}

pub(super) fn tunnel(machine: &mut impl Machine, plan: &Plan, client: &ClientRules) -> Result<(), CommandError> {
    let current = inspect(machine, "-4", Some(plan), client.mark)?;
    let default = (!client.scope.subnets_only).then_some(None);
    for net in client.scope.subnets.iter().copied().map(Some).chain(default) {
        let route = Route::Tunnel { net, device: plan.device.clone(), source: plan.own };
        if !current.routes.contains(&route) {
            run(machine, Program::Ip, &format!("-4 route add {}", route.spec()))?;
        }
    }
    Ok(())
}

pub(super) fn remove(machine: &mut impl Machine, family: &str, mark: u32) -> Result<(), CommandError> {
    // 逐层清理，读不出某一张表时也尝试其余层。带 fwmark 的 legacy 规则先删，以免无 mark 的删除命令选中它。
    let mut result = Ok(());
    match rules(machine, family) {
        Ok(entries) => {
            let mut removals = Vec::new();
            for (pos, entry) in entries.iter().enumerate() {
                let Some(rule) = Rule::of(entry, mark) else { continue };
                if ambiguous_removal(&entries[..pos], entry, |r| Rule::of(r, mark).is_some()) {
                    result = Err(error(format!("{family} ambiguous company exit policy")));
                } else {
                    removals.push(rule);
                }
            }
            removals.sort_unstable();
            for rule in removals {
                result = result.and(run(machine, Program::Ip, &format!("{family} rule del {}", rule.spec(mark))).map(|_| ()));
            }
        }
        Err(err) => result = Err(err),
    }
    match routes(machine, family) {
        Ok(entries) => {
            for route in entries.iter().filter_map(|entry| Route::of(entry, family)) {
                result = result.and(run(machine, Program::Ip, &format!("{family} route del {}", route.spec())).map(|_| ()));
            }
        }
        Err(err) => result = result.and(Err(err)),
    }
    result
}
