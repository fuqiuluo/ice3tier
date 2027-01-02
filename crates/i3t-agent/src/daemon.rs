//! Core：一直在的节点进程，`i3t run` 做的事。
//!
//! 进程一启动就开着本机 RPC，节点有没有加入网络、配置对不对都一样。对节点的操作都由它做：命令行和桌面程序是它的
//! 客户端，经本机 RPC 请它加入网络、改设置、重启，自己不碰状态目录（`docs/design/core-service.md`）。
//!
//! ```text
//! Core 的运行时（一个线程，进程活多久它活多久）
//!   ├─ 本机 RPC：握手、授权、订阅；只读的方法当场答
//!   └─ 看护节点的循环（本模块）：一次做一件要改东西的事
//!        └─ 节点的线程和它的运行时：连 controller、虚拟网卡、转发。可以停下、丢掉，按新的配置重新建
//! ```
//!
//! 看护的循环每一轮先看该做什么（[`Core::plan`]）：
//!
//! - 配置读不出来或者不合法：停在 `config_error`，等人修好。
//! - 浏览器入网的结果待确认：只向原 controller 核对这次注册，暂时连不上就退避重试。
//! - 还没有加入网络：停在 `unjoined`，等 `join`（带了 `--join-token-file` 时自己去加入）。
//! - 有人让它停下：停在 `down`，等 `up`。
//! - controller 吊销或者不认识这个节点：停在 `revoked`、`rejected`，等重新加入或者离开。
//! - 别的都没有：把节点运行起来（`starting`，然后 `running`）。起不来时停在 `backoff`，过一会儿再试。
//!
//! 进程只在三种情况下退出：被要求停止；更新换了程序文件（请服务管理器拉起新的）；崩溃。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use i3t_local::Endpoint;
use i3t_model::Netmap;
use i3t_model::control::ExitProblem;
use i3t_model::local::{
    CoreState, ErrorCode, Hosts, Identity, JoinParams, LiveStatus, LocalAllowParams, LocalDenyParams, LocalDenyResult, LocalEntry,
    NetmapSummary, PingReport, RestartReason, Role, SetParams, SetResult, Settings, Supervisor, method, timestamp,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::assigned::{self, Follower, Verdict};
use crate::config::{Change, Config, InvalidConfig, LocalAccess, Setting};
use crate::join::{self, JoinOptions, JoinRefusal};
use crate::local::{self, Access, Account, Asked, Backend, LogHub, Refusal, Rpc};
use crate::node::{self, Outcome, Source, Start, StopError, UpdateStartup};
use crate::ping;
use crate::program::Program;
use crate::runtime::Runtime;
use crate::state::StateDir;
use crate::status::live_status;
use crate::texts::Texts;
use crate::vnet::{ExitLock, Locked, Obstacle, selectable};

/// 节点没能起来时，第一次隔多久再试；之后每次翻倍。
const FIRST_RETRY: Duration = Duration::from_secs(1);
/// 最长隔这么久。
const LONGEST_RETRY: Duration = Duration::from_secs(60);
/// 节点运行了这么久才停下，下次没起来时从 [`FIRST_RETRY`] 重新算。
const SETTLED: Duration = Duration::from_secs(30);
/// 丢掉节点的运行时最多等这么久：还在跑的阻塞任务（比如正在执行的系统命令）超过它就不等了。
const TEARDOWN: Duration = Duration::from_secs(5);

/// Core 怎么开。
pub struct Setup {
    pub state: StateDir,
    pub source: Source,
    pub program: Program,
    /// 谁在看护这个进程（退出之后谁把它拉起来），本机 RPC 告诉客户端；终端里运行时没有。
    pub supervisor: Option<Supervisor>,
    /// `--join-token-file` 给的注册令牌：只在从没加入过时用它加入。启动时已经加入过的话不用它，被吊销、离开之后也不用。
    pub join_token: Option<String>,
    /// 按工作线程数建节点的运行时。
    pub runtime: fn(usize) -> std::io::Result<tokio::runtime::Runtime>,
    /// 每读到一份合法的配置调用一次：日志的级别跟着配置走。
    pub on_config: Box<dyn Fn(&Config) + Send + Sync>,
    /// 日志的集散处，订阅 `log` 用；没有时不支持订阅日志。
    pub logs: Option<Arc<LogHub>>,
}

/// 运行 Core，直到 `shutdown` 完成，或者更新换了程序文件、要换一个进程。
///
/// 要在一个单线程的运行时上调用：本机 RPC 和看护节点的循环都跑在它上面，节点另有自己的线程和运行时。
///
/// # Errors
///
/// 同一个状态目录已经有另一个 Core 在运行。别的问题（没加入、配置有误、端口被占）都不算错：Core 停在对应的阶段。
pub async fn run(setup: Setup, shutdown: impl Future<Output = ()>) -> anyhow::Result<Outcome> {
    let Setup { state, source, program, supervisor, join_token, runtime, on_config, logs } = setup;
    let _network_lease = state.network_lease()?;
    // 密钥在 Core 第一次启动时生成：没加入时也有公钥可看，加入时用的就是它。
    if let Err(error) = state.key_or_generate() {
        tracing::error!("无法读取或生成节点密钥：{error:#}");
    }
    let (core, states) = watch::channel(CoreState::Starting);
    let (commands, asked) = mpsc::channel(16);
    let version = program.version.to_string();
    let shared = Arc::new(Shared {
        state,
        source,
        program,
        core,
        live: Mutex::default(),
        commands,
        updates: Arc::default(),
        exit_problem: watch::Sender::default(),
    });
    let rpc = match Rpc::start(&Endpoint::of(shared.state.path()), Front(Arc::clone(&shared)), version, supervisor, states, logs) {
        Ok(rpc) => Some(rpc),
        Err(error) if error.is::<local::AlreadyServed>() => return Err(error),
        Err(error) => {
            tracing::error!("本机接口启动失败，i3t 的各个命令和桌面程序将无法与节点交互：{error:#}");
            None
        }
    };
    // 使用公司出口时，Core 重启不能等到节点上线才保护。down、吊销、退避时也可能一直没有 TUN。
    let restore = shared.clone();
    if let Err(error) = tokio::task::spawn_blocking(move || {
        crate::vnet::restore_client(&restore.state)?;
        crate::vnet::resume_switch(&restore.state, || restore.netmap())
    })
    .await?
    {
        tracing::error!(%error, "无法完整恢复公司出口的直出阻断，将持续重试");
    }
    let guard = tokio::spawn(crate::vnet::watch_client());
    let mut keeper = Core {
        shared: Arc::clone(&shared),
        rpc,
        asked,
        runtime,
        on_config,
        join_token,
        next_join: None,
        verdict: None,
        local: None,
        failure: None,
        delay: FIRST_RETRY,
        exit_control: false,
        followed: None,
    };
    tokio::pin!(shutdown);
    let outcome = keeper.keep(shutdown).await;
    guard.abort();
    tracing::info!("节点程序停止");
    // 订阅了 `state` 的先看到这个阶段，然后每条连接收到 `bye`。
    keeper.set_state(match outcome {
        Outcome::Restart => CoreState::Restarting { reason: RestartReason::Update },
        Outcome::Stopped => CoreState::Stopping,
    });
    if let Some(rpc) = keeper.rpc.take() {
        rpc.stop().await;
    }
    Ok(outcome)
}

/// 本机 RPC 和看护的循环共用的东西。
struct Shared {
    state: StateDir,
    source: Source,
    program: Program,
    core: watch::Sender<CoreState>,
    /// 运行着的节点；没有在运行时是空的。
    live: Mutex<Option<Live>>,
    /// 要改东西的调用交给看护的循环。
    commands: mpsc::Sender<Command>,
    /// 更新的启动检查：一个进程做一次，节点在进程内重启时沿用。
    updates: Arc<UpdateStartup>,
    /// controller 定的出口为什么没有照着做（[`Core::follow`]）。节点上报它，`settings` 里也有。
    exit_problem: watch::Sender<Option<ExitProblem>>,
}

/// 运行着的节点：它自己，和它的运行时。问它的事在它的运行时上做，运行时没了就算没问到。
#[derive(Clone)]
struct Live {
    runtime: Arc<Runtime>,
    handle: tokio::runtime::Handle,
}

/// 在预检和安装保护期间，控制连接、授权或管理员的选择都可能变化。
/// 只要求原来的指令仍然有效，普通节点上下线和分流表更新不影响它。
struct AssignmentCheck {
    assigned: i3t_model::netmap::ExitAssignment,
    revision: u64,
    tag: String,
    link: Option<watch::Receiver<crate::control::LinkState>>,
}

impl AssignmentCheck {
    fn current(&self, map: &Netmap, consent: bool) -> bool {
        consent
            && self
                .link
                .as_ref()
                .is_none_or(|link| *link.borrow() == crate::control::LinkState::Online && matches!(link.has_changed(), Ok(false)))
            && map.internet.assigned == Some(self.assigned)
            && map.internet.revision == self.revision
            && map.internet.tag == self.tag
    }
}

/// 一次要改东西的调用，和把结果送回去的地方。
struct Command {
    asked: Asked,
    reply: oneshot::Sender<Result<Value, Refusal>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 结果写成应答里的 `value`。
fn value<T: Serialize>(result: &T, t: &Texts) -> Result<Value, Refusal> {
    serde_json::to_value(result).map_err(|error| internal(t, &error))
}

fn internal(t: &Texts, error: &dyn std::fmt::Display) -> Refusal {
    (ErrorCode::Internal, (t.rpc.internal)(&error.to_string()))
}

fn bad_request(t: &Texts, detail: &dyn std::fmt::Display) -> Refusal {
    (ErrorCode::BadRequest, (t.rpc.bad_request)(&detail.to_string()))
}

fn wrong_state(t: &Texts, method: &str, state: &CoreState) -> Refusal {
    (ErrorCode::WrongState, (t.rpc.wrong_state)(method, state.spelling()))
}

/// 一个方法在 Core 现在的阶段能不能做：`docs/design/core-service.md` 第 4.3 节的那张表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// 做。
    Go,
    /// 已经是那样了：什么也不做，照样回成功。
    Nothing,
    /// 这个阶段做不了。
    WrongState,
    /// 已经加入了网络。
    AlreadyJoined,
}

/// `fixed` 是静态模式：netmap 来自文件，没有 controller，谈不上加入和离开。
fn gate(method: &str, state: &CoreState, fixed: bool) -> Gate {
    use CoreState::{Backoff, ConfigError, Down, Joining, Rejected, Restarting, Revoked, Running, Starting, Stopping, Unjoined, Unknown};
    let moving = matches!(state, Starting | Restarting { .. } | Joining | Stopping | Unknown);
    let broken = matches!(state, ConfigError { .. });
    match method {
        method::SETTINGS | method::LOCAL_LIST | method::LOCAL_ALLOW | method::LOCAL_DENY if broken => Gate::WrongState,
        method::SET | method::RESTART | method::DOWN | method::UP | method::JOIN | method::LEAVE if moving => Gate::WrongState,
        method::DOWN if matches!(state, Down) => Gate::Nothing,
        method::UP if !matches!(state, Down) => Gate::Nothing,
        method::JOIN | method::LEAVE if fixed || broken => Gate::WrongState,
        method::JOIN => match state {
            Unjoined | Revoked | Rejected => Gate::Go,
            Running | Down | Backoff { .. } => Gate::AlreadyJoined,
            _ => Gate::WrongState,
        },
        method::LEAVE if matches!(state, Unjoined) => Gate::Nothing,
        _ => Gate::Go,
    }
}

/// 本机 RPC 问 Core 的地方。只读的当场答；要改东西的交给看护的循环，一次做一件。
struct Front(Arc<Shared>);

impl Backend for Front {
    fn status(&self) -> Option<LiveStatus> {
        lock(&self.0.live).as_ref().map(|live| live_status(&live.runtime))
    }

    fn ping(&self, peer: String, count: u32) -> impl Future<Output = Option<PingReport>> + Send + 'static {
        let live = lock(&self.0.live).clone();
        async move {
            let Live { runtime, handle } = live?;
            // 在节点的运行时上量：节点重启、运行时没了的时候这个任务随之取消。
            handle.spawn(async move { ping::ping(&runtime, &peer, count).await }).await.ok()
        }
    }

    fn ask(&self, asked: Asked) -> impl Future<Output = Result<Value, Refusal>> + Send + 'static {
        let shared = Arc::clone(&self.0);
        async move {
            let t = asked.t;
            let state = shared.core.borrow().clone();
            let reading = matches!(asked.method.as_str(), method::IDENTITY | method::SETTINGS | method::HOSTS | method::LOCAL_LIST);
            if reading && gate(&asked.method, &state, shared.fixed()) == Gate::WrongState {
                return Err(wrong_state(t, &asked.method, &state));
            }
            match asked.method.as_str() {
                method::IDENTITY => value(&shared.identity().map_err(|error| internal(t, &format!("{error:#}")))?, t),
                method::SETTINGS => {
                    let settings = tokio::task::spawn_blocking(move || shared.settings()).await.map_err(|error| internal(t, &error))?;
                    value(&settings.map_err(|error| internal(t, &format!("{error:#}")))?, t)
                }
                method::HOSTS => value(&shared.hosts().map_err(|error| internal(t, &format!("{error:#}")))?, t),
                method::LOCAL_LIST => {
                    // 按名字找账户可能要问目录服务（LDAP 之类），慢：放到阻塞线程上，不卡住别的连接。
                    let listed = tokio::task::spawn_blocking(move || shared.listed()).await.map_err(|error| internal(t, &error))?;
                    value(&listed.map_err(|error| internal(t, &format!("{error:#}")))?, t)
                }
                _ => {
                    // 看护的循环不在了：Core 正在停止。
                    let gone = |method: &str| wrong_state(t, method, &CoreState::Stopping);
                    let name = asked.method.clone();
                    let (reply, answer) = oneshot::channel();
                    shared.commands.send(Command { asked, reply }).await.map_err(|_| gone(&name))?;
                    answer.await.map_err(|_| gone(&name))?
                }
            }
        }
    }
}

