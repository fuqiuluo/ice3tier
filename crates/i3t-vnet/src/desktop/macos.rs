//! 只管理自己的 PF 子锚和动态解析器。不替换主规则集、物理 DNS 或默认网关。
#[cfg(test)]
pub(super) mod probe;

use super::{CommandError, Ipv4Addr, Machine, Path, Plan, Policy, Program, error, scope::validate_domains};
use ipnet::Ipv4Net;
use std::fmt::Write;
use std::path::PathBuf;

const ANCHOR: &str = "com.apple/000.ice3tier";
const DNS: &str = "State:/Network/Service/ice3tier-exit/DNS";

fn run(machine: &mut impl Machine, program: Program, args: &[&str], input: Option<&str>) -> Result<String, CommandError> {
    machine.run(program, &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(), input)
}

fn pf(machine: &mut impl Machine, args: &[&str]) -> Result<String, CommandError> {
    run(machine, Program::Pfctl, args, None)
}

fn field<'a>(output: &'a str, name: &str) -> Option<&'a str> {
    output.lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':').map(str::trim))
}

fn interface(output: &str) -> Option<&str> {
    field(output, "interface")
}

/// 这条路由本身装在网卡上。`route get <网段>/<长度>` 只认网段和掩码都相同的那条，没有就退回默认路由。
fn installed(machine: &mut impl Machine, network: Ipv4Net, device: &str) -> bool {
    let Ok(text) = run(machine, Program::Route, &["-n", "get", "-inet", &network.to_string()], None) else { return false };
    field(&text, "destination") == Some(&network.network().to_string())
        && field(&text, "mask") == Some(&network.netmask().to_string())
        && interface(&text) == Some(device)
}

pub(super) fn residual(machine: &mut impl Machine) -> Result<bool, CommandError> {
    Ok(!pf(machine, &["-a", ANCHOR, "-sr"])?.trim().is_empty() || scutil(machine, &format!("show {DNS}\n"))?.contains("ServerAddresses"))
}

pub(super) fn uplink(machine: &mut impl Machine) -> Result<u32, CommandError> {
    let route = run(machine, Program::Route, &["-n", "get", "-inet", "default"], None)?;
    let name = interface(&route).ok_or_else(|| error(Program::Route, "missing default interface"))?;
    if name.starts_with("utun") || name == "lo0" {
        return Err(error(Program::Route, "default interface is not a physical uplink"));
    }
    if_addrs::get_if_addrs()
        .map_err(|e| error(Program::Route, e.to_string()))?
        .iter()
        .find(|i| i.name == name && i.ip().is_ipv4())
        .and_then(|i| i.index)
        .ok_or_else(|| error(Program::Route, "missing IPv4 interface index"))
}

fn validate(plan: &Plan) -> Result<(), CommandError> {
    if !plan.device.strip_prefix("utun").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        return Err(error(Program::Pfctl, "invalid utun device"));
    }
    Ok(())
}

fn rules(policy: &Policy) -> Result<String, CommandError> {
    let mut out = String::from("pass out quick on lo0 all no state\n");
    if let Some(plan) = &policy.tunnel {
        validate(plan)?;
        writeln!(out, "pass out quick on {} inet from {} to any no state", plan.device, plan.own).expect("writing to String");
        writeln!(out, "block drop in quick on ! {} inet from {} to any", plan.device, plan.cidr).expect("writing to String");
    }
    if let Some(port) = policy.udp {
        writeln!(out, "pass out quick inet proto udp from any port {port} to any user 0 no state").expect("writing to String");
    }
    for (port, remote) in &policy.tcp {
        let family = if remote.is_ipv4() { "inet" } else { "inet6" };
        writeln!(
            out,
            "pass out quick {family} proto tcp from any port {port} to {} port {} user 0 flags any no state",
            remote.ip(),
            remote.port()
        )
        .expect("writing to String");
    }
    out.push_str(
        "pass out quick inet proto udp from any port 68 to any port 67 no state\n\
         pass out quick inet6 proto icmp6 icmp6-type { routersol neighbrsol neighbradv } no state\n",
    );
    if policy.scope.subnets_only {
        for net in policy.blocked_nets() {
            writeln!(out, "block drop out quick inet from any to {net}").expect("writing to String");
        }
    } else {
        let lan = policy.lan_permits();
        if !lan.is_empty() {
            out.push_str("block drop out quick inet proto { tcp udp } from any to any port 53\n");
        }
        for nic in lan {
            if nic.name.is_empty() || !nic.name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(error(Program::Pfctl, "invalid LAN interface"));
            }
            writeln!(out, "pass out quick on {} inet from any to {} no state", nic.name, nic.net).expect("writing to String");
        }
        out.push_str("block drop out quick all\n");
    }
    Ok(out)
}

