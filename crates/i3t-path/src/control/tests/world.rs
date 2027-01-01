//! 虚拟时间里的一个小网络：真正的 [`Control`]，加上模拟的 relay、链路和 controller。
//!
//! 时间由测试推进，几分钟的过程不到一秒就能走完。节点发出的包在交给内核之前被记下来，按链路的延迟和丢包送到另一头，
//! 再由真正的收包分类交给控制任务。每推进一步都检查两类性质，以后不管加什么事件都照样检查：
//!
//! - [`World::check`]、[`World::inspect`]、[`World::arrive`]：不看内部状态是怎么存的，只看发了什么、收到什么、走哪条路。
//! - [`World::check_waits`]：各个状态机自己列出来在等的事（[`Wait`]）都按时结束。
//!
//! 证据过没过时也由这个世界自己判断，不问节点。链路什么时候断过、节点什么时候换了网、哪个探测没有等到应答，是世界让它发生的；
//! 节点什么时候可能知道，看把消息送到它手上的时刻。记下来的是这些事（[`Break`]）和每份测量什么时候开始，不是节点读到了什么。
//!
//! 事件和丢包由种子决定。随机数（nonce、令牌、错开的时间）仍是真随机，所以同一个种子两次运行会有几十毫秒的出入。

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;

use i3t_proto::Datagram;
use i3t_proto::addr::Reply;
use i3t_proto::backbone::{LinkQuality, Row};
use i3t_proto::probe::{RoundFrame, RoundStep};
use i3t_proto::session::{Accepted, Challenge, Echo, Frame, Nonce, Pong, RefusalReason, payload_echo};

use super::*;
use crate::identity::{Basis, Key, Uplink};
use crate::paths::{Verdict, classify};
use crate::table::Packets;
use crate::timing::Wait;

pub(super) const A: u32 = 1;
pub(super) const B: u32 = 2;
/// 有一条路一直完好时，业务最多中断多久。最坏的情况是另外三条路都已经转发不了、又轮流被选中一次。
const OUTAGE: Duration = Duration::from_secs(75);
/// relay 上的会话多久收不到保活就没了，和真的 relay 一样。
const SESSION_TTL: Duration = Duration::from_secs(30);
/// 直连完好了这么久，以前丢包和延迟的影响就都过去了。
const RECOVERED: Duration = Duration::from_secs(100);
/// 选定了要复核的路之后，两个探测最多隔多久：普通复核的间隔，加上让开别的探测的时间。
const CHECK_GAP: Duration = Duration::from_secs(4);
const SAMPLES: u64 = (1 << probe::ROUND_SAMPLES) - 1;
/// 地址查询服务器。它只告诉来问的人看到的是哪个地址。
const SERVER: u32 = 9;

/// 一个方向上的链路。
#[derive(Debug, Clone, Copy)]
pub(super) struct Link {
    pub(super) delay: Duration,
    /// 每一百个包丢几个。
    pub(super) loss: u32,
    pub(super) up: bool,
}

/// 小而快、结果只取决于种子的随机数。
#[derive(Debug)]
pub(super) struct Rng(u64);

impl Rng {
    pub(super) const fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub(super) const fn below(&mut self, bound: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 32) % bound as u64) as u32
    }

    /// `[from, to)` 秒。
    pub(super) fn secs(&mut self, from: u32, to: u32) -> Duration {
        Duration::from_secs(u64::from(from + self.below(to - from)))
    }
}

/// 节点发出的一个包：从哪个节点、发往哪个地址。
type Sent = (NodeId, SocketAddr, Vec<u8>);

/// 路上的一个包。
struct Flight {
    at: Instant,
    from: SocketAddr,
    to: SocketAddr,
    data: Vec<u8>,
    /// 它引出的应答说的是哪个上联网络：发它的节点当时在的那个。relay 的应答带着引出它的那个包的。
    uplink: Option<Uplink>,
}

/// 说明一条路中断过的一件事。世界让它发生、又让节点得知的时候记下来，不管节点怎么处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Break {
    /// 两个 relay 之间的骨干断着：有一头的行这样写，或者排在前面的那个说它到不了后一个。
    Segment(NodeId, NodeId),
    /// relay 说自己要下线。
    Leaving(NodeId),
    /// 对端没有挂在这个 relay 上：netmap 里没有，或者 relay 自己这样说。
    Detached(NodeId),
    /// 沿这条路发的普通探测没有应答。记下判定超时的时刻，在等待期间开始的测量也作废。
    Silent(RelayPath),
}

struct Wire {
    now: Instant,
    sent: Vec<Sent>,
    signals: Vec<(NodeId, NodeId, Signal)>,
    /// 这个节点的套接字拒发到这些地址的包。
    refused: HashSet<(NodeId, SocketAddr)>,
}

pub(super) struct Machine {
    pub(super) control: Control,
    key: Arc<NodeKey>,
    /// 别人看到的地址。
    public: SocketAddr,
    mode: RoutingMode,
    /// 每条路此刻的身份，从什么时候开始没有变过。
    known: HashMap<PathId, (Key, Instant)>,
    /// 现在的上联网络，和发现它的时刻。
    uplink: (Uplink, Instant),
    /// 最近一次得知每种中断是什么时候。
    breaks: HashMap<Break, Instant>,
    /// 每条中继路径最近收到报告的那一轮，是什么时候开始的。
    reported: HashMap<RelayPath, Instant>,
    /// 每条中继路径最近有应答的大包和小包，各是什么时候发的。
    answered: HashMap<RelayPath, [Option<Instant>; 2]>,
    /// 换网之前的地址，和换的时候节点以为自己在哪个网络里：它发现换网之后，就不能再拿这个地址当自己的。
    outdated: Vec<(SocketAddr, Uplink)>,
    /// 最近一次经 relay 发普通探测。
    probed: Option<Instant>,
    /// 每个探测（握手也算）是在哪个上联网络里发的。
    issued: HashMap<Nonce, Uplink>,
    /// 经每条中继路径最近发的一个普通探测。
    asked: HashMap<RelayPath, Asked>,
    /// 正在普通复核哪条路，从什么时候开始。
    checking: Option<(Basis, Instant)>,
    /// 最近一次收到对端的业务。
    pub(super) heard: Option<Instant>,
    /// 走过哪些路，每一条从什么时候开始、为什么。
    pub(super) history: Vec<(Instant, RouteKey, RouteCause)>,
    _queues: [mpsc::Receiver<Ctrl>; 3],
}

/// 沿一条中继路径发的一个普通探测。
#[derive(Clone, Copy)]
struct Asked {
    nonce: Nonce,
    at: Instant,
    size: probe::Size,
    /// 普通复核或本机采样的期限。一次超时就作废证据。
    evidence_deadline: Option<Instant>,
    /// 在用的路的验证期限。本机采样和验证可以共用一个包，各自计时。
    monitor_deadline: Option<Instant>,
    /// 在用的路连续几次没有应答。
    missed: u8,
}

impl Machine {
    /// 先结算上一批探测，再登记这一轮新发的，避免同一路径上的重试覆盖刚超时的探测。
    fn expire_probes(&mut self, now: Instant) {
        let uplink = self.control.uplink.current();
        if self.uplink.0 != uplink {
            self.uplink = (uplink, now);
            // 旧网络里的等待和连续超时都不算在新网络上。
            self.asked.retain(|_, asked| self.issued[&asked.nonce] == uplink);
        }
        for (&path, asked) in &mut self.asked {
            if asked.evidence_deadline.take_if(|until| now >= *until).is_some() {
                self.breaks.insert(Break::Silent(path), now);
            }
            if asked.monitor_deadline.take_if(|until| now >= *until).is_some() {
                asked.missed += 1;
                if asked.missed >= crate::timing::MAX_TIMEOUTS {
                    asked.missed = 0;
                    self.breaks.insert(Break::Silent(path), now);
                }
            }
        }
    }
}

struct Relay {
    key: Arc<NodeKey>,
    /// 节点自己的 relay 没有另外的地址。
    addr: Option<SocketAddr>,
    sessions: Arc<Mutex<Sessions>>,
    up: bool,
    state: RelayState,
}

/// 一个 relay 上的会话。
struct Sessions {
    open: HashMap<NodeId, Session>,
    /// 以前有过会话的节点。
    known: HashSet<NodeId>,
    opened: u64,
    forwards: bool,
    /// 跑在节点里的 relay 对那个节点说自己现在怎么样。
    state: RelayState,
}

