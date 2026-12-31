//! 虚拟时间里的一个小网络：真正的 [`Control`]，加上模拟的 relay、链路和 controller。
//!
//! 时间由测试推进，几分钟的过程不到一秒就能走完。节点发出的包在交给内核之前被记下来，按链路的延迟和丢包送到另一头，
//! 再由真正的收包分类交给控制任务。每推进一步都检查两类性质，以后不管加什么事件都照样检查：
//!
//! - [`World::check`]、[`World::inspect`]、[`World::arrive`]：不看内部状态是怎么存的，只看发了什么、收到什么、走哪条路。
//! - [`World::check_waits`]：各个状态机自己列出来在等的事（[`Wait`]）都按时结束。
//!
//! 事件和丢包由种子决定。随机数（nonce、令牌、错开的时间）仍是真随机，所以同一个种子两次运行会有几十毫秒的出入。

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;

use i3t_proto::Datagram;
use i3t_proto::backbone::{LinkQuality, Row};
use i3t_proto::probe::{RoundFrame, RoundStep};
use i3t_proto::session::{Accepted, Challenge, Frame, Nonce, Pong, RefusalReason, payload_echo};

use super::*;
use crate::identity::{Key, Uplink};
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
    /// 最近收到报告的那一轮是什么时候开始的，报告是什么时候到的。
    reported: Option<(Instant, Instant)>,
    /// 最近一次经 relay 发普通探测。
    probed: Option<Instant>,
    /// 每个探测（握手也算）是在哪个上联网络里发的。
    issued: HashMap<Nonce, Uplink>,
    /// 经每条中继路径最近发的一个普通探测。
    asked: HashMap<RelayPath, Asked>,
    /// 正在普通复核哪条路，从什么时候开始。
    checking: Option<(Key, Instant)>,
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
    answered: bool,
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
}

#[derive(Clone, Copy)]
struct Session {
    addr: SocketAddr,
    generation: u64,
    reopened: Option<Instant>,
    expires: Instant,
}

impl Sessions {
    fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self { open: HashMap::new(), known: HashSet::new(), opened: 0, forwards: true }))
    }

    fn open(&mut self, client: NodeId, addr: SocketAddr, now: Instant) {
        self.opened += 1;
        let reopened = (!self.known.insert(client)).then_some(now);
        self.open.insert(client, Session { addr, generation: self.opened, reopened, expires: now + SESSION_TTL });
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
        let sessions_opened = self.sessions.lock().unwrap().opened;
        Some(crate::RelayStatus { state: RelayState::Serving, load_percent: 0, sessions_opened })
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
}

