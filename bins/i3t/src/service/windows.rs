//! Windows 上的系统服务：装、卸、启停，以及和服务控制管理器（SCM）之间的往来。
//!
//! `i3t service install` 把程序（连同旁边的 `wintun.dll`）放进 `%ProgramFiles%\ice3tier`，登记成开机自动启动的服务
//! `i3t`，服务的命令行是 `i3t.exe run --service`，以 LocalSystem 运行。状态目录 `%ProgramData%\i3t` 只有 SYSTEM
//! 和 Administrators 进得去，日志是里面的 `i3t.log`。服务停下时退出码不是 0，SCM 过 [`RESTART_DELAY`] 把它重新
//! 拉起来，和 Linux 上 systemd 的 `Restart=always` 是一回事：节点自己更新之后"请重启我"的退出也走这条路。
//!
//! 命令行和 Core 是同一个文件；把安装目录加进 PATH、卸载之后删掉安装目录由安装的那一层做（`deploy/install.ps1`、
//! 桌面程序的安装包）：正在执行的程序删不掉自己。

use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, ExitCode};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use i3t_agent::state::StateDir;
use i3t_cli::texts::texts;

use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

/// 服务的名字：`Start-Service i3t`、`sc query i3t` 用的就是它。
pub const NAME: &str = "i3t";
/// `i3t service status` 里说的服务。
pub(super) const DESCRIPTION: &str = "i3t (Windows service)";
const DISPLAY_NAME: &str = "ice3tier node";
const ABOUT: &str = "Keeps this machine connected to its ice3tier network.";

/// 服务失败之后过多久重新启动。和 systemd 单元里的 `RestartSec` 一样。
const RESTART_DELAY: Duration = Duration::from_secs(2);
/// 这么久没有再失败，SCM 记的失败次数清零。
const FAILURE_RESET: Duration = Duration::from_secs(24 * 60 * 60);
/// 停止服务时最多等多久。
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// 系统的错误码：没有这个服务、服务没有在运行、服务此刻不接受控制（正在启动或者停止）。
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const ERROR_SERVICE_NOT_ACTIVE: i32 = 1062;
const ERROR_SERVICE_CANNOT_ACCEPT_CTRL: i32 = 1061;

/// SCM 要服务停下（或者系统要关机）时完成。
pub type Stop = Pin<Box<dyn Future<Output = ()>>>;

/// 服务要做的事：运行到 [`Stop`] 完成为止，返回服务的退出码。0 是正常停止，别的 SCM 会重新启动服务。
type Job = Box<dyn FnOnce(Stop) -> u32 + Send>;

/// 供 [`dispatch`] 传递给 [`service_main`] 的任务闭包。SCM 在独立线程中调用服务入口且不支持传参，因此通过全局变量中转。
static JOB: Mutex<Option<Job>> = Mutex::new(None);

/// 在 SCM 下面运行 `job`，等到服务停止才返回。
///
/// # Errors
///
/// 这个进程不是 SCM 启动的（在终端里执行了 `i3t run --service`）。
pub fn dispatch(job: impl FnOnce(Stop) -> u32 + Send + 'static) -> windows_service::Result<()> {
    *JOB.lock().expect("service job mutex poisoned") = Some(Box::new(job));
    service_dispatcher::start(NAME, ffi_service_main)
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    let Some(job) = JOB.lock().expect("service job mutex poisoned").take() else { return };
    let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            // 收的一头没了，说明节点已经在收尾。
            let _already_stopping = stop_tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    // 注册控制处理器失败则无法向 SCM 上报状态，SCM 未收到"运行中"状态将判定启动失败。此时日志尚未初始化。
    let Ok(status) = service_control_handler::register(NAME, handler) else { return };
    tell(status, ServiceState::Running, 0);
    let stop = Box::pin(async move {
        // 发的一头在上面的处理函数里，服务登记着就一直在；它要是没了，就不会再有通知，一直等。
        if stop_rx.recv().await.is_none() {
            std::future::pending::<()>().await;
        }
        tell(status, ServiceState::StopPending, 0);
    });
    let exit_code = job(stop);
    tell(status, ServiceState::Stopped, exit_code);
}

