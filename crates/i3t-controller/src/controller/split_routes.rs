//! 网络级分流表。管理员一次替换整表，预览只读当前策略和授权，不发起探测。

use std::net::IpAddr;

use i3t_model::admin::{LogRef, NetworkId, RefKind, SplitPreview, SplitPreviewInput, SplitRouteTable, action};
use i3t_model::split::{GatewayFacts, SplitAction, SplitMatch, SplitPolicy, SplitRoutes, SplitVia};
use i3t_proto::NodeId;
use i3t_proto::flow::{Host, MAX_DOMAIN_LEN};
use serde_json::json;

use super::{Controller, Seeds, naming};
use crate::error::{Entity, Error};
use crate::netmap::VnetFacts;
use crate::store::Store;

const MAX_RULES: usize = 256;

impl Controller {
    /// # Errors
    ///
    /// 没有这个网络，或读取存储失败。
    pub fn split_routes(&self, network: NetworkId) -> Result<SplitRouteTable, Error> {
        let record = self.lock().require_network(network)?;
        Ok(SplitRouteTable { revision: record.split_routes_revision, etag: record.split_routes_etag, rules: record.split_routes.rules })
    }

    /// 按请求中的次序保存，空表清除分流。允许保留已经停用或删除的网关规则，命中它时阻断。
    ///
    /// # Errors
    ///
    /// 表已被其他人修改，规则不合法，新引用的网关不是本网络的出口，或者存储、下发失败。
    pub fn set_split_routes(&self, network: NetworkId, table: SplitRouteTable) -> Result<SplitRouteTable, Error> {
        let mut routes = SplitRoutes { rules: table.rules };
        normalize(&mut routes)?;
        let mut inner = self.lock();
        let now = inner.clock.now();
        let (revision, etag) = inner.store.atomically(|store| {
            let record = store.network(network)?.ok_or(Error::NotFound(Entity::Network))?;
            if record.split_routes_revision != table.revision || record.split_routes_etag != table.etag {
                return Err(revision_conflict());
            }
            if record.split_routes == routes {
                return Ok((table.revision, record.split_routes_etag));
            }
            let nodes = store.nodes(network)?;
            for (index, rule) in routes.rules.iter().enumerate() {
                if let SplitAction::Gateway(node) = rule.action
                    && !record.split_routes.rules.contains(rule)
                {
                    let gateway =
                        nodes.iter().find(|n| n.id == node).ok_or_else(|| Error::NotFound(Entity::Node).in_item("rules", index))?;
                    if gateway.exit.is_none() {
                        return Err(Error::ExitNotEnabled(gateway.name.clone()).in_item("rules", index));
                    }
                }
            }
            let (revision, etag) = store.set_split_routes(network, table.revision, &table.etag, &routes)?.ok_or_else(revision_conflict)?;
            let count = routes.rules.len();
            store.log_refs(
                now,
                Some(network),
                action::NETWORK_SPLIT_ROUTES_UPDATE,
                &format!("更新网络 {} 的分流规则，共 {count} 条", record.name),
                &[LogRef::new(RefKind::Network, network.0)],
                json!({ "network": network, "network_name": record.name, "count": count, "revision": revision }),
            )?;
            Ok((revision, etag))
        })?;
        if revision != table.revision {
            let refreshed = inner.refresh(network, Seeds::All, None);
            self.wake_if_needed(&inner);
            refreshed?;
        }
        Ok(SplitRouteTable { revision, etag, rules: routes.rules })
    }

    /// 以指定节点为入口，按管理员当前的配置预览。这里只判断选路和入口是否能使用该出口，
    /// 目标地址、端口等仍由出口检查。
    ///
    /// # Errors
    ///
    /// 网络或源节点不存在，目标或应用标识不合法，或读取存储失败。
    pub fn preview_split_routes(&self, network: NetworkId, input: &SplitPreviewInput) -> Result<SplitPreview, Error> {
        let host = parse_target(&input.target, input.via)?;
        if input.application.as_deref().is_some_and(|id| !valid_application(id)) {
            return Err(Error::invalid_field("application", "malformed", "请提供有效的应用标识"));
        }
        let inner = self.lock();
        let view = inner.view(network)?;
        if !view.nodes.contains_key(&input.node) {
            return Err(Error::NotFound(Entity::Node).in_field("node"));
        }
        let access = view.access();
        let policy = SplitPolicy {
            source: input.node,
            cidr: view.network.cidr,
            domain: &view.network.domain(),
            routes: &view.network.split_routes,
            revision: view.network.split_routes_revision,
        };
        let decision = policy.decide(input.via, &host, input.application.as_deref(), |gateway| {
            view.nodes.get(&gateway)?.exit.as_ref()?;
            Some(GatewayFacts {
                proxy: access.allows(input.node, gateway),
                vnet: view.can_use_gateway(&access, input.node, gateway),
                online: inner.is_online(gateway),
                no_vnet: inner.lacks_vnet(gateway) || inner.lacks_vnet(input.node),
            })
        });
        Ok(SplitPreview { etag: view.network.split_routes_etag, decision })
    }
}

