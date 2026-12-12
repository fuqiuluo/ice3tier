//! Windows 上的本机 RPC，Core 一侧：在命名管道上监听、取对端身份。端点在哪里、客户端怎么连在 `i3t-local` 里。
//!
//! - 系统服务的管道是 `\\.\pipe\i3t`，访问控制给 SYSTEM、Administrators 和 Core 自己的账户全部权限，给
//!   Authenticated Users 读写，但不给"新建管道实例"（`FILE_CREATE_PIPE_INSTANCE`，和 `FILE_APPEND_DATA` 是同一位）：
//!   别人不能在 Core 的名下再开一个实例来冒充它。谁能用由 Core 在握手时按对端身份决定。
//! - 其它状态目录的管道只给当前账户、SYSTEM 和 Administrators。
//! - 第一个实例用 `FILE_FLAG_FIRST_PIPE_INSTANCE` 建：别人抢先建了同名管道时 Core 建不出来，记一条错误。
//! - 管道的属主明确写上：SYSTEM 运行时是 SYSTEM，提权的管理员是 Administrators，否则是当前账户。客户端连上之后
//!   先看属主（`i3t-local`）：普通用户建不出属主是这两个组的管道，所以抢先建了同名管道的也冒充不了 Core。
//!   Core 自己起来时发现管道已经有了，也这样看：属主可信的是另一个 Core（[`AlreadyServed`](super::AlreadyServed)），
//!   不是的是别人抢先建的，照样起来、没有本机接口。
//! - 提权的管理员（不是 SYSTEM）运行系统服务的 Core 时，未提权的同一个账户（UAC 拆开的另一半）算普通用户：不是
//!   admin，管道上也只有 Authenticated Users 那一份权限，建不了新的实例。
//! - 受限的令牌（`CreateRestrictedToken`、账户本身只用于拒绝的）和 AppContainer（沙箱里的程序）一律不认：它们是
//!   这个账户故意放进笼子里的程序，不能凭账户的名义用节点。
//! - 对端身份：读到握手之后（命名管道要先读到数据才能模拟）`ImpersonateNamedPipeClient`，取线程令牌里的账户和
//!   已启用的组，马上 `RevertToSelf`。客户端打开管道时只给"识别"级别的模拟，所以这里也只能认出它是谁。

use std::ffi::OsStr;
use std::future::Future;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::ptr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Context;
use i3t_local::Endpoint;
use i3t_local::windows::{ADMINISTRATORS, Local, SYSTEM, token_information, wide};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::task::JoinSet;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, ERROR_NONE_MAPPED, GetLastError, HANDLE,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{
    IsTokenRestricted, LookupAccountNameW, PSID, RevertToSelf, SID_AND_ATTRIBUTES, SID_NAME_USE, SidTypeAlias, SidTypeGroup, SidTypeUser,
    SidTypeWellKnownGroup, TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER, TokenGroups, TokenIsAppContainer, TokenUser,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::SystemServices::{SE_GROUP_ENABLED, SE_GROUP_USE_FOR_DENY_ONLY};
use windows_sys::Win32::System::Threading::{CreateMutexExW, GetCurrentThread, OpenThreadToken, SYNCHRONIZATION_SYNCHRONIZE};

use super::access::{Account, Identity};
use super::server::{self, Backend, Server};
use crate::state::windows::{Account as Me, Descriptor, security_attributes, sid_string};

/// Authenticated Users 对系统服务的管道的权限：读（`FILE_GENERIC_READ`），写数据和属性，但没有
/// `FILE_APPEND_DATA`（对管道来说就是 `FILE_CREATE_PIPE_INSTANCE`）。
const READ_WRITE: u32 = 0x0012_019B;

/// 终端和系统服务共用的全局互斥体。首个进程持有句柄，已存在时返回 `None`。
///
/// # Errors
///
/// 名字不合法、访问控制设置失败，或系统无法创建或打开互斥体。
pub fn try_lock_core(name: &str) -> io::Result<Option<OwnedHandle>> {
    let name = wide(OsStr::new(&format!("Global\\{name}")))?;
    // 已有的互斥体不能以零权限打开。默认访问列表又跟着创建者，普通用户可能打不开服务创建的对象。
    // 所有账户只需 SYNCHRONIZE（0x00100000），不用修改互斥体或取得线程所有权。
    let descriptor = Descriptor::from_sddl("D:P(A;;0x00100000;;;WD)")?;
    let attributes = security_attributes(&descriptor);
    // SAFETY: 名字以零结尾，描述符在调用期间有效。紧接着读本次调用的错误码。
    let (handle, error) = unsafe { (CreateMutexExW(&raw const attributes, name.as_ptr(), 0, SYNCHRONIZATION_SYNCHRONIZE), GetLastError()) };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(error.cast_signed()));
    }
    // SAFETY: 创建或打开成功返回一个需要关闭的新句柄，只在这里接管一次。
    let lock = unsafe { OwnedHandle::from_raw_handle(handle) };
    Ok((error != ERROR_ALREADY_EXISTS).then_some(lock))
}

