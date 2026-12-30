//! netmap：一个节点运行所需要的全部配置。
//!
//! controller 按最小权限为每个节点单独算一份：只有它能访问或者能访问它的对端，只有它自己的代理和端口转发。
//! 节点不需要知道标签和访问规则，它拿到的是编译之后的结果（每个对端上的 [`Peer::inbound`] 和 [`Peer::outbound`]）。

use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::str::FromStr;

use i3t_proto::flow::Class;
use i3t_proto::{NodeId, PublicKey};
use ipnet::{IpNet, Ipv4Net};
use ring::digest;
use serde::{Deserialize, Serialize};

/// 一个节点的完整配置。版本号每次变更加一，节点用它确认自己应用到了哪一版。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Netmap {
    pub version: u64,
    pub network: Network,
    /// 本节点自己。
    pub me: LocalNode,
    /// 和本节点有访问关系的对端。没有被任何访问规则连通的节点不在这里。
    #[serde(default)]
    pub peers: Vec<Peer>,
    /// 网络里全部启用了的 relay，不受访问规则限制。一个 relay 同时是对端时，两个列表里都有它。
    #[serde(default)]
    pub relays: Vec<Relay>,
    /// 只有本节点启用为 relay 时才有：网络里全部节点的编号和公钥，用来认证中转会话。
    #[serde(default)]
    pub relay_clients: Vec<RelayClient>,
    /// `peers` 中未启用虚拟网卡的对端列表（已关闭、缺少权限、地址段重叠，或不支持虚拟网卡的旧版本），按节点编号排序。
    /// 本机程序发往这些节点的包立即返回"主机不可达"，不再等待。controller 尚未获知状态的节点（本次启动后尚未上报，或旧版本 controller）不在其中：
    /// 数据包仍会发送，但对端无虚拟网卡时无法接收。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_vnet: Vec<NodeId>,
    /// 透明上网的双向授权和普通节点互访分开计算。
    #[serde(default, skip_serializing_if = "Internet::is_empty")]
    pub internet: Internet,
    /// 管理员配置的出口选择，和代理、透明上网各自的授权分开。空表沿用原有选路。
    #[serde(default, skip_serializing_if = "crate::split::SplitRoutes::is_empty")]
    pub split_routes: crate::split::SplitRoutes,
    /// 网络分流表的配置版本。清空后仍然保留，与本节点的快照版本、公司出口授权版本相互独立。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub split_routes_revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Internet {
    /// 本节点公司出口授权的版本，内容每变一次加一，和普通组网的版本各走各的。撤回最后一项授权也要下发，
    /// 0 表示从未有过授权。高位是网络的授权代数（管理员每确认一次恢复加一），节点只当它是一个只增不减的数。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub revision: u64,
    /// controller 给这一版签发的凭据。节点不解释它，存下来，重连时连同版本原样报回（[`crate::control::Hello::internet`]）：
    /// controller 据此认出自己的数据库是不是比节点见过的旧。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
    /// 本节点可以选择哪些网关。
    #[serde(default)]
    pub gateways: Vec<NodeId>,
    /// 仅下发获授权网关指定的 DNS。使用列表便于带 type 标签的控制帧反序列化。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns: Vec<GatewayDns>,
    /// 仅下发控制台指定网卡的网关及其公司网段和域名。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub policies: Vec<GatewayPolicy>,
    /// 哪些节点可以经本节点上网。
    #[serde(default)]
    pub clients: Vec<NodeId>,
    /// `gateways` 里此刻没有连着 controller 的网关。只用于显示和选择时的提示：已经选中的网关照常使用，
    /// 它和 controller 断开不代表数据面断开。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offline: Vec<NodeId>,
    /// controller 替本节点定的出口，只有本机打开了 `i3t set exit-control` 才起作用。没有这一项就是 controller 不管：
    /// 现在选着什么就还是什么，本机的命令照常。它和授权同属一个版本（`revision`、`tag`）：改它要出新版本，
    /// 节点拒绝那一版授权时连它一起拒绝。旧版本的 controller 不发。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned: Option<ExitAssignment>,
}

/// controller 替一个节点定的出口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct ExitAssignment {
    /// 经哪个网关。只有明确写了 null 且方式受支持时才能关闭出口。
    pub gateway: Option<NodeId>,
    pub mode: ExitMode,
}

impl<'de> Deserialize<'de> for ExitAssignment {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 旧 controller 不发 assigned。发了就要写全，缺字段时保留本机配置和快照中的其他内容。
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Complete {
                // 让 serde 区分缺少 gateway 和显式的 null。
                #[serde(deserialize_with = "Option::deserialize")]
                gateway: Option<NodeId>,
                // 协议只接受字符串。直接反序列化枚举还会把 {"full": null} 当成 "full"。
                mode: String,
            },
            Unsupported(serde::de::IgnoredAny),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Complete { gateway, mode } => {
                let mode = match mode.as_str() {
                    "full" => ExitMode::Full,
                    "subnets" => ExitMode::Subnets,
                    _ => ExitMode::Unknown,
                };
                Self { gateway, mode }
            }
            Wire::Unsupported(_) => Self { gateway: None, mode: ExitMode::Unknown },
        })
    }
}

/// 经公司出口的是全部流量，还是只有公司网段和公司域名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitMode {
    #[default]
    Full,
    Subnets,
    /// 较新版本的 controller 定的未知方式：不能照着做，也不能因此读不出整份 netmap。
    #[serde(other)]
    Unknown,
}

impl ExitMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Subnets => "subnets",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayDns {
    pub gateway: NodeId,
    pub address: Ipv4Addr,
}

/// 即使公司网段和后缀都为空，也保留该项，以便客户端选择网关代查 DNS。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayPolicy {
    pub gateway: NodeId,
    #[serde(default)]
    pub subnets: Vec<Ipv4Net>,
    #[serde(default)]
    pub domains: Vec<String>,
}

