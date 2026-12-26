//! `i3t` 里经本机 RPC 做的命令：问节点程序（Core），或者请它去做，把结果说给人听。
//!
//! 这些命令不碰状态目录：谁能做什么由 Core 按调用者的账户决定（`[local]`），列在里面的普通用户不用提权。
//! 连不上 Core 时报错、说清楚是哪一种情况，不绕过它。只有 `status`、`routes`、`ping` 在没有人听本机 RPC 时再试一下
//! 老的状态接口：换了程序、节点还没有重启的那一段时间里照样看得到状态。

use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use i3t_lang::optional;
use i3t_lang::table::{Fields, Table};
use i3t_local::CallError;
use i3t_model::local::{
    CoreState, ErrorCode, Hosts, Identity, JoinParams, LiveStatus, LocalAllowParams, LocalDenyParams, LocalDenyResult, LocalEntry,
    PingParams, PingReport, Role, SetParams, SetResult, SettingChange, Settings, method,
};
use serde_json::Value;

use i3t_login::{self as login, CancelOutcome, Device, JoinUrl, Outcome, Request, browser};
use i3t_model::login::{ProblemCode, fingerprint};
use i3t_model::update::Version;
use i3t_proto::PublicKey;

use crate::session::{SERVICE_LOGS, Session, Target, describe, explain};
use crate::texts::texts;
use crate::{legacy, show};

/// 节点没有在运行时 `i3t status` 的退出码：和 LSB 说"服务没有在运行"的一样。连不上节点程序是 1，在运行是 0。
/// 脚本据此判断节点能不能用。
pub const NOT_RUNNING: u8 = 3;

/// 一般的调用最多等这么久。
const QUICK: Duration = Duration::from_secs(10);
/// `ping`：节点那边最多量 8 秒。
const PING_WAIT: Duration = Duration::from_secs(15);
/// 要节点停下再起来的（`set`、`restart`、`down`、`leave`）：它收拾要一两秒。
const CHANGE_WAIT: Duration = Duration::from_secs(30);
/// `join`：要连 controller、注册。
const JOIN_WAIT: Duration = Duration::from_secs(60);
/// 节点重启之后等它回到运行，最多这么久。
const SETTLE_WAIT: Duration = Duration::from_secs(20);
/// 节点自己停下（被吊销、出了错）到 Core 定下它在哪个阶段之间有一小段：`status` 正好问在这一段时最多等这么久。
const BETWEEN_WAIT: Duration = Duration::from_secs(5);

/// 最后一个没有本机 RPC 的版本。
const LAST_WITHOUT_RPC: Version = Version::new(0, 1, 34);

/// 连上 Core，给只有它做得了的命令用。没有人在听、老的状态接口却答了话时：它的版本没有本机 RPC 的，说正在运行的
/// 是老的节点；有的（新的 Core 没能开出本机接口，老的接口照常开着）说本机接口没有开出来、去看日志。
async fn open(target: &Target) -> anyhow::Result<Session> {
    if let Some(session) = target.connect().await? {
        return Ok(session);
    }
    match legacy::status(target.state_dir()).await {
        Ok(Some(live)) if is_old(&live.version) => Err(anyhow!(texts().core.old_node)),
        Ok(Some(live)) => Err(anyhow!((texts().core.no_interface)(&live.version, &target.endpoint().to_string(), SERVICE_LOGS))),
        _ => Err(target.absent()),
    }
}

/// 老的状态接口报的版本没有本机 RPC。读不懂的版本号当作老的：本机 RPC 之后的版本号都写得规矩。
fn is_old(version: &str) -> bool {
    version.parse::<Version>().map_or(true, |version| version <= LAST_WITHOUT_RPC)
}

