//! 给一个节点算它的 netmap。
//!
//! 最小权限：对端只列和它有访问关系的节点；relay 列全网的（relay 不受访问规则约束）；
//! 全网节点的编号和公钥只给 relay（认证中转会话要用）；代理只给它监听的那个节点，带着用户名和密码的校验值，不带密码。
//! 对端之间备不备着 ice3proxy 从代理推出来（[`LanePairs`]），不再是节点对的设置。
//!
//! 这里算出来的内容不带版本号。版本号由下发的一方管：内容的摘要变了才加一。

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};

use i3t_model::Netmap;
use i3t_model::admin::{GroupId, NetworkId, PairSetting, Rule};
use i3t_model::netmap::{
    ExitRole, Forward, ForwardTarget, LaneMode, LocalNode, Network, Peer, PeerExit, Proxy, Reach, Relay, RelayClient, RelayRole,
    is_cloud_metadata,
};
use i3t_model::split::{SplitAction, SplitRoutes};
use i3t_proto::NodeId;
use ipnet::Ipv4Net;

use crate::access::AccessMap;
use crate::store::{ForwardRecord, GroupRecord, NetworkRecord, NodeRecord, ProxyRecord, Store, StoreError};
use crate::{node_addresses, relay_reach};

/// 下发给对端的候选端点最多这么多个。正常的节点只有几个；多出来的没有用，只会让每个对端都去探测。
pub(crate) const MAX_ENDPOINTS: usize = 16;

/// 端口转发指向的地址里，目标节点不会去连的两种（节点自己也查）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Undialable {
    /// 云平台发凭据的地址。
    CloudMetadata,
    /// 落在网络自己的地址段里：到那里的连接是到那个节点开的流。
    Overlay,
}

impl Undialable {
    /// `addr` 当端口转发指向的地址时，目标节点为什么不会去连；会去连的是 `None`。`cidr` 是网络的地址段。
    pub(crate) fn of(cidr: Ipv4Net, addr: SocketAddr) -> Option<Self> {
        match addr.ip().to_canonical() {
            ip if is_cloud_metadata(ip) => Some(Self::CloudMetadata),
            IpAddr::V4(ip) if cidr.contains(&ip) => Some(Self::Overlay),
            IpAddr::V4(_) | IpAddr::V6(_) => None,
        }
    }
}

/// 算 netmap 要用的、存储里没有的事：controller 从节点的连接和上报里知道的。
pub trait NodeFacts {
    /// 该节点被判定为不可用 UDP，写入其他节点 netmap 中对应的对端项（[`Peer::no_udp`]）。
    fn has_no_udp(&self, node: NodeId) -> bool;
}

/// 哪些节点对之间备着 ice3proxy：有一个启用了的、选了 ice3proxy 的代理，监听在其中一个节点上、
/// 出口是另一个。这样的一对两边的 netmap 里都是 `always`（两边都可能是拨号的一方），别的都是 `off`。
///
/// 下发哪一种只在 [`LanePairs::mode`] 定：选了 ice3proxy 的代理不管路上有没有 UDP 都走它，所以是 `always`；
/// `udp_fallback` 留在线上格式里给旧的 controller 和静态的 netmap，这里不再产生。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanePairs(BTreeSet<(NodeId, NodeId)>);

impl LanePairs {
    /// 从一个网络的全部代理里找出来。停用的、没有出口的、没选 ice3proxy 的代理不算。
    #[must_use]
    pub fn of(proxies: &[ProxyRecord]) -> Self {
        let wanted = proxies.iter().filter(|proxy| proxy.enabled && proxy.lane);
        Self(wanted.filter_map(|proxy| proxy.exit.map(|exit| ordered(proxy.node, exit))).collect())
    }

    /// `a` 和 `b` 之间下发什么。两个节点的先后顺序无所谓。
    #[must_use]
    pub fn mode(&self, a: NodeId, b: NodeId) -> LaneMode {
        if self.0.contains(&ordered(a, b)) { LaneMode::Always } else { LaneMode::Off }
    }
}

