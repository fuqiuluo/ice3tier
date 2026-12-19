//! 每次只选一个出口，切换时重建引擎。物理路径切换不重建 TUN 或流表。
//! 此处只承载公司内网和公网的三层转发，不接受从出口主动发起的连接。
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use i3t_model::internet::not_public;
use i3t_proto::NodeId;
use ipnet::Ipv4Net;
use tokio::sync::watch;

use super::{Index, PeerInfo};
use crate::ipv4::{Conversation, ICMP, Ipv4, TCP, UDP};

#[derive(Clone, Default)]
pub enum InternetMode {
    #[default]
    Off,
    /// 经 `gateway` 上网。只在 `ready` 开着时收发，两个方向都是：系统里的放行收回失败、收回到一半时，业务也不经网关出去。
    Client { gateway: NodeId, ready: Gate },
    /// 只在 `ready` 说能转发时转发，两个方向都是：暂停时请求不进内核，回包也不发回入口（包括等着建连的队列里的）。
    /// 两个方向都经 `charge` 扣出口的账期配额、记出口的流量，它说不行的包不转发。
    Gateway {
        ready: Readiness,
        charge: Arc<dyn Fn(Leg, usize) -> bool + Send + Sync>,
        connect: Arc<dyn Fn(NodeId, std::net::SocketAddr) -> bool + Send + Sync>,
    },
}

/// 网关转发的一个包是哪一程。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leg {
    /// 入口发来、要交给内核发往公司内网或公网的请求。
    Request,
    /// 经内核反向 NAT 之后发回入口的回包，包括途中的 ICMP 差错。
    Reply,
}

/// 客户端经一个网关透明上网的字节数：这次运行以来的累计，按整个 IP 包算（和网关扣配额的算法一样）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatewayTraffic {
    pub gateway: NodeId,
    /// 交给了连接层的、发给网关的请求。建连时排着队、后来没有发出去的不算。
    pub sent: u64,
    /// 写进了虚拟网卡的、网关发回来的回包。
    pub received: u64,
}

/// 同一次巡检确认的可用路径。某个网段的路由消失不影响其他网段，公网也不依赖内网。
#[derive(Debug, PartialEq, Eq)]
pub struct GatewayPaths {
    pub wan: bool,
    pub subnets: Vec<Ipv4Net>,
    pub(crate) interface: String,
    pub(crate) local: BTreeSet<Ipv4Addr>,
}

// 内核写入阻塞时要能被暂停唤醒，不能把已经校验过的老包无限期留到恢复后。
#[derive(Clone)]
struct Changes(watch::Sender<()>);

impl Default for Changes {
    fn default() -> Self {
        Self(watch::channel(()).0)
    }
}

/// 巡检写，引擎每个包读。虚拟网卡重装时同一个值留着用，新网卡在第一次对账之前不转发。
#[derive(Clone, Default)]
pub struct Readiness {
    paths: Arc<RwLock<Option<Arc<GatewayPaths>>>>,
    changes: Changes,
}

impl Readiness {
    /// 订阅本端放行条件的变化，供引擎和 DNS 取消仍在等待的操作。
    #[must_use]
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changes.0.subscribe()
    }

    /// 换成对账的结果，返回路径或地址是否变化。
    pub fn set(&self, paths: Option<Arc<GatewayPaths>>) -> bool {
        let mut current = self.paths.write().expect("readiness lock poisoned");
        let changed = *current != paths;
        *current = paths;
        if changed {
            self.changes.0.send_replace(());
        }
        changed
    }

    /// 公共转发条件已核实。公司 DNS 另行检查解析器，无需公网或公司网段可用。
    #[must_use]
    pub fn verified(&self) -> bool {
        self.paths.read().expect("readiness lock poisoned").is_some()
    }

    fn forwards(&self, index: &Index, remote: Ipv4Addr) -> bool {
        self.paths.read().expect("readiness lock poisoned").as_ref().is_some_and(|paths| {
            !paths.local.contains(&remote)
                && if remote.is_private() {
                    paths.subnets.iter().any(|net| net.contains(&remote))
                } else {
                    paths.wan && index.interface.as_ref().is_none_or(|dev| dev == &paths.interface)
                }
        })
    }
}

