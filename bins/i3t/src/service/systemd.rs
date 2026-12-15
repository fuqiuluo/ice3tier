//! Linux 上的系统服务：systemd 单元 `i3t.service`，以服务账户 `i3t` 运行，只带虚拟网卡要的几项能力。
//!
//! 装的东西和以前的 `deploy/install.sh` 一样：
//!
//! - 服务账户 `i3t`，状态目录 `/var/lib/i3t`（属于它，0700）。
//! - Core 的程序 `/var/lib/i3t/bin/i3t`，属于服务账户，它自己更新自己。状态目录所在的文件系统不许执行程序（noexec）
//!   时放在 `/opt/i3t/bin`，单元另有一个 drop-in 指过去。SELinux 开着时给这个目录打上 `bin_t`。
//! - root 所有的命令行程序和 `/usr/local/bin/i3t`（见 [`super::unix`]）。
//! - 单元文件（`deploy/systemd/i3t.service` 原样），不要虚拟网卡时一个去掉能力的 drop-in，
//!   要时让节点设置 systemd-resolved 的 polkit 规则（`deploy/polkit/50-i3t-resolved.rules` 原样）。

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, bail};
use i3t_agent::Version;
use i3t_cli::texts::texts;

use super::place::{self, Dir, Owner, ROOT};
use super::unix::{PROGRAM, place_command, place_program, remove_command};
use super::{Exit, Install, Report, Running, Seed, manage, say, succeeds, version_of};

pub(super) use super::unix::is_admin;

/// `i3t service status` 里说的服务。
pub(super) const DESCRIPTION: &str = "i3t.service (systemd)";

const UNITS: &str = "/etc/systemd/system";
const UNIT: &str = "i3t.service";
const DROP_INS: &str = "/etc/systemd/system/i3t.service.d";
const BIN_DIR_CONF: &str = "bin-dir.conf";
const NO_VNET_CONF: &str = "no-vnet.conf";
const POLKIT_DIR: &str = "/etc/polkit-1/rules.d";
const POLKIT_RULE: &str = "50-i3t-resolved.rules";
/// 服务账户。
const USER: &str = "i3t";
/// 状态目录所在的文件系统不许执行程序时，Core 的程序放在这里。
const NOEXEC_DIR: &str = "/opt/i3t";

const GUARD: &str = "i3t-exit-guard.service";
const GUARD_TEXT: &str = include_str!("../../../../deploy/systemd/i3t-exit-guard.service");
const UNIT_TEXT: &str = include_str!("../../../../deploy/systemd/i3t.service");
const POLKIT_TEXT: &str = include_str!("../../../../deploy/polkit/50-i3t-resolved.rules");
/// 不要虚拟网卡：服务不拿任何能力。
const NO_VNET_TEXT: &str = "[Service]\nAmbientCapabilities=\nCapabilityBoundingSet=\n";

/// 装好、启动服务。程序或者定义换过时重启它。
pub(super) fn install(seed: &Seed, options: &Install, running: &Running) -> anyhow::Result<()> {
    let t = &texts().service;
    if !Path::new("/run/systemd/system").is_dir() {
        bail!(t.no_systemd);
    }
    let owner = service_account()?;
    let state_dir = super::state_dir()?;
    let state = Dir::create(&state_dir, owner, 0o700)?;
    let noexec = mounted_noexec(&state_dir);
    let bin = if noexec {
        let dir = Dir::create(Path::new(NOEXEC_DIR), ROOT, 0o755)?.subdir("bin", owner, 0o700)?;
        say(&(t.noexec)(&state_dir.display().to_string(), &dir.path().display().to_string()));
        dir
    } else {
        state.subdir("bin", owner, 0o700)?
    };
    let core = bin.path().join(PROGRAM);
    let installed = running.version.clone().or_else(|| core_version(&core, owner));
    let mut restart = place_program(&bin, seed, installed.as_ref(), owner)?;
    relabel(bin.path());
    place_command(seed)?;

    let units = Dir::ensure(Path::new(UNITS))?;
    let mut defined = units.put(UNIT, UNIT_TEXT.as_bytes(), ROOT, 0o644)?;
    if defined {
        say(&(t.defining)(&format!("{UNITS}/{UNIT}")));
    }
    let guard = GUARD_TEXT.replace("/var/lib/i3t/bin/i3t", &core.display().to_string());
    defined |= units.put(GUARD, guard.as_bytes(), ROOT, 0o644)?;
    let moved = noexec.then(|| {
        let (core, dir) = (core.display(), bin.path().display());
        format!("[Service]\nExecStart=\nExecStart={core} run\nExecStopPost=\nExecStopPost=-{core} network cleanup\nReadWritePaths={dir}\n")
    });
    defined |= drop_in(BIN_DIR_CONF, moved.as_deref())?;
    // 虚拟网卡开不开以节点的设置为准：Core 在跑时问它，问不到时照旧。
    let vnet_off = options.no_vnet || running.network.map_or_else(|| has_drop_in(NO_VNET_CONF), |on| !on);
    defined |= drop_in(NO_VNET_CONF, vnet_off.then_some(NO_VNET_TEXT))?;
    if !options.no_polkit && !vnet_off {
        polkit()?;
    } else if let Ok(Some(dir)) = place::existing(Path::new(POLKIT_DIR)) {
        // 不要虚拟网卡、不要这条规则时，以前装的也去掉：和不要虚拟网卡的 drop-in 一样，装成什么样以这一次为准。
        dir.remove(POLKIT_RULE)?;
    }
    if defined {
        manage("systemctl", &["daemon-reload"])?;
    }
    manage("systemctl", &["--quiet", "enable", UNIT])?;
    restart |= defined;
    if !is_active() {
        say(t.starting);
        manage("systemctl", &["start", UNIT])?;
    } else if restart {
        say(t.restarting);
        manage("systemctl", &["restart", UNIT])?;
    }
    Ok(())
}