#[derive(Clone, Copy)]
struct Session {
    /// 握手时的随机数。relay 说对端或者下一段不通时回显它。
    nonce: Nonce,
    addr: SocketAddr,
    generation: u64,
    reopened: Option<Instant>,
    expires: Instant,
}

impl Sessions {
    fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self { open: HashMap::new(), known: HashSet::new(), opened: 0, forwards: true, state: RelayState::Serving }))
    }

    fn open(&mut self, client: NodeId, nonce: Nonce, addr: SocketAddr, now: Instant) {
        self.opened += 1;
        let reopened = (!self.known.insert(client)).then_some(now);
        self.open.insert(client, Session { nonce, addr, generation: self.opened, reopened, expires: now + SESSION_TTL });
    }

    /// 从 `addr` 来的保活。返回会话还在不在。
    fn refresh(&mut self, client: NodeId, addr: SocketAddr, now: Instant) -> bool {
        let session = self.open.get_mut(&client).filter(|session| session.addr == addr);
        session.map(|session| session.expires = now + SESSION_TTL).is_some()
    }

    fn addr(&self, client: NodeId) -> Option<SocketAddr> {
        self.open.get(&client).map(|session| session.addr)
    }
}

/// 跑在节点里的 relay：会话由 [`World::relay`] 维护，这里只把节点自己的包交出去。
struct Hosted {
    me: NodeId,
    sessions: Arc<Mutex<Sessions>>,
    wire: Arc<Mutex<Wire>>,
}

impl crate::LocalRelay for Hosted {
    fn handle_udp(&self, _: SocketAddr, _: Option<i3t_underlay::Ecn>, _: &[u8], _: usize) {}

    fn has_session(&self, client: NodeId) -> bool {
        self.sessions.lock().unwrap().open.contains_key(&client)
    }

    fn session_reopened(&self, client: NodeId) -> Option<Duration> {
        let at = self.sessions.lock().unwrap().open.get(&client)?.reopened?;
        Some(self.wire.lock().unwrap().now.saturating_duration_since(at))
    }

    fn session_at(&self, client: NodeId, from: SocketAddr) -> bool {
        self.sessions.lock().unwrap().addr(client) == Some(from)
    }

    fn send_to_client(&self, client: NodeId, contents: &[u8], _: Option<usize>, _: Option<i3t_underlay::Ecn>) -> bool {
        let sessions = self.sessions.lock().unwrap();
        let Some(addr) = sessions.addr(client) else { return false };
        if sessions.forwards {
            self.wire.lock().unwrap().sent.push((self.me, addr, contents.to_vec()));
        }
        true
    }

    fn session_leg(&self, client: NodeId) -> Option<SessionLeg> {
        self.has_session(client).then_some(SessionLeg::Udp)
    }

    fn session_id(&self, client: NodeId) -> Option<crate::RelaySessionId> {
        let generation = self.sessions.lock().unwrap().open.get(&client)?.generation;
        Some(crate::RelaySessionId { leg: SessionLeg::Udp, generation })
    }

    fn handle_leg_frame(&self, _: u64, _: SocketAddr, _: &i3t_underlay::tcp_leg::FrameSender, _: &[u8]) {}

    fn leg_closed(&self, _: u64) {}

    fn status(&self) -> Option<crate::RelayStatus> {
        let sessions = self.sessions.lock().unwrap();
        Some(crate::RelayStatus { state: sessions.state, load_percent: 0, sessions_opened: sessions.opened })
    }

    fn publish_row(&self, _: &[i3t_proto::backbone::Link]) {}

    fn broadcast(&self, _: &[u8]) {}
}

/// 网络的形状。
#[derive(Debug, Clone, Copy)]
pub(super) struct Shape {
    pub(super) max_hops: u8,
    /// 节点 A 自己也是 relay。
    pub(super) hosted: bool,
    /// 两个节点在同一个局域网里，互相听得到信标。
    pub(super) lan: bool,
    /// 两个节点没有都够得着的 relay：A 只到得了 3，B 只到得了 4 和 5。经中继都要两跳。
    pub(super) split: bool,
}

impl Shape {
    /// 一个节点的地址。`host` 从 1 数起。
    fn home(self, host: u32) -> SocketAddr {
        if self.lan {
            SocketAddr::from(([192, 168, u8::try_from(host / 200).unwrap(), u8::try_from(host % 200 + 1).unwrap()], 20330))
        } else {
            address(host)
        }
    }

    /// 直连 30 ms，经 relay 3、4、5 分别约 40、60、80 ms。只能走两跳时约 80、100 ms，直连也慢一些，丢包时才值得绕。
    pub(super) fn usual(self, from: NodeId, to: NodeId) -> Link {
        let (near, far) = (from.get().min(to.get()), from.get().max(to.get()));
        let delay = MS
            * if far > 2 {
                10 + 5 * (far - 3)
            } else if self.split {
                35
            } else {
                15
            };
        let apart = self.split && matches!((near, far), (A, 4 | 5) | (B, 3));
        Link { delay, loss: 0, up: !apart }
    }
}

pub(super) struct World {
    pub(super) now: Instant,
    pub(super) start: Instant,
    pub(super) rng: Rng,
    seed: u64,
    pub(super) shape: Shape,
    pub(super) nodes: HashMap<NodeId, Machine>,
    relays: HashMap<NodeId, Relay>,
    /// 只列出和 [`Shape::usual`] 不同的。
    links: HashMap<(NodeId, NodeId), Link>,
    /// controller 眼下不下发的 relay。
    hidden: HashSet<NodeId>,
    /// 双方都支持成对复测。任何一方换成旧版本，controller 就告诉两边不支持了。
    paired: bool,
    /// 成对复测的帧一个都到不了：说是支持，但永远测不成。
    muted: bool,
    wire: Arc<Mutex<Wire>>,
    flights: VecDeque<Flight>,
    signals: VecDeque<(Instant, NodeId, NodeId, Signal)>,
    /// 从什么时候开始一直有业务。
    busy: Option<Instant>,
    /// 直连（0）和经各个 relay 的单跳从什么时候开始一直完好。
    good: HashMap<u32, Instant>,
    /// 最近一次有哪条链路的延迟不是平常的样子。
    odd: Instant,
    ticks: u32,
    /// 每一轮（令牌）的接收方确实收到的样本。
    delivered: HashMap<u64, [u64; 2]>,
    opened: HashMap<u64, Instant>,
    rounds: HashMap<u64, u64>,
    /// 每一轮（令牌）测的是哪条中继。
    paths: HashMap<u64, RelayPath>,
    /// 发过几次矩阵。
    rows: u64,
    /// 收到过几份报告。
    pub(super) reports: usize,
    /// 收到过几个应答，回答的是换网之前发的探测。
    pub(super) stale: usize,
    log: String,
    /// 绑定套接字和起 relay 的连接任务要用；时间由模拟推进，不靠它。
    runtime: Arc<tokio::runtime::Runtime>,
}

impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for (id, Machine { control, .. }) in &self.nodes {
                let peer = &control.peers[&Self::other(*id)];
                let sessions: Vec<_> =
                    control.relays.iter().filter(|(_, entry)| entry.link.leg().is_some()).map(|(id, _)| id.get()).collect();
                let seen: Vec<_> = peer.attachments.listed().iter().map(|attachment| attachment.relay.get()).collect();
                writeln!(self.log, "{id}：走 {}，挂靠 {:?}，有会话的 {sessions:?}，对端报的挂靠 {seen:?}", peer.route, control.attached)
                    .unwrap();
            }
            eprintln!("种子 {}，出错时是第 {:.2} 秒：\n{}", self.seed, self.elapsed(), self.log);
        }
    }
}

fn address(host: u32) -> SocketAddr {
    SocketAddr::from(([198, 51, u8::try_from(100 + host / 200).unwrap(), u8::try_from(host % 200).unwrap()], 20330))
}

/// 本机网卡上的地址变成 `addrs`。节点要到下一次例行采样时才会发现。
fn wear(control: &Control, addrs: impl IntoIterator<Item = SocketAddr>) {
    *control.shared.interfaces.lock().unwrap() = Some(addrs.into_iter().collect());
}

