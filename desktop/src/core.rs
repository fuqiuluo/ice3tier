//! 和 Core 说话的那一半：后台线程上一个 tokio 运行时，连上本机 RPC，每隔一会儿问一次 Core 在哪个阶段、节点是谁、
//! 网络里有哪些设备，把结果（[`Link`]）交给界面；界面要做的事（[`Request`]）也在这里做。
//!
//! 只轮询、不订阅：问的东西少，一秒多问一次 Core 不费什么，连接断了、Core 重启了也只是下一轮重新连上。

use std::net::Ipv4Addr;
use std::time::Duration;

use i3t_local::{CallError, Client, Endpoint, Greeting, OpenError};
use i3t_model::control::{NameService, Route, VnetState};
use i3t_model::local::{ByeReason, CoreState, ErrorCode, Identity, JoinParams, LiveStatus, Role, method};
use i3t_model::local::{Link as ControllerLink, SetParams, SettingChange, Settings};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::service::{self, Elevated, Outcome, Service};
use crate::texts::{self, t};

/// 连上了多久问一次。
const POLL: Duration = Duration::from_millis(1500);
/// 连不上时多久再试一次。
const RETRY: Duration = Duration::from_secs(2);
/// 连着的连接断了，过多久重新连（`local-rpc.md`：告别之后 0.5 秒起再连）。
const RECONNECT: Duration = Duration::from_millis(500);
/// 一问一答最多等多久。
const ANSWER: Duration = Duration::from_secs(5);
/// `down`、`leave`、`join` 要等节点收拾完、注册完才回答。
const SLOW_ANSWER: Duration = Duration::from_secs(60);

/// 界面知道的 Core 的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// 还没有试过。
    Connecting,
    /// 系统服务的端点上没有人在听：服务管理器说服务怎么样。
    Absent(Service),
    /// 用 `--state-dir` 指定的端点上没有人在听（写的是端点）。
    Missing(String),
    /// Core 拒绝了这个账户（写的是 Core 的说明，里面有下一步怎么做）。
    Unauthorized(String),
    /// 别的连不上的原因，说明已经按当前语言写好。
    Failed(String),
    /// 装箱：比别的几种大得多，界面和后台之间每秒传一次。
    Connected(Box<Node>),
}

/// 连上了：Core 和节点现在的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Core 的程序版本。
    pub version: String,
    /// 这条连接的角色：不够 operator 时按钮都置灰。
    pub role: Role,
    pub state: CoreState,
    pub identity: Identity,
    /// 网络里的其它设备，只在节点运行时有。
    pub peers: Vec<Peer>,
    pub exit: Option<Exit>,
    pub gateway: Option<GatewayReport>,
}

/// 只有网关本机有这些上游核验结果，客户端不能从隧道连通推断上游正常。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayReport {
    pub phase: String,
    pub interface: Option<String>,
    pub wan: bool,
    pub subnets: Vec<String>,
}

impl GatewayReport {
    fn from_core(settings: &Settings) -> Option<Self> {
        (!matches!(settings.gateway_phase.as_str(), "" | "off")).then(|| Self {
            phase: settings.gateway_phase.clone(),
            interface: settings.gateway_interface.clone(),
            wan: settings.gateway_wan,
            subnets: settings.gateway_subnets.clone(),
        })
    }
}

