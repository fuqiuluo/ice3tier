//! 虚拟网卡在节点中的集成：默认启用，按本机配置初始化，随 netmap 动态更新，节点停止时清理。
//!
//! 网卡、搬包、防火墙规则、认出自己的东西都在 `i3t_vnet` 里；这里只管什么时候做：
//!
//! - 启动时：若本机启用则尝试初始化（Linux、Windows、macOS）。初始化失败（缺少权限、缺少驱动、地址段与本机网络重叠等）时放弃安装，
//!   通过状态原因码说明原因（[`VnetState::Failed`]），代理和端口转发不受影响。若关闭且具备权限，则清理上次（崩溃或被强制终止）残留的规则。
//! - netmap 变了：对端、访问规则变了引擎自己跟着（每个包按当前的 netmap 判断），什么都不用重装；本节点的虚拟 IP 或者网络的地址段
//!   变了整个重装；域名变了重设名字（Linux 上的 systemd-resolved）。
//! - 已安装（或因重叠、网卡异常而未安装）期间每 [`RECHECK`] 重新检查一次地址段与本机网络是否重叠：新增地址（如 DHCP 变更或
//!   VPN 连接）发生重叠时立即清理虚拟网卡；重叠解除后重新初始化。单次检查失败时保持现状不变。
//! - 停止时执行完整清理。进程被强制终止时，非持久化的网卡及其地址和路由会随进程释放；残留防火墙规则将在下次启动时被识别并替换或清理。
//! - 网卡一建好就告诉路径层它装着（`Endpoint::set_vnet_installed`，`Installed`）：netmap 网段里的地址从此不当直连地址，
//!   发往它们的包会进这块网卡。网卡一释放就告诉它没装了：网段里的地址又是普通地址，可能正是对端在同一个局域网里的
//!   真实地址。网段和虚拟 IP 路径层自己从 netmap 里读，这里只说装没装。
//!
//! 系统命令是阻塞的，放在阻塞线程里执行：低占用档位的运行时只有一个工作线程，不能让它等。

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use i3t_access::{Claim, OwnListener, OwnListeners};
use i3t_conn::Endpoint;
use i3t_model::Netmap;
use i3t_model::control::{ExitProblem, Firewall, NameService, RuleState, VnetCause, VnetReport, VnetState};
use i3t_model::netmap::ForwardProtocol;
use i3t_vnet::device::{DeviceError, DeviceSpec, Platform, Tun};
use i3t_vnet::engine::{Counters, Engine, Gate, InternetFlows, InternetMode, Readiness, Stopped};
use i3t_vnet::machine::Shell;
use i3t_vnet::names::Names;
use i3t_vnet::plan::Plan;
use i3t_vnet::{CommandError, Program, legacy, overlap, setup};
use ipnet::Ipv4Net;
use tokio::net::UdpSocket;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::config::Network;

pub(crate) mod dns;
mod obstacle;
#[cfg(not(test))]
mod ownership;
mod selection;
pub(crate) use obstacle::{Obstacle, selectable};
pub(crate) use selection::{begin_release, prepare_internet, resume_switch, select_client};
pub use selection::{recover, restore_client};

pub(crate) const EXIT_SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));

#[cfg(all(any(target_os = "macos", windows), not(test)))]
mod client {
    use super::{Ipv4Addr, Plan, Shell};
    pub(super) use i3t_underlay::set_gateway_bypass as bypass;
    pub(super) use i3t_vnet::desktop::{disable, engage, protected, residual, route, set_scope, start_node, stop_node};
    use i3t_vnet::{CommandError, desktop};

    /// 桌面端的规则按固定的名字认，没有别人会占的编号要先查。
    pub(super) fn preflight(_: &mut Shell) -> Result<(), CommandError> {
        Ok(())
    }

    /// 桌面端的阻断不按网卡认路由。
    pub(super) fn protect(shell: &mut Shell, _: Option<&Plan>) -> Result<(), CommandError> {
        desktop::protect(shell)
    }
    /// 解析器在 [`route`] 那一步设在网卡上，放行只看网卡。
    pub(super) fn permit(shell: &mut Shell, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        desktop::permit(shell, tunnel.map(|(plan, _)| plan))
    }
}

#[cfg(not(any(target_os = "macos", windows, test)))]
mod client {
    use super::{Ipv4Addr, Plan, Shell};
    pub(super) use gateway::residual;
    use i3t_underlay::BYPASS_MARK;
    pub(super) use i3t_underlay::set_gateway_bypass as bypass;
    use i3t_vnet::CommandError;
    use i3t_vnet::gateway::{self, ClientRules};
    use std::sync::{Mutex, MutexGuard};

    /// 本命名空间里客户端的 nft 表和策略路由。只在 [`super::LOCK`] 底下用，这把锁只是让它能放在静态变量里。
    static RULES: Mutex<ClientRules> = Mutex::new(ClientRules::new(BYPASS_MARK));

    fn rules() -> MutexGuard<'static, ClientRules> {
        RULES.lock().expect("client rules mutex poisoned")
    }

    pub(super) fn preflight(shell: &mut Shell) -> Result<(), CommandError> {
        gateway::preflight(shell, BYPASS_MARK)
    }

    pub(super) fn protected(shell: &mut Shell) -> Result<bool, CommandError> {
        rules().verified(shell)
    }

    pub(super) fn set_scope(scope: &i3t_vnet::ExitScope) {
        rules().set_scope(scope);
    }

    /// 从头装一遍：不信上次记下的样子。
    pub(super) fn engage(shell: &mut Shell, _: &std::path::Path) -> Result<(), CommandError> {
        let mut rules = rules();
        rules.protect(shell, None).and_then(|()| rules.permit(shell, None))
    }
    pub(super) fn protect(shell: &mut Shell, tunnel: Option<&Plan>) -> Result<(), CommandError> {
        rules().protect(shell, tunnel)
    }
    pub(super) fn route(shell: &mut Shell, plan: &Plan, _: Option<Ipv4Addr>) -> Result<(), CommandError> {
        rules().route(shell, plan)
    }
    pub(super) fn permit(shell: &mut Shell, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        rules().permit(shell, tunnel)
    }
    pub(super) fn disable(shell: &mut Shell, _: &std::path::Path) -> Result<(), CommandError> {
        gateway::disable(shell, Some(BYPASS_MARK))?;
        *rules() = ClientRules::new(BYPASS_MARK);
        Ok(())
    }
    /// Linux 按 socket 的标记放行底层流量，不按端口，节点起停时不用改规则。
    pub(super) fn start_node(_: u16) -> Result<(), CommandError> {
        Ok(())
    }
    pub(super) fn stop_node(_: &mut Shell) -> Result<(), CommandError> {
        Ok(())
    }
}

/// 测试里的系统。跑测试的可能就是开发用的机器，还可能有权限：不碰它的防火墙、路由和整台机器只有一把的锁，
/// 只记着阻断装没装。
#[cfg(test)]
mod client {
    use super::{CommandError, Ipv4Addr, Plan, Program, Shell};
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    static ENGAGED: AtomicBool = AtomicBool::new(false);
    /// 撤规则一直失败：解除停在一半。
    pub(super) static STUCK: AtomicBool = AtomicBool::new(false);

    pub(super) fn bypass(_: bool) {}
    pub(super) fn preflight(_: &mut Shell) -> Result<(), CommandError> {
        Ok(())
    }
    pub(super) fn set_scope(_: &i3t_vnet::ExitScope) {}
    pub(super) fn engage(_: &mut Shell, _: &std::path::Path) -> Result<(), CommandError> {
        ENGAGED.store(true, SeqCst);
        Ok(())
    }
    pub(super) fn protect(_: &mut Shell, _: Option<&Plan>) -> Result<(), CommandError> {
        ENGAGED.store(true, SeqCst);
        Ok(())
    }
    pub(super) fn protected(_: &mut Shell) -> Result<bool, CommandError> {
        Ok(ENGAGED.load(SeqCst))
    }
    pub(super) fn route(_: &mut Shell, _: &Plan, _: Option<Ipv4Addr>) -> Result<(), CommandError> {
        Ok(())
    }
    pub(super) fn permit(_: &mut Shell, _: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        Ok(())
    }
    pub(super) fn disable(_: &mut Shell, _: &std::path::Path) -> Result<(), CommandError> {
        if STUCK.load(SeqCst) {
            return Err(CommandError::Io { program: Program::Route, detail: "stuck".to_owned() });
        }
        ENGAGED.store(false, SeqCst);
        Ok(())
    }
    pub(super) fn residual(_: &mut Shell) -> Result<bool, CommandError> {
        Ok(false)
    }
    pub(super) fn start_node(_: u16) -> Result<(), CommandError> {
        Ok(())
    }
    pub(super) fn stop_node(_: &mut Shell) -> Result<(), CommandError> {
        Ok(())
    }
}

/// 见上面那个 `client`。
#[cfg(test)]
mod ownership {
    pub(super) struct Lease;
    pub(super) fn acquire() -> std::io::Result<Lease> {
        Ok(Lease)
    }
}

/// 装虚拟网卡还缺哪样权限。测试里总是缺：不管谁在跑，测试都不建网卡。
fn missing_privilege() -> Option<&'static str> {
    if cfg!(test) { Some("tests never touch the machine") } else { i3t_vnet::machine::missing_privilege() }
}

/// 装着、或者因为重叠或网卡坏了没装的时候，隔多久再查一次。读一遍网卡的地址（Linux 上再加一个 `ip` 命令），几毫秒的 CPU；
/// 机器后来进了一个重叠的网络时，最多这么久它就不再被切断。
const RECHECK: Duration = Duration::from_secs(5);

/// 虚拟网卡现在的样子：报给 controller、本机状态里显示的那两项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) state: VnetState,
    pub(crate) firewall: Firewall,
}

impl Status {
    fn of(state: VnetState) -> Self {
        Self { state, firewall: Firewall::default() }
    }
}