impl Shared {
    fn fixed(&self) -> bool {
        matches!(self.source, Source::Static(_))
    }

    /// 手上那份 netmap：加入网络之后 controller 给的，或者静态模式下文件里的。没有加入时没有。
    fn netmap(&self) -> anyhow::Result<Option<Netmap>> {
        match &self.source {
            Source::Controller if self.state.pending_enrollment()?.is_some() || self.state.controller()?.is_none() => Ok(None),
            Source::Controller => self.state.netmap(),
            Source::Static(path) => node::read_static(path).map(Some),
        }
    }

    /// 节点是谁、在哪个网络。读不出的部分（文件坏了：Core 这时停在 `backoff`，`status` 要说得出原因）记一条警告、
    /// 当作没有，能读的照样给。
    fn identity(&self) -> anyhow::Result<Identity> {
        fn readable<T>(what: &str, read: anyhow::Result<Option<T>>) -> Option<T> {
            read.unwrap_or_else(|error| {
                tracing::warn!("读不出{what}：{error:#}");
                None
            })
        }
        let public_key = readable("节点密钥", self.state.key()).map(|key| key.public().to_string()).unwrap_or_default();
        // controller.json 和 netmap.json 分开写。恢复完成前，不能凭其中一份向客户端宣告入网。
        if !self.fixed() && self.state.pending_enrollment()?.is_some() {
            return Ok(Identity { public_key, ..Identity::default() });
        }
        let controller = match self.source {
            Source::Controller => readable("controller 的记录", self.state.controller()).map(|controller| controller.address),
            Source::Static(_) => None,
        };
        let Some(netmap) = readable("netmap", self.netmap()) else { return Ok(Identity { public_key, controller, ..Identity::default() }) };
        Ok(Identity {
            public_key,
            controller,
            network: Some(netmap.network.name.clone()),
            network_cidr: Some(netmap.network.cidr),
            node: Some(netmap.me.name.clone()),
            fqdn: Some(format!("{}.{}", netmap.me.name, netmap.network.domain)),
            virtual_ip: Some(netmap.me.virtual_ip),
            netmap: Some(NetmapSummary { version: netmap.version, peers: netmap.peers.len(), relays: netmap.relays.len() }),
        })
    }