/// 客户端只在本机对应的保护规则核实后收发。关着时流表留着，开了之后原来的连接接着用。
#[derive(Clone, Default)]
pub struct Gate {
    open: Arc<AtomicBool>,
    changes: Changes,
    subnets_only: bool,
}

impl Gate {
    /// 订阅本端放行条件的变化，供引擎和 DNS 取消仍在等待的操作。
    #[must_use]
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changes.0.subscribe()
    }

    /// 仅公司内网时，误入 TUN 的公网包也不发给网关。切换模式时重建引擎和这个开关。
    #[must_use]
    pub fn new(subnets_only: bool) -> Self {
        Self { subnets_only, ..Self::default() }
    }

    /// 开或者关。返回是不是变了。
    pub fn set(&self, open: bool) -> bool {
        let changed = self.open.swap(open, Ordering::SeqCst) != open;
        if changed {
            self.changes.0.send_replace(());
        }
        changed
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }
}

/// 节点和引擎共享的透明流表。排空标志跟随节点，流表只在本次引擎运行期间有效。
#[derive(Clone, Default)]
pub struct InternetFlows {
    table: Arc<Mutex<Flows>>,
    /// 网关 → 本机作为客户端经它收发的字节。引擎重建时不清：上报的是这次运行以来的累计。
    via: Arc<Mutex<BTreeMap<NodeId, Arc<ClientTally>>>>,
}

/// 客户端经一个网关收发的字节。引擎启动时取一份句柄，之后每个包只做一次原子加法，不拿锁。
#[derive(Default)]
struct ClientTally {
    sent: AtomicU64,
    received: AtomicU64,
}

impl InternetFlows {
    fn lock(&self) -> std::sync::MutexGuard<'_, Flows> {
        self.table.lock().expect("internet mutex poisoned")
    }

    fn tally(&self, gateway: NodeId) -> Arc<ClientTally> {
        Arc::clone(self.via.lock().expect("internet traffic mutex poisoned").entry(gateway).or_default())
    }

    /// 进入排空后只继续已有的会话。拒绝新流和登记流在同一把锁下完成。
    pub fn set_draining(&self, draining: bool) {
        self.lock().draining = draining;
    }

    /// 自动更新等它归零。只算对方答复过、还没过期的流：没有发出去的包（建连失败、冷却期）、没人应答的请求都不算，
    /// 免得一直重试的应用让空闲更新永远等下去。即使没有后续报文，过期的也不算。
    #[must_use]
    pub fn active(&self) -> usize {
        let now = Instant::now();
        let mut flows = self.lock();
        flows.sweep(now);
        flows.entries.values().filter(|life| life.answered && life.deadline > now).count()
    }

    /// 本机作为客户端经各个网关收发的字节数，上报时算进本节点的流量和对网关的观测。
    /// 网关这一侧不记在这里：它的流量经 [`InternetMode::Gateway`] 的 `charge` 记在出口的计数里。
    #[must_use]
    pub fn client_traffic(&self) -> Vec<GatewayTraffic> {
        let via = self.via.lock().expect("internet traffic mutex poisoned");
        via.iter()
            .map(|(&gateway, tally)| GatewayTraffic {
                gateway,
                sent: tally.sent.load(Ordering::Relaxed),
                received: tally.received.load(Ordering::Relaxed),
            })
            .collect()
    }

    /// 表里有多少条记录，包括还没人应答的。
    #[cfg(test)]
    pub(super) fn recorded(&self) -> usize {
        self.lock().entries.len()
    }
}

pub(super) struct Internet {
    pub mode: InternetMode,
    pub flows: InternetFlows,
    /// 客户端模式下选的网关和记它的流量的那一份。
    client: Option<(NodeId, Arc<ClientTally>)>,
}

impl Drop for Internet {
    fn drop(&mut self) {
        let mut flows = self.flows.lock();
        flows.entries.clear();
        flows.version = None;
    }
}