/// 虚拟网卡这一部分。丢弃它不拆系统里的东西，要调用 [`Vnet::stop`]（上报的一方和停的一方都拿着它，所以停只要共享的引用）。
pub(crate) struct Vnet {
    pub(crate) internet: InternetFlows,
    status: watch::Receiver<Status>,
    counters: Arc<Counters>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Vnet {
    /// 系统已建立路由，直接使用应用传来的网卡，不执行桌面系统命令。
    #[cfg(target_os = "android")]
    pub(crate) fn android(
        vpn: crate::android::Vpn,
        mut netmap: watch::Receiver<Arc<Netmap>>,
        endpoint: Arc<Endpoint>,
    ) -> anyhow::Result<Self> {
        let initial = netmap.borrow_and_update().clone();
        let mtu = initial.network.adapter_mtu(i3t_vnet::DEFAULT_MTU);
        let tun = Tun::from_vpn(vpn.fd)?;
        let installed = Installed::mark(&endpoint);
        let counters = Arc::new(Counters::default());
        let internet = InternetFlows::default();
        let engine = Engine::new(Arc::new(tun), endpoint, netmap.clone(), counters.clone()).with_internet_flows(internet.clone());
        let (stop_tx, mut stop) = oneshot::channel();
        let (_, status) =
            watch::channel(Status::of(VnetState::Installed { device: "VpnService".to_owned(), mtu, names: NameService::Unknown }));
        let task = tokio::spawn(async move {
            let _installed = installed;
            let run = engine.run();
            tokio::pin!(run);
            loop {
                tokio::select! {
                    _ = &mut stop => break,
                    reason = &mut run => {
                        let _ = vpn.failed.send(reason.to_string());
                        break;
                    }
                    change = netmap.changed() => {
                        if change.is_err() {
                            break;
                        }
                        let next = netmap.borrow_and_update();
                        // 地址和路由归 Android 管理。旧网卡不能继续承载变更后的网络。
                        if next.me.virtual_ip != initial.me.virtual_ip || next.network.cidr != initial.network.cidr
                            || next.network.adapter_mtu(i3t_vnet::DEFAULT_MTU) != mtu {
                            let _ = vpn.failed.send("node.route_changed".into());
                            break;
                        }
                    }
                }
            }
        });
        Ok(Self { status, counters, internet, stop: Mutex::new(Some(stop_tx)), task: Mutex::new(Some(task)) })
    }

    /// 按本机配置（`[network]`）开始。装的过程在自己的任务里，状态从 [`report`](Self::report) 看。
    ///
    /// 名字服务开着的时候登记在 `own_listeners` 里：它只答本机来的查询，认的是来源地址，而出口替别的节点连
    /// "本节点的端口"时用的正是本机的地址，所以出口要知道这个监听在哪里、绕开它。
    pub(crate) fn start(
        state: crate::state::StateDir,
        network: Network,
        gateway: Option<String>,
        mode: InternetMode,
        netmap: watch::Receiver<Arc<Netmap>>,
        endpoint: Arc<Endpoint>,
        own_listeners: OwnListeners,
    ) -> Self {
        let counters = Arc::new(Counters::default());
        let internet = InternetFlows::default();
        let (stop_tx, stop) = oneshot::channel();
        let (status_tx, status) = watch::channel(Status::of(VnetState::Off));
        let task = if !network.enabled {
            // 防火墙的开关也关着时一条规则也不碰，留下的由 `i3t set firewall off` 那一下拆（Core 处理 `set` 时）。
            network.firewall.then(|| tokio::spawn(clean_leftovers("虚拟网卡已关闭")))
        } else if Platform::CURRENT == Platform::Other {
            tracing::info!("当前平台不支持虚拟网卡，仍可使用代理和端口转发");
            status_tx.send_replace(Status::of(VnetState::Unsupported));
            None
        } else {
            let parts = Parts {
                state,
                network,
                netmap,
                endpoint,
                own_listeners,
                counters: Arc::clone(&counters),
                internet: internet.clone(),
                gateway,
                mode,
                dns: network.exit_dns,
                firewall: network.firewall,
                mtu: network.mtu,
                offload: network.offload,
            };
            Some(tokio::spawn(supervise(parts, status_tx, stop)))
        };
        Self { status, counters, internet, stop: Mutex::new(Some(stop_tx)), task: Mutex::new(task) }
    }

    /// 现在的状态和这次运行以来的计数。
    pub(crate) fn report(&self) -> VnetReport {
        let Status { state, firewall } = self.status.borrow().clone();
        let traffic = self.counters.snapshot();
        VnetReport {
            state,
            firewall,
            sent_packets: traffic.sent_packets,
            sent_bytes: traffic.sent_bytes,
            received_packets: traffic.received_packets,
            received_bytes: traffic.received_bytes,
            dropped: traffic.dropped,
        }
    }

    /// 清理已安装的系统资源并等待完成。重复调用不产生副作用。
    pub(crate) async fn stop(&self) {
        if let Some(stop) = self.stop.lock().expect("vnet stop mutex poisoned").take() {
            // 任务已结束（如已关闭或当前平台不支持）时无接收方，忽略发送失败。
            let _ = stop.send(());
        }
        let task = self.task.lock().expect("vnet task mutex poisoned").take();
        if let Some(task) = task
            && let Err(error) = task.await
        {
            tracing::error!(%error, "虚拟网卡任务异常结束，系统中可能残留防火墙规则，将在下次启动时清理");
        }
    }
}

/// 公司模式的直出阻断。每个网络命名空间只有一套规则，它的状态也只在这里：底层 socket 要不要绕开阻断
/// （[`i3t_underlay::set_gateway_bypass`]）、桌面端的端口许可、巡检补哪些规则，都由这里写入或从这里得出，
/// 别处不另存一份。Core、节点任务、巡检和显式解锁都拿着同一把锁改它，所以迟到的巡检不会在用户确认退出后重新上锁。
static LOCK: Mutex<ClientLock> = Mutex::new(ClientLock::new());

fn client_lock() -> std::sync::MutexGuard<'static, ClientLock> {
    LOCK.lock().expect("client lock mutex poisoned")
}

/// 阻断落到系统上的那一层：Linux 上是 nft 和策略路由，桌面端是 PF、WFP 和端口许可。测试换成假的。
///
/// 巡检的每一轮调用 [`Self::protect`]、[`Self::guard`]、[`Self::route`]、[`Self::permit`]，见 [`ClientLock::reconcile`]。
trait Backend {
    /// 底层 socket（节点的 UDP 端口、控制器和中继的连接）要不要绕开阻断。整个进程只有一个开关，只在这里改。
    fn bypass(&mut self, on: bool);
    /// 上锁：从头装一遍基础阻断，不放行网卡。
    fn engage(&mut self, root: &std::path::Path) -> Result<(), CommandError>;
    /// 基础阻断还在：经网卡以外的业务都不通。被改过就按不放行网卡重装。不看网卡的参数，只用 `tunnel` 认出本程序的路由。
    fn protect(&mut self, tunnel: Option<&Plan>) -> Result<(), CommandError>;
    /// 网卡的防伪造规则还在。
    fn guard(&mut self, antispoof: &mut Antispoof) -> Result<(), CommandError>;
    /// 经网卡的路由和解析器，缺了就装。不放行。
    fn route(&mut self, plan: &Plan, dns: Option<Ipv4Addr>) -> Result<(), CommandError>;
    /// 放行经网卡的业务（`Some`），或者收回（`None`）。
    fn permit(&mut self, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError>;
    fn disable(&mut self, root: &std::path::Path) -> Result<(), CommandError>;
    fn node_started(&mut self, port: u16) -> Result<(), CommandError>;
    fn node_stopped(&mut self) -> Result<(), CommandError>;
}

/// 真的系统。
struct System;

impl Backend for System {
    fn bypass(&mut self, on: bool) {
        client::bypass(on);
    }
    fn engage(&mut self, root: &std::path::Path) -> Result<(), CommandError> {
        client::engage(&mut Shell, root)
    }
    fn protect(&mut self, tunnel: Option<&Plan>) -> Result<(), CommandError> {
        client::protect(&mut Shell, tunnel)
    }
    fn guard(&mut self, antispoof: &mut Antispoof) -> Result<(), CommandError> {
        antispoof.reconcile(&mut Shell)
    }
    fn route(&mut self, plan: &Plan, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
        client::route(&mut Shell, plan, dns)
    }
    fn permit(&mut self, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
        client::permit(&mut Shell, tunnel)
    }
    fn disable(&mut self, root: &std::path::Path) -> Result<(), CommandError> {
        client::disable(&mut Shell, root)?;
        if client::residual(&mut Shell)? {
            return Err(CommandError::Io { program: Program::Route, detail: "exit protection cleanup incomplete".to_owned() });
        }
        Ok(())
    }
    fn node_started(&mut self, port: u16) -> Result<(), CommandError> {
        client::start_node(port)
    }
    fn node_stopped(&mut self) -> Result<(), CommandError> {
        client::stop_node(&mut Shell)
    }
}

/// 经网卡上公网之前，这块网卡的防伪造规则必须在：不然局域网里的主机可以冒充覆盖网里的来源，经网关上网或者冒充出口回包。
/// 两种出口角色每次巡检都确认一次。
enum Antispoof {
    /// 桌面端不另装：Windows 是强主机模型，macOS 的拦截在客户端放行网卡的 PF 规则里。
    Exempt,
    /// Linux 上关了防火墙管理（`[network] firewall = false`）：程序不碰规则，规则不在，出口就不能用。
    Unmanaged,
    Rules(i3t_vnet::setup::Guard),
}

impl Antispoof {
    fn of(parts: &Parts, plan: &Plan) -> Self {
        match Platform::CURRENT {
            Platform::Linux if parts.firewall => Self::Rules(i3t_vnet::setup::Guard::new(plan)),
            Platform::Linux => Self::Unmanaged,
            _ => Self::Exempt,
        }
    }

    fn reconcile(&mut self, shell: &mut Shell) -> Result<(), CommandError> {
        match self {
            Self::Exempt => Ok(()),
            Self::Unmanaged => Err(CommandError::Io {
                program: Program::Nft,
                detail: "the company exit needs the adapter's anti-spoofing rules; [network] firewall is off".to_owned(),
            }),
            Self::Rules(guard) => guard.reconcile(shell),
        }
    }
}

/// 和 internet.active 的内容对应。只有明确关闭才进入 Releasing，巡检和冷启动都只能接着清理。
enum Protection {
    Off,
    On,
    Releasing(PathBuf),
}

/// 选择记录决定恢复方向。Protected 必须在读回本轮系统规则后才能对外报告，不能持久化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Off,
    Arming,
    Protected,
    Preparing,
    Finishing,
    Releasing,
    Review,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Arming => "arming",
            Self::Protected => "protected",
            Self::Preparing => "preparing",
            Self::Finishing => "finishing",
            Self::Releasing => "releasing",
            Self::Review => "review",
        }
    }
}

struct ClientLock {
    owner: Option<ownership::Lease>,
    gateway_cleanup: Option<PathBuf>,
    generation: u64,
    phase: Phase,
    scope: Option<i3t_vnet::ExitScope>,
    failure: Option<String>,
    verified: bool,
    retiring: Option<Plan>,
    state: Protection,
    /// 现在的网卡和它的出口设置。网卡建好就登记，不管第一次配置成没成；巡检据此补齐路由和放行，网卡关闭时注销。
    tunnel: Option<Tunnel>,
}

struct Tunnel {
    plan: Plan,
    dns: Option<Ipv4Addr>,
    antispoof: Antispoof,
    /// 引擎经网关收发的开关：最近一轮巡检确认了全部各项、系统里放行着才开。系统里的放行收回失败、收回到一半时，
    /// 业务也不经网关出去。
    ready: Gate,
}

/// 注销了（网卡关了、重新上锁、解锁）就关上开关：引擎可能还在跑，不能靠它自己停。
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.ready.set(false);
    }
}

impl ClientLock {
    const fn new() -> Self {
        Self {
            owner: None,
            gateway_cleanup: None,
            generation: 0,
            state: Protection::Off,
            tunnel: None,
            scope: None,
            verified: false,
            phase: Phase::Off,
            failure: None,
            retiring: None,
        }
    }

    fn on(&self) -> bool {
        matches!(self.state, Protection::On)
    }

    /// 本机状态和上报共用同一次判定。保护阶段只反映阻断，是否已经放行还取决于隧道。
    fn phase_and_route(&self, marker: Option<ExitLock>, selected: bool, protected: bool) -> (&'static str, bool) {
        let phase = match marker {
            Some(ExitLock::Releasing) => Phase::Releasing,
            _ if matches!(self.phase, Phase::Review | Phase::Preparing | Phase::Finishing) => self.phase,
            None if !selected && !self.on() => Phase::Off,
            None => Phase::Review,
            _ if protected => Phase::Protected,
            _ => Phase::Arming,
        };
        (phase.as_str(), phase == Phase::Protected && self.routed())
    }