    fn settings(&self) -> anyhow::Result<Settings> {
        let path = self.state.config_path();
        let (config, exit) = crate::vnet::client_status(&self.state)?;
        let map = self.netmap().ok().flatten();
        let exit_dns = match (map.as_ref(), config.network.exit_node) {
            (Some(map), Some(id)) => map.exit_dns(id, config.network.exit_dns),
            _ => config.network.exit_dns,
        };
        let gateway = crate::vnet::gateway_status();
        let assigned = map.as_ref().filter(|_| config.network.exit_control).and_then(|map| map.internet.assigned);
        let authorization = match (map.as_ref(), config.network.exit_node) {
            (Some(m), Some(id)) if m.internet.gateways.contains(&id) => "granted",
            (Some(m), Some(_)) if m.version != 0 || self.fixed() => "revoked",
            _ => "unknown",
        };
        Ok(Settings {
            port: config.port,
            can_exit: config.declare.exit,
            can_relay: config.declare.relay,
            relay_address: config.declare.relay_address,
            throughput_tests: config.tests.throughput,
            profile: config.performance.profile.spelling().to_owned(),
            network: config.network.enabled,
            exit_node: config.network.exit_node.map(i3t_proto::NodeId::get),
            exit_dns,
            exit_supported: crate::vnet::EXIT_SUPPORTED,
            exit_guard: exit.guard,
            exit_mode: config.network.exit_mode.as_str().to_owned(),
            exit_allow_lan: config.network.exit_allow_lan,
            exit_routed: authorization == "granted" && exit.routed,
            exit_phase: exit.phase,
            exit_error: exit.failure.or_else(|| {
                if !self.fixed() && (authorization == "revoked" || config.declare.exit) { self.state.exit_restore_error() } else { None }
            }),
            exit_subnets: exit.scope.subnets.iter().map(ToString::to_string).collect(),
            exit_domains: exit.scope.domains,
            exit_authorization: authorization.to_owned(),
            gateway_phase: gateway.phase.to_owned(),
            gateway_wan: gateway.wan,
            gateway_subnets: gateway.subnets.iter().map(ToString::to_string).collect(),
            exit_candidates: map.as_ref().map(|map| map.exit_candidates().map(i3t_proto::NodeId::get).collect()).unwrap_or_default(),
            exit_offline: map
                .as_ref()
                .map(|map| map.exit_candidates().filter(|id| map.exit_offline(*id)).map(i3t_proto::NodeId::get).collect())
                .unwrap_or_default(),
            exit_control: config.network.exit_control,
            exit_assigned: assigned,
            exit_problem: assigned.and_then(|_| *self.exit_problem.borrow()),
            gateway_interface: map
                .as_ref()
                .and_then(|m| m.me.exit.as_ref()?.internet_interface.clone())
                .or_else(|| config.gateway.map(|g| g.interface)),
            firewall: config.network.firewall,
            mtu: config.network.mtu,
            offload: config.network.offload,
            lane_pool: Some(config.lane.pool),
            down: self.state.is_down()?,
            config_path: path.display().to_string(),
        })
    }

    /// controller 定的出口和本机现在的样子比，该怎么办。
    fn judge(&self) -> anyhow::Result<Option<(Verdict, AssignmentCheck)>> {
        let network = Config::load(&self.state.config_path())?.network;
        if !network.exit_control {
            return Ok(None);
        }
        let runtime = Arc::clone(&lock(&self.live).as_ref().context("node stopped")?.runtime);
        let mut link = runtime.link.clone();
        if let Some(link) = &mut link {
            anyhow::ensure!(*link.borrow_and_update() == crate::control::LinkState::Online, "controller offline");
        }
        // 和 Follower 看同一条快照流。磁盘的戳和正文分两次写，中间读到的重连占位不能当成撤销。
        // 真正改配置前还要由 exit_map 核对磁盘上的最新授权。
        let map = Arc::clone(&runtime.netmap.borrow());
        let Some(assigned) = map.internet.assigned else { return Ok(None) };
        let verdict = assigned::judge(assigned, &network, &map, crate::vnet::unsettled(&self.state));
        let check = AssignmentCheck { assigned, revision: map.internet.revision, tag: map.internet.tag.clone(), link };
        Ok(Some((verdict, check)))
    }

    fn exit_map(&self, check: Option<&AssignmentCheck>) -> anyhow::Result<Option<Netmap>> {
        let map = self.netmap()?;
        if let Some(check) = check {
            let consent = Config::load(&self.state.config_path())?.network.exit_control;
            anyhow::ensure!(
                map.as_ref().is_some_and(|map| check.current(map, consent)),
                "controller exit assignment changed before commit"
            );
        }
        Ok(map)
    }

    fn hosts(&self) -> anyhow::Result<Hosts> {
        let block = self.netmap()?.map(|netmap| i3t_vnet::names::hosts_block(&crate::vnet::names_of(&netmap))).unwrap_or_default();
        Ok(Hosts { block })
    }

    /// `[local]` 的每一项，和它现在解析成的账户。
    fn listed(&self) -> anyhow::Result<Vec<LocalEntry>> {
        let config = Config::load(&self.state.config_path())?;
        let entries = [(Role::Operator, &config.local.operators), (Role::Reader, &config.local.readers)];
        Ok(entries
            .into_iter()
            .flat_map(|(role, list)| list.iter().map(move |entry| (role, entry)))
            .map(|(role, entry)| LocalEntry {
                account: entry.clone(),
                role,
                resolved: entry.parse::<Account>().ok().and_then(|account| local::resolve(&account).ok().flatten()),
            })
            .collect())
    }
}

/// 其他消息打断等待时，仍在原定时间重试。错过多轮时只补一次。
fn switch_retries() -> tokio::time::Interval {
    let period = Duration::from_secs(5);
    let mut retry = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    retry
}

/// 看护节点的循环。
struct Core {
    shared: Arc<Shared>,
    rpc: Option<Rpc<Front>>,
    asked: mpsc::Receiver<Command>,
    runtime: fn(usize) -> std::io::Result<tokio::runtime::Runtime>,
    on_config: Box<dyn Fn(&Config) + Send + Sync>,
    join_token: Option<String>,
    /// 用 `--join-token-file` 的令牌上次没加入成，下次什么时候再试。记在这里而不是 [`Core::hold`] 里：改设置、重启这些
    /// 调用让它重新进入时照样等到点，不会马上再去连 controller。
    next_join: Option<tokio::time::Instant>,
    /// controller 对这个节点的裁决（`revoked`、`rejected`）：重新加入、离开或者有人要它重试之前一直算数。
    verdict: Option<CoreState>,
    /// 这一轮读到的 `[local]`，还没按名字找成账户（[`Core::resolve_access`]）。
    local: Option<LocalAccess>,
    /// 节点上次为什么没起来；下一轮据此停在 `backoff`。
    failure: Option<String>,
    /// 下一次没起来时隔多久再试。
    delay: Duration,
    /// 这一轮读到的配置允许 controller 选出口。
    exit_control: bool,
    /// 上一次照着 controller 定的改了出口是什么时候。
    followed: Option<Instant>,
}

/// 这一轮做什么。
enum Plan {
    /// 注册请求可能已经在 controller 提交，先确认结果，不能按未入网处理。
    Resolve(join::PendingEnrollment),
    /// 节点不运行，Core 停在这个阶段等。
    Hold(CoreState),
    /// 把节点运行起来，用这么多工作线程。
    Run(usize),
}