/// 选择只来自本机配置。在线状态和授权列表变化都不能隐式写回 exit-node。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub selected: Option<u32>,
    pub candidates: Vec<Gateway>,
    pub state: ExitState,
    pub can_select: bool,
    pub phase: String,
    pub options: ExitOptions,
    pub authorization: String,
    pub cached: bool,
    pub subnets: Vec<String>,
    pub domains: Vec<String>,
    pub error: Option<String>,
    pub guard: Option<bool>,
    pub dns_failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitOptions {
    pub subnets_only: bool,
    pub allow_lan: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    pub id: u32,
    pub label: String,
    /// controller 此刻看不到它在线。只是提示：选中的照常用，没选的不能新选。
    pub offline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitState {
    Local,
    Unsupported,
    NeedsNetwork,
    GuardUnknown,
    Blocked,
    Waiting,
    Routed,
}

impl Exit {
    fn from_core(settings: &Settings, status: Option<&LiveStatus>) -> Option<Self> {
        let selected = settings.exit_node;
        let phase = settings.exit_phase.as_str();
        if matches!(phase, "" | "off")
            && selected.is_none()
            && settings.exit_candidates.is_empty()
            && settings.exit_guard.is_none()
            && settings.exit_error.is_none()
        {
            return None;
        }
        let route = |id| status.and_then(|s| s.routes.iter().find(|route| route.peer == id));
        let mut candidates: Vec<_> = settings
            .exit_candidates
            .iter()
            .map(|&id| {
                let label = route(id).map_or_else(|| format!("#{id}"), |peer| format!("{} · #{id}", peer.name));
                let label = match settings.exit_dns.filter(|_| selected == Some(id)) {
                    Some(ip) => format!("{label} · DNS {ip}"),
                    None => label,
                };
                Gateway { id, label, offline: settings.exit_offline.contains(&id) }
            })
            .collect();
        candidates.sort_by(|a, b| a.label.cmp(&b.label));
        let available = settings.exit_supported && settings.network && settings.firewall && settings.gateway_interface.is_none();
        let online = status.is_some_and(|s| matches!(s.link, ControllerLink::Online | ControllerLink::Static));
        let installed = status.is_some_and(|s| s.vnet.as_ref().is_some_and(|v| matches!(v.state, VnetState::Installed { .. })));
        let state = match selected {
            _ if !matches!(phase, "off" | "protected" | "") => ExitState::GuardUnknown,
            None if settings.exit_guard == Some(true) => ExitState::Blocked,
            None if settings.exit_guard == Some(false) => ExitState::GuardUnknown,
            None if !settings.exit_supported => ExitState::Unsupported,
            None if !available => ExitState::NeedsNetwork,
            None => ExitState::Local,
            Some(_) if phase != "protected" || settings.exit_guard != Some(true) => ExitState::GuardUnknown,
            Some(_) if settings.exit_authorization == "revoked" => ExitState::Blocked,
            Some(_) if settings.exit_authorization != "granted" || !installed => ExitState::Waiting,
            Some(id) if !settings.exit_routed || route(id).is_none_or(|r| matches!(r.route, Route::None)) => ExitState::Waiting,
            Some(_) => ExitState::Routed,
        };
        let can_select = available && installed && online && state != ExitState::GuardUnknown && matches!(phase, "off" | "protected");
        Some(Self {
            selected,
            candidates,
            state,
            can_select,
            phase: phase.to_owned(),
            options: ExitOptions { subnets_only: settings.exit_mode == "subnets", allow_lan: settings.exit_allow_lan },
            authorization: settings.exit_authorization.clone(),
            cached: status.is_some() && !online && matches!(settings.exit_authorization.as_str(), "granted" | "revoked"),
            subnets: settings.exit_subnets.clone(),
            domains: settings.exit_domains.clone(),
            error: settings.exit_error.clone(),
            guard: settings.exit_guard,
            dns_failed: status
                .and_then(|s| s.vnet.as_ref())
                .is_some_and(|v| matches!(v.state, VnetState::Installed { names: NameService::Failed { .. }, .. })),
        })
    }

    pub fn can_disable(&self) -> bool {
        matches!(self.phase.as_str(), "arming" | "protected" | "preparing" | "finishing" | "releasing")
    }

    pub fn locked(&self) -> bool {
        self.selected.is_some() || !matches!(self.phase.as_str(), "" | "off") || self.guard.is_some()
    }

    pub fn phase_label(&self) -> String {
        match self.phase.as_str() {
            "off" => t!("exit-phase-off"),
            "arming" => t!("exit-phase-arming"),
            "protected" if self.guard == Some(true) => t!("exit-phase-protected"),
            "preparing" => t!("exit-phase-preparing"),
            "finishing" => t!("exit-phase-finishing"),
            "releasing" => t!("exit-phase-releasing"),
            "review" => t!("exit-phase-review"),
            _ => t!("exit-guard-unknown"),
        }
    }

    pub fn path_label(&self) -> String {
        match self.state {
            ExitState::Routed => t!("exit-unchecked"),
            ExitState::Blocked => t!("exit-denied"),
            ExitState::Waiting if self.error.is_none() => t!("exit-wait"),
            _ => t!("exit-paused"),
        }
    }

    pub fn label(&self) -> Option<String> {
        let id = self.selected?;
        Some(self.candidates.iter().find(|g| g.id == id).map_or_else(|| format!("#{id}"), |g| g.label.clone()))
    }
}

impl Node {
    /// 这个账户能改：连接、断开、加入、离开。
    pub fn can_operate(&self) -> bool {
        self.role.allows(Role::Operator)
    }

    /// 加入过网络：有连接开关、能离开。
    pub fn joined(&self) -> bool {
        self.identity.network.is_some() && !matches!(self.state, CoreState::Unjoined)
    }

    /// 由 controller 管着；静态模式（`run --static`）的节点没有 controller，也就离开不了网络。
    pub fn managed(&self) -> bool {
        self.identity.controller.is_some()
    }

    /// 能离开网络：加入过、由 controller 管着、这个账户能改，而且 Core 在收得下 `leave` 的阶段。配置有误、正在起来、
    /// 重启、注册、停止时 Core 一定拒绝它（`crates/i3t-agent/src/daemon.rs` 的 `gate`），也就不给这个按钮。
    pub fn can_leave(&self) -> bool {
        let settled = matches!(
            self.state,
            CoreState::Running | CoreState::Down | CoreState::Backoff { .. } | CoreState::Revoked | CoreState::Rejected
        );
        settled && self.joined() && self.managed() && self.can_operate() && !self.exit.as_ref().is_some_and(Exit::locked)
    }
}

/// 网络里的一台设备。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    pub address: Option<Ipv4Addr>,
    pub path: Path,
    pub rtt_ms: Option<u32>,
}

