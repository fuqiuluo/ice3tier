//! 节点本机 RPC：节点进程（Core）和本机的客户端（命令行 `i3t`、桌面程序）之间的消息。
//!
//! Core 一启动就开着它，节点有没有加入网络、配置对不对都一样（[`CoreState`]）。对节点的操作都由 Core 做：
//! 客户端经这里请它加入网络、改设置、重启，自己不碰状态目录。
//!
//! 承载它们的是一条本机长连接：Unix 上是 Unix 域套接字，Windows 上是命名管道。谁能做什么由 Core 按操作系统报告的
//! 对端身份决定（[`Role`]）。每条消息是一帧，和节点与 controller 之间的一样：4 字节大端长度（不含它自己），后面是
//! 一个 JSON 对象，对象里的 `type` 字段说明是哪一种消息。客户端发给 Core 的一帧最长 [`MAX_REQUEST_LEN`]，Core 发给
//! 客户端的最长 [`MAX_RESPONSE_LEN`]，超了就断开。
//!
//! 一条连接的过程：
//!
//! 1. 客户端连上之后 [`HELLO_TIMEOUT_SECS`] 秒内发 [`Hello`]，否则 Core 断开。
//! 2. Core 回 [`Welcome`]，或者回 [`Refused`] 后断开（没有权限、接口版本不兼容、连接太多）。
//! 3. 之后客户端可以连着发多个 [`Call`]、[`Subscribe`]，不用等前一个的应答。应答可以不按顺序到，按 `id` 对上。
//!    `id` 由客户端选，`call` 和 `subscribe` 共用一个编号空间，在一条连接上不能和还没有结束的重复。
//! 4. Core 的进程要退出时（停止，或者更新换了程序），先给每条连接发 [`Bye`]，再断开。节点在进程内重启时连接不断，
//!    订阅了 `state` 的客户端看到 [`CoreState::Restarting`]，然后是新的阶段。
//! 5. 任何一方都可以随时断开，这条连接上的订阅一并取消。
//!
//! ```text
//! C → {"type":"hello","api":1,"client":"i3t/0.1.35","lang":"zh-CN"}
//! S → {"type":"welcome","api":1,"version":"0.1.35","caps":["subscribe"],"role":"reader","state":{"state":"running"},"supervisor":"systemd"}
//! C → {"type":"subscribe","id":1,"topic":"status","params":{"interval_ms":1000}}
//! S → {"type":"event","id":1,"topic":"status","value":{…}}
//! C → {"type":"call","id":2,"method":"ping","params":{"peer":"nas","count":4}}
//! S → {"type":"result","id":2,"value":{…}}
//! S → {"type":"bye","reason":"restarting"}
//! ```
//!
//! 兼容性和 crate 里别的约定一样：新增字段带默认值，接收方忽略不认识的字段；不认识的取值归为 `Unknown`。
//! 只有不兼容的改动才把 [`API`] 加一；可选的功能写在 [`Welcome::caps`] 里，客户端按它判断能用什么，不看 Core 的版本号。

