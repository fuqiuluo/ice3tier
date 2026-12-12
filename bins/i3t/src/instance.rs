//! 同一台机器只运行一个 Core。锁名与用户、状态目录、监听端口和程序版本无关。
//! 由系统原子地取得，进程退出时随句柄释放。状态目录上的 RPC 锁仍用于保护各自的端点。

use std::io;

use anyhow::Context;
use i3t_cli::texts::texts;

#[cfg(target_os = "linux")]
type Lock = std::os::unix::net::UnixDatagram;
#[cfg(all(unix, not(target_os = "linux")))]
type Lock = std::fs::File;
#[cfg(windows)]
type Lock = std::os::windows::io::OwnedHandle;

pub(super) fn acquire() -> anyhow::Result<Option<Lock>> {
    // Web 和 Wine 联调需要在一台机器模拟多个节点。只在编译测试程序时设置，运行时不能关闭检查。
    if option_env!("I3T_TEST_MULTI_NODE") == Some("1") {
        return Ok(None);
    }
    let t = &texts().ui;
    let lock = try_acquire("ice3tier-core").context(t.lock_core)?.context(t.core_running)?;
    Ok(Some(lock))
}

// 抽象套接字和网卡一样属于网络命名空间，不受 systemd 的 PrivateTmp 和挂载命名空间影响。
#[cfg(target_os = "linux")]
fn try_acquire(name: &str) -> io::Result<Option<Lock>> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;

    let address = SocketAddr::from_abstract_name(name)?;
    match Lock::bind_addr(&address) {
        Ok(socket) => Ok(Some(socket)),
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => Ok(None),
        Err(error) => Err(error),
    }
}

// macOS 的临时目录因账户而异。使用固定的共享路径，文件始终为空，退出不删，
// 否则还有进程持有旧 inode 时就可能在同名的新文件上再次取得锁。
#[cfg(all(unix, not(target_os = "linux")))]
fn try_acquire(name: &str) -> io::Result<Option<Lock>> {
    use std::fs::{OpenOptions, Permissions, TryLockError};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let path = format!("/var/tmp/{name}.lock");
    let file = match OpenOptions::new().write(true).create_new(true).mode(0o644).open(&path) {
        Ok(file) => {
            // 即使创建者的 umask 是 077，下一次也允许另一个账户只读打开它来取锁。
            file.set_permissions(Permissions::from_mode(0o644))?;
            file
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path)?;
            if !file.metadata()?.is_file() {
                return Err(io::Error::from(io::ErrorKind::InvalidInput));
            }
            file
        }
        Err(error) => return Err(error),
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

// Global 让系统服务和各个登录会话使用同一个名字。只看是否首个创建，不等待或取得线程所有权。
#[cfg(windows)]
fn try_acquire(name: &str) -> io::Result<Option<Lock>> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexExW;

    let name: Vec<u16> = format!("Global\\{name}\0").encode_utf16().collect();
    // SAFETY: 名字以零结尾且在调用期间有效。默认安全属性，句柄不可继承。紧接着读取本次调用的错误码。
    let (handle, error) = unsafe { (CreateMutexExW(std::ptr::null(), name.as_ptr(), 0, 0), GetLastError()) };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(error.cast_signed()));
    }
    // SAFETY: 创建或打开成功返回一个需要关闭的新句柄，只在这里接管一次。
    let lock = unsafe { Lock::from_raw_handle(handle) };
    Ok((error != ERROR_ALREADY_EXISTS).then_some(lock))
}

#[cfg(test)]
mod tests {
    use super::try_acquire;

    #[test]
    fn a_second_core_is_refused_until_the_first_one_exits() {
        // 不干扰开发机上正在运行的服务。
        let name = format!("ice3tier-core-test-{}", std::process::id());
        let first = try_acquire(&name).unwrap().unwrap();
        assert!(try_acquire(&name).unwrap().is_none());
        drop(first);
        assert!(try_acquire(&name).unwrap().is_some());
        #[cfg(all(unix, not(target_os = "linux")))]
        std::fs::remove_file(format!("/var/tmp/{name}.lock")).unwrap();
    }
}
