//! 状态目录锁排除同一实例，额外的系统锁排除其他目录的实例。
//! Linux 隔离在各自网络命名空间，桌面端防火墙则是整台机器共用。
use std::io;

#[cfg(target_os = "linux")]
pub(super) type Lease = std::os::unix::net::UnixListener;

#[cfg(target_os = "linux")]
pub(super) fn acquire() -> io::Result<Lease> {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    let addr = SocketAddr::from_abstract_name(b"ice3tier.internet.v1")?;
    Lease::bind_addr(&addr)
}

#[cfg(windows)]
pub(super) type Lease = std::os::windows::io::OwnedHandle;

#[cfg(windows)]
pub(super) fn acquire() -> io::Result<Lease> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateEventW,
    };
    let name: Vec<u16> = "Global\\ice3tier-internet-v1\0".encode_utf16().collect();
    // SAFETY: name 是以零结尾的 UTF-16 串。取得句柄后立刻接管其所有权，进程退出时内核释放。
    unsafe {
        let handle = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let lease = Lease::from_raw_handle(handle);
        if exists {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(lease)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) type Lease = std::fs::File;

#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn acquire() -> io::Result<Lease> {
    use std::os::unix::fs::OpenOptionsExt;
    let lease = Lease::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open("/var/run/ice3tier-internet.lock")?;
    lease.try_lock()?;
    Ok(lease)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn acquire() -> io::Result<Lease> {
    Err(io::ErrorKind::Unsupported.into())
}
