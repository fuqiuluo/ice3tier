//! 把各层装成一个运行着的节点。什么时候运行它、它停下之后怎么办，由 Core 定（[`daemon`](crate::daemon)）。
//!
//! ```text
//! controller 的长连接 ──▶ netmap ──▶ 按本机配置调整 ──▶ 数据面、入口、出口
//!        ▲    │                                              │
//!        │    └──▶ 更新的指示 ──▶ 更新库 ──▶ 换程序 ──▶ 以"请重启我"退出
//!        └──────────── 上报、信令、更新的进度 ◀──────────────┘
//! ```
//!
//! 更新在这里的接法：
//!
//! 1. 启动时先检查更新库中的上次更新状态：若新版本多次或长时间未获确认，则已回退至旧版本，本进程直接请求重启。
//!    这个检查一个进程只做一次（[`UpdateStartup`]）：节点在进程内重启不算新版本又启动了一次。
//! 2. 每次连上 controller 就向更新库确认一次：新程序连上了 controller 才算更新成功。
//! 3. controller 的指示交给 [`update`](crate::update)，包经长连接取，状态的每次变化马上上报。
//! 4. 更新进入“排空中”阶段后不再接受新流（见 [`drain`](crate::drain)）：入口与出口均明确拒绝新请求，监听器保持开启；
//!    对端不再在和本节点之间的 ice3proxy 上开新的流。
//! 5. 程序文件换好之后把最后的状态报上去，然后返回 [`Outcome::Restart`]：这时要换一个进程。

use std::ffi::OsString;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context;
use i3t_access::{Access, LocalEntry, SharedRoutes};
use i3t_conn::{AsPaths, Endpoint, EndpointConfig};
use i3t_exit::{Exit, Os, Outbound, QuotaState};
use i3t_model::Netmap;
use i3t_model::control::{ExitClientReport, ExitProblem, Hello, PerformanceReport, SelfUpdate};
use i3t_model::netmap::ListenerProtocol;
use i3t_model::update::UpdateStatus;
use i3t_update::{RolledBack, Startup, UpdateError, Updater, UpdaterConfig};
use tokio::sync::{Notify, mpsc, watch};

use crate::config::Config;
use crate::control::{ControlLink, LinkSetup, LinkState, TestMessage, Timing};
use crate::diag::{Diag, NodeHandler};
use crate::drain::Drain;
use crate::exit_test::ExitTests;
use crate::flows;
use crate::join::hello;
use crate::lanes::NodeLanes;
use crate::local::LocalServers;
use crate::memory;
use crate::performance::Performance;
use crate::persist::{self, StatePorts};
use crate::program::Program;
use crate::route_detail::EndpointRoutes;
use crate::runtime::{NodeAccess, NodeExit, Parts, Runtime};
use crate::state::StateDir;
use crate::update::Driver;
use crate::vnet::Vnet;

/// 进程退出之前，等最后一次上报写出去最多等多久。controller 不在线的话没有什么可等的。
const FAREWELL_TIMEOUT: Duration = Duration::from_secs(2);
/// 启动时解析 controller 的地址（找外部地址探测的目标）最多等多久。
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
/// 多久看一次别的节点找到本节点要用的东西（候选端点、挂靠的 relay）变了没有。
const REACHABILITY_CHECK: Duration = Duration::from_millis(100);
/// 多久看一次本机公司出口的保护和放行状态变了没有：只读一个小文件和内存里的状态。
const EXIT_CHECK: Duration = Duration::from_secs(1);

/// netmap 从哪里来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// 正常的用法：先 `i3t join` 过，之后由 controller 下发。
    Controller,
    /// 静态模式，给测试用：netmap 来自一个 JSON 文件，不连 controller，也不更新。
    Static(PathBuf),
}

/// 节点遇到了再启动一次也不会好的情况：重新加入网络之前，重复启动仍会同样停下。Core 据此停在对应的阶段，不再重试。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StopError {
    #[error("{NOT_JOINED}")]
    NotJoined,
    #[error("controller 吊销了这个节点")]
    Revoked,
    #[error("本节点已被 controller 拒绝（节点可能已被删除）。请重新加入网络：echo <令牌> | i3t join")]
    Rejected,
}

/// 节点（或者整个 Core）是怎么停下来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 被要求停止。
    Stopped,
    /// 程序文件已替换（更新完成，或更新失败后回退至旧版本），需要重启进程：
    /// 以 [`RESTART_EXIT_CODE`](i3t_update::RESTART_EXIT_CODE) 退出，由外部守护进程拉起。
    Restart,
}

/// 运行一次节点要的东西。
pub(crate) struct Start {
    pub(crate) state: StateDir,
    pub(crate) source: Source,
    pub(crate) program: Program,
    /// 运行时实际的工作线程数（见 [`starting_performance`]）：档位换了、要的线程数和它不同时，上报里说要重启。
    pub(crate) threads: usize,
    /// 节点起来了（端口绑上了，各层装好了）时调用一次：从这时起可以问它的状态。
    pub(crate) ready: Box<dyn FnOnce(Arc<Runtime>) + Send>,
    /// 节点要停了、还没有开始收拾（拆虚拟网卡、关端口）时调用一次，说它是怎么停的。
    pub(crate) ending: Ending,
    /// 这个进程的更新启动检查：进程里每次运行节点都用同一个。
    pub(crate) updates: Arc<UpdateStartup>,
    /// controller 定的出口为什么没有起作用（Core 记着），和本机出口的状况一起上报。
    pub(crate) exit_problem: watch::Receiver<Option<ExitProblem>>,
}