/// 只接受不含主机位的 RFC 1918 网段，且不能和组网地址段交叠。
#[must_use]
pub fn valid_company_subnet(subnet: Ipv4Net, overlay: Ipv4Net) -> bool {
    subnet.addr() == subnet.network()
        && subnet.network().is_private()
        && subnet.broadcast().is_private()
        && !subnet.contains(&overlay.network())
        && !overlay.contains(&subnet.network())
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Internet {
    fn is_empty(&self) -> bool {
        self.revision == 0 && self.assigned.is_none() && !self.grants_anything()
    }

    /// 里面有授权：能选的网关、能用本机的客户端，或者跟着它们下发的 DNS 和网段。
    /// `assigned` 只是从授权里挑一个，本身不授权什么，不算在内。
    #[must_use]
    pub fn grants_anything(&self) -> bool {
        !(self.gateways.is_empty() && self.clients.is_empty() && self.dns.is_empty() && self.policies.is_empty())
    }
}

impl Netmap {
    /// 是否从上一版快照只更新了一次分流表。跳过中间快照时，不能排除曾经撤权。
    /// 即使授权过滤后该节点看到的规则内容没变，分流版本也会递增。
    #[must_use]
    pub fn is_split_only_update_of(&self, old: &Self) -> bool {
        let Self { version, network, me, peers, relays, relay_clients, no_vnet, internet, split_routes: _, split_routes_revision } = self;
        old.version.checked_add(1) == Some(*version)
            && old.split_routes_revision.checked_add(1) == Some(*split_routes_revision)
            && network == &old.network
            && me == &old.me
            && peers == &old.peers
            && relays == &old.relays
            && relay_clients == &old.relay_clients
            && no_vnet == &old.no_vnet
            && internet == &old.internet
    }

    /// 只比较公司出口的有效授权和 controller 定的出口。对端身份包括公钥和虚拟地址，普通 ACL、在线状态和临时端点均不参与。
    /// 只有 controller 算它、拿它判断内容变没变：节点手上的是 controller 签发的 [`Internet::tag`]，所以算法以后可以改。
    #[must_use]
    pub fn internet_digest(&self) -> Option<[u8; 32]> {
        let Internet { gateways, clients, dns, policies, assigned, .. } = &self.internet;
        let role = self.me.exit.as_ref().filter(|role| !clients.is_empty() || role.has_internet_policy());
        if gateways.is_empty() && clients.is_empty() && role.is_none() && dns.is_empty() && policies.is_empty() && assigned.is_none() {
            return None;
        }
        let ids: BTreeSet<_> = gateways.iter().chain(clients).copied().collect();
        let peers: Vec<_> = self.peers.iter().filter(|p| ids.contains(&p.id)).map(|p| (p.id, p.key, p.virtual_ip)).collect();
        let gateway = role.map(|role| {
            (
                &role.internet_interface,
                &role.internet_subnets,
                &role.internet_domains,
                role.internet_dns,
                &role.internet_groups,
                &role.ports,
            )
        });
        let policy = (self.me.id, self.me.virtual_ip, self.network.cidr, gateways, clients, dns, policies, peers, gateway);
        // 没有定出口时算出来的和没有这一项的版本一样：controller 升级后内容没变，不用给每个节点出新版本。
        let bytes = match assigned {
            Some(assigned) => serde_json::to_vec(&(policy, assigned)),
            None => serde_json::to_vec(&policy),
        };
        let bytes = bytes.expect("公司出口策略只含可序列化的值");
        Some(digest::digest(&digest::SHA256, &bytes).as_ref().try_into().expect("SHA-256 的输出是 32 字节"))
    }

    fn exit_policy(&self, gateway: NodeId) -> Option<&GatewayPolicy> {
        self.internet.policies.iter().find(|entry| entry.gateway == gateway)
    }

    #[must_use]
    pub fn exit_subnets(&self, gateway: NodeId) -> &[Ipv4Net] {
        self.exit_policy(gateway).map_or(&[], |policy| &policy.subnets)
    }

    #[must_use]
    pub fn exit_domains(&self, gateway: NodeId) -> &[String] {
        self.exit_policy(gateway).map_or(&[], |policy| &policy.domains)
    }

    #[must_use]
    pub fn exit_managed(&self, gateway: NodeId) -> bool {
        self.exit_policy(gateway).is_some()
    }

    #[must_use]
    pub fn exit_dns(&self, gateway: NodeId, fallback: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
        let explicit = self.internet.dns.iter().find(|entry| entry.gateway == gateway).map(|entry| entry.address);
        // 控制台未指定时由网关代查，不能沿用设备上一个出口的解析器。
        if self.exit_managed(gateway) { explicit } else { explicit.or(fallback) }
    }

    /// 已授权、有对端信息且没有报告关闭虚拟网卡的候选出口。包括此刻离线的（[`Self::exit_offline`]）。
    pub fn exit_candidates(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.internet.gateways.iter().copied().filter(|id| !self.no_vnet.contains(id) && self.peer(*id).is_some())
    }

    /// controller 此刻看不到这个网关在线。只用于显示和选择前的提示。
    #[must_use]
    pub fn exit_offline(&self, gateway: NodeId) -> bool {
        self.internet.offline.contains(&gateway)
    }

    #[must_use]
    pub fn peer(&self, id: NodeId) -> Option<&Peer> {
        self.peers.iter().find(|peer| peer.id == id)
    }

    #[must_use]
    pub fn relay(&self, id: NodeId) -> Option<&Relay> {
        self.relays.iter().find(|relay| relay.id == id)
    }

    /// 一个节点的名字，用来把路上的 relay 写成名字：先找 relay 列表，再找对端，最后是本节点自己。
    /// relay 不一定是对端（访问规则没有连通它们），也可能是本节点自己；哪里都没有时是 `None`，显示时写编号。
    /// 显示路的地方（`i3t routes`、`i3t status`、`i3t ping`、流结束的日志）都用它。
    #[must_use]
    pub fn node_name(&self, id: NodeId) -> Option<&str> {
        let name = self.relay(id).map(|relay| &relay.name).or_else(|| self.peer(id).map(|peer| &peer.name));
        name.or_else(|| (self.me.id == id).then_some(&self.me.name)).map(String::as_str)
    }

    /// 按虚拟 IP 找对端。
    #[must_use]
    pub fn peer_by_ip(&self, ip: Ipv4Addr) -> Option<&Peer> {
        self.peers.iter().find(|peer| peer.virtual_ip == ip)
    }

    /// 按名字找对端。`name` 可以是短名字（`nas-01`），也可以是全名（`nas-01.<网络的域名后缀>`），不区分大小写。
    #[must_use]
    pub fn peer_by_name(&self, name: &str) -> Option<&Peer> {
        let short = self.network.short_name(name);
        self.peers.iter().find(|peer| peer.name.eq_ignore_ascii_case(short))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    pub name: String,
    /// 节点全名的后缀，例如 `home.i3t`：节点 `nas-01` 的全名是 `nas-01.home.i3t`。
    pub domain: String,
    /// 虚拟地址段。落在该网段内的目标一律视为组网目标，不会被当作互联网目标交给出口。
    pub cidr: Ipv4Net,
    #[serde(default)]
    pub routing: RoutingMode,
    /// 一条路径最多经过几个 relay。
    #[serde(default = "default_max_relay_hops")]
    pub max_relay_hops: u8,
    #[serde(default)]
    pub reach: Reach,
    /// 网络的默认服务等级：代理、端口转发、出口都没有指定等级时用它；没有值时是 `auto`。
    #[serde(default)]
    pub class: Option<Class>,
    /// 节点之间的连接上，请对端攒到多于这么多个包才单独发一个确认包；这期间它有别的包要发，确认就搭在里面。
    /// 旧的 controller 不发这一项，读成 [`DEFAULT_ACK_ELICITING_THRESHOLD`]。
    #[serde(default = "default_ack_eliciting_threshold")]
    pub ack_eliciting_threshold: u32,
    /// 没攒够时，对端最多等多少毫秒就发确认。旧的 controller 不发这一项，读成 [`DEFAULT_MAX_ACK_DELAY_MS`]。
    #[serde(default = "default_max_ack_delay_ms")]
    pub max_ack_delay_ms: u32,
    /// 节点之间直连时，同一时刻要发给同一个节点的几个小网络包合成一个包发（见 [`DEFAULT_BUNDLE_SMALL_PACKETS`]）。
    /// 旧的 controller 不发这一项，读成默认值。
    #[serde(default = "default_bundle_small_packets")]
    pub bundle_small_packets: bool,
    /// 节点的虚拟网卡和内核之间是不是一大块一大块地交接数据（Linux 的分段卸载，见 [`DEFAULT_VNET_OFFLOAD`]）。
    /// 关着时网络里的节点都一个包一个包地交接；开着时每台机器自己还可以关。旧的 controller 不发这一项，读成默认值。
    #[serde(default = "default_vnet_offload")]
    pub vnet_offload: bool,
    /// 节点的虚拟网卡默认的 MTU（字节）：本机没有另外设的节点用它，见 [`Network::adapter_mtu`]。
    /// 旧的 controller 不发这一项，读成 [`DEFAULT_VNET_MTU`]。
    #[serde(default = "default_vnet_mtu")]
    pub vnet_mtu: u16,
}

impl Network {
    /// 节点的虚拟网卡该用的 MTU：本机另外设了（`local` 不是 [`DEFAULT_VNET_MTU`]）就用本机的，没有就用网络的。
    ///
    /// 本机的配置里一向写着默认值那一行，所以"还是默认值"就是"没有另外设"：这样的节点跟着网络走。
    /// controller 发来的值不在 [`VNET_MTU`] 里（不该有）时不用它，用默认值。
    #[must_use]
    pub fn adapter_mtu(&self, local: u16) -> u16 {
        if local != DEFAULT_VNET_MTU {
            local
        } else if VNET_MTU.contains(&self.vnet_mtu) {
            self.vnet_mtu
        } else {
            DEFAULT_VNET_MTU
        }
    }

    /// 去掉全名里的域名后缀；本来就是短名字时原样返回。
    #[must_use]
    pub fn short_name<'a>(&self, name: &'a str) -> &'a str {
        let name = name.strip_suffix('.').unwrap_or(name);
        short_in_domain(name, &self.domain).unwrap_or(name)
    }

    /// 一个地址是不是落在网络的虚拟地址段里。
    #[must_use]
    pub fn is_overlay_address(&self, addr: IpAddr) -> bool {
        match addr {
            IpAddr::V4(v4) => self.cidr.contains(&v4),
            IpAddr::V6(_) => false,
        }
    }
}

/// 仅去掉完整的 `.<网络域名>` 后缀。调用者已去掉末尾的根标签。
pub(crate) fn short_in_domain<'a>(name: &'a str, domain: &str) -> Option<&'a str> {
    let (short, rest) = name.split_at_checked(name.len().checked_sub(domain.len() + 1)?)?;
    rest.strip_prefix('.')?.eq_ignore_ascii_case(domain).then_some(short)
}

/// 各家云平台的实例元数据地址，和同样发凭据的容器凭据地址。
const CLOUD_METADATA: [IpAddr; 8] = [
    // 大多数云平台（AWS、GCP、Azure、OpenStack……）的实例元数据。
    IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
    // 阿里云的实例元数据。
    IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200)),
    // Azure 的平台服务地址。
    IpAddr::V4(Ipv4Addr::new(168, 63, 129, 16)),
    // AWS 的实例元数据的 IPv6 地址。
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)),
    // GCP 的实例元数据的 IPv6 地址（只有 IPv6 的虚拟机上）。
    IpAddr::V6(Ipv6Addr::new(0xfd20, 0x00ce, 0, 0, 0, 0, 0, 0x0254)),
    // AWS 上容器的凭据：ECS 的任务，EKS Pod Identity（两种地址）。
    IpAddr::V4(Ipv4Addr::new(169, 254, 170, 2)),
    IpAddr::V4(Ipv4Addr::new(169, 254, 170, 23)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0023)),
];

/// `ip` 是不是某个云平台发凭据的地址（实例元数据、容器凭据）。IPv4 映射的 IPv6 地址按里面的 IPv4 地址判断。
///
/// 能读到它就能拿到云主机的凭据，所以节点替别人连的地址里哪一种都不放行它：出口的互联网目标和局域网目标，
/// 端口转发指向的地址。controller 也不收指向它的端口转发。
#[must_use]
pub fn is_cloud_metadata(ip: IpAddr) -> bool {
    CLOUD_METADATA.contains(&ip.to_canonical())
}