/// 装好之后：firewalld 开着时，提示把虚拟网卡放进信任的区域。
pub(super) fn after_install(options: &Install) {
    if !options.no_vnet && succeeds("systemctl", &["is-active", "-q", "firewalld"]) {
        let device = i3t_agent::vnet::present_devices().into_iter().next().unwrap_or_else(|| "i3t0".to_owned());
        eprintln!("{}", (texts().service.firewalld)(&device));
    }
}

/// 服务账户：没有就建。
fn service_account() -> anyhow::Result<Owner> {
    if let Some(owner) = place::account(USER)? {
        return Ok(owner);
    }
    say(&(texts().service.creating_user)(USER));
    let state = super::state_dir()?;
    let home = state.to_str().unwrap_or("/var/lib/i3t");
    let shell =
        ["/usr/sbin/nologin", "/sbin/nologin", "/bin/false"].into_iter().find(|shell| Path::new(shell).exists()).unwrap_or("/bin/false");
    if let Some(useradd) = find("useradd") {
        // 组已经有了时 groupadd 失败，不要紧。
        if let Some(groupadd) = find("groupadd") {
            run_quietly(&groupadd, &["--system", USER]);
        }
        manage_at(&useradd, &["--system", "--no-create-home", "--home-dir", home, "--shell", shell, "-g", USER, USER])?;
    } else if let Some(adduser) = find("adduser") {
        if let Some(addgroup) = find("addgroup") {
            run_quietly(&addgroup, &["--system", USER]);
        }
        manage_at(&adduser, &["--system", "--no-create-home", "--home", home, "--shell", shell, "--ingroup", USER, USER])?;
    } else {
        bail!((texts().service.manager_failed)("useradd", "-"));
    }
    place::account(USER)?.with_context(|| (texts().service.manager_failed)("useradd", USER))
}

/// 在 PATH 和几个常见的 sbin 目录里找一个程序：有的发行版不把 sbin 放进普通账户的 PATH。
fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/local/sbin", "/usr/sbin", "/sbin", "/usr/bin", "/bin"].into_iter().map(PathBuf::from))
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn manage_at(program: &Path, args: &[&str]) -> anyhow::Result<()> {
    manage(&program.to_string_lossy(), args)
}

fn run_quietly(program: &Path, args: &[&str]) -> bool {
    succeeds(&program.to_string_lossy(), args)
}

/// 服务账户可写的 Core 的程序是什么版本：以服务账户执行它，在它自己的会话里（拿不到安装者的终端）。
///
/// `uid`、`gid` 降权时标准库先调 `setgroups(0, NULL)`，root 的附加组不会带过去。另外不许它再拿到更多权限
/// （`PR_SET_NO_NEW_PRIVS`：服务账户换成链接、指向一个 setuid 的程序也没用），链接不执行。
fn core_version(core: &Path, owner: Owner) -> Option<Version> {
    if !std::fs::symlink_metadata(core).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let mut command = Command::new(core);
    command.uid(owner.uid).gid(owner.gid).current_dir("/").env_clear().env("PATH", "/usr/bin:/bin");
    // SAFETY: 在子进程里 exec 之前只调用 prctl 和 setsid，都是 async-signal-safe 的系统调用，不分配内存、不碰锁。
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == -1 || libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    version_of(command)
}

/// `path` 所在的文件系统是不是不许执行程序（noexec）。查不了时当作许。
fn mounted_noexec(path: &Path) -> bool {
    let Ok(name) = CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: statvfs 是普通的 C 结构体，全零是合法的值。
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `name` 以 0 结尾，`stat` 可写。
    unsafe { libc::statvfs(name.as_ptr(), &raw mut stat) == 0 && stat.f_flag & libc::ST_NOEXEC != 0 }
}