fn round_step(data: &[u8]) -> Option<(RoundStep, bool)> {
    match Datagram::parse(data) {
        Ok(Datagram::Probe(probe::Frame::Round(frame))) => Some((frame.step, false)),
        Ok(Datagram::Relayed { packet, .. } | Datagram::Routed { packet, .. }) => RoundFrame::parse(packet).map(|frame| (frame.step, true)),
        _ => None,
    }
}

/// 节点发出的一个要等应答的探测或者握手的随机数。
fn probe_nonce(data: &[u8]) -> Option<Nonce> {
    match Datagram::parse(data) {
        Ok(Datagram::Probe(probe::Frame::Ping(ping))) => Some(ping.nonce),
        Ok(Datagram::Relayed { packet, .. } | Datagram::Routed { packet, .. }) => probe::Ping::parse(packet).map(|ping| ping.nonce),
        Ok(Datagram::Session(Frame::Init(init))) => Some(init.nonce),
        Ok(Datagram::Session(Frame::Auth(auth))) => Some(auth.nonce),
        Ok(Datagram::Session(Frame::Ping(ping))) => Some(ping.nonce),
        _ => match round_step(data)?.0 {
            RoundStep::Open { round } => Some(round.to_be_bytes()),
            RoundStep::Sample { token, .. } | RoundStep::Query { token } => Some(token.to_be_bytes()),
            _ => None,
        },
    }
}

/// 发给节点的一个应答回答的是哪个随机数。成对复测的结果回答的是它的整整一轮。
fn answer_nonce(data: &[u8]) -> Option<Nonce> {
    match Datagram::parse(data) {
        Ok(Datagram::Probe(probe::Frame::Pong(pong))) => Some(pong.nonce),
        Ok(Datagram::Relayed { packet, .. } | Datagram::Routed { packet, .. }) => probe::Pong::parse(packet).map(|pong| pong.nonce),
        Ok(Datagram::Session(Frame::Challenge(challenge))) => Some(challenge.nonce),
        Ok(Datagram::Session(Frame::Ok(ok))) => Some(ok.nonce),
        Ok(Datagram::Session(Frame::Pong(pong))) => Some(pong.nonce),
        _ => match round_step(data)?.0 {
            RoundStep::Accept { round, .. } => Some(round.to_be_bytes()),
            RoundStep::Report { token, .. } => Some(token.to_be_bytes()),
            _ => None,
        },
    }
}

/// 一个节点此刻读得到的全部测量：直连、到各个 relay 的一段、本机会话，以及各条路按现在的身份找得到的往返和丢包。
fn readings(control: &Control, now: Instant) -> String {
    let (&to, peer) = control.peers.iter().next().unwrap();
    let view = control.view(&[], now);
    let direct = &peer.direct;
    let mut text = format!("直连 {:?} {:?} {:?}", direct.active(), direct.last_answer(), direct.quality(now));
    let mut relays: Vec<_> = control.relays.iter().collect();
    relays.sort_by_key(|(id, _)| **id);
    for (id, entry) in relays {
        let link = &entry.link;
        let measured = (link.last_answer(), link.quality(now), link.rtt(), link.estimate(now), link.observed(now), link.seen_as(now));
        write!(text, "\n中继 {id} {:?} {:?} {measured:?}", link.leg(), link.udp_conn()).unwrap();
    }
    write!(text, "\n本机会话 {:?}", view.local_leg(to, peer)).unwrap();
    let mut paths: Vec<PathId> = peer.paths.candidates.iter().map(|candidate| candidate.path).collect();
    paths.sort_by_key(|path| format!("{path:?}"));
    for path in paths {
        let Some(basis) = view.basis(to, peer, path) else { continue };
        let round_trip = peer.ledger.confirmed(basis, now, f64::INFINITY, direct.link());
        write!(text, "\n{path:?} {round_trip:?} {:?}", peer.ledger.latest_loss(basis, now)).unwrap();
    }
    text
}

impl World {
    pub(super) fn new(seed: u64, shape: Shape) -> Self {
        let start = Instant::now();
        let keys = [A, B].map(node).map(|id| (id, Arc::new(NodeKey::generate().unwrap())));
        let relays = (3..=5).chain(shape.hosted.then_some(A)).map(|raw| {
            let key = if raw == A { Arc::clone(&keys[0].1) } else { Arc::new(NodeKey::generate().unwrap()) };
            let addr = (raw != A).then(|| address(raw));
            (node(raw), Relay { key, addr, sessions: Sessions::new(), up: true, state: RelayState::Serving })
        });
        let runtime = Arc::new(tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap());
        let _context = runtime.enter();
        let wire = Wire { now: start, sent: Vec::new(), signals: Vec::new(), refused: HashSet::new() };
        let mut world = Self {
            now: start,
            start,
            rng: Rng::new(seed),
            seed,
            shape,
            nodes: HashMap::new(),
            relays: relays.collect(),
            links: HashMap::new(),
            hidden: HashSet::new(),
            paired: true,
            muted: false,
            wire: Arc::new(Mutex::new(wire)),
            flights: VecDeque::new(),
            signals: VecDeque::new(),
            busy: Some(start),
            good: HashMap::new(),
            odd: start,
            ticks: 0,
            delivered: HashMap::new(),
            opened: HashMap::new(),
            rounds: HashMap::new(),
            paths: HashMap::new(),
            rows: 0,
            reports: 0,
            stale: 0,
            log: String::new(),
            runtime: Arc::clone(&runtime),
        };
        for (id, key) in &keys {
            let machine = world.boot(*id, key, &keys, shape.home(id.get()), RoutingMode::DirectFirst);
            world.nodes.insert(*id, machine);
        }
        world
    }

    fn boot(&self, id: NodeId, key: &Arc<NodeKey>, keys: &[(NodeId, Arc<NodeKey>)], public: SocketAddr, mode: RoutingMode) -> Machine {
        let peers: Vec<_> = keys.iter().filter(|(peer, _)| *peer != id).collect();
        let map = serde_json::from_value(serde_json::json!({
            "version": 1,
            "network": { "name": "test", "domain": "test.i3t", "cidr": "10.66.0.0/16", "max_relay_hops": self.shape.max_hops },
            "me": { "id": id, "name": "me", "virtual_ip": format!("10.66.0.{id}"), "routing": mode },
            "peers": peers.iter().map(|(peer, key)| serde_json::json!({
                "id": peer, "key": key.public(), "name": format!("n{peer}"), "virtual_ip": format!("10.66.0.{peer}"),
                "inbound": true, "outbound": true, "quality_probes": self.paired,
            })).collect::<Vec<_>>(),
        }));
        let port = Arc::new(i3t_underlay::UdpPort::bind(addr("127.0.0.1:0")).unwrap());
        // 连接包要等运行时说端口可写才发，以后再没有人驱动它。
        self.runtime.block_on(port.writable()).unwrap();
        let (shared, queues) = Shared::for_tests(id, Arc::clone(&port), 16);
        let wire = Arc::clone(&self.wire);
        port.divert(Arc::new(move |to, data: &[u8]| {
            let mut wire = wire.lock().unwrap();
            let refused = wire.refused.contains(&(id, to));
            if !refused {
                wire.sent.push((id, to, data.to_vec()));
            }
            !refused
        }));
        let wire = Arc::clone(&self.wire);
        *shared.signal_hook.write().unwrap() =
            Some(Arc::new(move |to, signal| wire.lock().unwrap().signals.push((id, to, signal.clone()))));
        shared.clock.simulate(self.now);
        if let Some(relay) = self.relays.get(&id) {
            let hosted = Hosted { me: id, sessions: Arc::clone(&relay.sessions), wire: Arc::clone(&self.wire) };
            shared.local_relay.set(Arc::new(hosted)).ok().unwrap();
        }
        let servers = (!self.shape.lan).then(|| address(SERVER)).into_iter().collect();
        let control = Control::new(shared, Arc::clone(key), Arc::new(map.unwrap()), servers, self.now);
        if self.shape.lan {
            wear(&control, [public]);
        }
        Machine {
            control,
            key: Arc::clone(key),
            public,
            mode,
            known: HashMap::new(),
            uplink: (Uplink::default(), self.now),
            breaks: HashMap::new(),
            reported: HashMap::new(),
            answered: HashMap::new(),
            outdated: Vec::new(),
            probed: None,
            issued: HashMap::new(),
            asked: HashMap::new(),
            checking: None,
            heard: None,
            history: Vec::new(),
            _queues: queues,
        }
    }