/// 运行这个进程的账户，查一次。
fn me() -> io::Result<&'static Me> {
    static ME: OnceLock<Me> = OnceLock::new();
    if let Some(me) = ME.get() {
        return Ok(me);
    }
    let me = Me::current()?;
    Ok(ME.get_or_init(|| me))
}

/// 监听着的管道：下一个等客户端的实例。
pub(crate) struct Listener {
    name: PathBuf,
    sddl: String,
    next: NamedPipeServer,
    /// 系统服务的管道。
    system: bool,
}

impl Listener {
    /// 建出第一个实例。
    ///
    /// # Errors
    ///
    /// 同名的管道已经有了（另一个 Core，或者别的程序抢先建了），或者建不出来。
    pub(crate) fn bind(endpoint: &Endpoint) -> anyhow::Result<Self> {
        let me = me().context("查询运行节点的账户")?;
        let owner = if me.user == SYSTEM {
            "SY"
        } else if me.privileged {
            "BA"
        } else {
            &me.user
        };
        let system = endpoint.is_system();
        let everyone = if system { format!("(A;;{READ_WRITE:#x};;;AU)") } else { String::new() };
        // 提权运行的系统服务的 Core：提权的自己已经在 BA 那一项里，不再按账户给，未提权的另一半只有 AU 那一份。
        let mine = if system && me.privileged { String::new() } else { format!("(A;;FA;;;{})", me.user) };
        let sddl = format!("O:{owner}D:P(A;;FA;;;SY)(A;;FA;;;BA){mine}{everyone}");
        let name = endpoint.path();
        let next = create(name, &sddl, true).map_err(|error| {
            if error.raw_os_error() != Some(ERROR_ACCESS_DENIED.cast_signed()) {
                return anyhow::Error::new(error).context(format!("建立管道 {}", name.display()));
            }
            match i3t_local::windows::served_by_core(endpoint) {
                Ok(true) => super::AlreadyServed(name.display().to_string()).into(),
                _ => anyhow::anyhow!("管道 {} 已经被别的程序抢先占用", name.display()),
            }
        })?;
        Ok(Self { name: name.to_path_buf(), sddl, next, system })
    }
}

/// 建一个管道实例，访问控制按 `sddl`。
fn create(name: &Path, sddl: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = Descriptor::from_sddl(sddl)?;
    let mut attributes = security_attributes(&descriptor);
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first).reject_remote_clients(true);
    // SAFETY: `attributes` 是一个完整的 SECURITY_ATTRIBUTES，指向的描述符 `descriptor` 在这次调用之后才释放；
    // 系统在建管道时复制描述符，不留着这个指针。
    unsafe { options.create_with_security_attributes_raw(name.as_os_str(), (&raw mut attributes).cast()) }
}

