//! Linux 上的做法。
//!
//! `IP_PMTUDISC_PROBE`：数据报带 DF 位，超过出口网卡 MTU 时 `sendmsg` 返回 `EMSGSIZE`，内核不替它分片。不用
//! `IP_PMTUDISC_DO`：那样内核还会按它缓存的路径 MTU 拒发，而路径 MTU 由连接层自己探测。这个选项设在 IPv6 的 socket
//! 上也有效，管的是它发往 IPv4 映射地址的数据报。IPv6 只设 `IPV6_MTU_DISCOVER` 时内核仍然会在本机分片，要再加
//! `IPV6_DONTFRAG`。

use std::io;
use std::net::UdpSocket;

use super::{Families, set};

pub(super) fn forbid(socket: &UdpSocket, families: Families) -> io::Result<()> {
    if families.v4 {
        set(socket, libc::IPPROTO_IP, libc::IP_MTU_DISCOVER, libc::IP_PMTUDISC_PROBE)?;
    }
    if families.v6 {
        set(socket, libc::IPPROTO_IPV6, libc::IPV6_MTU_DISCOVER, libc::IPV6_PMTUDISC_PROBE)?;
        set(socket, libc::IPPROTO_IPV6, libc::IPV6_DONTFRAG, 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::get;
    use crate::port::UdpPort;

    #[tokio::test]
    async fn every_kind_of_port_has_fragmentation_forbidden() {
        for bind in ["127.0.0.1:0", "0.0.0.0:0", "[::]:0", "[::1]:0"] {
            // 没有 IPv6 的机器上后两个绑不上，0.0.0.0 退回只绑 IPv4。
            let Ok(port) = UdpPort::bind(bind.parse().unwrap()) else { continue };
            assert!(!port.may_fragment(), "{bind}");
            assert_eq!(get(&port.io, libc::IPPROTO_IP, libc::IP_MTU_DISCOVER).unwrap(), libc::IP_PMTUDISC_PROBE, "{bind}");
            if port.local_addr().is_ipv6() {
                assert_eq!(get(&port.io, libc::IPPROTO_IPV6, libc::IPV6_MTU_DISCOVER).unwrap(), libc::IPV6_PMTUDISC_PROBE, "{bind}");
                assert_eq!(get(&port.io, libc::IPPROTO_IPV6, libc::IPV6_DONTFRAG).unwrap(), 1, "{bind}");
            }
        }
    }
}