/// SELinux 开着时给 Core 的程序目录打上 `bin_t`：放在 `/var/lib` 下的程序默认的标签 systemd 执行不了。
fn relabel(dir: &Path) {
    let Some(getenforce) = find("getenforce") else { return };
    let Ok(output) = Command::new(getenforce).output() else { return };
    let mode = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if mode != "Enforcing" && mode != "Permissive" {
        return;
    }
    let shown = dir.display().to_string();
    let pattern = format!("{shown}(/.*)?");
    if let (Some(semanage), Some(restorecon)) = (find("semanage"), find("restorecon")) {
        if !run_quietly(&semanage, &["fcontext", "-a", "-t", "bin_t", &pattern]) {
            run_quietly(&semanage, &["fcontext", "-m", "-t", "bin_t", &pattern]);
        }
        run_quietly(&restorecon, &["-RF", &shown]);
    } else if let Some(chcon) = find("chcon") {
        run_quietly(&chcon, &["-hR", "-t", "bin_t", &shown]);
    } else {
        eprintln!("{}", (texts().service.selinux_unlabeled)(&shown));
    }
}

/// 单元的 drop-in `name`：`text` 是它该有的内容，`None` 是不该有它。改了返回 `true`。
fn drop_in(name: &str, text: Option<&str>) -> anyhow::Result<bool> {
    match text {
        Some(text) => Ok(Dir::ensure(Path::new(DROP_INS))?.put(name, text.as_bytes(), ROOT, 0o644)?),
        None => match place::existing(Path::new(DROP_INS))? {
            Some(dir) => Ok(dir.remove(name)?),
            None => Ok(false),
        },
    }
}

fn has_drop_in(name: &str) -> bool {
    Path::new(DROP_INS).join(name).is_file()
}

/// 装上 polkit 规则。没有放规则的目录时，systemd-resolved 在运行就说一声：节点设置不了它，名字用不了。
fn polkit() -> anyhow::Result<()> {
    match place::existing(Path::new(POLKIT_DIR)) {
        Ok(Some(dir)) => {
            if dir.put(POLKIT_RULE, POLKIT_TEXT.as_bytes(), ROOT, 0o644)? {
                say(&(texts().service.polkit)(&format!("{POLKIT_DIR}/{POLKIT_RULE}")));
            }
        }
        _ => {
            if succeeds("systemctl", &["is-active", "-q", "systemd-resolved"]) {
                eprintln!("{}", texts().service.no_polkit_dir);
            }
        }
    }
    Ok(())
}

fn is_active() -> bool {
    succeeds("systemctl", &["is-active", "-q", UNIT])
}

/// 停下、注销服务，删掉它的定义。
pub(super) fn uninstall() -> anyhow::Result<()> {
    say(texts().service.stopping);
    let running = is_active();
    // 先只停下，开机自启留着：停下之后确认公司出口的保护已经解除，才取消自启。开机阻断靠服务拉起，先取消的话，
    // 卸载被拒绝后重启就没有阻断了。没有装过时 stop 失败，不要紧。停下时单元的 ExecStopPost 以服务账户清理过一次残留的规则。
    succeeds("systemctl", &["stop", UNIT]);
    if is_active() {
        anyhow::bail!(texts().service.not_stopped);
    }
    super::unlocked_once_stopped(&super::state_dir()?, running, start)?;
    succeeds("systemctl", &["disable", UNIT]);
    if let Some(units) = place::existing(Path::new(UNITS))? {
        units.remove(UNIT)?;
        units.remove(GUARD)?;
    }
    super::remove_tree(Path::new(DROP_INS))?;
    if let Ok(Some(dir)) = place::existing(Path::new(POLKIT_DIR)) {
        dir.remove(POLKIT_RULE)?;
    }
    succeeds("systemctl", &["daemon-reload"]);
    Ok(())
}

/// 删掉程序：命令行的那一份，和 Core 的。
pub(super) fn remove_programs() -> anyhow::Result<()> {
    remove_command()?;
    super::remove_tree(&super::state_dir()?.join("bin"))?;
    super::remove_tree(&Path::new(NOEXEC_DIR).join("bin"))
}

/// `--purge`：状态目录之外的。
pub(super) fn purge() -> anyhow::Result<()> {
    super::remove_tree(Path::new(NOEXEC_DIR))
}

pub(super) fn start() -> anyhow::Result<()> {
    manage("systemctl", &["start", UNIT])
}

pub(super) fn stop() -> anyhow::Result<()> {
    manage("systemctl", &["stop", UNIT])
}

