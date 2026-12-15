//! `i3t service`：把节点装成系统服务（Linux 上的 systemd、macOS 上的 launchd、Windows 的服务控制管理器）、卸载它、
//! 启停它，看它的状态和日志。
//!
//! 它属于"安装器"这一层：改的是这台机器（服务账户、程序文件、服务的定义），要 root 或管理员，不经本机 RPC。
//! 安装脚本（`deploy/install.sh`、`deploy/install.ps1`）只下载、校验签名，然后执行它；桌面程序提权执行它。
//!
//! `install` 做完机器上的那一半之后，节点上的事（允许账户、关掉虚拟网卡、加入网络）经本机 RPC 请 Core 去做，
//! 和别的客户端一样：Core 是节点状态唯一的写入者。
//!
//! 装着的程序比这个程序新时（Core 自己更新过）不换回旧的。

#[cfg(target_os = "macos")]
mod launchd;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod place;
#[cfg(target_os = "linux")]
mod systemd;
#[cfg(any(target_os = "macos", windows, test))]
mod tail;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use i3t_agent::Version;
use i3t_agent::vnet::exit_lock;
use i3t_cli::texts::texts;
use i3t_cli::{Target, commands, describe};
use i3t_lang::table::Fields;
use i3t_model::local::{CoreState, Settings, method};
#[cfg(target_os = "macos")]
use launchd as platform;
#[cfg(target_os = "linux")]
use systemd as platform;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use unsupported as platform;
#[cfg(windows)]
use windows as platform;
#[cfg(windows)]
pub use windows::{Stop, dispatch, probe};

/// 系统服务装着没有、在不在运行。谁都问得了，不用提权；问不到时是 [`i3t_cli::Service::Unknown`]。
#[cfg(not(windows))]
pub fn probe() -> i3t_cli::Service {
    platform::report().service
}

/// 没有 `i3t service` 的系统：用自己的服务管理器运行 `i3t run`。
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported {
    use std::process::ExitCode;

    use anyhow::bail;
    use i3t_cli::texts::texts;

    use super::{Install, Report, Running, Seed};

    pub(super) const DESCRIPTION: &str = "-";

    pub(super) fn is_admin() -> bool {
        true
    }

    pub(super) fn install(_seed: &Seed, _options: &Install, _running: &Running) -> anyhow::Result<()> {
        bail!(texts().service.unsupported)
    }

    pub(super) fn after_install(_options: &Install) {}

    pub(super) fn uninstall() -> anyhow::Result<()> {
        bail!(texts().service.unsupported)
    }

    pub(super) fn remove_programs() -> anyhow::Result<()> {
        Ok(())
    }

    pub(super) fn purge() -> anyhow::Result<()> {
        Ok(())
    }

    pub(super) fn start() -> anyhow::Result<()> {
        bail!(texts().service.unsupported)
    }

    pub(super) fn stop() -> anyhow::Result<()> {
        bail!(texts().service.unsupported)
    }

    pub(super) fn logs(_follow: bool, _lines: usize) -> anyhow::Result<ExitCode> {
        bail!(texts().service.unsupported)
    }

    pub(super) fn report() -> Report {
        Report { service: i3t_cli::Service::Unknown, pid: None, since: None, last_exit: None, restarts: None, definition: None }
    }
}

/// `i3t service install` 要做的。
pub struct Install {
    /// 以 operator、reader 身份允许的账户。
    pub operators: Vec<String>,
    pub readers: Vec<String>,
    /// 不要虚拟网卡。
    pub no_vnet: bool,
    /// Linux：不装 systemd-resolved 的 polkit 规则。
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "只有 Linux 上有 polkit 规则"))]
    pub no_polkit: bool,
    /// 装好之后加入网络。
    pub join: Option<Join>,
}

/// 用注册令牌加入网络。
pub struct Join {
    pub token: String,
    pub can_relay: bool,
    pub can_exit: bool,
}

/// 要装上的这个程序：在哪里、什么版本、内容。内容一开始就读出来：装的过程中它自己的文件可能被换掉
/// （`sudo i3t service install` 执行的就是 root 所有的那一份）。
pub(crate) struct Seed {
    path: PathBuf,
    version: Version,
    bytes: Vec<u8>,
}