use std::net::{Ipv4Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::control::ExitProblem;
use crate::netmap::ExitAssignment;

pub mod live;

pub use live::{
    Link, ListenerState, LiveListener, LiveRelay, LiveRoute, LiveStatus, LiveUpdate, PingOutcome, PingPeer, PingReport, RelayName,
};

/// 接口的版本。只有不兼容的改动才加一。
pub const API: u32 = 1;

/// 客户端发给 Core 的一帧最长多少字节。请求都很小，这样一个客户端撑不大 Core 的内存。
pub const MAX_REQUEST_LEN: usize = 64 * 1024;

/// Core 发给客户端的一帧最长多少字节：上千个对端时 [`LiveStatus`] 也有几百 KB。
pub const MAX_RESPONSE_LEN: usize = crate::control::MAX_FRAME_LEN;

/// 连上之后多久之内要发 [`Hello`]。
pub const HELLO_TIMEOUT_SECS: u64 = 5;

/// 方法的名字（[`Call::method`]）。每个方法在 Core 的哪些阶段能用，见 `docs/design/core-service.md` 第 4.3 节；
/// 用不了时回 [`ErrorCode::WrongState`]。
pub mod method {
    use super::Role;

    /// 节点现在的样子，结果是 [`LiveStatus`](super::LiveStatus)。要 reader。只在 `running` 时能用。
    pub const STATUS: &str = "status";
    /// 在到另一个节点的连接上量往返，参数是 [`PingParams`](super::PingParams)，结果是 [`PingReport`](super::PingReport)。要 reader。
    /// 只在 `running` 时能用。
    pub const PING: &str = "ping";
    /// Core 在哪个阶段，结果是 [`CoreState`](super::CoreState)。要 reader。
    pub const STATE: &str = "state";
    /// 这个节点是谁、加入了哪个网络，结果是 [`Identity`](super::Identity)。要 reader。
    pub const IDENTITY: &str = "identity";
    /// 本机的设置现在的值，结果是 [`Settings`](super::Settings)。要 reader。
    pub const SETTINGS: &str = "settings";
    /// 改本机的设置，参数是 [`SetParams`](super::SetParams)，结果是 [`SetResult`](super::SetResult)。要 operator。
    pub const SET: &str = "set";
    /// 让节点在进程内重启：重读配置，重新连接。没有参数，结果是空对象。要 operator。
    pub const RESTART: &str = "restart";
    /// 让节点停下，Core 留着；重启进程之后还是停着。没有参数，结果是空对象。要 operator。
    pub const DOWN: &str = "down";
    /// 让停着的节点运行起来。没有参数，结果是空对象。要 operator。
    pub const UP: &str = "up";
    /// 用注册令牌加入网络，参数是 [`JoinParams`](super::JoinParams)，结果是 [`Identity`](super::Identity)。要 operator。
    pub const JOIN: &str = "join";
    /// 离开网络：忘掉 controller 和它给的东西，密钥留着。没有参数，结果是空对象。要 operator。
    pub const LEAVE: &str = "leave";
    /// 网络里各个节点的 hosts 条目，结果是 [`Hosts`](super::Hosts)。要 reader。
    pub const HOSTS: &str = "hosts";
    /// 哪些账户获准使用本机 RPC，结果是 [`LocalEntry`](super::LocalEntry) 的列表。要 admin。
    pub const LOCAL_LIST: &str = "local.list";
    /// 让一个账户使用本机 RPC，参数是 [`LocalAllowParams`](super::LocalAllowParams)，结果是空对象。要 admin。
    pub const LOCAL_ALLOW: &str = "local.allow";
    /// 不再让一个账户使用本机 RPC，参数是 [`LocalDenyParams`](super::LocalDenyParams)，结果是
    /// [`LocalDenyResult`](super::LocalDenyResult)。要 admin。
    pub const LOCAL_DENY: &str = "local.deny";

    /// 这个方法要的角色。不认识的方法没有。
    #[must_use]
    pub fn role(method: &str) -> Option<Role> {
        match method {
            STATUS | PING | STATE | IDENTITY | SETTINGS | HOSTS => Some(Role::Reader),
            SET | RESTART | DOWN | UP | JOIN | LEAVE => Some(Role::Operator),
            LOCAL_LIST | LOCAL_ALLOW | LOCAL_DENY => Some(Role::Admin),
            _ => None,
        }
    }
}

/// 订阅的主题（[`Subscribe::topic`]）。
pub mod topic {
    use super::Role;

    /// 按间隔推 [`LiveStatus`](super::LiveStatus) 的快照，参数是 [`StatusParams`](super::StatusParams)。要 reader。
    /// 节点不在 `running` 时不推，回到 `running` 之后接着推。
    pub const STATUS: &str = "status";
    /// [`CoreState`](super::CoreState) 变化时推。要 reader。
    pub const STATE: &str = "state";
    /// Core 的日志，参数是 [`LogParams`](super::LogParams)，推的是 [`LogLine`](super::LogLine)。要 operator：日志里有出口
    /// 替别人连的目标地址。
    pub const LOG: &str = "log";

    /// 这个主题要的角色。不认识的主题没有。
    #[must_use]
    pub fn role(topic: &str) -> Option<Role> {
        match topic {
            STATUS | STATE => Some(Role::Reader),
            LOG => Some(Role::Operator),
            _ => None,
        }
    }
}

/// 可选的功能（[`Welcome::caps`]）。
pub mod cap {
    /// 支持 [`Subscribe`](super::Subscribe)。
    pub const SUBSCRIBE: &str = "subscribe";
    /// 支持 `identity`、`settings`、`set`、`restart`、`down`、`up`、`hosts`。
    pub const SET: &str = "set";
    /// 支持 `join`、`leave`。
    pub const JOIN: &str = "join";
    /// 支持订阅 `log`。
    pub const LOG: &str = "log";
    /// 支持 `local.list`、`local.allow`、`local.deny`。
    pub const LOCAL: &str = "local";
}

/// `ping` 不说要几个时量几个往返。
pub const PING_DEFAULT_COUNT: u32 = 5;
/// `ping` 最多量几个。
pub const PING_MAX_COUNT: u32 = 10;

/// 订阅 `status` 时推送的间隔（毫秒）能取的范围和默认值。
pub const STATUS_INTERVAL_MS: RangeInclusive<u64> = 500..=60_000;
pub const STATUS_DEFAULT_INTERVAL_MS: u64 = 1000;

/// 客户端发给 Core 的消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToCore {
    Hello(Hello),
    Call(Call),
    Subscribe(Subscribe),
    Unsubscribe(Unsubscribe),
}