/// 到一台设备现在怎么走。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Path {
    Direct,
    Relay,
    None,
}

/// 界面要做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Up,
    Down,
    Join(String),
    ExitNode(Option<(u32, ExitOptions)>),
    Restart,
    Leave,
    Elevated(Elevated),
}

/// [`Action`] 去掉参数：界面据此知道哪个按钮在转圈。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Up,
    Down,
    Join,
    ExitNode,
    Restart,
    Leave,
    Elevated(Elevated),
}

impl Action {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Up => Kind::Up,
            Self::Down => Kind::Down,
            Self::Join(_) => Kind::Join,
            Self::ExitNode(_) => Kind::ExitNode,
            Self::Restart => Kind::Restart,
            Self::Leave => Kind::Leave,
            Self::Elevated(elevated) => Kind::Elevated(*elevated),
        }
    }
}

/// 界面发给后台的。
#[derive(Debug)]
pub enum Request {
    Act(Action),
    /// 马上再问一次（重试按钮、提权的命令做完之后）。
    Refresh,
    /// 换了语言（写的是它的标记）：重新握手，之后 Core 回的说明是这种语言。
    Language(&'static str),
}

/// 后台发给界面的。
#[derive(Debug)]
pub enum Update {
    Link(Link),
    Recovered,
    /// 一件事做完了；没做成时是按当前语言写好的说明，用户取消了提权时是 `Ok`。
    Done(Kind, Result<(), String>),
}

/// 问哪一个 Core。
#[derive(Debug, Clone)]
pub struct Target {
    pub endpoint: Endpoint,
    pub greeting: Greeting,
}

impl Target {
    pub fn new(endpoint: Endpoint) -> Self {
        let greeting = Greeting { client: format!("i3t-desktop/{}", env!("CARGO_PKG_VERSION")), lang: Some(texts::code().to_owned()) };
        Self { endpoint, greeting }
    }
}

/// 在自己的线程上开始和 Core 说话。返回给界面发请求的一头；界面那头关掉（程序退出）时线程跟着结束。
///
/// # Panics
///
/// 建不了 tokio 运行时、开不了线程。
pub fn spawn(target: Target, updates: smol::channel::Sender<Update>) -> mpsc::UnboundedSender<Request> {
    let (requests, received) = mpsc::unbounded_channel();
    let worker = Worker { target, requests: received, again: requests.downgrade(), updates, last: None };
    std::thread::Builder::new()
        .name("i3t-rpc".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio 运行时");
            runtime.block_on(worker.run());
            // 不等还在做的提权（它在等授权对话框、等子进程退出）：放下运行时默认会等 `spawn_blocking` 的任务做完。
            runtime.shutdown_background();
        })
        .expect("开线程");
    requests
}