/// `journalctl` 自己按账户决定能不能看（root、adm 和 systemd-journal 组）。
pub(super) fn logs(follow: bool, lines: usize) -> anyhow::Result<ExitCode> {
    let lines = lines.to_string();
    let mut args = vec!["-u", UNIT, "--no-pager", "-n", &lines];
    if follow {
        args.push("-f");
    }
    let status = Command::new("journalctl").args(&args).status().context("journalctl")?;
    Ok(ExitCode::from(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1)))
}

/// 问 systemd 服务怎么样。
pub(super) fn report() -> Report {
    const PROPERTIES: &str =
        "--property=LoadState,ActiveState,MainPID,ActiveEnterTimestamp,ExecMainCode,ExecMainStatus,NRestarts,FragmentPath";
    match Command::new("systemctl").args(["show", UNIT, PROPERTIES]).output() {
        Ok(shown) if shown.status.success() => parse_show(&String::from_utf8_lossy(&shown.stdout)),
        _ => Report { service: i3t_cli::Service::Unknown, pid: None, since: None, last_exit: None, restarts: None, definition: None },
    }
}

/// `systemctl show` 的输出。
fn parse_show(shown: &str) -> Report {
    let property = |name: &str| {
        shown.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')).map(str::trim).filter(|value| !value.is_empty())
    };
    let number = |name: &str| property(name).and_then(|value| value.parse::<i64>().ok());
    let service = match (property("LoadState"), property("ActiveState")) {
        (Some("not-found" | "masked"), _) => i3t_cli::Service::NotInstalled,
        (Some(_), Some("active" | "activating" | "reloading")) => i3t_cli::Service::Running,
        (Some(_), Some(_)) => i3t_cli::Service::Stopped,
        _ => i3t_cli::Service::Unknown,
    };
    let running = service == i3t_cli::Service::Running;
    // ExecMainCode 是 waitid 的 si_code：1 正常退出（Status 是退出码），2、3 被信号终止（Status 是信号）。
    let last_exit = match (number("ExecMainCode"), number("ExecMainStatus")) {
        _ if running => None,
        (Some(1), Some(code)) => Some(Exit::Code(code)),
        (Some(2 | 3), Some(signal)) => Some(Exit::Signal(signal.to_string())),
        _ => None,
    };
    Report {
        service,
        pid: number("MainPID").and_then(|pid| u32::try_from(pid).ok()).filter(|&pid| pid != 0),
        since: property("ActiveEnterTimestamp").filter(|_| running).map(str::to_owned),
        last_exit,
        restarts: number("NRestarts").and_then(|restarts| u32::try_from(restarts).ok()),
        definition: property("FragmentPath").map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_systemd_shows_is_read() {
        let running = parse_show(
            "LoadState=loaded\nActiveState=active\nMainPID=4242\nActiveEnterTimestamp=Thu 2026-12-03 10:00:00 UTC\n\
             ExecMainCode=0\nExecMainStatus=0\nNRestarts=2\nFragmentPath=/etc/systemd/system/i3t.service\n",
        );
        assert_eq!(running.service, i3t_cli::Service::Running);
        assert_eq!(running.pid, Some(4242));
        assert_eq!(running.since.as_deref(), Some("Thu 2026-12-03 10:00:00 UTC"));
        assert_eq!(running.restarts, Some(2));
        assert_eq!(running.last_exit, None);

        let stopped =
            parse_show("LoadState=loaded\nActiveState=failed\nMainPID=0\nActiveEnterTimestamp=\nExecMainCode=1\nExecMainStatus=75\n");
        assert_eq!(stopped.service, i3t_cli::Service::Stopped);
        assert_eq!((stopped.pid, stopped.since.as_deref()), (None, None));
        assert_eq!(stopped.last_exit, Some(Exit::Code(75)));
        let killed = parse_show("LoadState=loaded\nActiveState=inactive\nExecMainCode=2\nExecMainStatus=9\n");
        assert_eq!(killed.last_exit, Some(Exit::Signal("9".into())));

        assert_eq!(parse_show("LoadState=not-found\nActiveState=inactive\n").service, i3t_cli::Service::NotInstalled);
        assert_eq!(parse_show("").service, i3t_cli::Service::Unknown);
    }

    #[test]
    fn the_unit_and_the_polkit_rule_are_the_files_in_deploy() {
        assert!(UNIT_TEXT.contains("ExecStart=/var/lib/i3t/bin/i3t run"));
        assert!(UNIT_TEXT.contains(GUARD));
        assert!(GUARD_TEXT.contains("Before=network-pre.target"));
        assert!(GUARD_TEXT.contains("ExecStart=/var/lib/i3t/bin/i3t network protect"));
        assert!(POLKIT_TEXT.contains("subject.user == \"i3t\""));
    }
}