pub(crate) const fn default_max_relay_hops() -> u8 {
    2
}

/// [`Network::ack_eliciting_threshold`] 的默认值。
///
/// QUIC 库自己的做法是每收到两个包就单独回一个确认包。虚拟网卡上跑着 TCP 时，回程本来就有里面那条连接自己的确认要送，
/// 再加上这些单独的确认包，回程的包数翻了一倍；回程按包数限速的线路上，能送过去的数据因此只有一半。
/// 阈值到 2 以上，回程就只剩里面的确认，实测吞吐翻倍，小包的往返延迟不变；回程没有包可搭的单向流量，确认包也少一半以上。
///
/// 取 3 而非更大值：拥塞控制窗口最小为 4 个包，阈值不超过 3 时窗口内总有足够数据包，对端收到第 4 个包即立即确认，无需触发延迟确认定时器。
/// 阈值大于窗口时，对端无法攒满，每轮均需等待定时器（[`Network::max_ack_delay_ms`]）；在定时器精度较低的系统上
/// （Windows 默认粒度为十几毫秒），实际等待时间远超预期，发送方会误判确认变慢而降速且难以恢复。
/// 实测阈值 10 时，对端等待达到十几毫秒吞吐即明显下降，25 毫秒时仅剩百分之几；阈值 4 以下不受等待时长影响。
pub const DEFAULT_ACK_ELICITING_THRESHOLD: u32 = 3;

/// [`Network::max_ack_delay_ms`] 的默认值。
///
/// 须设小：当发送方窗口无法容纳 [`Network::ack_eliciting_threshold`] 个包时，对端无法达到触发阈值，每轮都须等待该超时时间才会发送确认。
/// 实测等 25 毫秒、阈值又超过窗口时，单向流量丢掉两成到九成；等 2 毫秒时不丢。
pub const DEFAULT_MAX_ACK_DELAY_MS: u32 = 2;

pub(crate) const fn default_ack_eliciting_threshold() -> u32 {
    DEFAULT_ACK_ELICITING_THRESHOLD
}

pub(crate) const fn default_max_ack_delay_ms() -> u32 {
    DEFAULT_MAX_ACK_DELAY_MS
}

/// [`Network::bundle_small_packets`] 的默认值：合。
///
/// 一条下载在回程方向上全是小包（TCP 的确认，五六十个字节一个），一个包一个地发，包数是数据方向的一半。线路按包数限速的
/// 方向上，这些小包先把额度用完，下载的速度就卡在那里。把同时在手上的几个装进一个包，回程的包数少到几分之一。
/// 代价：小包来得很密（间隔不到两毫秒）的时候，一个小包最多多等一两毫秒凑下一个；稀的时候（ping、游戏的包）不等。
pub const DEFAULT_BUNDLE_SMALL_PACKETS: bool = true;

pub(crate) const fn default_bundle_small_packets() -> bool {
    DEFAULT_BUNDLE_SMALL_PACKETS
}

/// [`Network::vnet_offload`] 的默认值：开。
///
/// Linux 的节点和内核之间一次交接最长 64 KB 的一大块，不是一个个的包：每个包一次系统调用变成几十个包一次，CPU 是瓶颈的
/// 路径上吞吐翻倍。内核不给的机器自己退回去，别的系统上没有这回事。关掉是为了排查：经虚拟网卡的传输出了怪事时看是不是它。
pub const DEFAULT_VNET_OFFLOAD: bool = true;

pub(crate) const fn default_vnet_offload() -> bool {
    DEFAULT_VNET_OFFLOAD
}

/// [`Network::vnet_mtu`] 的默认值。
///
/// 一个 IP 包是节点之间连接上的一个数据报：路径 MTU 探测完之后一个数据报装得下一千三百多字节，1280 的包整个装得下；
/// 再大就要切成两片发。它也是 IPv6 要求链路至少送得了的包长。
pub const DEFAULT_VNET_MTU: u16 = 1280;

/// [`Network::vnet_mtu`] 的合法取值范围。下限为 IPv4 要求每台主机均可接收的最小包长，上限为以太网标准的 1500，超出可能导致报文无法送达。
pub const VNET_MTU: RangeInclusive<u16> = 576..=1500;

pub(crate) const fn default_vnet_mtu() -> u16 {
    DEFAULT_VNET_MTU
}

/// 选路模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingMode {
    /// 自动选路，表现接近时优先直连。
    #[default]
    DirectFirst,
    /// 直连和各条 relay 路径按实测代价比较，取最低的。
    LowestCost,
}

/// 对可用路径的限制，和选路模式无关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    #[default]
    Any,
    /// 不使用 relay。
    DirectOnly,
    /// 不建立直连，不向对端暴露公网地址。
    RelayOnly,
}

/// 本节点自己的配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalNode {
    pub id: NodeId,
    pub name: String,
    pub virtual_ip: Ipv4Addr,
    /// 覆盖网络的默认选路模式。
    #[serde(default)]
    pub routing: Option<RoutingMode>,
    #[serde(default)]
    pub reach: Option<Reach>,
    /// 只主动连接：不接受别人主动发来的连接，不参与打洞。
    #[serde(default)]
    pub dial_out_only: bool,
    /// 启用为 relay 时有值。没有值时本节点不转发任何包。
    #[serde(default)]
    pub relay: Option<RelayRole>,
    /// 启用为出口时有值。没有值时本节点拒绝一切目标在本机之外的建流请求（下发给它的端口转发除外）。
    #[serde(default)]
    pub exit: Option<ExitRole>,
    /// 本节点上的代理。比这一版旧的 netmap 里的 `listeners` 和 `credentials` 不再认：它们说的是去掉了的写法。
    #[serde(default)]
    pub proxies: Vec<Proxy>,
    /// 本节点负责监听的端口转发。
    #[serde(default)]
    pub forwards: Vec<Forward>,
    /// 本节点作为目标的端口转发。只有这里列出的地址，本节点才替别人去连。
    #[serde(default)]
    pub forward_targets: Vec<ForwardTarget>,
    /// 管理员固定的挂靠 relay；空表示自己挑延迟最低的。
    #[serde(default)]
    pub pinned_relays: Vec<NodeId>,
    /// 管理员为该节点指定的性能档位；未指定时使用本机配置文件中的设置。较新版本 controller 下发未知档位时
    /// 也按未指定处理。
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "tolerant_profile")]
    pub profile: Option<Profile>,
    /// 除按延迟自行选择外需额外挂靠的 relay：当部分对端无法连接本节点所选 relay 且本节点也无法连接对端挂靠的 relay 时，
    /// controller 根据各节点上报的可达 relay 列表选取两端均可连接的公共 relay，通知双方挂靠。最多 [`MAX_SHARED_RELAYS`] 个。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_relays: Vec<NodeId>,
}

/// [`LocalNode::shared_relays`] 最多几个：加上自己挑的两个，一个节点同时保持的中转会话不超过六个。
pub const MAX_SHARED_RELAYS: usize = 4;