/// 节点的底层套接字用 `IP_BOUND_IF` 绑在上联网卡上。上联是主网卡时，它的默认路由不带作用域，网卡上也没有别的
/// 作用域路由，Darwin 只能退回非作用域的默认路由：按 0.0.0.0 做最长匹配，命中的路由还得在这块网卡上。
/// 经网卡的路由一旦盖住 0.0.0.0（比如 `0.0.0.0/1`），退回时命中的就是它，节点到 controller、中继和对端的
/// 连接全部 ENETUNREACH（#128）。所以这里的路由一律空出 0.0.0.0/8：这段地址不会作为目的地址，全局模式下
/// PF 最后的 `block drop out quick all` 照样拦着。
fn around_this_network(prefixes: Vec<Ipv4Net>) -> Vec<Ipv4Net> {
    let mut routes = Vec::new();
    for net in prefixes {
        if !net.contains(&Ipv4Addr::UNSPECIFIED) {
            routes.push(net);
        } else if net.prefix_len() < 8 {
            routes.extend(ipnet::Ipv4Subnets::new(Ipv4Addr::new(1, 0, 0, 0), net.broadcast(), 0));
        }
    }
    // 拆出来的段可能正好是另一个公司网段。
    routes.sort();
    routes.dedup();
    routes
}

/// 子网的更具体路由不能证明整个父网段都已接管。选一处没有被子网覆盖的地址；
/// 如果所有地址已经由子网覆盖，就无需再装一条父路由。
fn route_probe(network: Ipv4Net, prefixes: &[Ipv4Net]) -> Option<Ipv4Addr> {
    let mut ip = network.network();
    while let Some(child) = prefixes.iter().find(|child| child.prefix_len() > network.prefix_len() && child.contains(&ip)) {
        ip = Ipv4Addr::from(u32::from(child.broadcast()).checked_add(1)?);
        if !network.contains(&ip) {
            return None;
        }
    }
    Some(ip)
}

#[derive(Default)]
pub(super) struct Guard {
    token: PathBuf,
    snapshot: Option<String>,
    cleared: Option<crate::ExitScope>,
}

impl Guard {
    pub(super) fn init(&mut self, root: &Path) {
        self.token = root.join("internet.pf-token");
    }

    fn token(&self, machine: &mut impl Machine) -> Result<Option<String>, CommandError> {
        let Ok(value) = std::fs::read_to_string(&self.token) else { return Ok(None) };
        if value.parse::<u64>().is_err() {
            return Ok(None);
        }
        let refs = pf(machine, &["-s", "References"])?;
        Ok(refs.split(|c: char| !c.is_ascii_digit()).any(|s| s == value).then_some(value))
    }