    pub(super) fn elapsed(&self) -> f64 {
        (self.now - self.start).as_secs_f64()
    }

    /// 最近一次换路到现在多久了。
    pub(super) fn settled(&self) -> Duration {
        let last = self.nodes.values().filter_map(|machine| machine.history.last()).map(|(at, ..)| *at).max();
        self.now - last.unwrap_or(self.start)
    }

    /// 两个节点一共枚举过几次候选。
    pub(super) fn builds(&self) -> u64 {
        self.nodes.values().flat_map(|machine| machine.control.peers.values()).map(|peer| peer.paths.generation()).sum()
    }

    pub(super) fn note(&mut self, text: impl std::fmt::Display) {
        let at = self.elapsed();
        writeln!(self.log, "{at:8.2} {text}").unwrap();
    }

    fn other(id: NodeId) -> NodeId {
        node(A + B - id.get())
    }

    pub(super) fn relays() -> [NodeId; 3] {
        [3, 4, 5].map(node)
    }

    /// 一个主机此刻的地址。
    fn addr(&self, host: NodeId) -> SocketAddr {
        if host == node(SERVER) {
            return address(SERVER);
        }
        self.nodes.get(&host).map_or_else(|| self.relays[&host].addr.unwrap(), |machine| machine.public)
    }

    fn at(&self, from: NodeId, to: NodeId) -> Link {
        self.links.get(&(from, to)).copied().unwrap_or_else(|| self.shape.usual(from, to))
    }

    // ---- 可以发生的事 ----

    /// 改一个方向上的链路。
    pub(super) fn link(&mut self, from: NodeId, to: NodeId, change: impl FnOnce(&mut Link)) {
        let mut link = self.at(from, to);
        change(&mut link);
        self.note(format_args!("{from}→{to} {link:?}"));
        self.links.insert((from, to), link);
    }

    pub(super) fn restart_relay(&mut self, relay: NodeId) {
        self.note(format_args!("中继 {relay} 重启"));
        self.relays[&relay].sessions.lock().unwrap().open.clear();
        self.good.remove(&relay.get());
    }

    /// 会话照样应答，但不再替人转发。
    pub(super) fn forwarding(&mut self, relay: NodeId, on: bool) {
        self.note(format_args!("中继 {relay} 转发={on}"));
        self.relays[&relay].sessions.lock().unwrap().forwards = on;
    }

    /// 开始过几轮成对复测。
    pub(super) fn opened(&self) -> usize {
        self.opened.len()
    }

    /// 各轮成对复测里，经中继的样本最多到了几个。
    pub(super) fn sampled(&self) -> u32 {
        self.delivered.values().map(|[_, relayed]| relayed.count_ones()).max().unwrap_or(0)
    }

    pub(super) fn up(&self, from: NodeId, to: NodeId) -> bool {
        self.at(from, to).up
    }

    /// 随便挑两个 relay。
    pub(super) fn segment(&mut self) -> [NodeId; 2] {
        let [a, b, c] = Self::relays();
        [[a, b], [a, c], [b, c]][self.rng.below(3) as usize]
    }

    /// 两个 relay 之间的骨干断开或者恢复。恢复的那一刻它们马上发新的行；断开要等到下一次发行，`told` 是正好赶上了。
    pub(super) fn backbone(&mut self, [a, b]: [NodeId; 2], up: bool, told: bool) {
        for (from, to) in [(a, b), (b, a)] {
            self.link(from, to, |link| link.up = up);
        }
        if up || told {
            self.publish_rows();
        }
    }

    pub(super) fn power(&mut self, relay: NodeId, on: bool) {
        self.note(format_args!("中继 {relay} 在线={on}"));
        self.relays.get_mut(&relay).unwrap().up = on;
    }

    /// 中继通知自己过载、要下线，或者恢复正常。
    pub(super) fn announce(&mut self, relay: NodeId, state: RelayState) {
        self.note(format_args!("中继 {relay} 通知 {state:?}"));
        let host = self.relays.get_mut(&relay).unwrap();
        host.state = state;
        host.sessions.lock().unwrap().state = state;
        if let Some(machine) = self.nodes.get_mut(&relay)
            && state == RelayState::Draining
        {
            machine.breaks.insert(Break::Leaving(relay), self.now);
        }
        self.publish_rows();
    }

    /// 停止或者恢复业务。
    pub(super) fn traffic(&mut self, on: bool) {
        self.note(format_args!("业务={on}"));
        self.busy = on.then_some(self.now);
    }

    /// 本机发不出到这个主机的包。
    pub(super) fn refuse(&mut self, id: NodeId, to: NodeId, on: bool) {
        self.note(format_args!("{id} 拒发到 {to}={on}"));
        let to = self.addr(to);
        let mut wire = self.wire.lock().unwrap();
        if on {
            wire.refused.insert((id, to))
        } else {
            wire.refused.remove(&(id, to))
        };
    }

    /// 换了上联网络：旧地址上再也收不到包。
    pub(super) fn move_uplink(&mut self, id: NodeId) {
        let public = loop {
            let public = self.shape.home(10 + self.rng.below(5000));
            let used = |machine: &Machine| machine.public == public || machine.outdated.iter().any(|(old, _)| *old == public);
            if !self.nodes.values().any(used) {
                break public;
            }
        };
        self.note(format_args!("{id} 换网，地址变成 {public}"));
        let machine = self.nodes.get_mut(&id).unwrap();
        machine.outdated.push((std::mem::replace(&mut machine.public, public), machine.control.uplink.current()));
        if self.shape.lan {
            wear(&machine.control, [public]);
        }
        self.good.clear();
    }

    /// 本机多了一块网卡：上联网络算是换了，但原来的地址照常收得到包，路上的应答都会到。
    pub(super) fn add_interface(&mut self, id: NodeId) {
        self.note(format_args!("{id} 多了一块网卡"));
        let machine = self.nodes.get_mut(&id).unwrap();
        let extra = SocketAddr::from(([172, 16, 0, u8::try_from(self.rng.below(250)).unwrap()], 20330));
        let own = if self.shape.lan { machine.public } else { machine.control.shared.port.local_addr() };
        wear(&machine.control, [own, extra]);
        // 例行采样和保活是同一个节拍，等它的话，换网那一刻路上总是空的。
        machine.control.local_dirty = true;
        self.good.clear();
    }

    /// 双方还支不支持成对复测。
    pub(super) fn pairing(&mut self, on: bool) {
        self.note(format_args!("成对复测={on}"));
        self.paired = on;
    }

    /// 成对复测的帧到不到得了。
    pub(super) fn mute(&mut self, on: bool) {
        self.note(format_args!("丢掉成对复测的帧={on}"));
        self.muted = on;
    }

    pub(super) fn restart(&mut self, id: NodeId) {
        self.note(format_args!("{id} 重启"));
        let keys: Vec<_> = self.nodes.iter().map(|(&id, machine)| (id, Arc::clone(&machine.key))).collect();
        let runtime = Arc::clone(&self.runtime);
        let _context = runtime.enter();
        let old = &self.nodes[&id];
        if let Some(relay) = self.relays.get(&id) {
            *relay.sessions.lock().unwrap() = Arc::into_inner(Sessions::new()).unwrap().into_inner().unwrap();
        }
        let machine = self.boot(id, &old.key, &keys, old.public, old.mode);
        self.nodes.insert(id, machine);
        self.good.clear();
    }

    pub(super) fn set_mode(&mut self, id: NodeId, mode: RoutingMode) {
        self.note(format_args!("{id} 选路模式 {mode:?}"));
        self.nodes.get_mut(&id).unwrap().mode = mode;
    }

    /// controller 不再下发、或者重新下发一个 relay。
    pub(super) fn hide(&mut self, relay: NodeId, hidden: bool) {
        self.note(format_args!("中继 {relay} 从 netmap 里拿掉={hidden}"));
        if hidden {
            self.hidden.insert(relay)
        } else {
            self.hidden.remove(&relay)
        };
    }

