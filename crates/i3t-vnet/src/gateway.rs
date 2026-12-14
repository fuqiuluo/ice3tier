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

fn client_rules(mark: u32, tun: Option<&Plan>, dns: Option<Ipv4Addr>) -> String {
    let mut allow = String::new();
    let mut redirect = String::new();
    if let Some(plan) = tun {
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
    Ok(out)
}

// 三层保护各自安装。策略冲突不能跳过防火墙，nft 失败不能撤掉已经生效的禁止路由。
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
    if let Some(plan) = plan
        && !existing.tunnel
    {
        run(machine, Program::Ip, &format!("-4 route add default dev {} src {} table {ROUTES} protocol 213", plan.device, plan.own))?;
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

fn lock(machine: &mut impl Machine, mark: u32, plan: Option<&Plan>, dns: Option<Ipv4Addr>, refresh: bool) -> Result<(), CommandError> {
    let firewall =
        if refresh || !matches!(protected(machine), Ok(true)) { replace(machine, &client_rules(mark, plan, dns)) } else { Ok(()) };
    // 不要用 ? 提前返回，即使一层故障也必须继续尝试另两层。
    let v4 = secure_routes(machine, "-4", plan, mark);
    let v6 = secure_routes(machine, "-6", None, mark);
    firewall.and(v4).and(v6)
}

/// 在建卡以前先阻断本机业务直出，包括未由虚拟网卡承载的 IPv6。
pub fn protect(machine: &mut impl Machine, mark: u32) -> Result<(), CommandError> {
    lock(machine, mark, None, None, true)
}

pub fn client(machine: &mut impl Machine, plan: &Plan, mark: u32, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
    if !crate::is_device_name(&plan.device)
        || dns.is_some_and(|ip| plan.cidr.contains(&ip) || i3t_model::internet::not_public(ip).is_some())
    {
        return Err(error("invalid tun or exit DNS"));
    }
    lock(machine, mark, Some(plan), dns, true)
}

/// 网络管理器重载路由或防火墙时修复本程序的规则，不改出口选择。
pub fn maintain(machine: &mut impl Machine, plan: Option<&Plan>, mark: u32, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
    if plan.is_some_and(|plan| !crate::is_device_name(&plan.device)) {
        return Err(error("invalid tun"));
    }
    lock(machine, mark, plan, dns, false)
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

fn check_interface(machine: &mut impl Machine, interface: &str) -> Result<(), CommandError> {
    if std::fs::read_to_string("/proc/sys/net/ipv4/ip_forward").map_err(|e| error(e.to_string()))?.trim() != "1" {
        return Err(error("Linux gateway requires net.ipv4.ip_forward=1"));
    }
    run(machine, Program::Ip, &format!("link show dev {interface}"))?;
    let routes = run(machine, Program::Ip, &format!("-4 route show default dev {interface}"))?;
    if !routes.lines().any(|s| s.starts_with("default") && !s.contains("linkdown")) {
        return Err(error(format!("no active default route on {interface}")));
    }
    Ok(())
}

/// 网关的转发：本程序的 nft 规则、出口网卡的上游、本机地址。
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

    /// 让规则是本程序装的那一份，再看上游和本机地址。能转发时返回网关此刻的本机 IPv4 地址（引擎拒绝发往它们的请求），
    /// 不能时返回原因。上游不通时规则照样留着：它们只放行这块网卡和指定的出口之间的转发，留着没有坏处，上游一回来就能用。
    ///
    /// # Errors
    ///
    /// 客户端的阻断还在、规则装不上、出口网卡不在或没有默认路由、没开转发、虚拟 IP 不在本机。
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
        check_interface(machine, &self.interface)?;
        let local = addresses()?;
        if !local.contains(&self.plan.own) {
            return Err(error("missing gateway address"));
        }
        Ok(Arc::new(local))
    }
}

/// TUN 的默认路由随网卡一起释放。卸载时先去掉策略规则，最后解开直出限制。
pub fn disable(machine: &mut impl Machine, client_mark: Option<u32>) -> Result<(), CommandError> {
    // 即使安装被同名外部资源拒绝，也要允许用户明确撤销已生效的部分。
    // 清理网关时尤其不能拆任何仍在生效的客户端阻断。
    let remove = read_table(machine)?.is_some_and(|table| ours(&table) && table.contains("chain protect {") == client_mark.is_some());
    if let Some(mark) = client_mark {
        for family in ["-4", "-6"] {
            let existing = policy(machine, family, None, mark, false)?;
            if existing.legacy {
                run(machine, Program::Ip, &format!("{family} rule del {LEGACY}"))?;
            }
            if existing.bypass {
                run(machine, Program::Ip, &format!("{family} rule del {}", bypass(mark)))?;
            }
            if existing.emergency {
                run(machine, Program::Ip, &format!("{family} rule del {EMERGENCY}"))?;
            }
            if existing.lookup {
                run(machine, Program::Ip, &format!("{family} rule del {RULE}"))?;
            }
            if existing.block {
                run(machine, Program::Ip, &format!("{family} route del {BLOCK}"))?;
            }
        }
    }
    if remove {
        run(machine, Program::Nft, &format!("delete table inet {TABLE}"))?;
    }
    Ok(())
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
    }

    impl Machine for System {
        fn run(&mut self, program: Program, args: &[String], input: Option<&str>) -> Result<String, CommandError> {
            let cmd = args.join(" ");
            match (program, cmd.as_str()) {
                (Program::Ip, "-j -4 rule show") => Ok(self.rules.clone().unwrap_or_else(|| "[]".into())),
                (Program::Ip, "-j -4 route show table all") => Ok(self.routes.clone().unwrap_or_else(|| "[]".into())),
                (Program::Ip, "-j -6 rule show" | "-j -6 route show table all") => Ok("[]".into()),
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

    /// 网关这边的 nft：记下装了几次，表的内容就是装进去的那一份。`ip` 命令什么都答空，也就是出口网卡没有默认路由。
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
                _ => Ok(String::new()),
            }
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
            assert!(protect(&mut sys, 1).is_err());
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
        assert!(protect(&mut sys, 1).is_err());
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