fn ordered(a: NodeId, b: NodeId) -> (NodeId, NodeId) {
    (a.min(b), a.max(b))
}

/// controller 从节点的上报里知道的、和虚拟网卡有关的事。和 [`NodeFacts`] 分开放，因为它们由不同的部分记着。
pub trait VnetFacts {
    /// 该节点上报未安装虚拟网卡（或为不支持虚拟网卡的旧版本），写入其他节点的 netmap（[`Netmap::no_vnet`]）。
    fn lacks_vnet(&self, node: NodeId) -> bool;
}

/// 一个节点的 netmap 里，它和某个对端之间的访问关系。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Relation {
    /// 对端可以访问本节点。
    pub inbound: bool,
    /// 本节点可以访问对端。
    pub outbound: bool,
    /// 本节点可以经这个对端透明上网。只由配置和数据库里的声明决定，不看对端在不在线。
    pub gateway: bool,
    /// 上面那个网关此刻没有连着 controller。只给界面和选择时的校验用，节点转发不看它。
    pub gateway_offline: bool,
    /// 这个对端可以经本节点透明上网。
    pub client: bool,
}

impl Relation {
    #[must_use]
    pub const fn is_empty(self) -> bool {
        !self.inbound && !self.outbound && !self.gateway && !self.client
    }
}

/// 一个网络在某一刻的全部内容。算 netmap 只读它，所以同一批节点看到的是同一份数据。
#[derive(Debug, Clone)]
pub struct NetworkView {
    pub network: NetworkRecord,
    pub nodes: BTreeMap<NodeId, NodeRecord>,
    /// 全部分组，内置的在最前面，其余按名字排。
    pub groups: Vec<GroupRecord>,
    pub rules: Vec<Rule>,
    pub proxies: Vec<ProxyRecord>,
    pub forwards: Vec<ForwardRecord>,
    pub pairs: Vec<PairSetting>,
}

impl NetworkView {
    /// 管理员授予 `client` 经 `gateway` 上网的关系。整个网络的出口授权停发着（[`ExitHold`](crate::store::ExitHold)）时
    /// 一条也没有：数据库比节点见过的旧，里面的授权要等管理员核对。
    fn internet_grant(&self, access: &AccessMap<'_>, client: NodeId, gateway: NodeId) -> Option<&ExitRole> {
        if self.network.exit_hold.is_some() {
            return None;
        }
        let role = self.nodes.get(&gateway)?.exit.as_ref()?;
        (client != gateway && role.internet_groups.iter().any(|group| access.is_member(client, *group))).then_some(role)
    }

    /// 客户端还须能理解透明上网的帧。即使离线也按最后一次落盘的 Hello 编译。
    pub(crate) fn can_use_gateway(&self, access: &AccessMap<'_>, client: NodeId, gateway: NodeId) -> bool {
        self.nodes.get(&client).is_some_and(|node| node.protocol >= i3t_model::control::INTERNET_REVISION)
            && self.allows_internet(access, client, gateway)
    }

    /// `client` 可以经 `gateway` 透明上网：网关声明过能转发（存在数据库里），管理员给 `client` 所在的分组授了权。
    /// 只看配置和声明，不看谁在线：网关和 controller 断开时数据面照常工作，授权不能跟着变。
    pub(crate) fn allows_internet(&self, access: &AccessMap<'_>, client: NodeId, gateway: NodeId) -> bool {
        let Some(role) = self.internet_grant(access, client, gateway) else { return false };
        let node = &self.nodes[&gateway];
        if role.internet_interface.is_some() {
            // 控制台选卡要求两端都理解新策略。旧客户端离线时也不能凭旧缓存使用新网关。
            node.declared.internet_managed
                && self.nodes.get(&client).is_some_and(|client| client.protocol >= i3t_model::control::MANAGED_EXIT_REVISION)
        } else {
            node.declared.internet_gateway
        }
    }