    /// 一切恢复正常。
    pub(super) fn heal(&mut self) {
        self.note("全部恢复");
        self.links.clear();
        self.hidden.clear();
        self.wire.lock().unwrap().refused.clear();
        for relay in self.relays.values_mut() {
            (relay.up, relay.state) = (true, RelayState::Serving);
            let mut sessions = relay.sessions.lock().unwrap();
            (sessions.forwards, sessions.state) = (true, RelayState::Serving);
        }
        for machine in self.nodes.values_mut() {
            machine.mode = RoutingMode::DirectFirst;
        }
        self.busy.get_or_insert(self.now);
    }

    // ---- 推进 ----

    pub(super) fn run(&mut self, time: Duration) {
        let until = self.now + time;
        while self.now < until {
            self.tick();
        }
    }

    pub(super) fn tick(&mut self) {
        let runtime = Arc::clone(&self.runtime);
        let _context = runtime.enter();
        let next = self.now + TICK;
        while self.flights.front().is_some_and(|flight| flight.at <= next) {
            let flight = self.flights.pop_front().unwrap();
            self.advance(flight.at);
            self.arrive(flight);
        }
        self.advance(next);
        while self.signals.front().is_some_and(|signal| signal.0 <= next) {
            let (_, from, to, signal) = self.signals.pop_front().unwrap();
            let control = &mut self.nodes.get_mut(&to).unwrap().control;
            control.shared.clock.simulate(next);
            control.handle(Ctrl::Signal { from, signal }, next);
            self.pump();
        }
        self.ticks += 1;
        if self.ticks.is_multiple_of(10) {
            for relay in self.relays.values() {
                relay.sessions.lock().unwrap().open.retain(|_, session| session.expires > next);
            }
            self.publish();
        }
        if self.ticks.is_multiple_of(100) {
            self.publish_rows();
            self.beacon();
        }
        if self.ticks.is_multiple_of(20) {
            self.join_backbone();
        }
        for id in [A, B].map(node) {
            let peer = Self::other(id);
            let machine = self.nodes.get_mut(&id).unwrap();
            let shared = Arc::clone(&machine.control.shared);
            shared.clock.simulate(next);
            if self.busy.is_some() && self.ticks.is_multiple_of(4) {
                // 发不出去和丢了一样，由连接层重传。
                let _full =
                    machine.control.peers[&peer].slot.send(&shared, &Packets { contents: &[0x40; 64], segment_size: None, ecn: None });
            }
            machine.control.poll(next);
            machine.expire_probes(next);
            self.check_waits(id);
            self.pump();
            self.check(id);
        }
        self.check_traffic();
    }

    fn advance(&mut self, now: Instant) {
        self.now = now;
        self.wire.lock().unwrap().now = now;
    }

    /// 把刚发出的包按链路的情况送上路。
    fn pump(&mut self) {
        let (sent, signals) = {
            let mut wire = self.wire.lock().unwrap();
            (std::mem::take(&mut wire.sent), std::mem::take(&mut wire.signals))
        };
        for (from, to, signal) in signals {
            self.signals.push_back((self.now + 100 * MS, from, to, signal));
        }
        for (from, to, data) in sent {
            self.inspect(from, to, &data);
            let machine = &self.nodes[&from];
            let (address, uplink) = (machine.public, machine.control.uplink.current());
            self.send(from, address, to, data, Some(uplink));
        }
    }

    fn send(&mut self, from: NodeId, source: SocketAddr, to: SocketAddr, data: Vec<u8>, uplink: Option<Uplink>) {
        let hosts = self.nodes.keys().chain(self.relays.keys()).copied().chain([node(SERVER)]);
        let Some(host) = hosts.into_iter().find(|&host| self.addr(host) == to) else { return };
        let link = self.at(from, host);
        if !link.up || self.rng.below(100) < link.loss || (self.muted && round_step(&data).is_some()) {
            return;
        }
        let at = self.now + link.delay;
        let position = self.flights.partition_point(|flight| flight.at <= at);
        self.flights.insert(position, Flight { at, from: source, to, data, uplink });
    }

    fn arrive(&mut self, Flight { at: _, from, to, data, uplink }: Flight) {
        let data = &data[..];
        if let Some(relay) = self.relays.iter().find(|(_, relay)| relay.addr == Some(to)).map(|(&id, _)| id) {
            return self.relay(relay, from, data, uplink);
        }
        if to == address(SERVER) {
            if let Ok(Datagram::AddrQuery(query)) = Datagram::parse(data) {
                self.send(node(SERVER), to, from, Reply { nonce: query.nonce, observed: from }.to_bytes(), uplink);
            }
            return;
        }
        // 在路上的时候换了网：没有人收。
        let Some((&id, machine)) = self.nodes.iter_mut().find(|(_, machine)| machine.public == to) else { return };
        let shared = Arc::clone(&machine.control.shared);
        shared.clock.simulate(self.now);
        let frame = match classify(&shared, &shared.table(), from, data) {
            Verdict::Control(frame) => frame,
            Verdict::Packet { .. } => {
                machine.heard = Some(self.now);
                return;
            }
            Verdict::Relay if self.relays.contains_key(&id) => return self.relay(id, from, data, uplink),
            Verdict::Relay | Verdict::Drop => return,
        };
        match round_step(data) {
            Some((RoundStep::Sample { token, seq, relayed }, _)) => {
                self.delivered.entry(token).or_default()[usize::from(relayed)] |= 1 << seq;
            }
            Some((RoundStep::Report { token, .. }, _)) => {
                let opened = self.rounds.get(&token).and_then(|round| self.opened.get(round));
                if let (Some(&path), Some(&opened)) = (self.paths.get(&token), opened) {
                    machine.reported.insert(path, opened);
                }
                self.reports += 1;
            }
            _ => {}
        }
        self.tell(id, from, data);
        let machine = self.nodes.get_mut(&id).unwrap();
        // 换网之前发的探测，应答现在才到：说的是以前的网络。此刻读得到的测量不能变，会话也不能因此没了。
        let here = machine.control.uplink.current();
        let answer = answer_nonce(data);
        let disowned =
            matches!(Datagram::parse(data), Ok(Datagram::Session(Frame::Error(Refused { reason: RefusalReason::NoSession, .. }))));
        let stale = answer.is_some_and(|nonce| machine.issued.get(&nonce).is_some_and(|uplink| *uplink != here))
            || (disowned && uplink.is_some_and(|uplink| uplink != here));
        self.stale += usize::from(stale);
        let before = stale.then(|| readings(&machine.control, self.now));
        machine.control.handle(Ctrl::Frame { from, frame }, self.now);
        if let Some(before) = before {
            assert_eq!(before, readings(&machine.control, self.now), "{id} 把换网之前发的探测的应答当成了现在的情况");
        }
        if let Some((path, asked)) = machine.asked.iter_mut().find(|(_, asked)| Some(asked.nonce) == answer) {
            if asked.monitor_deadline.take().is_some() {
                asked.missed = 0;
            }
            if asked.evidence_deadline.take_if(|until| self.now < *until).is_some() {
                machine.answered.entry(*path).or_default()[usize::from(asked.size == probe::Size::Large)] = Some(asked.at);
            }
        }
        self.pump();
    }

    /// 节点 `id` 刚收到的这个包有没有告诉它哪里断了。只有它会当真的才算：和说话的 relay 有会话，回显对得上。
    fn tell(&mut self, id: NodeId, from: SocketAddr, data: &[u8]) {
        let Some((&relay, host)) = self.relays.iter().find(|(_, relay)| relay.addr == Some(from)) else { return };
        let machine = self.nodes.get_mut(&id).unwrap();
        if machine.control.relays.get(&relay).is_none_or(|entry| entry.link.leg().is_none()) {
            return;
        }
        let told: Vec<Break> = match Datagram::parse(data) {
            Ok(Datagram::Row(frame)) => {
                let Some((row, _)) = Row::parse(frame) else { return };
                if row.origin == id || machine.control.netmap.relay(row.origin).is_none() {
                    return;
                }
                let down = row.links.iter().filter(|link| link.quality.is_none()).map(|link| Break::Segment(row.origin, link.relay));
                down.chain((row.state == RelayState::Draining).then_some(Break::Leaving(row.origin))).collect()
            }
            Ok(Datagram::Session(Frame::Error(Refused { reason, node })))
                if Refused::echo(data) == host.sessions.lock().unwrap().open.get(&id).map(|session| session.nonce) =>
            {
                match reason {
                    RefusalReason::PeerUnattached => vec![Break::Detached(relay)],
                    RefusalReason::RouteUnavailable => vec![Break::Segment(relay, node)],
                    RefusalReason::NoSession => vec![],
                }
            }
            _ => return,
        };
        machine.breaks.extend(told.into_iter().map(|told| (told, self.now)));
    }

