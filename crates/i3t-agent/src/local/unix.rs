//! Unix 上的本机 RPC，Core 一侧：在 Unix 域套接字上监听、取对端身份。端点在哪里、客户端怎么连在 `i3t-local` 里。
//!
//! - 系统服务的套接字在 `/run/i3t`（Linux，systemd 单元的 `RuntimeDirectory=i3t` 建它，属主是服务账户）或者
//!   `/var/run/i3t`（其它系统，Core 自己建，0755）。这个目录只有 Core 的账户（或者 root）能写，别人放不进同名的文件；
//!   目录不是这样的就不用它，记一条错误。
//! - 套接字文件本身 0666：谁能连由 Core 在握手时按对端身份决定。
//! - 同一个状态目录只许一个 Core：监听之前锁上状态目录里的 `core.lock`（`flock`，进程没了锁就没了）。锁不上就是另一个
//!   Core 在用；锁上了，残留的套接字文件就一定是死掉的 Core 留下的。两个 Core 同时起来时不会一个删掉另一个刚绑上的。
//! - 对端身份：`peer_cred`（Linux 是 `SO_PEERCRED`，macOS 是 `getpeereid`）得到 uid 和主组，附加组按用户名用
//!   `getgrouplist` 查。只有 `[local]` 里写了组时才查组：查组可能要问目录服务，慢。

use std::ffi::{CStr, CString};
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use i3t_local::Endpoint;
use i3t_local::unix::{SUN_PATH, effective_uid, peer, too_long};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinSet;

use super::access::{Account, Identity};
use super::server::{self, Backend, Caller, Server};

/// Core 接受的一条连接。
pub(crate) type Stream = UnixStream;

/// 监听着的套接字。丢弃时删掉套接字文件（还是自己建的那一个的话）。
pub(crate) struct Listener {
    listener: UnixListener,
    path: PathBuf,
    /// 套接字文件的设备号和 inode：删之前确认它没有被换掉。
    file: (u64, u64),
    /// 锁着的 `core.lock`，丢弃时（在删掉套接字文件之后）放开。
    _lock: fs::File,
}

impl Listener {
    /// 在 `endpoint` 上监听。残留的套接字文件（上一个 Core 被杀掉时留下的）确认没有人在听之后删掉重建。
    ///
    /// # Errors
    ///
    /// 系统服务的目录不能用、路径太长、已经有另一个 Core 在听，或者绑定失败。
    pub(crate) fn bind(endpoint: &Endpoint) -> anyhow::Result<Self> {
        let path = endpoint.path();
        ensure!(!too_long(path), "本机接口的套接字路径 {} 超过系统允许的 {} 字节，请换一个短一些的状态目录", path.display(), SUN_PATH - 1);
        let lock = lock_state_dir(endpoint.state_dir(), path)?;
        if endpoint.is_system()
            && let Some(dir) = path.parent()
        {
            ensure_run_dir(dir)?;
        }
        remove_stale(path)?;
        let listener = UnixListener::bind(path).with_context(|| format!("在 {} 上监听", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o666)).with_context(|| format!("设置 {} 的权限", path.display()))?;
        let meta = fs::symlink_metadata(path).with_context(|| format!("查看 {}", path.display()))?;
        Ok(Self { listener, path: path.to_path_buf(), file: (meta.dev(), meta.ino()), _lock: lock })
    }

    pub(crate) async fn accept(&self) -> io::Result<Stream> {
        self.listener.accept().await.map(|(stream, _)| stream)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let ours = fs::symlink_metadata(&self.path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.file);
        if ours && let Err(error) = fs::remove_file(&self.path) {
            tracing::debug!(path = %self.path.display(), %error, "删除本机接口的套接字文件失败");
        }
    }
}

