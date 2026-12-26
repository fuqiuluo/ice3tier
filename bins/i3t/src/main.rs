//! `i3t`：ice3tier 的节点程序。
//!
//! 终端上的文字跟着系统的语言（见 `i3t_lang`），日志不翻译。

mod instance;
#[cfg(any(windows, test))]
mod log_file;
mod network;
mod service;
#[cfg(target_os = "linux")]
mod tune;

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, bail};
use clap::{CommandFactory, Parser, Subcommand};
use i3t_agent::config::Setting;
use i3t_agent::daemon;
use i3t_agent::local::{Account, LogHub, Supervisor};
use i3t_agent::node::{Outcome, Source};
use i3t_agent::program::Program;
use i3t_agent::state::{DEFAULT_PORT, StateDir};
use i3t_agent::{RESTART_EXIT_CODE, Version, local, selfcheck};
use i3t_cli::texts::{self, texts};
use i3t_cli::{Service, Target, commands};
use i3t_lang::Lang;
use i3t_model::local::Identity;
use i3t_update::SelfCheckFailure;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, fmt, reload};

/// 这个程序的版本号：报给 controller 的、`i3t --version` 显示的、更新时和发布清单比的都是它。
///
/// 它就是这个包在 `Cargo.toml` 里的版本号。唯一的例外是编译时设了环境变量 `I3T_TEST_VERSION`：
/// 端到端测试要有"同一份代码、版本号不同"的两个程序才能把更新跑一遍，用它编出第二个。
/// 发布流程不使用该变量：发布流水线会校验标签与 `Cargo.toml`，且清单版本号与程序上报版本号不一致时节点自检不会通过。
//noinspection ALL
const VERSION: &str = match option_env!("I3T_TEST_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

// 帮助的文字在文字目录里（`texts`），由 `command` 按语言装上去，所以这里不写文档注释：clap 会把它们当成说明。
#[derive(Parser)]
#[command(name = "i3t", version = VERSION)]
struct Cli {
    #[arg(long, global = true, env = "I3T_STATE_DIR")]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Join {
        #[arg(long)]
        can_exit: bool,
        #[arg(long)]
        can_relay: bool,
        // 以前的声明，照收、不起作用：端口转发的目标由管理员打开。
        #[arg(long, hide = true)]
        can_forward: bool,
    },
    Login {
        #[arg(long)]
        controller: String,
        #[arg(long)]
        can_exit: bool,
        #[arg(long)]
        can_relay: bool,
        #[arg(long)]
        no_browser: bool,
    },
    Run {
        #[arg(long)]
        r#static: Option<PathBuf>,
        // 从没加入过网络时用这个文件里的注册令牌加入；`-` 是标准输入。
        #[arg(long, conflicts_with = "static")]
        join_token_file: Option<PathBuf>,
        // Windows 的服务控制管理器启动服务时带着它（见 `service`），不是给人用的。
        #[cfg(windows)]
        #[arg(long, hide = true)]
        service: bool,
    },
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },
    Set {
        #[arg(value_parser = parse_setting)]
        setting: Setting,
        value: String,
    },
    Status,
    Routes,
    Ping {
        node: String,
        #[arg(long, default_value_t = i3t_agent::ping::DEFAULT_COUNT, value_parser = clap::value_parser!(u32).range(1..=i64::from(i3t_agent::ping::MAX_COUNT)))]
        count: u32,
    },
    Key,
    Restart,
    Down,
    Up,
    Leave,
    Tune {
        #[arg(long)]
        apply: bool,
    },
    Network {
        #[command(subcommand)]
        command: NetworkCommand,
    },
    Hosts {
        #[arg(long)]
        apply: bool,
        #[arg(long, conflicts_with = "apply")]
        remove: bool,
    },
    SelfCheck,
    // 建好状态目录和节点的密钥，打印公钥。安装的那一层用（安装脚本、测试）；平时节点程序启动时自己做，不是给人的操作。
    #[command(hide = true)]
    Init,
    Local {
        #[command(subcommand)]
        command: LocalCommand,
    },
}

#[derive(Subcommand)]
enum LocalCommand {
    Allow {
        #[arg(value_parser = parse_account)]
        account: Account,
        #[arg(long)]
        operator: bool,
    },
    Deny {
        #[arg(value_parser = parse_account)]
        account: Account,
    },
    List,
}

#[derive(Subcommand)]
enum NetworkCommand {
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Protect,
    /// Remove company exit protection while Core is stopped (administrator only)
    Recover {
        /// Confirm that traffic may leave directly over the local network
        #[arg(long)]
        yes: bool,
    },
    Status,
    Cleanup,
}

