//! 公司内网先查 main，但禁止命中默认路由。第二条规则在内网路由消失时立即答不可达，
//! 即使巡检还没发现也不能落进公网表。两条都只匹配从本程序网卡进来的转发流量。
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

use ipnet::Ipv4Net;
use serde_json::Value;

use super::{CommandError, Machine, Plan, Program, ambiguous_removal, by_us, error, flagged, listed, run, valid_interface};

const LOOKUP: u64 = 15909;
const UNREACHABLE: u64 = 15910;

#[derive(Debug, PartialEq, Eq)]
struct Rule<'a> {
    device: &'a str,
    subnet: Ipv4Net,
    priority: u64,
}

impl<'a> Rule<'a> {
    fn ours(entry: &'a Value) -> Option<Self> {
        let device = entry["iif"].as_str()?;
        let priority = entry["priority"].as_u64()?;
        if !by_us(entry) || !crate::is_device_name(device) || entry["src"] != "all" {
            return None;
        }
        let valid = match priority {
            LOOKUP => (entry["table"] == "main" || entry["table"] == 254) && entry["suppress_prefixlen"] == 0,
            UNREACHABLE => entry["action"] == "unreachable",
            _ => false,
        };
        if !valid
            || !entry.as_object()?.keys().all(|key| {
                matches!(key.as_str(), "priority" | "src" | "dst" | "dstlen" | "iif" | "iif_detached" | "protocol")
                    || (priority == LOOKUP && matches!(key.as_str(), "table" | "suppress_prefixlen"))
                    || (priority == UNREACHABLE && key == "action")
            })
        {
            return None;
        }
        // iproute2 在 rule 输出中把目标和掩码分成两个字段，/32 省略 dstlen。
        let addr = entry["dst"].as_str()?.parse().ok()?;
        let len = match entry.get("dstlen") {
            Some(len) => u8::try_from(len.as_u64()?).ok()?,
            None => 32,
        };
        let subnet = Ipv4Net::new(addr, len).ok()?;
        (subnet.network() == addr && addr.is_private() && subnet.broadcast().is_private()).then_some(Self { device, subnet, priority })
    }

    fn apply(&self, machine: &mut impl Machine, op: &str) -> Result<(), CommandError> {
        let Self { device, subnet, priority } = self;
        let action = if self.priority == LOOKUP { "table main suppress_prefixlength 0" } else { "unreachable" };
        let cmd = format!("-4 rule {op} pref {priority} iif {device} to {subnet} {action} protocol 213");
        run(machine, Program::Ip, &cmd).map(|_| ())
    }
}

fn related(entry: &Value) -> bool {
    entry["priority"] == LOOKUP || entry["priority"] == UNREACHABLE
}

/// 先加兜底，后开通查表。收窄授权、网卡改名和停机时按相反顺序撤销。外部冲突不会改写外部规则。
pub(super) fn reconcile(machine: &mut impl Machine, rules: &[Value], device: &str, subnets: &[Ipv4Net]) -> Result<(), CommandError> {
    let mut existing = Vec::new();
    let mut result = Ok(());
    for (pos, entry) in rules.iter().enumerate().filter(|(_, entry)| related(entry)) {
        match Rule::ours(entry) {
            Some(_) if subnets.is_empty() && ambiguous_removal(&rules[..pos], entry, |rule| Rule::ours(rule).is_some()) => {
                result = Err(error("ambiguous company subnet rule"));
            }
            Some(rule) => existing.push(rule),
            None if !subnets.is_empty() => {
                return Err(error(format!("company subnet rule priority {LOOKUP} or {UNREACHABLE} already in use")));
            }
            None => {}
        }
    }
    for priority in [UNREACHABLE, LOOKUP] {
        for &subnet in subnets {
            let rule = Rule { device, subnet, priority };
            if let Some(i) = existing.iter().position(|old| *old == rule) {
                existing.swap_remove(i);
            } else {
                rule.apply(machine, "add")?;
            }
        }
    }
    existing.sort_by_key(|rule| rule.priority);
    for rule in existing {
        result = result.and(rule.apply(machine, "del"));
    }
    result
}

pub(super) fn remove(machine: &mut impl Machine) -> Result<(), CommandError> {
    let rules = listed(machine, "-j -4 rule show")?;
    reconcile(machine, &rules, "", &[])
}

/// 只要更高优先级的规则可能先选中别的表，就不能凭 main 中的路由报告内网已就绪。
/// 允许内核的 local 查询。不同的输入网卡、不相交的源和目的网段不会影响转发。
fn preempts(rule: &Value, plan: &Plan, subnet: Ipv4Net) -> bool {
    if rule["priority"].as_u64().is_some_and(|priority| priority >= LOOKUP) || rule["table"] == "local" || rule["table"] == 255 {
        return false;
    }
    if rule.get("not").is_some() {
        return true;
    }
    if rule["iif"].as_str().is_some_and(|input| input != plan.device) {
        return false;
    }
    for (field, len, scope) in [("src", "srclen", plan.cidr), ("dst", "dstlen", subnet)] {
        let Some(ip) = rule[field].as_str().and_then(|value| value.parse::<Ipv4Addr>().ok()) else { continue };
        let prefix = rule[len].as_u64().unwrap_or(32);
        if let Ok(prefix) = u8::try_from(prefix)
            && let Ok(net) = Ipv4Net::new(ip, prefix)
            && !net.contains(&scope.network())
            && !scope.contains(&net.network())
        {
            return false;
        }
    }
    true
}

/// 仅把 main 中确有可用路由的交集交给引擎。比如授权 /16，目前只有一条 /24 的路由，则只开放该 /24。
/// 不复制路由或下一跳，由内核逐包查 main。没有默认路由时，直连公司网段仍可访问。
pub(super) fn available(
    machine: &mut impl Machine,
    subnets: &[Ipv4Net],
    rules: &[Value],
    plan: &Plan,
) -> Result<BTreeSet<(Ipv4Net, String)>, CommandError> {
    if subnets.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut available = BTreeSet::new();
    for entry in listed(machine, "-j -4 route show table main")? {
        if entry.get("type").is_some_and(|kind| kind != "unicast") || flagged(&entry, "linkdown") || flagged(&entry, "dead") {
            continue;
        }
        let Some(device) = entry["dev"].as_str().filter(|name| valid_interface(name)) else { continue };
        let Some(dst) = entry["dst"].as_str() else { continue };
        let Some(route) = dst.parse::<Ipv4Net>().ok().or_else(|| dst.parse::<Ipv4Addr>().ok().map(Ipv4Net::from)) else { continue };
        if route.prefix_len() == 0 {
            continue;
        }
        for &subnet in subnets {
            let covered = if route.contains(&subnet) {
                subnet
            } else if subnet.contains(&route) {
                route
            } else {
                continue;
            };
            if !rules.iter().any(|rule| preempts(rule, plan, covered)) {
                available.insert((covered, device.to_owned()));
            }
        }
    }
    Ok(available)
}