/// 接受连接，每条交给 [`server::serve`]，直到这个 future 被丢弃（连同所有连接）。
pub(crate) async fn accept<B: Backend>(listener: Listener, server: Arc<Server<B>>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(stream) => {
                    // 对端的 uid 这时就有（内核给的，不查账户数据库）：同一个账户占多少条、给 admin 留的名额，握手之前就算。
                    let caller = peer(&stream).ok().map(|(uid, _)| Caller { key: format!("u:{uid}"), admin: is_admin(uid) });
                    server::dispatch(&server, &mut connections, stream, caller.as_ref(), Box::new(identify));
                }
                Err(error) => {
                    // 比如打开的文件数到了上限：等一下再接，不要空转。
                    tracing::warn!(%error, "本机接口：接受连接失败");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

/// 握手时取对端身份：uid 和主组当场取，查组（可能要问目录服务）放到阻塞线程上做。
fn identify(stream: &Stream, groups: bool) -> Pin<Box<dyn Future<Output = io::Result<Identity>> + Send>> {
    let peer = peer(stream);
    Box::pin(async move {
        let (uid, gid) = peer?;
        if !groups {
            return Ok(identity(uid, gid, false));
        }
        tokio::task::spawn_blocking(move || identity(uid, gid, true)).await.map_err(io::Error::other)
    })
}

/// 系统服务的套接字目录：没有就建（0755），有的话要是目录、不是链接，属主是 root 或者自己，别人不能写。
fn ensure_run_dir(dir: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::DirBuilder::new().mode(0o755).create(dir) {
                // umask 可能去掉了别人的读和进入：放套接字的目录别人要能进。
                Ok(()) => {
                    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).with_context(|| format!("设置 {} 的权限", dir.display()))?
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error).with_context(|| format!("创建 {}", dir.display())),
            }
        }
        Err(error) => return Err(error).with_context(|| format!("查看 {}", dir.display())),
        Ok(_) => {}
    }
    let meta = fs::symlink_metadata(dir).with_context(|| format!("查看 {}", dir.display()))?;
    ensure!(meta.file_type().is_dir(), "{} 不是目录（或者是链接），不在这里放本机接口的套接字", dir.display());
    let me = effective_uid();
    ensure!(
        meta.uid() == 0 || meta.uid() == me,
        "{} 的属主（uid {}）不是 root 或本账户，不在这里放本机接口的套接字",
        dir.display(),
        meta.uid()
    );
    ensure!(meta.mode() & 0o022 == 0, "{} 别的账户能写（权限 {:o}），不在这里放本机接口的套接字", dir.display(), meta.mode() & 0o7777);
    Ok(())
}

/// 锁上状态目录里的 `core.lock`：只有它自己能读写，不跟随链接，执行别的程序时不带过去。锁不上是另一个 Core
/// 在用这个状态目录（它的端点是 `endpoint`）。
fn lock_state_dir(state_dir: &Path, endpoint: &Path) -> anyhow::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let path = state_dir.join("core.lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .with_context(|| format!("打开 {}", path.display()))?;
    // SAFETY: `file` 开着，描述符有效；flock 不碰内存。
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            return Err(super::AlreadyServed(endpoint.display().to_string()).into());
        }
        return Err(error).with_context(|| format!("锁上 {}", path.display()));
    }
    Ok(file)
}

/// 删掉残留的套接字文件：确认它是套接字、没有人在听。
fn remove_stale(path: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("查看 {}", path.display())),
        Ok(meta) if !meta.file_type().is_socket() => bail!("{} 已经存在、不是套接字，不删除它", path.display()),
        Ok(_) => match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => Err(super::AlreadyServed(path.display().to_string()).into()),
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                fs::remove_file(path).with_context(|| format!("删除残留的 {}", path.display()))
            }
            Err(error) => Err(error).with_context(|| format!("确认 {} 上有没有人在听", path.display())),
        },
    }
}

/// uid 为 `uid`、主组为 `gid` 的对端是谁。`groups` 为真时查它所在的附加组（可能要问目录服务）。
pub(crate) fn identity(uid: u32, gid: u32, groups: bool) -> Identity {
    let name = if groups { user_name(uid).ok().flatten() } else { None };
    let mut principals = vec![format!("u:{uid}"), format!("g:{gid}")];
    if let Some(name) = &name {
        match groups_of(name, gid) {
            Ok(list) => principals.extend(list.into_iter().filter(|&group| group != gid).map(|group| format!("g:{group}"))),
            Err(error) => tracing::debug!(uid, %error, "查询账户所在的组失败"),
        }
    }
    let display = name.map_or_else(|| format!("uid {uid}"), |name| format!("{name} (uid {uid})"));
    Identity { key: format!("u:{uid}"), display, principals, admin: is_admin(uid) }
}

/// root 和 Core 自己的账户是 admin。
fn is_admin(uid: u32) -> bool {
    uid == 0 || uid == effective_uid()
}

/// `[local]` 里的一项解析成 `u:<uid>` 或者 `g:<gid>`。
pub(crate) fn principal(account: &Account) -> io::Result<Option<String>> {
    match account {
        Account::User(name) => Ok(uid_of(name)?.map(|uid| format!("u:{uid}"))),
        Account::Group(name) => Ok(gid_of(name)?.map(|gid| format!("g:{gid}"))),
    }
}

/// 名字写成 C 字符串；中间有 0 的名字不可能是账户。
fn c_name(name: &str) -> Option<CString> {
    CString::new(name).ok()
}