/// 更新的启动检查（[`Updater::startup`]），一个进程只做一次。
///
/// 每做一次检查，更新库就记新版本启动了一次，记满 [`i3t_update::MAX_UNCONFIRMED_STARTS`] 次还没连上 controller 就
/// 回退、把这个版本记成失败。节点在进程内重启（改了设置、端口被占之后重试）不是新版本又启动了一次：之后的几次运行
/// 沿用第一次的结果，待确认的新版本照样要在时限内连上 controller。
#[derive(Debug, Default)]
pub(crate) struct UpdateStartup(Mutex<Option<Checked>>);

/// 第一次检查的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Checked {
    Clean,
    AwaitingConfirmation,
}

impl UpdateStartup {
    /// 第一次调用时检查；之后返回第一次的结果。检查出错、回退了的不记：出错的下次再查，回退了的进程马上要换。
    fn check(&self, updater: &Updater, running: &crate::Version) -> Result<Startup, UpdateError> {
        let mut checked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match *checked {
            Some(Checked::Clean) => return Ok(Startup::Clean),
            Some(Checked::AwaitingConfirmation) => return Ok(Startup::AwaitingConfirmation { version: running.clone() }),
            None => {}
        }
        let startup = updater.startup();
        *checked = match &startup {
            Ok(Startup::Clean) => Some(Checked::Clean),
            Ok(Startup::AwaitingConfirmation { .. }) => Some(Checked::AwaitingConfirmation),
            Ok(Startup::RolledBack(_)) | Err(_) => None,
        };
        startup
    }
}

/// 节点要停时调用的：参数是它怎么停的。
pub(crate) type Ending = Box<dyn FnOnce(&anyhow::Result<Outcome>) + Send>;

/// 进程启动时该用的性能档位设置：按本机配置文件，和 controller 上次下发的（或者静态 netmap 里写的）档位。
/// 运行时要按它的线程数来建，所以在 [`run`] 之前单独算。
///
/// # Errors
///
/// 配置文件有误，或静态模式下无法读取 netmap 文件。尚未加入网络不视为错误：该情况由 [`run`] 自行报告。
pub fn starting_performance(state: &StateDir, source: &Source) -> anyhow::Result<Performance> {
    let config = Config::load(&state.config_path())?;
    let netmap = match source {
        Source::Controller => state.netmap()?,
        Source::Static(path) => Some(read_static(path)?),
    };
    Ok(Performance::resolve(netmap.and_then(|netmap| netmap.me.profile), &config.performance))
}

pub(crate) fn read_static(path: &Path) -> anyhow::Result<Netmap> {
    let text = std::fs::read(path).with_context(|| format!("读 netmap 文件 {}", path.display()))?;
    serde_json::from_slice(&text).with_context(|| format!("解析 netmap 文件 {}", path.display()))
}