/// 性能档位：一组预设，节点按它定线程数、缓冲和空闲回收的时间。各项的值在节点上定（`i3t-agent`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// 低占用：给一个核、几百 MB 内存的机器长期运行。
    LowFootprint,
    /// 默认。
    #[default]
    Balanced,
    /// 高速度：流量大、对端多的机器。
    HighThroughput,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::LowFootprint, Self::Balanced, Self::HighThroughput];

    /// 在 netmap 和管理接口里的写法。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LowFootprint => "low_footprint",
            Self::Balanced => "balanced",
            Self::HighThroughput => "high_throughput",
        }
    }

    /// 在配置文件和命令行里的写法。
    #[must_use]
    pub const fn spelling(self) -> &'static str {
        match self {
            Self::LowFootprint => "low-footprint",
            Self::Balanced => "balanced",
            Self::HighThroughput => "high-throughput",
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 两种写法都认：`low_footprint`（JSON）和 `low-footprint`（配置文件、命令行）。
impl FromStr for Profile {
    type Err = UnknownProfile;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL.into_iter().find(|profile| profile.as_str() == s || profile.spelling() == s).ok_or_else(|| UnknownProfile(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("未知的性能档位 {0:?}：可选值为 low-footprint、balanced、high-throughput")]
pub struct UnknownProfile(pub String);

/// netmap 中的性能档位：未知值解析为 `None`，避免因新增档位导致整份 netmap 解析失败。
fn tolerant_profile<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Profile>, D::Error> {
    let text = Option::<String>::deserialize(deserializer)?;
    Ok(text.and_then(|text| text.parse().ok()))
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RelayRole {
    /// 转发的带宽上限；没有值表示不限。
    #[serde(default)]
    pub bandwidth_mbps: Option<u32>,
}

/// 出口的设置：netmap 里本节点的出口角色，也是管理接口里出口的设置（`PUT …/exit`）和 controller 存着的那一份。
///
/// 出口不设带宽上限。为兼容旧配置仍接受 `bandwidth_mbps` 字段但不生效（未知字段一律忽略）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitRole {
    /// 允许经本节点透明上网的分组。controller 编译为节点编号后清空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internet_groups: Vec<crate::admin::GroupId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internet_dns: Option<Ipv4Addr>,
    /// 公网流量固定经该 Linux 网卡转发。旧节点由本机指定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internet_interface: Option<String>,
    /// 与公网使用同一份分组授权的公司内网。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internet_subnets: Vec<Ipv4Net>,
    /// 仅内网模式下，公司 DNS 负责的后缀及其子域。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internet_domains: Vec<String>,
    /// 公网和公司内网转发共用的目标端口白名单。默认不限，设置后只转发所列的 TCP/UDP 端口。
    /// 普通代理的 LAN 目标另由 `lan` 控制，不受此限制。公司内网必须单独列入 `internet_subnets`。
    #[serde(default)]
    pub ports: Option<Vec<u16>>,
    /// 允许把流送往本机网卡直连的网段。
    #[serde(default)]
    pub lan: bool,
    /// 把流交给本机配置的一个 SOCKS5 代理去连目标，而不是自己直接连。
    #[serde(default)]
    pub upstream_socks5: Option<SocketAddr>,
    /// 每个账期的流量配额，单位字节；没有值表示不限。算的是出口替别人搬运的互联网和局域网目标的流量，
    /// 两个方向相加，流和数据报都算。用完之后新的请求被拒绝，正在搬运的流被断开，直到下一个账期。
    #[serde(default)]
    pub quota_bytes: Option<u64>,
    /// 账期从每个月的哪一天开始（UTC 的 0 点），1 到 28。
    #[serde(default = "default_quota_reset_day")]
    pub quota_reset_day: u8,
    /// 互联网目标只连哪一种地址。域名解析出来的地址里只取这一种；目标是另一种地址时拒绝。
    #[serde(default)]
    pub family: IpFamily,
    /// 建连预算：同一个发起节点每分钟最多让出口向同一个互联网或局域网目标（主机加端口）新建多少条连接；
    /// 没有值表示不限。可以短时间用完一分钟的额度，之后按每分钟这么多的速度恢复。
    #[serde(default)]
    pub connects_per_minute: Option<u32>,
    /// 经这个出口的流的默认服务等级，排在代理自己的设置之后、网络的默认值之前。
    #[serde(default)]
    pub class: Option<Class>,
    /// 经这个出口的流用不用乐观回复（不等出口的 REPLY 就告诉客户端连上了），盖过按目标种类的默认值；
    /// 代理自己设了的话以代理的为准。没有值时按目标的种类：互联网目标用，局域网目标不用。
    #[serde(default)]
    pub optimistic: Option<bool>,
}

impl ExitRole {
    /// 含有公司出口专属配置。普通代理也可设置端口白名单，单凭该项不能判定。
    #[must_use]
    pub fn has_internet_policy(&self) -> bool {
        self.internet_interface.is_some()
            || self.internet_dns.is_some()
            || !self.internet_domains.is_empty()
            || !self.internet_subnets.is_empty()
            || !self.internet_groups.is_empty()
    }

    /// 撤回公司出口资格时保留普通代理出口的独立设置。
    pub fn clear_internet(&mut self) {
        self.internet_groups.clear();
        self.internet_interface = None;
        self.internet_subnets.clear();
        self.internet_domains.clear();
        self.internet_dns = None;
    }
}

impl Default for ExitRole {
    fn default() -> Self {
        Self {
            internet_groups: Vec::new(),
            internet_dns: None,
            internet_interface: None,
            internet_subnets: Vec::new(),
            internet_domains: Vec::new(),
            ports: None,
            lan: false,
            upstream_socks5: None,
            quota_bytes: None,
            quota_reset_day: default_quota_reset_day(),
            family: IpFamily::default(),
            connects_per_minute: None,
            class: None,
            optimistic: None,
        }
    }
}

const fn default_quota_reset_day() -> u8 {
    1
}

/// 出口连互联网目标时用的地址族。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpFamily {
    /// IPv4 和 IPv6 都可以。
    #[default]
    Any,
    Ipv4,
    Ipv6,
}

impl IpFamily {
    /// 这个地址族允许不允许 `ip`。IPv4 映射的 IPv6 地址按 IPv4 算。
    #[must_use]
    pub fn admits(self, ip: IpAddr) -> bool {
        match (self, ip.to_canonical()) {
            (Self::Any, _) | (Self::Ipv4, IpAddr::V4(_)) | (Self::Ipv6, IpAddr::V6(_)) => true,
            (Self::Ipv4, IpAddr::V6(_)) | (Self::Ipv6, IpAddr::V4(_)) => false,
        }
    }
}

/// 一个和本节点有访问关系的对端。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub id: NodeId,
    pub key: PublicKey,
    pub name: String,
    pub virtual_ip: Ipv4Addr,
    /// 这个对端可以访问本节点：本节点接受它开过来的流。
    pub inbound: bool,
    /// 本节点可以访问这个对端。
    pub outbound: bool,
    /// 对端上报的 UDP 候选端点。
    #[serde(default)]
    pub endpoints: Vec<SocketAddr>,
    /// 对端挂靠的 relay，按它到 relay 的延迟从低到高排。经 relay 到达它时，最后一跳必须是其中之一。
    #[serde(default)]
    pub attached: Vec<Attachment>,
    /// 对端启用了出口时有值。只用来让入口尽早失败，对端自己还会再查一遍。
    #[serde(default)]
    pub exit: Option<PeerExit>,
    #[serde(default)]
    pub dial_out_only: bool,
    /// 到这个对端的连接常驻，不因为没有流而关闭。
    #[serde(default)]
    pub keep_alive: bool,
    /// 和这个对端之间备不备着 ice3proxy（lane）。controller 只给有选了 ice3proxy 的代理（[`Proxy::lane`]）的一对
    /// 下发 `always`：代理监听的节点和它的出口，两边的 netmap 里是同一个值；别的都是 `off`。备着 lane 也只有这种代理的流走它，
    /// 端口转发及其他流仍沿用共用连接。较新版本 controller 下发未知值时按 `off` 处理。
    #[serde(default, deserialize_with = "tolerant_lane_mode")]
    pub lane: LaneMode,
    /// 和这个对端之间的连接用哪种拥塞控制；没有值时用节点自己的默认（BBR）。一对节点各自的 netmap 里互相看到同一个值，
    /// 两端各自按该设置控制自身出站方向，仅对后续新建连接生效。较新版本 controller 下发未知值时按未设置处理。
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "tolerant_congestion")]
    pub congestion: Option<Congestion>,
    /// 对端无法使用 UDP：其已连接的 relay 均未走 UDP（由 controller 判定，见管理接口 `Node.no_udp`）。
    /// 在 `udp_fallback` 模式下，即使本节点到 relay 这一跳使用 UDP，经 relay 到该对端的路径仍视为无 UDP 路径（路径中必有一段走其 TCP）。
    /// 直连时忽略该标志：直连全程均走 UDP（此类节点发出的 UDP 有时仍可到达个别对端）。
    /// 旧版本 controller 不会下发该字段，默认解析为 `false`；旧版本节点会忽略该字段。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_udp: bool,
    /// 允许向该对端发送分方向的质量探测。旧 controller 和旧节点不参与。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quality_probes: bool,
}

/// netmap 中的拥塞控制设置：未知值解析为 `None`，避免因新增取值导致整份 netmap 解析失败。
fn tolerant_congestion<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Congestion>, D::Error> {
    let text = Option::<String>::deserialize(deserializer)?;
    Ok(text.and_then(|text| text.parse().ok()))
}

/// 连接用哪种拥塞控制。只有程序里已经有的两种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Congestion {
    /// 自己写的 BBR，节点的默认：不把随机丢包当作拥塞，长距离、有丢包的链路上快得多。
    Bbr,
    /// QUIC 库自带的 Cubic：每次丢包都减速。和别的 Cubic 流共用一个很深的缓冲时比 BBR 抢得到带宽。
    Cubic,
}

impl Congestion {
    /// 在 netmap、管理接口和命令行里的写法。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bbr => "bbr",
            Self::Cubic => "cubic",
        }
    }
}

impl fmt::Display for Congestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Congestion {
    type Err = UnknownCongestion;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [Self::Bbr, Self::Cubic].into_iter().find(|algorithm| algorithm.as_str() == s).ok_or_else(|| UnknownCongestion(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("未知的拥塞控制算法 {0:?}：可选值为 bbr、cubic")]
pub struct UnknownCongestion(pub String);

/// netmap 中的 ice3proxy 设置：未知值解析为 `off`，避免因新增取值导致整份 netmap 解析失败。
fn tolerant_lane_mode<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<LaneMode, D::Error> {
    let text = String::deserialize(deserializer)?;
    Ok(text.parse().unwrap_or_default())
}

/// 一对节点之间备不备着 ice3proxy（lane，每条流一条只属于它的 TCP），备着时什么时候用。
///
/// 要求两端至少有一方启用了 relay 且另一方可连接其 TCP 端口（见 [`Relay::tcp`]），否则不生效，按 `off` 处理。
/// 只有要求走 ice3proxy 的流（选了它的代理的 TCP 流）会用它；UDP 应用的数据、端口转发和别的流始终走共用的连接。
///
/// `Default` 是 `Off`：netmap 里没有这一项（旧的 controller）时就是不用。controller 现在只下发 `off` 和 `always`；
/// `udp_fallback` 留在线上格式里，旧的 controller 和静态的 netmap 还会写它，节点照旧认。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaneMode {
    /// 不用：所有的流都在共用的连接上。
    #[default]
    Off,
    /// 共用的连接到对端的路上没有 UDP（UDP 不通、只能经 relay 的 TCP 中转）时，新的 TCP 流走 ice3proxy。
    /// 拨号方也仅在此情况下发起拨号，UDP 恢复一段时间后释放连接：双方均存在 UDP 路径时不建立连接。
    UdpFallback,
    /// 能开出 ice3proxy 时新的 TCP 流都走它。拨号方一直拨着。
    Always,
}

impl LaneMode {
    /// 在 netmap、管理接口和命令行里的写法。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::UdpFallback => "udp_fallback",
            Self::Always => "always",
        }
    }
}

