//! 本机网卡地址。
//!
//! 挑候选地址的规则写成只看网卡列表的函数（[`candidates`]、[`is_tunnel`]），列表本身由 [`interface_addresses`] 向系统要。

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Linux 上 TUN 和 WireGuard 网卡的类型（`ARPHRD_NONE`）。PPPoE 拨号的 `ppp0` 是 `ARPHRD_PPP`（512），不算。
/// 4G/5G 模块的 raw-IP 模式（`qmi_wwan`、MHI）也是这个类型，靠后面有没有一台设备分开（见 [`LinkType::Linux`]）。
const ARPHRD_NONE: u32 = 65534;
/// Windows 上 Wintun 网卡的类型（`IF_TYPE_PROP_VIRTUAL`）：Tailscale、WireGuard、梯子的 TUN 模式都用它。
/// PPPoE 拨号是 23，Hyper-V、WSL 的虚拟网卡是 6，都不算。
const IF_TYPE_PROP_VIRTUAL: u32 = 53;

/// 查"默认路由从哪块网卡出去"时问系统的目的地址（文档用的地址段，不会是哪块网卡直连的网段）。只查路由，不往那里发包。
const PUBLIC_V4: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 1);
const PUBLIC_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);

/// 报给 controller 的本机地址：`interfaces` 上能用的地址，包括隧道类网卡（[`is_tunnel`]）上的，最多 `limit` 个。去掉了回环
/// 地址和链路本地地址：前者无法从其他主机访问，后者需指定接口索引才有效。当直连的候选端点用的是 [`candidate_addresses`]。
///
/// 超过 `limit` 个时先留 [`withheld`] 的：节点经别的工具的隧道连 controller 时，controller 看到的来源地址是它们，要靠这份
/// 名单才认得出那是节点有意不给的。排好序、去掉了重复的。
#[must_use]
pub fn reported(interfaces: &[InterfaceAddr], limit: usize) -> Vec<IpAddr> {
    let held = withheld(interfaces);
    let rest = sorted(interfaces.iter().map(|interface| interface.ip).filter(|&ip| is_candidate(ip) && !held.contains(&ip)));
    let mut addresses: Vec<IpAddr> = held.into_iter().chain(rest).take(limit).collect();
    addresses.sort_unstable();
    addresses
}

/// 本机网卡上能当直连候选端点的地址，规则见 [`candidates`]。无法获取网络接口列表时记录警告并返回空列表。
#[must_use]
pub fn candidate_addresses() -> Vec<IpAddr> {
    candidates(&listed())
}

/// 本机一块启用着的网卡上的一个地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddr {
    /// 网卡的名字。
    pub name: String,
    /// 系统给的网卡类型。
    pub link: LinkType,
    pub ip: IpAddr,
    /// 网卡的编号。IPv6 的组播要靠它指明从哪块网卡收发；系统没有给时是 `None`。
    pub index: Option<u32>,
    /// 这个地址所在网段的前缀长度。系统没有给掩码时是 0。
    pub prefix: u8,
}

impl InterfaceAddr {
    /// 这个地址是不是在隧道类的网卡上（见 [`is_tunnel`]）。
    #[must_use]
    pub fn on_tunnel(&self) -> bool {
        is_tunnel(&self.name, self.link)
    }
}

/// 系统给的网卡类型。各个系统的编号不通用，所以带着是哪个系统给的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkType {
    /// Linux：`kind` 是 `/sys/class/net/<网卡>/type`，也就是内核的 `ARPHRD_*`；`device` 是网卡后面有没有一台设备
    /// （`/sys/class/net/<网卡>/device`）。USB、PCIe 上的网卡（包括 4G/5G 模块）有，TUN、WireGuard 这类程序建的没有。
    Linux { kind: u32, device: bool },
    /// Windows：网卡的 IANA ifType（`MIB_IF_ROW2::Type`）。
    Windows(u32),
    /// macOS、iOS：不看编号，按网卡的名字认。
    Apple,
    /// 别的系统，或者没有读到。
    Unknown,
}