/// 一轮之后。
enum Step {
    /// 再看一遍该做什么。
    Again,
    /// 进程该退出了。
    Exit(Outcome),
}

/// 处理完一次调用之后。
enum Flow {
    /// 接着等。
    Keep,
    /// 情况变了，再看一遍该做什么。节点原来在运行的话，这时已经停下了。
    Again,
    /// 进程该退出了。
    Exit(Outcome),
}

/// `set` 写了什么。
enum Applied {
    /// 什么也没改（只有不再起作用的 `can-forward`）。
    Nothing,
    /// 写进了配置文件。`switched_off`：其中关掉了虚拟网卡或者防火墙。`control_off`：controller 本来可以选出口，这次收回了。
    Changed { switched_off: bool, exit_off: bool, control_off: bool },
}

/// 一个正在运行（或者正在起来）的节点。
struct Node {
    stop: Option<oneshot::Sender<()>>,
    done: oneshot::Receiver<anyhow::Result<Outcome>>,
    /// 它已经停下了，结果也取走了。
    ended: bool,
}

type Shutdown<'a, S> = Pin<&'a mut S>;

impl Core {
    fn set_state(&self, next: CoreState) {
        self.shared.core.send_if_modified(|state| {
            if *state == next {
                return false;
            }
            tracing::info!(from = state.spelling(), to = next.spelling(), "节点程序进入新的阶段");
            *state = next;
            true
        });
    }

    fn set_access(&self, access: Access) {
        if let Some(rpc) = &self.rpc {
            rpc.set_access(access);
        }
    }

    async fn keep<S: Future<Output = ()>>(&mut self, mut shutdown: Shutdown<'_, S>) -> Outcome {
        loop {
            let plan = self.plan();
            self.resolve_access().await;
            let step = match plan {
                Plan::Resolve(pending) => self.resolve_enrollment(pending, shutdown.as_mut()).await,
                Plan::Hold(held) => {
                    self.set_state(held.clone());
                    self.hold(&held, shutdown.as_mut()).await
                }
                Plan::Run(threads) => self.run_node(threads, shutdown.as_mut()).await,
            };
            if let Step::Exit(outcome) = step {
                return outcome;
            }
        }
    }

    // 只由 Core 事件循环重试提交。节点仍能连接控制器以取得新授权，旧的转发开关一直关闭。
    async fn retry_switch(&self) -> bool {
        if !crate::vnet::switch_pending() {
            return false;
        }
        let shared = self.shared.clone();
        tokio::task::spawn_blocking(move || crate::vnet::resume_switch(&shared.state, || shared.netmap())).await.is_ok_and(|r| r.is_ok())
    }

    /// 看状态目录里现在的样子，定这一轮做什么。
    fn plan(&mut self) -> Plan {
        if let Some(message) = self.failure.take() {
            return Plan::Hold(self.backoff(message));
        }
        let state = &self.shared.state;
        let config = match Config::load(&state.config_path()) {
            Ok(config) => config,
            Err(error) => return Plan::Hold(self.unusable(&error)),
        };
        (self.on_config)(&config);
        self.local = Some(config.local.clone());
        self.exit_control = config.network.exit_control;
        if !self.exit_control {
            self.note_exit_problem(None);
        }
        if !self.shared.fixed() {
            match state.pending_enrollment() {
                Ok(Some(pending)) => return Plan::Resolve(pending),
                Err(error) => return Plan::Hold(self.backoff(format!("{error:#}"))),
                Ok(None) => {}
            }
        }
        // 节点要的三样：controller 的记录、它给的 netmap、节点密钥。缺一样就是没加入（密钥丢了的要重新加入）。
        let joined = match self.shared.source {
            Source::Controller => {
                state.controller().and_then(|controller| Ok(controller.is_some() && state.netmap()?.is_some() && state.key()?.is_some()))
            }
            Source::Static(_) => Ok(true),
        };
        match joined {
            Ok(true) => {
                // 加入过的节点不用 `--join-token-file` 的令牌：以后被吊销、离开了，也不拿它自己加入回来。
                if self.join_token.take().is_some() {
                    tracing::info!("这个节点已经加入过网络，不用 --join-token-file 的令牌");
                }
            }
            Ok(false) => return Plan::Hold(CoreState::Unjoined),
            Err(error) => return Plan::Hold(self.backoff(format!("{error:#}"))),
        }
        match state.is_down() {
            Ok(false) => {}
            Ok(true) => return Plan::Hold(CoreState::Down),
            Err(error) => return Plan::Hold(self.backoff(format!("{error:#}"))),
        }
        if let Some(verdict) = &self.verdict {
            return Plan::Hold(verdict.clone());
        }
        match node::starting_performance(state, &self.shared.source) {
            Ok(performance) => Plan::Run(performance.threads),
            Err(error) => Plan::Hold(self.unusable(&error)),
        }
    }

    /// 进程重启和注册当场断线走同一条路径。核实失败保留本地记录，下轮按原有退避策略重试。
    async fn resolve_enrollment<S: Future<Output = ()>>(&mut self, pending: join::PendingEnrollment, shutdown: Shutdown<'_, S>) -> Step {
        self.set_state(CoreState::Joining);
        self.join_token = None;
        if crate::vnet::exit_lock(self.shared.state.path()).is_some() {
            self.failure = Some((crate::texts::texts().rpc.exit_locked)(Locked::Join).to_owned());
            return Step::Again;
        }
        let outcome = tokio::select! {
            result = pending.resolve(&self.shared.state, &self.shared.program) => result,
            () = shutdown => return Step::Exit(Outcome::Stopped),
        };
        match outcome {
            Ok(netmap) => {
                tracing::info!(network = %netmap.network.name, node = %netmap.me.name, "已恢复中断的注册");
                self.joined();
                self.set_state(CoreState::Restarting { reason: RestartReason::Joined });
            }
            Err(error) if error.is::<JoinRefusal>() => {
                self.delay = FIRST_RETRY;
                tracing::warn!("本次注册没有可恢复的节点：{error:#}");
            }
            Err(error) => {
                self.failure = Some(format!("{} ({error:#})", crate::texts::texts().enroll_pending));
            }
        }
        Step::Again
    }

    fn joined(&mut self) {
        if let Err(error) = self.shared.state.forget_records() {
            tracing::warn!("清理上一个网络留下的记录失败：{error:#}");
        }
        self.verdict = None;
        self.join_token = None;
        self.delay = FIRST_RETRY;
    }

    /// 按这一轮读到的 `[local]` 换上新的访问规则。按名字找账户可能要问目录服务（LDAP 之类），慢：放到阻塞线程上，
    /// 本机 RPC 这期间照常答。
    async fn resolve_access(&mut self) {
        if let Some(local) = self.local.take() {
            let access = tokio::task::spawn_blocking(move || Access::resolve(&local)).await.unwrap_or_default();
            self.set_access(access);
        }
    }

    /// 节点起不来时停在哪个阶段：配置有误就等人修，别的过一会儿再试。
    fn unusable(&mut self, error: &anyhow::Error) -> CoreState {
        if error.chain().any(|cause| cause.is::<InvalidConfig>()) {
            // `[local]` 读不出来：只放 root、Core 自己的账户（Windows 上还有提权的管理员）进来。
            self.local = None;
            self.set_access(Access::default());
            tracing::error!("配置文件有误，节点不启动；修正之后执行 i3t restart：{error:#}");
            return CoreState::ConfigError { message: format!("{error:#}"), path: self.shared.state.config_path().display().to_string() };
        }
        self.backoff(format!("{error:#}"))
    }

    /// 停在 `backoff`：这次隔 [`Core::delay`]，下次翻倍。
    fn backoff(&mut self, message: String) -> CoreState {
        let wait = self.delay;
        tracing::error!(retry_in = ?wait, "节点没能起来，稍后再试：{message}");
        CoreState::Backoff { message, retry_at: timestamp(SystemTime::now() + wait, false) }
    }