#[derive(Default)]
struct Flows {
    version: Option<u64>,
    draining: bool,
    entries: HashMap<Flow, Lifetime>,
    swept: Option<Instant>,
}

const MAX_FLOWS: usize = 65_536;
const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;

struct Lifetime {
    deadline: Instant,
    closing: bool,
    /// 收到过对方的答复（ICMP 差错不算）。只有这样的流才让更新等它。
    answered: bool,
}

impl Lifetime {
    fn tcp(&mut self, flags: u8, now: Instant) {
        // FIN 后的 ACK 不能把记录延长回两小时。半关闭后仍有数据时滑动续期。
        self.closing = flags & FIN != 0 || (self.closing && flags & SYN == 0);
        let seconds = if self.closing {
            120
        } else if flags & SYN != 0 {
            60
        } else {
            7200
        };
        self.deadline = now + Duration::from_secs(seconds);
    }
}

impl Flows {
    fn sweep(&mut self, now: Instant) {
        if self.swept.is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5)) {
            self.entries.retain(|_, life| life.deadline > now);
            self.swept = Some(now);
        }
    }

    fn remember(&mut self, flow: Flow, flags: u8, now: Instant) -> bool {
        self.admit(flow, flags, now, || true)
    }

    fn admit(&mut self, flow: Flow, flags: u8, now: Instant, allow: impl FnOnce() -> bool) -> bool {
        self.sweep(now);
        if self.draining && (flags & SYN != 0 || self.entries.get(&flow).is_none_or(|life| life.deadline <= now)) {
            return false;
        }
        if flow.protocol == TCP && flags & RST != 0 {
            if !allow() {
                return false;
            }
            self.entries.remove(&flow);
            return true;
        }
        // 留出 DNS 等非 TCP 流量的容量。满时不能挤掉仍有回包的连接。
        let protocol = flow.protocol;
        let limit = if protocol == TCP { MAX_FLOWS - 1024 } else { MAX_FLOWS };
        if self.entries.len() >= limit && !self.entries.contains_key(&flow) {
            return false;
        }
        // 只有通过预算和配额检查的包才能创建或续期，排空丢弃的包也不计费。
        if !allow() {
            return false;
        }
        let life = self.entries.entry(flow).or_insert(Lifetime { deadline: now, closing: false, answered: false });
        if protocol == TCP {
            life.tcp(flags, now);
        } else {
            life.deadline = now + idle(protocol);
        }
        true
    }

    /// 网关转发的回包。内核的连接跟踪已经认过这条流，所以本表不认识的（网关重启之前建立的）也记下来，让更新等它结束。
    /// 回包不受排空限制：排空时网关不放进新的请求，内核里也就不会有新的流。
    fn replied(&mut self, flow: Flow, reply: Reply, now: Instant) {
        self.sweep(now);
        let limit = if flow.protocol == TCP { MAX_FLOWS - 1024 } else { MAX_FLOWS };
        match reply {
            Reply::Tcp(flags) if flags & RST != 0 => {
                self.entries.remove(&flow);
            }
            Reply::Error => {}
            _ if self.entries.len() >= limit && !self.entries.contains_key(&flow) => {}
            Reply::Tcp(flags) => {
                let life = self.entries.entry(flow).or_insert(Lifetime { deadline: now, closing: false, answered: true });
                life.tcp(flags, now);
                life.answered = true;
            }
            Reply::Other => {
                let life = self.entries.entry(flow).or_insert(Lifetime { deadline: now, closing: false, answered: true });
                life.deadline = now + idle(flow.protocol);
                life.answered = true;
            }
        }
    }

    fn accept(&mut self, flow: &Flow, reply: Reply, now: Instant) -> bool {
        let Some(life) = self.entries.get_mut(flow) else { return false };
        if life.deadline <= now {
            return false;
        }
        match reply {
            Reply::Tcp(flags) if flags & RST != 0 => {
                self.entries.remove(flow);
            }
            Reply::Tcp(flags) => {
                life.tcp(flags, now);
                life.answered = true;
            }
            // 只收不发的 UDP 流（推送、下行的媒体）靠回包续期，和 Linux 的连接跟踪一样。
            Reply::Other => {
                life.deadline = now + idle(flow.protocol);
                life.answered = true;
            }
            Reply::Error => {}
        }
        true
    }
}