    /// 从存储里读出一个网络。网络不存在时返回 `None`。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn load(store: &Store, id: NetworkId) -> Result<Option<Self>, StoreError> {
        let Some(network) = store.network(id)? else { return Ok(None) };
        Ok(Some(Self {
            network,
            nodes: store.nodes(id)?.into_iter().map(|node| (node.id, node)).collect(),
            groups: store.groups(id)?,
            rules: store.rules(id)?,
            proxies: store.proxies(id)?,
            forwards: store.forwards(id)?,
            pairs: store.pairs(id)?,
        }))
    }

    /// 这个网络的内置分组 `All`。
    ///
    /// 每个网络建好时就有它，迁移也给旧的网络建了。真的没有时用一个不存在的编号（编号从 1 起）：
    /// 规则的两头有外键，没有规则能指向一个不存在的分组，所以它不会让任何节点多出访问关系。
    #[must_use]
    pub fn all_group(&self) -> GroupId {
        self.groups.iter().find(|group| group.builtin).map_or(GroupId(0), |group| group.id)
    }

    /// 这个网络里谁能访问谁。
    #[must_use]
    pub fn access(&self) -> AccessMap<'_> {
        AccessMap::new(self.nodes.values().map(|node| (node.id, &node.groups)), self.all_group(), &self.rules)
    }

    /// 规则算出来的访问关系：`node` 和网络里每个别的节点之间。没有关系的不在结果里。
    #[must_use]
    pub fn target_relations(&self, access: &AccessMap<'_>, node: NodeId) -> BTreeMap<NodeId, Relation> {
        let others = self.nodes.keys().copied().filter(|&other| other != node);
        others
            .map(|other| {
                let gateway = self.can_use_gateway(access, node, other);
                let relation = Relation {
                    inbound: access.allows(other, node),
                    outbound: access.allows(node, other),
                    gateway,
                    gateway_offline: gateway,
                    client: self.allows_internet(access, other, node),
                };
                (other, relation)
            })
            .filter(|(_, relation)| !relation.is_empty())
            .collect()
    }

    /// 一条端口转发现在该不该下发：启用了，目标节点的开关（可以作为端口转发的目标）打开着，监听节点被允许访问目标节点，
    /// 并且指向的地址是目标节点会去连的。
    ///
    /// 最后一条现在在新建和修改时就查，这里再查是为了以前配下的：还没有更新的节点自己不查，不能再把那样的转发下发给它。
    #[must_use]
    pub fn forward_is_deliverable(&self, access: &AccessMap<'_>, forward: &ForwardRecord) -> bool {
        let config = &forward.config;
        let switched_on = self.nodes.get(&config.target_node).is_some_and(|target| target.forward_target);
        let permitted = config.listen_node == config.target_node || access.allows(config.listen_node, config.target_node);
        let dialable = Undialable::of(self.network.cidr, config.target_addr).is_none();
        config.enabled && switched_on && self.nodes.contains_key(&config.listen_node) && permitted && dialable
    }

    fn reach_of(&self, node: &NodeRecord) -> Reach {
        node.reach.unwrap_or(self.network.reach)
    }

    fn relay_ids(&self) -> BTreeSet<NodeId> {
        self.nodes.values().filter(|node| node.relay.is_some()).map(|node| node.id).collect()
    }

    /// 算 `id` 这个节点的 netmap，版本号留 0。节点不在这个网络里时返回 `None`。
    ///
    /// `relations` 决定它的对端列表：键是对端，值是两个方向各通不通。它通常就是规则算出来的
    /// [`NetworkView::target_relations`]，变更还在按顺序生效的途中时会暂时落后于规则。
    /// `access` 是 [`NetworkView::access`] 的结果，由调用方传进来是为了给一批节点算的时候只建一次。
    /// `facts` 是存储里没有、controller 知道的事（见 [`NodeFacts`]、[`VnetFacts`]）。
    #[must_use]
    pub fn compile(
        &self,
        access: &AccessMap<'_>,
        id: NodeId,
        relations: &BTreeMap<NodeId, Relation>,
        facts: &(impl NodeFacts + VnetFacts),
    ) -> Option<Netmap> {
        let me = self.nodes.get(&id)?;
        let relays = self.relay_ids();
        let lanes = LanePairs::of(&self.proxies);

        let peers: Vec<Peer> = relations
            .iter()
            .filter(|&(&peer, relation)| peer != id && !relation.is_empty())
            .filter_map(|(peer, &relation)| Some(self.peer(me, self.nodes.get(peer)?, relation, &relays, &lanes, facts)))
            .collect();

        let deliverable = || self.forwards.iter().filter(|forward| self.forward_is_deliverable(access, forward));
        let forwards = deliverable()
            .filter(|forward| forward.config.listen_node == id)
            .map(|forward| Forward {
                id: forward.id,
                protocol: forward.config.protocol,
                bind: forward.config.bind,
                target: forward.config.target_node,
                allow_from: forward.config.allow_from.clone(),
                class: forward.config.class,
            })
            .collect();
        let forward_targets = deliverable()
            .filter(|forward| forward.config.target_node == id)
            .map(|forward| ForwardTarget {
                id: forward.id,
                protocol: forward.config.protocol,
                addr: forward.config.target_addr,
                listener: forward.config.listen_node,
                proxy_protocol: forward.config.proxy_protocol,
            })
            .collect();

        // 启用了的、有出口的才下发。出口没有启用、访问规则不让访问出口的照样下发：节点照样监听，
        // 不在组网里的目标被它拒绝，代理的状态说明为什么（见 `controller::proxies`）。
        let proxies = self
            .proxies
            .iter()
            .filter(|proxy| proxy.node == id && proxy.enabled)
            .filter_map(|proxy| {
                Some(Proxy {
                    id: proxy.id,
                    name: proxy.name.clone(),
                    bind: proxy.bind,
                    protocol: proxy.protocol,
                    exit: proxy.exit?,
                    auth: proxy.verifier(),
                    allow_from: proxy.allow_from.clone(),
                    class: proxy.class,
                    optimistic: proxy.optimistic,
                    lane: proxy.lane,
                })
            })
            .collect();

        let other_nodes = || self.nodes.values().filter(|node| node.id != id);
        // relay 的地址由 controller 自动收集，UDP 和 TCP 共用同一组地址，由节点自行选择可连通的地址。
        let relay_list = other_nodes()
            .filter(|node| node.relay.is_some())
            .map(|node| {
                let addresses: Vec<SocketAddr> =
                    node_addresses::relay_addresses(node, self.network.cidr).into_iter().map(|entry| entry.address).collect();
                Relay { id: node.id, key: node.key, name: node.name.clone(), udp: addresses.clone(), tcp: addresses }
            })
            .collect();
        let relay_clients =
            if me.relay.is_some() { other_nodes().map(|node| RelayClient { id: node.id, key: node.key }).collect() } else { Vec::new() };
        // 不用 relay 的节点不挂靠，也不为它找；对端不用 relay 的也不算。
        let shared_relays = if self.reach_of(me) == Reach::DirectOnly {
            Vec::new()
        } else {
            let peers = relations.keys().filter_map(|peer| self.nodes.get(peer)).filter(|peer| self.reach_of(peer) != Reach::DirectOnly);
            relay_reach::shared_relays(me, peers, &relays)
        };

        let no_vnet = peers.iter().map(|peer| peer.id).filter(|peer| facts.lacks_vnet(*peer)).collect();
        Some(Netmap {
            version: 0,
            network: Network {
                name: self.network.name.clone(),
                domain: self.network.domain(),
                cidr: self.network.cidr,
                routing: self.network.routing,
                max_relay_hops: self.network.max_relay_hops,
                reach: self.network.reach,
                class: self.network.class,
                ack_eliciting_threshold: self.network.ack_eliciting_threshold,
                max_ack_delay_ms: self.network.max_ack_delay_ms,
                bundle_small_packets: self.network.bundle_small_packets,
                vnet_offload: self.network.vnet_offload,
                vnet_mtu: self.network.vnet_mtu,
            },
            me: LocalNode {
                id,
                name: me.name.clone(),
                virtual_ip: me.virtual_ip,
                routing: me.routing,
                reach: me.reach,
                dial_out_only: me.dial_out_only,
                relay: me.relay.as_ref().map(|settings| RelayRole { bandwidth_mbps: settings.bandwidth_mbps }),
                exit: me.exit.clone().map(|mut role| {
                    if role.internet_interface.is_some() && !me.declared.internet_managed {
                        role.clear_internet();
                    } else {
                        role.internet_groups.clear();
                    }
                    role
                }),
                proxies,
                forwards,
                forward_targets,
                // 过滤掉固定 relay 列表中已不再具备 relay 角色的节点：节点无法连接这些地址，下发只会导致无效等待。
                pinned_relays: me.pinned_relays.iter().copied().filter(|relay| *relay != id && relays.contains(relay)).collect(),
                profile: me.profile,
                shared_relays,
            },
            peers,
            relays: relay_list,
            relay_clients,
            no_vnet,
            split_routes: self.split_routes(relations),
            split_routes_revision: self.network.split_routes_revision,
            internet: i3t_model::netmap::Internet {
                // 版本和凭据在定下这一版时填（`NetmapState::stamp_internet`）。
                revision: 0,
                tag: String::new(),
                clients: relations.iter().filter_map(|(&id, r)| r.client.then_some(id)).collect(),
                dns: relations
                    .iter()
                    .filter(|(_, r)| r.gateway)
                    .filter_map(|(&id, _)| {
                        Some(i3t_model::netmap::GatewayDns { gateway: id, address: self.nodes.get(&id)?.exit.as_ref()?.internet_dns? })
                    })
                    .collect(),
                policies: relations
                    .iter()
                    .filter(|(_, r)| r.gateway)
                    .filter_map(|(&gateway, _)| {
                        let role = self.nodes.get(&gateway)?.exit.as_ref()?;
                        role.internet_interface.as_ref()?;
                        Some(i3t_model::netmap::GatewayPolicy {
                            gateway,
                            subnets: role.internet_subnets.clone(),
                            domains: role.internet_domains.clone(),
                        })
                    })
                    .collect(),
                gateways: relations.iter().filter_map(|(&id, r)| r.gateway.then_some(id)).collect(),
                offline: relations.iter().filter_map(|(&id, r)| (r.gateway && r.gateway_offline).then_some(id)).collect(),
                // 这个 controller 不替节点选出口。
                assigned: None,
            },
        })
    }

    /// 不为分流增加对端。两个入口都不能用的出口只下发阻断，保留原来的匹配顺序，
    /// 也不暴露隐藏节点的编号。只要有一个入口能用，节点仍须按实际入口单独核对授权。
    fn split_routes(&self, relations: &BTreeMap<NodeId, Relation>) -> SplitRoutes {
        let mut routes = self.network.split_routes.clone();
        for rule in &mut routes.rules {
            if let SplitAction::Gateway(node) = rule.action {
                let visible = relations.get(&node).is_some_and(|r| r.gateway || r.outbound);
                if !visible || self.nodes.get(&node).is_none_or(|peer| peer.exit.is_none()) {
                    rule.action = SplitAction::Block;
                }
            }
        }
        routes
    }

    fn peer(
        &self,
        me: &NodeRecord,
        peer: &NodeRecord,
        relation: Relation,
        relays: &BTreeSet<NodeId>,
        lanes: &LanePairs,
        facts: &impl NodeFacts,
    ) -> Peer {
        let mut attached: Vec<_> = peer.attached.iter().copied().filter(|attachment| relays.contains(&attachment.relay)).collect();
        attached.sort_by_key(|attachment| (attachment.rtt_ms, attachment.relay));
        let (low, high) = ordered(me.id, peer.id);
        let stored = self.pairs.iter().find(|pair| pair.a == low && pair.b == high);
        Peer {
            id: peer.id,
            key: peer.key,
            name: peer.name.clone(),
            virtual_ip: peer.virtual_ip,
            inbound: relation.inbound,
            outbound: relation.outbound,
            // 只走 relay 的节点不向对端暴露自己的地址。
            endpoints: if self.reach_of(peer) == Reach::RelayOnly { Vec::new() } else { candidate_endpoints(peer) },
            attached,
            // 出口的提示只给能用它的节点。
            exit: peer.exit.as_ref().filter(|_| relation.outbound).map(|exit| PeerExit {
                lan: exit.lan,
                class: exit.class,
                optimistic: exit.optimistic,
            }),
            dial_out_only: peer.dial_out_only,
            keep_alive: stored.is_some_and(|pair| pair.keep_alive),
            lane: lanes.mode(me.id, peer.id),
            congestion: stored.and_then(|pair| pair.congestion),
            no_udp: facts.has_no_udp(peer.id),
            quality_probes: me.protocol.min(peer.protocol) >= i3t_model::control::QUALITY_PROBE_REVISION,
        }
    }
}