impl Seed {
    fn detect() -> anyhow::Result<Self> {
        let path = std::env::current_exe()?;
        let bytes = std::fs::read(&path).with_context(|| path.display().to_string())?;
        let version = crate::VERSION.parse().context(texts().ui.bad_version)?;
        Ok(Self { path, version, bytes })
    }

    /// `path` 就是这个程序自己。
    fn is(&self, path: &Path) -> bool {
        matches!((self.path.canonicalize(), path.canonicalize()), (Ok(a), Ok(b)) if a == b)
    }

    /// 要不要用这个程序换掉 `path` 上装着的、版本是 `installed` 的那一份：就是它自己时不用；装着的更新时不换，说一声。
    fn replaces(&self, path: &Path, installed: Option<&Version>) -> bool {
        if self.is(path) {
            return false;
        }
        match installed {
            Some(installed) if *installed > self.version => {
                say(&(texts().service.kept_newer)(&path.display().to_string(), &installed.to_string(), &self.version.to_string()));
                false
            }
            _ => true,
        }
    }
}

/// 在跑的 Core 说的：它的版本、虚拟网卡开着没有。问不到的项是 `None`。
#[derive(Debug, Default)]
pub(crate) struct Running {
    version: Option<Version>,
    /// Linux 上服务的定义跟着它：关着虚拟网卡时服务不拿能力。
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "只有 Linux 的服务定义里有能力"))]
    network: Option<bool>,
}

/// 服务管理器说的服务的样子。
#[derive(Debug)]
pub(crate) struct Report {
    pub(crate) service: i3t_cli::Service,
    pub(crate) pid: Option<u32>,
    pub(crate) since: Option<String>,
    pub(crate) last_exit: Option<Exit>,
    pub(crate) restarts: Option<u32>,
    /// 服务的定义：单元文件、plist，或者登记的命令行。
    pub(crate) definition: Option<String>,
}

/// 进程上一次是怎么结束的。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Exit {
    Code(i64),
    #[cfg_attr(windows, allow(dead_code, reason = "SCM 只报退出码"))]
    Signal(String),
}

/// 安装的一步。
fn say(line: &str) {
    println!("==> {line}");
}

/// 要 root 或管理员。
pub(crate) fn require_admin() -> anyhow::Result<()> {
    if platform::is_admin() { Ok(()) } else { bail!(texts().service.needs_admin) }
}

/// 系统服务的状态目录。
fn state_dir() -> anyhow::Result<PathBuf> {
    i3t_agent::local::system_state_dir().context(texts().ui.no_state_dir)
}

/// 系统服务的 Core。
fn target() -> anyhow::Result<Target> {
    Ok(Target::new(&state_dir()?, crate::VERSION, crate::service_probe))
}

/// `i3t service install`。
///
/// # Errors
///
/// 不是 root 或管理员，这个系统上没有能用的服务管理器，机器上的哪一步做不成，或者 Core 拒绝了后面的请求。
pub(crate) fn install(options: &Install) -> anyhow::Result<ExitCode> {
    require_admin()?;
    allowed_while_locked(&state_dir()?, options)?;
    let target = target()?;
    let runtime = crate::current_thread()?;
    let seed = Seed::detect()?;
    // 已经在跑的 Core：自己更新过的不换回旧的；服务的定义跟着它的设置走（虚拟网卡开着没有）。
    let running = runtime.block_on(running(&target)).unwrap_or_default();
    // 要关掉虚拟网卡、在跑的 Core 却开着：先请它关掉，关不掉就不装。Linux 上服务接着换成不拿能力的定义：Core 拒绝关
    // （公司模式锁着，上面的检查之后才锁上的）时还换，锁就再也解不开了；不先关的话节点也会带着"开虚拟网卡"的设置、
    // 没有能力地起来一次，报一次错。刚启动的 Core 先等它定下来，不然会以"正在启动"拒绝。
    if options.no_vnet && running.network == Some(true) {
        // 退出码只说节点重启之后回没回到运行，设置已经写进去了：装好之后的那一步会再说节点的情况。
        let _relaunched: ExitCode = runtime.block_on(async {
            wait_for_core(&target).await?;
            commands::set(&target, "network", "off").await
        })?;
    }
    platform::install(&seed, options, &running)?;
    runtime.block_on(configure(&target, options))
}