impl ToCore {
    /// 这几种消息的 `type`。Core 用它分清"不认识的消息"和"认识、但是写错了"。
    pub const TYPES: [&'static str; 4] = ["hello", "call", "subscribe", "unsubscribe"];
}

/// 握手：连上之后的第一条消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// 客户端说的接口版本，现在是 [`API`]。
    pub api: u32,
    /// 客户端是谁，写成 `程序/版本`，只用来记日志。
    #[serde(default)]
    pub client: String,
    /// 错误说明用哪种语言（`zh-CN`、`en`）。不给就按 Core 所在系统的语言。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// 调一个方法。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: u64,
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

/// 订阅一个主题。订阅后立即推一次当前值，之后按间隔或者变化时推。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subscribe {
    pub id: u64,
    pub topic: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

/// 取消一个订阅。不认识的 `id` 不回什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unsubscribe {
    pub id: u64,
}

/// 方法 `ping` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingParams {
    /// 节点名、全名或者虚拟 IP。
    pub peer: String,
    /// 1 到 [`PING_MAX_COUNT`]。
    #[serde(default = "ping_default_count")]
    pub count: u32,
}

fn ping_default_count() -> u32 {
    PING_DEFAULT_COUNT
}

/// 主题 `status` 的参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StatusParams {
    /// 在 [`STATUS_INTERVAL_MS`] 之内，不给是 [`STATUS_DEFAULT_INTERVAL_MS`]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_ms: Option<u64>,
}

/// 方法 `identity` 和 `join` 的结果：这个节点是谁，加入了哪个网络。没有加入时只有公钥。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Identity {
    /// 节点的公钥。密钥在 Core 第一次启动时生成，离开网络时留着。
    #[serde(default)]
    pub public_key: String,
    /// controller 的地址。
    #[serde(default)]
    pub controller: Option<String>,
    /// 网络的名字。
    #[serde(default)]
    pub network: Option<String>,
    /// 网络的地址段。
    #[serde(default)]
    pub network_cidr: Option<Ipv4Net>,
    /// 节点在网络里的名字。
    #[serde(default)]
    pub node: Option<String>,
    /// 节点的全名：`<名字>.<网络域名>`。
    #[serde(default)]
    pub fqdn: Option<String>,
    #[serde(default)]
    pub virtual_ip: Option<Ipv4Addr>,
    /// 手上那份 netmap：版本，里面有几个对端、几个 relay。
    #[serde(default)]
    pub netmap: Option<NetmapSummary>,
}

/// 一份 netmap 的大小。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NetmapSummary {
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub peers: usize,
    #[serde(default)]
    pub relays: usize,
}

/// `[lane] pool` 没有写时的值。
pub const DEFAULT_LANE_POOL: u16 = 4;

/// 方法 `settings` 的结果：`i3t set` 能改的每一项现在的值，和几项只读的。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Settings {
    /// 节点绑定的端口。只读：要改得改配置文件。
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub can_exit: bool,
    #[serde(default)]
    pub can_relay: bool,
    #[serde(default)]
    pub relay_address: Option<SocketAddr>,
    #[serde(default)]
    pub throughput_tests: bool,
    /// 本机配置里的性能档位（controller 选了档位时以它的为准）。
    #[serde(default)]
    pub profile: String,
    /// 虚拟网卡开着。
    #[serde(default)]
    pub network: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_node: Option<u32>,
    #[serde(default)]
    pub exit_mode: String,
    #[serde(default)]
    pub exit_allow_lan: bool,
    #[serde(default)]
    pub exit_phase: String,
    #[serde(default)]
    pub exit_subnets: Vec<String>,
    #[serde(default)]
    pub exit_domains: Vec<String>,
    #[serde(default)]
    pub exit_error: Option<String>,
    #[serde(default)]
    pub exit_authorization: String,
    #[serde(default)]
    pub gateway_phase: String,
    #[serde(default)]
    pub gateway_wan: bool,
    #[serde(default)]
    pub gateway_subnets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_dns: Option<std::net::Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exit_candidates: Vec<u32>,
    /// `exit_candidates` 里 controller 此刻看不到在线的。只是提示：已经选中的照常使用，没选的不让新选。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exit_offline: Vec<u32>,
    /// 本机 Core 支持阻断直出和路由接管。老 Core 不显示可操作的入口。
    #[serde(default)]
    pub exit_supported: bool,
    /// Some(true) 表示已经在系统中确认了客户端的直出阻断规则。未选择时为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_guard: Option<bool>,
    /// 经出口的路由和放行已经配好。网卡装着但还没配好时为假：这时业务流量仍被阻断，巡检在接着配。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exit_routed: bool,
    /// controller 可以替这台设备选出口。老 Core 没有这一项，读成不可以。
    #[serde(default)]
    pub exit_control: bool,
    /// controller 定的出口。只有 `exit_control` 开着时才有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_assigned: Option<ExitAssignment>,
    /// 它为什么还没有起作用；已经照着做了、或者还没来得及做时没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_problem: Option<ExitProblem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_interface: Option<String>,
    #[serde(default)]
    pub firewall: bool,
    #[serde(default)]
    pub mtu: u16,
    #[serde(default)]
    pub offload: bool,
    /// 和每个对端之间平时至少备着几条空闲的 ice3proxy 连接（`[lane] pool`）。没有这一项的老 Core 是 `None`。
    #[serde(default)]
    pub lane_pool: Option<u16>,
    /// 节点被 `down` 停下了。它是开关，不在配置文件里。
    #[serde(default)]
    pub down: bool,
    /// 配置文件在哪里。
    #[serde(default)]
    pub config_path: String,
}