#[derive(Subcommand)]
enum ServiceCommand {
    Install {
        #[arg(long = "operator", value_parser = parse_account)]
        operators: Vec<Account>,
        #[arg(long = "reader", value_parser = parse_account)]
        readers: Vec<Account>,
        #[arg(long)]
        no_vnet: bool,
        #[arg(long)]
        no_polkit: bool,
        #[arg(long)]
        join_token_file: Option<PathBuf>,
        #[arg(long, requires = "join_token_file")]
        can_relay: bool,
        #[arg(long, requires = "join_token_file")]
        can_exit: bool,
    },
    Uninstall {
        #[arg(long)]
        purge: bool,
    },
    Start,
    Stop,
    Status,
    Logs {
        #[arg(short, long)]
        follow: bool,
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
    },
}

/// `i3t hosts` 执行的操作：输出条目区块、写入 hosts 文件（`--apply`）或移除区块（`--remove`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostsAction {
    Print,
    Apply,
    Remove,
}

/// `i3t set` 的设置项。解析的错误由节点的文字目录按语言写。
fn parse_setting(text: &str) -> Result<Setting, String> {
    text.parse().map_err(|error: anyhow::Error| error.to_string())
}

/// `i3t local allow`、`deny` 的账户。
fn parse_account(text: &str) -> Result<Account, String> {
    text.parse().map_err(|error: anyhow::Error| error.to_string())
}

/// 命令行的定义，帮助按 `lang` 写。
fn command(lang: Lang) -> clap::Command {
    let (h, v) = (&texts::texts_in(lang).help, &texts::texts_in(lang).values);
    Cli::command()
        .about(h.about)
        .mut_arg("state_dir", |arg| arg.help(h.state_dir).value_name(v.dir))
        .mut_subcommand("join", |sub| {
            sub.about(h.join).mut_arg("can_exit", |arg| arg.help(h.can_exit)).mut_arg("can_relay", |arg| arg.help(h.can_relay))
        })
        .mut_subcommand("login", |sub| {
            sub.about(h.login)
                .mut_arg("controller", |arg| arg.help(h.login_controller).value_name(v.url))
                .mut_arg("can_exit", |arg| arg.help(h.can_exit))
                .mut_arg("can_relay", |arg| arg.help(h.can_relay))
                .mut_arg("no_browser", |arg| arg.help(h.login_no_browser))
        })
        .mut_subcommand("run", |sub| {
            sub.about(h.run)
                .mut_arg("static", |arg| arg.help(h.run_static).value_name(v.file))
                .mut_arg("join_token_file", |arg| arg.help(h.run_join_token_file).value_name(v.file))
        })
        .mut_subcommand("set", |sub| {
            sub.about(h.set)
                .mut_arg("setting", |arg| {
                    arg.value_name("can-exit|can-relay|relay-address|throughput-tests|profile|network|exit-node|exit-mode|exit-allow-lan|exit-dns|exit-control|firewall|mtu|offload|lane-pool")
                })
                .mut_arg("value", |arg| arg.value_name("on|off|low-footprint|balanced|high-throughput|IP:PORT|576-1500|0-64"))
        })
        .mut_subcommand("status", |sub| sub.about(h.status))
        .mut_subcommand("routes", |sub| sub.about(h.routes))
        .mut_subcommand("ping", |sub| {
            sub.about(h.ping)
                .mut_arg("node", |arg| arg.help(h.ping_node).value_name(v.node))
                .mut_arg("count", |arg| arg.help(h.ping_count).value_name(v.count))
        })
        .mut_subcommand("key", |sub| sub.about(h.key))
        .mut_subcommand("restart", |sub| sub.about(h.restart))
        .mut_subcommand("down", |sub| sub.about(h.down))
        .mut_subcommand("up", |sub| sub.about(h.up))
        .mut_subcommand("leave", |sub| sub.about(h.leave))
        .mut_subcommand("tune", |sub| sub.about(h.tune).mut_arg("apply", |arg| arg.help(h.tune_apply)))
        .mut_subcommand("network", |sub| {
            sub.about(h.network)
                .mut_subcommand("status", |sub| sub.about(h.network_status))
                .mut_subcommand("cleanup", |sub| sub.about(h.network_cleanup))
        })
        .mut_subcommand("hosts", |sub| {
            sub.about(h.hosts).mut_arg("apply", |arg| arg.help(h.hosts_apply)).mut_arg("remove", |arg| arg.help(h.hosts_remove))
        })
        .mut_subcommand("self-check", |sub| sub.about(h.self_check))
        .mut_subcommand("local", |sub| {
            sub.about(h.local)
                .mut_subcommand("allow", |sub| {
                    sub.about(h.local_allow)
                        .mut_arg("account", |arg| arg.help(h.local_account).value_name(v.account))
                        .mut_arg("operator", |arg| arg.help(h.local_operator))
                })
                .mut_subcommand("deny", |sub| {
                    sub.about(h.local_deny).mut_arg("account", |arg| arg.help(h.local_account).value_name(v.account))
                })
                .mut_subcommand("list", |sub| sub.about(h.local_list))
        })
        .mut_subcommand("service", |sub| {
            sub.about(h.service)
                .mut_subcommand("install", |sub| {
                    sub.about(h.service_install)
                        .mut_arg("operators", |arg| arg.help(h.service_operator).value_name(v.account))
                        .mut_arg("readers", |arg| arg.help(h.service_reader).value_name(v.account))
                        .mut_arg("no_vnet", |arg| arg.help(h.service_no_vnet))
                        .mut_arg("no_polkit", |arg| arg.help(h.service_no_polkit))
                        .mut_arg("join_token_file", |arg| arg.help(h.service_join_token_file).value_name(v.file))
                        .mut_arg("can_relay", |arg| arg.help(h.can_relay))
                        .mut_arg("can_exit", |arg| arg.help(h.can_exit))
                })
                .mut_subcommand("uninstall", |sub| sub.about(h.service_uninstall).mut_arg("purge", |arg| arg.help(h.service_purge)))
                .mut_subcommand("start", |sub| sub.about(h.service_start))
                .mut_subcommand("stop", |sub| sub.about(h.service_stop))
                .mut_subcommand("status", |sub| sub.about(h.service_status))
                .mut_subcommand("logs", |sub| {
                    sub.about(h.service_logs)
                        .mut_arg("follow", |arg| arg.help(h.service_follow))
                        .mut_arg("lines", |arg| arg.help(h.service_lines).value_name(v.lines))
                })
        })
}