pub(super) struct World {
    pub(super) now: Instant,
    pub(super) start: Instant,
    pub(super) rng: Rng,
    seed: u64,
    shape: Shape,
    pub(super) nodes: HashMap<NodeId, Machine>,
    relays: HashMap<NodeId, Relay>,
    /// 只列出和 [`usual`] 不同的。
    links: HashMap<(NodeId, NodeId), Link>,
    /// controller 眼下不下发的 relay。
    hidden: HashSet<NodeId>,
    /// 双方都支持成对复测。任何一方换成旧版本，controller 就告诉两边不支持了。
    paired: bool,
    /// 成对复测的帧一个都到不了：说是支持，但永远测不成。
    muted: bool,
    wire: Arc<Mutex<Wire>>,
    flights: VecDeque<(Instant, SocketAddr, SocketAddr, Vec<u8>)>,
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
                let seen: Vec<_> = peer.attached.iter().map(|attachment| attachment.relay.get()).collect();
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

/// 直连 30 ms，经 relay 3、4、5 分别约 40、60、80 ms。
fn usual(from: NodeId, to: NodeId) -> Link {
    let relay = from.get().max(to.get());
    let delay = if relay <= 2 { 15 * MS } else { MS * (10 + 5 * (relay - 3)) };
    Link { delay, loss: 0, up: true }
}

/// 本机网卡上的地址变成 `address`。真的网卡在测试里只有回环地址，所以不再去读它。
fn wear(control: &mut Control, address: SocketAddr, now: Instant) {
    control.local_dirty = false;
    control.local_checked = vec![address];
    control.local_candidates = vec![address];
    control.local_refreshed = Some(now + Duration::from_secs(86400));
    if control.uplink.local([address.ip()]) {
        control.uplink_changed(now);
    }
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
        write!(text, "\n中继 {id} {measured:?}").unwrap();
    }
    write!(text, "\n本机会话 {:?}", view.local_leg(to, peer)).unwrap();
    let mut paths: Vec<PathId> = peer.paths.candidates.iter().map(|candidate| candidate.path).collect();
    paths.sort_by_key(|path| format!("{path:?}"));
    for path in paths {
        let Some(key) = view.identity(to, peer, path) else { continue };
        let round_trip = peer.ledger.confirmed(key, now, f64::INFINITY, direct.link());
        write!(text, "\n{path:?} {round_trip:?} {:?}", peer.ledger.latest_loss(key, now)).unwrap();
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
        let mut control = Control::new(shared, Arc::clone(key), Arc::new(map.unwrap()), Vec::new());
        if self.shape.lan {
            wear(&mut control, public, self.now);
        }
        Machine {
            control,
            key: Arc::clone(key),
            public,
            mode,
            known: HashMap::new(),
            uplink: (Uplink::default(), self.now),
            reported: None,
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
        self.nodes.get(&host).map_or_else(|| self.relays[&host].addr.unwrap(), |machine| machine.public)
    }

    fn at(&self, from: NodeId, to: NodeId) -> Link {
        self.links.get(&(from, to)).copied().unwrap_or_else(|| usual(from, to))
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

    pub(super) fn power(&mut self, relay: NodeId, on: bool) {
        self.note(format_args!("中继 {relay} 在线={on}"));
        self.relays.get_mut(&relay).unwrap().up = on;
    }

    /// 中继通知自己过载、要下线，或者恢复正常。
    pub(super) fn announce(&mut self, relay: NodeId, state: RelayState) {
        self.note(format_args!("中继 {relay} 通知 {state:?}"));
        self.relays.get_mut(&relay).unwrap().state = state;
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
            if self.nodes.values().all(|machine| machine.public != public) {
                break public;
            }
        };
        self.note(format_args!("{id} 换网，地址变成 {public}"));
        let machine = self.nodes.get_mut(&id).unwrap();
        machine.public = public;
        if self.shape.lan {
            wear(&mut machine.control, public, self.now);
        }
        self.good.clear();
    }

    /// 本机多了一块网卡：上联网络算是换了，但原来的地址照常收得到包，路上的应答都会到。
    pub(super) fn add_interface(&mut self, id: NodeId) {
        self.note(format_args!("{id} 多了一块网卡"));
        let machine = self.nodes.get_mut(&id).unwrap();
        let extra = std::net::IpAddr::from([172, 16, 0, u8::try_from(self.rng.below(250)).unwrap()]);
        machine.control.shared.clock.simulate(self.now);
        if machine.control.uplink.local([machine.public.ip(), extra]) {
            machine.control.uplink_changed(self.now);
        }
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
            relay.sessions.lock().unwrap().forwards = true;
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
        while self.flights.front().is_some_and(|flight| flight.0 <= next) {
            let (at, from, to, data) = self.flights.pop_front().unwrap();
            self.advance(at);
            self.arrive(from, to, &data);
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
            let address = self.nodes[&from].public;
            self.send(from, address, to, data);
        }
    }

    fn send(&mut self, from: NodeId, source: SocketAddr, to: SocketAddr, data: Vec<u8>) {
        let Some(&host) = self.nodes.keys().chain(self.relays.keys()).find(|&&host| self.addr(host) == to) else { return };
        let link = self.at(from, host);
        if !link.up || self.rng.below(100) < link.loss || (self.muted && round_step(&data).is_some()) {
            return;
        }
        let at = self.now + link.delay;
        let position = self.flights.partition_point(|flight| flight.0 <= at);
        self.flights.insert(position, (at, source, to, data));
    }

    fn arrive(&mut self, from: SocketAddr, to: SocketAddr, data: &[u8]) {
        if let Some(relay) = self.relays.iter().find(|(_, relay)| relay.addr == Some(to)).map(|(&id, _)| id) {
            return self.relay(relay, from, data);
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
            Verdict::Relay if self.relays.contains_key(&id) => return self.relay(id, from, data),
            Verdict::Relay | Verdict::Drop => return,
        };
        match round_step(data) {
            Some((RoundStep::Sample { token, seq, relayed }, _)) => {
                self.delivered.entry(token).or_default()[usize::from(relayed)] |= 1 << seq;
            }
            Some((RoundStep::Report { token, .. }, _)) => {
                machine.reported = self.rounds.get(&token).and_then(|round| self.opened.get(round)).map(|&opened| (opened, self.now));
                self.reports += 1;
            }
            _ => {}
        }
        // 换网之前发的探测，应答现在才到：说的是以前的网络，此刻读得到的测量都不能变。
        let answer = answer_nonce(data);
        let stale =
            answer.is_some_and(|nonce| machine.issued.get(&nonce).is_some_and(|uplink| *uplink != machine.control.uplink.current()));
        self.stale += usize::from(stale);
        let before = stale.then(|| readings(&machine.control, self.now));
        machine.control.handle(Ctrl::Frame { from, frame }, self.now);
        if let Some(before) = before {
            assert_eq!(before, readings(&machine.control, self.now), "{id} 把换网之前发的探测的应答当成了现在的测量");
        }
        if let Some(asked) = machine.asked.values_mut().find(|asked| Some(asked.nonce) == answer) {
            asked.answered = true;
        }
        self.pump();
    }

    /// 一个 relay 收到了 `from` 发来的 `data`。
    fn relay(&mut self, id: NodeId, from: SocketAddr, data: &[u8]) {
        let relay = &self.relays[&id];
        if !relay.up {
            return;
        }
        let refuse = |reason, node, echo: &[u8]| (from, Refused { reason, node }.to_bytes_echoing(&payload_echo(echo)).to_vec());
        let mut sessions = relay.sessions.lock().unwrap();
        let deliver = |sessions: &Sessions, dst: NodeId, packet: &[u8]| match sessions.addr(dst) {
            _ if !sessions.forwards => None,
            None => Some(refuse(RefusalReason::PeerUnattached, dst, packet)),
            Some(to) => Some((to, data.to_vec())),
        };
        let reply = match Datagram::parse(data) {
            Ok(Datagram::Session(Frame::Init(init))) => Some((from, Challenge { nonce: init.nonce, cookie: [3; 16] }.to_bytes().to_vec())),
            Ok(Datagram::Session(Frame::Auth(auth))) => {
                sessions.open(auth.node, from, self.now);
                let message = Accepted::signed_message(id, auth.node, &auth.nonce, 30, from);
                let signature = *relay.key.sign(Accepted::PURPOSE, &message).as_bytes();
                Some((from, Accepted { nonce: auth.nonce, valid_for: 30, observed: from, signature }.to_bytes()))
            }
            Ok(Datagram::Session(Frame::Ping(ping))) if sessions.refresh(ping.node, from, self.now) => {
                Some((from, Pong { nonce: ping.nonce, size: ping.size, observed: from }.to_bytes()))
            }
            Ok(Datagram::Session(Frame::Ping(ping))) => Some(refuse(RefusalReason::NoSession, ping.node, &ping.nonce)),
            Ok(Datagram::Relayed { header, packet }) if sessions.addr(header.src) != Some(from) => {
                Some(refuse(RefusalReason::NoSession, header.src, packet))
            }
            Ok(Datagram::Relayed { header, packet }) => deliver(&sessions, header.dst, packet),
            Ok(Datagram::Routed { header, packet }) => match header.relays.around(id).map(|around| (around.previous, around.next)) {
                None => None,
                Some((None, _)) if sessions.addr(header.src) != Some(from) => Some(refuse(RefusalReason::NoSession, header.src, packet)),
                Some((_, None)) => deliver(&sessions, header.dst, packet),
                Some((_, Some(next))) if self.at(id, next).up && self.relays.get(&next).is_some_and(|relay| relay.up) => {
                    sessions.forwards.then(|| (self.addr(next), data.to_vec()))
                }
                Some((_, Some(next))) => Some(refuse(RefusalReason::RouteUnavailable, next, packet)),
            },
            _ => None,
        };
        drop(sessions);
        if let Some((to, data)) = reply {
            self.send(id, self.addr(id), to, data);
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
                sessions.open(id, addr, self.now);
            }
        }
    }