/// 一个节点的候选端点：它自己上报的，加上 controller 看到的来源地址。去重，保持顺序。
pub(crate) fn candidate_endpoints(node: &NodeRecord) -> Vec<SocketAddr> {
    let mut endpoints: Vec<SocketAddr> = Vec::with_capacity(node.endpoints.len() + 1);
    for endpoint in node.endpoints.iter().chain(&node.observed) {
        if !endpoints.contains(endpoint) && endpoints.len() < MAX_ENDPOINTS {
            endpoints.push(*endpoint);
        }
    }
    endpoints
}

#[cfg(test)]
mod tests {
    use i3t_model::netmap::{ListenerProtocol, Verifier};

    use super::*;

    fn node(raw: u32) -> NodeId {
        NodeId::new(raw).unwrap()
    }

    fn proxy(listening: u32, exit: Option<u32>, lane: bool, enabled: bool) -> ProxyRecord {
        ProxyRecord {
            id: 0,
            node: node(listening),
            name: String::new(),
            bind: "127.0.0.1:1080".parse().unwrap(),
            protocol: ListenerProtocol::Mixed,
            exit: exit.map(node),
            username: String::new(),
            password: String::new(),
            salt: [0; Verifier::SALT_LEN],
            enabled,
            allow_from: Vec::new(),
            class: None,
            optimistic: None,
            lane,
        }
    }

