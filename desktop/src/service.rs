//! 系统服务：问服务管理器 ice3tier 的服务装没装、在不在运行；提权执行随桌面程序附带的 `i3t`，安装、启动、卸载服务，
//! 或者把当前账户加进 `[local]`。
//!
//! 桌面程序自己从不提权运行（`docs/design/core-service.md` 第 8 节）：要提权时拉起一个提权的 `i3t`，执行一条命令就退出。
//! 判断服务的规则和 `i3t service status` 一样（`bins/i3t/src/service/`），这里只要分出"没装、停着、在运行"。

use std::io;
use std::path::{Path, PathBuf};

use crate::texts::t;

/// 服务管理器说 ice3tier 的服务怎么样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    NotInstalled,
    Stopped,
    Running,
    /// 问不到：没有服务管理器，或者它说不清。
    Unknown,
}

/// 要提权做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevated {
    /// `i3t service install --operator <当前账户>`：没装时安装，装了时修复，服务停着时也会启动它。
    Install,
    Start,
    /// `i3t local allow <当前账户> --operator`：服务是别的账户装的，这个账户被拒绝了。
    AllowMe,
    Uninstall,
    Recover,
}

impl Elevated {
    fn args(self, account: &str) -> Vec<String> {
        let words: &[&str] = match self {
            Self::Install => &["service", "install", "--operator", account],
            Self::Start => &["service", "start"],
            Self::AllowMe => &["local", "allow", account, "--operator"],
            Self::Uninstall => &["service", "uninstall"],
            Self::Recover => &["network", "recover", "--yes"],
        };
        words.iter().map(|&word| word.to_owned()).collect()
    }

    /// 系统的授权对话框上写的为什么（只有 macOS 写得上去）。
    fn why(self) -> String {
        match self {
            Self::Install => t!("menu-why-install"),
            Self::Start => t!("menu-why-start"),
            Self::AllowMe => t!("menu-why-allow"),
            Self::Uninstall => t!("menu-why-uninstall"),
            Self::Recover => t!("exit-recover-why"),
        }
    }
}

/// 提权执行的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// 用户在授权对话框上取消了：什么也不说。
    Cancelled,
    /// 没做成，说明已经按当前语言写好。
    Failed(String),
}

/// 随桌面程序附带的 `i3t`，和桌面程序在同一个目录里（macOS 上是 App 的 `Contents/MacOS`）。它只当种子：
/// `i3t service install` 把自己复制到 Core 的位置，之后由 Core 自己更新，和这一份无关（第 7.2 节）。
pub fn seed() -> io::Result<PathBuf> {
    let program = if cfg!(windows) { "i3t.exe" } else { "i3t" };
    #[cfg(target_os = "macos")]
    if let Some(path) = crate::update::stable_executable() {
        return Ok(path.with_file_name(program));
    }
    Ok(std::env::current_exe()?.with_file_name(program))
}

/// 安装服务时要和种子放在一起的文件：Windows 上是虚拟网卡的驱动。`i3t service install` 找不到它时只打印一句警告、
/// 照样装上，这句话在提权的窗口里，桌面程序看不到；装好的节点没有虚拟网卡，窗口上却是"已连接"。所以提权之前先看，
/// 装完再看一眼装好的地方（[`installed`]）。
const BESIDE_SEED: &[&str] = if cfg!(windows) { &["wintun.dll"] } else { &[] };

/// 装好的程序在哪里：只有 Windows 上要看（`%ProgramFiles%\ice3tier`，`bins/i3t/src/service/windows.rs` 的 `program_dir`）。
pub(crate) fn installed() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = ["ProgramW6432", "ProgramFiles"]
        .into_iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
    Some(base.join("ice3tier").join("i3t.exe"))
}

/// `names` 里第一个不在种子旁边的文件。
fn missing_beside(seed: &Path, names: &[&str]) -> Option<PathBuf> {
    names.iter().map(|name| seed.with_file_name(name)).find(|path| !path.is_file())
}

