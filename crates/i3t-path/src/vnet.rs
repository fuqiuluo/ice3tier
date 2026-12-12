//! 本节点的虚拟网卡在路径层的登记，和由它得出的保护范围。
//!
//! 节点的 UDP 端口绑在未指定地址上。虚拟网卡装着时，发往它网段里的地址的包会被内核路由进这块网卡，而不是发到那个
//! 地址上去。这样的地址当不了直连地址：探测经覆盖网绕到对端，验证"通过"之后，发给这个对端的包就都进了自己的网卡。
//! 不让这些包进覆盖网是虚拟网卡引擎的事（`i3t-vnet`），那是安全性的来源。路径层这里只管及时：知道哪些网段归自己的
//! 网卡之后，不收、不探测、不应答里面的地址，已经在用的马上撤掉，不白发探测，也不占候选的名额。
//!
//! 网段不是从 netmap 里读的。netmap 里的网段是"这个网络用哪一段"，网卡因为和本机别的网络重叠、没有权限或者被关掉而
//! 没装时，那一段里的地址就是普通地址，可能正是对端在同一个局域网里的真实地址。所以范围来自登记：谁建了网卡
//! （`i3t-agent`），谁用 [`Paths::claim_vnet`](crate::Paths::claim_vnet) 登记它的网段和地址，拿到一个 [`VnetClaim`]，
//! 和网卡一起丢弃。登记没有确认，也不要求先于建网卡：顺序错了只是一条直连多黑洞一会儿。
//!
//! 一台机器只运行一个节点（Linux 上是一个网络命名空间一个），所以本机别的进程的虚拟网卡不用管。

use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use ipnet::Ipv4Net;

use crate::control::Ctrl;
use crate::table::Shared;

/// 登记着的虚拟网卡。现在最多一块；以后按线路建的网卡用同一个接口登记各自的网段。
#[derive(Debug, Default)]
pub(crate) struct Vnets {
    claims: Mutex<Vec<Claimed>>,
    next: AtomicU64,
    /// 每次登记、撤销加一。控制任务每批开头比一次，变了才重新算。
    version: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
struct Claimed {
    id: u64,
    network: Ipv4Net,
    address: Ipv4Addr,
}

impl Vnets {
    pub(crate) fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// 现在的保护范围，和登记着的虚拟 IP。
    pub(crate) fn snapshot(&self) -> (Guard, Vec<Ipv4Addr>) {
        let claims = self.claims.lock().expect("vnet claims mutex poisoned");
        let mut addresses: Vec<Ipv4Addr> = claims.iter().map(|claim| claim.address).collect();
        addresses.sort_unstable();
        addresses.dedup();
        (Guard::of(claims.iter().map(|claim| claim.network).collect()), addresses)
    }

    fn add(&self, network: Ipv4Net, address: Ipv4Addr) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.claims.lock().expect("vnet claims mutex poisoned").push(Claimed { id, network: network.trunc(), address });
        self.version.fetch_add(1, Ordering::Release);
        id
    }

    fn remove(&self, id: u64) {
        self.claims.lock().expect("vnet claims mutex poisoned").retain(|claim| claim.id != id);
        self.version.fetch_add(1, Ordering::Release);
    }
}

/// 保护范围：本节点的虚拟网卡接管着的网段。发往里面的地址的包会进自己的网卡。
///
/// 只有 IPv4 地址会命中，IPv4 映射的 IPv6 写法按它里面的 IPv4 地址算。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Guard(Option<Arc<[Ipv4Net]>>);

impl Guard {
    /// 没有网卡：什么地址都不命中。
    pub(crate) const fn none() -> Self {
        Self(None)
    }

    pub(crate) fn of(mut networks: Vec<Ipv4Net>) -> Self {
        networks.sort_unstable();
        networks.dedup();
        if networks.is_empty() { Self(None) } else { Self(Some(networks.into())) }
    }

    pub(crate) fn covers(&self, ip: IpAddr) -> bool {
        let (Some(networks), IpAddr::V4(ip)) = (&self.0, ip.to_canonical()) else { return false };
        networks.iter().any(|network| network.contains(&ip))
    }

    pub(crate) fn networks(&self) -> &[Ipv4Net] {
        self.0.as_deref().unwrap_or_default()
    }
}