    #[test]
    fn a_pair_gets_always_from_an_enabled_proxy_with_ice3proxy_between_its_node_and_its_exit_and_off_otherwise() {
        let lanes = LanePairs::of(&[
            proxy(3, Some(1), true, true),
            // 停用的、没选 ice3proxy 的、没有出口的都不算。
            proxy(2, Some(4), true, false),
            proxy(2, Some(5), false, true),
            proxy(6, None, true, true),
        ]);
        assert_eq!((lanes.mode(node(1), node(3)), lanes.mode(node(3), node(1))), (LaneMode::Always, LaneMode::Always), "两边一样");
        for (a, b) in [(2, 4), (2, 5), (1, 2), (3, 6)] {
            assert_eq!(lanes.mode(node(a), node(b)), LaneMode::Off, "{a} 和 {b}");
        }
        assert_eq!(LanePairs::of(&[]).mode(node(1), node(3)), LaneMode::Off);
    }

    #[test]
    fn one_proxy_with_ice3proxy_is_enough_whichever_side_it_listens_on() {
        let lanes = LanePairs::of(&[proxy(1, Some(2), false, true), proxy(2, Some(1), true, true)]);
        assert_eq!(lanes.mode(node(1), node(2)), LaneMode::Always, "同一对之间还有没选它的代理，也备着");
    }
}
