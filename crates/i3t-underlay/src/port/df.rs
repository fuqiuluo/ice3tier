//! 禁止节点端口发出的数据报被 IP 层分片。
//!
//! 连接层自己探测路径 MTU，超过出口 MTU 的数据报应该发不出去（[`super::UdpPort`] 把这个错误当成预料之中的），而不是
//! 被内核切开。虚拟网卡的引擎也靠这一点：节点的包被路由进自己的虚拟网卡时，它凭 UDP 端口认出它们，分片的后续片上
//! 没有端口（`i3t-vnet` 的引擎对分片另有处理，不依赖这里，但端口不产生分片时那段处理就用不上）。
//!
//! 用哪个选项、能不能设在双栈 socket 上，每个系统都不一样，所以各写一个模块，设完读回：
//!
//! | 系统 | IPv4（含双栈 socket 上的 IPv4 映射地址） | IPv6 |
//! |---|---|---|
//! | Linux | `IP_MTU_DISCOVER = IP_PMTUDISC_PROBE` | `IPV6_MTU_DISCOVER = IPV6_PMTUDISC_PROBE` 和 `IPV6_DONTFRAG` |
//! | macOS | IPv4 socket 上 `IP_DONTFRAG`；双栈 socket 上只有 `IPV6_DONTFRAG` 可设，它也管 IPv4 | `IPV6_DONTFRAG` |
//! | Windows | `IP_DONTFRAGMENT` | `IPV6_DONTFRAG` |
//!
//! 别的系统上没有单独核对过，沿用 `quinn-udp` 建 socket 时的结论。

use std::io;
use std::net::UdpSocket;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

/// 这个 socket 用哪些地址族发包。双栈的 socket 两个都是。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Families {
    pub v4: bool,
    pub v6: bool,
}

/// 在 `socket` 上禁止 IP 分片，并读回确认设上了。
///
/// # Errors
///
/// 系统不认这个选项，或者读回来不是设进去的值。调用方把它当成"这个端口发的数据报可能被分片"，不当成绑定失败。
pub(super) fn forbid(socket: &UdpSocket, families: Families) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        platform::forbid(socket, families)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (socket, families);
        Ok(())
    }
}

/// 设一个整数选项并读回。
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn set(socket: &UdpSocket, level: libc::c_int, name: libc::c_int, value: libc::c_int) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let len = libc::socklen_t::try_from(size_of::<libc::c_int>()).expect("一个整数的长度放得进 socklen_t");
    // SAFETY: 描述符在 `socket` 活着期间有效；值的指针和长度指的是栈上的一个整数。
    if unsafe { libc::setsockopt(socket.as_raw_fd(), level, name, (&raw const value).cast(), len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let got = get(socket, level, name)?;
    if got != value {
        return Err(io::Error::other(format!("套接字选项 {level}/{name} 设成 {value}，读回来是 {got}")));
    }
    Ok(())
}

/// 读一个整数选项。
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn get(socket: &impl std::os::fd::AsRawFd, level: libc::c_int, name: libc::c_int) -> io::Result<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut len = libc::socklen_t::try_from(size_of::<libc::c_int>()).expect("一个整数的长度放得进 socklen_t");
    // SAFETY: 描述符有效；值和长度的指针指的是栈上的变量，长度写的就是这个整数的大小。
    if unsafe { libc::getsockopt(socket.as_raw_fd(), level, name, (&raw mut value).cast(), &raw mut len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}