    /// 一个 relay 收到了 `from` 发来的 `data`。
    fn relay(&mut self, id: NodeId, from: SocketAddr, data: &[u8], uplink: Option<Uplink>) {
        let relay = &self.relays[&id];
        if !relay.up {
            return;
        }
        let refuse = |reason, node, echo: &Echo| (from, Refused { reason, node }.to_bytes_echoing(echo).to_vec());
        let mut sessions = relay.sessions.lock().unwrap();
        // 说对端或者下一段不通时回显会话握手的随机数，只有排第一的 relay 说得出来。
        let complain = |sessions: &Sessions, src: NodeId, reason, node| {
            let session = sessions.open.get(&src).filter(|session| session.addr == from)?;
            Some(refuse(reason, node, &session.nonce))
        };
        let deliver = |sessions: &Sessions, src: NodeId, dst: NodeId| match sessions.addr(dst) {
            _ if !sessions.forwards => None,
            None => complain(sessions, src, RefusalReason::PeerUnattached, dst),
            Some(to) => Some((to, data.to_vec())),
        };
        let reply = match Datagram::parse(data) {
            Ok(Datagram::Session(Frame::Init(init))) => Some((from, Challenge { nonce: init.nonce, cookie: [3; 16] }.to_bytes().to_vec())),
            Ok(Datagram::Session(Frame::Auth(auth))) => {
                sessions.open(auth.node, auth.nonce, from, self.now);
                let message = Accepted::signed_message(id, auth.node, &auth.nonce, 30, from);
                let signature = *relay.key.sign(Accepted::PURPOSE, &message).as_bytes();
                Some((from, Accepted { nonce: auth.nonce, valid_for: 30, observed: from, signature }.to_bytes()))
            }
            Ok(Datagram::Session(Frame::Ping(ping))) if sessions.refresh(ping.node, from, self.now) => {
                Some((from, Pong { nonce: ping.nonce, size: ping.size, observed: from }.to_bytes()))
            }
            Ok(Datagram::Session(Frame::Ping(ping))) => Some(refuse(RefusalReason::NoSession, ping.node, &ping.nonce)),
            Ok(Datagram::Relayed { header, packet }) if sessions.addr(header.src) != Some(from) => {
                Some(refuse(RefusalReason::NoSession, header.src, &payload_echo(packet)))
            }
            Ok(Datagram::Relayed { header, .. }) => deliver(&sessions, header.src, header.dst),
            Ok(Datagram::Routed { header, packet }) => match header.relays.around(id).map(|around| (around.previous, around.next)) {
                None => None,
                Some((None, _)) if sessions.addr(header.src) != Some(from) => {
                    Some(refuse(RefusalReason::NoSession, header.src, &payload_echo(packet)))
                }
                Some((_, None)) => deliver(&sessions, header.src, header.dst),
                Some((_, Some(next))) if self.at(id, next).up && self.relays.get(&next).is_some_and(|relay| relay.up) => {
                    sessions.forwards.then(|| (self.addr(next), data.to_vec()))
                }
                Some((_, Some(next))) => complain(&sessions, header.src, RefusalReason::RouteUnavailable, next),
            },
            _ => None,
        };
        drop(sessions);
        if let Some((to, data)) = reply {
            self.send(id, self.addr(id), to, data, uplink);
        }
    }

    /// 局域网里的信标。
    fn beacon(&mut self) {
        if !self.shape.lan {
            return;
        }
        for id in [A, B].map(node) {
            if !self.at(Self::other(id), id).up {
                continue;
            }
            let other = &self.nodes[&Self::other(id)];
            let sighting = Sighting { key: other.key.public(), addr: other.public };
            let control = &mut self.nodes.get_mut(&id).unwrap().control;
            control.shared.clock.simulate(self.now);
            control.handle(Ctrl::Lan(sighting), self.now);
        }
    }

    /// 别的 relay 也在节点自己的 relay 上建会话：骨干要两个方向都有会话才算通。
    fn join_backbone(&self) {
        let host = node(A);
        let Some(hosted) = self.relays.get(&host) else { return };
        let mut sessions = hosted.sessions.lock().unwrap();
        for (&id, relay) in self.relays.iter().filter(|(id, relay)| relay.up && self.at(**id, host).up && self.at(host, **id).up) {
            if let Some(addr) = relay.addr
                && !sessions.refresh(id, addr, self.now)
            {
                sessions.open(id, [0; 8], addr, self.now);
            }
        }
    }

    /// 各个 relay 把自己测到的骨干和别的 relay 的行发给所有会话。
    fn publish_rows(&mut self) {
        let relays: Vec<NodeId> = self.relays.iter().filter(|(_, relay)| relay.up && relay.addr.is_some()).map(|(&id, _)| id).collect();
        self.rows += 1;
        let reach = |from: NodeId, to: NodeId| self.at(from, to).up && self.at(to, from).up;
        let seq = self.rows;
        let rows: Vec<(NodeId, Vec<u8>)> = relays
            .iter()
            .map(|&origin| {
                let links = relays.iter().filter(|&&to| to != origin).map(|&to| {
                    let rtt = self.at(origin, to).delay + self.at(to, origin).delay;
                    let quality = reach(origin, to).then(|| LinkQuality::from_measured(rtt, Duration::ZERO, 0, 10));
                    i3t_proto::backbone::Link { relay: to, quality }
                });
                let relay = &self.relays[&origin];
                let row = Row { origin, seq, state: relay.state, load_percent: 0, links: links.collect() };
                let signature = relay.key.sign(Row::PURPOSE, &row.to_unsigned_bytes());
                (origin, row.to_bytes(signature.as_bytes()))
            })
            .collect();
        let mut sends = Vec::new();
        for &via in &relays {
            for (_, row) in rows.iter().filter(|(origin, _)| *origin == via || reach(via, *origin)) {
                for session in self.relays[&via].sessions.lock().unwrap().open.values() {
                    sends.push((via, session.addr, row.clone()));
                }
            }
        }
        for (via, to, row) in sends {
            self.send(via, self.addr(via), to, row, None);
        }
    }

    /// controller：把一个节点上报的挂靠和端点放进另一个节点的 netmap。
    fn publish(&mut self) {
        let address = self.addr(node(A));
        for id in [A, B].map(node) {
            let peer = Self::other(id);
            let (attached, endpoints) = {
                let status = self.nodes[&peer].control.shared.status.lock().unwrap();
                (status.attached.clone(), status.endpoints.clone())
            };
            let machine = self.nodes.get_mut(&id).unwrap();
            for relay in Self::relays().into_iter().filter(|relay| attached.iter().all(|attachment| attachment.relay != *relay)) {
                machine.breaks.insert(Break::Detached(relay), self.now);
            }
            let mut map = (*machine.control.netmap).clone();
            map.me.routing = Some(machine.mode);
            map.peers[0].attached = attached;
            map.peers[0].endpoints = endpoints;
            map.peers[0].quality_probes = self.paired;
            map.me.relay = self.relays.contains_key(&id).then(i3t_model::netmap::RelayRole::default);
            let relays = self.relays.iter().filter(|(relay, _)| !self.hidden.contains(relay));
            map.relays = relays
                .map(|(&id, relay)| i3t_model::netmap::Relay {
                    id,
                    key: relay.key.public(),
                    name: format!("r{id}"),
                    udp: vec![relay.addr.unwrap_or(address)],
                    tcp: vec![],
                })
                .collect();
            map.relays.sort_by_key(|relay| relay.id);
            if map != *machine.control.netmap {
                map.version += 1;
                machine.control.shared.clock.simulate(self.now);
                machine.control.apply_netmap(Arc::new(map), self.now);
                self.pump();
            }
        }
    }

    // ---- 必须始终成立的性质 ----