    /// 节点不运行的阶段：等人来改变它，或者到点再试。
    async fn hold<S: Future<Output = ()>>(&mut self, held: &CoreState, mut shutdown: Shutdown<'_, S>) -> Step {
        let unjoined = matches!(held, CoreState::Unjoined);
        // 到点要做的事：退避到点再试，或者拿着 `--join-token-file` 的令牌去加入。
        let mut due = match held {
            CoreState::Backoff { .. } => {
                let wait = self.delay;
                self.delay = (self.delay * 2).min(LONGEST_RETRY);
                Some(Box::pin(tokio::time::sleep(wait)))
            }
            CoreState::Unjoined if self.join_token.is_some() => {
                Some(Box::pin(tokio::time::sleep_until(self.next_join.unwrap_or_else(tokio::time::Instant::now))))
            }
            _ => None,
        };
        let mut retry = switch_retries();
        loop {
            tokio::select! {
                () = shutdown.as_mut() => return Step::Exit(Outcome::Stopped),
                _ = retry.tick() => {
                    if self.retry_switch().await { return Step::Again; }
                }
                Some(command) = self.asked.recv() => match self.command(command, None, shutdown.as_mut()).await {
                    Flow::Keep => {}
                    Flow::Again => return Step::Again,
                    Flow::Exit(outcome) => return Step::Exit(outcome),
                },
                () = async { match due.as_mut() { Some(due) => due.await, None => std::future::pending().await } } => {
                    if !unjoined {
                        self.set_state(CoreState::Restarting { reason: RestartReason::Retry });
                        return Step::Again;
                    }
                    match self.join_with_the_token(shutdown.as_mut()).await {
                        Ok(Flow::Keep) => due = None,
                        Ok(Flow::Again) => return Step::Again,
                        Ok(Flow::Exit(outcome)) => return Step::Exit(outcome),
                        Err(wait) => {
                            let at = tokio::time::Instant::now() + wait;
                            self.next_join = Some(at);
                            due = Some(Box::pin(tokio::time::sleep_until(at)));
                        }
                    }
                }
            }
        }
    }

    /// 用 `--join-token-file` 的令牌加入。连不上 controller 时返回 `Err`：隔这么久再试。
    async fn join_with_the_token<S: Future<Output = ()>>(&mut self, shutdown: Shutdown<'_, S>) -> Result<Flow, Duration> {
        let Some(token) = self.join_token.clone() else { return Ok(Flow::Keep) };
        if crate::vnet::exit_lock(self.shared.state.path()).is_some() {
            tracing::error!(
                "公司模式的直出阻断还开着（或者还在清理），先不用 --join-token-file 的令牌加入；执行 i3t set exit-node off 之后接着试"
            );
            self.set_state(CoreState::Unjoined);
            let wait = self.delay;
            self.delay = (self.delay * 2).min(LONGEST_RETRY);
            return Err(wait);
        }
        self.set_state(CoreState::Joining);
        let joining = join::join(&self.shared.state, &token, JoinOptions::default(), &self.shared.program);
        let joined = tokio::select! {
            joined = joining => joined,
            () = shutdown => return Ok(Flow::Exit(Outcome::Stopped)),
        };
        match joined {
            Ok(netmap) => {
                tracing::info!(network = %netmap.network.name, node = %netmap.me.name, "已用 --join-token-file 的令牌加入网络");
                self.joined();
                self.set_state(CoreState::Restarting { reason: RestartReason::Joined });
                Ok(Flow::Again)
            }
            Err(error) if error.is::<JoinRefusal>() => {
                tracing::error!("--join-token-file 的令牌用不了，不再重试；请换一个令牌执行 i3t join：{error:#}");
                self.join_token = None;
                self.set_state(CoreState::Unjoined);
                Ok(Flow::Keep)
            }
            Err(error) => {
                if !matches!(self.shared.state.pending_enrollment(), Ok(None)) {
                    self.failure = Some(format!("{} ({error:#})", crate::texts::texts().enroll_pending));
                    return Ok(Flow::Again);
                }
                let wait = self.delay;
                self.delay = (self.delay * 2).min(LONGEST_RETRY);
                tracing::warn!(retry_in = ?wait, "用 --join-token-file 的令牌加入网络没有成，稍后再试：{error:#}");
                self.set_state(CoreState::Unjoined);
                Err(wait)
            }
        }
    }

    /// 把节点运行起来，直到它停下：有人要它停、要它重启，它自己出了错，或者更新换了程序。
    async fn run_node<S: Future<Output = ()>>(&mut self, threads: usize, mut shutdown: Shutdown<'_, S>) -> Step {
        self.set_state(CoreState::Starting);
        let (stop, stopped) = oneshot::channel::<()>();
        let (finished, done) = oneshot::channel();
        let (up, ready) = oneshot::channel::<Live>();
        // 等到过一次（起来了，或者没起来就结束了）之后不再等它。
        let mut ready = Some(ready);
        let build = self.runtime;
        let ending = Arc::clone(&self.shared);
        // 节点开始收拾了。它和"起来了"这两件事由节点的线程先后报，看护的循环却可能后看到"起来了"：拿着同一把锁做，
        // 收拾之后到的"起来了"不再算数，不会把要没了的运行时放回去、把 `restarting` 改回 `running`。
        let finishing = Arc::new(Mutex::new(false));
        let finished_flag = Arc::clone(&finishing);
        let start = Start {
            #[cfg(target_os = "android")]
            vpn: None,
            state: self.shared.state.clone(),
            source: self.shared.source.clone(),
            program: self.shared.program.clone(),
            threads,
            ready: Box::new(move |runtime| {
                let _ = up.send(Live { runtime, handle: tokio::runtime::Handle::current() });
            }),
            ending: Box::new(move |outcome| {
                // 节点要收拾了：不再问它；换了程序的话让客户端先知道进程要重新起来。
                let mut finishing = lock(&finished_flag);
                *finishing = true;
                lock(&ending.live).take();
                if matches!(outcome, Ok(Outcome::Restart)) {
                    ending.core.send_replace(CoreState::Restarting { reason: RestartReason::Update });
                }
                drop(finishing);
            }),
            updates: Arc::clone(&self.shared.updates),
            exit_problem: self.shared.exit_problem.subscribe(),
        };
        let spawned = std::thread::Builder::new().name("i3t-node".to_owned()).spawn(move || {
            let result = match build(threads) {
                Ok(runtime) => {
                    let result = runtime.block_on(node::run(start, async {
                        // 发的一端没了也算要它停。
                        let _ = stopped.await;
                    }));
                    runtime.shutdown_timeout(TEARDOWN);
                    crate::vnet::node_stopped();
                    result
                }
                Err(error) => Err(anyhow::Error::new(error).context("建立节点的运行时")),
            };
            let _ = finished.send(result);
        });
        if let Err(error) = spawned {
            self.failure = Some(format!("无法启动节点的线程：{error}"));
            return Step::Again;
        }
        let mut node = Node { stop: Some(stop), done, ended: false };
        let mut since = None;
        let mut follower: Option<Follower> = None;
        let mut retry = switch_retries();
        loop {
            tokio::select! {
                () = shutdown.as_mut() => {
                    // 先告诉本机的客户端，再拆虚拟网卡。
                    self.set_state(CoreState::Stopping);
                    return Step::Exit(self.stop(&mut node).await.unwrap_or(Outcome::Stopped));
                }
                live = async { match ready.as_mut() { Some(ready) => ready.await.ok(), None => std::future::pending().await } } => {
                    ready = None;
                    let finishing = lock(&finishing);
                    if let Some(live) = live
                        && !*finishing
                    {
                        follower = self.exit_control.then(|| Follower::new(&live.runtime));
                        *lock(&self.shared.live) = Some(live);
                        since = Some(Instant::now());
                        self.set_state(CoreState::Running);
                    }
                    drop(finishing);
                }
                result = &mut node.done => {
                    node.ended = true;
                    lock(&self.shared.live).take();
                    if since.is_some_and(|since| since.elapsed() >= SETTLED) {
                        self.delay = FIRST_RETRY;
                    }
                    return self.ended(result.unwrap_or_else(|_| Err(anyhow::anyhow!("节点的线程没有交代结果就结束了"))));
                }
                _ = retry.tick() => {
                    if self.retry_switch().await {
                        return match self.restart(Some(&mut node), RestartReason::Settings).await {
                            Flow::Exit(outcome) => Step::Exit(outcome),
                            _ => Step::Again,
                        };
                    }
                }
                Some(follower) = async { match follower.as_mut() {
                    Some(follower) => { follower.due().await; Some(follower) }
                    None => std::future::pending().await,
                } } => {
                    if let Some(exit_off) = self.follow(follower).await {
                        let (flow, released) = self.enact(Some(&mut node), exit_off).await;
                        if let Err(error) = released {
                            tracing::error!("照 controller 定的关了出口，直出阻断还没有解除完，将继续重试：{error:#}");
                        }
                        return match flow {
                            Flow::Exit(outcome) => Step::Exit(outcome),
                            _ => Step::Again,
                        };
                    }
                }
                Some(command) = self.asked.recv() => match self.command(command, Some(&mut node), shutdown.as_mut()).await {
                    Flow::Keep => {}
                    Flow::Again => {
                        return match self.stop(&mut node).await {
                            Some(outcome) => Step::Exit(outcome),
                            None => Step::Again,
                        };
                    }
                    Flow::Exit(outcome) => {
                        self.stop(&mut node).await;
                        return Step::Exit(outcome);
                    }
                },
            }
        }
    }