/// `i3t status`：本机的配置、加入的网络，和节点现在的情况。
///
/// # Errors
///
/// 连不上节点程序，或者它回答不了。
pub async fn status(target: &Target) -> anyhow::Result<ExitCode> {
    let Some(mut session) = target.connect().await? else {
        let Some(live) = legacy::status(target.state_dir()).await? else { return Err(target.absent()) };
        show::from_old_node(target.state_dir(), &live);
        show::status(&live);
        return Ok(ExitCode::SUCCESS);
    };
    let identity: Identity = session.call(method::IDENTITY, Value::Null, QUICK).await?;
    // 配置有误时读不出设置：Core 停在 `config_error`，下面会说哪里不对。
    let settings = match session.try_call::<Settings>(method::SETTINGS, Value::Null, QUICK).await {
        Ok(settings) => Some(settings),
        Err(error) if error.code() == Some(ErrorCode::WrongState) => None,
        Err(error) => return Err(explain(error)),
    };
    show::local(target.state_dir(), &identity, settings.as_ref());
    let deadline = Instant::now() + BETWEEN_WAIT;
    loop {
        match session.try_call::<LiveStatus>(method::STATUS, Value::Null, QUICK).await {
            Ok(live) => {
                show::status(&live);
                return Ok(ExitCode::SUCCESS);
            }
            // 节点刚停下、Core 还没有定下它接下来在哪个阶段（它在收拾）：等一下再问，免得说不清。
            Err(CallError::Failed(failure))
                if failure.code == ErrorCode::WrongState && failure.state == Some(CoreState::Running) && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(CallError::Failed(failure)) if failure.code == ErrorCode::WrongState => {
                println!("\n{}", describe(&failure.state.unwrap_or_default()));
                return Ok(ExitCode::from(NOT_RUNNING));
            }
            Err(error) => return Err(explain(error)),
        }
    }
}

/// 运行着的节点现在的样子：本机 RPC 上问，没有人在听时问老的状态接口。
async fn live(target: &Target) -> anyhow::Result<LiveStatus> {
    match target.connect().await? {
        Some(mut session) => session.call(method::STATUS, Value::Null, QUICK).await,
        None => legacy::status(target.state_dir()).await?.ok_or_else(|| target.absent()),
    }
}

/// `i3t routes`：到各个对端的路由。
///
/// # Errors
///
/// 连不上节点程序，或者节点没有在运行。
pub async fn routes(target: &Target) -> anyhow::Result<ExitCode> {
    show::routes(&live(target).await?);
    Ok(ExitCode::SUCCESS)
}