    fn routed(&self) -> bool {
        self.on() && self.tunnel.as_ref().is_some_and(|tunnel| tunnel.ready.is_open())
    }

    /// 上锁：先让底层 socket 绕开，再装阻断。只有经网卡之外的放行（节点自己的 UDP、控制器和中继的连接）。
    fn engage(&mut self, backend: &mut impl Backend, root: &std::path::Path) -> Result<(), CommandError> {
        self.state = Protection::On;
        self.tunnel = None;
        // 先打开：之后新建的底层 socket 都带着标记（Linux）或者走物理网卡（桌面端），不会被刚装的阻断拦住。
        backend.bypass(true);
        backend.engage(root)
    }

    /// 先持久化用户的关闭决定，再撤规则。任何一层失败都不能使下一轮巡检重新安装已经撤掉的层。
    fn release(&mut self, backend: &mut impl Backend, root: &std::path::Path, platform: Platform) -> anyhow::Result<()> {
        let marker = root.join("internet.active");
        crate::state::ensure_not_reparse_or_symlink(&marker)?;
        match std::fs::read(&marker) {
            Ok(bytes) if bytes == b"server" => return Ok(()),
            Ok(bytes) if bytes == b"releasing" => return self.resume_release(backend, root),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            Err(_) if !self.on() => {
                // 旧版卸载可能已经删除状态目录。只有 Windows 可凭固定键核实并清理孤立的持久阻断。
                if platform == Platform::Windows {
                    backend.disable(root)?;
                }
                return Ok(());
            }
            _ => {}
        }
        crate::state::replace_config_file(&marker, b"releasing")?;
        self.resume_release(backend, root)
    }

    fn resume_release(&mut self, backend: &mut impl Backend, root: &std::path::Path) -> anyhow::Result<()> {
        self.tunnel = None;
        self.retiring = None;
        self.state = Protection::Releasing(root.to_owned());
        backend.bypass(false);
        self.maintain(backend)
    }

    fn maintain(&mut self, backend: &mut impl Backend) -> anyhow::Result<()> {
        self.retry_gateway_cleanup()?;
        if let Protection::Releasing(root) = &self.state {
            let config = root.join("config.toml");
            // 正常的关闭在写标记的同时已经改好了配置（[`begin_release`]）。配置里还选着出口，是那一步没做完，或者管理员
            // 离线恢复：不知道是谁要关的，按本机的人要关的算，controller 的许可一起收回，不然它马上又会锁上。
            let cleared = crate::config::Config::load(&config).and_then(|cfg| {
                if cfg.network.exit_node.is_some() {
                    use crate::config::Change;
                    crate::config::Config::apply(&config, &[Change::ExitNode(None), Change::ExitControl(false)])?;
                }
                Ok(())
            });
            backend.bypass(false);
            let removed = backend.disable(root);
            cleared?;
            removed?;
            match std::fs::remove_file(root.join("internet.active")) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => *self = Self::new(),
            }
        } else {
            self.reconcile(backend)?;
        }
        Ok(())
    }

    /// 网卡建好了：登记，然后巡检一轮。没就绪也登记着，之后的巡检接着配。`ready` 是引擎经网关收发的开关。
    fn attach(
        &mut self,
        backend: &mut impl Backend,
        plan: Plan,
        dns: Option<Ipv4Addr>,
        antispoof: Antispoof,
        ready: Gate,
    ) -> Result<(), CommandError> {
        if !self.on() || matches!(self.phase, Phase::Preparing | Phase::Finishing | Phase::Review) {
            return Err(CommandError::Io { program: Program::Route, detail: "company exit lock is not engaged".to_owned() });
        }
        ready.set(false);
        self.retiring = None;
        self.tunnel = Some(Tunnel { plan, dns, antispoof, ready });
        self.reconcile(backend)
    }

    /// 网卡关了：收回经网卡的放行，阻断留着。已经解锁时什么也不做：不能把用户刚撤掉的阻断装回去。
    fn detach(&mut self, backend: &mut impl Backend) -> Result<(), CommandError> {
        self.tunnel = None;
        self.retiring = None;
        if self.on() { backend.permit(None) } else { Ok(()) }
    }

    fn node_started(&mut self, backend: &mut impl Backend, port: u16) -> Result<(), CommandError> {
        if self.on() { backend.node_started(port) } else { Ok(()) }
    }

    fn node_stopped(&mut self, backend: &mut impl Backend) -> Result<(), CommandError> {
        self.tunnel = None;
        if self.on() { backend.node_stopped() } else { Ok(()) }
    }

    /// 巡检一轮。各项各自维护，一项出错不跳过别的项：
    ///
    /// - 基础阻断。不看网卡的参数，网卡那边出什么错都不妨碍它。待核查时也照常维护：那时没有网卡（[`Self::attach`] 不收），
    ///   只剩这一项，别的程序删了规则、重启后系统里什么都没有，都靠它补上。
    /// - 有网卡时：防伪造规则，它跟着网卡，解析器写错了也照样维护；解析器合法的话，经网卡的路由（和解析器）缺了就补。
    ///   路由不等基础阻断：阻断出了问题时业务进网卡，引擎不转，总比走物理网卡好。
    ///
    /// 全部在这一轮确认了才在系统里放行经网卡的业务，放行也确认了才打开引擎的开关。任何一项没确认（包括放行本身）就先关
    /// 开关，再收回系统里的放行：收回失败时，引擎也不经网关收发。
    ///
    /// 返回这一轮第一个没确认的那一项的错误。
    fn reconcile(&mut self, backend: &mut impl Backend) -> Result<(), CommandError> {
        if !self.on() {
            return Ok(());
        }
        let base = backend.protect(self.tunnel.as_ref().map(|tunnel| &tunnel.plan).or(self.retiring.as_ref()));
        self.verified = base.is_ok();
        let Some(tunnel) = &mut self.tunnel else {
            // 网卡关闭时没能收回的放行，在这里接着收。
            return base.and(backend.permit(None));
        };
        let guard = backend.guard(&mut tunnel.antispoof);
        let path = valid_dns(&tunnel.plan, tunnel.dns).and_then(|()| backend.route(&tunnel.plan, tunnel.dns));
        let permitted = base.and(guard).and(path).and_then(|()| backend.permit(Some((&tunnel.plan, tunnel.dns))));
        match permitted {
            Ok(()) => {
                tunnel.ready.set(true);
                Ok(())
            }
            Err(error) => {
                tunnel.ready.set(false);
                if let Err(withdraw) = backend.permit(None) {
                    tracing::error!(%withdraw, "收回经网卡的放行失败，引擎已停止经网关收发，下一轮重装阻断");
                }
                Err(error)
            }
        }
    }
}

/// 公司给的解析器要是公网地址，不能在本网络的网段里。本机配置写错了只是经网卡的放行不开，阻断照常。
fn valid_dns(plan: &Plan, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
    match dns {
        Some(ip) if ip == plan.own => Ok(()),
        Some(ip) if plan.cidr.contains(&ip) || i3t_model::internet::not_public(ip).is_some() => {
            Err(CommandError::Io { program: Program::Route, detail: format!("exit DNS {ip} is not a public address outside the network") })
        }
        _ => Ok(()),
    }
}

/// 公司模式的阻断现在开着（这个进程里上过锁、还没解）。要等锁：巡检可能正拿着它等一个慢的系统命令，别在异步任务里直接调。
pub(crate) fn switch_pending() -> bool {
    LOCK.try_lock().is_ok_and(|lock| lock.on() && lock.phase == Phase::Preparing)
}

pub(crate) fn client_locked() -> bool {
    client_lock().on()
}

/// 节点的 UDP 端口绑好了：桌面端放行它。
pub(crate) fn node_started(port: u16) -> Result<(), CommandError> {
    client_lock().node_started(&mut System, port)
}

/// 节点线程结束后再撤回底层端口（桌面端），避免重启网卡时切断仍在工作的控制器连接。
pub(crate) fn node_stopped() {
    if let Err(error) = client_lock().node_stopped(&mut System) {
        tracing::error!(%error, "撤回出口底层端口许可失败，将继续巡检");
    }
}

/// 每 [`RECHECK`] 巡检一次：网络管理器重载了路由或防火墙、第一次配置网卡没成，都在这里补上。
/// 原因变了才记日志，不然每 5 秒一条。
pub(crate) async fn watch_client() {
    let mut failure: Option<String> = None;
    loop {
        tokio::time::sleep(RECHECK).await;
        failure = blocking(move |_| {
            let mut lock = client_lock();
            let result = lock.maintain(&mut System);
            if lock.phase != Phase::Review {
                lock.failure = result.as_ref().err().map(ToString::to_string);
            }
            let releasing = matches!(lock.state, Protection::Releasing(_));
            let locked = lock.on();
            let routed = lock.routed();
            drop(lock);
            match result {
                Ok(()) => {
                    if failure.is_some() {
                        if locked {
                            tracing::info!(routed, "公司出口的阻断和放行恢复正常");
                        } else {
                            tracing::info!("公司出口保护已清理");
                        }
                    }
                    None
                }
                Err(error) => {
                    let detail = error.to_string();
                    if failure.as_deref() != Some(detail.as_str()) {
                        if releasing {
                            tracing::error!(%error, "公司出口的保护尚未完全撤销，每 5 秒重试清理");
                        } else {
                            tracing::error!(%error, "公司出口的阻断或经网卡的放行没能确认，业务暂停，每 5 秒重试");
                        }
                    }
                    Some(detail)
                }
            }
        })
        .await;
    }
}

pub(crate) struct ClientStatus {
    pub(crate) phase: String,
    pub(crate) guard: Option<bool>,
    pub(crate) scope: i3t_vnet::ExitScope,
    pub(crate) failure: Option<String>,
    pub(crate) routed: bool,
}

/// 配置提交、阻断、当前网卡的放行由同一把锁保护。不能把切换前的网关和切换后的路径拼成一次成功。
pub(crate) fn client_status(state: &crate::state::StateDir) -> anyhow::Result<(crate::config::Config, ClientStatus)> {
    let lock = client_lock();
    let config = crate::config::Config::load(&state.config_path())?;
    let marker = exit_lock(state.path());
    let mut failure = lock.failure.clone();
    let guard = if config.network.exit_node.is_none() && marker.is_none() {
        None
    } else if !lock.on() || !lock.verified {
        Some(false)
    } else {
        match client::protected(&mut Shell) {
            Ok(ok) => Some(ok),
            Err(error) => {
                failure = Some(error.to_string());
                None
            }
        }
    };
    let (phase, routed) = lock.phase_and_route(marker, config.network.exit_node.is_some(), guard == Some(true));
    Ok((config, ClientStatus { phase: phase.to_owned(), guard, scope: lock.scope.clone().unwrap_or_default(), failure, routed }))
}

/// 和 [`client_status`] 里的阶段和放行状态一样，只是阻断在不在按最近一次巡检算，不现去问系统：上报不能等系统命令。
/// 锁正被别人拿着（巡检在等系统命令、正在切换）时是 `None`，这时沿用上一次的。
pub(crate) fn client_progress(state: &crate::state::StateDir, selected: bool) -> Option<(&'static str, bool)> {
    let lock = LOCK.try_lock().ok()?;
    Some(lock.phase_and_route(exit_lock(state.path()), selected, lock.on() && lock.verified))
}

