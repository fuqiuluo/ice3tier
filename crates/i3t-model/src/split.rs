//! 一个网络共用一张有序的分流表。规则只选择出口，不赋予访问出口或目标的权限。

use std::net::{IpAddr, Ipv4Addr};

use i3t_proto::NodeId;
use i3t_proto::flow::Host;
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};

use crate::Netmap;
use crate::netmap::short_in_domain;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplitRoutes {
    /// 空表沿用节点原有选路。非空时最后一条必须是唯一的默认规则。
    pub rules: Vec<SplitRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplitRule {
    #[serde(rename = "match")]
    pub matcher: SplitMatch,
    pub action: SplitAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case", deny_unknown_fields)]
pub enum SplitMatch {
    Cidr(Ipv4Net),
    /// 完整域名精确匹配，开头的 `*.` 表示只匹配子域。
    Domain(String),
    /// 调用方提供的应用标识，逐字匹配。
    Application(String),
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "node", rename_all = "snake_case", deny_unknown_fields)]
pub enum SplitAction {
    Gateway(NodeId),
    Direct,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitVia {
    Vnet,
    Proxy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitDecision {
    /// 做出决定时使用的网络分流表版本。
    pub revision: u64,
    /// 从 1 起。组网目标和未配置分流的网络没有命中行。
    pub rule: Option<u32>,
    pub result: SplitResult,
    /// 规则指定的网关，即使实际预览结果为阻断也保留。
    pub gateway: Option<NodeId>,
    pub reason: Option<SplitReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitResult {
    Mesh,
    Legacy,
    Gateway,
    Direct,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitReason {
    Unavailable,
    Unauthorized,
    Offline,
    NoVnet,
}

/// 匹配的是组网范围，即使没有对应的对端也不能再交给出口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshTarget<'a> {
    Ip(Ipv4Addr),
    Name(&'a str),
}

/// 代理和虚拟网卡都保留虚拟网段及带完整网络后缀的名字。短名可能指局域网里的其他主机。
#[must_use]
pub fn mesh_target<'a>(cidr: Ipv4Net, domain: &str, host: &'a Host) -> Option<MeshTarget<'a>> {
    match host {
        Host::Ip(ip) => match ip.to_canonical() {
            IpAddr::V4(ip) if cidr.contains(&ip) => Some(MeshTarget::Ip(ip)),
            _ => None,
        },
        Host::Name(name) => {
            let full = name.as_str().strip_suffix('.').unwrap_or(name.as_str());
            short_in_domain(full, domain).map(MeshTarget::Name)
        }
    }
}

/// 已启用的网关对这个来源的两种授权和当前状态。授权不依赖在线状态。
pub struct GatewayFacts {
    pub proxy: bool,
    pub vnet: bool,
    pub online: bool,
    /// 来源或网关没有可用的虚拟网卡。
    pub no_vnet: bool,
}

impl GatewayFacts {
    fn block_reason(self, via: SplitVia) -> Option<SplitReason> {
        let allowed = match via {
            SplitVia::Proxy => self.proxy,
            SplitVia::Vnet => self.vnet,
        };
        if !allowed {
            Some(SplitReason::Unauthorized)
        } else if !self.online {
            Some(SplitReason::Offline)
        } else if via == SplitVia::Vnet && self.no_vnet {
            Some(SplitReason::NoVnet)
        } else {
            None
        }
    }
}

/// 对同一份策略使用相同的决策顺序。controller 提供配置和连接状态，节点提供下发的授权和本地可用性。
pub struct SplitPolicy<'a> {
    pub source: NodeId,
    pub cidr: Ipv4Net,
    pub domain: &'a str,
    pub routes: &'a SplitRoutes,
    pub revision: u64,
}

impl SplitPolicy<'_> {
    /// `gateway` 只在命中网关时调用，失效或未启用的出口返回 `None`。
    #[must_use]
    pub fn decide(
        &self,
        via: SplitVia,
        host: &Host,
        application: Option<&str>,
        gateway: impl FnOnce(NodeId) -> Option<GatewayFacts>,
    ) -> SplitDecision {
        let mut decision = SplitDecision { revision: self.revision, rule: None, result: SplitResult::Legacy, gateway: None, reason: None };
        if mesh_target(self.cidr, self.domain, host).is_some() || (via == SplitVia::Vnet && self.is_network_root(host)) {
            decision.result = SplitResult::Mesh;
            return decision;
        }
        let Some((line, action)) = self.routes.first_match(host, application) else {
            // 只有空表才沿用原有选路。收到缺少默认规则的残缺表时不能放行未命中的目标。
            if !self.routes.is_empty() {
                decision.result = SplitResult::Block;
            }
            return decision;
        };
        decision.rule = Some(line);
        decision.result = match action {
            SplitAction::Direct => SplitResult::Direct,
            SplitAction::Block => SplitResult::Block,
            SplitAction::Gateway(node) => {
                decision.gateway = Some(node);
                decision.reason = match gateway(node) {
                    Some(facts) if node != self.source => facts.block_reason(via),
                    _ => Some(SplitReason::Unavailable),
                };
                if decision.reason.is_some() { SplitResult::Block } else { SplitResult::Gateway }
            }
        };
        decision
    }

    /// 虚拟网卡的名称服务也负责网络根域本身（例如 home.i3t）。
    fn is_network_root(&self, host: &Host) -> bool {
        let Host::Name(name) = host else { return false };
        let name = name.as_str().strip_suffix('.').unwrap_or(name.as_str());
        name.eq_ignore_ascii_case(self.domain)
    }
}

impl Netmap {
    /// 按本机收到的分流表判断。调用方提供本机网卡状态和到网关的可用性；选中网关仍须检查具体目标权限。
    #[must_use]
    pub fn split_decision(
        &self,
        via: SplitVia,
        host: &Host,
        application: Option<&str>,
        local_vnet: bool,
        online: impl FnOnce(NodeId) -> bool,
    ) -> SplitDecision {
        let policy = SplitPolicy {
            source: self.me.id,
            cidr: self.network.cidr,
            domain: &self.network.domain,
            routes: &self.split_routes,
            revision: self.split_routes_revision,
        };
        policy.decide(via, host, application, |node| {
            let peer = self.peer(node)?;
            Some(GatewayFacts {
                proxy: peer.outbound && peer.exit.is_some(),
                vnet: self.internet.gateways.contains(&node),
                online: online(node),
                no_vnet: !local_vnet || self.no_vnet.contains(&node),
            })
        })
    }
}

impl SplitRoutes {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// 只对已经排除组网目标的请求调用。返回从 1 开始的行号和原始动作。
    /// 命中后才检查出口是否可用，不能因为不可用而跳过一行。
    fn first_match(&self, host: &Host, application: Option<&str>) -> Option<(u32, SplitAction)> {
        self.rules.iter().enumerate().find_map(|(index, rule)| {
            let matched = match (&rule.matcher, host) {
                (SplitMatch::Default, _) => true,
                (SplitMatch::Application(id), _) => application == Some(id.as_str()),
                (SplitMatch::Cidr(net), Host::Ip(ip)) => matches!(ip.to_canonical(), IpAddr::V4(addr) if net.contains(&addr)),
                (SplitMatch::Domain(pattern), Host::Name(name)) => {
                    let name = name.as_str().strip_suffix('.').unwrap_or(name.as_str());
                    if pattern.starts_with("*.") {
                        // 保留开头的点，避免 notcorp.example 命中 *.corp.example。
                        let suffix = &pattern.as_bytes()[1..];
                        name.len() > suffix.len() && name.as_bytes()[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
                    } else {
                        name.eq_ignore_ascii_case(pattern)
                    }
                }
                _ => false,
            };
            matched.then(|| (u32::try_from(index + 1).expect("规则数有上限"), rule.action))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_default_in_a_nonempty_snapshot_cannot_restore_legacy_routing() {
        let routes =
            SplitRoutes { rules: vec![SplitRule { matcher: SplitMatch::Application("editor".into()), action: SplitAction::Direct }] };
        let policy = SplitPolicy {
            source: NodeId::new(1).unwrap(),
            cidr: "10.66.0.0/16".parse().unwrap(),
            domain: "home.i3t",
            routes: &routes,
            revision: 7,
        };
        let result = policy.decide(SplitVia::Proxy, &"example.org".parse().unwrap(), None, |_| None);
        assert_eq!(result, SplitDecision { revision: 7, rule: None, result: SplitResult::Block, gateway: None, reason: None });
    }

    #[test]
    fn only_a_gateway_can_have_a_node() {
        for invalid in [
            r#"{"type":"direct","node":2}"#,
            r#"{"type":"block","unexpected":true}"#,
            r#"{"type":"gateway"}"#,
            r#"{"type":"gateway","node":0}"#,
        ] {
            assert!(serde_json::from_str::<SplitAction>(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn first_match_beats_longest_prefix_and_default_is_explicit() {
        let via = SplitAction::Gateway(NodeId::new(3).unwrap());
        let cidr = |s: &str, action| SplitRule { matcher: SplitMatch::Cidr(s.parse().unwrap()), action };
        let mut routes = SplitRoutes {
            rules: vec![
                cidr("10.0.0.0/8", via),
                cidr("10.1.0.0/16", SplitAction::Direct),
                SplitRule { matcher: SplitMatch::Default, action: SplitAction::Block },
            ],
        };
        let address = "10.1.2.3".parse().unwrap();
        assert_eq!(routes.first_match(&address, None), Some((1, via)));
        routes.rules.swap(0, 1);
        assert_eq!(routes.first_match(&address, None), Some((1, SplitAction::Direct)));
        assert_eq!(routes.first_match(&"::ffff:10.2.2.3".parse().unwrap(), None), Some((2, via)));
        assert_eq!(routes.first_match(&"example.org".parse().unwrap(), None), Some((3, SplitAction::Block)));
        assert_eq!(SplitRoutes::default().first_match(&address, None), None);
    }

    #[test]
    fn domains_respect_label_boundaries_and_apps_match_an_exact_identifier() {
        let routes = SplitRoutes {
            rules: vec![
                SplitRule { matcher: SplitMatch::Domain("*.corp.example".into()), action: SplitAction::Block },
                SplitRule { matcher: SplitMatch::Domain("corp.example".into()), action: SplitAction::Direct },
                SplitRule { matcher: SplitMatch::Application("Editor".into()), action: SplitAction::Block },
                SplitRule { matcher: SplitMatch::Default, action: SplitAction::Direct },
            ],
        };
        let hit = |host: &str, app| routes.first_match(&host.parse().unwrap(), app).unwrap().0;
        assert_eq!(hit("a.B.Corp.Example.", None), 1);
        assert_eq!(hit("corp.example", Some("Editor")), 2);
        assert_eq!(hit("notcorp.example", Some("Editor")), 3);
        assert_eq!(hit("corp.example.net", Some("editor")), 4);
        assert_eq!(hit("10.1.1.1", Some("Editor")), 3);
        assert_eq!(hit("10.1.1.1", None), 4);
    }
}