/// `i3t ping`：在到另一个节点的连接上量往返。
///
/// # Errors
///
/// `peer` 里有节点名和地址中不会有的字符，连不上节点程序，或者节点没有在运行。
pub async fn ping(target: &Target, peer: &str, count: u32) -> anyhow::Result<ExitCode> {
    if peer.is_empty() || !peer.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)) {
        return Err(anyhow!((texts().core.bad_peer)(peer)));
    }
    let report: PingReport = match target.connect().await? {
        Some(mut session) => session.call(method::PING, PingParams { peer: peer.to_owned(), count }, PING_WAIT).await?,
        None => legacy::ping(target.state_dir(), peer, count).await?.ok_or_else(|| target.absent())?,
    };
    Ok(if show::ping(peer, &report) { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// `i3t join`：用注册令牌加入网络。
///
/// # Errors
///
/// 连不上节点程序，令牌不对，controller 拒绝或者连不上，或者这个节点已经加入了网络。
pub async fn join(target: &Target, token: &str, can_exit: bool, can_relay: bool) -> anyhow::Result<ExitCode> {
    let mut session = open(target).await?;
    let params = JoinParams { token: token.trim().to_owned(), can_relay, can_exit };
    let joined: Identity = session.call(method::JOIN, params, JOIN_WAIT).await?;
    report_joined(&mut session, joined).await;
    Ok(ExitCode::SUCCESS)
}

/// 加入之后说加入了哪个网络、节点叫什么、虚拟 IP，和节点接下来在做什么。
async fn report_joined(session: &mut Session, joined: Identity) {
    let t = &texts().ui;
    println!("{}", (t.joined)(joined.network.as_deref().unwrap_or_default()));
    let mut fields = Fields::new(2);
    fields.add(t.node, joined.node.unwrap_or_default());
    fields.add(t.fqdn, joined.fqdn.unwrap_or_default());
    fields.add(t.virtual_ip, optional(joined.virtual_ip));
    if let Ok(settings) = session.try_call::<Settings>(method::SETTINGS, Value::Null, QUICK).await {
        fields.add(t.config_file, settings.config_path);
    }
    fields.print();
    // 加入之前有人让它停着（`i3t down`）的，加入之后照样停着：说它停着，不说正在启动。
    match session.try_call::<CoreState>(method::STATE, Value::Null, QUICK).await {
        Ok(state @ CoreState::Down) => println!("{}", describe(&state)),
        _ => println!("{}", texts().core.joined_starting),
    }
}

/// `i3t login` 的选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LoginOptions {
    pub can_exit: bool,
    pub can_relay: bool,
    /// 打开系统浏览器。不打开时只显示网址和短码。
    pub browser: bool,
}

/// 按了 Ctrl-C 时的退出码：和被 SIGINT 结束的一样。
const INTERRUPTED: u8 = 130;

/// `i3t login`：经浏览器授权加入网络。向 controller 的入网地址申请，用户在浏览器里登录、批准，拿到绑定这台设备公钥的
/// 注册令牌，再请 Core 照常加入（和 `i3t join` 一样）。已经加入了网络的不会被改去别的网络。
///
/// # Errors
///
/// 入网地址不对，连不上节点程序或者入网地址，账户不是 operator，已经加入了网络，申请被拒绝、过期、在 controller 上取消，
/// 或者加入时 Core 出了错。
pub async fn login(target: &Target, controller: &str, options: LoginOptions) -> anyhow::Result<ExitCode> {
    let t = &texts().login;
    let url = JoinUrl::parse(controller).map_err(|problem| anyhow!((t.address)(problem)))?;
    // 等待时不占用本机 RPC。交给 Core 前重新握手，重新核对身份与状态。
    let (_, key) = login_session(target).await?;
    let device = Device::this_machine(key, &format!("i3t/{}", env!("CARGO_PKG_VERSION")));

    let mut start = {
        let (url, device) = (url.clone(), device.clone());
        tokio::task::spawn_blocking(move || Request::start(&url, &device))
    };
    let request = tokio::select! {
        biased;
        Ok(()) = tokio::signal::ctrl_c() => {
            let outcome = Request::cancel_pending(async { start.await.ok()?.ok() }).await;
            eprintln!("{}", cancellation(outcome));
            return Ok(ExitCode::from(INTERRUPTED));
        }
        result = &mut start => result?.map_err(|error| login_error(&url, error))?,
    };
    let mut fields = Fields::new(2);
    fields.add(t.controller, url.to_string());
    fields.add(t.device, format!("{} ({})", device.name, device.platform));
    fields.add(t.fingerprint, fingerprint(&device.public_key));
    fields.print();
    println!("\n{}\n\n    {}\n", (t.open)(&request.user_code), request.verification_uri_complete);
    println!("{}", (t.elsewhere)(&request.verification_uri, &request.user_code));
    let prepare = async {
        if options.browser {
            let address = request.verification_uri_complete.clone();
            if let Ok(Err(error)) = tokio::task::spawn_blocking(move || browser::open(&address)).await {
                println!("{}", (t.browser_failed)(&error.to_string()));
            }
        }
        let left = request.expires_at.saturating_duration_since(tokio::time::Instant::now());
        println!("{}", (t.waiting)(left.as_secs().div_ceil(60)));
        let approved = match request.wait().await {
            Ok(Outcome::Approved(approved)) => approved,
            Ok(Outcome::Denied) => return Err(anyhow!(t.denied)),
            Ok(Outcome::Expired) => return Err(anyhow!(t.expired)),
            Ok(Outcome::Cancelled) => return Err(anyhow!(t.cancelled)),
            Err(error) => return Err(withdraw(&request, login_error(&url, error)).await),
        };
        let session = match login_session(target).await {
            Ok((session, current)) if current == key => session,
            Ok(_) => return Err(withdraw(&request, anyhow!(t.key_changed)).await),
            Err(error) => return Err(withdraw(&request, error).await),
        };
        Ok((session, approved))
    };
    let (mut session, approved) = tokio::select! {
        biased;
        Ok(()) = tokio::signal::ctrl_c() => {
            eprintln!("{}", cancellation(request.cancel_bounded().await));
            return Ok(ExitCode::from(INTERRUPTED));
        }
        prepared = prepare => prepared?,
    };
    // RPC 超时也可能已经注册。只有 Core 明确中止注册才自动收回未用的授权。
    println!("{}", (t.approved)(&approved.network));
    let params = JoinParams { token: approved.token, can_relay: options.can_relay, can_exit: options.can_exit };
    let joined: Identity = tokio::select! {
        biased;
        result = session.try_call(method::JOIN, params, JOIN_WAIT) => match result {
            Ok(identity) => identity,
            Err(CallError::Failed(failure)) if failure.code == ErrorCode::EnrollAborted => {
                return Err(withdraw(&request, explain(CallError::Failed(failure))).await);
            }
            Err(error @ CallError::Failed(_)) => return Err(explain(error)),
            Err(error) => return Err(anyhow!("{}\n{}", explain(error), t.join_unconfirmed)),
        },
        Ok(()) = tokio::signal::ctrl_c() => {
            eprintln!("{}", t.join_unconfirmed);
            return Ok(ExitCode::from(INTERRUPTED));
        }
    };
    report_joined(&mut session, joined).await;
    Ok(ExitCode::SUCCESS)
}

async fn login_session(target: &Target) -> anyhow::Result<(Session, PublicKey)> {
    let t = &texts().login;
    let mut session = open(target).await?;
    if !session.welcome().role.allows(Role::Operator) {
        return Err(anyhow!(t.needs_operator));
    }
    let state: CoreState = session.call(method::STATE, Value::Null, QUICK).await?;
    let identity: Identity = session.call(method::IDENTITY, Value::Null, QUICK).await?;
    match state {
        // 被吊销、被拒绝的节点已经不在原来的网络里了，可以加入新的（和 `i3t join` 一样）。
        CoreState::Unjoined | CoreState::Revoked | CoreState::Rejected => {}
        CoreState::Running | CoreState::Down | CoreState::Backoff { .. } if identity.network.is_some() => {
            return Err(anyhow!((t.already_joined)(identity.network.as_deref().unwrap_or_default())));
        }
        other => return Err(anyhow!(describe(&other))),
    }
    let key = identity.public_key.parse().map_err(|_| anyhow!(t.bad_key))?;
    Ok((session, key))
}

/// 确定没有注册时收回批准。保留本机失败的原因，同时说明远端是否确认。
async fn withdraw(request: &Request, error: anyhow::Error) -> anyhow::Error {
    let result = cancellation(request.cancel_bounded().await);
    anyhow!("{error}\n{result}")
}

fn cancellation(outcome: CancelOutcome) -> &'static str {
    let t = &texts().login;
    match outcome {
        CancelOutcome::Cancelled => t.cancelled,
        CancelOutcome::Joined => t.registration_finished,
        CancelOutcome::Denied | CancelOutcome::Withdrawn => t.denied,
        CancelOutcome::Expired => t.expired,
        CancelOutcome::Unknown => t.cancel_unconfirmed,
    }
}