/// 出口正停在一件没做完的事上：还在解除、切换没提交、等管理员核对。这时照着 controller 定的改不了，也不能说已经照着做了。
pub(crate) fn unsettled(state: &crate::state::StateDir) -> Option<ExitProblem> {
    let lock = client_lock();
    if exit_lock(state.path()) == Some(ExitLock::Releasing) {
        return Some(ExitProblem::Releasing);
    }
    match lock.phase {
        Phase::Preparing => Some(ExitProblem::Switching),
        Phase::Review => Some(ExitProblem::Review),
        _ => None,
    }
}

/// 公司模式的直出阻断（客户端这一端的锁）在哪个阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitLock {
    /// 阻断着：选了出口，或者标记读不出来、被换成了链接（不能当成可以自动放开的样子）。
    Engaged,
    /// 用户明确关闭了公司模式，阻断还在逐层清理。
    Releasing,
}

/// 锁着（[`ExitLock`] 的哪个阶段都一样）时一律拒绝的操作。每一样要么拿走解锁要用的东西，要么换掉所在的网络：
///
/// - 关虚拟网卡：Linux 上服务的定义跟着去掉管理网络的权限（`service install --no-vnet`），阻断就再也拆不掉了。
/// - 关防火墙管理：公司出口的两端都要它，清理也靠它。
/// - 加入：锁着连不上新的 controller，也不该为了加入网络放开阻断。
/// - 离开：离开了原来的网络也解不开锁，机器只剩下断网。换网络要先关公司模式。
/// - 卸载：解锁要靠服务执行 `i3t set exit-node off`，状态目录里有它的记录。
///
/// 清理没完成之前，这些东西一样都不能少，所以两个阶段都拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locked {
    NetworkOff,
    FirewallOff,
    Join,
    Leave,
    Uninstall,
}

/// 锁现在在哪个阶段，没锁是 `None`。只看状态目录里的 `internet.active`：配置里的出口只是用户的选择，装没装阻断、
/// 清理完没有，都以这个标记为准（关闭公司模式之后配置里已经没有出口，清理可能还没完）。Core、命令行和安装程序都问这里。
#[must_use]
pub fn exit_lock(root: &std::path::Path) -> Option<ExitLock> {
    let marker = root.join("internet.active");
    // 损坏或读不出来的标记不能被当成可以自动清理的服务端标记。
    if crate::state::ensure_not_reparse_or_symlink(&marker).is_err() {
        return Some(ExitLock::Engaged);
    }
    match std::fs::read(marker) {
        Ok(bytes) if bytes == b"server" => None,
        Ok(bytes) if bytes == b"releasing" => Some(ExitLock::Releasing),
        Ok(_) => Some(ExitLock::Engaged),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(ExitLock::Engaged),
    }
}

pub(crate) async fn release_client(root: PathBuf) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || {
        let mut lock = client_lock();
        if exit_lock(&root).is_none() && !lock.on() {
            // 其他状态目录的 WFP 规则只能由持有主机管理权的离线恢复程序处理。
            return Ok(());
        }
        lock.release(&mut System, &root, Platform::CURRENT)
    })
    .await?
}

/// 在阻塞线程里执行系统命令。
async fn blocking<T: Send + 'static>(work: impl FnOnce(&mut Shell) -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(move || work(&mut Shell)).await.expect("执行系统命令的任务不会被取消，panic 了就让它传上来")
}

/// 这台机器上现在有的网卡的名字。清理残留规则时保留仍有对应网卡的规则，兼顾旧版本留下的设备。
#[must_use]
pub fn present_devices() -> Vec<String> {
    if_addrs::get_if_addrs().map(|interfaces| interfaces.into_iter().map(|interface| interface.name).collect()).unwrap_or_default()
}

/// 在虚拟网卡关闭（或初始化失败）时，清理上次残留的防火墙规则与原透明访问残留配置。权限不足时直接跳过（无权限节点也不会安装这些资源）。
/// Core 在 `i3t set network off`、`firewall off` 让节点停下之后也调用它：节点没在运行时也拆得掉。
pub(crate) async fn clean_leftovers(why: &'static str) {
    if missing_privilege().is_some() {
        return;
    }
    let present = present_devices();
    let removed = blocking(move |shell| setup::remove_leftovers(shell, Platform::CURRENT, &present)).await;
    match removed {
        Ok(0) => {}
        Ok(count) => tracing::info!(count, why, "已清理上次残留的虚拟网卡防火墙规则"),
        Err(error) => tracing::debug!(%error, "检查上次残留的虚拟网卡防火墙规则失败"),
    }
    remove_legacy().await;
}

/// 清理原透明访问（Linux）进程异常终止后残留的配置：这些残留会导致虚拟网卡不可达。
async fn remove_legacy() {
    if Platform::CURRENT != Platform::Linux || cfg!(test) {
        return;
    }
    let removed = blocking(|shell| {
        let found = legacy::Leftover::find(shell)?;
        found.remove(shell).map(|()| found)
    })
    .await;
    match removed {
        Ok(found) if !found.is_empty() => tracing::info!(?found, "已清理原透明访问残留的防火墙规则、路由和网卡"),
        Ok(_) => {}
        // 没有 nft 或者 ip 的机器上本来就没有过透明访问。
        Err(error) => tracing::debug!(%error, "检查原透明访问残留配置失败"),
    }
}

/// 虚拟网卡用到的节点的部分。
struct Parts {
    state: crate::state::StateDir,
    network: Network,
    internet: InternetFlows,
    gateway: Option<String>,
    mode: InternetMode,
    dns: Option<Ipv4Addr>,
    netmap: watch::Receiver<Arc<Netmap>>,
    endpoint: Arc<Endpoint>,
    /// 节点的程序自己在监听的地址的那张表，名字服务登记在里面。
    own_listeners: OwnListeners,
    counters: Arc<Counters>,
    firewall: bool,
    /// 网卡的 MTU（本机配置的 `[network] mtu`）。
    mtu: u16,
    /// 网卡和内核之间要不要一大块一大块地交接（本机配置的 `[network] offload`）。
    offload: bool,
}

impl Parts {
    fn exit_dns(&self, map: &Netmap) -> Option<Ipv4Addr> {
        match self.mode {
            InternetMode::Client { gateway, .. }
                if map.exit_managed(gateway) || self.network.exit_mode == crate::config::ExitMode::Subnets =>
            {
                Some(map.me.virtual_ip)
            }
            InternetMode::Client { gateway, .. } => map.exit_dns(gateway, self.dns).or(Some(map.me.virtual_ip)),
            _ => None,
        }
    }

    fn interface<'a>(&'a self, map: &'a Netmap) -> Option<&'a str> {
        map.me.exit.as_ref().and_then(|role| role.internet_interface.as_deref()).or(self.gateway.as_deref())
    }

    fn policy_changed(&self, a: &Netmap, b: &Netmap) -> bool {
        match self.mode {
            InternetMode::Client { gateway, .. } => {
                self.exit_dns(a) != self.exit_dns(b)
                    || a.exit_subnets(gateway) != b.exit_subnets(gateway)
                    || a.exit_domains(gateway) != b.exit_domains(gateway)
                    || a.exit_managed(gateway) != b.exit_managed(gateway)
            }
            InternetMode::Gateway { .. } => {
                self.interface(a) != self.interface(b)
                    || a.me.exit.as_ref().map(|e| &e.internet_subnets) != b.me.exit.as_ref().map(|e| &e.internet_subnets)
            }
            InternetMode::Off => false,
        }
    }

    fn shape(&self, netmap: &Netmap) -> Shape {
        Shape::of(Platform::CURRENT, self.mtu, self.offload, &netmap.network)
    }
}

/// 网卡照什么建：本机的配置和网络的设置合起来算出来的。netmap 换了、算出来的不一样了，网卡就重装一遍。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    mtu: u16,
    offload: bool,
}

impl Shape {
    /// MTU：本机另外设了就用本机的，没有就用网络的默认值。分段卸载：网络和本机都开着才用，而且只有 Linux 上有这回事，
    /// 别的平台上网络的开关怎么变都不用重装。
    fn of(platform: Platform, local_mtu: u16, local_offload: bool, network: &i3t_model::netmap::Network) -> Self {
        Self { mtu: network.adapter_mtu(local_mtu), offload: platform == Platform::Linux && local_offload && network.vnet_offload }
    }
}

/// 虚拟网卡主循环：初始化、响应 netmap 变更、定期检查地址段重叠，并在收到停止信号时清理。
async fn supervise(parts: Parts, status: watch::Sender<Status>, mut stop: oneshot::Receiver<()>) {
    if !parts.firewall {
        tracing::info!("虚拟网卡防火墙规则管理已关闭，程序不会修改任何防火墙规则");
    }
    remove_legacy().await;
    let mut netmap = parts.netmap.clone();
    let mut recheck = tokio::time::interval_at(tokio::time::Instant::now() + RECHECK, RECHECK);
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let current = Arc::clone(&netmap.borrow_and_update());
        let mut generation = None;
        if matches!(parts.mode, InternetMode::Client { .. }) {
            let (state, network, map) = (parts.state.clone(), parts.network, current.clone());
            match blocking(move |_| selection::refresh(&state, network, &map)).await {
                Ok(epoch) => generation = Some(epoch),
                Err(error) => {
                    tracing::warn!(%error, "无法同步公司出口保护范围");
                    tokio::select! { _ = &mut stop => break, _ = tokio::time::sleep(RECHECK) => continue }
                }
            }
        }
        let mut engine: Option<JoinHandle<Stopped>> = None;
        let mut session = match Session::open(&parts, &current, generation).await {
            Ok((session, running)) => {
                tracing::info!(device = session.device_name, ?session.status, "虚拟网卡装好了");
                status.send_replace(session.status.clone());
                engine = Some(running);
                Some(session)
            }
            Err(cause) => {
                tracing::warn!(?cause, "虚拟网卡初始化失败，代理和端口转发仍可用");
                status.send_replace(Status::of(VnetState::Failed { cause }));
                if parts.firewall {
                    clean_leftovers("虚拟网卡初始化失败").await;
                }
                None
            }
        };
        let reinstall = loop {
            // 装着的要查会不会被切断；因为重叠或者网卡坏了没装的要查能不能再装。别的原因（权限、驱动）不会自己没了。
            let watching = session.is_some()
                || matches!(
                    &status.borrow().state,
                    VnetState::Failed { cause: VnetCause::RangeInUse { .. } | VnetCause::DeviceFailed { .. } }
                );
            let engine_done = async {
                match engine.as_mut() {
                    Some(running) => running.await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = &mut stop => break false,
                changed = netmap.changed() => {
                    if changed.is_err() {
                        break false;
                    }
                    let next = Arc::clone(&netmap.borrow_and_update());
                    if next.me.virtual_ip != current.me.virtual_ip || next.network.cidr != current.network.cidr {
                        tracing::info!("本节点虚拟 IP 或网络地址段已变更，将重新初始化虚拟网卡");
                        break true;
                    }
                    if parts.policy_changed(&current, &next) {
                        if let InternetMode::Gateway { ready, .. } = &parts.mode { ready.set(None); }
                        tracing::info!("公司出口策略已更改，将在直出保护下重新配置网卡");
                        break true;
                    }
                    let (was, now) = (parts.shape(&current), parts.shape(&next));
                    if was != now {
                        tracing::info!(?was, ?now, "网络虚拟网卡 MTU 或分片卸载配置已变更，将重新初始化虚拟网卡");
                        break true;
                    }
                    if let Some(session) = session.as_mut()
                        && !next.network.domain.eq_ignore_ascii_case(&session.domain)
                    {
                        session.rename(&next.network.domain).await;
                        status.send_replace(session.status.clone());
                    }
                }
                ended = engine_done => {
                    // 结果已经取走：任务的句柄不能再等第二次（会 panic），所以不管是哪种结果都先清掉。
                    // 任务结束时网卡已经释放，路径层那边的开关也跟着关了。
                    engine = None;
                    let detail = match ended {
                        Ok(Stopped::Device(error)) => error.to_string(),
                        Ok(Stopped::Closed) => break false,
                        Err(error) => error.to_string(),
                    };
                    tracing::warn!(%detail, "虚拟网卡运行异常，将先清理资源，再尝试重新初始化");
                    if let Some(session) = session.take() {
                        session.close(None).await;
                    }
                    status.send_replace(Status::of(VnetState::Failed { cause: VnetCause::DeviceFailed { detail } }));
                }
                _ = recheck.tick(), if watching => {
                    // 网关的转发每次都对一次账：上游、规则、本机地址有变化只影响转不转发，不重装网卡。
                    if let Some(installed) = session.as_mut()
                        && let Some(role) = installed.gateway.take()
                    {
                        installed.gateway = Some(role.reconcile().await);
                    }
                    let cidr = netmap.borrow().network.cidr;
                    let own = session.as_ref().map(|session| session.device_name.clone());
                    match blocking(move |shell| overlap::find(shell, Platform::CURRENT, cidr, own.as_deref())).await {
                        Ok(Some(with)) => {
                            if let Some(installed) = session.take() {
                                tracing::warn!(%with, "虚拟网络地址段与本机新增网络重叠，立即停用并清理虚拟网卡以避免影响本机网络通信；重叠解除后将重新初始化");
                                installed.close(engine.take()).await;
                            }
                            let failed = Status::of(VnetState::Failed { cause: VnetCause::RangeInUse { with } });
                            status.send_if_modified(|current| {
                                if *current == failed {
                                    return false;
                                }
                                *current = failed;
                                true
                            });
                        }
                        Ok(None) if session.is_none() => {
                            tracing::info!("地址段重叠已解除（或可重试初始化虚拟网卡），将重新初始化虚拟网卡");
                            break true;
                        }
                        Ok(None) => {}
                        Err(error) => tracing::debug!(%error, "检查地址段是否与本机网络重叠失败，本次保持当前状态不变"),
                    }
                }
            }
        };
        if let Some(session) = session.take() {
            session.close(engine.take()).await;
        }
        if !reinstall {
            status.send_replace(Status::of(VnetState::Off));
            return;
        }
    }
}