    /// 照 controller 定的出口看一次，该改就改，和本机的 `set` 走同一条路（[`Core::commit`]）。改了的话返回是不是关掉了出口，
    /// 节点接着要按新的配置重新起来（[`Core::enact`]）。
    async fn follow(&mut self, follower: &mut Follower) -> Option<bool> {
        // 本机有人在等着改东西：先做他的。他要是自己选了出口，controller 定的就不算了。
        if !self.asked.is_empty() {
            follower.look_again_in(Duration::from_millis(100));
            return None;
        }
        let shared = Arc::clone(&self.shared);
        let verdict = tokio::task::spawn_blocking(move || shared.judge()).await.unwrap_or_else(|error| Err(error.into()));
        let failed = match verdict {
            Ok(None) => {
                self.note_exit_problem(None);
                follower.looked(None);
                return None;
            }
            Ok(Some((Verdict::Rest(problem), _))) => {
                if self.note_exit_problem(problem) {
                    match problem {
                        Some(problem) => tracing::warn!(problem = problem.as_str(), "选的就是 controller 定的公司出口，现在还用不了"),
                        None => tracing::info!("公司出口和 controller 定的一致"),
                    }
                }
                follower.looked(problem);
                return None;
            }
            Ok(Some((Verdict::Change(changes), check))) => {
                if let Some(wait) = self.followed.and_then(|at| assigned::PACE.checked_sub(at.elapsed())) {
                    self.note_exit_problem(None);
                    follower.look_again_in(wait);
                    return None;
                }
                let said: Vec<_> = changes.iter().map(|change| format!("{} {change}", change.setting())).collect();
                match self.commit(&changes, Some(check)).await {
                    Ok(exit_off) => {
                        tracing::info!(changes = said.join("，"), "已照 controller 定的改了公司出口");
                        self.followed = Some(Instant::now());
                        self.note_exit_problem(None);
                        return Some(exit_off);
                    }
                    Err(error) => error,
                }
            }
            Err(error) => error,
        };
        let problem = Obstacle::problem_of(&failed);
        // 原因变了才记，不然每次重试一条。
        if self.note_exit_problem(Some(problem)) {
            tracing::warn!(problem = problem.as_str(), "controller 定的公司出口现在用不了，保持现状，过一会儿再试：{failed:#}");
        }
        follower.looked(Some(problem));
        None
    }

    /// 记下 controller 定的出口为什么没有起作用，返回和原来的是不是不一样。
    fn note_exit_problem(&self, problem: Option<ExitProblem>) -> bool {
        self.shared.exit_problem.send_if_modified(|noted| std::mem::replace(noted, problem) != problem)
    }

    /// 节点自己停下了：看是为什么。
    fn ended(&mut self, result: anyhow::Result<Outcome>) -> Step {
        let error = match result {
            Ok(Outcome::Restart) => return Step::Exit(Outcome::Restart),
            // 没有人要它停：照常再起来。
            Ok(Outcome::Stopped) => return Step::Again,
            Err(error) => error,
        };
        match error.downcast_ref::<StopError>() {
            Some(StopError::Revoked) => {
                tracing::error!("controller 吊销了这个节点。重新加入：echo <令牌> | i3t join");
                self.verdict = Some(CoreState::Revoked);
            }
            Some(StopError::Rejected) => {
                tracing::error!("{}", StopError::Rejected);
                self.verdict = Some(CoreState::Rejected);
            }
            // 看护的循环刚看过节点要的东西都在，节点却说缺：中间被删掉了。下一轮看得出来缺什么，可万一看的和节点读的
            // 不一致，马上再起只会空转：按没起来处理，过一会儿再看。
            Some(StopError::NotJoined) => self.failure = Some(format!("{error:#}")),
            // 配置有误的话下一轮读配置时会停在 `config_error`；别的过一会儿再试。
            None if error.chain().any(|cause| cause.is::<InvalidConfig>()) => {}
            None => self.failure = Some(format!("{error:#}")),
        }
        Step::Again
    }

    /// 让节点停下，等它收拾完。它正好换了程序（更新完成）时返回要换进程。
    async fn stop(&mut self, node: &mut Node) -> Option<Outcome> {
        if node.ended {
            return None;
        }
        node.ended = true;
        lock(&self.shared.live).take();
        if let Some(stop) = node.stop.take() {
            let _ = stop.send(());
        }
        match (&mut node.done).await {
            Ok(Ok(Outcome::Restart)) => Some(Outcome::Restart),
            Ok(Ok(Outcome::Stopped)) | Err(_) => None,
            Ok(Err(error)) => {
                tracing::debug!("节点停下时报了错：{error:#}");
                None
            }
        }
    }