fn revision_conflict() -> Error {
    Error::Conflict { with: Entity::Network, message: "分流规则已变更，请重新读取最新版本后再保存".into() }.in_field("revision")
}

/// 仅在显式继任时转移引用。普通删除保留原编号，不能让后面的规则接管流量。
pub(super) fn repoint(store: &Store, network: NetworkId, old: NodeId, new: NodeId) -> Result<(), Error> {
    let record = store.network(network)?.ok_or(Error::NotFound(Entity::Network))?;
    let mut routes = record.split_routes;
    let mut changed = false;
    for rule in &mut routes.rules {
        if let SplitAction::Gateway(node) = &mut rule.action
            && *node == old
        {
            *node = new;
            changed = true;
        }
    }
    if changed {
        store.set_split_routes(network, record.split_routes_revision, &record.split_routes_etag, &routes)?.ok_or_else(revision_conflict)?;
    }
    Ok(())
}

fn normalize(routes: &mut SplitRoutes) -> Result<(), Error> {
    let count = routes.rules.len();
    if count > MAX_RULES {
        return Err(Error::invalid_field("rules", "too_many", format!("最多配置 {MAX_RULES} 条分流规则（含默认规则）")));
    }
    for (index, rule) in routes.rules.iter_mut().enumerate() {
        let line = index + 1;
        let invalid = |message: &str| Error::invalid("malformed", format!("分流规则第 {line} 条：{message}")).in_item("rules", index);
        if (rule.matcher == SplitMatch::Default) != (line == count) {
            return Err(invalid("必须且只能在最后一条设置默认规则"));
        }
        match &mut rule.matcher {
            SplitMatch::Cidr(net) if net.addr() != net.network() => return Err(invalid("IPv4 网段不能带有主机位")),
            SplitMatch::Domain(pattern) => {
                *pattern = naming::canonical_domain(pattern);
                let domain = pattern.strip_prefix("*.").unwrap_or(pattern);
                if pattern.len() > MAX_DOMAIN_LEN || !naming::valid_external_domain(domain) {
                    return Err(invalid("请填写完整域名或以 *. 开头的子域规则，不能使用组网域名"));
                }
            }
            SplitMatch::Application(id) if !valid_application(id) => {
                return Err(invalid("应用标识须为 1 到 256 字节，不能有首尾空白或控制字符"));
            }
            _ => {}
        }
    }
    Ok(())
}

fn valid_application(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.trim() == id && !id.chars().any(char::is_control)
}

fn parse_target(raw: &str, via: SplitVia) -> Result<Host, Error> {
    let invalid = || Error::invalid_field("target", "malformed", "目标应为 IPv4 地址或域名，不带端口");
    // 与 Host 的解析顺序一致。只有域名才能去掉尾点。
    if let Ok(ip) = raw.trim().parse::<IpAddr>() {
        return match ip.to_canonical() {
            IpAddr::V4(ip) => Ok(Host::Ip(ip.into())),
            IpAddr::V6(_) => Err(Error::invalid_field("target", "unsupported", "分流预览暂不支持 IPv6")),
        };
    }
    let target = naming::canonical_domain(raw);
    if !naming::valid_target_name(&target) {
        return Err(invalid());
    }
    // HTTP 和 SOCKS5 按原文构造 Host，尾点也占用长度。虚拟网卡用 DNS 查询里的域名。
    let name = match via {
        SplitVia::Proxy => raw.trim(),
        SplitVia::Vnet => &target,
    };
    name.parse().map_err(|_| invalid())
}