/// 装好了的虚拟网卡。
struct Session {
    device_name: String,
    plan: Plan,
    domain: String,
    firewall: bool,
    status: Status,
    names: Option<NameResponder>,
    /// 本节点是公司出口网关时的转发。
    gateway: Option<GatewayRole>,
    /// 本节点经公司出口上网：网卡登记在直出阻断里（[`ClientLock::attach`]），关闭时注销。
    is_client: bool,
}

/// 本节点作为公司出口网关时的转发：对账的状态，和交给引擎的结果。
#[derive(Default, Clone)]
pub(crate) struct GatewayStatus {
    pub(crate) phase: &'static str,
    pub(crate) wan: bool,
    pub(crate) subnets: Vec<Ipv4Net>,
}

static GATEWAY: Mutex<GatewayStatus> = Mutex::new(GatewayStatus { phase: "off", wan: false, subnets: Vec::new() });

pub(crate) fn gateway_status() -> GatewayStatus {
    GATEWAY.lock().expect("gateway status").clone()
}

struct GatewayRole {
    root: PathBuf,
    claimed: bool,
    configured: Vec<Ipv4Net>,
    antispoof: Antispoof,
    forwarding: i3t_vnet::gateway::Forwarding,
    ready: Readiness,
    /// 上一次对账没成的原因。只在它变了的时候记日志，不然每 5 秒一条。
    failure: Option<String>,
}

impl GatewayRole {
    /// 对一次账，把能不能转发交给引擎：防伪造规则、转发规则、上游、本机地址这一轮都确认了才转发。
    /// 防伪造规则和转发规则各自维护，一项出错不跳过另一项。
    async fn reconcile(self) -> Self {
        let (mut role, result) = blocking(move |shell| {
            let mut role = self;
            let result = (|| -> anyhow::Result<_> {
                if !role.claimed {
                    selection::claim_gateway(&role.root)?;
                    role.claimed = true;
                }
                let guard = role.antispoof.reconcile(shell);
                Ok(guard.and(role.forwarding.reconcile(shell))?)
            })();
            (role, result)
        })
        .await;
        match result {
            Ok(local) => {
                let phase = if local.wan && role.configured.iter().all(|net| local.subnets.contains(net)) { "ready" } else { "partial" };
                *GATEWAY.lock().expect("gateway status") = GatewayStatus { phase, wan: local.wan, subnets: local.subnets.clone() };
                if role.ready.set(Some(local)) {
                    tracing::info!("公司出口网关可以转发了");
                }
                role.failure = None;
            }
            Err(error) => {
                *GATEWAY.lock().expect("gateway status") = GatewayStatus { phase: "paused", ..GatewayStatus::default() };
                role.ready.set(None);
                let detail = error.to_string();
                if role.failure.as_deref() != Some(detail.as_str()) {
                    tracing::warn!(%error, "公司出口网关暂时不能转发，组网照常，每 5 秒重试");
                    role.failure = Some(detail);
                }
            }
        }
        role
    }
}

/// 路径层那边"虚拟网卡装着"的开关（`Endpoint::set_vnet_installed`）：创建时打开，丢弃时关上。
///
/// 网卡建成功之后创建，和网卡走同一条路：[`Session::open`] 中途被取消时一起丢弃，装好之后交给搬包的任务，和网卡
/// 一起在它手里。任务停了（被取消、网卡坏了、panic 了都一样）网卡就释放了，开关跟着关上，不需要谁另外来关。
/// 监督任务自己出了事而搬包的任务还在跑时，网卡还在，开关也还开着。
///
/// 是一个开关，不是计数：监督循环里旧的网卡一定先等搬包的任务停下才建新的（[`Session::close`]），同一时刻最多有一个。
struct Installed(Arc<Endpoint>);

impl Installed {
    fn mark(endpoint: &Arc<Endpoint>) -> Self {
        endpoint.set_vnet_installed(true);
        Self(Arc::clone(endpoint))
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        self.0.set_vnet_installed(false);
    }
}

/// 开着的名字服务：回答查询的任务（socket 在它手里），和它在"程序自己的监听"里的登记。
struct NameResponder {
    task: JoinHandle<()>,
    /// 任务停下、socket 关掉之后才撤销（[`Session::close`]）。
    _claim: [Claim; 2],
}

impl Session {
    /// 装上：查权限和重叠、建网卡、加防火墙规则、开名字服务、开始搬包（返回的第二项是搬包的任务）。
    /// 失败时系统里什么都不留，返回原因。
    async fn open(parts: &Parts, netmap: &Netmap, generation: Option<u64>) -> Result<(Self, JoinHandle<Stopped>), VnetCause> {
        let platform = Platform::CURRENT;
        if let Some(missing) = missing_privilege() {
            return Err(VnetCause::NoPermission { missing: vec![missing.to_owned()] });
        }
        let (own, cidr) = (netmap.me.virtual_ip, netmap.network.cidr);
        // Windows 平台虚拟网卡名称固定：若上次残留适配器仍存在（携带本节点地址），属于本节点自身设备，可复用而不视为地址段重叠。
        let ours = (platform == Platform::Windows).then_some(i3t_vnet::device::WINDOWS_NAME);
        match blocking(move |shell| overlap::find(shell, platform, cidr, ours)).await {
            Ok(Some(with)) => return Err(VnetCause::RangeInUse { with }),
            Ok(None) => {}
            Err(error) => return Err(setup::cause(error)),
        }
        let shape = parts.shape(netmap);
        let spec =
            DeviceSpec::new(platform, own, cidr, std::env::current_exe().ok().as_deref()).with_mtu(shape.mtu).with_offload(shape.offload);
        let mtu = spec.mtu;
        let tun = tokio::task::spawn_blocking(move || Tun::create(&spec))
            .await
            .map_err(|error| VnetCause::DeviceFailed { detail: error.to_string() })?
            .map_err(device_cause)?;
        // 网卡的网段路由从这一刻起就在了。马上告诉路径层：它不再把这个网段里的地址当直连地址，已经在用的撤掉。
        // 这不是防环的手段（那是引擎的规则），所以不用等路径层处理完，和下面装规则、开名字服务的先后也无关。
        // 这个函数中途被取消时，它和网卡一起丢弃。
        let installed = Installed::mark(&parts.endpoint);
        let device_name = tun.name().to_owned();
        tracing::info!(device = device_name, offload = %tun.offload(), "虚拟网卡建好了");
        let plan = Plan { device: device_name.clone(), own, cidr };
        let firewall = if parts.firewall {
            let present = present_devices();
            let leftovers = blocking(move |shell| setup::remove_leftovers(shell, platform, &present)).await;
            if let Ok(removed @ 1..) = leftovers {
                tracing::info!(removed, "已清理上次残留且对应网卡已不存在的防火墙规则");
            }
            let firewall = blocking({
                let plan = plan.clone();
                move |shell| setup::install_firewall(shell, platform, &plan)
            })
            .await;
            log_firewall(&firewall);
            firewall
        } else {
            Firewall::default()
        };
        // 公司出口的两种角色都不决定网卡装不装：防伪造规则、转发、路由和放行没确认时只是暂时不经这块网卡上网，组网照常，
        // 每次巡检都重新确认一遍。
        let mut gateway = None;
        if let (Some(interface), InternetMode::Gateway { ready, .. }) = (parts.interface(netmap), &parts.mode) {
            let subnets = netmap.me.exit.as_ref().map_or(&[][..], |e| e.internet_subnets.as_slice());
            *GATEWAY.lock().expect("gateway status") = GatewayStatus { phase: "checking", ..GatewayStatus::default() };
            match i3t_vnet::gateway::Forwarding::new(&plan, interface).and_then(|mut f| {
                f.set_subnets(subnets)?;
                Ok(f)
            }) {
                Ok(forwarding) => {
                    let root = parts.state.path().to_owned();
                    let role = GatewayRole {
                        root,
                        claimed: false,
                        configured: subnets.to_vec(),
                        antispoof: Antispoof::of(parts, &plan),
                        forwarding,
                        ready: ready.clone(),
                        failure: None,
                    };
                    gateway = Some(role.reconcile().await);
                }
                Err(error) => {
                    *GATEWAY.lock().expect("gateway status") = GatewayStatus { phase: "paused", ..GatewayStatus::default() };
                    tracing::warn!(%error, "公司出口网关的设置有误，这块网卡不做转发");
                }
            }
        }
        let (names, responder) = start_names(parts, own, &device_name, &netmap.network.domain).await;
        let is_client = matches!(parts.mode, InternetMode::Client { .. });
        if let InternetMode::Client { ready, .. } = &parts.mode {
            let dns = if responder.is_none()
                || parts.network.exit_mode == crate::config::ExitMode::Subnets
                    && blocking(|_| client_lock().scope.as_ref().is_none_or(|s| s.domains.is_empty())).await
            {
                None
            } else {
                parts.exit_dns(netmap)
            };
            let (tunnel, dns, antispoof, ready) = (plan.clone(), dns, Antispoof::of(parts, &plan), ready.clone());
            if let Err(error) = blocking(move |_| {
                let mut lock = client_lock();
                if Some(lock.generation) != generation {
                    ready.set(false);
                    return Ok(());
                }
                lock.attach(&mut System, tunnel, dns, antispoof, ready)
            })
            .await
            {
                tracing::warn!(%error, "公司出口的路由和放行还没有确认，直出保持阻断，巡检时接着配");
            }
        }
        let engine = Engine::new(Arc::new(tun), Arc::clone(&parts.endpoint), parts.netmap.clone(), Arc::clone(&parts.counters))
            .with_internet(parts.mode.clone())
            .with_internet_flows(parts.internet.clone());
        // 开关交给搬包的任务：网卡在它手里，它停了开关才关。两样东西先后丢弃，谁先谁后无所谓（只差在同一次丢弃里）。
        let engine = tokio::spawn(async move {
            let _installed = installed;
            engine.run().await
        });
        let status = Status { state: VnetState::Installed { device: device_name.clone(), mtu, names }, firewall };
        let session = Self {
            device_name,
            plan,
            gateway,
            is_client,
            domain: netmap.network.domain.clone(),
            firewall: parts.firewall,
            status,
            names: responder,
        };
        Ok((session, engine))
    }