/// 客户端收到的回包对它所属的那条流意味着什么。
#[derive(Clone, Copy)]
enum Reply {
    Tcp(u8),
    /// UDP 和 ICMP 回显的应答：续期。
    Other,
    /// ICMP 差错：只检查它引用的流还在，不续期也不关闭。
    Error,
}

/// 非 TCP 的流多久没有包就忘掉。
fn idle(protocol: u8) -> Duration {
    Duration::from_secs(if protocol == UDP { 180 } else { 30 })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Flow {
    peer: NodeId,
    local: Ipv4Addr,
    remote: Ipv4Addr,
    protocol: u8,
    local_port: u16,
    remote_port: u16,
}

impl Flow {
    // ICMP 差错里可能只引用了 8 字节 TCP 头，仍然足够取端口。
    fn of(ip: &Ipv4<'_>, reply: bool, peer: NodeId) -> Option<Self> {
        let bytes = ip.payload();
        if ip.is_fragment() || ip.header_len() != 20 || bytes.len() < 8 {
            return None;
        }
        let (local_port, remote_port) = match ip.protocol() {
            TCP | UDP => {
                let a = u16::from_be_bytes([bytes[0], bytes[1]]);
                let b = u16::from_be_bytes([bytes[2], bytes[3]]);
                if reply { (b, a) } else { (a, b) }
            }
            ICMP if bytes[0] == (if reply { 0 } else { 8 }) && bytes[1] == 0 => {
                (u16::from_be_bytes([bytes[4], bytes[5]]), u16::from_be_bytes([bytes[6], bytes[7]]))
            }
            _ => return None,
        };
        Some(Self {
            peer,
            local: if reply { ip.destination() } else { ip.source() },
            remote: if reply { ip.source() } else { ip.destination() },
            protocol: ip.protocol(),
            local_port,
            remote_port,
        })
    }
}

fn request(ip: &Ipv4<'_>, peer: NodeId) -> Option<Flow> {
    let flow = Flow::of(ip, false, peer)?;
    if matches!(ip.conversation(), Conversation::Other) {
        return None;
    }
    Some(flow)
}

/// 发给客户端 `own` 的回包和它所属的流。`router` 是网关的虚拟 IP：ICMP 差错可以来自途中的路由器，也可以来自网关
/// 自己（它转发时路径 MTU 不够、TTL 用完，Linux 用虚拟网卡上的这个地址发），覆盖网里别的地址不行。差错引用的
/// 原始报文要是这个客户端发往获准目标的包。
fn response(ip: &Ipv4<'_>, own: Ipv4Addr, router: Ipv4Addr, index: &Index, peer: NodeId) -> Option<Flow> {
    if ip.destination() != own || ip.is_fragment() || ip.header_len() != 20 {
        return None;
    }
    if ip.is_icmp_error() {
        if index.cidr.contains(&ip.source()) && ip.source() != router {
            return None;
        }
        let quote = ip.quoted()?;
        let flow = Flow::of(&quote, false, peer)?;
        return (quote.source() == own).then_some(flow);
    }
    if matches!(ip.conversation(), Conversation::TcpOpen | Conversation::Other) {
        return None;
    }
    Flow::of(ip, true, peer)
}

fn reply_kind(ip: &Ipv4<'_>) -> Reply {
    if ip.is_icmp_error() {
        Reply::Error
    } else if ip.protocol() == TCP {
        Reply::Tcp(ip.payload()[13])
    } else {
        Reply::Other
    }
}

/// 所有方向都按原请求的目的地址分类，包括回包、ICMP 差错引用的包和等待建连的包。
/// 内网范围只含控制器批准的 RFC 1918 网段，不能用全局模式绕过它或其他特殊地址限制。
fn destination(remote: Ipv4Addr, cidr: Ipv4Net, subnets: &[Ipv4Net], wan: bool) -> bool {
    if cidr.contains(&remote) {
        return false;
    }
    if remote.is_private() {
        return subnets.iter().any(|net| net.contains(&remote) && (net.prefix_len() >= 31 || net.broadcast() != remote));
    }
    wan && not_public(remote).is_none()
}

impl Internet {
    pub(super) fn new(mode: InternetMode, flows: InternetFlows) -> Self {
        let client = match &mode {
            InternetMode::Client { gateway, .. } => Some((*gateway, flows.tally(*gateway))),
            InternetMode::Off | InternetMode::Gateway { .. } => None,
        };
        Self { mode, flows, client }
    }

    /// 发往 `peer` 的一个 `len` 字节的透明上网的 IP 包交给了连接层。只记客户端发给它的网关的：
    /// 网关发回入口的回包在 [`InternetMode::Gateway`] 的 `charge` 里记在出口的计数上。
    pub(super) fn handed_over(&self, peer: NodeId, len: usize) {
        if let Some((gateway, tally)) = &self.client
            && *gateway == peer
        {
            // usize 不会比 u64 宽，这里不会截断。
            tally.sent.fetch_add(len as u64, Ordering::Relaxed);
        }
    }

    /// 透明上网的 IP 包一共 `len` 字节写进了虚拟网卡。客户端只收它的网关发来的（见 [`Self::authorized`]），
    /// 都记在这个网关上；网关收的是入口的请求，在 `charge` 里记过了。
    pub(super) fn delivered(&self, len: usize) {
        if let Some((_, tally)) = &self.client {
            tally.received.fetch_add(len as u64, Ordering::Relaxed);
        }
    }

    /// 只看授权，不把临时掉线或等待系统规则当作撤权。
    fn permitted(&self, index: &Index, flow: &Flow) -> bool {
        let Some(peer) = index.by_id.get(&flow.peer) else { return false };
        match &self.mode {
            InternetMode::Off => false,
            InternetMode::Client { gateway, ready } => {
                *gateway == peer.id
                    && peer.gateway
                    && index.own == flow.local
                    && destination(flow.remote, index.cidr, &index.gateway_subnets[gateway], !ready.subnets_only)
            }
            InternetMode::Gateway { .. } => {
                peer.client
                    && peer.ip == flow.local
                    && destination(flow.remote, index.cidr, &index.subnets, true)
                    && index.ports.as_ref().is_none_or(|ports| flow.protocol != ICMP && ports.contains(&flow.remote_port))
            }
        }
    }

    fn allows(&self, index: &Index, flow: &Flow) -> bool {
        self.permitted(index, flow)
            && match &self.mode {
                InternetMode::Off => false,
                InternetMode::Client { ready, .. } => ready.is_open(),
                InternetMode::Gateway { ready, .. } => ready.forwards(index, flow.remote),
            }
    }

    /// 收窄网段、端口和分组时只清理被撤权的流。短暂中断恢复后，已有授权的连接还能接着用。
    pub(super) fn updated(&self, index: &Index) {
        let mut flows = self.flows.lock();
        // watch 可合并多次更新。中间版本可能恰好撤过权，此时无法证明旧流仍获准。
        // 两个方向共享版本，后跟上来的方向不能再清一次已经按新版登记的流。
        if flows.version.is_some_and(|v| index.version > v.saturating_add(1)) {
            flows.entries.clear();
        } else {
            flows.entries.retain(|flow, _| self.permitted(index, flow));
        }
        flows.version = Some(index.version);
    }

    pub(super) fn changes(&self) -> Option<watch::Receiver<()>> {
        match &self.mode {
            InternetMode::Off => None,
            InternetMode::Client { ready, .. } => Some(ready.changes()),
            InternetMode::Gateway { ready, .. } => Some(ready.changes()),
        }
    }

    /// 这时能不能和 `peer` 经出口收发：它有这个授权，本端也就绪了。收、发和建连之后发出排队的包都先问这里。
    pub(super) fn authorized(&self, peer: PeerInfo) -> bool {
        if peer.no_vnet {
            return false;
        }
        match &self.mode {
            InternetMode::Off => false,
            InternetMode::Client { gateway, ready } => *gateway == peer.id && peer.gateway && ready.is_open(),
            InternetMode::Gateway { ready, .. } => peer.client && ready.verified(),
        }
    }

    /// 网关的内核自己发给客户端的 ICMP 差错（转发时路径 MTU 不够、TTL 用完）：源是网关的虚拟 IP，目标是客户端，光看地址
    /// 和组网里的包一样。按它引用的原始报文认：引用的是这个客户端发往覆盖网以外的包，就是经出口的流的差错，走出口这条路
    /// （[`Self::route`] 再核对授权和流）。不这样认的话它被当成组网的包发出去，客户端不收，路径 MTU 探测就断了。
    pub(super) fn own_error(&self, ip: &Ipv4<'_>, index: &Index) -> bool {
        matches!(self.mode, InternetMode::Gateway { .. })
            && ip.source() == index.own
            && index.cidr.contains(&ip.destination())
            && ip.is_icmp_error()
            && ip.quoted().is_some_and(|quote| quote.source() == ip.destination() && !index.cidr.contains(&quote.destination()))
    }

    /// 这个从 TUN 读到的包要发给谁，只是看看，什么也不记、不扣。引擎先用它查对端是不是在建连失败的冷却期里，
    /// 发不出去的包不能登记流，也不能计费。
    pub(super) fn target(&self, ip: &Ipv4<'_>, index: &Index) -> Option<NodeId> {
        match &self.mode {
            InternetMode::Off => None,
            InternetMode::Client { gateway, .. } => Some(*gateway),
            InternetMode::Gateway { .. } => index.by_ip.get(&ip.destination()).map(|peer| peer.id),
        }
    }

    /// 等着建连的包在连接建好之后还能不能发给 `peer`：授权和就绪会在这期间变。网关的回包还要重新核对它所属的流。
    pub(super) fn still_allowed(&self, packet: &[u8], peer: PeerInfo, index: &Index) -> bool {
        if !self.authorized(peer) {
            return false;
        }
        let Ok(ip) = Ipv4::parse(packet) else { return false };
        let flow = match &self.mode {
            InternetMode::Off => None,
            InternetMode::Gateway { .. } => response(&ip, peer.ip, index.own, index, peer.id),
            InternetMode::Client { .. } => request(&ip, peer.id),
        };
        flow.is_some_and(|flow| self.allows(index, &flow))
    }

    /// 从 TUN 读到本机发往公司内网或公网的请求，或经内核反向 NAT 后发往入口的回包。调用之前已经确认对端不在冷却期里。
    pub(super) fn route(&self, ip: &Ipv4<'_>, index: &Index) -> Option<NodeId> {
        let now = Instant::now();
        match &self.mode {
            InternetMode::Off => None,
            InternetMode::Client { gateway, .. } => {
                let peer = index.by_id.get(gateway)?;
                if !self.authorized(*peer) || ip.source() != index.own {
                    return None;
                }
                let flow = request(ip, peer.id).filter(|flow| self.allows(index, flow))?;
                let flags = if flow.protocol == TCP { ip.payload()[13] } else { 0 };
                self.flows.lock().remember(flow, flags, now).then_some(*gateway)
            }
            InternetMode::Gateway { charge, .. } => {
                // 暂停期间流表和内核的连接跟踪都留着，恢复后原来的连接接着用。
                let peer = index.by_ip.get(&ip.destination())?;
                if !self.authorized(*peer) {
                    return None;
                }
                let flow = response(ip, peer.ip, index.own, index, peer.id)?;
                // 回程由内核连接跟踪决定，授权以这一刻为准：收紧端口或撤权之后，已有的流的回包也不再转发、不再计费。
                if !self.allows(index, &flow) || !charge(Leg::Reply, ip.len()) {
                    return None;
                }
                // 同步寿命，尤其是只收不发的 UDP 和对端发来的 TCP RST。
                self.flows.lock().replied(flow, reply_kind(ip), now);
                Some(peer.id)
            }
        }
    }

    pub(super) fn admit(&self, ip: &Ipv4<'_>, peer: PeerInfo, index: &Index) -> bool {
        if !self.authorized(peer) || !ip.header_checksum_ok() {
            return false;
        }
        match &self.mode {
            InternetMode::Off => false,
            InternetMode::Gateway { charge, connect, .. } => {
                let Some(flow) = request(ip, peer.id) else { return false };
                if !self.allows(index, &flow) {
                    return false;
                }
                let flags = if flow.protocol == TCP { ip.payload()[13] } else { 0 };
                self.flows.lock().admit(flow, flags, Instant::now(), || {
                    if matches!(ip.conversation(), Conversation::TcpOpen) && !connect(peer.id, (flow.remote, flow.remote_port).into()) {
                        return false;
                    }
                    charge(Leg::Request, ip.len())
                })
            }
            InternetMode::Client { .. } => {
                let Some(flow) = response(ip, index.own, peer.ip, index, peer.id) else { return false };
                self.allows(index, &flow) && self.flows.lock().accept(&flow, reply_kind(ip), Instant::now())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(port: u16) -> Flow {
        Flow {
            peer: NodeId::new(2).expect("nonzero"),
            local: Ipv4Addr::new(10, 66, 0, 2),
            remote: Ipv4Addr::new(11, 0, 0, 1),
            protocol: TCP,
            local_port: port,
            remote_port: 443,
        }
    }

    #[test]
    fn idle_sampling_expires_flows_without_a_further_packet() {
        let table = InternetFlows::default();
        let now = Instant::now();
        let past = now - Duration::from_secs(181);
        let stream = Flow { protocol: UDP, ..key(42) };
        assert!(table.lock().remember(stream, 0, past));
        table.set_draining(true);
        assert_eq!(table.active(), 0);
        assert!(!table.lock().remember(stream, 0, now));
        table.set_draining(false);
        assert!(!table.lock().admit(stream, 0, now, || false));
        assert_eq!(table.active(), 0, "配额拒绝的会话不算活跃");
    }

    #[test]
    fn failed_and_closed_connections_do_not_exhaust_the_table() {
        let mut flows = Flows::default();
        let now = Instant::now();
        for port in 1..=64_512 {
            assert!(flows.remember(key(port), SYN, now));
        }
        assert!(!flows.remember(key(65_000), SYN, now));
        assert!(flows.remember(Flow { protocol: UDP, remote_port: 53, ..key(1) }, 0, now));
        assert!(flows.accept(&key(1), Reply::Tcp(RST), now));
        assert!(!flows.accept(&key(1), Reply::Tcp(0x10), now));
        assert!(flows.remember(key(2), RST, now));
        assert!(!flows.accept(&key(2), Reply::Tcp(0x10), now));
        assert!(flows.accept(&key(3), Reply::Tcp(FIN), now));
        assert!(flows.remember(key(3), 0x10, now));
        assert!(flows.remember(key(4), 0x10, now));
        assert!(flows.remember(key(5), FIN, now));
        assert!(flows.accept(&key(5), Reply::Tcp(0x10), now));
        let later = now + Duration::from_secs(121);
        assert!(flows.remember(key(65_000), SYN, later));
        assert!(flows.accept(&key(4), Reply::Tcp(0x10), later));
        assert_eq!(flows.entries.len(), 3);
    }

    /// 客户端只发过一次请求、之后一直在收的 UDP 流：回包续期，不会在 180 秒时被掐断。ICMP 差错不续期。
    #[test]
    fn replies_keep_a_receive_only_udp_flow_alive_but_icmp_errors_do_not() {
        let mut flows = Flows::default();
        let now = Instant::now();
        let stream = Flow { protocol: UDP, remote_port: 4444, ..key(40_000) };
        assert!(flows.remember(Flow { protocol: UDP, remote_port: 4444, ..key(40_000) }, 0, now));
        for second in 1..=200 {
            assert!(flows.accept(&stream, Reply::Other, now + Duration::from_secs(second)), "第 {second} 秒的回包被丢了");
        }
        let quiet = now + Duration::from_secs(200);
        for second in 1..180 {
            assert!(flows.accept(&stream, Reply::Error, quiet + Duration::from_secs(second)));
        }
        assert!(!flows.accept(&stream, Reply::Other, quiet + Duration::from_secs(180)));
    }
}