/// 申请、轮询出的错，按 `i3t` 的语言说。
fn login_error(url: &JoinUrl, error: login::Error) -> anyhow::Error {
    let t = &texts().login;
    let url = url.to_string();
    anyhow!(match error {
        login::Error::Unreachable(reason) => (t.unreachable)(&url, &reason),
        login::Error::Certificate(reason) => (t.certificate)(&url, &reason),
        login::Error::NotEnabled => (t.not_enabled)(&url),
        login::Error::Refused { problem, .. } if problem.code == ProblemCode::TooMany => t.too_many.to_owned(),
        login::Error::Refused { status, problem } => {
            (t.refused)(&if problem.message.is_empty() { format!("HTTP {status}") } else { problem.message })
        }
        login::Error::BadAnswer(reason) => (t.bad_answer)(&reason),
        login::Error::WaitTimeout => t.wait_timeout.to_owned(),
    })
}

/// `i3t set`：改本机的一项设置。节点在运行时它自己重启，使新的设置生效。
///
/// # Errors
///
/// 连不上节点程序，设置的名字或者值不对，或者写不进配置文件。
pub async fn set(target: &Target, setting: &str, value: &str) -> anyhow::Result<ExitCode> {
    let (t, core) = (&texts().ui, &texts().core);
    // 以前的声明，照收、不起作用：端口转发的目标由管理员打开。
    if setting == "can-forward" {
        println!("{}", t.forward_by_admin);
        return Ok(ExitCode::SUCCESS);
    }
    let mut session = open(target).await?;
    let params = SetParams { changes: vec![SettingChange { setting: setting.to_owned(), value: value.to_owned() }] };
    let deadline = Instant::now() + SETTLE_WAIT;
    let result: SetResult = loop {
        match session.try_call(method::SET, &params, CHANGE_WAIT).await {
            Ok(result) => break result,
            // 节点正在重启，可能是照 controller 定的换出口：等它起来再改。`exit-node off` 不能因为撞上这一下就不成。
            Err(CallError::Failed(failure))
                if failure.code == ErrorCode::WrongState
                    && matches!(failure.state, Some(CoreState::Starting | CoreState::Restarting { .. }))
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => return Err(explain(error)),
        }
    };
    println!("{}", (t.setting_set)(setting, value));
    if setting.starts_with("can-") && value == "on" {
        println!("{}", t.declare_hint);
    }
    if setting == "exit-control" && value == "on" {
        println!("{}", t.exit_control_hint);
    }
    if result.exit_control_off {
        println!("{}", t.exit_control_off);
    }
    if !result.restarted {
        println!("{}", core.set_later);
        return Ok(ExitCode::SUCCESS);
    }
    let settled = settle(&mut session).await?;
    if settled != CoreState::Running {
        return Ok(not_running(&settled));
    }
    println!("{}", core.set_restarted);
    // controller 给这个节点选了别的档位时，本机配置里的这一项暂时不起作用：说一声。两种写法（`low_footprint`、
    // `low-footprint`）是同一个档位。
    if setting == "profile"
        && let Ok(live) = session.try_call::<LiveStatus>(method::STATUS, Value::Null, QUICK).await
        && let Some(chosen) = live.performance.map(|performance| performance.profile)
        && value.parse::<i3t_model::netmap::Profile>().ok() != Some(chosen)
    {
        println!("{}", (t.profile_chosen)(chosen.spelling()));
    }
    Ok(ExitCode::SUCCESS)
}