struct Worker {
    target: Target,
    requests: mpsc::UnboundedReceiver<Request>,
    /// 给自己发 [`Request::Refresh`]：提权的命令在别的线程上做完时用。只是弱的一头：界面丢掉它那头之后通道就关了，
    /// [`Worker::requests`] 收到 `None`，线程结束。Core 的样子一直不变时 [`Worker::publish`] 什么也不发，靠发送失败是
    /// 发现不了界面没了的。
    again: mpsc::WeakUnboundedSender<Request>,
    updates: smol::channel::Sender<Update>,
    /// 上次交给界面的，一样的不再交。
    last: Option<Link>,
}

/// 界面关掉了：线程该结束了。
struct Closed;

/// 连着的连接为什么不用了。
enum Ended {
    /// 断了（Core 在停、在重启）。
    Lost,
    /// 换了语言，要重新握手。
    Language,
}

impl Worker {
    async fn run(mut self) {
        loop {
            let link = match Client::open(&self.target.endpoint, &self.target.greeting).await {
                Ok(client) => match self.serve(client).await {
                    // 连接断了（Core 在停、在重启）：稍等再连，别在握手、告别之间空转。
                    Ok(Ended::Lost) => {
                        tokio::time::sleep(RECONNECT).await;
                        continue;
                    }
                    Ok(Ended::Language) => continue,
                    Err(Closed) => return,
                },
                Err(error) => self.unreachable(error).await,
            };
            if self.publish(link).is_err() || self.wait().await.is_err() {
                return;
            }
        }
    }