/// 把服务现在的状态报给 SCM。运行中才接受停止和关机的通知；正在停止时告诉它最多等多久。
fn tell(status: ServiceStatusHandle, state: ServiceState, exit_code: u32) {
    let stopping = state == ServiceState::StopPending;
    let reported = status.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(exit_code),
        checkpoint: u32::from(stopping),
        wait_hint: if stopping { STOP_TIMEOUT } else { Duration::ZERO },
        process_id: None,
    });
    if let Err(error) = reported {
        tracing::warn!(%error, ?state, "向系统上报服务状态失败");
    }
}

fn manager(access: ServiceManagerAccess) -> windows_service::Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | access)
}

/// `error` 是不是系统的这个错误码。
fn is_os_error(error: &windows_service::Error, code: i32) -> bool {
    matches!(error, windows_service::Error::Winapi(io) if io.raw_os_error() == Some(code))
}

/// 打开登记着的服务；没有登记是 `None`。
fn open(access: ServiceAccess) -> windows_service::Result<Option<Service>> {
    match manager(ServiceManagerAccess::empty())?.open_service(NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(error) if is_os_error(&error, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
        Err(error) => Err(error),
    }
}

/// 服务现在怎么样：没有登记、停着，还是在运行。谁都问得了，不用提权。问不到时说不清。
pub fn probe() -> i3t_cli::Service {
    match open(ServiceAccess::QUERY_STATUS) {
        Ok(None) => i3t_cli::Service::NotInstalled,
        Ok(Some(service)) => match service.query_status().map(|status| status.current_state) {
            Ok(ServiceState::Stopped) => i3t_cli::Service::Stopped,
            // 正在停止的还没停：`i3t service stop` 要等它停了，不能说"已经停着"。
            Ok(_) => i3t_cli::Service::Running,
            Err(_) => i3t_cli::Service::Unknown,
        },
        Err(_) => i3t_cli::Service::Unknown,
    }
}

/// 把 `program` 登记成开机自动启动的服务；已经登记过就改成现在的样子。不启动它。
///
/// # Errors
///
/// 没有管理员权限，或者 SCM 拒绝。
fn register(program: &Path) -> windows_service::Result<()> {
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: DISPLAY_NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: program.to_owned(),
        launch_arguments: vec!["run".into(), "--service".into()],
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    };
    // 设置"失败之后重新启动"要有启动服务的权限。
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START;
    let service = match open(access)? {
        Some(service) => {
            service.change_config(&info)?;
            service
        }
        None => manager(ServiceManagerAccess::CREATE_SERVICE)?.create_service(&info, access)?,
    };
    // 失败的次数超过这里列的动作数时，SCM 一直重复最后一个，所以一个就够。
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(FAILURE_RESET),
        reboot_msg: None,
        command: None,
        actions: Some(vec![ServiceAction { action_type: ServiceActionType::Restart, delay: RESTART_DELAY }]),
    })?;
    // 服务自己报"已停止"但退出码不是 0，也算失败：节点更新之后就是这样请 SCM 重启它的。
    service.set_failure_actions_on_non_crash_failures(true)?;
    service.set_description(ABOUT)
}

/// 停下并注销服务。没有登记过不算错。
///
/// # Errors
///
/// 没有管理员权限，SCM 拒绝，或者服务停不下来。
fn unregister() -> anyhow::Result<()> {
    let needs_admin = texts().service.needs_admin;
    let Some(service) = open(ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE).context(needs_admin)? else {
        return Ok(());
    };
    let running = service.query_status().context(needs_admin)?.current_state != ServiceState::Stopped;
    stop_and_wait(&service)?;
    // 服务还登记着、开机自启。停下之后才确认保护已经解除；没解除就启动回去，用户解锁还要用它。
    super::unlocked_once_stopped(&super::state_dir()?, running, start)?;
    service.delete().context(needs_admin)
}

