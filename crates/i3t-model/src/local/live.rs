//! 运行着的节点现在的样子（方法 `status`、主题 `status`），和 `ping` 的结果。
//!
//! 问的一方（命令行、GUI）和答的一方（Core）常常不是同一个版本：Core 自己更新，GUI 不会。所以字段都有默认值，
//! 不认识的字段忽略，不认识的取值归为 `Unknown`。老的本机 HTTP 状态接口（`/status`、`/ping`）回的也是这些类型，
//! JSON 一样。

use std::net::{Ipv4Addr, SocketAddr};

use serde::{Deserialize, Serialize};

use crate::control::{self, BindCause, DirectStatus, ExitReport, LaneReport, PerformanceReport, Route, RouteSince, SelfUpdate, VnetReport};
use crate::netmap::Attachment;
use crate::update::UpdateStatus;

/// 一个运行着的节点现在的样子。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveStatus {
    /// 正在运行的程序的版本。
    pub version: String,
    pub uptime_secs: u64,
    pub name: String,
    pub virtual_ip: Option<Ipv4Addr>,
    pub network: String,
    pub netmap_version: u64,
    pub link: Link,
    /// controller 的地址；静态模式下没有。
    pub controller: Option<String>,
    /// 以本节点为起点或终点的活跃的流。更新等的就是它变成零。
    pub flows: usize,
    /// 本节点的 UDP 候选端点。
    pub endpoints: Vec<SocketAddr>,
    pub mapping_varies: Option<bool>,
    /// 可能有梯子或 VPN 接管了本节点的流量（默认路由在隧道类网卡上，或者各处看到的本节点公网地址不一样）。
    /// 不知道、旧版本的节点不给时是 `None`。
    pub diverted: Option<bool>,
    /// 挂靠的 relay 和到它们的延迟。
    pub attached: Vec<Attachment>,
    pub routes: Vec<LiveRoute>,
    /// `attached`、`routes`（路和换路的原因）里说到的 relay 的名字，和 `ping` 一样按
    /// [`Netmap::node_name`](crate::Netmap::node_name) 找。旧版本的节点不给，那时只写编号。
    pub relays: Vec<RelayName>,
    pub listeners: Vec<LiveListener>,
    pub update: LiveUpdate,
    /// 本节点启用为 relay 时有值。
    pub relay: Option<LiveRelay>,
    /// 本节点替别人连目标（出口一侧）的计数，配额用到了哪里。
    pub exit: Option<ExitReport>,
    /// ice3proxy（lane）。没有为任何对端打开、也从来没用过时没有。
    pub lanes: Option<LaneReport>,
    /// 正在用的性能档位。旧版本的节点不给。
    pub performance: Option<PerformanceReport>,
    /// 虚拟网卡。旧版本的节点不给。
    pub vnet: Option<VnetReport>,
}

/// 和 controller 的那条长连接。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// 静态模式：不连 controller。
    #[default]
    Static,
    Offline,
    Online,
    Revoked,
    Rejected,
    #[serde(other)]
    Unknown,
}

/// 到一个对端现在怎么走。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveRoute {
    pub peer: u32,
    pub name: String,
    pub virtual_ip: Option<Ipv4Addr>,
    pub route: Route,
    #[serde(default)]
    pub rtt_ms: Option<u32>,
    /// 这条路是多久之前换上的、为什么。这次启动以来没有换过时没有。
    #[serde(default)]
    pub since: Option<RouteSince>,
    /// 直连现在在哪一步，不管现在走不走它。旧版本的节点不给。
    #[serde(default)]
    pub direct_status: Option<DirectStatus>,
}

/// 一个监听现在的状态（[`LiveListener::state`]）。JSON 里的写法和上报给 controller 的 [`control::ListenState`] 的 `state` 一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListenerState {
    Listening,
    PortInUse,
    Failed,
    Virtual,
    Unsupported,
    /// 来自较新版本节点、当前版本无法识别的状态。
    #[serde(other)]
    Unknown,
}

impl From<&control::ListenState> for ListenerState {
    fn from(state: &control::ListenState) -> Self {
        match state {
            control::ListenState::Listening { .. } => Self::Listening,
            control::ListenState::PortInUse { .. } => Self::PortInUse,
            control::ListenState::Failed { .. } => Self::Failed,
            control::ListenState::Virtual => Self::Virtual,
            control::ListenState::Unsupported { .. } => Self::Unsupported,
            control::ListenState::Unknown => Self::Unknown,
        }
    }
}

/// 一个代理、一个组网入口，或者一条端口转发的监听一侧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveListener {
    /// 代理的名字，组网入口是 `local-socks5`、`local-http`，端口转发是 `forward-<编号>`。
    pub name: String,
    /// 配置里写的绑定地址。
    pub bind: SocketAddr,
    pub state: ListenerState,
    /// `port_in_use`、`failed`、`unsupported` 时是原因；端口写 0 时是实际的端口。
    #[serde(default)]
    pub detail: Option<String>,
    /// `listening` 时实际绑定的地址。
    #[serde(default)]
    pub local: Option<SocketAddr>,
    /// 没有绑上的原因的代码；`detail` 是系统的原话。
    #[serde(default)]
    pub cause: Option<BindCause>,
    /// 上面正在进行的连接数。
    #[serde(default)]
    pub active: usize,
    /// 这次运行以来客户端发进来的、发回给客户端的字节数。
    #[serde(default)]
    pub bytes_up: u64,
    #[serde(default)]
    pub bytes_down: u64,
}