/// 运行节点，直到 `shutdown` 完成、controller 吊销了这个节点，或者程序文件换过了需要重启。
///
/// # Errors
///
/// 配置文件有误、尚未加入网络、端口绑定失败，或运行期间被 controller 吊销、拒绝。
pub(crate) async fn run(start: Start, shutdown: impl Future<Output = ()>) -> anyhow::Result<Outcome> {
    let Start { state, source, program, threads, ready, ending, updates, exit_problem } = start;
    let config = Config::load(&state.config_path())?;
    for section in config.retired() {
        tracing::info!(section, "配置文件中的该节已废弃（透明访问已由虚拟网卡取代，见 [network]），将忽略该配置，可安全删除");
    }
    let (key, initial) = match &source {
        Source::Controller => {
            let key = state.key()?.ok_or(StopError::NotJoined)?;
            (key, state.netmap()?.ok_or(StopError::NotJoined)?)
        }
        Source::Static(path) => (state.key_or_generate()?, read_static(path)?),
    };
    let controller = match source {
        Source::Controller => Some(state.controller()?.ok_or(StopError::NotJoined)?),
        Source::Static(_) => None,
    };

    let exit_state = state.clone();
    let initial_map = initial.clone();
    let network = config.network;
    let gateway_capable = config.gateway.is_some()
        || (cfg!(target_os = "linux") && config.declare.exit && network.exit_node.is_none() && network.enabled && network.firewall);
    let serving = gateway_capable && (config.gateway.is_some() || initial.me.exit.as_ref().is_some_and(|r| r.internet_interface.is_some()));
    // 公司模式的阻断开着时，底层 socket 由阻断那一边安排绕开（见 `crate::vnet::ClientLock`），这里只按它的状态办。
    // 它的锁可能正被巡检拿着等一个慢的系统命令，所以在阻塞线程里问。
    let port = config.port;
    let protected = tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        crate::vnet::prepare_internet(&exit_state, network, serving, &initial_map)?;
        crate::vnet::node_started(port)?;
        Ok(crate::vnet::client_locked())
    })
    .await??;

    // 更新启动检查必须在连接 controller 和绑定端口之前执行：若上次替换的新版本未获确认，将在此回退并请求重启。
    let updater = controller.is_some().then(|| updater_for(&state, &program));
    let mut awaiting_confirmation = false;
    let updater = match updater.map(|updater| (updates.check(&updater, &program.version), updater)) {
        Some((Ok(Startup::Clean), updater)) => Some(updater),
        Some((Ok(Startup::AwaitingConfirmation { version }), updater)) => {
            tracing::info!(%version, "新版本已启动，将在成功连接 controller 后确认更新");
            awaiting_confirmation = true;
            Some(updater)
        }
        Some((Ok(Startup::RolledBack(rolled)), _)) => {
            log_rollback(&rolled);
            return Ok(Outcome::Restart);
        }
        Some((Err(error), _)) => {
            // 无法完成更新启动流程。节点的核心职责是组网，不能因此无法启动：本次运行停用自更新，并如实上报给 controller。
            tracing::error!("无法完成更新启动流程，本次运行已停用自更新：{:#}", anyhow::Error::from(error));
            None
        }
        None => None,
    };
    // 上报给 controller 并在本机状态中展示的自更新能力。受 controller 管理但本次停用自更新时，
    // 上报“不可自更新”而不附带原因码：原因不在可执行文件本身，而是更新启动流程失败。
    let self_update = match (&updater, &controller) {
        (None, Some(_)) => SelfUpdate { able: false, blocker: None },
        (Some(_), _) | (None, None) => program.self_update(),
    };

    let key = Arc::new(key);
    let initial = Arc::new(initial);
    // 在开出任何 TCP 之前（到 controller 的、到 relay 的、入口的监听），见 `i3t_underlay::tcp_mss`。
    i3t_underlay::tcp_mss::set(config.performance.tcp_mss.unwrap_or(i3t_underlay::tcp_mss::DEFAULT));
    tracing::info!(
        node = %initial.me.name,
        virtual_ip = %initial.me.virtual_ip,
        network = %initial.network.name,
        key = %key.public(),
        version = %program.version,
        "节点启动"
    );
    let addr_servers = match &controller {
        Some(info) if protected && info.address.parse::<SocketAddr>().is_err() => crate::control::cached_controllers(&state, &info.address),
        // 解析失败（或者解析不出来、一直等着）时仅少一个外部地址探测目标，不影响启动，也不拖住停下和重启。
        Some(controller) => tokio::time::timeout(LOOKUP_TIMEOUT, tokio::net::lookup_host(&controller.address))
            .await
            .ok()
            .and_then(Result::ok)
            .map(Iterator::collect)
            .unwrap_or_default(),
        None => Vec::new(),
    };

    // 报给 controller 的更新状态。排空与否也看它。
    let (update_tx, update_rx) = watch::channel(UpdateStatus::Idle);
    let mut drain = Drain::new(update_rx.clone());

    // 各层看到的是按本机配置调整过的 netmap。
    let (local_tx, local_rx) = watch::channel(Arc::new(forwarding_map(&initial, &config, controller.is_some())));
    let endpoint = Arc::new(
        Endpoint::bind(EndpointConfig {
            key: Arc::clone(&key),
            bind: SocketAddr::from(([0, 0, 0, 0], config.port)),
            netmap: local_rx.clone(),
            addr_servers,
        })
        .with_context(|| format!("绑定端口 {}", config.port))?,
    );
    let performance = Performance::resolve(initial.me.profile, &config.performance);
    tracing::info!(profile = %performance.profile, threads, overrides = ?performance.overrides, "性能档位");
    apply(&performance, &endpoint);
    let (performance_tx, performance_rx) = watch::channel(performance.report(threads));
    let give_back_memory = tokio::spawn(memory::give_back());
    let quota = state.exit_quota().unwrap_or_else(|error| {
        // 加载失败时仅本账期用量从零开始统计，不应阻断节点启动。
        tracing::warn!("无法加载已保存的出口配额用量，将从零开始统计：{error:#}");
        None
    });
    let quota =
        quota.map_or_else(QuotaState::default, |record| QuotaState { period_start: record.period_start, used_bytes: record.used_bytes });
    let ports = Arc::new(StatePorts::open(state.clone()));
    // 入口和出口用的连接层：共用的连接，加上 controller 让备着的 ice3proxy（只给选了它的代理的 TCP 流用）。
    let lanes = Arc::new(NodeLanes::new(&key, Arc::clone(&endpoint), usize::from(config.lane.pool))?);
    let connector = lanes.connector();
    // 每条流结束时的摘要里写这对节点的连接走的路，入口和出口问的是同一个。
    let routes: SharedRoutes = Arc::new(EndpointRoutes(Arc::clone(&endpoint)));
    let access = Access::new(Arc::clone(&connector), local_rx.clone())
        .with_local_entries(local_entries(&config))
        .with_port_book(ports)
        .with_routes(Arc::clone(&routes));
    let access = Arc::new(access);
    // 虚拟网卡默认启用，初始化失败时记录原因，其余功能不受影响。其内置 DNS 服务登记到入口的自有监听表中。
    // 出口不替别人连本节点自己对外的地址（反射地址、路由器映射出来的地址），这些地址数据面最清楚。
    // 两份都要：候选端点里有本机网卡上的地址，"别人看到的地址"在只经 relay 的节点上也有。
    // 别的节点访问本节点的端口时，出口也不去连这个程序自己的监听（入口的代理和端口转发、虚拟网卡的名字服务）：
    // 那些监听按来源做检查，从本机连过去，来源就成了本机。
    let outbound = Outbound::new(local_rx.clone(), Os)
        .with_own_endpoints({
            let endpoint = Arc::downgrade(&endpoint);
            move || endpoint.upgrade().map(|endpoint| [endpoint.endpoints(), endpoint.public_addresses()].concat()).unwrap_or_default()
        })
        .with_own_listeners(access.own_listeners());
    // 出口测试和替别人连用的是同一个拨号器：同一份出站策略。
    let (exit_test_answers_tx, exit_test_answers) = mpsc::channel(4);
    let exit_tests = Arc::new(ExitTests::new(outbound.clone(), exit_test_answers_tx));
    // 出口接力 UDP 端口转发时和入口共用一个开数据报上下文的：对端发回来的数据报只由入口的那一个分发。
    let exit = Exit::new(local_rx.clone(), outbound, connector)
        .with_quota_state(quota)
        .with_opener(access.datagram_opener())
        .with_forward_health(access.forward_health())
        .with_routes(routes);
    let exit = Arc::new(exit);
    use i3t_vnet::engine::{InternetMode, Leg};
    let mode = if let Some(id) = config.network.exit_node {
        InternetMode::Client { gateway: id, ready: i3t_vnet::engine::Gate::new(network.exit_mode == crate::config::ExitMode::Subnets) }
    } else if gateway_capable {
        let quota = Arc::clone(&exit);
        let budget = Arc::clone(&exit);
        InternetMode::Gateway {
            ready: i3t_vnet::engine::Readiness::default(),
            charge: Arc::new(move |leg, len| match leg {
                Leg::Request => quota.admit_ip_request(len),
                Leg::Reply => quota.admit_ip_reply(len),
            }),
            connect: Arc::new(move |peer, addr| budget.admit_ip_connect(peer, addr)),
        }
    } else {
        InternetMode::Off
    };
    let dns = crate::vnet::dns::Gateway::new(&mode, local_rx.clone());
    let vnet = Arc::new(Vnet::start(
        state.clone(),
        config.network,
        config.gateway.as_ref().map(|g| g.interface.clone()),
        mode,
        local_rx.clone(),
        Arc::clone(&endpoint),
        access.own_listeners(),
    ));
    let follow_lanes = tokio::spawn(Arc::clone(&lanes).follow(local_rx.clone()));
    // 主动测试：测量服务和出口一起接别的节点开过来的流；结果经长连接送给 controller。
    let (test_reports_tx, test_reports) = mpsc::channel(32);
    let diag = Diag::new(Arc::clone(&endpoint), local_rx.clone(), config.tests.throughput, test_reports_tx).with_lanes(Arc::clone(&lanes));
    let diag = Arc::new(diag);

    let serve_exit = tokio::spawn({
        let acceptor = lanes.acceptor();
        let handler = Arc::new(NodeHandler { dns, exit: Arc::clone(&exit), diag: Arc::clone(&diag) });
        async move { i3t_flow::serve(&*acceptor, handler).await }
    });
    let save_quota = tokio::spawn(persist::save_quota(state.clone(), Arc::clone(&exit)));
    let state_for_quota = state.clone();
    let serve_access = tokio::spawn({
        let access = Arc::clone(&access);
        async move { access.run().await }
    });

    let (_hello_tx, hello_rx) = watch::channel(Hello { self_update: Some(self_update), ..hello(&config, &program) });
    let report_now = Arc::new(Notify::new());
    let (flows_tx, flows_rx) = watch::channel(0);

    let selected = network.exit_node.is_some();
    let (phase, routed) = crate::vnet::client_progress(&state, selected).unwrap_or((if selected { "arming" } else { "off" }, false));
    let (exit_client_tx, exit_client) = watch::channel(ExitClientReport {
        gateway: network.exit_node,
        mode: network.exit_mode.into(),
        phase: phase.to_owned(),
        routed,
        problem: *exit_problem.borrow(),
    });

    // 长连接要调用运行时（取上报的内容、回答路由查询），运行时又要看长连接的状态。先建一个空的状态，连上之后再接过去。
    let (link_state_tx, link_state_rx) = watch::channel(LinkState::Offline);
    let runtime = Arc::new(Runtime::new(Parts {
        program,
        self_update,
        controller: controller.as_ref().map(|controller| controller.address.clone()),
        endpoint: Arc::clone(&endpoint),
        lanes: Arc::clone(&lanes),
        exit: Arc::clone(&exit),
        access: Arc::clone(&access),
        netmap: local_rx,
        link: controller.is_some().then_some(link_state_rx),
        update: update_rx,
        flows: flows_rx.clone(),
        performance: performance_rx,
        vnet: Arc::clone(&vnet),
        exit_client,
    }));
    let count_flows = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        flows::publish(move || runtime.sample_flows(), flows_tx)
    });
    let follow_routes = tokio::spawn(runtime.history.clone().follow(endpoint.route_changes()));
    let local_servers = LocalServers::start(&runtime, &state, config.metrics.listen.addr()).await;
    ready(Arc::clone(&runtime));
    let origins = crate::bgp::start(&state, &endpoint);
    let as_paths = crate::as_path::start(&runtime);

    let outcome = match controller {
        Some(controller) => {
            let watch_exit = tokio::spawn(report_when_the_exit_changes(
                state.clone(),
                exit_problem,
                exit_client_tx,
                Arc::clone(&report_now),
                Arc::clone(&endpoint),
            ));
            let mut link = ControlLink::spawn(LinkSetup {
                controller,
                key,
                initial: Arc::clone(&initial),
                hello: hello_rx,
                report: Box::new({
                    let runtime = Arc::clone(&runtime);
                    move || runtime.report()
                }),
                route: Box::new({
                    let runtime = Arc::clone(&runtime);
                    move |peer| runtime.route_to(peer)
                }),
                as_routes: Box::new({
                    let runtime = Arc::clone(&runtime);
                    move |version, targets, legs| {
                        let (version, targets, legs) = crate::as_path::Exchange::current(&runtime).received(version, targets, legs);
                        runtime.endpoint.as_paths().replace_remote(version, targets, legs);
                    }
                }),
                backbone: Box::new({
                    let runtime = Arc::clone(&runtime);
                    move || runtime.backbone()
                }),
                report_now: Arc::clone(&report_now),
                tests: Box::new({
                    let diag = Arc::clone(&diag);
                    move |message| match message {
                        TestMessage::Order(order) => diag.order(order),
                        TestMessage::End(test) => diag.end(test),
                    }
                }),
                test_reports,
                exit_tests: Box::new({
                    let exit_tests = Arc::clone(&exit_tests);
                    move |request, host, port| exit_tests.order(request, host, port)
                }),
                exit_test_answers,
                state,
                timing: Timing::default(),
            });
            let watch_reachability = tokio::spawn(report_when_reachability_changes(Arc::clone(&endpoint), Arc::clone(&report_now)));
            let updates = updater.as_ref().and_then(|updater| {
                let commands = link.take_update_commands()?;
                let driver = Driver {
                    updater: Arc::clone(updater),
                    commands,
                    packages: link.packages(),
                    flows: flows_rx,
                    reported: update_tx,
                    report_now: Arc::clone(&report_now),
                };
                Some(driver.run())
            });
            let managed = Managed {
                link: &mut link,
                link_state: &link_state_tx,
                endpoint: &endpoint,
                lanes: &lanes,
                exit: &exit,
                access: &access,
                local: &local_tx,
                config: &config,
                drain: &mut drain,
                vnet: &vnet,
                updater: updater.as_deref(),
                awaiting_confirmation,
                performance: Tuned { current: performance, threads, report: &performance_tx },
            };
            let outcome = managed.run(updates, shutdown).await;
            if matches!(outcome, Ok(Outcome::Restart)) {
                // 进程即将退出：将“正在重启”（或“已回退旧版本”）状态上报给 controller，退出后将无法再上报。
                let sent = link.report_and_wait(FAREWELL_TIMEOUT).await;
                tracing::info!(sent, "程序文件已替换，节点即将退出以等待守护进程重启");
            }
            watch_reachability.abort();
            watch_exit.abort();
            outcome
        }
        None => {
            shutdown.await;
            Ok(Outcome::Stopped)
        }
    };

    tracing::info!("节点停止");
    // 先告诉本机的客户端（桌面程序据此显示"正在重启"而不是"没有在运行"），再拆虚拟网卡。
    ending(&outcome);
    drop(local_servers);
    for task in [as_paths, origins].into_iter().flatten() {
        task.abort();
        let _ = task.await;
    }
    vnet.stop().await;
    // 等定时保存的任务真的停了再存最后一次：两边用同一个临时文件。
    save_quota.abort();
    let _ = save_quota.await;
    persist::save_quota_now(&state_for_quota, &exit);
    count_flows.abort();
    give_back_memory.abort();
    follow_routes.abort();
    follow_lanes.abort();
    serve_access.abort();
    serve_exit.abort();
    endpoint.close().await;
    outcome
}