/// 要服务停下，等到它停了为止。本来就停着、正好自己停了都不算错。
///
/// # Errors
///
/// SCM 拒绝，或者 [`STOP_TIMEOUT`] 之内没有停下。
fn stop_and_wait(service: &Service) -> anyhow::Result<()> {
    let needs_admin = texts().service.needs_admin;
    if service.query_status().context(needs_admin)?.current_state != ServiceState::Stopped {
        match service.stop() {
            Ok(_) => {}
            Err(error) if is_os_error(&error, ERROR_SERVICE_NOT_ACTIVE) || is_os_error(&error, ERROR_SERVICE_CANNOT_ACCEPT_CTRL) => {}
            Err(error) => return Err(error).context(needs_admin),
        }
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    while service.query_status().context(needs_admin)?.current_state != ServiceState::Stopped {
        if Instant::now() >= deadline {
            anyhow::bail!((texts().service.stop_timeout)(STOP_TIMEOUT.as_secs(), i3t_cli::SERVICE_LOGS));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// 程序装在哪里：`%ProgramFiles%\ice3tier`。32 位的进程看到的 ProgramFiles 是 "Program Files (x86)"，先看 ProgramW6432。
fn program_dir() -> PathBuf {
    let base = ["ProgramW6432", "ProgramFiles"]
        .into_iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
    base.join("ice3tier")
}

/// 程序旁边一起装的文件：虚拟网卡的驱动和它的许可。
const BESIDE: [&str; 2] = ["wintun.dll", "wintun-LICENSE.txt"];
const PROGRAM: &str = "i3t.exe";

/// 以管理员身份运行：能在 SCM 里登记服务的，就是提权的管理员。
pub(super) fn is_admin() -> bool {
    manager(ServiceManagerAccess::CREATE_SERVICE).is_ok()
}

/// 放好程序、登记并启动服务。程序换过时先停下服务（运行着的程序文件换不掉），换好再启动。
pub(super) fn install(seed: &super::Seed, _options: &super::Install, running: &super::Running) -> anyhow::Result<()> {
    let t = &texts().service;
    // 状态目录：只有 SYSTEM 和 Administrators 进得去。Core 自己建时也这样设，这里先建好，日志才有地方写。
    StateDir::open(super::state_dir()?)?;
    let dir = program_dir();
    let program = dir.join(PROGRAM);
    // 安装目录只有管理员写得了，执行它问版本没有危险。
    let installed = running.version.clone().or_else(|| program.is_file().then(|| super::version_of(Command::new(&program))).flatten());
    let mut files: Vec<(&str, Vec<u8>)> = Vec::new();
    let replacing = seed.replaces(&program, installed.as_ref());
    if replacing && std::fs::read(&program).ok().as_deref() != Some(seed.bytes.as_slice()) {
        files.push((PROGRAM, seed.bytes.clone()));
    }
    let seed_dir = seed.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let same_dir = matches!((seed_dir.canonicalize(), dir.canonicalize()), (Ok(a), Ok(b)) if a == b);
    for name in BESIDE.into_iter().filter(|_| !same_dir) {
        // 装着的程序比这个新、没有换它时，它旁边的文件也不换回旧的（也就不用为它重启服务）；缺了的照样补上。
        let wanted = replacing || !dir.join(name).is_file();
        if wanted
            && let Ok(bytes) = std::fs::read(seed_dir.join(name))
            && std::fs::read(dir.join(name)).ok() != Some(bytes.clone())
        {
            files.push((name, bytes));
        }
    }
    if !dir.join(BESIDE[0]).is_file() && !files.iter().any(|(name, _)| *name == BESIDE[0]) {
        eprintln!("{}", (t.no_wintun)(&seed_dir.display().to_string()));
    }
    let service = open(ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::START)?;
    let was_running =
        service.as_ref().is_some_and(|service| service.query_status().is_ok_and(|status| status.current_state != ServiceState::Stopped));
    if !files.is_empty()
        && let Some(service) = &service
        && was_running
    {
        super::say(t.restarting);
        stop_and_wait(service)?;
    }
    std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
    for (name, bytes) in &files {
        let path = dir.join(name);
        place(&path, bytes).with_context(|| path.display().to_string())?;
        super::say(&(t.placing)(&path.display().to_string()));
    }
    register(&program).context(t.needs_admin)?;
    let service = open(ServiceAccess::QUERY_STATUS | ServiceAccess::START)?.context(t.needs_admin)?;
    if service.query_status()?.current_state == ServiceState::Stopped {
        // 换程序时停下的，上面已经说了"重启"。
        if !was_running {
            super::say(t.starting);
        }
        service.start(&[] as &[&OsStr])?;
    }
    Ok(())
}

/// 先写旁边的临时文件，再换上。刚停下的进程可能还要一会儿才放开文件，换不上时等一等再试。
fn place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("install.tmp");
    std::fs::write(&temporary, bytes)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::rename(&temporary, path) {
            Ok(()) => return Ok(()),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(500)),
            Err(error) => {
                let _left = std::fs::remove_file(&temporary);
                return Err(error);
            }
        }
    }
}

pub(super) fn after_install(_options: &super::Install) {}

/// 停下、注销服务。
pub(super) fn uninstall() -> anyhow::Result<()> {
    super::say(texts().service.stopping);
    unregister()
}

/// 程序：这个程序自己在安装目录里时删不掉，留给安装的那一层（`install.ps1`、安装包）。
pub(super) fn remove_programs() -> anyhow::Result<()> {
    let dir = program_dir();
    let inside = std::env::current_exe().ok().and_then(|exe| exe.canonicalize().ok()).zip(dir.canonicalize().ok());
    if inside.is_some_and(|(exe, dir)| exe.starts_with(dir)) {
        return Ok(());
    }
    super::remove_tree(&dir)
}

pub(super) fn purge() -> anyhow::Result<()> {
    Ok(())
}

pub(super) fn start() -> anyhow::Result<()> {
    let service = open(ServiceAccess::START)?.context(texts().service.needs_admin)?;
    service.start(&[] as &[&OsStr]).context(texts().service.needs_admin)
}

pub(super) fn stop() -> anyhow::Result<()> {
    let service = open(ServiceAccess::QUERY_STATUS | ServiceAccess::STOP)?.context(texts().service.needs_admin)?;
    stop_and_wait(&service)
}

/// 服务的日志：状态目录里的 `i3t.log`，只有管理员读得了。
pub(super) fn logs(follow: bool, lines: usize) -> anyhow::Result<ExitCode> {
    let path = super::state_dir()?.join(crate::SERVICE_LOG);
    // 不在、读不了（普通用户进不了状态目录）分开说；读得了之后的错照实说。
    match std::fs::metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => anyhow::bail!((texts().service.no_log)(&path.display().to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(error).with_context(|| path.display().to_string()).context(texts().service.needs_admin);
        }
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    }
    super::tail::tail(&path, lines, follow, &mut std::io::stdout().lock()).with_context(|| path.display().to_string())?;
    Ok(ExitCode::SUCCESS)
}

/// 问 SCM 服务怎么样。谁都问得了。
pub(super) fn report() -> super::Report {
    let mut report = super::Report { service: probe(), pid: None, since: None, last_exit: None, restarts: None, definition: None };
    let Ok(Some(service)) = open(ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG) else { return report };
    if let Ok(status) = service.query_status() {
        report.pid = status.process_id;
        if status.current_state == ServiceState::Stopped {
            report.last_exit = match status.exit_code {
                ServiceExitCode::Win32(0) => None,
                ServiceExitCode::Win32(code) | ServiceExitCode::ServiceSpecific(code) => Some(super::Exit::Code(i64::from(code))),
            };
        }
    }
    if let Ok(config) = service.query_config() {
        // 登记的命令行：程序和参数（`run --service`）。
        report.definition = Some(config.executable_path.display().to_string());
    }
    report
}