fn main() -> ExitCode {
    let lang = i3t_lang::set(Lang::detect());
    match run(i3t_lang::cli::parse(command(lang), lang)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("i3t: {}", lang.chain(error.chain()));
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    // 清理残留规则无需访问状态目录，避免状态目录无法打开时导致 systemd 的 ExecStopPost 失败。
    if matches!(cli.command, Command::Network { command: NetworkCommand::Cleanup }) {
        network::cleanup()?;
        return Ok(ExitCode::SUCCESS);
    }
    // 系统服务的命令改的是这台机器，不经本机 RPC；状态目录固定是系统服务的那一个。
    if let Command::Service { command } = cli.command {
        return service_command(command);
    }
    let t = &texts().ui;
    let version: Version = VERSION.parse().context(t.bad_version)?;
    let default_dir = cli.state_dir.is_none();
    let dir = match cli.state_dir {
        Some(dir) => dir,
        None => default_state_dir()?,
    };
    // 除了节点程序自己（`run`、`self-check`），别的命令都不打开状态目录：经本机 RPC 问节点程序、请它去做。
    // 谁能做什么由它按调用者的账户决定，列在 `[local]` 里的普通用户不用提权。
    let target = Target::new(&dir, VERSION, service_probe).by_default(default_dir);
    match cli.command {
        Command::Status => ask(commands::status(&target)),
        Command::Routes => ask(commands::routes(&target)),
        Command::Ping { node, count } => ask(commands::ping(&target, &node, count)),
        Command::Join { can_exit, can_relay, can_forward } => {
            let mut token = String::new();
            std::io::stdin().read_to_string(&mut token).context(t.read_token)?;
            // Windows PowerShell 在控制台代码页是 UTF-8 时，经管道交给程序的文字最前面带着一个字节序标记。
            let token = token.trim_start_matches('\u{feff}');
            if can_forward {
                println!("{}", t.forward_by_admin);
            }
            ask(commands::join(&target, token, can_exit, can_relay))
        }
        Command::Login { controller, can_exit, can_relay, no_browser } => {
            let options = commands::LoginOptions { can_exit, can_relay, browser: !no_browser };
            // Ctrl-C 后只等取消确认的期限。drop 运行时会继续等待已超时的阻塞轮询和取消请求。
            let runtime = current_thread()?;
            let result = runtime.block_on(commands::login(&target, &controller, options));
            runtime.shutdown_background();
            result
        }
        Command::Set { setting, value } => ask(commands::set(&target, &setting.to_string(), &value)),
        Command::Key => ask(commands::key(&target)),
        Command::Restart => ask(commands::restart(&target)),
        Command::Down => ask(commands::down(&target)),
        Command::Up => ask(commands::up(&target)),
        Command::Leave => ask(commands::leave(&target)),
        Command::Local { command } => match command {
            LocalCommand::Allow { account, operator } => ask(commands::local_allow(&target, &account.to_string(), operator)),
            LocalCommand::Deny { account } => ask(commands::local_deny(&target, &account.to_string())),
            LocalCommand::List => ask(commands::local_list(&target)),
        },
        Command::Hosts { apply, remove } => {
            let action = match (apply, remove) {
                (true, _) => HostsAction::Apply,
                (false, true) => HostsAction::Remove,
                (false, false) => HostsAction::Print,
            };
            network::hosts(&target, action)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Tune { apply } => {
            // 要保留的是节点的端口。问不到节点程序时（还没有装、没有运行）照默认的端口检查。
            let port = current_thread()?.block_on(commands::settings(&target)).map_or_else(
                |error| {
                    eprintln!("i3t: {}", i3t_lang::current().chain(error.chain()));
                    eprintln!("{}", (t.tune_default_port)(DEFAULT_PORT));
                    DEFAULT_PORT
                },
                |settings| settings.port,
            );
            tune(port, apply)?;
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(target_os = "linux")]
        Command::Network { command: NetworkCommand::Protect } => {
            let state = StateDir::open(dir)?;
            let _lease = state.network_lease()?;
            i3t_agent::vnet::restore_client(&state)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Network { command: NetworkCommand::Recover { yes } } => {
            service::require_admin()?;
            if !yes {
                if !std::io::stdin().is_terminal() {
                    bail!("confirm with --yes to restore direct network access");
                }
                eprintln!("解除公司出口保护后，流量可以从本地网络直出。确认继续？ [y/N]");
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_ascii_lowercase().as_str(), "yes" | "y") {
                    bail!("cancelled");
                }
            }
            if !dir.is_dir() {
                bail!("missing state directory {}", dir.display());
            }
            i3t_agent::vnet::recover(&StateDir::open(dir)?)?;
            println!("Company exit off. DNS, routes, firewall and recovery record cleared.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Network { command: NetworkCommand::Status } => {
            // 看的是这台机器上现在有什么。节点程序不在时也要能看：它被杀掉之后留下的规则就是这时候来查的。
            let (identity, live) = current_thread()?.block_on(commands::network(&target)).unwrap_or_else(|error| {
                eprintln!("i3t: {}", i3t_lang::current().chain(error.chain()));
                (Identity::default(), None)
            });
            network::status(identity.network_cidr, live.as_ref());
            Ok(ExitCode::SUCCESS)
        }
        Command::Network { command: NetworkCommand::Cleanup } => unreachable!("Cleanup 已在前面处理"),
        Command::Service { .. } => unreachable!("Service 已在前面处理"),
        Command::Run {
            r#static,
            join_token_file,
            #[cfg(windows)]
            service,
        } => {
            #[cfg(not(windows))]
            let service = false;
            // 先查再打开状态目录：root 在终端里运行时，不该在服务账户的目录里留下 root 的文件。
            if !service && belongs_to_service(&dir) {
                bail!((texts().service.run_is_service)(i3t_cli::START_SERVICE));
            }
            // 打开目录会建目录、改权限。先取得锁，直到 Core 退出才释放，进程内重启也一直持有。
            let _instance = instance::acquire()?;
            let state = StateDir::open(dir)?;
            let start = Start { r#static, join_token_file };
            #[cfg(windows)]
            if service {
                return run_as_service(state, version, start);
            }
            Ok(match run_core(&state, &version, start, &LogTo::Stderr, local::detect_supervisor(), shutdown_signal())? {
                Outcome::Stopped => ExitCode::SUCCESS,
                // 程序文件换过了：请看护程序（systemd 之类）把进程重新拉起来。
                Outcome::Restart => ExitCode::from(RESTART_EXIT_CODE),
            })
        }
        // 归系统服务的节点：密钥由它的 Core 生成（以服务账户），问它要公钥。root 直接写会留下服务账户读不了的密钥。
        Command::Init if belongs_to_service(&dir) => ask(commands::key(&target)),
        Command::Init => {
            // 和节点程序启动时做的一样：目录只有节点程序的账户进得去，已有的目录属主不可信就不用它。
            println!("{}", StateDir::open(dir)?.key_or_generate()?.public());
            Ok(ExitCode::SUCCESS)
        }
        Command::SelfCheck => {
            let state = StateDir::open(dir)?;
            // 不初始化日志：调用它的旧程序把标准错误的最后一段当作失败的原因报给 controller，那里只该有原因本身。
            if let Err(failure) = current_thread()?.block_on(selfcheck::self_check(&state, &version)) {
                eprintln!("{}", self_check_failure(&failure));
                return Ok(ExitCode::FAILURE);
            }
            println!("{}", (t.self_check_passed)(&version.to_string()));
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// 做一个经本机 RPC 的命令：它只有一两次往返，一个单线程的运行时就够。
fn ask(command: impl Future<Output = anyhow::Result<ExitCode>>) -> anyhow::Result<ExitCode> {
    current_thread()?.block_on(command)
}

/// 问服务管理器 ice3tier 的系统服务怎么样：连不上系统服务的本机 RPC 时，据此说清楚是没装、停着，还是别的。
/// 谁都问得了，不用提权。问不到时是 [`Service::Unknown`]。
fn service_probe() -> Service {
    service::probe()
}

/// `i3t run` 命令行上给的。
struct Start {
    r#static: Option<PathBuf>,
    join_token_file: Option<PathBuf>,
}

/// 运行 Core，直到 `shutdown` 完成，或者更新换了程序文件、要换一个进程。日志写到 `log`。
///
/// 没加入网络、配置有误、端口被占都不让它退出：Core 开着本机 RPC 停在对应的阶段，`i3t status` 说得出是哪一种。
fn run_core(
    state: &StateDir,
    version: &Version,
    start: Start,
    log: &LogTo,
    supervisor: Option<Supervisor>,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<Outcome> {
    // 日志先按默认的级别开：配置读不出来时也要有日志。读到合法的配置之后跟着它的级别走。
    let logs = LogHub::new();
    let level = init_logging(log, &logs);
    #[cfg(unix)]
    raise_open_file_limit();
    // 程序文件在哪里要趁早查：更新换过文件之后，系统报出来的就不是原来的位置了。
    let program = Program::detect(version.clone())?;
    let join_token = start.join_token_file.as_deref().and_then(|file| match read_join_token(file) {
        Ok(token) => Some(token),
        Err(error) => {
            // 不为它退出：Core 照样起来，停在"还没有加入网络"，等人执行 i3t join。
            tracing::error!("无法读取 --join-token-file 指定的注册令牌，本次不自动加入网络：{error:#}");
            None
        }
    });
    let setup = daemon::Setup {
        state: state.clone(),
        source: start.r#static.map_or(Source::Controller, Source::Static),
        program,
        supervisor,
        join_token,
        runtime: node_runtime,
        on_config: Box::new(move |config| level.follow(config.log.level.as_str())),
        logs: Some(logs),
    };
    // 本机 RPC 和看护节点的循环在这个线程上，进程活多久它们活多久；节点另有自己的线程和运行时。
    current_thread()?.block_on(daemon::run(setup, shutdown))
}

/// 读 `--join-token-file` 的令牌；`-` 是标准输入。令牌经文件给，不经命令行参数：参数别的账户用 `ps` 就看得到。
fn read_join_token(file: &Path) -> anyhow::Result<String> {
    let mut token = String::new();
    if file == Path::new("-") {
        std::io::stdin().read_to_string(&mut token).context(texts().ui.read_token)?;
    } else {
        token = std::fs::read_to_string(file).with_context(|| file.display().to_string())?;
    }
    // Windows PowerShell 写出的文件、经管道交给程序的文字最前面可能带着一个字节序标记。
    Ok(token.trim_start_matches('\u{feff}').trim().to_owned())
}

/// 在终端里执行的 `i3t run`、`i3t init` 要用的是系统服务的状态目录，而系统服务装着：这个节点归服务运行。
///
/// 服务管理器启动的 Core 不算：Windows 上它带着 `--service`（不经过这里），Linux、macOS 上它的父进程是
/// systemd、launchd（进程号 1）。目录比较和本机 RPC 定端点时一样（解析不了链接时按绝对路径比）：系统的状态目录
/// 这时还不在也认得出。
fn belongs_to_service(dir: &Path) -> bool {
    #[cfg(unix)]
    if std::os::unix::process::parent_id() == 1 {
        return false;
    }
    local::Endpoint::of(dir).is_system() && matches!(service_probe(), Service::Running | Service::Stopped)
}

/// 服务控制管理器启动的 Core：日志写进状态目录里的文件（服务没有终端），停止的通知来自 SCM。
#[cfg(windows)]
fn run_as_service(state: StateDir, version: Version, start: Start) -> anyhow::Result<ExitCode> {
    let job = move |stop: service::Stop| {
        // 到此处再打开日志文件：此时已确认由服务控制管理器启动（终端直接执行 `i3t run --service` 不会到达此处，
        // 不会影响运行中服务的日志），且已上报"运行中"状态，旧版本遗留的大日志文件截断耗时不会阻塞服务启动。
        let log = service_log(&state);
        match run_core(&state, &version, start, &LogTo::File(std::sync::Arc::clone(&log)), Some(Supervisor::Scm), stop) {
            Ok(Outcome::Stopped) => 0,
            Ok(Outcome::Restart) => u32::from(RESTART_EXIT_CODE),
            Err(error) => {
                // 错误可能发生在日志能写之前，因此直接追加写入日志文件。返回非 0，服务控制管理器会再把它拉起来。
                log.append_line(&format!("i3t: {}", i3t_lang::current().chain(error.chain())));
                1
            }
        }
    };
    service::dispatch(job).context(texts().service.not_started_by_system)?;
    Ok(ExitCode::SUCCESS)
}

/// 打开服务日志文件。单文件大小上限有默认值，可通过环境变量覆盖；若配置值无法解析则回退默认值并在日志中提示。
#[cfg(windows)]
fn service_log(state: &StateDir) -> std::sync::Arc<log_file::LogFile> {
    let setting = std::env::var_os(log_file::LIMIT_ENV).map(|value| value.to_string_lossy().into_owned());
    let limit = log_file::limit(setting.as_deref());
    let log = log_file::LogFile::open(state.path().join(SERVICE_LOG), limit.unwrap_or(log_file::DEFAULT_LIMIT));
    if let (None, Some(setting)) = (limit, &setting) {
        log.append_line(&format!("i3t: {}", (texts().ui.bad_log_size_env)(setting, log_file::DEFAULT_LIMIT >> 20)));
    }
    std::sync::Arc::new(log)
}

/// `i3t service …`。
fn service_command(command: ServiceCommand) -> anyhow::Result<ExitCode> {
    match command {
        ServiceCommand::Install { operators, readers, no_vnet, no_polkit, join_token_file, can_relay, can_exit } => {
            // 令牌先读：读不了时什么都还没有改。
            let join = match join_token_file {
                Some(file) => {
                    let token = read_join_token(&file).with_context(|| (texts().service.token_unreadable)(&file.display().to_string()))?;
                    Some(service::Join { token, can_relay, can_exit })
                }
                None => None,
            };
            let names = |accounts: Vec<Account>| accounts.iter().map(ToString::to_string).collect();
            service::install(&service::Install { operators: names(operators), readers: names(readers), no_vnet, no_polkit, join })
        }
        ServiceCommand::Uninstall { purge } => service::uninstall(purge),
        ServiceCommand::Start => service::start(),
        ServiceCommand::Stop => service::stop(),
        ServiceCommand::Status => Ok(service::status()),
        ServiceCommand::Logs { follow, lines } => service::logs(follow, lines),
    }
}

/// 自检没有通过的原因，按这个程序的语言写。它会被旧程序收下、报给 controller。
fn self_check_failure(failure: &SelfCheckFailure) -> String {
    let t = &texts().ui;
    match failure {
        SelfCheckFailure::WrongVersion { expected, running } => (t.wrong_version)(&running.to_string(), expected),
        SelfCheckFailure::State(reason) => (t.state_unreadable)(reason),
        SelfCheckFailure::Handshake(reason) => (t.handshake_failed)(reason),
        SelfCheckFailure::HandshakeTimeout => (t.handshake_timeout)(i3t_update::self_check::HANDSHAKE_TIMEOUT.as_secs()),
    }
}

#[cfg(target_os = "linux")]
fn tune(port: u16, apply: bool) -> anyhow::Result<()> {
    tune::run(port, apply)
}

#[cfg(not(target_os = "linux"))]
fn tune(_port: u16, _apply: bool) -> anyhow::Result<()> {
    bail!(texts().ui.tune_linux_only)
}

/// 节点的运行时：一个工作线程时是单线程的运行时，多个时是多线程的（线程数由性能档位定，见 `i3t_agent::performance`）。
/// 节点每次在进程内重启都按这时的线程数重新建一个。
///
/// 同时让 glibc 的分配器尽快把空出来的内存还给系统。本机实验环境里空闲的节点因此少占约 1.4MB，满速搬运的 CPU 量不出差别。
fn node_runtime(threads: usize) -> std::io::Result<tokio::runtime::Runtime> {
    return_memory_promptly();
    if threads <= 1 {
        return tokio::runtime::Builder::new_current_thread().enable_all().build();
    }
    tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build()
}

/// glibc 默认会将释放的内存保留在进程堆中，且动态调高大块分配阈值，导致大流量过后常驻内存难以回落。
/// 将两个阈值固定为 128KB：超过该阈值的分配直接使用 mmap 并在释放时归还，堆顶空闲达到该阈值即归还系统。
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn return_memory_promptly() {
    const THRESHOLD: libc::c_int = 128 * 1024;
    for (option, name) in [(libc::M_TRIM_THRESHOLD, "M_TRIM_THRESHOLD"), (libc::M_MMAP_THRESHOLD, "M_MMAP_THRESHOLD")] {
        // SAFETY: `mallopt` 只改分配器的参数，不碰任何调用方的内存；两个参数都是 glibc 认识的选项，值在它允许的范围里。
        // 这时还没有别的线程。
        if unsafe { libc::mallopt(option, THRESHOLD) } == 0 {
            tracing::warn!(option = name, "glibc 不接受这个分配器参数");
        }
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn return_memory_promptly() {}

/// 只做一两次网络往返的子命令用的运行时。
fn current_thread() -> anyhow::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().context(texts().ui.start_runtime)
}

/// 节点的日志写到哪里。
enum LogTo {
    /// 标准错误：终端，或者 systemd、launchd 替它收着。
    Stderr,
    /// 一个文件。Windows 的服务没有终端，也没有人替它收标准错误。
    #[cfg(windows)]
    File(std::sync::Arc<log_file::LogFile>),
}

/// Windows 上作为服务运行时的日志文件，在状态目录里。
#[cfg(windows)]
const SERVICE_LOG: &str = "i3t.log";

/// 日志的级别。一开始是 [`DEFAULT_LOG_LEVEL`]，读到合法的配置之后跟着配置走；环境变量 `I3T_LOG` 给了能用的写法时一直用它。
struct LogLevel {
    filter: reload::Handle<EnvFilter, Registry>,
    /// `I3T_LOG` 定了级别：不跟配置。
    pinned: bool,
}

/// 配置读出来之前用的日志级别，也是配置里不写时的默认值。
const DEFAULT_LOG_LEVEL: &str = "info";

impl LogLevel {
    /// 配置里的级别是 `level`。
    fn follow(&self, level: &str) {
        if !self.pinned
            && let Err(error) = self.filter.reload(EnvFilter::new(level))
        {
            tracing::warn!(%error, level, "无法按配置调整日志级别");
        }
    }
}

/// 初始化日志：过滤级别，写到 `to`，同时留给订阅了 `log` 的本机 RPC 客户端（`hub`）。
///
/// 级别来自配置文件（见 [`LogLevel`]），可以用环境变量 `I3T_LOG` 临时覆盖（写法同 `RUST_LOG`，可以按模块设）。
fn init_logging(to: &LogTo, hub: &std::sync::Arc<LogHub>) -> LogLevel {
    let (filter, pinned) = match std::env::var("I3T_LOG") {
        Ok(wanted) => match EnvFilter::try_new(&wanted) {
            Ok(filter) => (filter, true),
            Err(error) => {
                eprintln!("{}", (texts().ui.bad_log_env)(&wanted, &error.to_string(), DEFAULT_LOG_LEVEL));
                (EnvFilter::new(DEFAULT_LOG_LEVEL), false)
            }
        },
        Err(_) => (EnvFilter::new(DEFAULT_LOG_LEVEL), false),
    };
    let (filter, handle) = reload::Layer::new(filter);
    // 过滤排在最前面：它不要的级别，后面两层都看不到。
    let logs = tracing_subscriber::registry().with(filter).with(hub.layer());
    match to {
        // 输出到文件或者日志服务时不带颜色的控制符。
        LogTo::Stderr => logs.with(fmt::layer().with_ansi(std::io::stderr().is_terminal()).with_writer(std::io::stderr)).init(),
        #[cfg(windows)]
        // 日志文件无法打开不应阻止节点启动：写入失败的记录予以丢弃，后续记录再重试。
        LogTo::File(file) => logs.with(fmt::layer().with_ansi(false).with_writer(std::sync::Arc::clone(file))).init(),
    }
    LogLevel { filter: handle, pinned }
}

/// 把能同时打开的文件数的软上限抬到硬上限。
///
/// 经过本节点的每条流在入口或者出口上占一个文件描述符（客户端的连接、到目标的连接），每个数据报上下文占一个 UDP 端口。
/// 直接在终端执行 `i3t run` 时软上限通常仅为 1024，约千条并发流即可耗尽描述符，导致节点无法建立新连接。
/// 硬上限是系统允许这个用户自己抬到的数，抬上去不需要特权。装成系统服务时单元文件里另外设了 `LimitNOFILE`，这里只是兜底。
/// macOS 的硬上限常常写着"不限"，实际能抬到的是 `kern.maxfilesperproc`，`rlimit` 会按它取。
#[cfg(unix)]
fn raise_open_file_limit() {
    match rlimit::increase_nofile_limit(u64::MAX) {
        Ok(limit) => tracing::info!(limit, "最大打开文件数上限"),
        Err(error) => tracing::warn!(%error, "无法提高打开文件数上限，并发流较多时可能无法建立新连接"),
    }
}

/// 收到 Ctrl-C，或者（Unix 上）收到 SIGTERM 时完成。
async fn shutdown_signal() {
    let interrupt = interrupted(tokio::signal::ctrl_c());
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    () = interrupt => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(err) => {
                tracing::warn!("无法注册 SIGTERM 信号处理（{err}），仅响应 Ctrl-C");
                interrupt.await;
            }
        }
    }
    #[cfg(not(unix))]
    interrupt.await;
}

/// 等 Ctrl-C（`ctrl_c` 是 [`tokio::signal::ctrl_c`] 的结果）。
///
/// 信号处理注册失败时该 Future 会立即返回错误；若误将其视为收到终止信号，节点将在启动后立刻退出且不留日志。
/// 因此记录错误原因后保持挂起：Unix 平台上仍可通过 SIGTERM 正常停止节点。
async fn interrupted(ctrl_c: impl Future<Output = std::io::Result<()>>) {
    if let Err(error) = ctrl_c.await {
        tracing::error!(%error, "无法注册 Ctrl-C 信号处理，节点将无法通过 Ctrl-C 停止");
        std::future::pending::<()>().await;
    }
}

/// 装成系统服务时的状态目录：Unix 上是 `/var/lib/i3t`，Windows 上是 `%ProgramData%\i3t`。安装脚本建它。
fn system_state_dir() -> Option<PathBuf> {
    local::system_state_dir()
}

/// 没有用 `--state-dir` 指定时状态目录放在哪里。
///
/// 装成系统服务时安装脚本会建好系统的那一个（[`system_state_dir`]），存在就用它；否则放在当前用户自己的目录里。
fn default_state_dir() -> anyhow::Result<PathBuf> {
    if let Some(system) = system_state_dir().filter(|system| system.is_dir()) {
        return Ok(system);
    }
    let from_env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        from_env("LOCALAPPDATA").map(|base| base.join("i3t"))
    } else if cfg!(target_os = "macos") {
        from_env("HOME").map(|home| home.join("Library/Application Support/i3t"))
    } else {
        from_env("XDG_STATE_HOME").map(|base| base.join("i3t")).or_else(|| from_env("HOME").map(|home| home.join(".local/state/i3t")))
    };
    match dir {
        Some(dir) => Ok(dir),
        None => bail!(texts().ui.no_state_dir),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use i3t_lang::cli::{CLAP_ENGLISH, all_help, has_chinese, try_parse_from};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_ctrl_c_handler_that_cannot_be_installed_does_not_stop_the_node() {
        let hour = std::time::Duration::from_secs(3600);
        let not_installed = async { Err(std::io::Error::other("没有信号处理")) };
        assert!(tokio::time::timeout(hour, interrupted(not_installed)).await.is_err(), "装不上处理不等于收到了 Ctrl-C");
        tokio::time::timeout(hour, interrupted(async { Ok(()) })).await.expect("收到 Ctrl-C 就停");
    }

    #[test]
    fn the_help_of_every_command_is_written_in_each_language_without_the_other() {
        for lang in Lang::ALL {
            i3t_lang::cli::localize(command(lang), lang).debug_assert();
        }
        for (path, help) in all_help(command(Lang::English), Lang::English) {
            assert!(!has_chinese(&help), "{path} 的英文帮助里有中文：\n{help}");
        }
        for (path, help) in all_help(command(Lang::ZhCn), Lang::ZhCn) {
            for english in CLAP_ENGLISH {
                assert!(!help.contains(english), "{path} 的中文帮助里有 {english}：\n{help}");
            }
            assert!(has_chinese(&help), "{path}：\n{help}");
        }
    }

    #[test]
    fn commands_parse_and_a_wrong_setting_is_refused() {
        let parse = |args: &[&str]| try_parse_from::<Cli>(command(Lang::English), Lang::English, args.iter().map(OsString::from));
        assert!(matches!(parse(&["i3t", "set", "can-exit", "on"]).unwrap().command, Command::Set { setting: Setting::Declare(_), .. }));
        assert!(matches!(
            parse(&["i3t", "set", "profile", "low-footprint"]).unwrap().command,
            Command::Set { setting: Setting::Profile, .. }
        ));
        assert!(parse(&["i3t", "set", "can-fly", "on"]).is_err());
        assert!(parse(&["i3t", "connect", "nas", "22"]).is_err(), "i3t connect 去掉了：有虚拟网卡，直接连虚拟 IP");
        assert!(matches!(parse(&["i3t", "set", "network", "off"]).unwrap().command, Command::Set { setting: Setting::Network, .. }));
        assert!(matches!(parse(&["i3t", "set", "firewall", "off"]).unwrap().command, Command::Set { setting: Setting::Firewall, .. }));
        assert!(matches!(parse(&["i3t", "set", "mtu", "1400"]).unwrap().command, Command::Set { setting: Setting::Mtu, .. }));
        assert!(parse(&["i3t", "set", "intercept", "on"]).is_err(), "透明访问的开关没有了");
        assert!(matches!(parse(&["i3t", "network", "status"]).unwrap().command, Command::Network { command: NetworkCommand::Status }));
        assert!(matches!(parse(&["i3t", "network", "cleanup"]).unwrap().command, Command::Network { command: NetworkCommand::Cleanup }));
        assert!(matches!(parse(&["i3t", "hosts", "--apply"]).unwrap().command, Command::Hosts { apply: true, remove: false }));
        assert!(matches!(parse(&["i3t", "hosts", "--remove"]).unwrap().command, Command::Hosts { apply: false, remove: true }));
        assert!(parse(&["i3t", "hosts", "--apply", "--remove"]).is_err(), "写进去和去掉只能选一个");
    }

    #[test]
    fn the_join_token_comes_from_a_file_without_its_wrapping() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        std::fs::write(&file, "\u{feff}i3t-abc\r\n").unwrap();
        assert_eq!(read_join_token(&file).unwrap(), "i3t-abc");
        assert!(read_join_token(&dir.path().join("missing")).is_err());
        let parse = |args: &[&str]| try_parse_from::<Cli>(command(Lang::English), Lang::English, args.iter().map(OsString::from));
        let run = parse(&["i3t", "run", "--join-token-file", "/run/secrets/token"]).unwrap();
        assert!(matches!(run.command, Command::Run { join_token_file: Some(_), r#static: None, .. }));
        assert!(parse(&["i3t", "run", "--static", "netmap.json", "--join-token-file", "t"]).is_err(), "静态模式谈不上加入");
    }

    #[cfg(unix)]
    #[test]
    fn the_soft_open_file_limit_is_raised_as_far_as_the_hard_limit_allows() {
        use rlimit::Resource;

        let (_, hard) = Resource::NOFILE.get().unwrap();
        let low = hard.min(256);
        Resource::NOFILE.set(low, hard).unwrap();

        raise_open_file_limit();

        let (soft, still_hard) = Resource::NOFILE.get().unwrap();
        assert_eq!(still_hard, hard, "硬上限不动");
        if cfg!(target_os = "linux") {
            assert_eq!(soft, hard);
        } else {
            assert!(soft > low || low == hard, "软上限应该抬上去了：{low} -> {soft}（硬上限 {hard}）");
        }
    }
}