impl fmt::Display for LaneMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LaneMode {
    type Err = UnknownLaneMode;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [Self::Off, Self::UdpFallback, Self::Always]
            .into_iter()
            .find(|mode| mode.as_str() == s)
            .ok_or_else(|| UnknownLaneMode(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("未知的 ice3proxy 设置 {0:?}：可选值为 off、udp_fallback、always")]
pub struct UnknownLaneMode(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub relay: NodeId,
    pub rtt_ms: u32,
    /// 非节点按延迟自选，而是 controller 为使无法连接其自选 relay 的对端可达而指定额外挂靠的 relay
    /// （[`LocalNode::shared_relays`]）。controller 计算公共 relay 缺口时仅参考节点自选列表，避免结果反复震荡。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PeerExit {
    #[serde(default)]
    pub lan: bool,
    /// 这个出口的默认服务等级（[`ExitRole::class`]）。入口给经它出去的流挑等级时要用。
    #[serde(default)]
    pub class: Option<Class>,
    /// 这个出口的乐观回复设置（[`ExitRole::optimistic`]）。入口决定等不等 REPLY 时要用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimistic: Option<bool>,
}

/// 一个启用了的 relay。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relay {
    pub id: NodeId,
    pub key: PublicKey,
    pub name: String,
    /// 它的 UDP 地址，按要试的顺序。由 controller 下发时和 `tcp` 是同一组：controller 找出来的地址，
    /// 节点并行探测并采用响应的地址。并非每个地址均可达：哪个节点能连通，该 relay 就服务于哪个节点。
    #[serde(default)]
    pub udp: Vec<SocketAddr>,
    /// 其 TCP 地址，供无法使用 UDP 的节点连接。
    #[serde(default)]
    pub tcp: Vec<SocketAddr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayClient {
    pub id: NodeId,
    pub key: PublicKey,
}

/// 一个代理：在本节点的 `bind` 上监听，请求经出口节点 `exit` 出去。
///
/// 目标在组网里的（节点的虚拟 IP、带网络域名后缀的节点名）不经出口，直接去那个节点；
/// 写成私有地址的目标是出口所在的局域网，要出口打开了局域网。出口不能是本节点自己。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proxy {
    /// controller 上的编号，节点上报这个代理的状态时按它对上。静态模式的 netmap 里自己编，不重复就行。
    pub id: u32,
    pub name: String,
    pub bind: SocketAddr,
    #[serde(default)]
    pub protocol: ListenerProtocol,
    /// 请求经哪个节点出去。
    pub exit: NodeId,
    /// 用户名与密码校验值。缺省表示不启用认证，仅允许用于回环地址；绑定在非回环地址且未配置认证的代理，节点一律拒绝启动。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Verifier>,
    /// 来源白名单；空表示不限制。
    #[serde(default)]
    pub allow_from: Vec<IpNet>,
    /// 这个代理上的流的服务等级；没有值时看出口和网络的默认值。
    #[serde(default)]
    pub class: Option<Class>,
    /// 乐观回复：`true` 时不等对端的应答就告诉客户端连上了，`false` 时一律等。
    /// 没有值时看出口的设置，出口也没有设时按目标的种类：互联网目标不等，组网目标（节点的服务、局域网）等。
    #[serde(default)]
    pub optimistic: Option<bool>,
    /// 该代理的 TCP 流（CONNECT 与明文 HTTP 转发）走 ice3proxy：若与对端之间配置了 lane
    /// （对应对端的 [`Peer::lane`] 非 `off`）则一律走 lane，无法建立 lane 时回退至共用连接。controller 为该代理的监听节点与出口节点之间
    /// 下发 `always`，因此经出口的流均走 ice3proxy；发往组网内其他节点的流通常未配置 lane，仍沿用共用连接。
    /// UDP 数据报不走 ice3proxy。旧版本 controller 不会下发该字段，默认解析为 `false`：节点不将流量走 ice3proxy，直至 controller 同步更新。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lane: bool,
}

/// 一个监听端口说哪种代理协议。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListenerProtocol {
    /// 两种都说：看客户端发来的第一个字节，`0x05` 是 SOCKS5，别的是 HTTP。
    #[default]
    Mixed,
    Socks5,
    Http,
}

impl ListenerProtocol {
    /// 在 netmap、管理接口和命令行里的写法。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            Self::Socks5 => "socks5",
            Self::Http => "http",
        }
    }
}

impl fmt::Display for ListenerProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ListenerProtocol {
    type Err = UnknownListenerProtocol;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [Self::Mixed, Self::Socks5, Self::Http]
            .into_iter()
            .find(|protocol| protocol.as_str() == s)
            .ok_or_else(|| UnknownListenerProtocol(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("未知的代理协议 {0:?}：可选值为 mixed、socks5、http")]
pub struct UnknownListenerProtocol(pub String);

/// 代理的用户名和密码的校验值：`SHA-256(盐 ‖ SHA-256(用户名) ‖ 密码)`。
///
/// 监听节点仅需校验凭据，下发校验值而非明文密码，读取 netmap 者无法据此登录。每个代理使用独立随机盐值并在修改密码时更换，
/// 避免相同密码产生相同校验值。用户名先哈希为定长再拼接密码，以消除两段边界歧义。
/// 密码是管理员写的，可能不长，所以校验值和 netmap 一样只该在节点和 controller 手里。
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verifier {
    pub salt: Hex<{ Verifier::SALT_LEN }>,
    pub hash: Hex<{ Verifier::HASH_LEN }>,
}

impl Verifier {
    pub const SALT_LEN: usize = 16;
    pub const HASH_LEN: usize = 32;

    /// 按 `salt` 算出 `username` 和 `password` 的校验值。
    #[must_use]
    pub fn derive(salt: [u8; Self::SALT_LEN], username: &[u8], password: &[u8]) -> Self {
        let name = digest::digest(&digest::SHA256, username);
        let mut context = digest::Context::new(&digest::SHA256);
        context.update(&salt);
        context.update(name.as_ref());
        context.update(password);
        let hash = context.finish().as_ref().try_into().expect("SHA-256 的输出是 32 字节");
        Self { salt: Hex(salt), hash: Hex(hash) }
    }

    /// 客户端给的用户名和密码按同一个盐算出来的哈希。比较要由调用者做成常量时间的。
    #[must_use]
    pub fn hash_of(&self, username: &[u8], password: &[u8]) -> [u8; Self::HASH_LEN] {
        Self::derive(self.salt.0, username, password).hash.0
    }
}

/// 校验值不是密码，但打出来也没有用，日志里只留盐的开头。
impl fmt::Debug for Verifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Verifier({:02x}{:02x}…)", self.salt.0[0], self.salt.0[1])
    }
}

/// 定长的字节串，文本形式是小写十六进制。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hex<const N: usize>(pub [u8; N]);

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("应为 {0} 个十六进制字符")]
pub struct InvalidHex(usize);

impl<const N: usize> FromStr for Hex<N> {
    type Err = InvalidHex;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let digits = s.as_bytes();
        if digits.len() != 2 * N {
            return Err(InvalidHex(2 * N));
        }
        let mut bytes = [0; N];
        for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            let text = std::str::from_utf8(pair).map_err(|_| InvalidHex(2 * N))?;
            *byte = u8::from_str_radix(text, 16).map_err(|_| InvalidHex(2 * N))?;
        }
        Ok(Self(bytes))
    }
}

impl<const N: usize> Serialize for Hex<N> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, const N: usize> Deserialize<'de> for Hex<N> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardProtocol {
    Tcp,
    Udp,
}

/// 一条端口转发的监听一侧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    /// 转发的编号，建流请求里靠它指明是哪一条。
    pub id: u32,
    pub protocol: ForwardProtocol,
    /// 监听地址。IP 是本节点的虚拟 IP 时只对组网里被允许的节点可达：经虚拟网卡来的连到这个地址上的监听，
    /// 经流来的（没有网卡的节点、SOCKS5 入口）由目标一侧接住。监听在全部地址上（`0.0.0.0`、`[::]`）的对组网里的节点也一样，
    /// 来源白名单按发起节点的虚拟 IP 匹配；仅监听在其他特定地址上的端口，组网节点无法通过流访问。
    pub bind: SocketAddr,
    pub target: NodeId,
    #[serde(default)]
    pub allow_from: Vec<IpNet>,
    /// 这条转发上的流的服务等级；没有值时用网络的默认值。
    #[serde(default)]
    pub class: Option<Class>,
}

