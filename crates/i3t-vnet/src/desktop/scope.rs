//! PF、WFP 与系统选路共用同一份直连网段。局域网例外不包含公司地址。
use super::{CommandError, Ipv4Addr, Policy, Program, error};
use ipnet::Ipv4Net;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Lan {
    pub name: String,
    pub index: u32,
    pub net: Ipv4Net,
}

pub(super) fn connected() -> Result<Vec<Lan>, CommandError> {
    let mut lans = Vec::new();
    for nic in if_addrs::get_if_addrs().map_err(|e| error(Program::Route, e.to_string()))? {
        if nic.is_loopback() || nic.is_p2p || !nic.is_oper_up() || nic.name == "i3t0" || nic.name.starts_with("utun") {
            continue;
        }
        let (Some(index), if_addrs::IfAddr::V4(addr)) = (nic.index, nic.addr) else { continue };
        let Ok(net) = Ipv4Net::with_netmask(addr.ip, addr.netmask) else { continue };
        if index > 0 && net.prefix_len() > 0 && net.prefix_len() < 32 && !addr.ip.is_unspecified() {
            lans.push(Lan { name: nic.name, index, net: net.trunc() });
        }
    }
    lans.sort();
    lans.dedup();
    Ok(lans)
}

/// 对同一地址，只在 TUN 上允许 DNS。网卡消失后系统解析器仍指向旧地址时不能沿物理默认路由发出查询。
impl Policy {
    pub(super) fn blocked_nets(&self) -> Vec<Ipv4Net> {
        let mut nets = self.scope.subnets.clone();
        if self.scope.subnets_only && !self.scope.domains.is_empty() {
            nets.push(Ipv4Net::from(DNS_SINK));
            if let Some(dns) = self.dns {
                nets.push(Ipv4Net::from(dns));
            }
        }
        Ipv4Net::aggregate(&nets)
    }

    pub(super) fn lan_permits(&self) -> Vec<Lan> {
        if self.scope.subnets_only || !self.scope.allow_lan {
            return Vec::new();
        }
        let mut allowed = self.connected.clone();
        // 与 Linux 一致。公网前缀即使与上联网卡直连也不能成为绕过公网出口的例外。
        allowed.retain(|lan| lan.net.network().is_private() && lan.net.broadcast().is_private());
        for company in &self.scope.subnets {
            let mut next = Vec::new();
            for mut lan in allowed {
                if company.contains(&lan.net) {
                    continue;
                }
                while lan.net.contains(company) && lan.net != *company {
                    let mut halves = lan.net.subnets(lan.net.prefix_len() + 1).expect("strictly larger than company subnet");
                    let (a, b) = (halves.next().expect("first half"), halves.next().expect("second half"));
                    let (keep, split) = if a.contains(company) { (b, a) } else { (a, b) };
                    next.push(Lan { net: keep, ..lan.clone() });
                    lan.net = split;
                }
                if lan.net != *company {
                    next.push(lan);
                }
            }
            allowed = next;
        }
        allowed
    }

    /// 全局模式再加两条 /1。macOS 不用：它得空出 0.0.0.0，见 `macos::around_this_network`。
    #[cfg(any(windows, test))]
    pub(super) fn prefixes(&self) -> Vec<Ipv4Net> {
        let mut routes = std::collections::BTreeSet::from_iter(self.company_prefixes());
        if !self.scope.subnets_only {
            routes.extend(Ipv4Net::default().subnets(1).expect("two /1 networks"));
        }
        routes.into_iter().collect()
    }

    /// 公司网段与一条更具体或相同的本地直连路由重合时，补两条更具体的 TUN 路由。
    pub(super) fn company_prefixes(&self) -> Vec<Ipv4Net> {
        let mut routes = std::collections::BTreeSet::new();
        for net in &self.scope.subnets {
            let mut exact = false;
            for lan in self.connected.iter().filter(|lan| net.contains(&lan.net)) {
                exact |= lan.net == *net;
                if let Ok(halves) = lan.net.subnets(lan.net.prefix_len() + 1) {
                    routes.extend(halves);
                }
            }
            if !exact {
                routes.insert(*net);
            }
        }
        routes.into_iter().collect()
    }
}

/// 后缀将写入 scutil / PowerShell，持久记录也须独立校验，拒绝控制字符和脚本片段。
pub(super) fn validate_domains(domains: &[String]) -> Result<(), CommandError> {
    if domains.iter().any(|name| {
        name.len() > 253
            || name.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
    }) {
        return Err(error(Program::Route, "invalid company DNS suffix"));
    }
    Ok(())
}

/// 解析器未就绪时指向显式阻断的文档保留地址。回环地址可能被监听 0.0.0.0:53 的其他解析器接收。
pub(super) const DNS_SINK: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 254);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_exception_is_disjoint_and_company_routes_win_over_connected_routes() {
        let mut policy = Policy::default();
        policy.connected.push(Lan { name: "en0".into(), index: 3, net: "192.168.1.0/24".parse().unwrap() });
        policy.scope.allow_lan = true;
        policy.scope.subnets.push("192.168.1.10/32".parse().unwrap());
        let allowed = policy.lan_permits();
        for byte in 0..=255 {
            assert_eq!(allowed.iter().any(|lan| lan.net.contains(&Ipv4Addr::new(192, 168, 1, byte))), byte != 10);
        }
        policy.scope.subnets[0] = policy.connected[0].net;
        assert!(policy.lan_permits().is_empty());
        policy.scope.subnets_only = true;
        assert_eq!(policy.prefixes(), ["192.168.1.0/25".parse::<Ipv4Net>().unwrap(), "192.168.1.128/25".parse().unwrap()]);
        policy.scope.subnets[0] = "192.168.0.0/16".parse().unwrap();
        assert_eq!(policy.prefixes().len(), 3);
        assert!(validate_domains(&["foo.example".into()]).is_ok());
        for bad in ["bad\nremove", "x' ;", "foo..bar", "."] {
            assert!(validate_domains(&[bad.into()]).is_err());
        }
    }
}