/// 反复调用一个 `get…_r` 函数，缓冲区不够时加大。返回 `Ok(None)` 表示没有这一项。
fn lookup<T>(mut call: impl FnMut(&mut [libc::c_char]) -> (libc::c_int, Option<T>)) -> io::Result<Option<T>> {
    let mut size = 1024;
    loop {
        let mut buffer = vec![0 as libc::c_char; size];
        match call(&mut buffer) {
            (0, found) => return Ok(found),
            (libc::ERANGE, _) if size < 1 << 20 => size *= 4,
            // 有的系统找不到时报这几个，不算出错。
            (libc::ENOENT | libc::ESRCH | libc::EBADF | libc::EPERM, _) => return Ok(None),
            (code, _) => return Err(io::Error::from_raw_os_error(code)),
        }
    }
}

fn uid_of(name: &str) -> io::Result<Option<u32>> {
    let Some(name) = c_name(name) else { return Ok(None) };
    lookup(|buffer| {
        // SAFETY: passwd 是普通的 C 结构体，全零是合法的值；系统只往里面和 `buffer` 里写。
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `name` 以 0 结尾；`entry`、`buffer`、`result` 都可写，`buffer.len()` 是它的真实长度。
        let code = unsafe { libc::getpwnam_r(name.as_ptr(), &raw mut entry, buffer.as_mut_ptr(), buffer.len(), &raw mut result) };
        (code, (!result.is_null()).then_some(entry.pw_uid))
    })
}

fn user_name(uid: u32) -> io::Result<Option<String>> {
    lookup(|buffer| {
        // SAFETY: 同 `uid_of`。
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `entry`、`buffer`、`result` 都可写，`buffer.len()` 是它的真实长度。
        let code = unsafe { libc::getpwuid_r(uid, &raw mut entry, buffer.as_mut_ptr(), buffer.len(), &raw mut result) };
        // SAFETY: 找到时 `pw_name` 指向 `buffer` 里一个以 0 结尾的字符串，`buffer` 这时还在。
        let name = (!result.is_null() && !entry.pw_name.is_null())
            .then(|| unsafe { CStr::from_ptr(entry.pw_name) }.to_string_lossy().into_owned());
        (code, name)
    })
}

fn gid_of(name: &str) -> io::Result<Option<u32>> {
    let Some(name) = c_name(name) else { return Ok(None) };
    lookup(|buffer| {
        // SAFETY: group 是普通的 C 结构体，全零是合法的值；系统只往里面和 `buffer` 里写。
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::group = std::ptr::null_mut();
        // SAFETY: `name` 以 0 结尾；`entry`、`buffer`、`result` 都可写，`buffer.len()` 是它的真实长度。
        let code = unsafe { libc::getgrnam_r(name.as_ptr(), &raw mut entry, buffer.as_mut_ptr(), buffer.len(), &raw mut result) };
        (code, (!result.is_null()).then_some(entry.gr_gid))
    })
}

/// 账户 `name`（主组 `gid`）所在的组，包括主组。
///
/// 缓冲区先用主组填满：系统没写到的位置（查到一半出了错、Linux 和 macOS 在缓冲区不够时各填多少不一样）读出来是
/// 主组，本来就在里面，不会凭空多出一个组（比如全零时的 gid 0，那是 root 或 wheel）。不够时按系统说的个数加大重查，
/// 最多查到 [`MOST`] 个。
fn groups_of(name: &str, gid: u32) -> io::Result<Vec<u32>> {
    let Some(name) = c_name(name) else { return Ok(vec![gid]) };
    let mut size = 64;
    loop {
        let mut count = libc::c_int::try_from(size).unwrap_or(libc::c_int::MAX);
        #[cfg(target_vendor = "apple")]
        let (code, groups) = {
            let mut groups = vec![gid.cast_signed(); size];
            // SAFETY: `name` 以 0 结尾；`groups` 有 `count` 项可写；系统只往 `groups` 和 `count` 里写。
            let code = unsafe { libc::getgrouplist(name.as_ptr(), gid.cast_signed(), groups.as_mut_ptr(), &raw mut count) };
            (code, groups.into_iter().map(i32::cast_unsigned).collect::<Vec<_>>())
        };
        #[cfg(not(target_vendor = "apple"))]
        let (code, groups) = {
            let mut groups = vec![gid; size];
            // SAFETY: 同上。
            let code = unsafe { libc::getgrouplist(name.as_ptr(), gid, groups.as_mut_ptr(), &raw mut count) };
            (code, groups)
        };
        let reported = usize::try_from(count).unwrap_or(0);
        if code >= 0 {
            let mut groups = groups;
            groups.truncate(reported.min(size));
            return Ok(groups);
        }
        if size >= MOST {
            // 超过上限：用查到的这些（没写到的位置是主组）。
            tracing::debug!(name = %name.to_string_lossy(), "账户所在的组超过 {MOST} 个，只看前 {MOST} 个");
            return Ok(groups);
        }
        // glibc 把 `count` 改成要的个数；macOS 不改。
        size = reported.clamp(size * 2, MOST);
    }
}