    /// 一个节点刚发出的帧。
    fn inspect(&mut self, from: NodeId, to: SocketAddr, data: &[u8]) {
        let relay = self.relays.iter().find(|(_, relay)| relay.addr == Some(to)).map(|(&id, _)| id);
        let hosted = self.nodes.iter().find(|(id, machine)| machine.public == to && self.relays.contains_key(id)).map(|(&id, _)| id);
        let path = match Datagram::parse(data) {
            Ok(Datagram::Relayed { .. }) => RelayPath::new(&[relay.or(hosted).unwrap_or(from)]).ok(),
            Ok(Datagram::Routed { header, .. }) => Some(header.relays),
            _ => None,
        };
        if let Some(nonce) = probe_nonce(data) {
            let machine = self.nodes.get_mut(&from).unwrap();
            // 一轮成对复测从第一个样本算起，后面的都用同一个令牌。
            machine.issued.entry(nonce).or_insert(machine.control.uplink.current());
            if let Some(path) = path {
                let peer = &machine.control.peers[&Self::other(from)];
                let active = peer.route.path() == Some(PathId::Relays(path));
                // 只取发包时的等待时长。何时超时、有没有按时收到应答由模拟器自己判断。
                let sample = peer.local.pending_timeout(&nonce);
                let evidence_deadline = sample.or((!active).then_some(crate::timing::PROBE_TIMEOUT_MAX)).map(|wait| self.now + wait);
                let patience = if path.as_slice().len() > 1 { Duration::from_secs(1) } else { crate::timing::PROBE_TIMEOUT_MAX };
                let monitor_deadline = active.then_some(self.now + patience);
                let using = machine.history.last().map(|(since, ..)| *since);
                let missed = machine.asked.get(&path).filter(|last| active && Some(last.at) >= using).map_or(0, |last| last.missed);
                let size = if data.len() > probe::LARGE_LEN { probe::Size::Large } else { probe::Size::Small };
                machine.asked.insert(path, Asked { nonce, at: self.now, size, evidence_deadline, monitor_deadline, missed });
            }
        }
        match round_step(data) {
            Some((RoundStep::Open { round }, _)) => {
                self.opened.entry(round).or_insert(self.now);
            }
            Some((RoundStep::Accept { round, token }, _)) => {
                self.rounds.insert(token, round);
            }
            Some((RoundStep::Sample { token, .. }, _)) => self.paths.extend(path.map(|path| (token, path))),
            // 收到过的样本一个都不能报成丢失。
            Some((RoundStep::Report { token, direct, relayed }, _)) => {
                let delivered = self.delivered.get(&token).copied().unwrap_or_default();
                for (way, seen, delivered) in [("直连", direct, delivered[0]), ("中继", relayed, delivered[1])] {
                    let forgotten = SAMPLES & !seen & delivered;
                    assert_eq!(forgotten.count_ones(), 0, "{from} 把收到了的{way}样本报成丢失 {forgotten:060b}");
                }
            }
            _ => {}
        }
        if let Ok(Datagram::Relayed { packet, .. } | Datagram::Routed { packet, .. }) = Datagram::parse(data)
            && probe::Ping::parse(packet).is_some()
        {
            let machine = self.nodes.get_mut(&from).unwrap();
            if let Some(last) = machine.probed.replace(self.now) {
                let apart = self.now - last;
                assert!(apart >= PATH_PROBE_APART, "{from} 两个经中继的探测只隔 {apart:?}，会被对端限频丢掉");
            }
        }
    }

    /// 两个方向上的业务有没有断太久。
    fn check_traffic(&mut self) {
        let now = self.now;
        if self.links.iter().any(|(&(from, to), link)| link.delay != self.shape.usual(from, to).delay) {
            self.odd = now;
        }
        let clean = |from, to| {
            let link = self.at(from, to);
            link.up && link.loss == 0 && !self.wire.lock().unwrap().refused.contains(&(from, self.addr(to)))
        };
        let (a, b) = (node(A), node(B));
        let good = |path: u32| {
            let relay = (path != 0).then(|| node(path));
            let ends = relay.map_or(vec![(a, b)], |relay| vec![(a, relay), (b, relay)]);
            let serving = relay.is_none_or(|id| {
                let relay = &self.relays[&id];
                relay.up && relay.state == RelayState::Serving && !self.hidden.contains(&id) && relay.sessions.lock().unwrap().forwards
            });
            serving && ends.into_iter().all(|(x, y)| clean(x, y) && clean(y, x))
        };
        let (fine, bad): (Vec<u32>, Vec<u32>) = [0, 3, 4, 5].into_iter().partition(|&path| good(path));
        for path in fine {
            self.good.entry(path).or_insert(now);
        }
        for path in bad {
            self.good.remove(&path);
        }
        let Some((path, since)) = self.good.iter().map(|(&path, &since)| (path, since)).min_by_key(|(_, since)| *since) else { return };
        if self.busy.is_some_and(|busy| now - busy.max(since) >= OUTAGE) {
            for (id, machine) in &self.nodes {
                let silent = machine.heard.map(|at| now - at);
                assert!(silent.is_some_and(|silent| silent < OUTAGE), "{id} 有 {silent:?} 没有收到业务，路 {path} 却一直完好");
            }
        }
    }

    /// 一个节点刚推进了一步：没有哪个状态到了时候还不结束，也没有哪个会等得比说好的更久。
    fn check_waits(&mut self, id: NodeId) {
        let now = self.now;
        let machine = self.nodes.get_mut(&id).unwrap();
        let control = &machine.control;
        let peer = control.peers.values().next().unwrap();
        let policy = direct_policy(&control.shared, control.allow_direct, control.dial_out_only, control.mode, &[], peer, now);
        Wait::check(control.waits(now).into_iter().chain(peer.waits(policy.wanted, now)), now, &id);

        // 只有一个对端，额度和名额总是够的，要做的复核马上就能做。
        let waiting = peer.verifier.queued().or(match peer.verifier.request(now) {
            Some(scheduler::Ordinary::Waiting(since) | scheduler::Ordinary::Serving(Some(since))) => Some(since),
            Some(scheduler::Ordinary::Serving(None)) | None => None,
        });
        assert!(waiting.is_none_or(|since| now - since < CHECK_GAP), "{id} 的复核从 {:?} 之前就在等", waiting.map(|at| now - at));
        // 定了要复核哪一条，探测就得一直有，不管同时还在做什么。
        let target = peer.verifier.ordinary();
        if machine.checking.map(|(key, _)| key) != target {
            machine.checking = target.map(|key| (key, now));
        }
        if let Some((key, since)) = machine.checking {
            let idle = now - peer.pacer.last(pacer::Stream::Standby).map_or(since, |at| at.max(since));
            assert!(idle < CHECK_GAP, "{id} 要复核 {key:?}，却有 {idle:?} 没有发探测");
        }

        // 等成对复测的前提是还能做。刚因为丢包换过去的这一步除外：它用的是以前测成的结果。
        if matches!(peer.selector.detour(), crate::routing::Detour::Lossy { .. }) && peer.switched != Some(now) {
            let able = peer.quality_probes && control.mode == RoutingMode::DirectFirst && control.allow_direct && control.allow_relay;
            assert!(able, "{id} 在等再也做不了的成对复测");
        }
    }