/// 方法 `set` 的参数：一次改几项。先全部校验，都合法才写；有要重启才生效的，节点在进程内重启一次。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetParams {
    pub changes: Vec<SettingChange>,
}

/// 改一项设置。写法和 `i3t set <setting> <value>` 一样：`can-exit on`、`mtu 1400`、`relay-address off`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingChange {
    pub setting: String,
    pub value: String,
}

/// 方法 `set` 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SetResult {
    /// 节点为这次修改重启了。节点没有在运行时（停着、没加入）不用重启，下次启动就按新的来。
    #[serde(default)]
    pub restarted: bool,
    /// 这次在本机上选了出口，controller 因此不能再替这台设备选（`exit-control` 跟着关上了）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exit_control_off: bool,
}

/// 方法 `join` 的参数。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinParams {
    /// 注册令牌。Core 不把它写进日志和错误说明。
    pub token: String,
    /// 顺便声明可以作为 relay、出口；不给就保持配置文件里原来的。
    #[serde(default)]
    pub can_relay: bool,
    #[serde(default)]
    pub can_exit: bool,
}

/// 令牌不能进日志。
impl std::fmt::Debug for JoinParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinParams").field("can_relay", &self.can_relay).field("can_exit", &self.can_exit).finish_non_exhaustive()
    }
}

/// 方法 `hosts` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Hosts {
    /// 带起止标记的一整块 hosts 条目，`i3t hosts` 打印的就是它。没有加入网络时是空的。
    #[serde(default)]
    pub block: String,
}

/// `[local]` 里的一项（方法 `local.list`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalEntry {
    /// 配置文件里的写法：账户名，或者 `group:组名`。
    pub account: String,
    pub role: Role,
    /// 现在解析成什么（Unix 上是 `u:<uid>`、`g:<gid>`，Windows 上是 SID）；解析不了时没有，这一项不起作用。
    #[serde(default)]
    pub resolved: Option<String>,
}

/// 方法 `local.allow` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAllowParams {
    /// 账户名，或者 `group:组名`；Windows 上也可以写 SID。
    pub account: String,
    /// [`Role::Reader`] 或者 [`Role::Operator`]。
    pub role: Role,
}

/// 方法 `local.deny` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalDenyParams {
    pub account: String,
}

/// 方法 `local.deny` 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LocalDenyResult {
    /// 它原来在列表里。
    #[serde(default)]
    pub removed: bool,
}

/// 主题 `log` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LogParams {
    /// 最低到哪一级：`error`、`warn`、`info`（默认）、`debug`、`trace`。Core 自己没有记下来的级别要不到。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// 订阅时先补发最近的多少条（最多 [`LOG_BACKLOG_MAX`]），默认不补。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backlog: Option<usize>,
}

/// 订阅 `log` 时最多补发这么多条。
pub const LOG_BACKLOG_MAX: usize = 200;

/// 主题 `log` 推的一条日志。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LogLine {
    /// 什么时候（[`timestamp`] 的写法，带毫秒）。
    #[serde(default)]
    pub at: String,
    /// `error`、`warn`、`info`、`debug`、`trace`。
    #[serde(default)]
    pub level: String,
    /// 哪个模块记的。
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub message: String,
    /// 在这一条之前，因为客户端读得慢丢了几条。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dropped: u64,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde 的 skip_serializing_if 给的是引用")]
fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// 一个时刻写成 `2026-12-03T10:00:05Z`（UTC），`millis` 为真时带毫秒：`2026-12-03T10:00:05.123Z`。
#[must_use]
pub fn timestamp(at: SystemTime, millis: bool) -> String {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = since.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // 从 1970-01-01 起的天数换成年月日（Howard Hinnant 的 civil_from_days）。
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (rest / 3_600, rest % 3_600 / 60, rest % 60);
    let fraction = if millis { format!(".{:03}", since.subsec_millis()) } else { String::new() };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}Z")
}