/// 问服务管理器。谁都问得了，不用提权；会执行外部命令，别在界面线程上调。
pub fn probe() -> Service {
    platform::probe()
}

/// 提权执行 `action`，等它做完。会弹出系统的授权对话框，别在界面线程上调。
pub fn run(action: Elevated) -> Outcome {
    let executable = if action == Elevated::Recover { recovery_executable() } else { seed() };
    let (seed, args) = match prepare(action, executable) {
        Ok(prepared) => prepared,
        Err(said) => return Outcome::Failed(said),
    };
    let outcome = platform::elevate(&seed, &args, &action.why());
    // 授权的时候驱动被挪走了、安装器没读出来：它照样装好，只在提权的窗口里警告。
    if outcome == Outcome::Done
        && action == Elevated::Install
        && let Some(missing) = installed().and_then(|program| missing_beside(&program, BESIDE_SEED))
    {
        return Outcome::Failed(t!("error-no-driver", path = missing.display().to_string()));
    }
    outcome
}

/// 提权执行的命令没有做成：有退出码时写上退出码，命令说了什么时写上它说的。
#[cfg_attr(not(any(target_os = "macos", target_os = "linux", windows)), allow(dead_code))]
fn elevated_failed(code: Option<i32>, said: &str) -> String {
    match (code, said.is_empty()) {
        (None, true) => t!("error-elevated-failed"),
        (None, false) => t!("error-elevated-failed-said", said = said),
        (Some(code), true) => t!("error-elevated-failed-code", code = code),
        (Some(code), false) => t!("error-elevated-failed-code-said", code = code, said = said),
    }
}

/// 独立恢复只使用系统安装目录里的程序，不允许通过环境、PATH 或 GUI 参数替换管理员命令。
#[cfg(unix)]
fn recovery_executable() -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let executable = PathBuf::from("/usr/local/libexec/i3t/i3t");
    for path in executable.ancestors().take(2) {
        let metadata = path.symlink_metadata()?;
        if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 || metadata.is_symlink() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, path.display().to_string()));
        }
    }
    Ok(executable)
}

#[cfg(windows)]
fn recovery_executable() -> io::Result<PathBuf> {
    use windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles;
    Ok(platform::folder(&FOLDERID_ProgramFiles)?.join(r"ice3tier\i3t.exe"))
}

#[cfg(not(any(unix, windows)))]
fn recovery_executable() -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

fn recovery_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::FOLDERID_ProgramData;
        Ok(platform::folder(&FOLDERID_ProgramData)?.join("i3t"))
    }
    #[cfg(not(windows))]
    {
        i3t_local::system_state_dir().ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

/// 提权之前能看的都先看：种子在不在，安装时驱动在不在，当前是哪个账户。返回种子和要它执行的参数，或者按当前语言写好的
/// 为什么不行。
fn prepare(action: Elevated, seed: io::Result<PathBuf>) -> Result<(PathBuf, Vec<String>), String> {
    let seed = match seed {
        Ok(seed) if seed.is_file() => seed,
        Ok(seed) => return Err(t!("error-no-seed", path = seed.display().to_string())),
        Err(error) => return Err(t!("error-no-seed", path = error.to_string())),
    };
    if action == Elevated::Install
        && let Some(missing) = missing_beside(&seed, BESIDE_SEED)
    {
        return Err(t!("error-no-driver", path = missing.display().to_string()));
    }
    if action == Elevated::Recover {
        // 明确指定系统服务状态目录，避免继承 I3T_STATE_DIR，也不因服务停下转用管理员个人目录。
        if !seed.is_absolute() || seed.is_symlink() {
            return Err(t!("error-no-seed", path = seed.display().to_string()));
        }
        let root = recovery_dir().map_err(|error| elevated_failed(None, &error.to_string()))?;
        let mut args = vec!["--state-dir".into(), root.display().to_string()];
        args.extend(action.args(""));
        return Ok((seed, args));
    }
    let account = account().map_err(|error| t!("error-no-account", error = error.to_string()))?;
    let args = action.args(&account);
    Ok((seed, args))
}

/// 运行桌面程序的账户，写成 `--operator`、`local allow` 认的样子：Unix 上是账户名。
#[cfg(unix)]
fn account() -> io::Result<String> {
    // SAFETY: geteuid 不会失败，不碰内存。
    let uid = unsafe { libc::geteuid() };
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: passwd 是只有整数和指针的 C 结构，全零是合法的值；getpwuid_r 会填它。
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: 传入的缓冲区和长度对得上，在调用期间有效；成功时 `found` 指向 `entry`，`entry` 里的字符串指向 `buffer`。
    let status = unsafe { libc::getpwuid_r(uid, &raw mut entry, buffer.as_mut_ptr(), buffer.len(), &raw mut found) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status));
    }
    if found.is_null() || entry.pw_name.is_null() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("uid {uid}")));
    }
    // SAFETY: pw_name 指向 `buffer` 里以 0 结尾的字符串，`buffer` 还在。
    let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
    name.to_str().map(str::to_owned).map_err(io::Error::other)
}