/// 一条端口转发的目标一侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardTarget {
    pub id: u32,
    pub protocol: ForwardProtocol,
    /// 本节点要去连的地址：回环地址或者本机所在局域网里的地址。
    pub addr: SocketAddr,
    /// 监听这条转发的节点。只有它开过来的流才能用这一条。
    pub listener: NodeId,
    /// 连上之后先给目标发一个 PROXY protocol 的头，说出发起节点的虚拟 IP（只有 TCP 的转发有）。
    /// 旧版本节点不识别该字段，保持默认不发送。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_protocol: Option<ProxyProtocol>,
}

/// PROXY protocol 的哪一版（HAProxy 的规范）：v1 是一行文字，v2 是二进制的头。服务说它认哪一版就用哪一版。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProtocol {
    V1,
    V2,
}

impl ProxyProtocol {
    /// 在 netmap、管理接口和命令行里的写法。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V1 => "v1",
            Self::V2 => "v2",
        }
    }
}

impl fmt::Display for ProxyProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProxyProtocol {
    type Err = UnknownProxyProtocol;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [Self::V1, Self::V2].into_iter().find(|version| version.as_str() == s).ok_or_else(|| UnknownProxyProtocol(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("未知的 PROXY protocol 版本 {0:?}：可选值为 v1、v2")]
pub struct UnknownProxyProtocol(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_optional_and_an_unknown_one_reads_as_none() {
        let mut netmap = minimal();
        assert_eq!(netmap.me.profile, None);
        assert!(!serde_json::to_string(&netmap).unwrap().contains("profile"), "没有选档位时 netmap 里不出现这个字段");
        netmap.me.profile = Some(Profile::LowFootprint);
        let json = serde_json::to_value(&netmap).unwrap();
        assert_eq!(json["me"]["profile"], "low_footprint");
        assert_eq!(serde_json::from_value::<Netmap>(json.clone()).unwrap(), netmap);
        let mut newer = json;
        newer["me"]["profile"] = "turbo".into();
        assert_eq!(serde_json::from_value::<Netmap>(newer).unwrap().me.profile, None);
    }

    #[test]
    fn profiles_read_in_both_spellings() {
        for profile in Profile::ALL {
            assert_eq!(profile.as_str().parse::<Profile>().unwrap(), profile);
            assert_eq!(profile.spelling().parse::<Profile>().unwrap(), profile);
        }
        assert!("fast".parse::<Profile>().is_err());
    }

    #[test]
    fn cloud_metadata_addresses_are_recognised_in_every_form() {
        let listed = [
            "169.254.169.254",
            "100.100.100.200",
            "168.63.129.16",
            "fd00:ec2::254",
            "fd20:ce::254",
            "169.254.170.2",
            "169.254.170.23",
            "fd00:ec2::23",
            "::ffff:169.254.169.254",
            "::ffff:169.254.170.2",
        ];
        for address in listed {
            assert!(is_cloud_metadata(address.parse().unwrap()), "{address}");
        }
        for address in ["169.254.169.253", "169.254.170.3", "192.168.1.1", "127.0.0.1", "fd00:ec2::255", "fd20:ce::255"] {
            assert!(!is_cloud_metadata(address.parse().unwrap()), "{address}");
        }
    }

    fn minimal() -> Netmap {
        serde_json::from_value(serde_json::json!({
            "version": 3,
            "network": { "name": "home", "domain": "home.i3t", "cidr": "10.66.0.0/16" },
            "me": { "id": 1, "name": "laptop", "virtual_ip": "10.66.0.1" },
            "peers": [{
                "id": 2, "key": PublicKey::from_bytes([2; 32]).to_string(), "name": "nas-01", "virtual_ip": "10.66.0.2",
                "inbound": true, "outbound": true
            }]
        }))
        .unwrap()
    }

    #[test]
    fn only_a_consecutive_split_change_can_leave_other_netmap_consumers_untouched() {
        use crate::split::{SplitAction, SplitMatch, SplitRule};

        let old = minimal();
        let mut next = old.clone();
        next.version += 1;
        next.split_routes_revision += 1;
        assert!(next.is_split_only_update_of(&old));
        next.split_routes.rules.push(SplitRule { matcher: SplitMatch::Default, action: SplitAction::Block });
        assert!(next.is_split_only_update_of(&old));
        assert!(!next.is_split_only_update_of(&next));
        assert!(!old.is_split_only_update_of(&next));
        let also = |change: fn(&mut Netmap)| {
            let mut other = next.clone();
            change(&mut other);
            assert!(!other.is_split_only_update_of(&old));
        };
        also(|m| m.version -= 1);
        also(|m| m.version += 1);
        also(|m| m.split_routes_revision += 1);
        also(|m| m.split_routes_revision -= 1);
        also(|m| m.network.cidr = "10.67.0.0/16".parse().unwrap());
        also(|m| m.me.exit = Some(ExitRole::default()));
        also(|m| m.peers[0].inbound = false);
        also(|m| m.internet.gateways.push(m.peers[0].id));
        also(|m| m.no_vnet.push(m.peers[0].id));
    }

    #[test]
    fn an_empty_internet_policy_still_carries_the_revocation_revision() {
        let mut map = minimal();
        assert_eq!(map.internet.revision, 0);
        assert!(serde_json::to_value(&map).unwrap().get("internet").is_none());
        map.internet.revision = 1_800_000_000_000_012;
        let bytes = serde_json::to_vec(&map).unwrap();
        assert_eq!(serde_json::from_slice::<Netmap>(&bytes).unwrap(), map);
        assert!(map.internet_digest().is_none());
    }

    #[test]
    fn internet_digest_tracks_grants_and_identities_only() {
        let mut map = minimal();
        map.me.exit = Some(ExitRole { ports: Some(vec![443]), ..ExitRole::default() });
        assert!(map.internet_digest().is_none(), "普通代理设置不影响公司出口");
        let gateway = map.peers[0].id;
        map.internet.gateways.push(gateway);
        let grant = map.internet_digest().unwrap();
        map.internet.revision = 99;
        map.internet.tag = "issued".into();
        map.version += 1;
        map.network.name = "new".into();
        map.me.name = "new".into();
        map.peers[0].name = "new".into();
        map.peers[0].inbound = false;
        map.peers[0].outbound = false;
        map.peers[0].endpoints.push("192.0.2.2:1234".parse().unwrap());
        map.no_vnet.push(gateway);
        map.internet.offline.push(gateway);
        map.me.exit = None;
        assert_eq!(map.internet_digest(), Some(grant));
        let changed = |map: &mut Netmap, change: fn(&mut Netmap)| {
            let before = map.internet_digest();
            change(map);
            assert_ne!(map.internet_digest(), before);
        };
        changed(&mut map, |m| m.peers[0].key = PublicKey::from_bytes([9; 32]));
        changed(&mut map, |m| m.peers[0].virtual_ip = "10.66.0.3".parse().unwrap());
        changed(&mut map, |m| m.internet.dns.push(GatewayDns { gateway: m.peers[0].id, address: "1.1.1.1".parse().unwrap() }));
        changed(&mut map, |m| m.internet.policies.push(GatewayPolicy { gateway: m.peers[0].id, subnets: vec![], domains: vec![] }));
        changed(&mut map, |m| m.internet.policies[0].domains.push("corp.example".into()));
        changed(&mut map, |m| m.internet.policies[0].subnets.push("192.168.0.0/16".parse().unwrap()));
        map.internet = Internet::default();
        changed(&mut map, |m| m.internet.clients.push(m.peers[0].id));
        changed(&mut map, |m| m.me.exit = Some(ExitRole { internet_interface: Some("eth1".into()), ..ExitRole::default() }));
        changed(&mut map, |m| m.me.exit.as_mut().unwrap().ports = Some(vec![53]));
        changed(&mut map, |m| m.me.exit.as_mut().unwrap().internet_interface = Some("eth2".into()));
    }

    #[test]
    fn an_assigned_exit_belongs_to_the_revision_and_is_absent_from_older_controllers() {
        let mut map = minimal();
        assert_eq!(map.internet.assigned, None, "旧的 controller 不发：不管");
        let gateway = map.peers[0].id;
        map.internet = Internet { revision: 7, tag: "issued".into(), gateways: vec![gateway], ..Internet::default() };
        assert!(serde_json::to_value(&map).unwrap()["internet"].get("assigned").is_none(), "没有的时候不写");
        // 0.2.6 对同一份授权算出来的值。它变了，升级后的 controller 会给所有节点出一次新版本。
        let granted = map.internet_digest().unwrap();
        let hex: String = granted.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, "f6795991a779c840472af52a112b19693dfaee71ebbc1316f7883c479d452068");

        let parse = |assigned: serde_json::Value| {
            let mut json = serde_json::to_value(&map).unwrap();
            json["internet"]["assigned"] = assigned;
            serde_json::from_value::<Netmap>(json).unwrap()
        };
        let full = parse(serde_json::json!({ "gateway": 2, "mode": "full" }));
        assert_eq!(full.internet.assigned, Some(ExitAssignment { gateway: Some(gateway), mode: ExitMode::Full }));
        let off = parse(serde_json::json!({ "gateway": null, "mode": "subnets" }));
        assert_eq!(off.internet.assigned, Some(ExitAssignment { gateway: None, mode: ExitMode::Subnets }));
        assert_eq!(serde_json::to_value(&off).unwrap()["internet"]["assigned"], serde_json::json!({ "gateway": null, "mode": "subnets" }));
        let newer = parse(serde_json::json!({ "gateway": 2, "mode": "per_app", "since": 1 }));
        assert_eq!(newer.internet.assigned, Some(ExitAssignment { gateway: Some(gateway), mode: ExitMode::Unknown }));
        for incomplete in [
            serde_json::json!([null, "full"]),
            serde_json::json!([2, "subnets"]),
            serde_json::json!("full"),
            serde_json::json!(false),
            serde_json::json!(2),
            serde_json::json!({ "gateway": null, "mode": { "full": null } }),
            serde_json::json!({ "gateway": 2, "mode": { "subnets": null } }),
            serde_json::json!({ "gateway": null, "mode": ["full"] }),
            serde_json::json!({ "gateway": null, "mode": 0 }),
            serde_json::json!({ "gateway": null, "mode": true }),
            serde_json::json!({}),
            serde_json::json!({ "mode": "full" }),
            serde_json::json!({ "gateway": 2 }),
            serde_json::json!({ "gateway": null }),
            serde_json::json!({ "gateway": null, "mode": "per_app" }),
            serde_json::json!({ "gateway": 2, "mode": null }),
        ] {
            let snapshot = parse(incomplete.clone());
            assert_eq!(snapshot.internet.assigned.unwrap().mode, ExitMode::Unknown, "{incomplete}");
            assert_eq!(snapshot.internet.gateways, map.internet.gateways);
            assert_eq!(serde_json::from_slice::<Netmap>(&serde_json::to_vec(&snapshot).unwrap()).unwrap(), snapshot);
        }
        assert_eq!(parse(serde_json::Value::Null).internet.assigned, None);
        let digests: BTreeSet<_> = [&map, &full, &off, &newer].iter().map(|map| map.internet_digest().unwrap()).collect();
        assert_eq!(digests.len(), 4, "定了哪个出口也算内容");

        let mut only = minimal();
        only.internet.assigned = Some(ExitAssignment::default());
        assert!(!only.internet.grants_anything(), "它本身不授权什么");
        assert!(only.internet_digest().is_some(), "没有版本的不能当作没有内容");
        assert!(serde_json::to_value(&only).unwrap().get("internet").is_some());
    }

    #[test]
    fn a_netmap_from_a_controller_without_the_acknowledgement_settings_reads_as_the_defaults() {
        let network = minimal().network;
        assert_eq!((network.ack_eliciting_threshold, network.max_ack_delay_ms), (3, 2), "旧的 controller 不发：用默认值");
        let mut json = serde_json::to_value(minimal()).unwrap();
        assert_eq!((&json["network"]["ack_eliciting_threshold"], &json["network"]["max_ack_delay_ms"]), (&3.into(), &2.into()));
        json["network"]["ack_eliciting_threshold"] = 4.into();
        json["network"]["max_ack_delay_ms"] = 5.into();
        let network = serde_json::from_value::<Netmap>(json).unwrap().network;
        assert_eq!((network.ack_eliciting_threshold, network.max_ack_delay_ms), (4, 5));
    }

    #[test]
    fn a_netmap_from_a_controller_without_the_bundling_switch_reads_as_switched_on() {
        assert!(minimal().network.bundle_small_packets, "旧的 controller 不发：用默认值");
        let mut json = serde_json::to_value(minimal()).unwrap();
        assert_eq!(json["network"]["bundle_small_packets"], true);
        json["network"]["bundle_small_packets"] = false.into();
        assert!(!serde_json::from_value::<Netmap>(json).unwrap().network.bundle_small_packets);
    }

    #[test]
    fn a_netmap_from_a_controller_without_the_adapter_settings_reads_as_the_defaults() {
        let network = minimal().network;
        assert_eq!((network.vnet_offload, network.vnet_mtu), (true, 1280), "旧的 controller 不发：用默认值");
        let mut json = serde_json::to_value(minimal()).unwrap();
        assert_eq!((&json["network"]["vnet_offload"], &json["network"]["vnet_mtu"]), (&true.into(), &1280.into()));
        json["network"]["vnet_offload"] = false.into();
        json["network"]["vnet_mtu"] = 1400.into();
        let network = serde_json::from_value::<Netmap>(json).unwrap().network;
        assert_eq!((network.vnet_offload, network.vnet_mtu), (false, 1400));
    }

    #[test]
    fn a_nodes_adapter_takes_the_networks_mtu_unless_the_machine_set_its_own() {
        let mut network = minimal().network;
        assert_eq!(network.adapter_mtu(1280), 1280);
        network.vnet_mtu = 1400;
        assert_eq!(network.adapter_mtu(1280), 1400, "本机还是默认值：跟着网络");
        assert_eq!(network.adapter_mtu(1200), 1200, "本机另外设了：用本机的");
        for wrong in [575, 1501, 0, 9000] {
            network.vnet_mtu = wrong;
            assert_eq!(network.adapter_mtu(1280), DEFAULT_VNET_MTU, "controller 发来的 {wrong} 不在范围里：不用");
        }
        assert!(VNET_MTU.contains(&DEFAULT_VNET_MTU));
    }

    #[test]
    fn peers_without_a_virtual_nic_are_listed_only_when_there_are_any() {
        let mut netmap = minimal();
        assert!(netmap.no_vnet.is_empty(), "旧的 controller 不发：当作都有网卡");
        assert!(serde_json::to_value(&netmap).unwrap().get("no_vnet").is_none(), "没有的时候不写");
        netmap.no_vnet = vec![NodeId::new(2).unwrap()];
        let json = serde_json::to_value(&netmap).unwrap();
        assert_eq!(json["no_vnet"], serde_json::json!([2]));
        assert_eq!(serde_json::from_value::<Netmap>(json).unwrap(), netmap);
    }

    #[test]
    fn a_node_is_named_from_the_relay_list_then_the_peers_then_itself() {
        let mut netmap = minimal();
        let relay = |raw: u32, name: &str| Relay {
            id: NodeId::new(raw).unwrap(),
            key: PublicKey::from_bytes([9; 32]),
            name: name.into(),
            udp: Vec::new(),
            tcp: Vec::new(),
        };
        netmap.relays = vec![relay(9, "hk"), relay(2, "nas-relay")];
        let name = |raw: u32| netmap.node_name(NodeId::new(raw).unwrap());
        assert_eq!((name(9), name(2), name(1), name(7)), (Some("hk"), Some("nas-relay"), Some("laptop"), None));
        netmap.relays.clear();
        assert_eq!(netmap.node_name(NodeId::new(2).unwrap()), Some("nas-01"), "不在 relay 列表里的对端");
    }

    #[test]
    fn omitted_fields_take_their_defaults() {
        let netmap = minimal();
        assert_eq!(netmap.network.routing, RoutingMode::DirectFirst);
        assert_eq!(netmap.network.max_relay_hops, 2);
        assert_eq!(netmap.network.reach, Reach::Any);
        assert!(netmap.me.relay.is_none() && netmap.me.exit.is_none());
        assert!(netmap.relays.is_empty() && netmap.me.proxies.is_empty());
        assert!(netmap.peers[0].endpoints.is_empty());
    }

    #[test]
    fn unknown_fields_are_ignored_and_json_round_trips() {
        let mut value = serde_json::to_value(minimal()).unwrap();
        value["added_in_a_newer_version"] = serde_json::json!({ "x": 1 });
        let netmap: Netmap = serde_json::from_value(value).unwrap();
        assert_eq!(netmap, minimal());
    }

    #[test]
    fn a_lane_setting_from_a_newer_controller_reads_as_off_instead_of_breaking_the_netmap() {
        assert_eq!(minimal().peers[0].lane, LaneMode::Off, "旧的 controller 不发这一项");
        let mut value = serde_json::to_value(minimal()).unwrap();
        value["peers"][0]["lane"] = serde_json::json!("udp_fallback");
        assert_eq!(serde_json::from_value::<Netmap>(value.clone()).unwrap().peers[0].lane, LaneMode::UdpFallback);
        value["peers"][0]["lane"] = serde_json::json!("only_on_tuesdays");
        assert_eq!(serde_json::from_value::<Netmap>(value).unwrap().peers[0].lane, LaneMode::Off);
        // 管理接口和命令行收的设置不宽容：写错了要说出来。
        assert!(serde_json::from_str::<LaneMode>(r#""only_on_tuesdays""#).is_err());
        assert!("sometimes".parse::<LaneMode>().unwrap_err().to_string().contains("udp_fallback"));
        for mode in [LaneMode::Off, LaneMode::UdpFallback, LaneMode::Always] {
            assert_eq!(serde_json::to_value(mode).unwrap(), mode.as_str());
            assert_eq!(mode.as_str().parse::<LaneMode>(), Ok(mode));
        }
    }

    #[test]
    fn a_pair_congestion_setting_is_optional_and_one_from_a_newer_controller_reads_as_the_default() {
        assert_eq!(minimal().peers[0].congestion, None, "旧的 controller 不发这一项");
        let mut value = serde_json::to_value(minimal()).unwrap();
        assert!(value["peers"][0].get("congestion").is_none(), "没有设置时不写，旧的节点看到的和以前一样");
        value["peers"][0]["congestion"] = serde_json::json!("cubic");
        assert_eq!(serde_json::from_value::<Netmap>(value.clone()).unwrap().peers[0].congestion, Some(Congestion::Cubic));
        value["peers"][0]["congestion"] = serde_json::json!("vegas");
        assert_eq!(serde_json::from_value::<Netmap>(value).unwrap().peers[0].congestion, None);
        assert!("vegas".parse::<Congestion>().unwrap_err().to_string().contains("cubic"));
        for algorithm in [Congestion::Bbr, Congestion::Cubic] {
            assert_eq!(algorithm.as_str().parse::<Congestion>(), Ok(algorithm));
        }
    }

    #[test]
    fn exit_ports_default_to_unrestricted_and_a_list_restricts() {
        let default: ExitRole = serde_json::from_str("{}").unwrap();
        assert_eq!((default.ports.clone(), ExitRole::default().ports), (None, None));
        let any: ExitRole = serde_json::from_str(r#"{"ports": null}"#).unwrap();
        assert_eq!(any.ports, None);
        let listed: ExitRole = serde_json::from_str(r#"{"ports": [80, 443]}"#).unwrap();
        assert_eq!(listed.ports, Some(vec![80, 443]));
        assert_eq!(serde_json::to_value(&default).unwrap()["ports"], serde_json::Value::Null, "写出来的总有这一项，旧版本读到的也是不限");
    }

    #[test]
    fn an_exit_has_no_bandwidth_limit_and_an_old_setting_carrying_one_still_reads() {
        let old: ExitRole = serde_json::from_value(serde_json::json!({ "lan": true, "bandwidth_mbps": 50 })).unwrap();
        assert_eq!(old, ExitRole { lan: true, ..ExitRole::default() });
        assert!(serde_json::to_value(&old).unwrap().get("bandwidth_mbps").is_none(), "写出来的没有这一项");
    }

    #[test]
    fn peers_are_found_by_ip_and_by_short_or_full_name() {
        let netmap = minimal();
        let nas = NodeId::new(2).unwrap();
        assert_eq!(netmap.peer_by_ip("10.66.0.2".parse().unwrap()).map(|peer| peer.id), Some(nas));
        for name in ["nas-01", "NAS-01", "nas-01.home.i3t", "nas-01.HOME.i3t."] {
            assert_eq!(netmap.peer_by_name(name).map(|peer| peer.id), Some(nas), "{name}");
        }
        for name in ["nas", "nas-01.other.i3t", "home.i3t", ".home.i3t"] {
            assert_eq!(netmap.peer_by_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_proxy_defaults_to_mixed_without_authentication_and_an_older_netmap_with_listeners_still_reads() {
        let proxy: Proxy =
            serde_json::from_value(serde_json::json!({ "id": 3, "name": "p", "bind": "127.0.0.1:1080", "exit": 2 })).unwrap();
        assert_eq!((proxy.protocol, proxy.auth, proxy.allow_from.len()), (ListenerProtocol::Mixed, None, 0));
        assert!(serde_json::to_value(&proxy).unwrap().get("auth").is_none(), "没有认证时不写");
        assert!(!proxy.lane, "旧的 controller 不发 lane：不走 ice3proxy");
        assert!(serde_json::to_value(&proxy).unwrap().get("lane").is_none(), "不走 ice3proxy 时不写，旧的节点看到的和以前一样");
        let with_lane = serde_json::to_value(Proxy { lane: true, ..proxy.clone() }).unwrap();
        assert_eq!(with_lane["lane"], true);
        assert!(serde_json::from_value::<Proxy>(with_lane).unwrap().lane);
        let mut old = serde_json::to_value(minimal()).unwrap();
        old["me"]["listeners"] = serde_json::json!([{ "name": "l", "bind": "127.0.0.1:1080", "protocol": "socks5" }]);
        old["credentials"] = serde_json::json!([{ "name": "c", "token": "0f".repeat(32) }]);
        assert_eq!(serde_json::from_value::<Netmap>(old).unwrap(), minimal(), "旧的 controller 下发的监听器和凭据不再认");
        for protocol in [ListenerProtocol::Mixed, ListenerProtocol::Socks5, ListenerProtocol::Http] {
            assert_eq!(serde_json::to_value(protocol).unwrap(), protocol.as_str());
            assert_eq!(protocol.as_str().parse::<ListenerProtocol>(), Ok(protocol));
        }
        assert!("socks4".parse::<ListenerProtocol>().unwrap_err().to_string().contains("mixed"));
    }

    #[test]
    fn a_verifier_admits_only_the_same_user_name_and_password_and_differs_per_salt() {
        let verifier = Verifier::derive([7; 16], b"alice", b"s3cret");
        assert_eq!(verifier.hash_of(b"alice", b"s3cret"), verifier.hash.0);
        for (username, password) in [(&b"alice"[..], &b"S3cret"[..]), (b"alic", b"es3cret"), (b"alice", b""), (b"", b"s3cret")] {
            assert_ne!(verifier.hash_of(username, password), verifier.hash.0, "{username:?} {password:?}");
        }
        assert_ne!(Verifier::derive([8; 16], b"alice", b"s3cret").hash, verifier.hash, "盐不同，同一个密码的校验值也不同");
        let json = serde_json::to_value(verifier).unwrap();
        assert_eq!(json["salt"], "07".repeat(16));
        assert_eq!(serde_json::from_value::<Verifier>(json).unwrap(), verifier);
        assert!(!format!("{verifier:?}").contains(&verifier.hash.to_string()), "Debug 不打出哈希");
        // 用户名先哈希，再和盐、密码接起来：和测试脚本里的写法一样（tests/e2e/harness.py）。
        let name = digest::digest(&digest::SHA256, b"alice");
        let whole = digest::digest(&digest::SHA256, &[&[7u8; 16][..], name.as_ref(), b"s3cret"].concat());
        assert_eq!(whole.as_ref(), verifier.hash.0);
    }

    #[test]
    fn hex_text_form_round_trips() {
        let hash = Hex([0x0f; 32]);
        let text = hash.to_string();
        assert_eq!(text, "0f".repeat(32));
        assert_eq!(text.parse::<Hex<32>>(), Ok(hash));
        assert_eq!("0f".parse::<Hex<32>>(), Err(InvalidHex(64)));
        assert_eq!("zz".repeat(32).parse::<Hex<32>>(), Err(InvalidHex(64)));
    }

    #[test]
    fn limits_and_classes_default_when_an_older_controller_omits_them() {
        let exit: ExitRole = serde_json::from_value(serde_json::json!({ "ports": [443], "lan": true })).unwrap();
        assert_eq!(
            (exit.quota_bytes, exit.quota_reset_day, exit.family, exit.connects_per_minute, exit.class),
            (None, 1, IpFamily::Any, None, None)
        );
        assert_eq!(exit, ExitRole { ports: Some(vec![443]), lan: true, ..ExitRole::default() });
        let forward: Forward =
            serde_json::from_value(serde_json::json!({ "id": 4, "protocol": "tcp", "bind": "127.0.0.1:0", "target": 2 })).unwrap();
        assert_eq!((forward.class, forward.bind.port()), (None, 0));
        assert_eq!(minimal().network.class, None);
        let peer_exit: PeerExit = serde_json::from_value(serde_json::json!({ "lan": true, "class": "bulk" })).unwrap();
        assert_eq!(peer_exit, PeerExit { lan: true, class: Some(Class::Bulk), optimistic: None });
        let quota: ExitRole = serde_json::from_value(serde_json::json!({ "family": "ipv4", "quota_bytes": 1_000_000 })).unwrap();
        assert_eq!((quota.family, quota.quota_bytes), (IpFamily::Ipv4, Some(1_000_000)));
    }

    #[test]
    fn an_address_family_admits_only_its_own_addresses() {
        let (v4, v6, mapped): (IpAddr, IpAddr, IpAddr) =
            ("1.1.1.1".parse().unwrap(), "2606:4700::1".parse().unwrap(), "::ffff:1.1.1.1".parse().unwrap());
        assert!(IpFamily::Any.admits(v4) && IpFamily::Any.admits(v6));
        assert!(IpFamily::Ipv4.admits(v4) && IpFamily::Ipv4.admits(mapped) && !IpFamily::Ipv4.admits(v6));
        assert!(IpFamily::Ipv6.admits(v6) && !IpFamily::Ipv6.admits(v4) && !IpFamily::Ipv6.admits(mapped));
    }

    #[test]
    fn proxy_protocol_versions_are_written_like_their_json() {
        for version in [ProxyProtocol::V1, ProxyProtocol::V2] {
            assert_eq!(serde_json::to_value(version).unwrap(), version.as_str());
            assert_eq!(version.to_string().parse(), Ok(version));
        }
        assert_eq!("v3".parse::<ProxyProtocol>(), Err(UnknownProxyProtocol("v3".to_owned())));
    }

    #[test]
    fn overlay_addresses_are_recognised() {
        let network = minimal().network;
        assert!(network.is_overlay_address("10.66.200.1".parse().unwrap()));
        assert!(!network.is_overlay_address("10.67.0.1".parse().unwrap()));
        assert!(!network.is_overlay_address("fd00::1".parse().unwrap()));
    }
}
