//! macOS 上的系统服务：launchd 的守护进程 `com.github.fuqiuluo.ice3tier`，以 root 运行（建虚拟网卡要它）。
//!
//! 装的东西和以前的 `deploy/install.sh` 一样：状态目录 `/var/lib/i3t` 和 Core 的程序 `/var/lib/i3t/bin/i3t`（都只有
//! root 进得去，Core 自己更新程序），root 所有的命令行程序和 `/usr/local/bin/i3t`（见 [`super::unix`]），plist，
//! 和让 newsyslog 轮转日志 `/var/log/i3t.log` 的一行配置。
//!
//! 不用 `SMAppService` 登记：它要求程序在 `.app` 包里，而 Core 会换掉自己的程序文件。

use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use anyhow::Context;
use i3t_cli::texts::texts;

use super::place::{self, Dir, ROOT};
use super::unix::{PROGRAM, place_command, place_program, remove_command};
use super::{Exit, Install, Report, Running, Seed, manage, say, succeeds, version_of};

pub(super) use super::unix::is_admin;

/// `i3t service status` 里说的服务。
pub(super) const DESCRIPTION: &str = "com.github.fuqiuluo.ice3tier (launchd)";

const LABEL: &str = "com.github.fuqiuluo.ice3tier";
const DOMAIN_LABEL: &str = "system/com.github.fuqiuluo.ice3tier";
const PLISTS: &str = "/Library/LaunchDaemons";
const PLIST: &str = "com.github.fuqiuluo.ice3tier.plist";
const LOG_DIR: &str = "/var/log";
const LOG: &str = "i3t.log";
const NEWSYSLOG_DIR: &str = "/etc/newsyslog.d";
const NEWSYSLOG: &str = "i3t.conf";

/// 守护进程的定义。不论节点在哪个阶段（没加入、被吊销、配置有误）它都开着，本机接口一直在，等人来。
fn plist(program: &Path, state: &Path) -> String {
    let (program, state) = (program.display(), state.display());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
        <string>run</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>I3T_STATE_DIR</key>
        <string>{state}</string>
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>10</integer>
    <key>StandardOutPath</key>
    <string>{LOG_DIR}/{LOG}</string>
    <key>StandardErrorPath</key>
    <string>{LOG_DIR}/{LOG}</string>
</dict>
</plist>
"#
    )
}

/// newsyslog 的配置：满 10 MB 轮转，留 5 份，压缩。N：不通知 syslogd，launchd 开着这个文件当作标准输出，
/// 节点重启（或者自己更新）之前一直写着旧的文件。
fn newsyslog() -> String {
    format!("{LOG_DIR}/{LOG}\t644\t5\t10240\t*\tJN\n")
}

/// 装好、启动守护进程。程序或者定义换过时重新装载它。
pub(super) fn install(seed: &Seed, _options: &Install, running: &Running) -> anyhow::Result<()> {
    let t = &texts().service;
    let state_dir = super::state_dir()?;
    let bin = Dir::create(&state_dir, ROOT, 0o700)?.subdir("bin", ROOT, 0o700)?;
    let core = bin.path().join(PROGRAM);
    // 状态目录只有 root 进得去，执行它问版本没有危险。
    let installed = running.version.clone().or_else(|| core.is_file().then(|| version_of(Command::new(&core))).flatten());
    let mut restart = place_program(&bin, seed, installed.as_ref(), ROOT)?;
    place_command(seed)?;
    let defined = Dir::ensure(Path::new(PLISTS))?.put(PLIST, plist(&core, &state_dir).as_bytes(), ROOT, 0o644)?;
    if defined {
        say(&(t.defining)(&format!("{PLISTS}/{PLIST}")));
    }
    Dir::ensure(Path::new(NEWSYSLOG_DIR))?.put(NEWSYSLOG, newsyslog().as_bytes(), ROOT, 0o644)?;
    restart |= defined;
    if !loaded() {
        say(t.starting);
        bootstrap()?;
    } else if restart {
        // 装载着的定义是旧的：卸下、等它停了，再装载新的。
        say(t.restarting);
        bootout()?;
        bootstrap()?;
    } else if !matches!(report().service, i3t_cli::Service::Running) {
        say(t.starting);
        manage("launchctl", &["kickstart", DOMAIN_LABEL])?;
    }
    Ok(())
}