/// 一块网卡是不是隧道类的虚拟网卡：别的组网工具（Tailscale、EasyTier、WireGuard）、梯子的 TUN 模式、本节点自己的虚拟网卡
/// 都是。它们上面的非公网地址只在那个工具的网络里通，拿来当直连候选，节点之间的流量就会套进那个工具的隧道里。
///
/// 按系统给的网卡类型认，不按"点对点网卡"认：PPPoE 拨号也是点对点的，国内很多宽带拨号拿到的是运营商级 NAT 的
/// `100.64.0.0/10` 或者私有地址，同一个运营商里面有时能直接互通，不能去掉。
///
/// 有意只认这三种（#112 定的范围）。认不出来的：以太网类型的虚拟网卡（ZeroTier、OpenVPN 的 TAP）；Linux 内核自带的
/// 隧道（GRE、IPIP、SIT，类型 768、776、778 等）；Windows 的 `IF_TYPE_TUNNEL`（131，Teredo、ISATAP 这类 IPv6 过渡隧道，
/// 地址本来就是公网或者链路本地的）；Windows 自带的 VPN 连接（是 PPP 网卡，和 PPPoE 拨号分不开）；macOS 自带 IKEv2
/// 的 `ipsec*`。
#[must_use]
pub fn is_tunnel(name: &str, link: LinkType) -> bool {
    match link {
        // 4G/5G 模块的 raw-IP 模式也是 ARPHRD_NONE，但它是真的上行：上面的运营商级 NAT 地址和 PPPoE 拨号的一样留着。
        LinkType::Linux { kind, device } => kind == ARPHRD_NONE && !device,
        LinkType::Windows(kind) => kind == IF_TYPE_PROP_VIRTUAL,
        // macOS 上 TUN 类的网卡都叫 `utun<N>`：Tailscale、WireGuard、梯子、本节点自己的虚拟网卡都是。
        LinkType::Apple => name.starts_with("utun"),
        LinkType::Unknown => false,
    }
}

/// 网卡上的地址里，哪些能当直连的候选端点：[`is_candidate`] 收的地址，去掉隧道类网卡（[`is_tunnel`]）上的非公网地址
/// （[`is_internal`]）。同一块隧道类网卡上的公网地址留着：它不靠那个工具的网络也连得上。结果排好序、去掉了重复的。
#[must_use]
pub fn candidates(interfaces: &[InterfaceAddr]) -> Vec<IpAddr> {
    sorted(interfaces.iter().filter(|interface| is_candidate(interface.ip) && !kept_back(interface)).map(|interface| interface.ip))
}

/// 网卡上的地址里，[`candidates`] 因为在隧道类网卡上而去掉的那些。它们照样是本机的地址：别人看到本节点从这样的地址来，
/// 说明是经那个工具的隧道连过去的，这个地址也不该再报给对端；relay 的地址里有它们时，连过去就是连本机。排好序、去掉了重复的。
///
/// 同一个地址也在别的网卡上、在那里是候选时不算：它报给了对端，对端看到本节点从它来、relay 看到它都是对的。两份名单
/// 不会有同一个地址。
#[must_use]
pub fn withheld(interfaces: &[InterfaceAddr]) -> Vec<IpAddr> {
    let candidate = |ip: IpAddr| interfaces.iter().any(|interface| interface.ip == ip && !kept_back(interface));
    sorted(
        interfaces
            .iter()
            .filter(|interface| is_candidate(interface.ip) && kept_back(interface) && !candidate(interface.ip))
            .map(|interface| interface.ip),
    )
}

/// 隧道类网卡上的非公网地址。
fn kept_back(interface: &InterfaceAddr) -> bool {
    interface.on_tunnel() && is_internal(interface.ip)
}