    /// 网络域名变更后重新配置系统解析器（内置 DNS 服务自动跟随最新 netmap）。
    async fn rename(&mut self, domain: &str) {
        tracing::info!(domain, "网络域名已变更，正在重新配置名称解析");
        self.domain = domain.to_owned();
        let names = configure_resolver(&self.device_name, domain, self.plan.own).await;
        if let VnetState::Installed { names: current, .. } = &mut self.status.state {
            *current = names;
        }
    }

    /// 清理虚拟网卡：停止数据转发（`engine`，已停止时为 `None`）与 DNS 服务，释放网卡（连同其地址、路由和路径层那边
    /// "装着"的开关），拆防火墙规则。先后有讲究：
    ///
    /// 1. 等搬包的任务真的停下来，网卡才算释放，路径层也在这一刻知道它没装了。在这之前防伪造规则不能拆：虚拟 IP 还在，
    ///    局域网里的主机可以冒充覆盖网里的来源。
    /// 2. 网卡一释放就拆规则，中间不放别的命令：这个网段里的地址从这一刻起是真实网络里的主机，而规则里按网段丢包的
    ///    那一条（Linux）还拦着它们。拆网卡常常正是因为这个网段和刚接入的局域网重叠，本机马上要和它们通信。
    /// 3. DNS 服务的 socket 关了，才撤销它在"程序自己的监听"里的登记。
    ///
    /// 系统解析器里这块网卡的配置不在这里撤：网卡一释放，systemd-resolved 就忘掉它上面的设置
    /// （`tests/platform/resolved` 关掉虚拟网卡的那一步看着这一点）。以前这里先调一次 `resolvectl revert`，只为状态整洁，
    /// 命令慢的时候后面的规则就跟着拆得晚。
    async fn close(self, engine: Option<JoinHandle<Stopped>>) {
        if let Some(names) = &self.names {
            names.task.abort();
        }
        if let Some(engine) = engine {
            engine.abort();
            // 任务是被取消的，它的结果只会是"已取消"。它停了，手里的网卡和路径层那边的开关才丢掉。
            let _stopped = engine.await;
        }
        // 网卡已经释放，路径层也知道了（`engine` 是 `None` 时，任务自己停下来的那一刻就是）。
        if self.is_client {
            blocking(|_| {
                if let Err(error) = client_lock().detach(&mut System) {
                    tracing::error!(%error, "网卡关闭后恢复直出保护失败");
                }
            })
            .await;
        }
        if let Some(role) = &self.gateway {
            role.ready.set(None);
            if role.claimed {
                let root = role.root.clone();
                if let Err(error) = blocking(move |_| client_lock().close_gateway(&root)).await {
                    tracing::warn!(%error, "未能清理出口规则，巡检时继续清理");
                }
            } else if client_lock().gateway_cleanup.is_none() {
                *GATEWAY.lock().expect("gateway status") = GatewayStatus { phase: "off", ..GatewayStatus::default() };
            }
        }
        if self.firewall {
            let (platform, device) = (Platform::CURRENT, self.device_name.clone());
            match blocking(move |shell| setup::remove_firewall(shell, platform, &device)).await {
                Ok(()) => {}
                Err(error) => tracing::warn!(%error, "虚拟网卡防火墙规则未完全清理，将在下次启动时继续清理"),
            }
        }
        // 等待 DNS 服务的 socket 真正关闭后，再将其从自有监听表中注销。
        if let Some(NameResponder { task, _claim }) = self.names {
            // 任务是被取消的，它的结果只会是"已取消"。
            let _ = task.await;
        }
        tracing::info!(device = self.device_name, "虚拟网卡已清理");
    }
}

/// 记录各条防火墙规则的安装结果。
fn log_firewall(firewall: &Firewall) {
    for (rule, state) in [("accept", &firewall.accept), ("guard", &firewall.guard)] {
        match state {
            RuleState::On => tracing::info!(rule, "虚拟网卡防火墙规则已安装"),
            RuleState::Failed { cause } => {
                tracing::warn!(rule, ?cause, "虚拟网卡防火墙规则安装失败。虚拟网卡仍可用，相关流量由本机防火墙规则处理。")
            }
            RuleState::Unsupported => tracing::info!(rule, "当前平台不安装该防火墙规则"),
            RuleState::NotNeeded => tracing::info!(rule, "当前主机无需安装该防火墙规则"),
            RuleState::Off | RuleState::Unknown => {}
        }
    }
}

/// 将虚拟网卡创建或运行故障转换为上报状态的原因码。
fn device_cause(error: DeviceError) -> VnetCause {
    match error {
        DeviceError::NoPermission { missing, .. } => VnetCause::NoPermission { missing: vec![missing] },
        DeviceError::NoDevice { detail } => VnetCause::NoDevice { detail },
        DeviceError::DriverMissing { path } => VnetCause::DriverMissing { path: path.display().to_string() },
        DeviceError::Failed(error) => VnetCause::DeviceFailed { detail: error.to_string() },
        DeviceError::Unsupported => VnetCause::DeviceFailed { detail: "当前平台暂不支持虚拟网卡功能".to_owned() },
    }
}

/// 启动内置 DNS 服务（本节点虚拟 IP 的 53 端口），Linux 上同时配置 systemd-resolved 将网络域名转发至该服务。
/// Windows 和 macOS 上不修改系统解析器，可通过 `i3t hosts` 配置名称解析。
async fn start_names(parts: &Parts, own: Ipv4Addr, device: &str, domain: &str) -> (NameService, Option<NameResponder>) {
    let address = SocketAddr::from((own, i3t_vnet::DNS_PORT));
    // 先登记再绑定：绑定后即开始响应查询，出口必须在此之前知晓该地址不可从本机访问。绑定失败时登记随凭据自动撤销。
    // 每次初始化虚拟网卡仅尝试启动一次 DNS 服务，绑定失败不重试，不会重复登记。
    let claim = parts.own_listeners.claim(OwnListener { protocol: ForwardProtocol::Udp, local: address, forward: None });
    let socket = match UdpSocket::bind(address).await {
        Ok(socket) => socket,
        Err(error) => {
            tracing::warn!(%address, %error, "DNS 服务启动失败，仍可通过虚拟 IP 访问");
            return (NameService::Failed { cause: bind_cause(address, &error) }, None);
        }
    };
    let tcp_claim = parts.own_listeners.claim(OwnListener { protocol: ForwardProtocol::Tcp, local: address, forward: None });
    let tcp = match tokio::net::TcpListener::bind(address).await {
        Ok(socket) => socket,
        Err(error) => return (NameService::Failed { cause: bind_cause(address, &error) }, None),
    };
    let task = dns::start(parts, own, socket, tcp).await;
    (configure_resolver(device, domain, own).await, Some(NameResponder { task, _claim: [claim, tcp_claim] }))
}

async fn configure_resolver(device: &str, domain: &str, own: Ipv4Addr) -> NameService {
    if Platform::CURRENT != Platform::Linux {
        return NameService::NoResolver;
    }
    let (device, domain) = (device.to_owned(), domain.to_owned());
    let service = blocking(move |shell| setup::configure_resolver(shell, &device, &domain, own)).await;
    match &service {
        NameService::NoResolver => {
            tracing::info!("systemd-resolved 不可用。可通过 hosts 文件配置名称解析（i3t hosts），也可直接使用虚拟 IP 访问。");
        }
        NameService::Failed { cause } => tracing::warn!(?cause, "配置 systemd-resolved 失败，名称解析不可用，仍可通过虚拟 IP 访问"),
        NameService::Resolved | NameService::Unknown => {}
    }
    service
}

/// netmap 里的名字：本节点能访问的对端，加上自己。名字服务和 `i3t hosts` 答的都是它。
#[must_use]
pub fn names_of(netmap: &Netmap) -> Names {
    let peers = netmap.peers.iter().filter(|peer| peer.outbound).map(|peer| (peer.name.clone(), peer.virtual_ip));
    Names::new(&netmap.network.domain, peers.chain([(netmap.me.name.clone(), netmap.me.virtual_ip)]))
}

fn bind_cause(address: SocketAddr, error: &io::Error) -> VnetCause {
    match error.kind() {
        io::ErrorKind::AddrInUse => VnetCause::PortInUse { address },
        io::ErrorKind::PermissionDenied => VnetCause::NoPermission { missing: vec!["CAP_NET_BIND_SERVICE".to_owned()] },
        _ => VnetCause::BindFailed { address, detail: error.to_string() },
    }
}

/// 供本机命令（`i3t network status`）查询当前主机上疑似由本程序创建的网卡及其 IPv4 地址。`cidr` 为虚拟网络地址段（若已知）：
/// macOS 的 utun 无法区分创建者，仅匹配地址落在虚拟网络地址段内的接口。
#[must_use]
pub fn devices(cidr: Option<Ipv4Net>) -> Vec<(String, Ipv4Net)> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    interfaces
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(v4) => Ipv4Net::new(v4.ip, v4.prefixlen).ok().map(|net| (interface.name, net)),
            if_addrs::IfAddr::V6(_) => None,
        })
        .filter(|(name, net)| {
            i3t_vnet::is_device_name(name)
                || (Platform::CURRENT == Platform::MacOs && name.starts_with("utun") && cidr.is_some_and(|cidr| cidr.contains(&net.addr())))
        })
        .collect()
}

/// 程序旁边的驱动文件（Windows 的 `wintun.dll`）在哪里找；不是 Windows 时是 `None`。
#[must_use]
pub fn driver_path() -> Option<PathBuf> {
    DeviceSpec::new(Platform::CURRENT, Ipv4Addr::UNSPECIFIED, Ipv4Net::default(), std::env::current_exe().ok().as_deref()).driver
}