pub(super) fn after_install(_options: &Install) {}

/// launchd 里有这个守护进程（装载着）。
fn loaded() -> bool {
    succeeds("launchctl", &["print", DOMAIN_LABEL])
}

fn bootstrap() -> anyhow::Result<()> {
    // 以前被 `launchctl disable` 过的话，bootstrap 不会启动它。
    succeeds("launchctl", &["enable", DOMAIN_LABEL]);
    manage("launchctl", &["bootstrap", "system", &format!("{PLISTS}/{PLIST}")])
}

/// 等守护进程停下最多等这么久。
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// 卸下守护进程，等它的进程和 launchd 里的记录都没了：bootout 返回时节点可能还在收拾虚拟网卡。
///
/// # Errors
///
/// [`STOP_TIMEOUT`] 之内没有停下。
fn bootout() -> anyhow::Result<()> {
    succeeds("launchctl", &["bootout", DOMAIN_LABEL]);
    let core = super::state_dir().map(|dir| dir.join("bin").join(PROGRAM)).unwrap_or_default();
    let pattern = format!("^{} run", core.display());
    let deadline = Instant::now() + STOP_TIMEOUT;
    while loaded() || succeeds("pgrep", &["-f", &pattern]) {
        if Instant::now() >= deadline {
            anyhow::bail!((texts().service.stop_timeout)(STOP_TIMEOUT.as_secs(), i3t_cli::SERVICE_LOGS));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// 停下、卸下守护进程，删掉它的定义。
pub(super) fn uninstall() -> anyhow::Result<()> {
    say(texts().service.stopping);
    let running = loaded();
    bootout()?;
    // plist 还在，开机照样装载。停下之后才确认保护已经解除；没解除就装载回去，用户解锁还要用它。
    super::unlocked_once_stopped(&super::state_dir()?, running, bootstrap)?;
    if let Some(dir) = place::existing(Path::new(PLISTS))? {
        dir.remove(PLIST)?;
    }
    if let Some(dir) = place::existing(Path::new(NEWSYSLOG_DIR))? {
        dir.remove(NEWSYSLOG)?;
    }
    Ok(())
}

/// 删掉程序：命令行的那一份，和 Core 的。
pub(super) fn remove_programs() -> anyhow::Result<()> {
    remove_command()?;
    super::remove_tree(&super::state_dir()?.join("bin"))
}

/// `--purge`：日志和轮转下来的旧日志。
pub(super) fn purge() -> anyhow::Result<()> {
    let Some(dir) = place::existing(Path::new(LOG_DIR))? else { return Ok(()) };
    for entry in std::fs::read_dir(LOG_DIR).context(LOG_DIR)? {
        let name = entry.context(LOG_DIR)?.file_name();
        if let Some(name) = name.to_str().filter(|name| *name == LOG || name.starts_with(&format!("{LOG}."))) {
            dir.remove(name)?;
        }
    }
    Ok(())
}

pub(super) fn start() -> anyhow::Result<()> {
    if loaded() { manage("launchctl", &["kickstart", DOMAIN_LABEL]) } else { bootstrap() }
}

/// 停下就是卸下：装载着的守护进程停了会被 launchd 拉起来。
pub(super) fn stop() -> anyhow::Result<()> {
    bootout()
}

pub(super) fn logs(follow: bool, lines: usize) -> anyhow::Result<ExitCode> {
    let path = Path::new(LOG_DIR).join(LOG);
    if !path.exists() {
        anyhow::bail!((texts().service.no_log)(&path.display().to_string()));
    }
    super::tail::tail(&path, lines, follow, &mut std::io::stdout().lock()).with_context(|| path.display().to_string())?;
    Ok(ExitCode::SUCCESS)
}

/// 问 launchd 守护进程怎么样。
pub(super) fn report() -> Report {
    let definition = Path::new(PLISTS).join(PLIST);
    let defined = definition.exists();
    let mut report = Report {
        service: i3t_cli::Service::Unknown,
        pid: None,
        since: None,
        last_exit: None,
        restarts: None,
        definition: defined.then(|| definition.display().to_string()),
    };
    let Ok(printed) = Command::new("launchctl").args(["print", DOMAIN_LABEL]).output() else { return report };
    if !printed.status.success() {
        // launchd 里没有它时说 "Could not find service"：没装的、装了被卸下（bootout）的都是这样，看定义在不在。
        if String::from_utf8_lossy(&printed.stderr).contains("Could not find service") {
            report.service = if defined { i3t_cli::Service::Stopped } else { i3t_cli::Service::NotInstalled };
        }
        return report;
    }
    let printed = parse_print(&String::from_utf8_lossy(&printed.stdout));
    Report { definition: report.definition, ..printed }
}

/// `launchctl print` 的输出：取每一项第一次出现的值，那是守护进程自己的（后面嵌套的块里也有同名的项）。
fn parse_print(printed: &str) -> Report {
    let value = |name: &str| printed.lines().find_map(|line| line.trim().strip_prefix(name)?.trim_start().strip_prefix('=').map(str::trim));
    // `spawn scheduled`：退出了、launchd 过一会儿（ThrottleInterval）就把它拉起来，算在运行。
    let running = matches!(value("state"), Some("running" | "spawn scheduled"));
    // 在运行时不说上一次怎么退出的，和 systemd、Windows 一样。
    let last_exit = value("last terminating signal")
        .map(|signal| Exit::Signal(signal.to_owned()))
        .or_else(|| value("last exit code").and_then(|code| code.parse().ok()).map(Exit::Code))
        .filter(|_| !running);
    Report {
        service: if running { i3t_cli::Service::Running } else { i3t_cli::Service::Stopped },
        pid: value("pid").and_then(|pid| pid.parse().ok()),
        since: None,
        last_exit,
        restarts: value("runs").and_then(|runs| runs.parse::<u32>().ok()).map(|runs| runs.saturating_sub(1)),
        definition: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_launchd_prints_is_read() {
        let printed = "system/com.github.fuqiuluo.ice3tier = {\n\tactive count = 1\n\tpath = /Library/LaunchDaemons/x.plist\n\
                       \tstate = running\n\n\tprogram = /var/lib/i3t/bin/i3t\n\truns = 3\n\tpid = 812\n\
                       \tlast exit code = 75\n\tendpoints = {\n\t\tstate = waiting\n\t}\n}\n";
        let report = parse_print(printed);
        assert_eq!(report.service, i3t_cli::Service::Running);
        assert_eq!(report.pid, Some(812));
        assert_eq!(report.restarts, Some(2));
        assert_eq!(report.last_exit, None, "在运行时不说上一次怎么退出的");
        let respawning = parse_print("x = {\n\tstate = spawn scheduled\n\tlast exit code = 75\n}\n");
        assert_eq!((respawning.service, respawning.last_exit), (i3t_cli::Service::Running, None), "马上又会起来");
        let exited = parse_print("x = {\n\tstate = not running\n\tlast exit code = 75\n}\n");
        assert_eq!(exited.last_exit, Some(Exit::Code(75)));

        let never = parse_print("x = {\n\tstate = not running\n\tlast exit code = (never exited)\n}\n");
        assert_eq!(never.service, i3t_cli::Service::Stopped);
        assert_eq!(never.last_exit, None);
        let killed = parse_print("x = {\n\tstate = not running\n\tlast terminating signal = Killed: 9\n}\n");
        assert_eq!(killed.last_exit, Some(Exit::Signal("Killed: 9".into())));
    }

    #[test]
    fn the_plist_runs_the_core_from_the_state_directory() {
        let text = plist(Path::new("/var/lib/i3t/bin/i3t"), Path::new("/var/lib/i3t"));
        assert!(text.contains("<string>/var/lib/i3t/bin/i3t</string>\n        <string>run</string>"));
        assert!(text.contains("<string>/var/log/i3t.log</string>"));
    }
}