/// 等 Core 回应，然后经本机 RPC 做节点上的事。
async fn configure(target: &Target, options: &Install) -> anyhow::Result<ExitCode> {
    let t = &texts().service;
    let state = wait_for_core(target).await?;
    // 每一步自己说了结果。出错的是 `Err`；节点没能回到运行这类（`i3t set` 退出码不是 0 的情况）记下来，从退出码上说出来。
    let mut code = ExitCode::SUCCESS;
    for account in &options.operators {
        code = worse(code, commands::local_allow(target, account, true).await?);
    }
    for account in &options.readers {
        code = worse(code, commands::local_allow(target, account, false).await?);
    }
    // 已经关着的不再关一次（每改一次设置节点重启一次）；问不到时照样关。
    if options.no_vnet && commands::settings(target).await.map_or(true, |settings| settings.network) {
        code = worse(code, commands::set(target, "network", "off").await?);
    }
    if let Some(join) = &options.join {
        say(t.joining);
        // 用新的令牌加入，和以前的安装脚本一样：加入过的先离开。密钥留着。
        if !matches!(state, CoreState::Unjoined) {
            say(t.leaving_first);
            code = worse(code, commands::leave(target).await?);
        }
        code = worse(code, commands::join(target, &join.token, join.can_exit, join.can_relay).await?);
        platform::after_install(options);
        return Ok(code);
    }
    let mut session = target.open().await?;
    let state: CoreState = session.call(method::STATE, (), Duration::from_secs(10)).await?;
    match state {
        CoreState::Unjoined => println!("{}", t.ready_unjoined),
        CoreState::Running | CoreState::Starting | CoreState::Restarting { .. } => println!("{}", t.ready_running),
        other => {
            println!("{}", t.ready_not_running);
            println!("{}", describe(&other));
        }
    }
    platform::after_install(options);
    Ok(code)
}

/// 两个退出码里不是 0 的那个，先出现的优先。
fn worse(so_far: ExitCode, next: ExitCode) -> ExitCode {
    if so_far == ExitCode::SUCCESS { next } else { so_far }
}