const NOT_JOINED: &str = "这台机器还没有加入网络。在 WebUI 的“添加节点”里生成注册令牌，然后执行：echo <令牌> | i3t join";

fn updater_for(state: &StateDir, program: &Program) -> Arc<Updater> {
    Arc::new(Updater::new(UpdaterConfig {
        program: program.path.clone(),
        state_dir: state.path().to_owned(),
        running: program.version.clone(),
        // 新程序的自检：`<新程序> --state-dir <状态目录> self-check`。
        self_check_args: vec![OsString::from("--state-dir"), state.path().into(), OsString::from("self-check")],
        blocker: program.blocker,
    }))
}

fn log_rollback(rolled: &RolledBack) {
    tracing::warn!(
        failed = %rolled.failed,
        back_to = %rolled.restart.version,
        reason = %rolled.reason,
        "新版本未能连接 controller，已回滚至旧版本，需要重启"
    );
}

/// 由 controller 管理时的主循环要用的东西。
struct Managed<'a> {
    link: &'a mut ControlLink,
    /// 长连接的状态转到这里，给本机状态接口和指标看。
    link_state: &'a watch::Sender<LinkState>,
    endpoint: &'a Arc<Endpoint>,
    lanes: &'a NodeLanes,
    exit: &'a NodeExit,
    access: &'a NodeAccess,
    local: &'a watch::Sender<Arc<Netmap>>,
    config: &'a Config,
    drain: &'a mut Drain,
    vnet: &'a Vnet,
    updater: Option<&'a Updater>,
    /// 当前运行的是刚替换上线、尚未确认的新版本。
    awaiting_confirmation: bool,
    performance: Tuned<'a>,
}