/// 节点重启之后等它定下来：回到运行，或者停在别的阶段（没起来、配置有误……）。等太久时返回当时的阶段。
async fn settle(session: &mut Session) -> anyhow::Result<CoreState> {
    let deadline = Instant::now() + SETTLE_WAIT;
    loop {
        let state: CoreState = session.call(method::STATE, Value::Null, QUICK).await?;
        let moving = matches!(state, CoreState::Starting | CoreState::Restarting { .. } | CoreState::Joining);
        if !moving || Instant::now() >= deadline {
            return Ok(state);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 该回到运行的节点停在了别的阶段：说它怎么了。还在起来的不算失败。
fn not_running(state: &CoreState) -> ExitCode {
    eprintln!("{}", describe(state));
    if matches!(state, CoreState::Starting | CoreState::Restarting { .. }) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// `i3t key`：节点的公钥。
///
/// # Errors
///
/// 连不上节点程序。
pub async fn key(target: &Target) -> anyhow::Result<ExitCode> {
    let identity: Identity = open(target).await?.call(method::IDENTITY, Value::Null, QUICK).await?;
    println!("{}", identity.public_key);
    Ok(ExitCode::SUCCESS)
}

/// `i3t restart`：让节点在进程内重启，重读配置。
///
/// # Errors
///
/// 连不上节点程序，或者它正在启动、重启。
pub async fn restart(target: &Target) -> anyhow::Result<ExitCode> {
    let mut session = open(target).await?;
    let _: Value = session.call(method::RESTART, Value::Null, CHANGE_WAIT).await?;
    let settled = settle(&mut session).await?;
    if settled != CoreState::Running {
        return Ok(not_running(&settled));
    }
    println!("{}", texts().core.restarted);
    Ok(ExitCode::SUCCESS)
}

/// `i3t down`：让节点停下，节点程序留着。重启进程之后还是停着。
///
/// # Errors
///
/// 连不上节点程序，或者它正在启动、重启。
pub async fn down(target: &Target) -> anyhow::Result<ExitCode> {
    let _: Value = open(target).await?.call(method::DOWN, Value::Null, CHANGE_WAIT).await?;
    println!("{}", texts().core.went_down);
    Ok(ExitCode::SUCCESS)
}

/// `i3t up`：让停着的节点运行起来。
///
/// # Errors
///
/// 连不上节点程序，或者它正在启动、重启。
pub async fn up(target: &Target) -> anyhow::Result<ExitCode> {
    let mut session = open(target).await?;
    let _: Value = session.call(method::UP, Value::Null, CHANGE_WAIT).await?;
    let settled = settle(&mut session).await?;
    if settled != CoreState::Running {
        return Ok(not_running(&settled));
    }
    println!("{}", texts().core.is_up);
    Ok(ExitCode::SUCCESS)
}

/// `i3t leave`：离开网络。密钥留着；controller 上的这个节点要由管理员删。
///
/// # Errors
///
/// 连不上节点程序，或者它正在启动、重启。
pub async fn leave(target: &Target) -> anyhow::Result<ExitCode> {
    let _: Value = open(target).await?.call(method::LEAVE, Value::Null, CHANGE_WAIT).await?;
    println!("{}", texts().core.left);
    Ok(ExitCode::SUCCESS)
}

/// `i3t hosts`：网络里各个节点的 hosts 条目，带起止标记的一整块。没有加入网络时报错。
///
/// # Errors
///
/// 连不上节点程序，或者还没有加入网络。
pub async fn hosts_block(target: &Target) -> anyhow::Result<String> {
    let hosts: Hosts = open(target).await?.call(method::HOSTS, Value::Null, QUICK).await?;
    if hosts.block.is_empty() {
        return Err(anyhow!(texts().ui.not_joined));
    }
    Ok(hosts.block)
}

/// 本机的设置现在的值：写内核参数的 `i3t tune` 要知道节点的端口。
///
/// # Errors
///
/// 连不上节点程序，或者配置有误、读不出来。
pub async fn settings(target: &Target) -> anyhow::Result<Settings> {
    open(target).await?.call(method::SETTINGS, Value::Null, QUICK).await
}

/// 给 `i3t network status` 用的：加入的网络，和节点现在的样子（没有在运行时没有）。
///
/// # Errors
///
/// 连不上节点程序。
pub async fn network(target: &Target) -> anyhow::Result<(Identity, Option<LiveStatus>)> {
    let Some(mut session) = target.connect().await? else {
        // 老的节点：只有它报的状态。
        let live = legacy::status(target.state_dir()).await?.ok_or_else(|| target.absent())?;
        return Ok((Identity::default(), Some(live)));
    };
    let identity = session.call(method::IDENTITY, Value::Null, QUICK).await?;
    let live = match session.try_call(method::STATUS, Value::Null, QUICK).await {
        Ok(live) => Some(live),
        Err(error) if error.code() == Some(ErrorCode::WrongState) => None,
        Err(error) => return Err(explain(error)),
    };
    Ok((identity, live))
}

/// 角色在配置文件和命令行上的写法。
fn role_name(role: Role) -> &'static str {
    match role {
        Role::Reader => "reader",
        Role::Operator => "operator",
        Role::Admin => "admin",
        Role::Unknown => "unknown",
    }
}

/// `i3t local allow`：让一个账户（或者一个组的成员）使用本机 RPC。立刻生效。
///
/// # Errors
///
/// 连不上节点程序，调用者不是管理员，或者这台机器上找不到这个账户。
pub async fn local_allow(target: &Target, account: &str, operator: bool) -> anyhow::Result<ExitCode> {
    let role = if operator { Role::Operator } else { Role::Reader };
    let params = LocalAllowParams { account: account.to_owned(), role };
    let _: Value = open(target).await?.call(method::LOCAL_ALLOW, params, QUICK).await?;
    println!("{}", (texts().local.allowed)(account, role_name(role)));
    Ok(ExitCode::SUCCESS)
}

/// `i3t local deny`：不再让一个账户使用本机 RPC。立刻生效，已经连着的连接保持到断开。
///
/// # Errors
///
/// 连不上节点程序，或者调用者不是管理员。
pub async fn local_deny(target: &Target, account: &str) -> anyhow::Result<ExitCode> {
    let t = &texts().local;
    let params = LocalDenyParams { account: account.to_owned() };
    let result: LocalDenyResult = open(target).await?.call(method::LOCAL_DENY, params, QUICK).await?;
    println!("{}", if result.removed { (t.denied)(account) } else { (t.not_listed)(account) });
    Ok(ExitCode::SUCCESS)
}

/// `i3t local list`：哪些账户获准使用本机 RPC。
///
/// # Errors
///
/// 连不上节点程序，或者调用者不是管理员。
pub async fn local_list(target: &Target) -> anyhow::Result<ExitCode> {
    let t = &texts().local;
    let entries: Vec<LocalEntry> = open(target).await?.call(method::LOCAL_LIST, Value::Null, QUICK).await?;
    println!("{}", t.always);
    if entries.is_empty() {
        println!("{}", t.empty);
    } else {
        let mut table = Table::new(&t.header);
        for entry in entries {
            let resolved = entry.resolved.unwrap_or_else(|| t.unresolvable.to_owned());
            table.row(vec![entry.account, role_name(entry.role).to_owned(), resolved]);
        }
        table.print();
    }
    println!("{}: {}", t.endpoint, target.endpoint());
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::{CancelOutcome, cancellation, is_old, texts};

    #[test]
    fn stopping_locally_is_distinct_from_cancellation_and_registration() {
        let t = &texts().login;
        assert_eq!(cancellation(CancelOutcome::Cancelled), t.cancelled);
        assert_eq!(cancellation(CancelOutcome::Unknown), t.cancel_unconfirmed);
        assert_eq!(cancellation(CancelOutcome::Joined), t.registration_finished);
        assert_ne!(t.cancel_unconfirmed, t.cancelled);
        assert_ne!(t.registration_finished, t.cancelled);
    }

    #[test]
    fn only_versions_before_the_local_rpc_are_old_nodes() {
        assert!(is_old("0.1.34"));
        assert!(is_old("0.1.9"));
        assert!(is_old("not a version"), "读不懂的版本号当作老的");
        assert!(!is_old("0.1.35"));
        assert!(!is_old("0.2.0-rc.1"));
    }
}