/// 读 [`timestamp`] 写出来的时刻。写法不对时是 `None`。
#[must_use]
pub fn parse_timestamp(text: &str) -> Option<SystemTime> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut date = date.splitn(3, '-').map(str::parse::<u64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let (time, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut time = time.splitn(3, ':').map(str::parse::<u64>);
    let (hour, minute, second) = (time.next()?.ok()?, time.next()?.ok()?, time.next()?.ok()?);
    // 年份有上限：再大的不是时刻，算天数时也会溢出。
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let millis = if fraction.is_empty() { 0 } else { format!("{fraction:0<3}").get(..3)?.parse::<u64>().ok()? };
    // 年月日换成从 1970-01-01 起的天数（days_from_civil）。
    let year = year - u64::from(month <= 2);
    let era = year / 400;
    let year_of_era = year % 400;
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = (era * 146_097 + day_of_era).checked_sub(719_468)?;
    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second;
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))?.checked_add(Duration::from_millis(millis))
}

/// Core 发给客户端的消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToClient {
    Welcome(Welcome),
    Refused(Refused),
    Result(Answer),
    Error(Failure),
    Event(Event),
    Bye(Bye),
    /// 更新的 Core 发来的、这个版本不认识的消息。客户端跳过它。
    #[serde(other)]
    Unknown,
}

/// 握手成功。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    /// Core 说的接口版本。
    pub api: u32,
    /// Core 的程序版本，只给人看：能用什么按 `caps` 判断。
    #[serde(default)]
    pub version: String,
    /// 可选的功能（[`cap`]）。
    #[serde(default)]
    pub caps: Vec<String>,
    /// 这条连接的角色。GUI 据此把用不了的按钮置灰。
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub state: CoreState,
    /// 谁在看护 Core：没有时（终端里运行）是 `None`。
    #[serde(default)]
    pub supervisor: Option<Supervisor>,
}

/// 握手被拒，之后 Core 断开连接。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// [`ErrorCode::Unauthorized`]、[`ErrorCode::ApiMismatch`] 或 [`ErrorCode::Busy`]。
    pub code: ErrorCode,
    #[serde(default)]
    pub message: String,
    /// `api_mismatch` 时是 Core 自己的接口版本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<u32>,
}

/// 一次调用的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub id: u64,
    pub value: Value,
}

/// 一次调用或者订阅出了错，或者一帧读不懂（这时没有 `id`）。连接仍然可用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub code: ErrorCode,
    /// 给人看的说明，按 [`Hello::lang`] 写。判断用 `code`，不要解析它。
    #[serde(default)]
    pub message: String,
    /// [`ErrorCode::WrongState`] 时是 Core 现在的阶段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<CoreState>,
}

/// 订阅推送的一个值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: u64,
    pub topic: String,
    pub value: Value,
}

/// Core 要断开所有连接了。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bye {
    pub reason: ByeReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByeReason {
    /// 停止：停服务、Ctrl-C。
    Stopping,
    /// 进程马上重新起来：更新换了程序文件。客户端退避着重连（0.5 秒起，最长 5 秒）。
    Restarting,
    #[serde(other)]
    Unknown,
}

/// 一条连接能做什么。每条连接在握手时定一次。
///
/// 按 [`Role::allows`] 比较：`admin` 能做 `operator` 的一切，`operator` 能做 `reader` 的一切。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// 看状态、`ping`、订阅状态。
    Reader,
    /// 另外能改设置、重启、让节点停下和运行、加入和离开网络、看日志。
    Operator,
    /// 全部。root、Core 自己的账户；Windows 上还有 SYSTEM 和提权的管理员。
    Admin,
    /// 更新的 Core 给的、这个版本不认识的角色。当作什么都不能做。
    #[default]
    #[serde(other)]
    Unknown,
}

impl Role {
    /// 这个角色能不能做要 `needed` 的事。
    #[must_use]
    pub fn allows(self, needed: Self) -> bool {
        self.rank().zip(needed.rank()).is_some_and(|(have, need)| have >= need)
    }

    fn rank(self) -> Option<u8> {
        match self {
            Self::Reader => Some(1),
            Self::Operator => Some(2),
            Self::Admin => Some(3),
            Self::Unknown => None,
        }
    }
}

/// Core 在哪个阶段。Core 的进程一直在，本机 RPC 一直开着；节点（连 controller、虚拟网卡、转发）只在 `running` 时运行。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CoreState {
    /// 本机 RPC 已经开了，节点正在起来。
    Starting,
    /// 节点正在运行。
    Running,
    /// 有人用 `down` 让节点停下了。重启进程之后还是停着，`up` 才运行。
    Down,
    /// 还没有加入网络，等着 `join`。
    Unjoined,
    /// 被 controller 吊销了。可以重新 `join`，或者 `leave`。
    Revoked,
    /// controller 不认识这个节点（可能被删掉了）。可以重新 `join`，或者 `leave`。
    Rejected,
    /// 正在向 controller 注册。
    Joining,
    /// 配置文件读不出来，或者里面有不合法的值。节点不启动，`set` 修好或者改好文件之后 `restart`。
    ConfigError {
        /// 哪里不对。
        #[serde(default)]
        message: String,
        /// 配置文件在哪里。
        #[serde(default)]
        path: String,
    },
    /// 节点没能起来（比如端口被占），原因可能自己消失：Core 过一会儿再试。
    Backoff {
        #[serde(default)]
        message: String,
        /// 什么时候再试（[`timestamp`] 的写法）。
        #[serde(default)]
        retry_at: String,
    },
    /// 节点正在重启，马上回来。`reason` 是 [`RestartReason::Update`] 时进程也要换，别的都在进程内。没写原因的当作
    /// 不认识的原因。
    Restarting {
        #[serde(default)]
        reason: RestartReason,
    },
    /// Core 正在停止。
    Stopping,
    /// 更新的 Core 给的、这个版本不认识的阶段。
    #[default]
    #[serde(other)]
    Unknown,
}