/// 接受连接，每条交给 [`server::serve`]，直到这个 future 被丢弃（连同所有连接）。
pub(crate) async fn accept<B: Backend>(mut listener: Listener, server: Arc<Server<B>>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            connected = listener.next.connect() => {
                // 先建出下一个实例，再把连上的这个交出去：中间没有一段时间管道名不存在，别人抢不走。
                let next = match create(&listener.name, &listener.sddl, false) {
                    Ok(next) => next,
                    Err(error) => {
                        tracing::warn!(%error, "本机接口：建立新的管道实例失败");
                        // 连上的这个客户端没法服务：断开它，这个实例回去等下一个，不留着连好的实例空转。
                        if let Err(error) = listener.next.disconnect() {
                            tracing::debug!(%error, "本机接口：断开管道实例失败");
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let pipe = std::mem::replace(&mut listener.next, next);
                let system = listener.system;
                match connected {
                    // 读到握手之前认不出对端：按"不知道是谁"的名额算。
                    Ok(()) => server::dispatch(&server, &mut connections, pipe, None, Box::new(move |pipe, _| identify(pipe, system))),
                    Err(error) => tracing::debug!(%error, "本机接口：等待客户端连接失败"),
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

/// 握手时取对端身份：模拟客户端，取线程令牌，马上回到自己。全在这一次调用里做完，不跨 `await`：
/// 模拟是按线程的。`system` 是系统服务的管道。
fn identify(pipe: &NamedPipeServer, system: bool) -> Pin<Box<dyn Future<Output = io::Result<Identity>> + Send>> {
    let identity = impersonated(pipe.as_raw_handle(), system);
    Box::pin(async move { identity })
}

fn impersonated(pipe: HANDLE, system: bool) -> io::Result<Identity> {
    // SAFETY: `pipe` 是一个连着客户端、已经读到过数据的管道实例的句柄。
    if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: GetCurrentThread 返回的伪句柄不用关闭；以进程自己的身份打开（客户端只给了识别级别）；成功时系统把
    // 令牌句柄写进局部变量 `token`。
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &raw mut token) };
    let error = io::Error::last_os_error();
    // SAFETY: 不碰内存。
    if unsafe { RevertToSelf() } == 0 {
        // 回不到自己的身份时这个线程一直带着客户端的令牌：不能让它再跑别的任务。
        tracing::error!(error = %io::Error::last_os_error(), "本机接口：模拟客户端之后无法恢复本进程的身份，节点退出");
        std::process::abort();
    }
    if opened == 0 {
        return Err(error);
    }
    // SAFETY: `token` 是刚打开的有效句柄，交给 `OwnedHandle` 关闭。
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // SAFETY: 令牌句柄有效、带 TOKEN_QUERY。
    if unsafe { IsTokenRestricted(token.as_raw_handle()) } != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "受限的令牌（restricted token）不能用本机接口"));
    }
    let app_container = token_information(&token, TokenIsAppContainer)?;
    // SAFETY: 系统在缓冲区开头写了一个 DWORD。
    if unsafe { app_container.as_ptr().cast::<u32>().read() } != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "AppContainer 里的程序不能用本机接口"));
    }
    let user = token_information(&token, TokenUser)?;
    // SAFETY: 系统在缓冲区开头写了一个 TOKEN_USER，其中的 SID 指向同一个缓冲区里面，缓冲区这时还在。
    let user = unsafe { user.as_ptr().cast::<TOKEN_USER>().read() }.User;
    if user.Attributes & SE_GROUP_USE_FOR_DENY_ONLY.cast_unsigned() != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "账户只用于拒绝的令牌不能用本机接口"));
    }
    let user = sid_string(user.Sid)?;
    let groups = token_information(&token, TokenGroups)?;
    let groups = groups.as_ptr().cast::<TOKEN_GROUPS>();
    // SAFETY: 系统在缓冲区开头写了一个 TOKEN_GROUPS，后面跟着 `GroupCount` 个 SID_AND_ATTRIBUTES，SID 都指向同一个
    // 缓冲区里面，缓冲区这时还在。
    let count = unsafe { (*groups).GroupCount } as usize;
    // SAFETY: 同上；`Groups` 是数组的开头。
    let first = unsafe { (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>() };
    let mut principals = vec![user.clone()];
    for index in 0..count {
        // SAFETY: `index` 小于 `GroupCount`，这一项在缓冲区里面。
        let group = unsafe { first.add(index).read_unaligned() };
        let enabled = group.Attributes & SE_GROUP_ENABLED.cast_unsigned() != 0;
        let deny_only = group.Attributes & SE_GROUP_USE_FOR_DENY_ONLY.cast_unsigned() != 0;
        if enabled && !deny_only {
            principals.push(sid_string(group.Sid)?);
        }
    }
    let me = me()?;
    // 提权运行的系统服务的 Core：同一个账户只有提权的那一半是 admin（Administrators 组已启用），未提权的算普通用户。
    let same_account = user == me.user && !(system && me.privileged);
    let admin = user == SYSTEM || same_account || principals.iter().any(|sid| sid == ADMINISTRATORS);
    Ok(Identity { key: user.clone(), display: user, principals, admin })
}