    /// 一个节点刚推进了一步。
    fn check(&mut self, id: NodeId) {
        let now = self.now;
        let machine = self.nodes.get_mut(&id).unwrap();
        let control = &machine.control;
        let (&to, peer) = control.peers.iter().next().unwrap();
        let entries = control.entries(now);
        let view = control.view(&entries, now);

        // 只要有一条路还能走，就不会停在不能走的路上。
        let current = peer.selector.current();
        let direct = peer.direct.active().map(|(addr, _)| PathId::Direct(addr));
        let relays = control
            .relays
            .keys()
            .chain(self.relays.contains_key(&id).then_some(&id))
            .map(|&relay| PathId::Relays(RelayPath::new(&[relay]).unwrap()));
        let paths: Vec<PathId> = direct.into_iter().chain(relays).collect();
        let usable = |path: &PathId| view.alive(to, peer, *path);
        if peer.slot.is_active(&control.shared.clock)
            && let Some(better) = paths.iter().find(|path| usable(path))
        {
            assert!(current.as_ref().is_some_and(usable), "{id} 停在不能走的 {current:?}，{better:?} 却能走");
        }

        // 发现换网之后，别人在以前的网络里看到的地址就不是自己的了。
        for (old, uplink) in &machine.outdated {
            let stale = control.uplink.current() != *uplink && control.endpoints.contains(old);
            assert!(!stale, "{id} 换网了，还在公布以前的地址 {old}：{:?}", control.endpoints);
        }
        let mut known = HashMap::new();
        let candidates = peer.paths.candidates.iter().map(|candidate| candidate.path);
        let last = machine.history.last().map(|(_, route, _)| *route);
        for path in paths.into_iter().chain(candidates).chain(last.and_then(RouteKey::path)) {
            if let Some(key) = view.identity(to, peer, path) {
                let since = machine.known.get(&path).filter(|(old, _)| *old == key).map_or(now, |(_, since)| *since);
                known.insert(path, (key, since));
            }
        }
        // 最近一次得知 `path` 中断过，是什么时候、为什么。
        let broken = |path: RelayPath| {
            let hops = path.as_slice();
            let segments = hops.windows(2).flat_map(|pair| [Break::Segment(pair[0], pair[1]), Break::Segment(pair[1], pair[0])]);
            segments
                .chain(hops.iter().map(|&relay| Break::Leaving(relay)))
                .chain((path.last() != id && path.last() != to).then_some(Break::Detached(path.last())))
                .chain([Break::Silent(path)])
                .filter_map(|event| Some((*machine.breaks.get(&event)?, event)))
                .max_by_key(|(at, _)| *at)
        };
        // 手上的证据最早是什么时候开始测的：大小包里早发的那个，成对复测的第一帧。
        let answered = |path| machine.answered.get(&path).and_then(|[small, large]| Some((*small)?.min((*large)?)));
        let reported = |path| machine.reported.get(&path).copied();
        // 中断之前开始测的，节点一刻都不能再读到，不管它打不打算换路。
        for candidate in &peer.paths.candidates {
            let PathId::Relays(path) = candidate.path else { continue };
            let Some(basis) = view.basis(to, peer, candidate.path) else { continue };
            let Some((at, event)) = broken(path) else { continue };
            let round_trip = peer.ledger.confirmed(basis, now, f64::INFINITY, peer.direct.link()).and(answered(path));
            let compared = direct.and_then(|direct| peer.ledger.loss(basis, view.basis(to, peer, direct)?, now)).and(reported(path));
            for (what, begun) in [("往返", round_trip), ("丢包", compared)] {
                assert!(
                    begun.is_none_or(|begun| begun >= at),
                    "{id} 还读得到 {path:?} 中断（{event:?}，{:?} 之前）以前开始测的{what}，那是 {:?} 之前",
                    now - at,
                    begun.map(|begun| now - begun),
                );
            }
        }
        let since = |path: Option<PathId>| path.and_then(|path| known.get(&path)).map(|(_, since)| *since);
        if last != Some(peer.route) && (last.is_some() || peer.route != RouteKey::None) {
            // 按质量换路时，用的证据必须都是在两条路现在这次连接、现在这个网络上测的。
            let measured = since(last.and_then(RouteKey::path)).max(since(peer.route.path())).max(Some(machine.uplink.1));
            let span = measured.map(|since| now - since);
            let cause = &peer.reason.cause;
            let enough = match cause {
                RouteCause::AutoReturn => span >= Some(crate::timing::MIN_DWELL),
                RouteCause::AutoFaster { .. } | RouteCause::Cheaper { .. } => span >= Some(2 * EVAL_WINDOW),
                _ => true,
            };
            // 换到一条中继用的证据，还必须是它最近一次中断之后才开始测的：中断之前开始、之后才测完的说明不了它恢复了没有。
            if let RouteKey::Relay { path, .. } = peer.route {
                let broken = broken(path);
                let begun = match cause {
                    RouteCause::AutoReliable { .. } => Some(reported(path)),
                    RouteCause::AutoFaster { .. } | RouteCause::AutoOverload | RouteCause::Cheaper { .. } => Some(answered(path)),
                    _ => None,
                };
                if let Some(begun) = begun {
                    let since = match cause {
                        RouteCause::AutoReliable { .. } => measured.max(broken.map(|(at, _)| at)),
                        _ => broken.map(|(at, _)| at),
                    };
                    assert!(
                        begun.is_some() && begun >= since,
                        "{id} 换到 {}（{cause:?}）的证据是 {:?} 之前开始测的，{:?} 之前它还断过（{:?}）",
                        peer.route,
                        begun.map(|at| now - at),
                        since.map(|at| now - at),
                        broken.map(|(at, event)| (now - at, event)),
                    );
                }
            }
            // 局域网直连只要还通着就不离开，丢包也不离开。
            let lan = peer.direct.active().filter(|_| peer.direct.is_lan_active()).map(|(addr, _)| RouteKey::Direct(addr));
            assert!(lan.is_none() || last != lan, "{id} 离开了还通着的局域网直连，改走 {}（{:?}）", peer.route, peer.reason.cause);
            let mode = machine.mode;
            if matches!((last, peer.route), (Some(RouteKey::Direct(_)), RouteKey::Relay { .. })) && mode == RoutingMode::DirectFirst {
                let fine = self.good.get(&0).is_some_and(|&since| now - since.max(self.odd) >= RECOVERED);
                assert!(!fine, "{id} 离开了一直完好的直连，改走 {}（{:?}）", peer.route, peer.reason.cause);
            }
            assert!(
                enough,
                "{id} 换到 {}（{:?}）用了过时的证据，两条路只稳定了 {span:?}：旧路 {:?}，新路 {:?}，上联网络 {:?}",
                peer.route,
                peer.reason.cause,
                since(last.and_then(RouteKey::path)).map(|at| now - at),
                since(peer.route.path()).map(|at| now - at),
                now - machine.uplink.1,
            );
            machine.history.push((now, peer.route, peer.reason.cause.clone()));
            let text = format!("  {id} → {}：{}", peer.route, peer.reason.text);
            machine.known = known;
            self.note(text);
        } else {
            machine.known = known;
        }
    }
}

/// 让 A 的下一个探测丢失，核对模拟器记下的中断时刻。
fn check_silent_probe(world: &mut World, path: RelayPath, timeout: Duration) {
    let id = node(A);
    let until = world.now + Duration::from_secs(30);
    loop {
        world.tick();
        if world.nodes[&id].asked.get(&path).is_some_and(|asked| asked.at == world.now) {
            break;
        }
        assert!(world.now < until, "没有沿 {path:?} 发出探测");
    }
    let deadline = world.now + timeout;
    world.run(timeout - TICK);
    assert!(!world.nodes[&id].breaks.contains_key(&Break::Silent(path)));
    world.tick();
    assert_eq!(world.nodes[&id].breaks[&Break::Silent(path)], deadline);
    world.run(crate::timing::PROBE_TIMEOUT_MAX - timeout);
    assert_eq!(world.nodes[&id].breaks[&Break::Silent(path)], deadline);
}

/// 普通复核还在等的时候，成对复测也能开始。模拟器要把这段时间里开始的测量算在中断之前。
#[test]
fn a_silent_probe_breaks_the_path_when_it_times_out() {
    let mut world = World::new(1, Shape { max_hops: 1, hosted: false, lan: false, split: false });
    let [only, others @ ..] = World::relays();
    for relay in others {
        world.hide(relay, true);
    }
    world.run(Duration::from_secs(20));
    world.forwarding(only, false);
    for (from, to) in [(A, B), (B, A)] {
        world.link(node(from), node(to), |link| link.delay = 120 * MS);
    }
    check_silent_probe(&mut world, RelayPath::new(&[only]).unwrap(), crate::timing::PROBE_TIMEOUT_MAX);
}

/// 本机会话正常时往返只要 30 ms。丢了下一次采样，应在最短等待时间到时作废证据，不能再按最长时间作废一次。
#[test]
fn a_local_sample_breaks_the_path_once_at_its_own_deadline() {
    let mut world = World::new(1, Shape { max_hops: 1, hosted: true, lan: false, split: false });
    let id = node(A);
    let path = RelayPath::new(&[id]).unwrap();
    world.set_mode(id, RoutingMode::LowestCost);
    world.run(Duration::from_secs(20));
    world.link(id, node(B), |link| link.up = false);
    check_silent_probe(&mut world, path, crate::timing::PROBE_TIMEOUT_MIN);
}