fn sorted(ips: impl Iterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut addresses: Vec<IpAddr> = ips.collect();
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

/// 本机已启用网络接口上的全部地址（不做筛选，包含回环与链路本地地址）。无法获取接口列表时返回空列表。
#[must_use]
pub fn interface_addresses() -> Vec<InterfaceAddr> {
    list().unwrap_or_default()
}

/// 同 [`interface_addresses`]，拿不到列表时记一条警告。
pub(crate) fn listed() -> Vec<InterfaceAddr> {
    list().unwrap_or_else(|error| {
        tracing::warn!(%error, "无法获取本机网络接口地址，候选端点将不包含局域网地址");
        Vec::new()
    })
}

fn list() -> io::Result<Vec<InterfaceAddr>> {
    let interfaces = if_addrs::get_if_addrs()?;
    // 一块网卡上常有好几个地址，类型每块网卡只问一次系统。按问系统时用的东西记：Linux 上是网卡名（带标签的地址
    // `eth0:1` 去掉标签），Windows 上是网卡编号；同一块网卡上没有编号的地址另记一份，不顶掉有编号的。
    let mut links: Vec<(String, Option<u32>, LinkType)> = Vec::new();
    let mut link_of = |interface: &if_addrs::Interface| {
        let name = base_name(&interface.name);
        if let Some((_, _, link)) = links.iter().find(|(known, index, _)| known == name && *index == interface.index) {
            return *link;
        }
        let link = link_type(name, interface.index);
        links.push((name.to_owned(), interface.index, link));
        link
    };
    Ok(interfaces
        .iter()
        .filter(|interface| interface.is_oper_up())
        .map(|interface| {
            let prefix = match &interface.addr {
                if_addrs::IfAddr::V4(addr) => addr.prefixlen,
                if_addrs::IfAddr::V6(addr) => addr.prefixlen,
            };
            InterfaceAddr { name: interface.name.clone(), link: link_of(interface), ip: interface.ip(), index: interface.index, prefix }
        })
        .collect())
}

/// 地址报上来的名字里的网卡名。Linux 上带标签的 IPv4 地址（`ip addr add … label eth0:1`）报的是标签，网卡名是冒号
/// 前面那段（Linux 的网卡名里不会有冒号）。别的系统原样用。
fn base_name(name: &str) -> &str {
    if cfg!(any(target_os = "linux", target_os = "android")) { name.split(':').next().unwrap_or(name) } else { name }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn link_type(name: &str, _index: Option<u32>) -> LinkType {
    let dir = std::path::Path::new("/sys/class/net").join(name);
    let kind = std::fs::read_to_string(dir.join("type")).ok().and_then(|text| text.trim().parse().ok());
    kind.map_or(LinkType::Unknown, |kind| LinkType::Linux { kind, device: dir.join("device").exists() })
}

#[cfg(windows)]
fn link_type(_name: &str, index: Option<u32>) -> LinkType {
    use windows_sys::Win32::Foundation::NO_ERROR;
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetIfEntry2, MIB_IF_ROW2};

    let Some(index) = index else { return LinkType::Unknown };
    // SAFETY: MIB_IF_ROW2 里只有整数、整数数组、GUID 和由整数组成的联合体，全零是合法的值。
    let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
    row.InterfaceIndex = index;
    // SAFETY: 指针指向栈上的 `row`。InterfaceLuid 是零，GetIfEntry2 按 InterfaceIndex 找网卡，把结果写回这个结构体；
    // 调用结束后不再用这个指针。
    let result = unsafe { GetIfEntry2(&raw mut row) };
    if result == NO_ERROR { LinkType::Windows(row.Type) } else { LinkType::Unknown }
}

#[cfg(target_vendor = "apple")]
const fn link_type(_name: &str, _index: Option<u32>) -> LinkType {
    LinkType::Apple
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows, target_vendor = "apple")))]
const fn link_type(_name: &str, _index: Option<u32>) -> LinkType {
    LinkType::Unknown
}

/// 发往 `to` 的包是不是从隧道类网卡（[`is_tunnel`]）出去。系统没有到它的路由，或者出口地址不在任何一块网卡上时是 `None`。
#[must_use]
pub fn route_on_tunnel(to: IpAddr) -> Option<bool> {
    on_tunnel(source_for(to)?, &interface_addresses())
}

/// 默认路由是不是在隧道类网卡（[`is_tunnel`]）上，`interfaces` 是本机网卡上的地址。梯子的 TUN 模式、VPN 的全局模式
/// 都会接管默认路由，节点自己的 UDP 也就跟着进了那个工具。
///
/// 看的是发往公网地址时系统挑的出口，所以经策略路由接管的（WireGuard 的 `wg-quick`、Tailscale 的出口节点）也算上。
/// 只查 IPv4，`ipv6` 为真时也查 IPv6（端口收发 IPv6 的时候）：有一个在隧道类网卡上就算，都查不到是 `None`。
#[must_use]
pub fn default_route_on_tunnel(interfaces: &[InterfaceAddr], ipv6: bool) -> Option<bool> {
    let v4 = source_for(IpAddr::V4(PUBLIC_V4)).and_then(|source| on_tunnel(source, interfaces));
    let v6 = if ipv6 { source_for(IpAddr::V6(PUBLIC_V6)).and_then(|source| on_tunnel(source, interfaces)) } else { None };
    match (v4, v6) {
        (None, None) => None,
        (v4, v6) => Some(v4 == Some(true) || v6 == Some(true)),
    }
}