/// Core 起来之后最多等它这么久。
const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// 等 Core 回应、定下来（不在起来、重启、加入、停止的路上），返回它在哪个阶段：刚启动的 Core 先报 `starting`，这时
/// 关虚拟网卡、离开网络都会被拒绝。等到时限还在路上的，返回那时的阶段，后面的请求自己会说清楚；停止中的是要退出的
/// 旧进程，不算回应了。
async fn wait_for_core(target: &Target) -> anyhow::Result<CoreState> {
    let on_the_way = |state: &CoreState| matches!(state, CoreState::Starting | CoreState::Restarting { .. } | CoreState::Joining);
    let deadline = Instant::now() + ANSWER_WAIT;
    let mut last = None;
    loop {
        if let Ok(Some(mut session)) = target.connect().await {
            let mut state = session.welcome().state.clone();
            loop {
                if matches!(state, CoreState::Stopping) {
                    break;
                }
                if !on_the_way(&state) || Instant::now() >= deadline {
                    return Ok(state);
                }
                last = Some(state);
                tokio::time::sleep(Duration::from_millis(200)).await;
                match session.try_call::<CoreState>(method::STATE, (), Duration::from_secs(5)).await {
                    Ok(next) => state = next,
                    // 连接断了（进程换了）：重新连。
                    Err(_) => break,
                }
            }
        }
        if Instant::now() >= deadline {
            return last.ok_or_else(|| anyhow::anyhow!((texts().service.no_answer)(ANSWER_WAIT.as_secs(), i3t_cli::SERVICE_LOGS)));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// 问在跑的 Core：版本，虚拟网卡开着没有。没有在跑的、问不了的（老版本）是 `None`。
async fn running(target: &Target) -> Option<Running> {
    let mut session = target.connect().await.ok().flatten()?;
    let version = session.welcome().version.parse().ok();
    let network = session.try_call::<Settings>(method::SETTINGS, (), Duration::from_secs(5)).await.ok().map(|settings| settings.network);
    Some(Running { version, network })
}

/// 公司出口的保护（或者没清理完的保护）还在时，`--no-vnet` 和 `--join-token-file` 都不装，在改任何东西之前拒绝。
/// 前者让服务丢掉解锁要用的权限（[`NetworkOff`]），后者先离开原来的网络、再加入时又被拒绝（[`Leave`]、[`Join`]）。
/// Core 那边也拒绝这几件事，这里先查，是为了一样都不改。
///
/// [`NetworkOff`]: i3t_agent::vnet::Locked::NetworkOff
/// [`Leave`]: i3t_agent::vnet::Locked::Leave
/// [`Join`]: i3t_agent::vnet::Locked::Join
fn allowed_while_locked(state: &Path, options: &Install) -> anyhow::Result<()> {
    if exit_lock(state).is_none() {
        return Ok(());
    }
    let refused = [(options.no_vnet, "--no-vnet"), (options.join.is_some(), "--join-token-file")];
    if let Some((_, option)) = refused.into_iter().find(|(asked, _)| *asked) {
        bail!((texts().service.exit_locked_install)(option));
    }
    Ok(())
}

/// 公司出口的保护（或者没清理完的保护）还在时不能卸载（[`Uninstall`]）：解锁要靠服务执行 `i3t set exit-node off`，
/// 状态目录里有它的记录。
///
/// [`Uninstall`]: i3t_agent::vnet::Locked::Uninstall
fn ensure_unlocked(state: &Path) -> anyhow::Result<()> {
    if exit_lock(state).is_some() {
        bail!(texts().service.exit_locked);
    }
    Ok(())
}

/// 服务停下之后再确认一次保护已经解除：Core 停了，就没有谁能在这期间启用公司出口。平台的卸载先只停服务、不取消开机自启，
/// 这里通过了才取消。没解除时把停下的服务启动回去，用户解锁还要用它；开机自启没动过，重启之后照样先恢复阻断。
fn unlocked_once_stopped(state: &Path, was_running: bool, start: impl FnOnce() -> anyhow::Result<()>) -> anyhow::Result<()> {
    let Err(refused) = ensure_unlocked(state) else { return Ok(()) };
    if was_running {
        start().context(texts().service.exit_locked)?;
    }
    Err(refused)
}

/// `i3t service uninstall`。
///
/// # Errors
///
/// 不是 root 或管理员，或者服务管理器拒绝。
pub(crate) fn uninstall(purge: bool) -> anyhow::Result<ExitCode> {
    require_admin()?;
    let state = state_dir()?;
    // 先检查，免得停掉用户解锁要用的服务。平台的卸载停下服务之后还要再查一次（见 `unlocked_once_stopped`）。
    ensure_unlocked(&state)?;
    platform::uninstall()?;
    // 停下的 Core 自己收拾了网卡和防火墙规则；被杀掉的留下的，在这里兜底。
    if let Err(error) = crate::network::cleanup() {
        eprintln!("i3t: {}", i3t_lang::current().chain(error.chain()));
    }
    crate::network::forget_names();
    platform::remove_programs()?;
    let shown = state.display().to_string();
    if purge {
        // Windows：和 Core 打开它时一样查一遍（不是重解析点、属主可信、别人不能写），不是的不删，和 install.ps1 一样。
        #[cfg(windows)]
        if std::fs::symlink_metadata(&state).is_ok() {
            i3t_agent::state::StateDir::open(&state)?;
        }
        remove_tree(&state)?;
        platform::purge()?;
        println!("{}", (texts().service.purged)(&shown));
    } else {
        println!("{}", (texts().service.removed)(&shown));
    }
    Ok(ExitCode::SUCCESS)
}

/// 删掉一个目录和里面的一切，不跟随里面的链接。本来就没有不算错。
fn remove_tree(path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
    .with_context(|| path.display().to_string())
}

/// `i3t service start`。
///
/// # Errors
///
/// 服务没有安装，或者服务管理器拒绝。
pub(crate) fn start() -> anyhow::Result<ExitCode> {
    let t = &texts().service;
    match platform::report().service {
        i3t_cli::Service::NotInstalled => bail!((t.not_installed)(i3t_cli::INSTALL_SERVICE)),
        i3t_cli::Service::Running => println!("{}", t.already_running),
        _ => {
            require_admin()?;
            platform::start()?;
            println!("{}", t.started);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `i3t service stop`。
///
/// # Errors
///
/// 服务没有安装，或者服务管理器拒绝。
pub(crate) fn stop() -> anyhow::Result<ExitCode> {
    let t = &texts().service;
    match platform::report().service {
        i3t_cli::Service::NotInstalled => bail!((t.not_installed)(i3t_cli::INSTALL_SERVICE)),
        i3t_cli::Service::Stopped => println!("{}", t.already_stopped),
        _ => {
            require_admin()?;
            platform::stop()?;
            println!("{}", t.stopped);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `i3t service status`：问服务管理器，不经本机 RPC，不要特权。在运行时退出码是 0，别的是 3（同 `i3t status`）。
pub(crate) fn status() -> ExitCode {
    let t = &texts().service;
    let report = platform::report();
    let mut fields = Fields::new(2);
    fields.add(t.field_service, platform::DESCRIPTION);
    let state = match report.service {
        i3t_cli::Service::Running => t.running,
        i3t_cli::Service::Stopped => t.stopped_state,
        i3t_cli::Service::NotInstalled => t.not_installed_state,
        i3t_cli::Service::Unknown => t.unknown_state,
    };
    fields.add(t.field_state, state);
    if let Some(pid) = report.pid {
        fields.add(t.field_pid, pid.to_string());
    }
    if let Some(since) = report.since {
        fields.add(t.field_since, since);
    }
    if let Some(restarts) = report.restarts.filter(|&restarts| restarts > 0) {
        fields.add(t.field_restarts, restarts.to_string());
    }
    if let Some(exit) = &report.last_exit {
        fields.add(
            t.field_last_exit,
            match exit {
                Exit::Code(code) => (t.exit_code)(*code),
                Exit::Signal(signal) => (t.killed_by)(signal),
            },
        );
    }
    if let Some(definition) = report.definition {
        fields.add(t.field_definition, definition);
    }
    fields.print();
    if report.service == i3t_cli::Service::NotInstalled {
        println!("{}", (t.not_installed)(i3t_cli::INSTALL_SERVICE));
    }
    if report.service == i3t_cli::Service::Running { ExitCode::SUCCESS } else { ExitCode::from(commands::NOT_RUNNING) }
}

/// `i3t service logs`。
///
/// # Errors
///
/// 读不了日志（不是 root 或管理员），或者看日志的命令失败。
pub(crate) fn logs(follow: bool, lines: usize) -> anyhow::Result<ExitCode> {
    platform::logs(follow, lines)
}

/// 执行服务管理器的一条命令，等它结束；失败时带上它说的。
#[cfg(unix)]
fn manage(program: &str, args: &[&str]) -> anyhow::Result<()> {
    let command = format!("{program} {}", args.join(" "));
    let output =
        Command::new(program).args(args).stdin(Stdio::null()).output().with_context(|| (texts().service.manager_failed)(&command, "-"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let said = if said.is_empty() { output.status.to_string() } else { said };
        bail!((texts().service.manager_failed)(&command, &said));
    }
    Ok(())
}

/// 执行一条命令看它成不成，什么也不输出。
#[cfg(unix)]
fn succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// 装着的一份程序是什么版本：执行它的 `--version`。最多等几秒，问不出来是 `None`。
///
/// 只对别的账户改不了的程序（root、管理员的）直接这么做；Linux 上服务账户可写的那一份，调用方以服务账户执行它。
fn version_of(mut command: Command) -> Option<Version> {
    const WAIT: Duration = Duration::from_secs(5);
    let mut child = command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // 在另一个线程里读：它要是把输出一直开着，这里不跟着一直等。
    let (sent, said) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _unreadable = (&mut stdout).take(4096).read_to_string(&mut text);
        let _gone = sent.send(text);
    });
    let deadline = Instant::now() + WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _already_gone = child.kill();
                let _reaped = child.wait();
                return None;
            }
        }
    }
    parse_version(&said.recv_timeout(WAIT).ok()?)
}

/// `i3t --version` 输出的版本号：`i3t 0.1.34`。
fn parse_version(said: &str) -> Option<Version> {
    let mut words = said.split_whitespace();
    (words.next()? == "i3t").then_some(())?;
    words.next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 停下之后才发现还锁着：本来在运行的服务启动回去，本来停着的不动。
    #[test]
    fn a_refused_uninstall_starts_again_the_service_it_stopped() {
        let root = tempfile::tempdir().unwrap();
        let mut started = 0;
        unlocked_once_stopped(root.path(), true, || {
            started += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(started, 0, "没有保护：照常卸载");
        std::fs::write(root.path().join("internet.active"), "client").unwrap();
        for running in [true, false] {
            let refused = unlocked_once_stopped(root.path(), running, || {
                started += 1;
                Ok(())
            });
            assert!(refused.unwrap_err().to_string().contains("exit-node off"));
        }
        assert_eq!(started, 1);
        let failed = unlocked_once_stopped(root.path(), true, || anyhow::bail!("start failed"));
        assert!(format!("{:#}", failed.unwrap_err()).contains("start failed"), "启动回去失败也要告诉用户");
    }

    #[test]
    fn uninstall_preserves_the_only_way_to_release_client_protection() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("internet.active");
        ensure_unlocked(root.path()).unwrap();
        for value in ["client", "releasing", "", "damaged"] {
            std::fs::write(&marker, value).unwrap();
            assert!(ensure_unlocked(root.path()).unwrap_err().to_string().contains("exit-node off"));
        }
        std::fs::write(&marker, "server").unwrap();
        ensure_unlocked(root.path()).unwrap();
    }

    /// 锁着（包括还在清理）时，`--no-vnet` 和 `--join-token-file` 在改任何东西之前就被拒绝，普通的重装照常。
    #[test]
    fn a_locked_machine_is_not_reinstalled_without_the_adapter_or_into_another_network() {
        let root = tempfile::tempdir().unwrap();
        let install = |no_vnet: bool, join: bool| Install {
            operators: Vec::new(),
            readers: Vec::new(),
            no_vnet,
            no_polkit: false,
            join: join.then(|| Join { token: "token".to_owned(), can_relay: false, can_exit: false }),
        };
        for (no_vnet, join) in [(false, false), (true, false), (false, true), (true, true)] {
            allowed_while_locked(root.path(), &install(no_vnet, join)).unwrap();
        }
        for value in ["client", "releasing", "damaged"] {
            std::fs::write(root.path().join("internet.active"), value).unwrap();
            allowed_while_locked(root.path(), &install(false, false)).unwrap();
            for (no_vnet, join, option) in [(true, false, "--no-vnet"), (false, true, "--join-token-file"), (true, true, "--no-vnet")] {
                let refused = allowed_while_locked(root.path(), &install(no_vnet, join)).unwrap_err().to_string();
                assert!(refused.contains(option) && refused.contains("exit-node off"), "{refused}");
            }
        }
    }

    #[test]
    fn the_version_is_read_off_what_version_prints() {
        assert_eq!(parse_version("i3t 0.1.34\n"), Some(Version::new(0, 1, 34)));
        assert_eq!(parse_version("i3t 0.2.0-rc.1"), "0.2.0-rc.1".parse().ok());
        assert_eq!(parse_version("bash 5.2"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn a_newer_program_that_is_installed_is_not_replaced() {
        let seed = Seed { path: PathBuf::from("/nonexistent/seed"), version: Version::new(0, 1, 40), bytes: Vec::new() };
        let installed = Path::new("/nonexistent/installed");
        assert!(seed.replaces(installed, None), "不知道装着的是什么版本：换");
        assert!(seed.replaces(installed, Some(&Version::new(0, 1, 39))));
        assert!(seed.replaces(installed, Some(&Version::new(0, 1, 40))), "同一个版本：修复");
        assert!(!seed.replaces(installed, Some(&Version::new(0, 1, 41))), "Core 自己更新过");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_hangs_on_version_is_given_up_on() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30", "sh"]);
        let started = Instant::now();
        assert_eq!(version_of(command), None);
        assert!(started.elapsed() < Duration::from_secs(20));
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo i3t 0.1.2", "sh"]);
        assert_eq!(version_of(command), Some(Version::new(0, 1, 2)));
    }
}