    /// 连上了：轮询，做界面要做的事，直到连接断了、换了语言（返回之后重新连）。
    async fn serve(&mut self, mut client: Client) -> Result<Ended, Closed> {
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => match poll(&mut client).await {
                    Ok(node) => self.publish(Link::Connected(Box::new(node)))?,
                    // 连接断了、Core 重启了：重新连。读不懂的、阶段不对的回答不算，下一轮再问。
                    Err(CallError::Failed(_) | CallError::Unreadable(_)) => {}
                    Err(_) => return Ok(Ended::Lost),
                },
                request = self.requests.recv() => match request.ok_or(Closed)? {
                    Request::Refresh => tick.reset_immediately(),
                    Request::Language(code) => {
                        self.speak(code);
                        return Ok(Ended::Language);
                    }
                    Request::Act(Action::Elevated(elevated)) => self.elevate(elevated),
                    Request::Act(action) => {
                        let kind = action.kind();
                        let done = act(&mut client, action).await.map_err(explain);
                        self.send(Update::Done(kind, done))?;
                        tick.reset_immediately();
                    }
                },
            }
        }
    }

    /// 连不上：等一会儿再试，其间提权的事照做，别的事回"还没有连上"。换了语言时马上再试：连不上的说明要换成新的语言。
    async fn wait(&mut self) -> Result<(), Closed> {
        let pause = tokio::time::sleep(RETRY);
        tokio::pin!(pause);
        loop {
            tokio::select! {
                () = &mut pause => return Ok(()),
                request = self.requests.recv() => match request.ok_or(Closed)? {
                    Request::Refresh => return Ok(()),
                    Request::Language(code) => {
                        self.speak(code);
                        return Ok(());
                    }
                    Request::Act(Action::Elevated(elevated)) => self.elevate(elevated),
                    Request::Act(action) => self.send(Update::Done(action.kind(), Err(t!("error-not-connected"))))?,
                },
            }
        }
    }

    /// 之后握手时要这种语言。
    fn speak(&mut self, code: &str) {
        self.target.greeting.lang = Some(code.to_owned());
    }

    /// 提权的命令要等用户在系统的对话框上授权，在别的线程上做；做完马上重新问 Core。
    fn elevate(&self, elevated: Elevated) {
        let updates = self.updates.clone();
        let again = self.again.clone();
        tokio::task::spawn_blocking(move || {
            let done = match service::run(elevated) {
                Outcome::Done if elevated == Elevated::Recover => {
                    let _ = updates.send_blocking(Update::Recovered);
                    Ok(())
                }
                Outcome::Done | Outcome::Cancelled => Ok(()),
                Outcome::Failed(said) => Err(said),
            };
            let _ = updates.send_blocking(Update::Done(Kind::Elevated(elevated), done));
            if let Some(again) = again.upgrade() {
                let _ = again.send(Request::Refresh);
            }
        });
    }

    /// 端点上没有人在听、连不上、被拒绝时，说清楚是哪一种。
    async fn unreachable(&self, error: OpenError) -> Link {
        let endpoint = self.target.endpoint.to_string();
        match error {
            OpenError::NotRunning if self.target.endpoint.is_system() => {
                Link::Absent(tokio::task::spawn_blocking(service::probe).await.unwrap_or(Service::Unknown))
            }
            OpenError::NotRunning => Link::Missing(endpoint),
            OpenError::Refused(refused) if refused.code == ErrorCode::Unauthorized => Link::Unauthorized(refused.message),
            OpenError::Refused(refused) => Link::Failed(t!("error-refused", message = refused.message)),
            OpenError::Unreachable(error) | OpenError::Io(error) => {
                Link::Failed(t!("error-unreachable", endpoint = endpoint, error = error.to_string()))
            }
            OpenError::Impostor(who) => Link::Failed(t!("error-impostor", endpoint = endpoint, who = who)),
            OpenError::Timeout => Link::Failed(t!("error-timeout")),
            OpenError::Closed => Link::Failed(t!("error-closed")),
            OpenError::CoreOlder(_) => Link::Failed(t!("error-core-older")),
            OpenError::CoreNewer(_) => Link::Failed(t!("error-core-newer")),
        }
    }

    fn publish(&mut self, link: Link) -> Result<(), Closed> {
        if self.last.as_ref() == Some(&link) && !matches!(&link, Link::Connected(node) if node.exit.is_some()) {
            return Ok(());
        }
        self.last = Some(link.clone());
        self.send(Update::Link(link))
    }

    fn send(&self, update: Update) -> Result<(), Closed> {
        self.updates.try_send(update).map_err(|_| Closed)
    }
}