/// 正在用的性能档位设置。controller 换了档位就换。
struct Tuned<'a> {
    current: Performance,
    /// 运行时实际的工作线程数。
    threads: usize,
    report: &'a watch::Sender<PerformanceReport>,
}

impl Tuned<'_> {
    /// netmap 中的档位（或本机配置）变更时应用新设置。工作线程数需重启后生效，并在上报中说明。
    fn follow(&mut self, netmap: &Netmap, config: &Config, endpoint: &Endpoint) {
        let next = Performance::resolve(netmap.me.profile, &config.performance);
        if next == self.current {
            return;
        }
        let restart = next.threads != self.threads;
        tracing::info!(
            profile = %next.profile,
            threads = next.threads,
            running_threads = self.threads,
            "性能档位已变更：缓冲、窗口和空闲回收时长立即生效{}",
            if restart { "，工作线程数需重启后生效" } else { "" }
        );
        apply(&next, endpoint);
        self.report.send_replace(next.report(self.threads));
        self.current = next;
    }
}

/// 把档位里立刻生效的设置交给各层。
fn apply(performance: &Performance, endpoint: &Endpoint) {
    i3t_flow::set_buffer_len(performance.stream_buffer);
    endpoint.tune(performance.tuning);
    memory::set_returning(performance.return_memory);
}

