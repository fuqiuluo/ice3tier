//! 仅节点 UDP 和 controller/relay TCP 使用物理接口。普通连接仍由系统选路。
use std::io;
use std::net::SocketAddr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

type Permit = fn(u16, SocketAddr) -> io::Result<()>;
static PERMIT: OnceLock<Permit> = OnceLock::new();
static UPLINK: AtomicU32 = AtomicU32::new(0);

pub fn configure(index: u32, permit: Permit) {
    let _ = PERMIT.set(permit);
    UPLINK.store(index, Ordering::Release);
}

pub(super) fn active() -> bool {
    super::BYPASS.load(Ordering::Relaxed)
}

#[cfg(target_os = "macos")]
fn bind(socket: &impl std::os::fd::AsFd, index: u32) -> io::Result<()> {
    socket2::SockRef::from(socket).bind_device_by_index_v4(std::num::NonZeroU32::new(index))
}

#[cfg(windows)]
fn bind(socket: &impl std::os::windows::io::AsSocket, index: u32) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{IP_UNICAST_IF, IPPROTO_IP, WSAGetLastError, setsockopt};
    let bytes = index.to_be_bytes();
    let raw = usize::try_from(socket.as_socket().as_raw_socket()).map_err(io::Error::other)?;
    // SAFETY: 句柄在调用期间有效，IP_UNICAST_IF 接受网络字节序的四字节索引。
    unsafe {
        if setsockopt(raw, IPPROTO_IP, IP_UNICAST_IF, bytes.as_ptr(), 4) != 0 {
            return Err(io::Error::from_raw_os_error(WSAGetLastError()));
        }
    }
    Ok(())
}

fn uplink() -> io::Result<u32> {
    match UPLINK.load(Ordering::Acquire) {
        0 => Err(io::Error::new(io::ErrorKind::NetworkUnreachable, "no physical IPv4 uplink")),
        index => Ok(index),
    }
}

pub(super) fn follow(socket: &tokio::net::UdpSocket, previous: &AtomicU32) -> io::Result<()> {
    let index = uplink()?;
    if previous.load(Ordering::Relaxed) != index {
        bind(socket, index)?;
        previous.store(index, Ordering::Relaxed);
    }
    Ok(())
}

pub(super) async fn prepare_tcp(socket: &tokio::net::TcpSocket, remote: SocketAddr) -> io::Result<()> {
    let local = if remote.is_ipv4() {
        bind(socket, uplink()?)?;
        SocketAddr::from(([0; 4], 0))
    } else {
        SocketAddr::from(([0; 16], 0))
    };
    socket.bind(local)?;
    let port = socket.local_addr()?.port();
    let permit = *PERMIT.get().ok_or_else(|| io::Error::other("exit guard not running"))?;
    tokio::task::spawn_blocking(move || permit(port, remote)).await?
}