    /// 各个 relay 把自己测到的骨干和别的 relay 的行发给所有会话。
    fn publish_rows(&mut self) {
        let relays: Vec<NodeId> = self.relays.iter().filter(|(_, relay)| relay.up && relay.addr.is_some()).map(|(&id, _)| id).collect();
        let reach = |from: NodeId, to: NodeId| self.at(from, to).up && self.at(to, from).up;
        let seq = u64::try_from((self.now - self.start).as_millis()).unwrap() + 1;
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
            self.send(via, self.addr(via), to, row);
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
        if let Some(nonce) = probe_nonce(data) {
            let relay = self.relays.iter().find(|(_, relay)| relay.addr == Some(to)).map(|(&id, _)| id);
            let hosted = self.nodes.iter().find(|(id, machine)| machine.public == to && self.relays.contains_key(id)).map(|(&id, _)| id);
            let machine = self.nodes.get_mut(&from).unwrap();
            // 一轮成对复测从第一个样本算起，后面的都用同一个令牌。
            machine.issued.entry(nonce).or_insert(machine.control.uplink.current());
            let path = match Datagram::parse(data) {
                Ok(Datagram::Relayed { .. }) => RelayPath::new(&[relay.or(hosted).unwrap_or(from)]).ok(),
                Ok(Datagram::Routed { header, .. }) => Some(header.relays),
                _ => None,
            };
            if let Some(path) = path
                && round_step(data).is_none()
            {
                machine.asked.insert(path, Asked { nonce, at: self.now, answered: false });
            }
        }
        match round_step(data) {
            Some((RoundStep::Open { round }, _)) => {
                self.opened.entry(round).or_insert(self.now);
            }
            Some((RoundStep::Accept { round, token }, _)) => {
                self.rounds.insert(token, round);
            }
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
        if self.links.iter().any(|(&(from, to), link)| link.delay != usual(from, to).delay) {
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
        for wait in control.waits(now).into_iter().chain(peer.waits(policy.wanted, now)) {
            let Wait { what, until, longest } = wait;
            assert!(until > now, "{id}：“{what}”早该结束了，超过了 {:?}", now - until);
            assert!(until - now <= longest, "{id}：“{what}”还要等 {:?}，说好最多 {longest:?}", until - now);
        }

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

        if machine.uplink.0 != control.uplink.current() {
            machine.uplink = (control.uplink.current(), now);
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
        let since = |path: Option<PathId>| path.and_then(|path| known.get(&path)).map(|(_, since)| *since);
        if last != Some(peer.route) && (last.is_some() || peer.route != RouteKey::None) {
            // 按质量换路时，用的证据必须都是在两条路现在这次连接、现在这个网络上测的。
            let measured = since(last.and_then(RouteKey::path)).max(since(peer.route.path())).max(Some(machine.uplink.1));
            let span = measured.map(|since| now - since);
            let enough = match peer.reason.cause {
                RouteCause::AutoReliable { .. } => machine.reported.map(|(opened, _)| opened) >= measured,
                RouteCause::AutoReturn => span >= Some(crate::timing::MIN_DWELL),
                RouteCause::AutoFaster { .. } | RouteCause::Cheaper { .. } => span >= Some(2 * EVAL_WINDOW),
                _ => true,
            };
            // 按质量换到一条中继的那一刻，它最近一次探测不能是已经超时的，除非超时之后又测完了一轮成对复测。
            if let RouteKey::Relay { path, .. } = peer.route
                && matches!(
                    peer.reason.cause,
                    RouteCause::AutoFaster { .. } | RouteCause::AutoReliable { .. } | RouteCause::AutoOverload | RouteCause::Cheaper { .. }
                )
                && let Some(asked) = machine.asked.get(&path)
                && machine.reported.is_none_or(|(_, reported)| reported < asked.at + crate::timing::PROBE_TIMEOUT_MAX)
            {
                let waited = now - asked.at;
                let cause = &peer.reason.cause;
                assert!(
                    asked.answered || waited < crate::timing::PROBE_TIMEOUT_MAX,
                    "{id} 换到 {}（{cause:?}），它最近的一次探测等了 {waited:?} 没有应答",
                    peer.route
                );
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
                "{id} 换到 {}（{:?}）用了过时的证据，两条路只稳定了 {span:?}：旧路 {:?}，新路 {:?}，上联网络 {:?}，成对复测的结果 {:?}",
                peer.route,
                peer.reason.cause,
                since(last.and_then(RouteKey::path)).map(|at| now - at),
                since(peer.route.path()).map(|at| now - at),
                now - machine.uplink.1,
                machine.reported.map(|(opened, _)| now - opened),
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