impl Managed<'_> {
    /// 把新的 netmap 交给各层，转发信令，跟着更新走，直到要求停止、被吊销，或者需要重启。
    ///
    /// `updates` 是管更新的那个任务：它返回就是程序文件换好了。这次运行不接受更新时没有它。
    async fn run(
        self,
        updates: Option<impl Future<Output = i3t_update::RestartRequired>>,
        shutdown: impl Future<Output = ()>,
    ) -> anyhow::Result<Outcome> {
        let Self {
            link,
            link_state,
            endpoint,
            lanes,
            exit,
            access,
            local,
            config,
            drain,
            vnet,
            updater,
            mut awaiting_confirmation,
            mut performance,
        } = self;
        let signals = link.signal_sender();
        endpoint.set_signal_hook(move |to, signal| {
            // 信令是尽力而为的：队列满了就丢，路径层自己会重试。
            if signals.try_send((to, signal.clone())).is_err() {
                tracing::debug!(%to, "经 controller 的信令队列满了，丢掉一条");
            }
        });
        let mut netmaps = link.netmap();
        let mut states = link.state();
        endpoint.set_controller_online(*states.borrow() == LinkState::Online);
        let relocalize = |netmaps: &watch::Receiver<Arc<Netmap>>, offline| {
            let next = forwarding_map(&netmaps.borrow(), config, offline);
            local.send_if_modified(|current| {
                if **current == next {
                    return false;
                }
                *current = Arc::new(next);
                true
            });
        };
        let has_updates = updates.is_some();
        let updates = async {
            match updates {
                Some(updates) => updates.await,
                None => std::future::pending().await,
            }
        };
        // 新版本替换上线后须在时限内连接 controller，超时未连接则回退至旧版本。
        let deadline = async {
            match updater {
                Some(updater) => updater.enforce_confirmation_deadline().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(shutdown, updates, deadline);
        loop {
            tokio::select! {
                () = &mut shutdown => return Ok(Outcome::Stopped),
                Ok(()) = netmaps.changed() => {
                    netmaps.borrow_and_update();
                    relocalize(&netmaps, *states.borrow() == LinkState::Offline);
                    performance.follow(&netmaps.borrow(), config, endpoint);
                }
                draining = drain.changed() => {
                    if draining {
                        // 两种情况会走到这里：管理员选了"排空后更新"，或者任何一种更新走到了换程序的那一步。
                        tracing::info!("已停止接受新流，直至更新重启：本机入口与对端的新请求将被明确拒绝，监听器保持开启，现有流不受影响");
                    } else {
                        tracing::info!("更新已取消或中止，恢复接受新流");
                    }
                    let detail = drain.detail();
                    vnet.internet.set_draining(draining);
                    exit.set_draining(detail.clone());
                    access.set_draining(detail);
                    // 对端不再在和本节点之间的 lane 上开新的流；已经开过来的照样被出口和入口按排空拒绝。
                    lanes.set_draining(draining);
                }
                Some((from, signal)) = link.next_signal() => endpoint.deliver_signal(from, signal),
                Ok(()) = states.changed() => {
                    let state = *states.borrow_and_update();
                    // 控制层先清授权再发布终态。两个 watch 同时就绪时，也必须先把撤权交给转发和 DNS。
                    relocalize(&netmaps, state == LinkState::Offline);
                    link_state.send_replace(state);
                    endpoint.set_controller_online(state == LinkState::Online);
                    match state {
                        LinkState::Revoked => return Err(StopError::Revoked.into()),
                        LinkState::Rejected => return Err(StopError::Rejected.into()),
                        LinkState::Online => {
                            tracing::info!("已连上 controller");
                            if let Some(updater) = updater {
                                match updater.confirm() {
                                    Ok(Some(version)) => tracing::info!(%version, "更新成功：新版本连上了 controller"),
                                    Ok(None) => {}
                                    Err(error) => tracing::error!("记录更新确认状态失败：{:#}", anyhow::Error::from(error)),
                                }
                                awaiting_confirmation = false;
                            }
                        }
                        LinkState::Offline => tracing::warn!("和 controller 的连接断了，按手上的配置继续运行"),
                    }
                }
                restart = &mut updates, if has_updates => {
                    tracing::info!(version = %restart.version, "新版本程序替换完成");
                    return Ok(Outcome::Restart);
                }
                rolled = &mut deadline, if awaiting_confirmation => {
                    awaiting_confirmation = false;
                    match rolled {
                        Ok(Some(rolled)) => {
                            log_rollback(&rolled);
                            return Ok(Outcome::Restart);
                        }
                        // 已经确认过了。
                        Ok(None) => {}
                        Err(error) => tracing::error!("新版本未能连接 controller，且回退旧版本失败：{:#}", anyhow::Error::from(error)),
                    }
                }
            }
        }
    }
}

/// 别的节点怎么找到本节点（候选端点、挂靠的 relay）一有变化就马上上报，不等定时上报。
///
/// 延迟的小幅波动不算变化，否则每秒都在报。每 [`REACHABILITY_CHECK`] 看一次：两个节点刚上线时，对端要等这份上报
/// （controller 再转进它的 netmap）才知道经哪个 relay 找得到本节点，晚一秒看就晚一秒通。看一次只是读两份现成的状态。
async fn report_when_reachability_changes(endpoint: Arc<Endpoint>, report_now: Arc<Notify>) {
    let snapshot = |endpoint: &Endpoint| {
        let relays: Vec<_> = endpoint.attached().into_iter().map(|attachment| attachment.relay).collect();
        (endpoint.endpoints(), relays)
    };
    let mut last = snapshot(&endpoint);
    let mut tick = tokio::time::interval(REACHABILITY_CHECK);
    loop {
        tick.tick().await;
        let now = snapshot(&endpoint);
        if now != last {
            last = now;
            report_now.notify_one();
        }
    }
}

/// 本机公司出口的状况一有变化就马上上报：controller 上的人在等他定的出口起作用，或者看它为什么没起作用。
/// 选着哪个出口这次运行里不会变（改它要重启节点），变的是保护阶段、网卡放行状态和 Core 记下的原因。
async fn report_when_the_exit_changes(
    state: StateDir,
    mut problem: watch::Receiver<Option<ExitProblem>>,
    exit: watch::Sender<ExitClientReport>,
    report_now: Arc<Notify>,
    endpoint: Arc<Endpoint>,
) {
    let mut tick = tokio::time::interval(EXIT_CHECK);
    loop {
        // Core 没了，进程也就要停了。
        tokio::select! {
            _ = tick.tick() => {}
            Ok(()) = problem.changed() => {}
        }
        let problem = *problem.borrow_and_update();
        let selected = exit.borrow().gateway.is_some();
        let progress = crate::vnet::client_progress(&state, selected);
        if exit.send_if_modified(|exit| update_exit_report(exit, progress, problem, endpoint.as_paths())) {
            report_now.notify_one();
        }
    }
}

fn update_exit_report(exit: &mut ExitClientReport, progress: Option<(&str, bool)>, problem: Option<ExitProblem>, paths: &AsPaths) -> bool {
    let changed = std::mem::replace(&mut exit.problem, problem) != problem;
    if let Some((phase, routed)) = progress
        && (exit.phase != phase || exit.routed != routed)
    {
        let direct = crate::as_path::is_direct(exit);
        phase.clone_into(&mut exit.phase);
        exit.routed = routed;
        // 在公布新出口状态前撤销旧代次，不依赖采集器能否在两次查询之间观察到这次切换。
        if direct != crate::as_path::is_direct(exit) {
            paths.clear();
        }
        return true;
    }
    changed
}

/// 本机配置文件中的组网入口（`[proxy]`，默认关闭）：不鉴权、不经出口，仅通往组网内节点。
///
/// controller 在同一地址上配置代理时让位于 controller（由入口模块处理，见 [`Access`]）。
pub(crate) fn local_entries(config: &Config) -> Vec<LocalEntry> {
    [
        ("local-socks5", config.proxy.socks5.addr(), ListenerProtocol::Socks5),
        ("local-http", config.proxy.http.addr(), ListenerProtocol::Http),
    ]
    .into_iter()
    .filter_map(|(name, bind, protocol)| Some(LocalEntry { name: name.to_owned(), bind: bind?, protocol }))
    .collect()
}

/// 控制器可能在对端重建 TUN 的几秒内断线。此时“不具备网卡”的缓存只能说明过去，
/// 不能一直阻止已授权的两端重建转发。只调整数据面副本，选择列表和持久快照仍保留原报告。
fn forwarding_map(map: &Netmap, config: &Config, offline: bool) -> Netmap {
    let mut local = localize(map, config);
    if offline {
        let selected = config.network.exit_node.filter(|id| local.internet.gateways.contains(id));
        local.no_vnet.retain(|id| Some(*id) != selected && !local.internet.clients.contains(id));
    }
    local
}

/// 按本机配置裁剪 controller 下发的 netmap：移除本机未声明的能力。
/// 即使 controller 被攻破或管理员密码泄露，也无法将未声明能力的节点变成出口或 relay。
/// 端口转发目标不在此列：该能力仅由管理员开启，下发的转发规则直接生效，
/// 因此 controller 可经转发访问本机可达的目标。
///
/// 排空不在此处处理：监听器保持开启，由入口和出口模块明确拒绝新请求（见 [`drain`](crate::drain)）。
#[must_use]
pub fn localize(netmap: &Netmap, config: &Config) -> Netmap {
    let mut netmap = netmap.clone();
    let declared = config.declare;
    if !declared.exit
        || config.network.exit_node.is_some()
        || (config.gateway.is_none() && netmap.me.exit.as_ref().is_none_or(|e| e.internet_interface.is_none()))
    {
        netmap.internet.clients.clear();
    }
    if !declared.exit && netmap.me.exit.take().is_some() {
        tracing::warn!("controller 已将本节点配置为出口，但本机未声明可作为出口，该配置未生效。如需启用请执行 i3t set can-exit on");
    }
    if !declared.relay && netmap.me.relay.take().is_some() {
        netmap.relay_clients.clear();
        tracing::warn!("controller 已将本节点配置为 relay，但本机未声明可作为 relay，该配置未生效。如需启用请执行 i3t set can-relay on");
    }
    netmap
}

#[cfg(test)]
mod tests {
    use i3t_model::netmap::{ExitRole, ForwardProtocol, ForwardTarget, RelayClient, RelayRole};
    use i3t_proto::{NodeId, PublicKey};

    use super::*;
    use crate::control::testing::netmap;

    #[test]
    fn a_change_in_tunnel_permission_alone_triggers_a_report() {
        let paths = AsPaths::default();
        let mut exit = ExitClientReport { phase: "protected".into(), ..ExitClientReport::default() };
        assert!(!update_exit_report(&mut exit, Some(("protected", false)), None, &paths));
        assert!(update_exit_report(&mut exit, Some(("protected", true)), None, &paths));
        assert!(exit.routed);
        assert!(!update_exit_report(&mut exit, None, None, &paths), "巡检占着锁，沿用上一次的状态");
        assert!(exit.routed);
        assert!(update_exit_report(&mut exit, Some(("protected", false)), None, &paths));
        assert!(!exit.routed);
    }

    #[test]
    fn uplink_is_invalidated_even_when_exit_protection_ends_before_the_next_query() {
        let paths = AsPaths::default();
        let mut exit = ExitClientReport { phase: "off".into(), ..ExitClientReport::default() };
        let query = paths.next_bgp(&["11.0.0.2".parse().unwrap()], None, std::time::Instant::now()).unwrap();
        assert!(!update_exit_report(&mut exit, Some(("off", false)), None, &paths));
        assert!(paths.is_current(&query));
        assert!(update_exit_report(&mut exit, Some(("protected", false)), None, &paths));
        assert!(!paths.is_current(&query));
        assert!(update_exit_report(&mut exit, Some(("off", false)), None, &paths));
        assert!(!paths.is_current(&query));
    }

    fn enabled_everything() -> Netmap {
        let mut netmap = netmap(1);
        let peer = NodeId::new(2).unwrap();
        netmap.me.exit = Some(ExitRole::default());
        netmap.me.relay = Some(RelayRole::default());
        netmap.relay_clients = vec![RelayClient { id: peer, key: PublicKey::from_bytes([2; 32]) }];
        netmap.me.forward_targets = vec![ForwardTarget {
            id: 1,
            protocol: ForwardProtocol::Tcp,
            addr: "127.0.0.1:5432".parse().unwrap(),
            listener: peer,
            proxy_protocol: None,
        }];
        netmap
    }

    #[test]
    fn cached_adapter_hints_do_not_overrule_an_exit_grant_or_restore_a_withdrawn_one() {
        let mut map = enabled_everything();
        let peer = NodeId::new(2).unwrap();
        let other = NodeId::new(3).unwrap();
        map.no_vnet = vec![peer, other];
        map.internet.gateways.push(peer);
        let mut client = Config::default();
        client.network.exit_node = Some(peer);
        assert_eq!(forwarding_map(&map, &client, true).no_vnet, [other]);
        assert_eq!(forwarding_map(&map, &client, false).no_vnet, [peer, other]);
        map.internet.gateways.clear();
        let revoked = forwarding_map(&map, &client, true);
        assert!(revoked.internet.gateways.is_empty());
        assert_eq!(revoked.no_vnet, [peer, other]);

        let gateway = Config::parse("[declare]\nexit = true").unwrap();
        map.me.exit.as_mut().unwrap().internet_interface = Some("up0".into());
        map.internet.clients.push(peer);
        assert_eq!(forwarding_map(&map, &gateway, true).no_vnet, [other]);
        assert_eq!(forwarding_map(&map, &gateway, false).no_vnet, [peer, other]);
        map.internet.clients.clear();
        assert_eq!(forwarding_map(&map, &gateway, true).no_vnet, [peer, other]);
    }

    #[test]
    fn capabilities_that_were_not_declared_locally_are_stripped_but_forwards_are_taken_as_pushed() {
        let local = localize(&enabled_everything(), &Config::default());
        assert!(local.me.exit.is_none() && local.me.relay.is_none());
        assert!(local.relay_clients.is_empty());
        assert_eq!(local.me.forward_targets.len(), 1, "端口转发的目标只看管理员的开关，本机不声明");
    }

    #[test]
    fn declared_capabilities_are_kept() {
        let config = Config::parse("[declare]\nexit = true\nrelay = true\n").unwrap();
        let local = localize(&enabled_everything(), &config);
        assert!(local.me.exit.is_some() && local.me.relay.is_some());
        assert_eq!((local.relay_clients.len(), local.me.forward_targets.len()), (1, 1));
    }

    #[test]
    fn local_mesh_entries_are_off_unless_the_configuration_names_an_address() {
        assert!(local_entries(&Config::default()).is_empty(), "节点默认不开任何代理端口");
        let both = Config::parse("[proxy]\nsocks5 = \"127.0.0.1:1080\"\nhttp = \"127.0.0.1:1081\"\n").unwrap();
        let entries = local_entries(&both);
        let summary: Vec<_> = entries.iter().map(|entry| (entry.name.as_str(), entry.bind.port(), entry.protocol)).collect();
        assert_eq!(summary, [("local-socks5", 1080, ListenerProtocol::Socks5), ("local-http", 1081, ListenerProtocol::Http)]);
        let only_http = Config::parse("[proxy]\nsocks5 = \"off\"\nhttp = \"127.0.0.1:1081\"\n").unwrap();
        assert_eq!(local_entries(&only_http).len(), 1);
    }

    #[test]
    fn the_update_startup_check_counts_one_start_per_process() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let program = Program { version: crate::Version::new(0, 2, 0), path: dir.path().join("i3t"), blocker: None };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let record = dir.path().join("update").join("state.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let pending = serde_json::json!({"pending": {"version": "0.2.0", "previous": "0.1.0", "starts": 0, "since": now}});
        std::fs::write(&record, pending.to_string()).unwrap();
        let starts = || -> u64 {
            let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
            saved["pending"]["starts"].as_u64().unwrap()
        };

        let updates = UpdateStartup::default();
        for _ in 0..5 {
            // 进程内每次运行节点都新建一个更新器，和 `run` 一样。
            let updater = updater_for(&state, &program);
            assert!(matches!(updates.check(&updater, &program.version), Ok(Startup::AwaitingConfirmation { .. })));
        }
        assert_eq!(starts(), 1, "进程内重启不算新版本又启动了一次");
        let next_process = UpdateStartup::default();
        assert!(matches!(next_process.check(&updater_for(&state, &program), &program.version), Ok(Startup::AwaitingConfirmation { .. })));
        assert_eq!(starts(), 2, "换了进程才算");
    }

    #[tokio::test]
    async fn running_before_joining_returns_stop_error_not_joined() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let program = Program { version: crate::Version::new(0, 1, 0), path: PathBuf::from("/usr/local/bin/i3t"), blocker: None };
        let start = Start {
            state,
            source: Source::Controller,
            program,
            threads: 1,
            ready: Box::new(|_| panic!("没加入的节点起不来")),
            ending: Box::new(|_| panic!("没起来的节点没有什么要收拾的")),
            updates: Arc::default(),
            exit_problem: watch::channel(None).1,
        };
        let error = run(start, std::future::pending()).await.unwrap_err();
        assert_eq!(error.downcast_ref::<StopError>(), Some(&StopError::NotJoined), "{error:#}");
    }
}