/// `[local]` 里的一项解析成 SID。直接写的 SID 照收（检查写法）；账户和组按名字在本机和域里找，账户只认用户，
/// `group:` 只认组：`i3t local allow Users` 不会把整个 Users 组放进来。
pub(crate) fn principal(account: &Account) -> io::Result<Option<String>> {
    let (Account::User(name) | Account::Group(name)) = account;
    if name.starts_with("S-1-") {
        let text = wide(OsStr::new(name))?;
        let mut sid: PSID = ptr::null_mut();
        // SAFETY: `text` 以 0 结尾；成功时系统分配 SID，地址写进 `sid`。
        if unsafe { ConvertStringSidToSidW(text.as_ptr(), &raw mut sid) } == 0 {
            return Ok(None);
        }
        let sid = Local(sid);
        return sid_string(sid.0).map(Some);
    }
    let text = wide(OsStr::new(name))?;
    let (mut sid_len, mut domain_len) = (0u32, 0u32);
    let mut kind: SID_NAME_USE = 0;
    // SAFETY: 只问要多大：不给缓冲区，系统只往三个局部变量里写。
    let sized = unsafe {
        LookupAccountNameW(
            ptr::null(),
            text.as_ptr(),
            ptr::null_mut(),
            &raw mut sid_len,
            ptr::null_mut(),
            &raw mut domain_len,
            &raw mut kind,
        )
    };
    if sized == 0 {
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(i32::cast_unsigned) {
            Some(ERROR_INSUFFICIENT_BUFFER) => {}
            Some(ERROR_NONE_MAPPED) => return Ok(None),
            _ => return Err(error),
        }
    }
    let mut sid = vec![0u64; (sid_len as usize).div_ceil(8)];
    let mut domain = vec![0u16; domain_len as usize];
    // SAFETY: 两个缓冲区可写，至少有系统刚说的那么大；系统只往它们和三个局部变量里写。
    let found = unsafe {
        LookupAccountNameW(
            ptr::null(),
            text.as_ptr(),
            sid.as_mut_ptr().cast(),
            &raw mut sid_len,
            domain.as_mut_ptr(),
            &raw mut domain_len,
            &raw mut kind,
        )
    };
    if found == 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error().map(i32::cast_unsigned) == Some(ERROR_NONE_MAPPED) { Ok(None) } else { Err(error) };
    }
    let fits = match account {
        Account::User(_) => kind == SidTypeUser,
        Account::Group(_) => [SidTypeGroup, SidTypeAlias, SidTypeWellKnownGroup].contains(&kind),
    };
    if !fits {
        return Ok(None);
    }
    sid_string(sid.as_mut_ptr().cast()).map(Some)
}

#[cfg(test)]
mod tests {
    use i3t_model::local::{CoreState, LiveStatus, PingReport, Role};
    use tokio::sync::watch;

    use i3t_local::{Client, ConnectError, Greeting, connect};

    use super::*;
    use crate::local::access::Access;
    use crate::local::server::{Asked, Refusal};

    struct Quiet;

    impl Backend for Quiet {
        fn status(&self) -> Option<LiveStatus> {
            Some(LiveStatus { version: "windows-test".into(), ..LiveStatus::default() })
        }

        fn ping(&self, _peer: String, _count: u32) -> impl Future<Output = Option<PingReport>> + Send + 'static {
            std::future::ready(Some(PingReport::default()))
        }

        fn ask(&self, asked: Asked) -> impl Future<Output = Result<serde_json::Value, Refusal>> + Send + 'static {
            std::future::ready(Ok(serde_json::Value::String(asked.method)))
        }
    }

    #[tokio::test]
    async fn the_pipe_serves_its_own_account_and_nobody_can_open_a_second_one() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::of(dir.path());
        assert!(endpoint.path().to_string_lossy().starts_with(r"\\.\pipe\i3t-"), "{}", endpoint.path().display());
        let listener = Listener::bind(&endpoint).unwrap();
        let second = Listener::bind(&endpoint).err().expect("第一个实例已经有了");
        assert!(second.is::<crate::local::AlreadyServed>(), "属主可信的管道是另一个 Core 开的：{second:#}");
        let (_state, states) = watch::channel(CoreState::Running);
        let server = Arc::new(Server::new(Quiet, Access::default(), "t".into(), None, states));
        let serving = tokio::spawn(accept(listener, server));
        for _ in 0..3 {
            let stream = connect(&endpoint).await.expect("连得上自己的管道");
            let greeting = Greeting { client: "test/0".into(), lang: None };
            let mut client = Client::handshake(stream, &greeting).await.unwrap();
            assert_eq!(client.welcome().role, Role::Admin, "Core 自己的账户");
            let status: LiveStatus = client.call("status", serde_json::Value::Null, Duration::from_secs(5)).await.unwrap();
            assert_eq!(status.version, "windows-test");
        }
        serving.abort();
        let _ = serving.await;
        assert!(matches!(connect(&endpoint).await, Err(ConnectError::NotRunning)), "关掉之后就没有了");
    }

    #[test]
    fn accounts_resolve_to_sids() {
        let me = me().unwrap();
        let name = std::env::var("USERNAME").unwrap();
        assert_eq!(principal(&Account::User(name)).unwrap().as_deref(), Some(me.user.as_str()));
        assert_eq!(principal(&Account::User(SYSTEM.into())).unwrap().as_deref(), Some(SYSTEM));
        assert_eq!(principal(&Account::Group("Administrators".into())).unwrap().as_deref(), Some(ADMINISTRATORS));
        assert_eq!(principal(&Account::User("Administrators".into())).unwrap(), None, "组不当账户");
        let name = std::env::var("USERNAME").unwrap();
        assert_eq!(principal(&Account::Group(name)).unwrap(), None, "账户不当组");
        assert_eq!(principal(&Account::User("S-1-not-a-sid".into())).unwrap(), None);
        assert_eq!(principal(&Account::User("i3t-no-such-user-0xdead".into())).unwrap(), None);
    }
}