    /// 做一次要改东西的调用。`node` 是正在运行的节点（有的话）。
    async fn command<S: Future<Output = ()>>(&mut self, command: Command, node: Option<&mut Node>, shutdown: Shutdown<'_, S>) -> Flow {
        let Command { asked, reply } = command;
        let t = asked.t;
        let state = self.shared.core.borrow().clone();
        let answer = |reply: oneshot::Sender<_>, result: Result<Value, Refusal>| {
            // 客户端等不及走了：做了的照样算数。
            let _ = reply.send(result);
        };
        // 确认中也会退避。此时尚无入网结论，不能报“已经加入”或用 leave 丢掉唯一的恢复记录。
        if matches!(asked.method.as_str(), method::JOIN | method::LEAVE)
            && !self.shared.fixed()
            && matches!(self.shared.state.pending_enrollment(), Ok(Some(_)))
        {
            answer(reply, Err((ErrorCode::EnrollPending, t.enroll_pending.to_owned())));
            return Flow::Keep;
        }
        match gate(&asked.method, &state, self.shared.fixed()) {
            Gate::Go => {}
            Gate::Nothing => {
                // 没加入时让它停着的开关也收回来。
                if asked.method == method::UP
                    && let Err(error) = self.shared.state.set_down(false)
                {
                    answer(reply, Err(internal(t, &format!("{error:#}"))));
                    return Flow::Keep;
                }
                answer(reply, Ok(json!({})));
                return Flow::Keep;
            }
            // 静态模式下不是阶段的问题：说清楚为什么谈不上加入和离开。
            Gate::WrongState if self.shared.fixed() && matches!(asked.method.as_str(), method::JOIN | method::LEAVE) => {
                answer(reply, Err((ErrorCode::WrongState, t.rpc.fixed_netmap.to_owned())));
                return Flow::Keep;
            }
            Gate::WrongState => {
                answer(reply, Err(wrong_state(t, &asked.method, &state)));
                return Flow::Keep;
            }
            Gate::AlreadyJoined => {
                answer(reply, Err((ErrorCode::AlreadyJoined, t.rpc.already_joined.to_owned())));
                return Flow::Keep;
            }
        }
        tracing::info!(who = %asked.who, method = %asked.method, "本机接口：收到操作");
        match asked.method.as_str() {
            method::SET => match self.set(&asked).await {
                Err(refusal) => {
                    answer(reply, Err(refusal));
                    Flow::Keep
                }
                Ok(Applied::Nothing) => {
                    answer(reply, value(&SetResult::default(), t));
                    Flow::Keep
                }
                Ok(Applied::Changed { switched_off, exit_off, control_off }) => {
                    // 节点在运行的要重启；配置有误、退避着的这就按新的配置起来。别的阶段（没加入、停着……）下次起来时生效。
                    let restarted = node.is_some() || matches!(state, CoreState::ConfigError { .. } | CoreState::Backoff { .. });
                    let (flow, released) = self.enact(node, exit_off).await;
                    if let Err(error) = released {
                        answer(reply, Err(internal(t, &format!("{error:#}"))));
                        return flow;
                    }
                    answer(reply, value(&SetResult { restarted, exit_control_off: control_off }, t));
                    // 关了虚拟网卡或者防火墙：节点（有的话）已经停下、拆了自己的规则，被杀掉的进程留下的这时拆掉。
                    // 节点没在运行（停着、没加入、退避着）时也拆，不用等它下次起来。
                    if switched_off {
                        crate::vnet::clean_leftovers("关闭了虚拟网卡或防火墙").await;
                    }
                    flow
                }
            },
            method::RESTART => {
                answer(reply, Ok(json!({})));
                // 有人要它重试：controller 的裁决和退避都从头来。
                self.verdict = None;
                self.delay = FIRST_RETRY;
                self.next_join = None;
                self.restart(node, RestartReason::Requested).await
            }
            // 锁着离开网络，机器只剩下断网，锁也解不开：在停下节点、删掉网络的记录之前拒绝。
            method::LEAVE if crate::vnet::exit_lock(self.shared.state.path()).is_some() => {
                answer(reply, Err((ErrorCode::BadRequest, (t.rpc.exit_locked)(Locked::Leave).to_owned())));
                Flow::Keep
            }
            method::DOWN | method::LEAVE => {
                let leaving = asked.method == method::LEAVE;
                let flow = self.restart(node, RestartReason::Requested).await;
                let done = if leaving { self.shared.state.forget_network() } else { self.shared.state.set_down(true) };
                if leaving && done.is_ok() {
                    self.verdict = None;
                    self.withdraw_exit_control();
                }
                answer(reply, done.map(|()| json!({})).map_err(|error| internal(t, &format!("{error:#}"))));
                flow
            }
            method::UP => match self.shared.state.set_down(false) {
                Ok(()) => {
                    answer(reply, Ok(json!({})));
                    self.set_state(CoreState::Restarting { reason: RestartReason::Requested });
                    Flow::Again
                }
                Err(error) => {
                    answer(reply, Err(internal(t, &format!("{error:#}"))));
                    Flow::Keep
                }
            },
            method::JOIN => self.join(asked, reply, &state, shutdown).await,
            method::LOCAL_ALLOW | method::LOCAL_DENY => {
                answer(reply, self.change_access(&asked).await);
                Flow::Keep
            }
            other => {
                answer(reply, Err((ErrorCode::UnknownMethod, (t.rpc.unknown_method)(other))));
                Flow::Keep
            }
        }
    }

    /// 节点在运行的话让它停下，下一轮按新的情况重新来。客户端从这时起看到 `restarting`，直到下一轮定下阶段：节点没在
    /// 运行时也是，否则下一轮按名字找账户让出的那一会儿，客户端会读到旧的阶段（比如修好之前的 `config_error`）。
    async fn restart(&mut self, node: Option<&mut Node>, reason: RestartReason) -> Flow {
        self.set_state(CoreState::Restarting { reason });
        let Some(node) = node else { return Flow::Again };
        match self.stop(node).await {
            Some(outcome) => Flow::Exit(outcome),
            None => Flow::Again,
        }
    }

    /// 配置提交之后：节点按新的配置重新起来；关了公司出口的，接着解除阻断。这是明确要解除，即便节点处于 down，
    /// 也不能等下次启动。
    async fn enact(&mut self, node: Option<&mut Node>, exit_off: bool) -> (Flow, anyhow::Result<()>) {
        let flow = self.restart(node, RestartReason::Settings).await;
        let released = if exit_off { crate::vnet::release_client(self.shared.state.path().to_owned()).await } else { Ok(()) };
        (flow, released)
    }

    /// 离开网络了：让 controller 选出口的许可是给那个网络的。这时去不掉也不要紧，加入下一个网络时还会去（`join`）。
    fn withdraw_exit_control(&self) {
        let path = self.shared.state.config_path();
        let withdrawn = Config::load(&path)
            .and_then(|config| if config.network.exit_control { Config::set(&path, Change::ExitControl(false)) } else { Ok(()) });
        if let Err(error) = withdrawn {
            tracing::warn!("离开网络后没能收回 controller 选出口的许可：{error:#}");
        }
    }

    /// `set`：全部校验过才写，写一次。返回有没有真的改了什么。
    async fn set(&self, asked: &Asked) -> Result<Applied, Refusal> {
        let t = asked.t;
        let params: SetParams = serde_json::from_value(asked.params.clone()).map_err(|error| bad_request(t, &error))?;
        // 名字、值写得不对：说明本身就是给人看的，不再套一层"请求有误"。
        let mut changes = params
            .changes
            .iter()
            .map(|change| Setting::parse_in(&change.setting, t)?.change_in(&change.value, t))
            .collect::<anyhow::Result<Vec<Change>>>()
            .map_err(|error| (ErrorCode::BadRequest, error.to_string()))?;
        if changes.is_empty() {
            return Err((ErrorCode::BadRequest, t.rpc.no_changes.to_owned()));
        }
        // 不再起作用的 `can-forward` 照收，什么也不改。
        if changes.iter().all(|change| matches!(change, Change::CanForward(_))) {
            return Ok(Applied::Nothing);
        }
        let last = |pick: fn(&Change) -> Option<bool>| changes.iter().rev().find_map(pick);
        // 解锁要用虚拟网卡的权限和防火墙管理：锁着（包括还在清理）时不能关。看的是最后写进配置的值。
        let off = [
            (last(|change| if let Change::Network(on) = change { Some(*on) } else { None }), Locked::NetworkOff),
            (last(|change| if let Change::Firewall(on) = change { Some(*on) } else { None }), Locked::FirewallOff),
        ];
        if crate::vnet::exit_lock(self.shared.state.path()).is_some()
            && let Some((_, action)) = off.into_iter().find(|(on, _)| *on == Some(false))
        {
            return Err((ErrorCode::BadRequest, (t.rpc.exit_locked)(action).to_owned()));
        }
        // 许可只对现在这个网络算数，加入时会去掉：还没加入就给，等于没给。
        let control = last(|change| if let Change::ExitControl(on) = change { Some(*on) } else { None });
        if control == Some(true) && self.shared.netmap().map_err(|error| internal(t, &format!("{error:#}")))?.is_none() {
            return Err((ErrorCode::BadRequest, t.rpc.exit_control_unjoined.to_owned()));
        }
        // 本机的人选了出口，就以他的为准：同一次写入里收回 controller 的许可，它不会再改回去。
        let chosen = changes.iter().any(|change| matches!(change, Change::ExitNode(_) | Change::ExitMode(_)));
        let mut control_off = false;
        if chosen && control.is_none() {
            control_off = Config::load(&self.shared.state.config_path()).is_ok_and(|config| config.network.exit_control);
            changes.push(Change::ExitControl(false));
        }
        let switched_off = changes.iter().any(|change| matches!(change, Change::Network(false) | Change::Firewall(false)));
        let exit_off = self.commit(&changes, None).await.map_err(|error| {
            if error.is::<Obstacle>() || error.chain().any(|cause| cause.is::<InvalidConfig>()) {
                (ErrorCode::BadRequest, format!("{error:#}"))
            } else {
                internal(t, &format!("{error:#}"))
            }
        })?;
        Ok(Applied::Changed { switched_off, exit_off, control_off })
    }