/// 给 Core 的测试用：阻断的状态整个进程只有一份，用它的测试一个一个来，各自从没上锁开始。
#[cfg(test)]
pub(crate) mod testing {
    use super::{ClientLock, client, client_lock};
    use std::sync::atomic::Ordering::SeqCst;

    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    pub(crate) async fn alone() -> tokio::sync::MutexGuard<'static, ()> {
        let alone = ONE_AT_A_TIME.lock().await;
        release_is_stuck(false);
        reset();
        alone
    }

    /// 像刚启动的进程那样，从没上过锁。
    pub(crate) fn reset() {
        *client_lock() = ClientLock::new();
    }

    /// 系统撤不掉阻断的规则：解除停在 `releasing`，直到再调用一次放开。
    pub(crate) fn release_is_stuck(stuck: bool) {
        client::STUCK.store(stuck, SeqCst);
    }

    /// 停在等管理员核对的阶段。
    pub(crate) fn needs_review() {
        client_lock().phase = super::Phase::Review;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::testing::netmap;

    /// 记下阻断的每一步，可以让某一步失败。不碰进程里真正的开关：别的测试的节点还在用它。
    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        bypass: bool,
        failing: Vec<&'static str>,
    }

    impl Fake {
        fn step(&mut self, name: &'static str, detail: String) -> Result<(), CommandError> {
            self.calls.push(detail);
            if self.failing.contains(&name) {
                return Err(CommandError::Io { program: Program::Ip, detail: format!("{name} failed") });
            }
            Ok(())
        }
        fn taken(&mut self) -> Vec<String> {
            std::mem::take(&mut self.calls)
        }
    }

    impl Backend for Fake {
        fn bypass(&mut self, on: bool) {
            self.bypass = on;
        }
        fn engage(&mut self, _: &std::path::Path) -> Result<(), CommandError> {
            self.step("engage", "engage".to_owned())
        }
        fn protect(&mut self, tunnel: Option<&Plan>) -> Result<(), CommandError> {
            self.step("protect", format!("protect {}", tunnel.map_or("-", |plan| plan.device.as_str())))
        }
        fn guard(&mut self, _: &mut Antispoof) -> Result<(), CommandError> {
            self.step("guard", "guard".to_owned())
        }
        fn route(&mut self, plan: &Plan, _: Option<Ipv4Addr>) -> Result<(), CommandError> {
            self.step("route", format!("route {}", plan.device))
        }
        fn permit(&mut self, tunnel: Option<(&Plan, Option<Ipv4Addr>)>) -> Result<(), CommandError> {
            self.step("permit", format!("permit {}", tunnel.map_or("-", |(plan, _)| plan.device.as_str())))
        }
        fn disable(&mut self, _: &std::path::Path) -> Result<(), CommandError> {
            self.step("disable", "disable".to_owned())
        }
        fn node_started(&mut self, port: u16) -> Result<(), CommandError> {
            self.step("node_started", format!("node {port}"))
        }
        fn node_stopped(&mut self) -> Result<(), CommandError> {
            self.step("node_stopped", "node stopped".to_owned())
        }
    }

    fn tunnel() -> Plan {
        Plan { device: "i3t0".to_owned(), own: Ipv4Addr::new(10, 66, 0, 2), cidr: "10.66.0.0/16".parse().unwrap() }
    }

    fn engaged() -> (ClientLock, Fake) {
        let (mut lock, mut system) = (ClientLock::new(), Fake::default());
        lock.engage(&mut system, std::path::Path::new("/state")).unwrap();
        system.taken();
        (lock, system)
    }

    fn ready(lock: &ClientLock) -> bool {
        lock.routed()
    }

    /// 底层 socket 绕不绕开阻断只跟着锁走：上锁就绕开，明确解锁才恢复。以前它在节点启动时另算一份，
    /// 离开网络后再解锁，开关还开着，重新加入时拨不通 controller。
    #[test]
    fn the_underlay_bypass_follows_the_lock_and_nothing_else() {
        let (mut lock, mut system) = (ClientLock::new(), Fake::default());
        lock.engage(&mut system, std::path::Path::new("/state")).unwrap();
        assert!(system.bypass && lock.on());
        lock.node_started(&mut system, 20330).unwrap();
        lock.node_stopped(&mut system).unwrap();
        assert!(system.bypass, "节点停了，阻断还在，开关也还开着");
        system.failing = vec!["disable"];
        let root = tempfile::tempdir().unwrap();
        assert!(lock.release(&mut system, root.path(), Platform::CURRENT).is_err());
        assert!(!system.bypass && exit_lock(root.path()) == Some(ExitLock::Releasing));
        system.failing.clear();
        lock.maintain(&mut system).unwrap();
        assert_eq!(exit_lock(root.path()), None);
        assert!(!system.bypass && !lock.on());
        assert_eq!(system.taken(), ["engage", "node 20330", "node stopped", "disable", "disable"]);
    }

    #[test]
    fn only_explicit_off_on_windows_attempts_orphan_cleanup_without_a_marker() {
        let root = tempfile::tempdir().unwrap();
        let (mut lock, mut system) = (ClientLock::new(), Fake::default());
        lock.maintain(&mut system).unwrap();
        lock.release(&mut system, root.path(), Platform::Linux).unwrap();
        lock.release(&mut system, root.path(), Platform::MacOs).unwrap();
        assert!(system.taken().is_empty());
        system.failing = vec!["disable"];
        assert!(lock.release(&mut system, root.path(), Platform::Windows).is_err());
        system.failing.clear();
        lock.release(&mut system, root.path(), Platform::Windows).unwrap();
        assert_eq!(system.taken(), ["disable", "disable"]);
        assert_eq!(exit_lock(root.path()), None);
    }

    /// 锁在哪个阶段只看标记：网关的标记不算锁，读不出来、被换成链接的当成锁着。
    #[test]
    fn the_lock_phase_comes_from_the_marker_alone() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("internet.active");
        assert_eq!(exit_lock(root.path()), None);
        for (content, phase) in [
            (&b"server"[..], None),
            (b"client", Some(ExitLock::Engaged)),
            (b"releasing", Some(ExitLock::Releasing)),
            (b"", Some(ExitLock::Engaged)),
            (b"garbage", Some(ExitLock::Engaged)),
        ] {
            std::fs::write(&marker, content).unwrap();
            assert_eq!(exit_lock(root.path()), phase, "{content:?}");
        }
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert_eq!(exit_lock(root.path()), Some(ExitLock::Engaged), "读不出来");
        #[cfg(unix)]
        {
            std::fs::remove_dir(&marker).unwrap();
            let elsewhere = root.path().join("elsewhere");
            std::fs::write(&elsewhere, b"server").unwrap();
            std::os::unix::fs::symlink(&elsewhere, &marker).unwrap();
            assert_eq!(exit_lock(root.path()), Some(ExitLock::Engaged), "链接");
        }
    }

    #[test]
    fn a_partial_release_survives_restart_and_only_retries_removal() {
        let root = tempfile::tempdir().unwrap();
        let (mut lock, mut system) = engaged();
        system.failing = vec!["disable"];
        assert!(lock.release(&mut system, root.path(), Platform::CURRENT).is_err());
        assert_eq!(exit_lock(root.path()), Some(ExitLock::Releasing));
        assert!(lock.maintain(&mut system).is_err());
        lock.node_stopped(&mut system).unwrap();
        let mut restarted = ClientLock::new();
        system.failing.clear();
        restarted.resume_release(&mut system, root.path()).unwrap();
        restarted.maintain(&mut system).unwrap();
        assert_eq!(exit_lock(root.path()), None);
        assert_eq!(system.taken(), ["disable", "disable", "disable"]);
    }

    /// 解除做到一半断了，不知道是谁要关的，按本机的人要关的算：controller 的许可一起收回，不然它马上又会锁上。
    /// 正常的关闭已经先改好了配置，许可留不留由那一步决定，收尾不碰它。
    #[test]
    fn a_release_that_finds_the_exit_still_selected_withdraws_the_permission_too() {
        for (selected, kept) in [("exit_node = 5\n", false), ("", true)] {
            let root = tempfile::tempdir().unwrap();
            let config = root.path().join("config.toml");
            std::fs::write(&config, format!("[network]\nexit_control = true\n{selected}")).unwrap();
            let mut system = Fake::default();
            ClientLock::new().resume_release(&mut system, root.path()).unwrap();
            let network = crate::config::Config::load(&config).unwrap().network;
            assert_eq!((network.exit_node, network.exit_control), (None, kept));
        }
    }

    /// 待核查只冻结转发和解锁，阻断照常巡检。以前这个阶段巡检直接返回，重启后没人装规则，流量从本地网卡直出。
    #[test]
    fn review_keeps_the_base_block_maintained_and_never_permits_the_tunnel() {
        let (mut lock, mut system) = engaged();
        lock.phase = Phase::Review;
        lock.reconcile(&mut system).unwrap();
        assert!(lock.verified);
        assert_eq!(system.taken(), ["protect -", "permit -"]);
        assert!(lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, Gate::default()).is_err(), "待核查不收网卡");
        assert!(system.taken().is_empty() && !ready(&lock));
        system.failing = vec!["protect"];
        assert!(lock.reconcile(&mut system).is_err());
        assert!(!lock.verified, "阻断没确认时不能报告保护有效");
        system.failing.clear();
        lock.reconcile(&mut system).unwrap();
        assert!(lock.verified && system.bypass);
    }

    /// 解锁之后到的网卡关闭、节点停止、巡检都不能把阻断装回去。
    #[test]
    fn nothing_late_locks_again_after_an_explicit_release() {
        let (mut lock, mut system) = engaged();
        lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, Gate::default()).unwrap();
        lock.release(&mut system, tempfile::tempdir().unwrap().path(), Platform::CURRENT).unwrap();
        system.taken();
        lock.detach(&mut system).unwrap();
        lock.node_stopped(&mut system).unwrap();
        lock.node_started(&mut system, 20330).unwrap();
        lock.reconcile(&mut system).unwrap();
        assert!(lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, Gate::default()).is_err());
        assert!(system.taken().is_empty() && !system.bypass);
    }

    #[test]
    fn a_protected_exit_reports_whether_the_tunnel_is_permitted() {
        let (mut lock, mut system) = engaged();
        let progress = |lock: &ClientLock| lock.phase_and_route(Some(ExitLock::Engaged), true, lock.on() && lock.verified);
        lock.reconcile(&mut system).unwrap();
        assert_eq!(progress(&lock), ("protected", false), "尚未建立网卡");
        lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, Gate::default()).unwrap();
        assert_eq!(progress(&lock), ("protected", true));
        system.failing = vec!["permit"];
        assert!(lock.reconcile(&mut system).is_err());
        assert_eq!(progress(&lock), ("protected", false), "直出仍被阻断，但经网卡的放行已失效");
        system.failing.clear();
        lock.reconcile(&mut system).unwrap();
        assert_eq!(progress(&lock), ("protected", true));
    }

    /// 放行只给这一轮全部确认过的网卡。第一次没配好不丢网卡，巡检接着配；放行之后哪一步没了（路由被删了又装不回去），
    /// 这一轮就收回，`exit_routed` 跟着变回 pending。网卡关了只保阻断。
    #[test]
    fn the_tunnel_is_permitted_only_while_every_step_holds() {
        let (mut lock, mut system) = engaged();
        system.failing = vec!["route"];
        assert!(lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, Gate::default()).is_err());
        assert!(!ready(&lock));
        assert_eq!(system.taken(), ["protect i3t0", "guard", "route i3t0", "permit -"]);
        system.failing.clear();
        lock.reconcile(&mut system).unwrap();
        assert!(ready(&lock));
        assert_eq!(system.taken(), ["protect i3t0", "guard", "route i3t0", "permit i3t0"]);
        system.failing = vec!["route"];
        assert!(lock.reconcile(&mut system).is_err());
        assert!(!ready(&lock), "路由没了还报告已就绪");
        assert_eq!(system.taken(), ["protect i3t0", "guard", "route i3t0", "permit -"]);
        system.failing = vec!["guard"];
        assert!(lock.reconcile(&mut system).is_err());
        assert!(!ready(&lock));
        assert_eq!(system.taken(), ["protect i3t0", "guard", "route i3t0", "permit -"], "防伪造规则不在：路由照样维护，不放行");
        system.failing.clear();
        lock.reconcile(&mut system).unwrap();
        assert!(ready(&lock));
        lock.detach(&mut system).unwrap();
        lock.reconcile(&mut system).unwrap();
        assert!(lock.tunnel.is_none());
        assert_eq!(system.taken(), ["protect i3t0", "guard", "route i3t0", "permit i3t0", "permit -", "protect -", "permit -"]);
    }

    /// 基础阻断坏了（例如 IPv6 的优先级被别人占了、装上了紧急规则）：不放行。防伪造规则和网卡的路由照样维护，
    /// 业务进网卡，引擎不转。
    #[test]
    fn a_broken_base_protection_never_permits_the_tunnel() {
        let (mut lock, mut system) = engaged();
        system.failing = vec!["protect"];
        assert!(lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, Gate::default()).is_err());
        assert!(lock.reconcile(&mut system).is_err());
        assert!(!ready(&lock));
        let round = ["protect i3t0", "guard", "route i3t0", "permit -"];
        assert_eq!(system.taken(), [round, round].concat());
    }

    /// 本机填的解析器不合法（这里是一个落在网络网段里的公网地址）只让经网卡的路由和放行不开。基础阻断和网卡的防伪造
    /// 规则每一轮照常补。
    #[test]
    fn a_bad_resolver_never_stops_the_base_protection() {
        let (mut lock, mut system) = engaged();
        let plan = Plan { cidr: "11.0.0.0/16".parse().unwrap(), own: Ipv4Addr::new(11, 0, 0, 1), ..tunnel() };
        let dns = Ipv4Addr::new(11, 0, 0, 14);
        assert!(i3t_model::internet::not_public(dns).is_none());
        assert!(lock.attach(&mut system, plan, Some(dns), Antispoof::Exempt, Gate::default()).is_err());
        assert!(lock.reconcile(&mut system).is_err());
        assert!(!ready(&lock));
        let round = ["protect i3t0", "guard", "permit -"];
        assert_eq!(system.taken(), [round, round].concat());
        let private = Ipv4Addr::new(192, 168, 1, 1);
        assert!(lock.attach(&mut system, tunnel(), Some(private), Antispoof::Exempt, Gate::default()).is_err());
    }

    /// 系统里的放行装了却没能确认（nft 写进去了、读回来失败），连收回也失败：系统里可能还放行着，引擎的开关关着，
    /// 业务照样不经网关。确认之后才开。
    #[test]
    fn the_engine_stays_closed_while_the_permit_is_unconfirmed() {
        let (mut lock, mut system) = engaged();
        let gate = Gate::default();
        lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, gate.clone()).unwrap();
        assert!(gate.is_open() && ready(&lock));
        system.taken();
        system.failing = vec!["permit"];
        assert!(lock.reconcile(&mut system).is_err());
        assert!(!gate.is_open() && !ready(&lock));
        assert_eq!(system.taken(), ["protect i3t0", "guard", "route i3t0", "permit i3t0", "permit -"]);
        system.failing.clear();
        lock.reconcile(&mut system).unwrap();
        assert!(gate.is_open());
        // 网卡注销了（关了、重新上锁、解锁）开关就关上，不等引擎自己停。
        lock.detach(&mut system).unwrap();
        assert!(!gate.is_open());
        lock.attach(&mut system, tunnel(), None, Antispoof::Exempt, gate.clone()).unwrap();
        lock.engage(&mut system, std::path::Path::new("/state")).unwrap();
        assert!(!gate.is_open());
    }

    /// 装阻断失败也算上了锁：巡检一直重试，不会因为第一次没装上就当作没锁。
    #[test]
    fn a_lock_that_failed_to_install_keeps_being_retried() {
        let (mut lock, mut system) = (ClientLock::new(), Fake { failing: vec!["engage"], ..Fake::default() });
        assert!(lock.engage(&mut system, std::path::Path::new("/state")).is_err());
        assert!(lock.on() && system.bypass);
        lock.reconcile(&mut system).unwrap();
        assert_eq!(system.taken(), ["engage", "protect -", "permit -"]);
    }

    fn peer(raw: u8, name: &str, outbound: bool) -> i3t_model::netmap::Peer {
        serde_json::from_value(serde_json::json!({
            "id": raw, "key": i3t_proto::PublicKey::from_bytes([raw; 32]).to_string(), "name": name,
            "virtual_ip": format!("10.66.0.{raw}"), "inbound": true, "outbound": outbound
        }))
        .unwrap()
    }

    #[test]
    fn only_peers_this_node_may_access_and_itself_are_named() {
        let mut map = netmap(1);
        map.peers = vec![peer(5, "nas", true), peer(9, "hidden", false)];
        let names = names_of(&map);
        assert_eq!(names.lookup(&format!("nas.{}", map.network.domain)), Some(map.peers[0].virtual_ip));
        assert_eq!(names.lookup(&format!("hidden.{}", map.network.domain)), None);
        assert_eq!(names.lookup(&format!("{}.{}", map.me.name, map.network.domain)), Some(map.me.virtual_ip), "自己的名字也答");
    }

    #[test]
    fn the_adapter_follows_the_network_unless_this_machine_set_its_own() {
        let mut network = netmap(1).network;
        let linux = |mtu, offload, network: &i3t_model::netmap::Network| Shape::of(Platform::Linux, mtu, offload, network);
        assert_eq!(linux(1280, true, &network), Shape { mtu: 1280, offload: true }, "都是默认值");

        (network.vnet_mtu, network.vnet_offload) = (1400, false);
        assert_eq!(linux(1280, true, &network), Shape { mtu: 1400, offload: false }, "本机没有另外设：跟着网络");
        assert_eq!(linux(1200, true, &network).mtu, 1200, "本机另外设了 MTU：用本机的");

        network.vnet_offload = true;
        assert!(!linux(1280, false, &network).offload, "本机关了分段卸载：网络开着也不用");
        assert!(!Shape::of(Platform::Windows, 1280, true, &network).offload, "别的平台上没有这回事，网络的开关变了也不用重装");

        network.vnet_mtu = 9000;
        assert_eq!(linux(1280, true, &network).mtu, 1280, "controller 发来的值不在范围里：不用它");
    }

    #[test]
    fn failures_become_codes_with_their_values() {
        let denied =
            DeviceError::NoPermission { missing: "CAP_NET_ADMIN".into(), source: io::Error::from(io::ErrorKind::PermissionDenied) };
        assert_eq!(device_cause(denied), VnetCause::NoPermission { missing: vec!["CAP_NET_ADMIN".into()] });
        assert_eq!(
            device_cause(DeviceError::DriverMissing { path: PathBuf::from("wintun.dll") }),
            VnetCause::DriverMissing { path: "wintun.dll".into() }
        );
        assert!(matches!(device_cause(DeviceError::NoDevice { detail: "x".into() }), VnetCause::NoDevice { .. }));
        let address: SocketAddr = "10.66.0.1:53".parse().unwrap();
        assert_eq!(bind_cause(address, &io::Error::from(io::ErrorKind::AddrInUse)), VnetCause::PortInUse { address });
        assert_eq!(
            bind_cause(address, &io::Error::from(io::ErrorKind::PermissionDenied)),
            VnetCause::NoPermission { missing: vec!["CAP_NET_BIND_SERVICE".into()] }
        );
    }

    #[tokio::test]
    async fn switched_off_it_reports_off() {
        let (_tx, rx) = watch::channel(Arc::new(netmap(1)));
        let key = Arc::new(i3t_crypto::NodeKey::generate().unwrap());
        let config = i3t_conn::EndpointConfig { key, bind: "127.0.0.1:0".parse().unwrap(), netmap: rx.clone(), addr_servers: Vec::new() };
        let endpoint = Arc::new(Endpoint::bind(config).unwrap());
        let root = tempfile::tempdir().unwrap();
        let state = crate::state::StateDir::open(root.path()).unwrap();
        let vnet = Vnet::start(
            state,
            Network { enabled: false, ..Network::default() },
            None,
            InternetMode::Off,
            rx,
            endpoint,
            OwnListeners::default(),
        );
        assert_eq!(vnet.report().state, VnetState::Off);
        assert_eq!(vnet.report().firewall, Firewall::default());
        vnet.stop().await;
    }

    #[tokio::test]
    async fn the_path_layer_takes_the_adapter_as_installed_for_exactly_as_long_as_the_marker_lives() {
        use i3t_proto::{NodeId, probe};

        // 网络的地址段盖住了回环：对端的地址（测试里都在回环上）在虚拟网卡的网段里。
        let peer_key = i3t_crypto::NodeKey::generate().unwrap();
        let mut map = netmap(1);
        map.network.cidr = "127.0.0.0/8".parse().unwrap();
        map.me.virtual_ip = "127.9.9.9".parse().unwrap();
        map.peers = vec![
            serde_json::from_value(serde_json::json!({
                "id": 2, "key": peer_key.public().to_string(), "name": "n2", "virtual_ip": "127.9.9.2", "inbound": true, "outbound": true
            }))
            .unwrap(),
        ];
        let (_tx, rx) = watch::channel(Arc::new(map));
        let key = Arc::new(i3t_crypto::NodeKey::generate().unwrap());
        let config = i3t_conn::EndpointConfig { key, bind: "127.0.0.1:0".parse().unwrap(), netmap: rx, addr_servers: Vec::new() };
        let endpoint = Arc::new(Endpoint::bind(config).unwrap());
        let node = endpoint.local_addr();
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (me, other) = (NodeId::new(1).unwrap(), NodeId::new(2).unwrap());

        // 对端从网段里的地址发一个直连探测，看节点回不回答。
        let answered = async |nonce: u8| {
            let nonce = [nonce; 8];
            let signature = *peer_key.sign(probe::Ping::PURPOSE, &probe::Ping::signed_message(other, me, &nonce)).as_bytes();
            peer.send_to(&probe::Ping { size: probe::Size::Small, src: other, dst: me, nonce, signature }.to_bytes(), node).await.unwrap();
            let mut buf = [0u8; 2048];
            loop {
                let Ok(Ok((len, _))) = tokio::time::timeout(Duration::from_millis(300), peer.recv_from(&mut buf)).await else {
                    return false;
                };
                if matches!(probe::Frame::parse(&buf[..len]), Some(probe::Frame::Pong(pong)) if pong.nonce == nonce) {
                    return true;
                }
            }
        };
        assert!(answered(1).await, "网卡没装：网段里的地址是普通地址");
        let installed = Installed::mark(&endpoint);
        assert!(!answered(2).await, "网卡装着：从它的网段里来的探测不回答");
        drop(installed);
        assert!(answered(3).await, "网卡释放了：又是普通地址");
    }
}