impl CoreState {
    /// 写在 JSON 里的名字。
    #[must_use]
    pub fn spelling(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Down => "down",
            Self::Unjoined => "unjoined",
            Self::Revoked => "revoked",
            Self::Rejected => "rejected",
            Self::Joining => "joining",
            Self::ConfigError { .. } => "config_error",
            Self::Backoff { .. } => "backoff",
            Self::Restarting { .. } => "restarting",
            Self::Stopping => "stopping",
            Self::Unknown => "unknown",
        }
    }
}

/// 为什么重启。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartReason {
    /// 程序更新完了：进程退出，由服务管理器拉起新的程序。
    Update,
    /// 改了要重启才生效的设置。
    Settings,
    /// 有人要它重启（`restart`、`up`）。
    Requested,
    /// 刚加入了网络。
    Joined,
    /// 上次没起来，到点再试。
    Retry,
    #[serde(other)]
    #[default]
    Unknown,
}

/// 谁在看护 Core，也就是 Core 退出之后谁把它拉起来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Supervisor {
    Systemd,
    Launchd,
    /// Windows 的服务控制管理器。
    Scm,
    #[serde(other)]
    Unknown,
}

/// 错误的代码。客户端按它判断，不解析说明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// 帧的内容不是带 `type` 的 JSON 对象。
    BadFrame,
    /// 参数不对、`id` 重复。
    BadRequest,
    UnknownMessage,
    UnknownMethod,
    UnknownTopic,
    /// 角色不够；在 [`Refused`] 里表示连接被拒绝。
    Unauthorized,
    /// 接口版本不兼容（只出现在 [`Refused`] 里）。
    ApiMismatch,
    /// 连接数超限（只出现在 [`Refused`] 里）。
    Busy,
    /// 这个方法在 Core 现在的阶段用不了；[`Failure::state`] 是现在的阶段。
    WrongState,
    /// 已经加入了网络：先 `leave`，或者等它被吊销。
    AlreadyJoined,
    /// 注册令牌的写法不对。
    InvalidToken,
    /// controller 拒绝了注册，或者连不上它。
    EnrollFailed,
    /// 本次浏览器注册确定没有完成。申请仍在客户端手上时，可以收回未用的授权。
    EnrollAborted,
    /// Core 正向原 controller 核实注册结果，客户端不能取消或发起另一次注册。
    EnrollPending,
    /// Core 自己出错。
    Internal,
    #[serde(other)]
    Unknown,
}