    fn enable(&self, machine: &mut impl Machine) -> Result<(), CommandError> {
        if self.token(machine)?.is_some() && running(machine)? {
            return Ok(());
        }
        let reference = pf(machine, &["-E"])?;
        let token = reference
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                (name.trim() == "Token").then_some(value)
            })
            .and_then(|s| s.trim().parse::<u64>().ok())
            .ok_or_else(|| error(Program::Pfctl, "missing PF enable token"))?;
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.token)
            .and_then(|mut f| write!(f, "{token}"))
            .map_err(|e| error(Program::Pfctl, e.to_string()))
    }

    pub(super) fn apply(&mut self, machine: &mut impl Machine, policy: &Policy) -> Result<(), CommandError> {
        let input = rules(policy)?;
        if self.snapshot.is_some() && !matches!(self.check(machine), Ok(true)) {
            self.cleared = None;
        }
        self.snapshot = None;
        run(machine, Program::Pfctl, &["-a", ANCHOR, "-f", "-"], Some(&input))?;
        self.enable(machine)?;
        if !enabled(machine)? {
            return Err(error(Program::Pfctl, "active com.apple/* PF anchor required"));
        }
        let snapshot = pf(machine, &["-a", ANCHOR, "-sr"])?;
        let required = if policy.scope.subnets_only { policy.blocked_nets().len() } else { 1 };
        if snapshot.lines().filter(|line| line.starts_with("block drop out quick")).count() < required {
            return Err(error(Program::Pfctl, "missing outbound block"));
        }
        // PF 已建立的 state 可以越过新规则。只清理本机非回环地址发起的旧连接。
        if self.cleared.as_ref() != Some(&policy.scope) {
            let mut addresses = std::collections::BTreeSet::new();
            for addr in if_addrs::get_if_addrs().map_err(|e| error(Program::Pfctl, e.to_string()))? {
                if !addr.ip().is_loopback() && !addr.ip().is_unspecified() {
                    addresses.insert(addr.ip());
                }
            }
            for ip in addresses {
                if !policy.scope.subnets_only {
                    pf(machine, &["-k", &ip.to_string()])?;
                } else if ip.is_ipv4() {
                    for net in &policy.scope.subnets {
                        pf(machine, &["-k", &ip.to_string(), "-k", &net.to_string()])?;
                    }
                }
            }
            self.cleared = Some(policy.scope.clone());
        }
        self.snapshot = Some(snapshot);
        Ok(())
    }

    pub(super) fn check(&self, machine: &mut impl Machine) -> Result<bool, CommandError> {
        Ok(self.snapshot.is_some() && enabled(machine)? && Some(pf(machine, &["-a", ANCHOR, "-sr"])?) == self.snapshot)
    }

    pub(super) fn routes(
        &self,
        machine: &mut impl Machine,
        plan: &Plan,
        dns: Option<Ipv4Addr>,
        policy: &Policy,
    ) -> Result<(), CommandError> {
        validate(plan)?;
        let add = |machine: &mut _, network: Ipv4Net| {
            run(machine, Program::Route, &["-n", "add", "-net", &network.to_string(), "-interface", &plan.device], None).map(drop)
        };
        // 先检查公司路由，再装覆盖公网的大网段，避免已有的大网段路由掩盖 LAN 冲突。
        // 公司网段要确认发往它的包真的进了网卡，所以探测一处地址。
        let mut prefixes = around_this_network(policy.company_prefixes());
        prefixes.sort_by_key(|net| std::cmp::Reverse(net.prefix_len()));
        // 虚拟网段的路由建网卡时就在网卡上了，探测地址落在里面证明不了外面的大网段已经接管。
        let covered: Vec<Ipv4Net> = prefixes.iter().copied().chain([plan.cidr]).collect();
        for &network in &prefixes {
            let Some(ip) = route_probe(network, &covered) else { continue };
            let probe = ip.to_string();
            let get = ["-n", "get", "-inet", &probe];
            if run(machine, Program::Route, &get, None).ok().as_deref().and_then(interface) != Some(&plan.device) {
                add(machine, network)?;
                if interface(&run(machine, Program::Route, &get, None)?) != Some(&plan.device) {
                    return Err(error(Program::Route, "utun route inactive"));
                }
            }
        }
        // 公网只确认每一段路由本身在网卡上：更具体的直连、别的 VPN 的路由本来就优先，由 PF 管。
        if !policy.scope.subnets_only {
            for network in around_this_network(vec![Ipv4Net::default()]) {
                if !installed(machine, network, &plan.device) {
                    add(machine, network)?;
                    if !installed(machine, network, &plan.device) {
                        return Err(error(Program::Route, "utun route inactive"));
                    }
                }
            }
        }
        if let Some(ip) = dns {
            let show = format!("show {DNS}\n");
            let value = scutil(machine, &show)?;
            if !value.contains(&format!("0 : {ip}\n")) || !value.contains(&format!("InterfaceName : {}\n", plan.device)) {
                let script = format!(
                    "d.init\nd.add ServerAddresses * {ip}\nd.add InterfaceName {}\nd.add SupplementalMatchDomains * \"\"\nd.add SearchOrder # 1\nset {DNS}\nshow {DNS}\n",
                    plan.device
                );
                if !scutil(machine, &script)?.contains(&format!("0 : {ip}\n")) {
                    return Err(error(Program::Scutil, "failed to set exit DNS"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn dns_matches(&self, machine: &mut impl Machine, domains: &[String], ip: Ipv4Addr) -> Result<bool, CommandError> {
        let value = scutil(machine, &format!("show {DNS}\n"))?;
        let array = |key: &str| {
            let Some((_, tail)) = value.split_once(key) else { return Vec::new() };
            tail.lines()
                .take_while(|line| line.trim() != "}")
                .filter_map(|line| {
                    let (index, value) = line.trim().split_once(" : ")?;
                    index.parse::<usize>().ok().map(|_| value.trim())
                })
                .collect::<Vec<_>>()
        };
        Ok(array("ServerAddresses") == [ip.to_string()] && array("SupplementalMatchDomains") == domains)
    }

    pub(super) fn split_dns(&self, machine: &mut impl Machine, domains: &[String], ip: Ipv4Addr) -> Result<(), CommandError> {
        validate_domains(domains)?;
        if self.dns_matches(machine, domains, ip)? {
            return Ok(());
        }
        // 不绑定易失的 utun，防止接口消失后系统解析器忽略后缀规则。
        let names = domains.join(" ");
        let script =
            format!("d.init\nd.add ServerAddresses * {ip}\nd.add SupplementalMatchDomains * {names}\nd.add SearchOrder # 1\nset {DNS}\n");
        scutil(machine, &script)?;
        if !self.dns_matches(machine, domains, ip)? {
            return Err(error(Program::Scutil, "company DNS suffixes not installed"));
        }
        Ok(())
    }

    pub(super) fn clear_dns(&self, machine: &mut impl Machine) -> Result<(), CommandError> {
        scutil(machine, &format!("remove {DNS}\n"))?;
        if scutil(machine, &format!("show {DNS}\n"))?.contains("ServerAddresses") {
            return Err(error(Program::Scutil, "company DNS still active"));
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, machine: &mut impl Machine) -> Result<(), CommandError> {
        pf(machine, &["-a", ANCHOR, "-F", "rules"])?;
        if !pf(machine, &["-a", ANCHOR, "-sr"])?.trim().is_empty() {
            return Err(error(Program::Pfctl, "company exit anchor still active"));
        }
        if let Some(token) = self.token(machine)? {
            pf(machine, &["-X", &token])?;
        }
        if self.token.exists() {
            std::fs::remove_file(&self.token).map_err(|e| error(Program::Pfctl, e.to_string()))?;
        }
        Ok(())
    }
}

fn running(machine: &mut impl Machine) -> Result<bool, CommandError> {
    let info = pf(machine, &["-s", "info"])?;
    Ok(info.lines().any(|line| line.starts_with("Status: Enabled")))
}

fn enabled(machine: &mut impl Machine) -> Result<bool, CommandError> {
    if !running(machine)? {
        return Ok(false);
    }
    // 先于系统锚执行的 quick 放行会让阻断失效。无法确认标准入口时不报告“已保护”。
    for line in pf(machine, &["-sr"])?.lines().map(str::trim) {
        if line == "anchor \"com.apple/*\" all" || line == "anchor \"com.apple/*\"" {
            return Ok(true);
        }
        if line.starts_with("anchor ") || (line.starts_with("pass ") && line.split_whitespace().any(|word| word == "quick")) {
            return Ok(false);
        }
    }
    Ok(false)
}

fn scutil(machine: &mut impl Machine, script: &str) -> Result<String, CommandError> {
    run(machine, Program::Scutil, &[], Some(script))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Client, base, grant, routes, withdraw};

    fn plan() -> Plan {
        Plan { device: "utun8".into(), own: Ipv4Addr::new(10, 66, 1, 2), cidr: "10.66.0.0/16".parse().unwrap() }
    }

    #[test]
    fn pf_parses_the_generated_lock_and_scoped_permits_without_loading_them() {
        let mut policy = Policy::default();
        let locked = rules(&policy).unwrap();
        assert!(!locked.contains("utun"));
        policy.udp = Some(23330);
        policy.tunnel = Some(plan());
        policy.register(44111, "192.0.2.3:443".parse().unwrap());
        policy.register(44112, "[2001:db8::1]:8443".parse().unwrap());
        let connected = rules(&policy).unwrap();
        assert!(connected.contains("on utun8 inet from 10.66.1.2 to any no state"));
        assert!(connected.contains("block drop in quick on ! utun8 inet from 10.66.0.0/16"));
        assert!(connected.contains("port 44111 to 192.0.2.3 port 443 user 0"));
        assert!(connected.contains("port 44112 to 2001:db8::1 port 8443 user 0"));
        assert!(connected.contains("port 23330 to any user 0"));
        for script in [locked, connected] {
            assert!(script.ends_with("block drop out quick all\n"));
            // -n 只解析语法，不加载规则，不需要管理员权限。
            run(&mut crate::machine::Shell, Program::Pfctl, &["-n", "-a", ANCHOR, "-f", "-"], Some(&script)).unwrap();
        }
        policy.tunnel.as_mut().unwrap().device = "en0".into();
        assert!(rules(&policy).is_err());
    }

    #[test]
    fn pf_lan_exception_is_bound_to_the_interface_and_excludes_dns_and_company_network() {
        use crate::desktop::scope::Lan;
        let mut policy = Policy::default();
        policy.scope.allow_lan = true;
        policy.scope.subnets.push("192.168.1.0/25".parse().unwrap());
        policy.connected.push(Lan { name: "en0".into(), index: 2, net: "192.168.1.0/24".parse().unwrap() });
        let full = rules(&policy).unwrap();
        assert!(full.contains("on en0 inet from any to 192.168.1.128/25 no state"));
        assert!(!full.contains("192.168.1.0/24"));
        assert!(full.find("port 53").unwrap() < full.find("on en0").unwrap());
        policy.scope.subnets_only = true;
        let split = rules(&policy).unwrap();
        assert!(split.contains("block drop out quick inet from any to 192.168.1.0/25"));
        assert!(!split.contains("block drop out quick all") && !split.contains("on en0"));
        for script in [full, split] {
            run(&mut crate::machine::Shell, Program::Pfctl, &["-n", "-a", ANCHOR, "-f", "-"], Some(&script)).unwrap();
        }
    }

    #[derive(Default)]
    struct Mock {
        anchor: String,
        missing_root: bool,
        fail_revoke: bool,
        fail_route: bool,
        fail_dns: bool,
        fail_clear: bool,
        routes: Vec<String>,
        /// 别的网卡上的路由（直连网段、别的 VPN）。
        foreign: Vec<String>,
        dns: String,
        unlocked: bool,
    }
    impl Machine for Mock {
        fn run(&mut self, program: Program, args: &[String], input: Option<&str>) -> Result<String, CommandError> {
            let cmd = args.join(" ");
            let answer = match program {
                Program::Pfctl if cmd == "-s info" => "Status: Enabled".into(),
                Program::Pfctl if cmd == "-sr" && self.missing_root => String::new(),
                Program::Pfctl if cmd == "-sr" => "anchor \"com.apple/*\" all\n".into(),
                Program::Pfctl if cmd == "-E" => "pf enabled\nToken    : 12345\n".into(),
                Program::Pfctl if cmd == "-s References" => "Token : 12345".into(),
                Program::Pfctl if cmd.starts_with("-k ") => String::new(),
                Program::Pfctl if cmd == format!("-a {ANCHOR} -f -") => {
                    if self.fail_revoke {
                        return Err(error(program, "failed to update anchor"));
                    }
                    let rules = input.unwrap();
                    assert!(rules.contains("block drop out quick"));
                    self.anchor = rules.into();
                    String::new()
                }
                Program::Pfctl if cmd == format!("-a {ANCHOR} -sr") => self.anchor.clone(),
                Program::Pfctl if cmd == format!("-a {ANCHOR} -F rules") => {
                    self.unlocked = true;
                    self.anchor.clear();
                    String::new()
                }
                Program::Pfctl if cmd == "-X 12345" => {
                    assert!(self.unlocked);
                    String::new()
                }
                Program::Route if cmd.starts_with("-n get -inet ") => {
                    // 和 route(8) 一样：给地址按最长前缀匹配；给网段只认网段和掩码都相同的，否则退回默认路由。
                    let table = self.routes.iter().map(|net| (net, "utun8")).chain(self.foreign.iter().map(|net| (net, "en0")));
                    let table = table.map(|(net, dev)| (net.parse::<Ipv4Net>().unwrap(), dev)).collect::<Vec<_>>();
                    let found = match args[3].parse::<Ipv4Net>() {
                        Ok(exact) => table.into_iter().find(|(net, _)| *net == exact),
                        Err(_) => {
                            let ip = args[3].parse::<Ipv4Addr>().unwrap();
                            table.into_iter().filter(|(net, _)| net.contains(&ip)).max_by_key(|(net, _)| net.prefix_len())
                        }
                    };
                    match found {
                        Some((net, dev)) => format!("destination: {}\n   mask: {}\ninterface: {dev}", net.network(), net.netmask()),
                        None => "destination: default\n   mask: default\ninterface: en0".into(),
                    }
                }
                Program::Route if cmd.starts_with("-n add -net ") => {
                    assert!(cmd.ends_with(" -interface utun8"));
                    if self.fail_route {
                        return Err(error(program, "route conflict"));
                    }
                    self.routes.push(args[3].clone());
                    String::new()
                }
                Program::Scutil => {
                    let script = input.unwrap();
                    if script.contains(&format!("set {DNS}\n")) && !self.fail_dns {
                        let value = |key: &str| script.lines().find_map(|line| line.strip_prefix(key)).unwrap();
                        let ip = value("d.add ServerAddresses * ");
                        if ip == crate::desktop::scope::DNS_SINK.to_string() {
                            assert!(self.anchor.contains(&format!("to {ip}/32")) || self.anchor.contains("block drop out quick all"));
                        }
                        if script.contains("d.add InterfaceName ") {
                            self.dns = format!("0 : {ip}\nInterfaceName : utun8\n");
                        } else {
                            let domains = value("d.add SupplementalMatchDomains * ");
                            let mut dns = format!("ServerAddresses : <array> {{\n  0 : {ip}\n}}\nSupplementalMatchDomains : <array> {{\n");
                            for (index, name) in domains.split_whitespace().enumerate() {
                                writeln!(dns, "  {index} : {name}").unwrap();
                            }
                            dns.push_str("}\n");
                            self.dns = dns;
                        }
                    } else if script == format!("remove {DNS}\n") {
                        if self.fail_clear {
                            return Err(error(program, "SCDynamicStore busy"));
                        }
                        self.dns.clear();
                    }
                    self.dns.clone()
                }
                _ => panic!("unexpected {program} {cmd}"),
            };
            Ok(answer)
        }
    }

    #[test]
    fn a_route_for_the_first_local_subnet_does_not_cover_the_whole_company_network() {
        use crate::desktop::scope::Lan;
        let mut policy = Policy::default();
        policy.scope.subnets_only = true;
        policy.scope.subnets.push("192.168.0.0/16".parse().unwrap());
        policy.connected.push(Lan { name: "en0".into(), index: 3, net: "192.168.0.0/24".parse().unwrap() });
        let mut machine = Mock::default();
        let guard = Guard::default();
        guard.routes(&mut machine, &plan(), None, &policy).unwrap();
        assert_eq!(machine.routes, ["192.168.0.0/25", "192.168.0.128/25", "192.168.0.0/16"]);
        machine.routes.pop();
        guard.routes(&mut machine, &plan(), None, &policy).unwrap();
        assert_eq!(machine.routes.last().unwrap(), "192.168.0.0/16");
    }

    /// 全局模式经网卡的路由：0.0.0.0/8 以外的全部 IPv4 地址，按装的先后（小网段先装）。
    const FULL: [&str; 8] = ["1.0.0.0/8", "2.0.0.0/7", "4.0.0.0/6", "8.0.0.0/5", "16.0.0.0/4", "32.0.0.0/3", "64.0.0.0/2", "128.0.0.0/1"];

    #[test]
    fn no_route_covers_the_address_a_bound_uplink_falls_back_on() {
        // #128：上联网卡没有作用域路由时，Darwin 按 0.0.0.0 找默认路由，盖住 0.0.0.0 的路由会把它顶掉。
        let mut policy = Policy::default();
        policy.scope.subnets.push("10.215.8.0/24".parse().unwrap());
        let mut machine = Mock::default();
        Guard::default().routes(&mut machine, &plan(), None, &policy).unwrap();
        assert_eq!(machine.routes[0], "10.215.8.0/24");
        assert_eq!(machine.routes[1..], FULL);
        // 八段互不重叠，都在 0.0.0.0/8 之外，加起来正好是其余全部地址。
        let nets = FULL.map(|net| net.parse::<Ipv4Net>().unwrap());
        for (i, a) in nets.iter().enumerate() {
            assert!(a.network() >= Ipv4Addr::new(1, 0, 0, 0));
            assert!(nets[i + 1..].iter().all(|b| !a.contains(&b.network()) && !b.contains(&a.network())));
        }
        assert_eq!(nets.iter().map(|net| 1_u64 << (32 - net.prefix_len())).sum::<u64>(), (1 << 32) - (1 << 24));
        // 公司网段自己盖住 0.0.0.0 时也一样；整段都在 0.0.0.0/8 里的不装。
        let company = ["0.0.0.0/4", "0.0.0.0/8", "0.0.0.0/12", "8.0.0.0/5"].map(|net| net.parse::<Ipv4Net>().unwrap());
        assert_eq!(around_this_network(company.to_vec()), nets[..4]);
    }

    #[test]
    fn narrower_routes_neither_stand_in_for_nor_block_a_wider_route() {
        let guard = Guard::default();
        // 虚拟网段的路由建网卡时就装在网卡上，正好盖住 8.0.0.0/5 和公司网段 10.0.0.0/8 各自的网络地址；
        // 别的网卡上还有一条更具体的直连路由，也落在 8.0.0.0/5 里。
        let plan = Plan { own: Ipv4Addr::new(8, 0, 0, 2), cidr: "8.0.0.0/7".parse().unwrap(), ..plan() };
        let mut machine = Mock { routes: vec![plan.cidr.to_string()], foreign: vec!["10.0.0.0/24".into()], ..Mock::default() };
        let mut policy = Policy::default();
        guard.routes(&mut machine, &plan, None, &policy).unwrap();
        assert_eq!(machine.routes[1..], FULL);
        machine.foreign.clear();
        let plan = Plan { own: Ipv4Addr::new(10, 0, 0, 2), cidr: "10.0.0.0/16".parse().unwrap(), ..plan };
        policy.scope.subnets_only = true;
        policy.scope.subnets.push("10.0.0.0/8".parse().unwrap());
        machine.routes = vec![plan.cidr.to_string()];
        guard.routes(&mut machine, &plan, None, &policy).unwrap();
        assert_eq!(machine.routes, ["10.0.0.0/16", "10.0.0.0/8"]);
        // 巡检：删掉的那一段补回来，其余不重装。
        policy.scope.subnets_only = false;
        guard.routes(&mut machine, &plan, None, &policy).unwrap();
        machine.routes.retain(|net| net != "16.0.0.0/4");
        guard.routes(&mut machine, &plan, None, &policy).unwrap();
        assert_eq!(machine.routes.last().unwrap(), "16.0.0.0/4");
        assert_eq!(machine.routes.len(), 2 + FULL.len());
    }

    #[test]
    fn split_dns_uses_the_tunnel_or_a_blocked_address_until_explicit_cleanup() {
        use crate::desktop::{lock_down, scope::DNS_SINK};
        let root = std::env::temp_dir().join(format!("i3t-pf-dns-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut state = Client::default();
        state.guard.init(&root);
        state.desired.subnets_only = true;
        state.desired.domains = vec!["corp.example".into(), "office.example".into()];
        state.desired.subnets = vec!["10.215.8.0/24".parse().unwrap()];
        let mut machine = Mock::default();
        lock_down(&mut state, &mut machine).unwrap();
        let names = state.desired.domains.clone();
        assert!(state.guard.dns_matches(&mut machine, &names, DNS_SINK).unwrap());
        assert!(machine.anchor.contains("10.215.8.0/24"));
        assert!(!machine.anchor.contains("block drop out quick all"));
        let plan = plan();
        routes(&mut state, &mut machine, &plan, Some("1.1.1.1".parse().unwrap())).unwrap();
        assert!(state.guard.dns_matches(&mut machine, &names, plan.own).unwrap());
        assert!(machine.anchor.contains("10.66.1.2/32"));
        assert!(machine.routes.iter().all(|net| !net.ends_with("/1")));
        routes(&mut state, &mut machine, &plan, None).unwrap();
        assert!(state.guard.dns_matches(&mut machine, &names, DNS_SINK).unwrap());
        routes(&mut state, &mut machine, &plan, Some(plan.own)).unwrap();
        grant(&mut state, &mut machine, Some(&plan)).unwrap();
        machine.dns.clear();
        machine.fail_dns = true;
        assert!(base(&mut state, &mut machine).is_err());
        machine.fail_dns = false;
        withdraw(&mut state, &mut machine).unwrap();
        assert!(state.guard.dns_matches(&mut machine, &names, DNS_SINK).unwrap());
        assert!(residual(&mut machine).unwrap());
        state.guard.remove(&mut machine).unwrap();
        assert!(residual(&mut machine).unwrap());
        state.guard.clear_dns(&mut machine).unwrap();
        assert!(!residual(&mut machine).unwrap());
        std::fs::remove_dir(root).unwrap();
    }

    /// 巡检的一轮：基础阻断、经网卡的路由和解析器各自确认，都确认了才放行，否则收回。
    fn check(state: &mut Client, machine: &mut Mock, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        let base = base(state, machine);
        let path = match tunnel {
            Some((plan, dns)) => routes(state, machine, plan, dns),
            None => Ok(()),
        };
        let permitted = base.and(path).and_then(|()| grant(state, machine, tunnel.map(|(plan, _)| plan)));
        if permitted.is_err() {
            let _withdrawn = grant(state, machine, None);
        }
        permitted
    }

    #[test]
    fn partial_setup_or_link_loss_keeps_the_lock_until_explicit_off() {
        let root = std::env::temp_dir().join(format!("i3t-pf-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut state = Client::default();
        state.guard.init(&root);
        let mut machine = Mock { missing_root: true, ..Mock::default() };
        let plan = plan();
        let tunnel = Some((&plan, Some(Ipv4Addr::new(1, 1, 1, 1))));
        assert!(check(&mut state, &mut machine, tunnel).is_err());
        assert!(!state.guard.check(&mut machine).unwrap());
        // 阻断没确认时业务也引进网卡：网卡那边不转，总比走物理网卡好。解析器跟着放行一起收回。
        assert_eq!(machine.routes, FULL);
        assert!(!machine.anchor.contains("utun8") && machine.dns.is_empty());
        machine.missing_root = false;
        machine.fail_dns = true;
        assert!(check(&mut state, &mut machine, tunnel).is_err());
        assert!(state.guard.check(&mut machine).unwrap());
        assert!(!machine.anchor.contains("utun8"), "路由装上了、解析器没有：不放行");
        assert!(state.policy.tunnel.is_none());
        machine.fail_dns = false;
        state.policy.udp = Some(20330);
        state.policy.register(43210, "192.0.2.1:443".parse().unwrap());
        check(&mut state, &mut machine, tunnel).unwrap();
        assert!(machine.anchor.contains("on utun8 inet"));
        assert_eq!(machine.routes, FULL);
        // 放行之后路由被删了：这一轮收回放行，路由补上之后的那一轮再放行。
        machine.routes.clear();
        machine.fail_route = true;
        assert!(check(&mut state, &mut machine, tunnel).is_err());
        assert!(!machine.anchor.contains("utun8") && machine.dns.is_empty());
        machine.fail_route = false;
        check(&mut state, &mut machine, tunnel).unwrap();
        assert!(machine.anchor.contains("on utun8 inet") && !machine.dns.is_empty());
        // 收回时 PF 撤成了、解析器没撤掉：下一轮接着撤，不因为 PF 已经不放行就当作撤完了。
        machine.routes.clear();
        (machine.fail_route, machine.fail_clear) = (true, true);
        assert!(check(&mut state, &mut machine, tunnel).is_err());
        assert!(!machine.anchor.contains("utun8") && !machine.dns.is_empty());
        machine.fail_clear = false;
        assert!(check(&mut state, &mut machine, tunnel).is_err());
        assert!(machine.dns.is_empty(), "上一轮没撤掉的解析器这一轮撤掉");
        machine.fail_route = false;
        check(&mut state, &mut machine, tunnel).unwrap();
        machine.fail_revoke = true;
        assert!(withdraw(&mut state, &mut machine).is_err());
        assert!(!state.guard.check(&mut machine).unwrap());
        machine.fail_revoke = false;
        check(&mut state, &mut machine, None).unwrap();
        assert!(!machine.anchor.contains("utun8"));
        assert!(machine.dns.is_empty(), "撤了一半的放行连同解析器一起撤干净");
        assert!(machine.anchor.contains("port 20330") && machine.anchor.contains("port 43210"));
        crate::desktop::lock_down(&mut state, &mut machine).unwrap();
        assert!(!machine.anchor.contains("port 20330") && !machine.anchor.contains("port 43210"));
        assert!(machine.anchor.ends_with("block drop out quick all\n"));
        machine.anchor = "pass out all".into();
        assert!(!state.guard.check(&mut machine).unwrap());
        check(&mut state, &mut machine, None).unwrap();
        assert!(machine.anchor.ends_with("block drop out quick all\n"));
        assert!(!machine.unlocked);
        state.guard.remove(&mut machine).unwrap();
        assert!(machine.unlocked);
        std::fs::remove_dir(root).unwrap();
    }
}