/// `ip` 是不是登记着的虚拟 IP 之一。
pub(crate) fn is_claimed(addresses: &[Ipv4Addr], ip: IpAddr) -> bool {
    matches!(ip.to_canonical(), IpAddr::V4(ip) if addresses.contains(&ip))
}

/// 一块虚拟网卡在路径层的登记（[`Paths::claim_vnet`](crate::Paths::claim_vnet)）。丢弃时撤销。
///
/// 交给读写这块网卡的引擎拿着：引擎停了、网卡释放了，登记也就没了，不需要另外一条"释放"的路径。
#[derive(Debug)]
#[must_use = "丢弃它就撤销了登记：要和虚拟网卡放在一起"]
pub struct VnetClaim {
    held: Option<(Weak<Shared>, u64)>,
}

impl VnetClaim {
    pub(crate) fn new(shared: &Arc<Shared>, network: Ipv4Net, address: Ipv4Addr) -> Self {
        let id = shared.vnets.add(network, address);
        wake(shared);
        Self { held: Some((Arc::downgrade(shared), id)) }
    }

    /// 一个什么都没登记的凭据：给不连着路径层的引擎用（测试里的内存网卡）。
    pub const fn detached() -> Self {
        Self { held: None }
    }
}

impl Drop for VnetClaim {
    fn drop(&mut self) {
        let Some((shared, id)) = self.held.take() else { return };
        // 路径层已经没了：没有登记可撤。
        let Some(shared) = shared.upgrade() else { return };
        shared.vnets.remove(id);
        wake(&shared);
    }
}

/// 让控制任务现在就来看。队列满了、控制任务停了都没关系：它每批开头比版本号，最慢的一批是定时器的那一拍。
fn wake(shared: &Shared) {
    let _queued = shared.ctrl.try_send(Ctrl::Wake);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(text: &str) -> Ipv4Net {
        text.parse().unwrap()
    }

    #[test]
    fn only_ipv4_addresses_inside_a_claimed_network_are_covered_however_they_are_written() {
        let guard = Guard::of(vec![net("10.66.0.0/16")]);
        for inside in ["10.66.0.1", "10.66.255.254", "::ffff:10.66.3.7"] {
            assert!(guard.covers(inside.parse().unwrap()), "{inside}");
        }
        for outside in ["10.67.0.1", "192.168.1.5", "::ffff:10.67.0.1", "fd00::a42:307", "2001:db8::1"] {
            assert!(!guard.covers(outside.parse().unwrap()), "{outside}");
        }
        assert!(!Guard::none().covers("10.66.0.1".parse().unwrap()));
        assert!(is_claimed(&["10.66.0.1".parse().unwrap()], "::ffff:10.66.0.1".parse().unwrap()));
        assert!(!is_claimed(&["10.66.0.1".parse().unwrap()], "10.66.0.2".parse().unwrap()));
    }

    #[test]
    fn the_range_is_the_same_whatever_order_and_spelling_the_claims_came_in() {
        let vnets = Vnets::default();
        assert_eq!(vnets.snapshot(), (Guard::none(), Vec::new()));
        // 登记时给的是网卡的地址加前缀：按网段算。
        let first = vnets.add(net("10.66.0.5/16"), "10.66.0.5".parse().unwrap());
        let second = vnets.add(net("10.80.0.0/24"), "10.80.0.9".parse().unwrap());
        let (guard, addresses) = vnets.snapshot();
        assert_eq!(guard, Guard::of(vec![net("10.80.0.0/24"), net("10.66.0.0/16"), net("10.66.0.0/16")]));
        assert_eq!(guard.networks(), [net("10.66.0.0/16"), net("10.80.0.0/24")]);
        assert_eq!(addresses, ["10.66.0.5".parse::<Ipv4Addr>().unwrap(), "10.80.0.9".parse().unwrap()]);
        assert_eq!(vnets.version(), 2);

        vnets.remove(first);
        assert_eq!(vnets.snapshot().0.networks(), [net("10.80.0.0/24")]);
        vnets.remove(second);
        assert_eq!(vnets.snapshot().0, Guard::none());
        assert_eq!(vnets.version(), 4, "每次登记、撤销都算一次变化");
    }
}
