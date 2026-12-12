//! macOS 上的做法。
//!
//! IPv4 的 socket 用 `IP_DONTFRAG`。IPv6 的 socket（节点的端口就是一个双栈的）上 `IPPROTO_IP` 这一层的 `IP_DONTFRAG`
//! 设不了，绑定前后都是 `EINVAL`；只有 `IPV6_DONTFRAG` 可设。设了它之后，发往 IPv4 映射地址的数据报超过出口 MTU 时
//! `sendto` 同样返回 `EMSGSIZE`（macOS 27.2 上实测：经一块 MTU 1500 的网卡，1500 字节的包发得出，1501 字节的不行；
//! 不设时 3000 字节的也发得出，内核分了片）。这一点没有文档，所以另有一个在真网卡上发包的测试看着它
//! （`i3t-vnet` 的 `a_real_device_…`）。

use std::io;
use std::net::UdpSocket;

use super::{Families, set};

/// `<netinet6/in6.h>` 里的 `IPV6_DONTFRAG`。
const IPV6_DONTFRAG: libc::c_int = 62;

pub(super) fn forbid(socket: &UdpSocket, families: Families) -> io::Result<()> {
    if families.v6 { set(socket, libc::IPPROTO_IPV6, IPV6_DONTFRAG, 1) } else { set(socket, libc::IPPROTO_IP, libc::IP_DONTFRAG, 1) }
}

#[cfg(test)]
mod tests {
    use super::super::get;
    use super::IPV6_DONTFRAG;
    use crate::port::UdpPort;

    #[tokio::test]
    async fn every_kind_of_port_has_fragmentation_forbidden() {
        for bind in ["127.0.0.1:0", "0.0.0.0:0", "[::]:0", "[::1]:0"] {
            let Ok(port) = UdpPort::bind(bind.parse().unwrap()) else { continue };
            assert!(!port.may_fragment(), "{bind}");
            // 没有 IPv6 的机器上 0.0.0.0 退回只绑 IPv4。
            let set = if port.local_addr().is_ipv6() {
                get(&port.io, libc::IPPROTO_IPV6, IPV6_DONTFRAG)
            } else {
                get(&port.io, libc::IPPROTO_IP, libc::IP_DONTFRAG)
            };
            assert_eq!(set.unwrap(), 1, "{bind}");
        }
    }

    #[tokio::test]
    async fn the_ipv4_option_cannot_be_set_on_a_dual_stack_port() {
        // 哪天系统允许了，上面"双栈只设 IPV6_DONTFRAG"的做法就该跟着改成两个都设。
        let port = UdpPort::bind("[::]:0".parse().unwrap()).unwrap();
        let socket = std::net::UdpSocket::from(std::os::fd::OwnedFd::from(socket2::SockRef::from(&port.io).try_clone().unwrap()));
        let refused = super::set(&socket, libc::IPPROTO_IP, libc::IP_DONTFRAG, 1).unwrap_err();
        assert_eq!(refused.raw_os_error(), Some(libc::EINVAL));
    }
}