/// 最多看一个账户所在的这么多个组。
const MOST: usize = 1024;

#[cfg(test)]
mod tests {
    use i3t_local::{ConnectError, connect};

    use super::*;

    #[test]
    fn this_account_and_its_groups_resolve_and_a_made_up_one_does_not() {
        let me = effective_uid();
        let name = user_name(me).unwrap().expect("跑测试的账户有名字");
        assert_eq!(principal(&Account::User(name.clone())).unwrap(), Some(format!("u:{me}")));
        assert_eq!(principal(&Account::User("i3t-no-such-user-0xdead".into())).unwrap(), None);
        assert_eq!(principal(&Account::Group("i3t-no-such-group-0xdead".into())).unwrap(), None);
        // SAFETY: getegid 不会失败，不碰内存。
        let gid = unsafe { libc::getegid() };
        let who = identity(me, gid, true);
        assert!(who.admin, "Core 自己的账户");
        assert!(who.display.contains(&name));
        assert!(who.principals.contains(&format!("g:{gid}")));
        assert!(!identity(me, gid, false).display.contains(&name), "不查组时也不查名字");
    }

    #[test]
    fn the_groups_of_an_account_are_the_ones_the_system_lists() {
        let me = effective_uid();
        let name = user_name(me).unwrap().expect("跑测试的账户有名字");
        // SAFETY: getegid 不会失败，不碰内存。
        let gid = unsafe { libc::getegid() };
        let groups = groups_of(&name, gid).unwrap();
        assert!(groups.contains(&gid), "主组在里面");
        // 跑测试的账户是 root 时才在 0 号组里：多出来的 0 是没写到的位置。
        if me != 0 && gid != 0 {
            let listed = std::process::Command::new("id").arg("-G").arg(&name).output().unwrap();
            let listed: Vec<u32> = String::from_utf8_lossy(&listed.stdout).split_whitespace().filter_map(|id| id.parse().ok()).collect();
            assert_eq!(groups.contains(&0), listed.contains(&0), "{groups:?} 对 {listed:?}");
        }
        // 写不成 C 字符串的名字只有主组。
        assert_eq!(groups_of("bad\0name", 7).unwrap(), vec![7]);
    }

    #[tokio::test]
    async fn the_socket_is_open_to_everyone_goes_away_on_drop_and_a_stale_one_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::of(dir.path());
        let listener = Listener::bind(&endpoint).unwrap();
        let mode = fs::metadata(endpoint.path()).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o666);
        let client = connect(&endpoint).await.expect("自己连自己");
        let server = listener.accept().await.unwrap();
        assert_eq!(peer(&server).unwrap().0, effective_uid());
        drop((client, server));
        let second = Listener::bind(&endpoint).err().expect("已经有人在听");
        assert!(second.is::<crate::local::AlreadyServed>(), "{second:#}");
        assert!(endpoint.path().exists(), "别人的不删");
        drop(listener);
        assert!(!endpoint.path().exists(), "丢弃时删掉");
        assert!(matches!(connect(&endpoint).await, Err(ConnectError::NotRunning)));

        // 被杀掉的 Core 留下的文件：没有人在听。
        let stale = std::os::unix::net::UnixListener::bind(endpoint.path()).unwrap();
        drop(stale);
        assert!(matches!(connect(&endpoint).await, Err(ConnectError::NotRunning)), "残留的文件当作没有在运行");
        // 同时在跑的测试 fork 出来的子进程（比如上面执行 `id -G` 的那个）在 exec 之前拿着 `core.lock` 的一份描述符
        // （O_CLOEXEC 到 exec 才关），刚丢掉的 Core 的锁要等它 exec 之后才放开：没放开时稍等再试。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let _listener = loop {
            match Listener::bind(&endpoint) {
                Ok(listener) => break listener,
                Err(error) if error.is::<crate::local::AlreadyServed>() && std::time::Instant::now() < deadline => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => panic!("删掉残留的重建：{error:#}"),
            }
        };

        let other = tempfile::tempdir().unwrap();
        let file = Endpoint::of(other.path());
        fs::write(file.path(), b"not a socket").unwrap();
        assert!(Listener::bind(&file).is_err(), "不是套接字的不删");
        assert!(file.path().exists());
    }

    #[test]
    fn a_run_dir_others_can_write_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        ensure_run_dir(&run).unwrap();
        assert_eq!(fs::metadata(&run).unwrap().mode() & 0o777, 0o755);
        fs::set_permissions(&run, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(ensure_run_dir(&run).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        assert!(ensure_run_dir(&link).is_err(), "链接不用");
    }
}