/// 本机地址 `source` 所在的网卡是不是隧道类的（IPv4 映射的 IPv6 地址按 IPv4 算）。`source` 不在列表里的网卡上时是 `None`。
#[must_use]
pub fn on_tunnel(source: IpAddr, interfaces: &[InterfaceAddr]) -> Option<bool> {
    let source = source.to_canonical();
    interfaces.iter().find(|interface| interface.ip == source).map(InterfaceAddr::on_tunnel)
}

/// 发往 `to` 的包系统会用哪个本机地址发出：UDP 套接字 `connect` 只查路由、不发包。没有路由时是 `None`。
fn source_for(to: IpAddr) -> Option<IpAddr> {
    let unspecified = if to.is_ipv4() { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V6(Ipv6Addr::UNSPECIFIED) };
    let socket = std::net::UdpSocket::bind(SocketAddr::new(unspecified, 0)).ok()?;
    socket.connect(SocketAddr::new(to, 9)).ok()?;
    let source = socket.local_addr().ok()?.ip();
    (!source.is_unspecified()).then_some(source)
}

/// 一个地址能不能当候选端点。
#[must_use]
pub fn is_candidate(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_candidate_v4(ip),
        IpAddr::V6(ip) => is_candidate_v6(ip),
    }
}

fn is_candidate_v4(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast())
}

fn is_candidate_v6(ip: Ipv6Addr) -> bool {
    !(ip.is_loopback() || ip.is_unicast_link_local() || ip.is_unspecified() || ip.is_multicast())
}

/// 一个地址是不是只在本地网络里有意义（私有地址、唯一本地地址、回环）。
///
/// 路径层拿它和"在同一个 NAT 后面、或者见过信标"一起认局域网地址，局域网直连无条件优先。
#[must_use]
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback() || ip.is_unicast_link_local(),
    }
}