impl ErrorCode {
    /// 写在 JSON 里的样子。
    #[must_use]
    pub fn spelling(self) -> &'static str {
        match self {
            Self::BadFrame => "bad_frame",
            Self::BadRequest => "bad_request",
            Self::UnknownMessage => "unknown_message",
            Self::UnknownMethod => "unknown_method",
            Self::UnknownTopic => "unknown_topic",
            Self::Unauthorized => "unauthorized",
            Self::ApiMismatch => "api_mismatch",
            Self::Busy => "busy",
            Self::WrongState => "wrong_state",
            Self::AlreadyJoined => "already_joined",
            Self::InvalidToken => "invalid_token",
            Self::EnrollFailed => "enroll_failed",
            Self::EnrollAborted => "enroll_aborted",
            Self::EnrollPending => "enroll_pending",
            Self::Internal => "internal",
            Self::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn settings_from_a_core_without_the_lane_pool_still_read() {
        let old: Settings = serde_json::from_value(json!({"port": 20330, "mtu": 1280, "offload": true})).unwrap();
        assert_eq!(old.lane_pool, None);
        let new = Settings { lane_pool: Some(8), ..Settings::default() };
        assert_eq!(serde_json::to_value(&new).unwrap()["lane_pool"], 8);
        assert_eq!(serde_json::from_value::<Settings>(serde_json::to_value(&new).unwrap()).unwrap(), new);
    }

    #[test]
    fn messages_are_written_as_the_spec_shows() {
        let hello = ToCore::Hello(Hello { api: 1, client: "i3t-gui/0.1.0".into(), lang: Some("zh-CN".into()) });
        assert_eq!(serde_json::to_value(&hello).unwrap(), json!({"type": "hello", "api": 1, "client": "i3t-gui/0.1.0", "lang": "zh-CN"}));
        let call = ToCore::Call(Call { id: 1, method: method::STATUS.into(), params: Value::Null });
        assert_eq!(serde_json::to_value(&call).unwrap(), json!({"type": "call", "id": 1, "method": "status"}));
        let ping = serde_json::to_value(PingParams { peer: "nas".into(), count: 4 }).unwrap();
        let call = ToCore::Call(Call { id: 2, method: method::PING.into(), params: ping });
        assert_eq!(
            serde_json::to_value(&call).unwrap(),
            json!({"type": "call", "id": 2, "method": "ping", "params": {"peer": "nas", "count": 4}})
        );
        assert_eq!(serde_json::to_value(ToCore::Unsubscribe(Unsubscribe { id: 3 })).unwrap(), json!({"type": "unsubscribe", "id": 3}));

        let welcome = ToClient::Welcome(Welcome {
            api: 1,
            version: "0.1.30".into(),
            caps: vec![cap::SUBSCRIBE.into()],
            role: Role::Reader,
            state: CoreState::Running,
            supervisor: Some(Supervisor::Systemd),
        });
        assert_eq!(
            serde_json::to_value(&welcome).unwrap(),
            json!({"type": "welcome", "api": 1, "version": "0.1.30", "caps": ["subscribe"], "role": "reader",
                   "state": {"state": "running"}, "supervisor": "systemd"})
        );
        let error = ToClient::Error(Failure { id: None, code: ErrorCode::BadFrame, message: "…".into(), state: None });
        assert_eq!(serde_json::to_value(&error).unwrap(), json!({"type": "error", "code": "bad_frame", "message": "…"}));
        let restarting = CoreState::Restarting { reason: RestartReason::Update };
        assert_eq!(serde_json::to_value(restarting).unwrap(), json!({"state": "restarting", "reason": "update"}));
        let wrong =
            ToClient::Error(Failure { id: Some(5), code: ErrorCode::WrongState, message: "…".into(), state: Some(CoreState::Unjoined) });
        assert_eq!(
            serde_json::to_value(&wrong).unwrap(),
            json!({"type": "error", "id": 5, "code": "wrong_state", "message": "…", "state": {"state": "unjoined"}})
        );
        assert_eq!(
            serde_json::to_value(ToClient::Bye(Bye { reason: ByeReason::Restarting })).unwrap(),
            json!({"type": "bye", "reason": "restarting"})
        );
    }

    #[test]
    fn a_client_reads_what_a_newer_core_sends() {
        let unknown: ToClient = serde_json::from_value(json!({"type": "log_line", "at": 1})).unwrap();
        assert_eq!(unknown, ToClient::Unknown);
        let welcome: ToClient = serde_json::from_value(json!({
            "type": "welcome", "api": 1, "role": "superuser", "state": {"state": "hibernating"}, "supervisor": "runit", "later": true
        }))
        .unwrap();
        let ToClient::Welcome(welcome) = welcome else { panic!("{welcome:?}") };
        assert_eq!((welcome.role, welcome.state, welcome.supervisor), (Role::Unknown, CoreState::Unknown, Some(Supervisor::Unknown)));
        let error: ToClient = serde_json::from_value(json!({"type": "error", "id": 4, "code": "brand_new"})).unwrap();
        assert_eq!(error, ToClient::Error(Failure { id: Some(4), code: ErrorCode::Unknown, message: String::new(), state: None }));
    }

    #[test]
    fn every_state_is_spelt_as_the_spec_shows() {
        let states = [
            (CoreState::Starting, json!({"state": "starting"})),
            (CoreState::Running, json!({"state": "running"})),
            (CoreState::Down, json!({"state": "down"})),
            (CoreState::Unjoined, json!({"state": "unjoined"})),
            (CoreState::Revoked, json!({"state": "revoked"})),
            (CoreState::Rejected, json!({"state": "rejected"})),
            (CoreState::Joining, json!({"state": "joining"})),
            (
                CoreState::ConfigError { message: "mtu".into(), path: "/var/lib/i3t/config.toml".into() },
                json!({"state": "config_error", "message": "mtu", "path": "/var/lib/i3t/config.toml"}),
            ),
            (
                CoreState::Backoff { message: "port".into(), retry_at: "2026-12-03T10:00:05Z".into() },
                json!({"state": "backoff", "message": "port", "retry_at": "2026-12-03T10:00:05Z"}),
            ),
            (CoreState::Restarting { reason: RestartReason::Joined }, json!({"state": "restarting", "reason": "joined"})),
            (CoreState::Restarting { reason: RestartReason::Retry }, json!({"state": "restarting", "reason": "retry"})),
            (CoreState::Stopping, json!({"state": "stopping"})),
        ];
        for (state, written) in states {
            assert_eq!(serde_json::to_value(&state).unwrap(), written);
            assert_eq!(serde_json::from_value::<CoreState>(written.clone()).unwrap(), state);
            assert_eq!(written["state"], state.spelling());
        }
        let later: CoreState = serde_json::from_value(json!({"state": "restarting", "reason": "moon"})).unwrap();
        assert_eq!(later, CoreState::Restarting { reason: RestartReason::Unknown });
    }

    #[test]
    fn every_method_and_topic_has_a_role_and_nothing_else_does() {
        use method::{
            DOWN, HOSTS, IDENTITY, JOIN, LEAVE, LOCAL_ALLOW, LOCAL_DENY, LOCAL_LIST, PING, RESTART, SET, SETTINGS, STATE, STATUS, UP,
        };
        for reader in [STATUS, PING, STATE, IDENTITY, SETTINGS, HOSTS] {
            assert_eq!(method::role(reader), Some(Role::Reader), "{reader}");
        }
        for operator in [SET, RESTART, DOWN, UP, JOIN, LEAVE] {
            assert_eq!(method::role(operator), Some(Role::Operator), "{operator}");
        }
        for admin in [LOCAL_LIST, LOCAL_ALLOW, LOCAL_DENY] {
            assert_eq!(method::role(admin), Some(Role::Admin), "{admin}");
        }
        assert_eq!(method::role("nope"), None);
        assert_eq!((topic::role(topic::STATUS), topic::role(topic::STATE)), (Some(Role::Reader), Some(Role::Reader)));
        assert_eq!((topic::role(topic::LOG), topic::role("nope")), (Some(Role::Operator), None));
    }

    #[test]
    fn a_join_token_stays_out_of_debug_output() {
        let params = JoinParams { token: "i3t-secret".into(), can_relay: true, can_exit: false };
        assert!(!format!("{params:?}").contains("secret"));
        assert_eq!(serde_json::to_value(&params).unwrap(), json!({"token": "i3t-secret", "can_relay": true, "can_exit": false}));
    }

    #[test]
    fn timestamps_are_written_in_utc_and_read_back() {
        let at = |secs: u64, millis: u64| UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_millis(millis);
        assert_eq!(timestamp(at(0, 0), false), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(at(1_796_292_005, 123), false), "2026-12-03T10:00:05Z");
        assert_eq!(timestamp(at(1_796_292_005, 123), true), "2026-12-03T10:00:05.123Z");
        assert_eq!(timestamp(at(951_782_400, 0), false), "2000-02-29T00:00:00Z", "闰日");
        assert_eq!(timestamp(at(4_102_444_799, 0), false), "2099-12-31T23:59:59Z");
        for (secs, millis) in [(0, 0), (1_796_292_005, 123), (951_782_400, 0), (951_868_799, 999), (4_102_444_799, 7)] {
            assert_eq!(parse_timestamp(&timestamp(at(secs, millis), true)), Some(at(secs, millis)));
            assert_eq!(parse_timestamp(&timestamp(at(secs, millis), false)), Some(at(secs, 0)));
        }
        for bad in ["", "2026-12-03", "2026-12-03T10:00:05", "2026-13-03T10:00:05Z", "1969-12-31T23:59:59Z", "x-y-zTa:b:cZ"] {
            assert_eq!(parse_timestamp(bad), None, "{bad:?}");
        }
        // 别人发来的、大得离谱的年份：不是时刻，也不能让算天数的地方溢出。
        assert_eq!(parse_timestamp("18446744073709551615-01-01T00:00:00Z"), None);
        assert_eq!(parse_timestamp("10000-01-01T00:00:00Z"), None);
        assert!(parse_timestamp("9999-12-31T23:59:59Z").is_some());
        let state: CoreState = serde_json::from_value(json!({"state": "restarting"})).unwrap();
        assert_eq!(state, CoreState::Restarting { reason: RestartReason::Unknown }, "没写原因的也读得懂");
    }

    #[test]
    fn roles_are_ordered_and_an_unknown_one_can_do_nothing() {
        assert!(Role::Admin.allows(Role::Operator) && Role::Operator.allows(Role::Reader) && Role::Reader.allows(Role::Reader));
        assert!(!Role::Reader.allows(Role::Operator) && !Role::Operator.allows(Role::Admin));
        assert!(!Role::Unknown.allows(Role::Reader));
    }

    #[test]
    fn error_codes_spell_like_their_json() {
        for code in [
            ErrorCode::BadFrame,
            ErrorCode::UnknownTopic,
            ErrorCode::ApiMismatch,
            ErrorCode::Internal,
            ErrorCode::EnrollFailed,
            ErrorCode::EnrollAborted,
            ErrorCode::EnrollPending,
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), code.spelling());
        }
    }

    #[test]
    fn ping_params_default_their_count() {
        let params: PingParams = serde_json::from_value(json!({"peer": "nas"})).unwrap();
        assert_eq!(params.count, PING_DEFAULT_COUNT);
    }
}