/// Windows 上是账户的 SID：域账户、微软账户都不会认错。
#[cfg(windows)]
fn account() -> io::Result<String> {
    i3t_local::windows::current_user()
}

/// `launchctl print`、`systemctl show` 里 `名字 = 值`、`名字=值` 那一行的值，取第一次出现的。
#[cfg_attr(not(unix), allow(dead_code))]
fn value<'a>(printed: &'a str, name: &str) -> Option<&'a str> {
    printed.lines().find_map(|line| line.trim().strip_prefix(name)?.trim_start().strip_prefix('=').map(str::trim))
}

/// 把命令写成能贴进终端的样子：带空白或者引号的参数用单引号括起来。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn shell_words(program: &Path, args: &[String]) -> String {
    std::iter::once(program.display().to_string())
        .chain(args.iter().cloned())
        .map(|word| {
            if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@".contains(c)) {
                word
            } else {
                format!("'{}'", word.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;
    use std::process::Command;

    use super::{Outcome, Service, elevated_failed, value};

    const DOMAIN_LABEL: &str = "system/com.github.fuqiuluo.ice3tier";
    const PLIST: &str = "/Library/LaunchDaemons/com.github.fuqiuluo.ice3tier.plist";

    pub(super) fn probe() -> Service {
        let defined = Path::new(PLIST).exists();
        let Ok(printed) = Command::new("/bin/launchctl").args(["print", DOMAIN_LABEL]).output() else { return Service::Unknown };
        if !printed.status.success() {
            // launchd 里没有它：没装的、装了被卸下（`i3t service stop`）的都是这样，看定义在不在。
            return if String::from_utf8_lossy(&printed.stderr).contains("Could not find service") {
                if defined { Service::Stopped } else { Service::NotInstalled }
            } else {
                Service::Unknown
            };
        }
        // `spawn scheduled`：退出了，launchd 过一会儿就把它拉起来，算在运行。
        match value(&String::from_utf8_lossy(&printed.stdout), "state") {
            Some("running" | "spawn scheduled") => Service::Running,
            _ => Service::Stopped,
        }
    }

    /// 参数：为什么、语言、程序、程序的参数。每个词都用 `quoted form of` 括起来，再以 root 执行；语言经 `I3T_LANG`
    /// 传过去，`i3t` 的报错和桌面程序说同一种语言（`i3t` 只会中英两种，别的语言它写英文）。
    const SCRIPT: &str = r#"on run argv
set command to "I3T_LANG=" & quoted form of (item 2 of argv)
repeat with i from 3 to count of argv
set command to command & " " & quoted form of (item i of argv)
end repeat
do shell script command with prompt (item 1 of argv) with administrator privileges
end run"#;

    /// 用 `osascript` 的 `with administrator privileges` 执行：系统弹出要管理员密码（或者指纹）的对话框。
    pub(super) fn elevate(program: &Path, args: &[String], why: &str) -> Outcome {
        let lang = crate::texts::code();
        let output = Command::new("/usr/bin/osascript").arg("-e").arg(SCRIPT).arg(why).arg(lang).arg(program).args(args).output();
        match output {
            Err(error) => Outcome::Failed(elevated_failed(None, &error.to_string())),
            Ok(output) if output.status.success() => Outcome::Done,
            Ok(output) => {
                let said = String::from_utf8_lossy(&output.stderr);
                // -128 是用户取消了。
                if said.contains("(-128)") { Outcome::Cancelled } else { Outcome::Failed(failure(&said)) }
            }
        }
    }

    /// `osascript` 把命令的报错写成 `0:42: execution error: <命令的报错> (<退出码>)`。
    fn failure(said: &str) -> String {
        let said = said.trim();
        let Some((_, rest)) = said.split_once("execution error: ") else { return elevated_failed(None, said) };
        match rest.rsplit_once(" (") {
            Some((message, code)) => elevated_failed(code.trim_end_matches(')').parse().ok(), message.trim()),
            None => elevated_failed(None, rest),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_command_s_own_words_come_out_of_the_osascript_error() {
            assert_eq!(
                failure("0:243: execution error: service install: no such account (1)\n"),
                elevated_failed(Some(1), "service install: no such account")
            );
            assert_eq!(failure("something else"), elevated_failed(None, "something else"));
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{Outcome, Service, elevated_failed, shell_words, value};
    use crate::texts::t;

    pub(super) fn probe() -> Service {
        match Command::new("systemctl").args(["show", "i3t.service", "--property=LoadState,ActiveState"]).output() {
            Ok(shown) if shown.status.success() => parse_show(&String::from_utf8_lossy(&shown.stdout)),
            _ => Service::Unknown,
        }
    }

    fn parse_show(shown: &str) -> Service {
        match (value(shown, "LoadState"), value(shown, "ActiveState")) {
            (Some("not-found" | "masked"), _) => Service::NotInstalled,
            (Some(_), Some("active" | "activating" | "reloading")) => Service::Running,
            (Some(_), Some(_)) => Service::Stopped,
            _ => Service::Unknown,
        }
    }

    /// 用 `pkexec` 执行：桌面的 polkit 代理弹出要管理员密码的对话框。没有 `pkexec` 时不替人调 `sudo`（没有终端，
    /// 输不了密码），把命令给人去终端里执行。
    pub(super) fn elevate(program: &Path, args: &[String], _why: &str) -> Outcome {
        let Some(pkexec) = find("pkexec") else {
            return Outcome::Failed(t!("error-no-pkexec", command = format!("sudo {}", shell_words(program, args))));
        };
        match Command::new(pkexec).arg(program).args(args).output() {
            Err(error) => Outcome::Failed(elevated_failed(None, &error.to_string())),
            Ok(output) if output.status.success() => Outcome::Done,
            // 126：对话框被关掉了；127：没有通过授权（pkexec 自己说了原因）。
            Ok(output) if output.status.code() == Some(126) => Outcome::Cancelled,
            Ok(output) => Outcome::Failed(elevated_failed(output.status.code(), String::from_utf8_lossy(&output.stderr).trim())),
        }
    }

    fn find(program: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|dir| dir.join(program)).find(|candidate| candidate.is_file())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn systemd_s_answer_tells_the_three_apart() {
            assert_eq!(parse_show("LoadState=not-found\nActiveState=inactive\n"), Service::NotInstalled);
            assert_eq!(parse_show("LoadState=loaded\nActiveState=active\n"), Service::Running);
            assert_eq!(parse_show("LoadState=loaded\nActiveState=failed\n"), Service::Stopped);
            assert_eq!(parse_show(""), Service::Unknown);
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsStr;
    use std::path::Path;
    use std::ptr;

    use i3t_local::windows::wide;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_SERVICE_DOES_NOT_EXIST, GetLastError};
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_STATUS,
        SERVICE_STOPPED,
    };
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    use super::{Outcome, Service, elevated_failed};

    pub(super) fn folder(id: &windows_sys::core::GUID) -> std::io::Result<std::path::PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
        let mut path = ptr::null_mut();
        // SAFETY: 成功时得到以 NUL 结尾、由 COM 分配的字符串，复制之后归还。
        unsafe {
            let status = SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut path);
            if status < 0 || path.is_null() {
                CoTaskMemFree(path.cast());
                return Err(std::io::Error::from_raw_os_error(status));
            }
            let mut len = 0;
            while *path.add(len) != 0 {
                len += 1;
            }
            let value = std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, len));
            CoTaskMemFree(path.cast());
            Ok(value.into())
        }
    }

    /// 服务的名字（`bins/i3t/src/service/windows.rs` 的 `NAME`）。
    const NAME: &str = "i3t";

    pub(super) fn probe() -> Service {
        probe_named(NAME)
    }

    fn probe_named(name: &str) -> Service {
        // `wide` 给的已经以 0 结尾。
        let Ok(name) = wide(OsStr::new(name)) else { return Service::Unknown };
        // SAFETY: 两个名字参数都可以是空指针（本机、默认的数据库）；返回的句柄在下面关掉。
        let manager = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Service::Unknown;
        }
        // SAFETY: `manager` 是刚打开的句柄，`name` 以 0 结尾、在调用期间有效。
        let service = unsafe { OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS) };
        let answer = if service.is_null() {
            // SAFETY: 紧跟在失败的调用之后读这个线程的错误码。
            if unsafe { GetLastError() } == ERROR_SERVICE_DOES_NOT_EXIST { Service::NotInstalled } else { Service::Unknown }
        } else {
            // SAFETY: SERVICE_STATUS 只有整数，全零是合法的值。
            let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
            // SAFETY: `service` 是以 SERVICE_QUERY_STATUS 打开的句柄，`status` 可写。
            let queried = unsafe { QueryServiceStatus(service, &raw mut status) } != 0;
            // SAFETY: 关掉上面打开的句柄，之后不再用它。
            unsafe { CloseServiceHandle(service) };
            match (queried, status.dwCurrentState) {
                (false, _) => Service::Unknown,
                (true, SERVICE_STOPPED) => Service::Stopped,
                // 正在启动、正在停止的都还没停。
                (true, _) => Service::Running,
            }
        };
        // SAFETY: 关掉上面打开的句柄，之后不再用它。
        unsafe { CloseServiceHandle(manager) };
        answer
    }

    /// 用 `ShellExecuteExW` 的 `runas` 执行：系统弹出 UAC 对话框。看不到它的输出，失败时只有退出码。
    pub(super) fn elevate(program: &Path, args: &[String], _why: &str) -> Outcome {
        let failed = |error: std::io::Error| Outcome::Failed(elevated_failed(None, &error.to_string()));
        let [verb, file, parameters] = match command_line(program, args) {
            Ok(strings) => strings,
            Err(error) => return failed(error),
        };
        // ShellExecuteExW 要求调用它的线程初始化过 COM；这个线程只做这一件事，重复初始化无害。
        // SAFETY: 保留参数必须是空指针。
        unsafe { CoInitializeEx(ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
        // SAFETY: SHELLEXECUTEINFOW 只有整数和指针，全零是合法的初值。
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(u32::MAX);
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = parameters.as_ptr();
        info.nShow = SW_HIDE;
        // SAFETY: `info` 填好了，里面的字符串以 0 结尾、在调用期间有效；成功时 hProcess 是新进程的句柄，下面关掉。
        if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
            // SAFETY: 紧跟在失败的调用之后读这个线程的错误码。
            let code = unsafe { GetLastError() };
            if code == ERROR_CANCELLED {
                return Outcome::Cancelled;
            }
            return failed(std::io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX)));
        }
        if info.hProcess.is_null() {
            // 只在能确认提权命令成功退出时才报告成功。
            return Outcome::Failed(elevated_failed(None, ""));
        }
        let mut code = 0u32;
        // SAFETY: hProcess 是有效的进程句柄，等它退出、读退出码，再关掉。
        let read = unsafe {
            let read = WaitForSingleObject(info.hProcess, INFINITE) == windows_sys::Win32::Foundation::WAIT_OBJECT_0
                && GetExitCodeProcess(info.hProcess, &raw mut code) != 0;
            CloseHandle(info.hProcess);
            read
        };
        match (read, code) {
            (true, 0) => Outcome::Done,
            (true, code) => Outcome::Failed(elevated_failed(i32::try_from(code).ok(), "")),
            (false, _) => failed(std::io::Error::last_os_error()),
        }
    }

    /// 给 `ShellExecuteExW` 的动词、程序、参数，都以 0 结尾（`wide` 给的已经以 0 结尾）。
    fn command_line(program: &Path, args: &[String]) -> std::io::Result<[Vec<u16>; 3]> {
        let parameters = args.iter().map(|arg| quote(arg)).collect::<Vec<_>>().join(" ");
        Ok([wide(OsStr::new("runas"))?, wide(program.as_os_str())?, wide(OsStr::new(&parameters))?])
    }

    /// 按 `CommandLineToArgvW` 的规矩把一个参数写进命令行。
    fn quote(arg: &str) -> String {
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            return arg.to_owned();
        }
        let mut quoted = String::from('"');
        let mut backslashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    quoted.push('"');
                    backslashes = 0;
                }
                _ => {
                    quoted.extend(std::iter::repeat_n('\\', backslashes));
                    quoted.push(c);
                    backslashes = 0;
                }
            }
        }
        quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
        quoted.push('"');
        quoted
    }

    #[cfg(test)]
    mod tests {
        use std::path::Path;

        use super::{Service, command_line, probe_named, quote};

        #[test]
        fn the_command_line_is_ready_for_win32() {
            let args = ["service".to_owned(), "install".to_owned(), "--operator".to_owned(), "S-1-5-21-1".to_owned()];
            let strings = command_line(Path::new(r"C:\Apps\ice3tier\i3t.exe"), &args).expect("能写成 UTF-16");
            for string in &strings {
                assert_eq!(string.iter().filter(|&&unit| unit == 0).count(), 1, "只有结尾一个 0");
                assert_eq!(string.last(), Some(&0));
            }
            assert_eq!(String::from_utf16_lossy(&strings[2]), "service install --operator S-1-5-21-1\0");
        }

        #[test]
        fn a_service_that_is_not_there_is_not_installed() {
            assert_eq!(probe_named("i3t-desktop-test-no-such-service"), Service::NotInstalled);
        }

        #[test]
        fn arguments_survive_the_command_line() {
            assert_eq!(quote("S-1-5-21-1-2-3-1001"), "S-1-5-21-1-2-3-1001");
            assert_eq!(quote("a b"), r#""a b""#);
            assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
            assert_eq!(quote(r"C:\dir with space\"), r#""C:\dir with space\\""#);
            assert_eq!(quote(""), r#""""#);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use std::path::Path;

    use super::{Outcome, Service, shell_words};
    use crate::texts::t;

    pub(super) fn probe() -> Service {
        Service::Unknown
    }

    pub(super) fn elevate(program: &Path, args: &[String], _why: &str) -> Outcome {
        Outcome::Failed(t!("error-no-pkexec", command = format!("sudo {}", shell_words(program, args))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_targets_the_service_and_ignores_the_installer_account_and_driver() {
        let temp = tempfile::tempdir().unwrap();
        let seed = temp.path().join("i3t");
        std::fs::write(&seed, b"").unwrap();
        let (program, args) = prepare(Elevated::Recover, Ok(seed.clone())).unwrap();
        assert_eq!(program, seed);
        assert_eq!(args[0], "--state-dir");
        assert_eq!(args[1], recovery_dir().unwrap().display().to_string());
        assert_eq!(args[2..], ["network", "recover", "--yes"]);
        #[cfg(unix)]
        {
            let link = temp.path().join("link");
            std::os::unix::fs::symlink(&seed, &link).unwrap();
            assert!(prepare(Elevated::Recover, Ok(link)).is_err());
        }
    }

    #[test]
    fn the_elevated_commands_are_the_ones_the_spec_names() {
        assert_eq!(Elevated::Install.args("ann"), ["service", "install", "--operator", "ann"]);
        assert_eq!(Elevated::AllowMe.args("ann"), ["local", "allow", "ann", "--operator"]);
        assert_eq!(Elevated::Start.args("ann"), ["service", "start"]);
        assert_eq!(Elevated::Uninstall.args("ann"), ["service", "uninstall"]);
        assert_eq!(Elevated::Recover.args("ann"), ["network", "recover", "--yes"]);
    }

    #[test]
    fn a_command_to_paste_quotes_what_the_shell_would_split() {
        let args = ["local".to_owned(), "allow".to_owned(), "Ann Lee".to_owned(), "it's".to_owned()];
        assert_eq!(shell_words(Path::new("/opt/i3t"), &args), r"/opt/i3t local allow 'Ann Lee' 'it'\''s'");
    }

    #[test]
    fn a_missing_driver_is_noticed_before_anything_is_elevated() {
        let dir = std::env::temp_dir().join(format!("i3t-desktop-beside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let seed = dir.join(if cfg!(windows) { "i3t.exe" } else { "i3t" });
        assert_eq!(prepare(Elevated::Install, Ok(seed.clone())), Err(t!("error-no-seed", path = seed.display().to_string())));
        std::fs::write(&seed, b"").unwrap();
        let driver = dir.join("wintun.dll");
        assert_eq!(missing_beside(&seed, &["wintun.dll"]), Some(driver.clone()));
        let install = prepare(Elevated::Install, Ok(seed.clone()));
        if cfg!(windows) {
            assert_eq!(install, Err(t!("error-no-driver", path = driver.display().to_string())), "Windows 上没有驱动不装");
        } else {
            assert_eq!(install.map(|(_, args)| args[..2].to_vec()), Ok(vec!["service".to_owned(), "install".to_owned()]));
        }
        assert!(prepare(Elevated::Start, Ok(seed.clone())).is_ok(), "启动服务不看驱动");
        std::fs::write(&driver, b"").unwrap();
        assert_eq!(missing_beside(&seed, &["wintun.dll"]), None);
        assert!(prepare(Elevated::Install, Ok(seed)).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_command_tells_its_exit_code_and_words_when_it_has_them() {
        crate::texts::choose(crate::texts::Choice::Language("en"));
        assert_eq!(elevated_failed(None, ""), "It did not work.");
        assert_eq!(elevated_failed(Some(1), ""), "It did not work (exit code 1).");
        assert_eq!(elevated_failed(None, "no such account"), "It did not work: no such account");
        assert_eq!(elevated_failed(Some(-2), "no such account"), "It did not work (exit code -2): no such account");
    }

    #[test]
    fn values_are_read_from_either_spelling() {
        assert_eq!(value("\tstate = running\n\tstate = waiting\n", "state"), Some("running"));
        assert_eq!(value("LoadState=loaded\n", "LoadState"), Some("loaded"));
        assert_eq!(value("states = x\n", "state"), None);
    }
}