/// 问一轮：Core 在哪个阶段、节点是谁；节点在运行时还有网络里的设备。
async fn poll(client: &mut Client) -> Result<Node, CallError> {
    let state: CoreState = client.call(method::STATE, Value::Null, ANSWER).await?;
    let identity: Identity = client.call(method::IDENTITY, Value::Null, ANSWER).await?;
    let status = if state == CoreState::Running {
        match client.call::<LiveStatus>(method::STATUS, Value::Null, ANSWER).await {
            Ok(status) => Some(status),
            Err(CallError::Failed(_)) => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    // 即使处于 down 或重连中，也要保留显示当前选择和显式退出的入口。
    let (exit, gateway) = match client.call::<Settings>(method::SETTINGS, Value::Null, ANSWER).await {
        Ok(settings) => (Exit::from_core(&settings, status.as_ref()), GatewayReport::from_core(&settings)),
        Err(CallError::Failed(_) | CallError::Unreadable(_)) => (None, None),
        Err(error) => return Err(error),
    };
    let peers = status.as_ref().map(peers).unwrap_or_default();
    let welcome = client.welcome();
    Ok(Node { version: welcome.version.clone(), role: welcome.role, state, identity, peers, exit, gateway })
}

/// 网络里的设备：通的在前，再按名字排。
fn peers(status: &LiveStatus) -> Vec<Peer> {
    let mut peers: Vec<Peer> = status
        .routes
        .iter()
        .map(|route| Peer {
            name: route.name.clone(),
            address: route.virtual_ip,
            path: match route.route {
                Route::Direct { .. } => Path::Direct,
                Route::Relay { .. } => Path::Relay,
                Route::None => Path::None,
            },
            rtt_ms: route.rtt_ms,
        })
        .collect();
    peers.sort_by(|a, b| (a.path == Path::None, &a.name).cmp(&(b.path == Path::None, &b.name)));
    peers
}

/// 选择、模式和局域网例外一起提交，避免中间短暂启用另一种模式。
fn exit_change(target: Option<(u32, ExitOptions)>) -> SetParams {
    let change = |setting: &str, value: &str| SettingChange { setting: setting.into(), value: value.into() };
    let changes = match target {
        Some((id, options)) => vec![
            change("exit-node", &id.to_string()),
            change("exit-mode", if options.subnets_only { "subnets" } else { "full" }),
            change("exit-allow-lan", if options.allow_lan { "on" } else { "off" }),
        ],
        None => vec![change("exit-node", "off")],
    };
    SetParams { changes }
}

/// 做一件经 RPC 的事。
async fn act(client: &mut Client, action: Action) -> Result<(), CallError> {
    let (name, params, wait) = match action {
        Action::Up => (method::UP, Value::Null, ANSWER),
        Action::Down => (method::DOWN, Value::Null, SLOW_ANSWER),
        Action::Restart => (method::RESTART, Value::Null, ANSWER),
        Action::Leave => (method::LEAVE, Value::Null, SLOW_ANSWER),
        Action::ExitNode(id) => (method::SET, serde_json::json!(exit_change(id)), SLOW_ANSWER),
        Action::Join(token) => {
            let params = JoinParams { token: token.trim().to_owned(), can_relay: false, can_exit: false };
            (method::JOIN, serde_json::to_value(params).map_err(|error| CallError::Io(std::io::Error::other(error)))?, SLOW_ANSWER)
        }
        Action::Elevated(_) => return Ok(()),
    };
    client.call::<Value>(name, params, wait).await.map(drop)
}

/// 一次调用为什么没成，按当前语言说。
fn explain(error: CallError) -> String {
    match error {
        CallError::Failed(failure) => match failure.code {
            ErrorCode::Internal | ErrorCode::Unknown => t!("error-internal", code = failure.code.spelling(), message = failure.message),
            // 别的都是 Core 按这个语言写好的、给人看的说明。
            _ => failure.message,
        },
        CallError::Bye(ByeReason::Restarting) => t!("error-restarting"),
        CallError::Bye(_) => t!("error-stopping"),
        CallError::Closed => t!("error-closed"),
        CallError::Timeout => t!("error-timeout"),
        CallError::Io(error) => error.to_string(),
        CallError::Unreadable(_) => t!("error-unreadable"),
    }
}

#[cfg(test)]
mod tests {
    use i3t_model::local::LiveRoute;

    use super::*;

    fn route(name: &str, route: &Route) -> LiveRoute {
        serde_json::from_value(serde_json::json!({"peer": 1, "name": name, "virtual_ip": null, "route": route})).unwrap()
    }

    #[test]
    fn a_lost_route_or_grant_cannot_switch_off_the_selected_exit() {
        let mut settings =
            Settings { network: true, firewall: true, exit_supported: true, exit_phase: "off".into(), ..Settings::default() };
        assert!(Exit::from_core(&settings, None).is_none());
        let mut status = LiveStatus { link: ControllerLink::Online, ..LiveStatus::default() };
        status.routes.push(route("Office", &Route::Direct { addr: "192.0.2.1:7000".parse().unwrap() }));
        status.vnet = Some(
            serde_json::from_value(serde_json::json!({
                "state": "installed", "device": "i3t0", "mtu": 1280, "names": {"state": "no_resolver"}
            }))
            .unwrap(),
        );
        settings.exit_candidates = vec![1, 5];
        let local = Exit::from_core(&settings, Some(&status)).unwrap();
        assert_eq!(local.state, ExitState::Local);
        assert!(local.can_select);
        settings.exit_node = Some(1);
        let read = |s: &Settings, live: Option<&LiveStatus>| Exit::from_core(s, live).unwrap();
        assert_eq!(read(&settings, Some(&status)).state, ExitState::GuardUnknown);
        settings.exit_guard = Some(true);
        settings.exit_phase = "protected".into();
        settings.exit_authorization = "granted".into();
        settings.exit_dns = Some("11.0.0.14".parse().unwrap());
        let with_dns = read(&settings, Some(&status));
        assert_eq!(with_dns.label().as_deref(), Some("Office · #1 · DNS 11.0.0.14"));
        assert_eq!(with_dns.candidates.iter().filter(|g| g.label.contains("DNS")).count(), 1);
        settings.exit_dns = None;
        assert_eq!(read(&settings, Some(&status)).state, ExitState::Waiting, "经网卡的路由还没配好");
        settings.exit_routed = true;
        let connected = read(&settings, Some(&status));
        assert_eq!(connected.label().as_deref(), Some("Office · #1"));
        assert_eq!(connected.state, ExitState::Routed);
        status.link = ControllerLink::Offline;
        let offline = read(&settings, Some(&status));
        assert!(!offline.can_select);
        assert_eq!(offline.state, ExitState::Routed);
        assert!(offline.cached);
        assert_eq!(offline.selected, Some(1));
        status.link = ControllerLink::Online;
        status.routes.clear();
        assert_eq!(read(&settings, Some(&status)).state, ExitState::Waiting);
        settings.exit_candidates.clear();
        settings.exit_authorization = "revoked".into();
        for live in [Some(&status), None] {
            let exit = read(&settings, live);
            assert_eq!((exit.selected, exit.state), (Some(1), ExitState::Blocked));
            assert!(exit.can_disable());
            assert_eq!(exit.label().as_deref(), Some("#1"));
        }
        for phase in ["arming", "preparing", "finishing", "releasing", "review"] {
            settings.exit_phase = phase.into();
            let exit = read(&settings, Some(&status));
            assert!(!exit.can_select);
            assert_eq!(exit.can_disable(), phase != "review");
            assert_eq!(exit.state, ExitState::GuardUnknown);
        }
        let options = ExitOptions { subnets_only: true, allow_lan: false };
        assert_eq!(
            serde_json::json!(exit_change(Some((5, options)))),
            serde_json::json!({"changes":[
                {"setting":"exit-node","value":"5"},
                {"setting":"exit-mode","value":"subnets"},
                {"setting":"exit-allow-lan","value":"off"}
            ]})
        );
        assert_eq!(exit_change(None).changes[0].value, "off");
    }

    #[test]
    fn reachable_devices_come_first_then_by_name() {
        let direct = Route::Direct { addr: "192.0.2.1:7000".parse().unwrap() };
        let status = LiveStatus {
            routes: vec![route("c", &Route::None), route("b", &direct), route("a", &Route::Relay { relays: Vec::new() })],
            ..LiveStatus::default()
        };
        let peers = peers(&status);
        let names: Vec<_> = peers.iter().map(|peer| (peer.name.as_str(), peer.path)).collect();
        assert_eq!(names, [("a", Path::Relay), ("b", Path::Direct), ("c", Path::None)]);
    }

    #[test]
    fn the_core_s_own_words_are_kept_and_its_internal_errors_are_labelled() {
        let failed =
            |code| explain(CallError::Failed(i3t_model::local::Failure { id: Some(1), code, message: "core says".into(), state: None }));
        assert_eq!(failed(ErrorCode::InvalidToken), "core says");
        assert!(failed(ErrorCode::Internal).contains("internal"));
        assert_eq!(explain(CallError::Timeout), t!("error-timeout"));
    }

    /// 界面丢掉发请求的那一头，后台线程就结束、交更新的通道跟着关上，哪怕 Core 的样子一直没变、没有什么要交的。
    #[test]
    fn the_worker_stops_once_the_window_side_lets_go() {
        fn within<T>(future: impl std::future::Future<Output = Option<T>>) -> Option<T> {
            smol::block_on(smol::future::or(future, async {
                smol::Timer::after(Duration::from_secs(10)).await;
                None
            }))
        }
        // 那里没有节点：后台每 2 秒再试一次，每次都一样，不再交给界面。
        let dir = std::env::temp_dir().join(format!("i3t-desktop-nobody-{}", std::process::id()));
        let (updates, received) = smol::channel::unbounded();
        let requests = spawn(Target::new(Endpoint::of(&dir)), updates);
        within(async { received.recv().await.ok() }).expect("后台交来了第一份");
        drop(requests);
        let closed = within(async { received.recv().await.err() });
        assert!(closed.is_some(), "界面没了，后台线程还在问");
    }

    /// 对一个真的、在运行的节点（`I3T_DESKTOP_TEST_STATE_DIR` 指的状态目录，比如
    /// `i3t --state-dir X run --static <netmap>` 起来的）：连上、看到它在运行，让它停下再运行。
    #[test]
    #[ignore = "要一个在运行的节点：I3T_DESKTOP_TEST_STATE_DIR=<状态目录>"]
    fn talks_to_a_running_core() {
        let dir = std::env::var_os("I3T_DESKTOP_TEST_STATE_DIR").expect("I3T_DESKTOP_TEST_STATE_DIR");
        let (updates, received) = smol::channel::unbounded();
        let requests = spawn(Target::new(Endpoint::of(std::path::Path::new(&dir))), updates);
        let next_state = |wanted: &dyn Fn(&CoreState) -> bool| {
            smol::block_on(async {
                loop {
                    match smol::future::or(async { received.recv().await.ok() }, async {
                        smol::Timer::after(Duration::from_secs(30)).await;
                        None
                    })
                    .await
                    .expect("30 秒里没有等到")
                    {
                        Update::Link(Link::Connected(node)) if wanted(&node.state) => return node,
                        Update::Link(Link::Connected(_)) | Update::Done(_, Ok(())) => {}
                        other => panic!("{other:?}"),
                    }
                }
            })
        };
        let running = next_state(&|state| *state == CoreState::Running);
        assert!(running.can_operate(), "自己运行的节点，自己是 admin：{:?}", running.role);
        assert!(running.identity.virtual_ip.is_some());
        requests.send(Request::Act(Action::Down)).unwrap();
        next_state(&|state| *state == CoreState::Down);
        requests.send(Request::Act(Action::Up)).unwrap();
        next_state(&|state| *state == CoreState::Running);
    }

    /// 对一个没加入网络的节点（`I3T_DESKTOP_TEST_UNJOINED_DIR`）：写法不对的令牌，Core 的说明原样回到界面。
    #[test]
    #[ignore = "要一个没加入网络的节点：I3T_DESKTOP_TEST_UNJOINED_DIR=<状态目录>"]
    fn a_bad_token_comes_back_with_the_core_s_words() {
        let dir = std::env::var_os("I3T_DESKTOP_TEST_UNJOINED_DIR").expect("I3T_DESKTOP_TEST_UNJOINED_DIR");
        let (updates, received) = smol::channel::unbounded();
        let requests = spawn(Target::new(Endpoint::of(std::path::Path::new(&dir))), updates);
        let said = smol::block_on(async {
            loop {
                match received.recv().await.expect("后台还在") {
                    Update::Link(Link::Connected(node)) if node.state == CoreState::Unjoined => {
                        requests.send(Request::Act(Action::Join("not a token".into()))).unwrap();
                    }
                    Update::Done(Kind::Join, done) => return done,
                    Update::Link(Link::Connected(_)) => {}
                    other => panic!("{other:?}"),
                }
            }
        });
        let said = said.expect_err("写法不对的令牌加入不了");
        assert!(!said.is_empty());
        println!("{said}");
    }

    #[test]
    fn joined_means_a_network_and_not_waiting_for_a_join() {
        let node = |state, network: Option<&str>| Node {
            version: String::new(),
            role: Role::Operator,
            state,
            identity: Identity { network: network.map(str::to_owned), ..Identity::default() },
            peers: Vec::new(),
            exit: None,
            gateway: None,
        };
        assert!(node(CoreState::Down, Some("corp")).joined());
        assert!(!node(CoreState::Unjoined, None).joined());
        assert!(!node(CoreState::Running, None).joined());
        assert!(node(CoreState::Running, None).can_operate());
    }
}