    /// 把几项改动写进配置，只写一次，返回其中是不是关掉了公司出口。本机的 `set` 和 controller 定的出口（[`Core::follow`]）
    /// 都从这里走：能不能选、先上锁还是先写配置、哪一步算提交，只有这一份。不能选的原因是 [`Obstacle`]。
    async fn commit(&self, changes: &[Change], check: Option<AssignmentCheck>) -> anyhow::Result<bool> {
        let state = &self.shared.state;
        let path = state.config_path();
        let selection = changes.iter().rev().find_map(|change| match change {
            Change::ExitNode(id) => Some(*id),
            _ => None,
        });
        let lock = crate::vnet::exit_lock(state.path());
        if let Some(Some(id)) = selection {
            if lock == Some(ExitLock::Releasing) {
                return Err(Obstacle::new(
                    ExitProblem::Releasing,
                    "Finish removing the previous exit protection with i3t set exit-node off first",
                )
                .into());
            }
            let current = Config::load(&path).ok().and_then(|config| config.network.exit_node);
            match self.shared.exit_map(check.as_ref())? {
                Some(map) => selectable(&map, id, current)?,
                None => {
                    let message = format!("exit-node {id} is not an available authorized gateway");
                    return Err(Obstacle::new(ExitProblem::NotGranted, message).into());
                }
            }
        }
        let exit_off = selection == Some(None);
        let scope_change = changes.iter().any(|c| matches!(c, Change::ExitNode(_) | Change::ExitMode(_) | Change::ExitAllowLan(_)));
        if !scope_change {
            Config::apply(&path, changes)?;
            return Ok(exit_off);
        }
        let updated = Config::edited(&path, changes)?;
        let shared = self.shared.clone();
        if exit_off {
            tokio::task::spawn_blocking(move || {
                crate::vnet::begin_release(&shared.state, &updated, check.is_some(), || {
                    if let Some(check) = &check {
                        shared.exit_map(Some(check))?;
                    }
                    Ok(())
                })
            })
            .await??;
            return Ok(exit_off);
        }
        let config = Config::parse(&updated)?;
        if config.network.exit_node.is_none() {
            Config::apply(&path, changes)?;
            return Ok(exit_off);
        }
        if lock.is_none() && matches!(self.shared.source, Source::Controller) {
            let info = state.controller()?.context("missing controller")?;
            crate::control::cache_controller(state, &info.address).await?;
        }
        tokio::task::spawn_blocking(move || {
            crate::vnet::select_client(&shared.state, config.network, &updated, check.is_some(), || shared.exit_map(check.as_ref()))
        })
        .await??;
        Ok(exit_off)
    }

    /// `join`：注册，记下 controller 和它给的 netmap，然后把节点运行起来。
    async fn join<S: Future<Output = ()>>(
        &mut self,
        asked: Asked,
        reply: oneshot::Sender<Result<Value, Refusal>>,
        before: &CoreState,
        shutdown: Shutdown<'_, S>,
    ) -> Flow {
        let t = asked.t;
        let params: JoinParams = match serde_json::from_value(asked.params) {
            Ok(params) => params,
            Err(error) => {
                let _ = reply.send(Err(bad_request(t, &error)));
                return Flow::Keep;
            }
        };
        let Ok(token) = params.token.trim().parse::<i3t_model::control::EnrollToken>() else {
            let _ = reply.send(Err((ErrorCode::InvalidToken, t.not_a_token.to_owned())));
            return Flow::Keep;
        };
        // 仅对明确未提交的浏览器注册通知客户端收回授权。旧版 EnrollFailed 无法区分丢失的回包。
        let failed = if token.expected_key.is_some() { ErrorCode::EnrollAborted } else { ErrorCode::EnrollFailed };
        // 阻断开着时连不上 controller（桌面端只放行运行中的节点的端口，系统 DNS 也被拦着），也不该为了加入网络放开它。
        if crate::vnet::exit_lock(self.shared.state.path()).is_some() {
            let _ = reply.send(Err((failed, (t.rpc.exit_locked)(Locked::Join).to_owned())));
            return Flow::Keep;
        }
        self.set_state(CoreState::Joining);
        let options = JoinOptions { can_exit: params.can_exit, can_relay: params.can_relay };
        let joining = join::enroll(&self.shared.state, token, options, &self.shared.program);
        let joined = tokio::select! {
            joined = joining => joined,
            () = shutdown => return Flow::Exit(Outcome::Stopped),
        };
        match joined {
            Ok(netmap) => {
                tracing::info!(who = %asked.who, network = %netmap.network.name, node = %netmap.me.name, "已加入网络");
                self.joined();
                let identity = self.shared.identity().map_err(|error| internal(t, &format!("{error:#}")));
                let _ = reply.send(identity.and_then(|identity| value(&identity, t)));
                self.set_state(CoreState::Restarting { reason: RestartReason::Joined });
                Flow::Again
            }
            Err(error) => {
                // 说明里没有令牌：`join` 只说它不是令牌，或者 controller 说了什么。
                tracing::warn!(who = %asked.who, "加入网络没有成：{error:#}");
                if !matches!(self.shared.state.pending_enrollment(), Ok(None)) {
                    self.failure = Some(format!("{} ({error:#})", crate::texts::texts().enroll_pending));
                    let _ = reply.send(Err((ErrorCode::EnrollPending, t.enroll_pending.to_owned())));
                    return Flow::Again;
                }
                let _ = reply.send(Err((failed, format!("{error:#}"))));
                self.set_state(before.clone());
                Flow::Keep
            }
        }
    }

    /// `local.allow`、`local.deny`：改 `[local]`，改完立刻按新的来。已经连着的连接保持握手时定下的角色。
    /// 按名字找账户放到阻塞线程上（见 [`Core::resolve_access`]）。
    async fn change_access(&self, asked: &Asked) -> Result<Value, Refusal> {
        let t = asked.t;
        let path = self.shared.state.config_path();
        let account = |text: &str| text.parse::<Account>().map_err(|error| (ErrorCode::BadRequest, error.to_string()));
        let failed = |error: anyhow::Error| internal(t, &format!("{error:#}"));
        let result = if asked.method == method::LOCAL_ALLOW {
            let params: LocalAllowParams = serde_json::from_value(asked.params.clone()).map_err(|error| bad_request(t, &error))?;
            let account = account(&params.account)?;
            if !matches!(params.role, Role::Reader | Role::Operator) {
                return Err((ErrorCode::BadRequest, t.rpc.listed_role.to_owned()));
            }
            // 写错的名字不写进去：写进去了也不起作用，还不容易看出来。
            let looked_up = account.clone();
            match tokio::task::spawn_blocking(move || local::resolve(&looked_up)).await.map_err(|error| internal(t, &error))? {
                Ok(Some(_)) => {}
                Ok(None) => return Err((ErrorCode::BadRequest, (t.rpc.unresolved)(&account.to_string()))),
                Err(error) => return Err(internal(t, &error)),
            }
            Config::allow_local(&path, &account, params.role).map_err(failed)?;
            json!({})
        } else {
            let params: LocalDenyParams = serde_json::from_value(asked.params.clone()).map_err(|error| bad_request(t, &error))?;
            let removed = Config::deny_local(&path, &account(&params.account)?).map_err(failed)?;
            value(&LocalDenyResult { removed }, t)?
        };
        let config = Config::load(&path).with_context(|| "重读配置文件").map_err(failed)?;
        let access = tokio::task::spawn_blocking(move || Access::resolve(&config.local)).await.map_err(|error| internal(t, &error))?;
        self.set_access(access);
        Ok(result)
    }
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