/// 程序的更新。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveUpdate {
    pub status: UpdateStatus,
    /// 能不能自己更新，不能的话为什么。
    pub self_update: Option<SelfUpdate>,
    /// 正在排空：不接新的流，手上的结束之后重启。
    pub draining: bool,
}

/// relay 的计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveRelay {
    pub sessions: u64,
    pub forwarded_packets: u64,
    pub forwarded_bytes: u64,
    pub dropped: u64,
}

/// 一个 relay 的编号和名字。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayName {
    pub id: u32,
    pub name: String,
}

/// `ping` 的结果，也就是 `i3t ping` 显示的东西。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PingReport {
    /// 探测目标节点；无法识别时为 `None`。
    pub peer: Option<PingPeer>,
    pub outcome: PingOutcome,
    /// 已发送与已返回的往返次数，未返回计为丢包。
    pub sent: u32,
    pub received: u32,
    /// 已返回探测的往返耗时（微秒），按发送顺序排列。
    pub rtts_us: Vec<u64>,
    /// 测量开始和结束时该对节点连接所使用的路径；未知时为 `None`。仅首尾不同视为切换路径：中途切换后又恢复的不计入，
    /// 那种来回只在流日志里记（`route_changed`）。
    pub route_start: Option<Route>,
    pub route_end: Option<Route>,
    /// 上面两条路经过的 relay 的名字，按出现的先后，不重复。旧版本的节点不给，那时只写编号。
    pub relays: Vec<RelayName>,
}

/// 被问的节点。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingPeer {
    pub id: u32,
    pub name: String,
    pub virtual_ip: Ipv4Addr,
}

/// 量成了没有；没有的话为什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PingOutcome {
    /// 量了（丢没丢看 `sent` 和 `received`）。
    #[default]
    Done,
    /// 本节点的配置里没有这个节点：没有这个节点，或者访问规则没有把它和本节点连起来。
    UnknownNode,
    /// 是本节点自己。
    Myself,
    /// 本节点的访问规则不允许本节点访问它（只允许它访问本节点）。
    NotAllowed,
    /// 对端拒绝了：它那边的访问规则不允许本节点访问它。
    Refused,
    /// 无法向对端建立流：对端可能离线或无可用路径。
    Unreachable,
    /// 未能在时限内建立连接：对端未必离线，慢速链路建连可能需要数秒。
    ConnectTimeout,
    /// 对端版本过旧，不支持往返测量。
    Unsupported,
    /// 本节点上已有另一个 ping 正在执行。
    Busy,
    /// 来自较新版本节点、当前版本无法识别的结果状态。
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_from_another_version_still_reads() {
        let status: LiveStatus = serde_json::from_value(serde_json::json!({
            "version": "9.0.0", "link": "something_new", "added_later": 1,
            "update": { "status": { "state": "also_new" }, "added_later": true },
            "routes": [{ "peer": 2, "name": "nas", "virtual_ip": "10.66.0.2", "route": { "via": "none" } }]
        }))
        .unwrap();
        assert_eq!((status.link, status.update.status.clone(), status.routes.len()), (Link::Unknown, UpdateStatus::Unknown, 1));
        assert_eq!(serde_json::from_str::<LiveStatus>("{}").unwrap(), LiveStatus::default());
        assert_eq!(serde_json::to_value(Link::Online).unwrap(), "online");
    }

    #[test]
    fn listener_states_are_written_like_the_reported_listen_states() {
        let local: SocketAddr = "127.0.0.1:41000".parse().unwrap();
        let reported = [
            control::ListenState::Listening { local },
            control::ListenState::PortInUse { detail: String::new(), cause: None },
            control::ListenState::Failed { detail: String::new(), cause: None },
            control::ListenState::Virtual,
            control::ListenState::Unsupported { detail: String::new(), cause: None },
            control::ListenState::Unknown,
        ];
        for state in &reported {
            let written = serde_json::to_value(ListenerState::from(state)).unwrap();
            assert_eq!(written, serde_json::to_value(state).unwrap()["state"], "{state:?}");
            assert_eq!(serde_json::from_value::<ListenerState>(written).unwrap(), ListenerState::from(state));
        }
        assert_eq!(serde_json::from_value::<ListenerState>("something_new".into()).unwrap(), ListenerState::Unknown);
    }

    #[test]
    fn a_ping_report_from_another_version_still_reads() {
        let report: PingReport = serde_json::from_value(serde_json::json!({ "outcome": "new_outcome", "sent": 2, "later": [] })).unwrap();
        assert_eq!((report.outcome, report.sent, report.received), (PingOutcome::Unknown, 2, 0));
        assert_eq!(serde_json::to_value(PingOutcome::ConnectTimeout).unwrap(), "connect_timeout");
    }
}
