//! 本节点的虚拟网卡在路径层眼里的样子：装没装，装着时它接管的是哪个网段。
//!
//! 节点的 UDP 端口绑在未指定地址上。虚拟网卡装着时，发往它网段里的地址的包会被内核路由进这块网卡，而不是发到那个
//! 地址上去。这样的地址当不了直连地址：探测经覆盖网绕到对端，验证"通过"之后，发给这个对端的包就都进了自己的网卡。
//! 不让这些包进覆盖网是虚拟网卡引擎的事（`i3t-vnet`），那是安全性的来源。路径层这里只管及时：知道哪个网段归自己的
//! 网卡之后，不收、不探测、不应答里面的地址，已经在用的马上撤掉，不白发探测，也不占候选的名额。
//!
//! 范围是"网卡装着时的 netmap 网段"，两样都要：
//!
//! - 网段和本节点的虚拟 IP 从 netmap 里读。网卡就是照着它们建的，路径层和建网卡的一方看的是同一份 netmap。
//! - 装没装是一个标志（[`Paths::set_vnet_installed`](crate::Paths::set_vnet_installed)），由建网卡的一方（`i3t-agent`）
//!   翻：网卡建成功时置上，网卡释放时清掉。不能只看 netmap：网卡因为和本机别的网络重叠、没有权限或者被关掉而没装时，
//!   那一段里的地址就是普通地址，可能正是对端在同一个局域网里的真实地址。
//!
//! 控制任务每一批开头按这两样重新算一次（`Control::sync_vnet`），哪一样变了都当场跟上。标志没有确认，也不要求先于
//! 建网卡：晚了只是一条直连多黑洞一会儿。netmap 的网段或虚拟 IP 变了、网卡还没有重装的那一小段时间里，范围按新的
//! netmap 算，网卡还是旧的网段，两边不一致：这时发往旧网段的探测进了网卡，由引擎丢掉。
//!
//! 以后节点的 UDP 端口按平台做了路由隔离（它发的包不查虚拟网卡的路由），这一层过滤就可以拿掉。
//!
//! 一台机器只运行一个节点（Linux 上是一个网络命名空间一个），所以本机别的进程的虚拟网卡不用管。

use std::net::{IpAddr, Ipv4Addr};

use ipnet::Ipv4Net;

/// 保护范围：本节点的虚拟网卡接管着的网段。发往里面的地址的包会进自己的网卡。
///
/// 只有 IPv4 地址会命中，IPv4 映射的 IPv6 写法按它里面的 IPv4 地址算。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Guard(Option<Ipv4Net>);

impl Guard {
    /// 没有网卡：什么地址都不命中。
    pub(crate) const fn none() -> Self {
        Self(None)
    }

    /// `network` 可以带着主机位（网卡的地址加前缀）：按网段算。
    pub(crate) fn of(network: Option<Ipv4Net>) -> Self {
        Self(network.map(|network| network.trunc()))
    }

    pub(crate) fn covers(self, ip: IpAddr) -> bool {
        let (Some(network), IpAddr::V4(ip)) = (self.0, ip.to_canonical()) else { return false };
        network.contains(&ip)
    }

    pub(crate) const fn network(self) -> Option<Ipv4Net> {
        self.0
    }
}

/// `ip` 是不是装着的虚拟网卡上的本节点虚拟 IP。`own` 是那个虚拟 IP，网卡没装时是 `None`。
pub(crate) fn is_own_virtual_ip(own: Option<Ipv4Addr>, ip: IpAddr) -> bool {
    matches!((own, ip.to_canonical()), (Some(own), IpAddr::V4(ip)) if own == ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(text: &str) -> Ipv4Net {
        text.parse().unwrap()
    }

    #[test]
    fn only_ipv4_addresses_inside_the_network_are_covered_however_they_are_written() {
        let guard = Guard::of(Some(net("10.66.0.0/16")));
        for inside in ["10.66.0.1", "10.66.255.254", "::ffff:10.66.3.7"] {
            assert!(guard.covers(inside.parse().unwrap()), "{inside}");
        }
        for outside in ["10.67.0.1", "192.168.1.5", "::ffff:10.67.0.1", "fd00::a42:307", "2001:db8::1"] {
            assert!(!guard.covers(outside.parse().unwrap()), "{outside}");
        }
        assert!(!Guard::none().covers("10.66.0.1".parse().unwrap()));
        assert_eq!(Guard::of(None), Guard::none());
    }

    #[test]
    fn the_range_is_the_network_however_it_was_spelled() {
        // 给的是网卡的地址加前缀：按网段算，和直接给网段是同一个范围。
        let guard = Guard::of(Some(net("10.66.0.5/16")));
        assert_eq!(guard, Guard::of(Some(net("10.66.0.0/16"))));
        assert_eq!(guard.network(), Some(net("10.66.0.0/16")));
        assert!(guard.covers("10.66.200.9".parse().unwrap()));
        assert_ne!(guard, Guard::of(Some(net("10.66.0.0/24"))));
    }

    #[test]
    fn only_the_installed_adapters_own_address_is_the_virtual_ip() {
        let own = Some("10.66.0.1".parse().unwrap());
        assert!(is_own_virtual_ip(own, "10.66.0.1".parse().unwrap()));
        assert!(is_own_virtual_ip(own, "::ffff:10.66.0.1".parse().unwrap()));
        assert!(!is_own_virtual_ip(own, "10.66.0.2".parse().unwrap()));
        assert!(!is_own_virtual_ip(own, "fd00::a42:1".parse().unwrap()));
        assert!(!is_own_virtual_ip(None, "10.66.0.1".parse().unwrap()), "网卡没装：这个地址是普通地址");
    }
}
