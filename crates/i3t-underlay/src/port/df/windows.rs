//! Windows 上的做法。
//!
//! IPv4 用 `IP_DONTFRAGMENT`，IPv6 用 `IPV6_DONTFRAG`。双栈的 socket 两个都要设：前一个管它发往 IPv4 映射地址的
//! 数据报。两个选项都是一个 DWORD 当布尔值用。

use std::io;
use std::net::UdpSocket;
use std::os::windows::io::AsRawSocket;

use windows_sys::Win32::Networking::WinSock::{
    IP_DONTFRAGMENT, IPPROTO_IP, IPPROTO_IPV6, IPV6_DONTFRAG, SOCKET, SOCKET_ERROR, getsockopt, setsockopt,
};

use super::Families;

pub(super) fn forbid(socket: &UdpSocket, families: Families) -> io::Result<()> {
    if families.v4 {
        set(socket, IPPROTO_IP, IP_DONTFRAGMENT)?;
    }
    if families.v6 {
        set(socket, IPPROTO_IPV6, IPV6_DONTFRAG)?;
    }
    Ok(())
}

/// 把一个布尔选项打开并读回。
fn set(socket: &UdpSocket, level: i32, name: i32) -> io::Result<()> {
    let on: u32 = 1;
    let len = i32::try_from(size_of::<u32>()).expect("一个 DWORD 的长度放得进 i32");
    // SAFETY: 句柄在 `socket` 活着期间有效；值的指针和长度指的是栈上的一个 DWORD。
    if unsafe { setsockopt(raw(socket), level, name, (&raw const on).cast(), len) } == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    if !get(socket, level, name)? {
        return Err(io::Error::other(format!("套接字选项 {level}/{name} 打开之后读回来是关着的")));
    }
    Ok(())
}

/// 读一个布尔选项。
fn get(socket: &impl AsRawSocket, level: i32, name: i32) -> io::Result<bool> {
    let mut value: u32 = 0;
    let mut len = i32::try_from(size_of::<u32>()).expect("一个 DWORD 的长度放得进 i32");
    // SAFETY: 句柄有效；值和长度的指针指的是栈上的变量，长度写的就是这个 DWORD 的大小。
    if unsafe { getsockopt(raw(socket), level, name, (&raw mut value).cast(), &raw mut len) } == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    Ok(value != 0)
}

fn raw(socket: &impl AsRawSocket) -> SOCKET {
    SOCKET::try_from(socket.as_raw_socket()).expect("套接字句柄放得进指针宽度的整数")
}

#[cfg(test)]
mod tests {
    use super::{IP_DONTFRAGMENT, IPPROTO_IP, IPPROTO_IPV6, IPV6_DONTFRAG, get};
    use crate::port::UdpPort;

    #[tokio::test]
    async fn every_kind_of_port_has_fragmentation_forbidden() {
        for (bind, v4) in [("127.0.0.1:0", true), ("0.0.0.0:0", true), ("[::]:0", true), ("[::1]:0", false)] {
            let Ok(port) = UdpPort::bind(bind.parse().unwrap()) else { continue };
            assert!(!port.may_fragment(), "{bind}");
            if v4 {
                assert!(get(&port.io, IPPROTO_IP, IP_DONTFRAGMENT).unwrap(), "{bind}");
            }
            if port.local_addr().is_ipv6() {
                assert!(get(&port.io, IPPROTO_IPV6, IPV6_DONTFRAG).unwrap(), "{bind}");
            }
        }
    }
}