/// 一个地址是不是非公网地址：[`is_private`] 的那些，加上运营商级 NAT 的地址段 `100.64.0.0/10`（Tailscale 也用它）
/// 和 `198.18.0.0/15`（梯子的 TUN 模式常用）。它们只在某一个网络里面通，换一个网络，同一个地址可能是别人。
#[must_use]
pub fn is_internal(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [first, second, ..] = v4.octets();
            is_private(IpAddr::V4(v4)) || (first == 100 && second & 0xc0 == 64) || (first == 198 && second & 0xfe == 18)
        }
        IpAddr::V6(v6) => is_private(IpAddr::V6(v6)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_and_link_local_are_not_candidates() {
        for ip in ["127.0.0.1", "169.254.1.2", "0.0.0.0", "::1", "fe80::1", "::", "224.0.0.1", "ff02::1"] {
            assert!(!is_candidate(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.1.5", "10.0.0.1", "203.0.113.7", "2001:db8::1", "fd00::1"] {
            assert!(is_candidate(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn private_ranges_are_recognised() {
        for ip in ["192.168.1.5", "10.0.0.1", "172.16.3.4", "127.0.0.1", "fd00::1", "::ffff:10.0.0.1"] {
            assert!(is_private(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["203.0.113.7", "8.8.8.8", "2001:db8::1"] {
            assert!(!is_private(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn internal_ranges_include_carrier_grade_nat_and_the_range_proxies_use() {
        for ip in ["10.0.0.1", "192.168.1.5", "100.64.0.1", "100.127.255.254", "198.18.0.1", "198.19.255.254", "fd7a:115c:a1e0::1"] {
            assert!(is_internal(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["100.63.255.255", "100.128.0.1", "198.17.255.255", "198.20.0.1", "203.0.113.7", "2001:db8::1", "240e::1"] {
            assert!(!is_internal(ip.parse().unwrap()), "{ip}");
        }
    }

    /// Linux 上一块程序建的网卡（后面没有设备）。真的网卡后面有设备，但以太网、PPP 不看这个，测试里一样写。
    const fn linux(kind: u32) -> LinkType {
        LinkType::Linux { kind, device: false }
    }

    fn nic(name: &str, link: LinkType, ip: &str) -> InterfaceAddr {
        InterfaceAddr { name: name.to_owned(), link, ip: ip.parse().unwrap(), index: Some(1), prefix: 24 }
    }

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        let mut ips: Vec<IpAddr> = list.iter().map(|ip| ip.parse().unwrap()).collect();
        ips.sort_unstable();
        ips
    }

    #[test]
    fn tunnel_adapters_are_recognised_by_the_type_the_system_gives() {
        // Linux：TUN、WireGuard 是 ARPHRD_NONE；以太网 1，PPPoE 512。
        assert!(is_tunnel("tailscale0", linux(65534)));
        assert!(is_tunnel("wg0", linux(65534)));
        assert!(!is_tunnel("eth0", linux(1)));
        assert!(!is_tunnel("ppp0", linux(512)));
        // 4G/5G 模块的 raw-IP 模式：类型一样，但后面有一台 USB、PCIe 设备。
        assert!(!is_tunnel("wwan0", LinkType::Linux { kind: 65534, device: true }));
        // Windows：Wintun 53；PPP 23，Hyper-V、WSL 的 vEthernet 6，无线 71。名字不算数。
        assert!(is_tunnel("Tailscale", LinkType::Windows(53)));
        assert!(is_tunnel("Mihomo", LinkType::Windows(53)));
        assert!(!is_tunnel("宽带连接", LinkType::Windows(23)));
        assert!(!is_tunnel("vEthernet (WSL)", LinkType::Windows(6)));
        assert!(!is_tunnel("utun3", LinkType::Windows(71)));
        // macOS：看名字。
        assert!(is_tunnel("utun4", LinkType::Apple));
        assert!(!is_tunnel("en0", LinkType::Apple));
        assert!(!is_tunnel("ppp0", LinkType::Apple));
        // 不知道类型的一律不算。
        assert!(!is_tunnel("utun4", LinkType::Unknown));
        assert!(!is_tunnel("tun0", LinkType::Unknown));
    }

    #[test]
    fn internal_addresses_on_tunnel_adapters_are_not_candidates_but_public_ones_are() {
        // 问题里那台 Windows 机器：无线网卡，Tailscale 和 Clash Verge Rev（Mihomo）的 Wintun 网卡，WSL 的虚拟网卡。
        let windows = [
            nic("WLAN", LinkType::Windows(71), "192.168.1.20"),
            nic("WLAN", LinkType::Windows(71), "240e:3b0:1::20"),
            nic("Tailscale", LinkType::Windows(53), "100.101.102.103"),
            nic("Tailscale", LinkType::Windows(53), "fd7a:115c:a1e0::1234"),
            nic("Mihomo", LinkType::Windows(53), "198.18.0.1"),
            nic("Mihomo", LinkType::Windows(53), "fdfe:dcba:9876::1"),
            nic("vEthernet (WSL)", LinkType::Windows(6), "172.20.0.1"),
        ];
        assert_eq!(candidates(&windows), ips(&["192.168.1.20", "240e:3b0:1::20", "172.20.0.1"]));
        assert_eq!(
            withheld(&windows),
            ips(&["100.101.102.103", "fd7a:115c:a1e0::1234", "198.18.0.1", "fdfe:dcba:9876::1"]),
            "去掉的那些另外记着：它们还是本机的地址"
        );

        // Linux：EasyTier、WireGuard 的私有地址不要，WireGuard 上一个公网地址要；回环照旧不要。
        let linux = [
            nic("lo", linux(772), "127.0.0.1"),
            nic("eth0", linux(1), "10.0.0.5"),
            nic("eth0", linux(1), "203.0.113.7"),
            nic("et0", linux(65534), "10.144.144.1"),
            nic("wg0", linux(65534), "10.8.0.2"),
            nic("wg0", linux(65534), "198.51.100.9"),
            nic("tailscale0", linux(65534), "100.64.1.2"),
        ];
        assert_eq!(candidates(&linux), ips(&["10.0.0.5", "203.0.113.7", "198.51.100.9"]));
        assert_eq!(withheld(&linux), ips(&["10.144.144.1", "10.8.0.2", "100.64.1.2"]), "回环两边都不算");

        // macOS：utun 上的 Tailscale 地址不要。
        let mac = [nic("en0", LinkType::Apple, "192.168.1.30"), nic("utun5", LinkType::Apple, "100.70.0.1")];
        assert_eq!(candidates(&mac), ips(&["192.168.1.30"]));
    }

    #[test]
    fn the_addresses_kept_back_are_the_last_to_be_cut_from_the_report() {
        // 一台开着很多 Docker 网桥的机器，另有 Tailscale：Tailscale 的地址排在后面（`fd7a:…` 在 IPv6 里也靠后）。
        let mut interfaces: Vec<InterfaceAddr> =
            (1..=40).map(|n| nic(&format!("br-{n}"), linux(1), &format!("172.{}.0.1", 15 + n))).collect();
        interfaces.push(nic("tailscale0", linux(65534), "100.101.102.103"));
        interfaces.push(nic("tailscale0", linux(65534), "fd7a:115c:a1e0::1234"));
        let kept = reported(&interfaces, 32);
        assert_eq!(kept.len(), 32);
        assert!(kept.contains(&"100.101.102.103".parse().unwrap()) && kept.contains(&"fd7a:115c:a1e0::1234".parse().unwrap()));
        assert!(kept.is_sorted());
        // 没超过时就是全部。
        assert_eq!(reported(&interfaces[38..], 32), ips(&["172.54.0.1", "172.55.0.1", "100.101.102.103", "fd7a:115c:a1e0::1234"]));
    }

    #[test]
    fn an_address_on_a_physical_adapter_and_a_tunnel_at_once_is_a_candidate_and_not_withheld() {
        // 同一个 10.10.10.8 既在 eth0 上，也在 wg0 上：它报给了对端，对端看到本节点从它来是对的。
        let both = [nic("eth0", linux(1), "10.10.10.8"), nic("wg0", linux(65534), "10.10.10.8"), nic("wg0", linux(65534), "10.8.0.2")];
        assert_eq!(candidates(&both), ips(&["10.10.10.8"]));
        assert_eq!(withheld(&both), ips(&["10.8.0.2"]));
    }

    #[test]
    fn carrier_grade_nat_and_private_addresses_on_dial_up_and_mobile_modems_stay_candidates() {
        // PPPoE 拨号拿到的运营商级 NAT 地址、私有地址：Linux 的 ppp0、Windows 的 PPP、macOS 的 ppp0 都留着。
        let dial_up = [
            nic("ppp0", linux(512), "100.65.3.4"),
            nic("ppp1", linux(512), "10.22.0.9"),
            nic("宽带连接", LinkType::Windows(23), "100.66.7.8"),
            nic("ppp0", LinkType::Apple, "10.33.0.1"),
            // 4G/5G 模块（raw-IP 模式的 qmi_wwan）拿到的运营商级 NAT 地址也一样。
            nic("wwan0", LinkType::Linux { kind: 65534, device: true }, "100.67.8.9"),
        ];
        assert_eq!(candidates(&dial_up), ips(&["100.65.3.4", "10.22.0.9", "100.66.7.8", "10.33.0.1", "100.67.8.9"]));
        assert!(withheld(&dial_up).is_empty());
    }

    #[test]
    fn a_labelled_address_is_looked_up_under_its_adapter_name() {
        if cfg!(any(target_os = "linux", target_os = "android")) {
            assert_eq!(base_name("eth0:1"), "eth0");
        } else {
            assert_eq!(base_name("Wi-Fi: 2"), "Wi-Fi: 2", "别的系统上冒号是名字的一部分");
        }
        assert_eq!(base_name("eth0"), "eth0");
    }

    #[test]
    fn the_adapter_a_route_leaves_by_decides_whether_it_is_on_a_tunnel() {
        let interfaces = [nic("WLAN", LinkType::Windows(71), "192.168.1.20"), nic("Mihomo", LinkType::Windows(53), "198.18.0.1")];
        assert_eq!(on_tunnel("198.18.0.1".parse().unwrap(), &interfaces), Some(true));
        assert_eq!(on_tunnel("::ffff:198.18.0.1".parse().unwrap(), &interfaces), Some(true), "IPv4 映射的写法按 IPv4 算");
        assert_eq!(on_tunnel("192.168.1.20".parse().unwrap(), &interfaces), Some(false));
        assert_eq!(on_tunnel("192.168.9.9".parse().unwrap(), &interfaces), None, "不在任何网卡上");
    }

    #[test]
    fn listing_never_contains_unusable_addresses() {
        let local = reported(&interface_addresses(), usize::MAX);
        assert!(local.iter().all(|ip| is_candidate(*ip)));
        assert!(candidate_addresses().iter().all(|ip| local.contains(ip)), "候选是网卡地址里的一部分");
    }

    #[test]
    fn looking_up_routes_never_panics() {
        // 测试机器上有没有默认路由、在不在隧道类网卡上都可以。
        let _ = default_route_on_tunnel(&interface_addresses(), true);
        assert_ne!(route_on_tunnel(IpAddr::V4(Ipv4Addr::LOCALHOST)), Some(true), "回环不是隧道");
    }
}
