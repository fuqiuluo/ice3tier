//! 引擎的测试：网卡换成内存里的两个队列（本机的内核写进来的、写给本机内核的），连接层换成一个假的，看每个包的去向。

use std::collections::HashSet;
use std::sync::atomic::AtomicUsize;

use i3t_proto::flow::{Bundled, Fragment};
use tokio::sync::Mutex as AsyncMutex;

use super::*;
use crate::device::{Unwritten, send_singly};
use crate::ipv4::testing::{icmp, icmp_error, packet, refragment, split, tcp, udp};

const ME: [u8; 4] = [10, 66, 0, 1];
const B: [u8; 4] = [10, 66, 0, 2];
const C: [u8; 4] = [10, 66, 0, 3];
const SOON: Duration = Duration::from_secs(5);
/// 节点自己的 UDP 端口。
const NODE_PORT: u16 = 20330;

fn node(raw: u32) -> NodeId {
    NodeId::new(raw).unwrap()
}

/// 内存里的网卡。
struct FakeDevice {
    from_kernel: AsyncMutex<mpsc::UnboundedReceiver<io::Result<Vec<u8>>>>,
    to_kernel: mpsc::UnboundedSender<Vec<u8>>,
    /// 引擎开始了几次"等下一个包"。真的网卡上每一次都不便宜（Windows：一个内核事件加一个阻塞线程的任务）。
    waits: AtomicUsize,
    net: FakeNet,
    /// 每次往网卡里写的时候，连接层已经"把攒着的发出去"过几次。
    flushes_before_write: std::sync::Mutex<Vec<usize>>,
    /// 引擎每次交过来的一批有几个包。
    batches: std::sync::Mutex<Vec<usize>>,
    /// 这么长的包写不进去；0 是都写得进。
    unwritable: AtomicUsize,
    blocked: AsyncMutex<()>,
}

impl FakeDevice {
    fn copy(packet: io::Result<Vec<u8>>, buf: &mut [u8]) -> io::Result<usize> {
        let packet = packet?;
        buf[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }
}

impl Device for FakeDevice {
    async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.waits.fetch_add(1, Ordering::Relaxed);
        let Some(packet) = self.from_kernel.lock().await.recv().await else { return std::future::pending().await };
        Self::copy(packet, buf)
    }

    fn try_recv(&self, buf: &mut [u8]) -> Option<io::Result<usize>> {
        let packet = self.from_kernel.try_lock().ok()?.try_recv().ok()?;
        Some(Self::copy(packet, buf))
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        self.flushes_before_write.lock().unwrap().push(self.net.0.flushed_at.lock().unwrap().len());
        if packet.len() == self.unwritable.load(Ordering::Relaxed) {
            return Err(io::Error::other("网卡不收"));
        }
        let _ = self.to_kernel.send(packet.to_vec());
        Ok(())
    }

    async fn send_many(&self, packets: &[Bytes]) -> Result<(), Unwritten> {
        self.batches.lock().unwrap().push(packets.len());
        let _permit = self.blocked.lock().await;
        send_singly(self, packets).await
    }
}

/// 假的连接层：哪些对端连着、一个数据报最长多少、建连接的结果；发出去的帧记下来，进来的帧从一个队列里取。
#[derive(Clone)]
struct FakeNet(Arc<NetState>);

struct NetState {
    connected: std::sync::Mutex<HashSet<NodeId>>,
    max: AtomicUsize,
    refuse: std::sync::Mutex<HashSet<NodeId>>,
    dial_delay: Duration,
    sent: mpsc::UnboundedSender<(NodeId, Bytes)>,
    /// 每次"把攒着的发出去"时，到那时为止一共交下来多少帧。
    flushed_at: std::sync::Mutex<Vec<usize>>,
    queued: AtomicUsize,
    /// 对端认识合在一起的帧时，一帧最长多少；0 是不认识（不能合）。
    bundle: AtomicUsize,
    inbox: AsyncMutex<mpsc::UnboundedReceiver<Datagram>>,
    /// 节点自己的 UDP 端口；绑在具体地址上的节点没有。
    underlay: Option<u16>,
}

impl Packets for FakeNet {
    type Sender = Self;

    fn packet_sender(&self) -> Self {
        self.clone()
    }

    async fn recv_packets(&self, into: &mut Vec<Datagram>, limit: usize) -> usize {
        self.0.inbox.lock().await.recv_many(into, limit).await
    }

    fn underlay_port(&self) -> Option<u16> {
        self.0.underlay
    }
}

impl PacketSender for FakeNet {
    fn send_packet(&self, peer: NodeId, frame: Bytes) -> Result<(), DatagramSendError> {
        if !self.0.connected.lock().unwrap().contains(&peer) {
            return Err(DatagramSendError::NotConnected(peer));
        }
        let max = self.0.max.load(Ordering::Relaxed);
        if frame.len() > max {
            return Err(DatagramSendError::TooLarge { len: frame.len(), max });
        }
        self.0.sent.send((peer, frame)).unwrap();
        self.0.queued.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn flush(&self) {
        self.0.flushed_at.lock().unwrap().push(self.0.queued.load(Ordering::Relaxed));
    }

    fn bundle_capacity(&self, peer: NodeId) -> Option<usize> {
        let capacity = self.0.bundle.load(Ordering::Relaxed);
        (capacity != 0 && self.0.connected.lock().unwrap().contains(&peer)).then_some(capacity)
    }

    async fn connect(&self, peer: NodeId) -> Result<(), OpenError> {
        tokio::time::sleep(self.0.dial_delay).await;
        if self.0.refuse.lock().unwrap().contains(&peer) {
            return Err(OpenError::NoRoute(peer));
        }
        self.0.connected.lock().unwrap().insert(peer);
        Ok(())
    }
}

/// 一个跑着的引擎和它的四个口子。
struct World {
    /// 本机的程序发出的包从这里进网卡。
    app: mpsc::UnboundedSender<io::Result<Vec<u8>>>,
    /// 写进网卡（交给本机内核）的包。
    kernel: mpsc::UnboundedReceiver<Vec<u8>>,
    /// 发给对端的帧。
    wire: mpsc::UnboundedReceiver<(NodeId, Bytes)>,
    /// 对端发来的帧从这里进来。
    peers: mpsc::UnboundedSender<Datagram>,
    net: FakeNet,
    device: Arc<FakeDevice>,
    netmap: watch::Sender<Arc<Netmap>>,
    counters: Arc<Counters>,
    engine: tokio::task::JoinHandle<Stopped>,
    flows: InternetFlows,
}

fn netmap(peers: &serde_json::Value, no_vnet: &[u32]) -> Netmap {
    serde_json::from_value(serde_json::json!({
        "version": 1,
        "network": { "name": "lab", "domain": "lab.i3t", "cidr": "10.66.0.0/16" },
        "me": { "id": 1, "name": "me", "virtual_ip": "10.66.0.1" },
        "peers": peers,
        "no_vnet": no_vnet,
    }))
    .unwrap()
}

fn peer(raw: u32, inbound: bool, outbound: bool) -> serde_json::Value {
    serde_json::json!({
        "id": raw, "key": i3t_proto::PublicKey::from_bytes([u8::try_from(raw).unwrap(); 32]).to_string(),
        "name": format!("n{raw}"), "virtual_ip": format!("10.66.0.{raw}"), "inbound": inbound, "outbound": outbound
    })
}

fn world(map: Netmap, connected: &[u32], dial_delay: Duration) -> World {
    world_on(map, connected, dial_delay, Some(NODE_PORT))
}

/// `underlay` 是节点自己的 UDP 端口（[`Packets::underlay_port`]）。
fn world_on(map: Netmap, connected: &[u32], dial_delay: Duration, underlay: Option<u16>) -> World {
    world_internet(map, connected, dial_delay, underlay, InternetMode::Off)
}

fn world_internet(map: Netmap, connected: &[u32], dial_delay: Duration, underlay: Option<u16>, mode: InternetMode) -> World {
    let (app, from_kernel) = mpsc::unbounded_channel();
    let (to_kernel, kernel) = mpsc::unbounded_channel();
    let (sent, wire) = mpsc::unbounded_channel();
    let (peers, inbox) = mpsc::unbounded_channel();
    let net = FakeNet(Arc::new(NetState {
        connected: std::sync::Mutex::new(connected.iter().map(|raw| node(*raw)).collect()),
        max: AtomicUsize::new(1400),
        refuse: std::sync::Mutex::default(),
        dial_delay,
        sent,
        flushed_at: std::sync::Mutex::default(),
        queued: AtomicUsize::new(0),
        bundle: AtomicUsize::new(0),
        inbox: AsyncMutex::new(inbox),
        underlay,
    }));
    let device = Arc::new(FakeDevice {
        from_kernel: AsyncMutex::new(from_kernel),
        to_kernel,
        waits: AtomicUsize::new(0),
        net: net.clone(),
        flushes_before_write: std::sync::Mutex::default(),
        batches: std::sync::Mutex::default(),
        unwritable: AtomicUsize::new(0),
        blocked: AsyncMutex::new(()),
    });
    let (netmap, netmap_rx) = watch::channel(Arc::new(map));
    let counters = Arc::new(Counters::default());
    let flows = InternetFlows::default();
    let engine = tokio::spawn(
        Engine::new(Arc::clone(&device), Arc::new(net.clone()), netmap_rx, Arc::clone(&counters))
            .with_internet(mode)
            .with_internet_flows(flows.clone())
            .run(),
    );
    World { app, kernel, wire, peers, net, device, netmap, counters, engine, flows }
}

impl World {
    fn app_sends(&self, packet: Vec<u8>) {
        self.app.send(Ok(packet)).unwrap();
    }

    async fn on_wire(&mut self) -> (NodeId, Bytes) {
        tokio::time::timeout(SOON, self.wire.recv()).await.expect("等发给对端的帧超时").unwrap()
    }

    async fn kernel_gets(&mut self) -> Vec<u8> {
        tokio::time::timeout(SOON, self.kernel.recv()).await.expect("等写进网卡的包超时").unwrap()
    }

    async fn nothing_on_wire(&mut self) {
        assert!(tokio::time::timeout(Duration::from_millis(100), self.wire.recv()).await.is_err(), "不该有帧发出去");
    }

    async fn nothing_to_kernel(&mut self) {
        assert!(tokio::time::timeout(Duration::from_millis(100), self.kernel.recv()).await.is_err(), "不该有包写进网卡");
    }

    fn peer_sends(&self, raw: u32, frame: Vec<u8>) {
        self.peers.send(Datagram { peer: node(raw), payload: frame.into() }).unwrap();
    }

    fn snapshot(&self) -> Traffic {
        self.counters.snapshot()
    }
}

fn whole(packet: &[u8]) -> Vec<u8> {
    let mut frame = Vec::new();
    PacketHeader::Whole.encode(&mut frame);
    frame.extend_from_slice(packet);
    frame
}

fn wan(local: impl IntoIterator<Item = Ipv4Addr>) -> Arc<GatewayPaths> {
    Arc::new(GatewayPaths { wan: true, subnets: vec![], interface: "up1".into(), local: local.into_iter().collect() })
}

/// 经 `gateway` 上网、本端已经就绪的客户端。
fn client_of(gateway: NodeId) -> InternetMode {
    let ready = super::Gate::default();
    ready.set(true);
    InternetMode::Client { gateway, ready }
}

fn internet_frame(packet: &[u8]) -> Vec<u8> {
    let mut frame = whole(packet);
    PacketHeader::on_internet(&mut frame);
    frame
}

#[tokio::test]
async fn draining_the_client_keeps_existing_flows_and_rejects_new_ones_until_cancelled() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut w = world_internet(map, &[2], Duration::ZERO, None, client_of(node(2)));
    let remote = [11, 22, 33, 44];
    let syn = tcp(ME, remote, (43000, 443), 0x02);
    let ack = tcp(ME, remote, (43000, 443), 0x10);
    let query = udp(ME, remote, (43001, 53), b"dns");
    w.app_sends(syn.clone());
    w.on_wire().await;
    assert_eq!(w.flows.active(), 0, "还没有人应答的请求不让更新等");
    let accepted = tcp(remote, ME, (443, 43000), 0x12);
    w.peer_sends(2, internet_frame(&accepted));
    assert_eq!(w.kernel_gets().await, accepted);
    assert_eq!(w.flows.active(), 1);
    w.flows.set_draining(true);
    w.app_sends(syn);
    w.app_sends(tcp(ME, remote, (43002, 443), 0x02));
    w.app_sends(query.clone());
    w.app_sends(ack.clone());
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&ack)));
    assert_eq!(w.flows.active(), 1);
    let rst = tcp(remote, ME, (443, 43000), 0x04);
    w.peer_sends(2, internet_frame(&rst));
    assert_eq!(w.kernel_gets().await, rst);
    assert_eq!(w.flows.active(), 0);
    w.flows.set_draining(false);
    w.app_sends(query.clone());
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&query)));
    let answer = udp(remote, ME, (53, 43001), b"answer");
    w.peer_sends(2, internet_frame(&answer));
    assert_eq!(w.kernel_gets().await, answer);
    assert_eq!(w.flows.active(), 1);
    w.engine.abort();
    assert!(w.engine.await.unwrap_err().is_cancelled());
    assert_eq!(w.flows.active(), 0, "网卡关闭不会让更新继续等旧流");
}

/// 客户端经网关收发的字节按整个 IP 包记在这个网关名下，只记真的交给了连接层的、真的写进了网卡的：
/// 没放行的请求、对不上流的回包、网卡不收的回包都不记。
#[tokio::test]
async fn a_client_counts_what_it_hands_to_and_takes_from_its_gateway() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut w = world_internet(map, &[2], Duration::ZERO, None, client_of(node(2)));
    let len = |packet: &[u8]| u64::try_from(packet.len()).unwrap();
    let counted = |w: &World| w.flows.client_traffic();
    let remote = [11, 22, 33, 44];
    let syn = tcp(ME, remote, (43000, 443), 0x02);
    w.app_sends(syn.clone());
    w.on_wire().await;
    // 公司网段之外的内网地址不发给网关；没有对应请求的回包不收。
    w.app_sends(tcp(ME, [192, 168, 1, 1], (43001, 443), 0x02));
    w.peer_sends(2, internet_frame(&udp(remote, ME, (53, 43009), b"stray")));
    let accepted = tcp(remote, ME, (443, 43000), 0x12);
    w.peer_sends(2, internet_frame(&accepted));
    assert_eq!(w.kernel_gets().await, accepted);
    w.nothing_on_wire().await;
    assert_eq!(counted(&w), [GatewayTraffic { gateway: node(2), sent: len(&syn), received: len(&accepted) }]);
    let ack = tcp(ME, remote, (43000, 443), 0x10);
    let refused = tcp(remote, ME, (443, 43000), 0x18);
    w.device.unwritable.store(refused.len(), Ordering::Relaxed);
    w.peer_sends(2, internet_frame(&refused));
    w.nothing_to_kernel().await;
    w.app_sends(ack.clone());
    w.on_wire().await;
    assert_eq!(
        counted(&w),
        [GatewayTraffic { gateway: node(2), sent: len(&syn) + len(&ack), received: len(&accepted) }],
        "网卡不收的回包不算"
    );
    w.engine.abort();
    assert!(w.engine.await.unwrap_err().is_cancelled());
    assert_eq!(w.flows.client_traffic().len(), 1, "引擎停了累计的数还在，上报的是这次运行以来的");
}

/// 网关正在建连时排队的包只有连上之后真发出去的才算：排不进队列的不算；建连失败时排着的一个也不算。
#[tokio::test]
async fn a_client_does_not_count_what_waited_for_its_gateway_and_never_left() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut w = world_internet(map.clone(), &[], Duration::from_millis(200), None, client_of(node(2)));
    let remote = [11, 22, 33, 44];
    let datagram = |port| udp(ME, remote, (port, 443), &[7; 100]);
    for port in 0..u16::try_from(MAX_WAITING + 8).unwrap() {
        w.app_sends(datagram(43000 + port));
    }
    for _ in 0..MAX_WAITING {
        w.on_wire().await;
    }
    w.nothing_on_wire().await;
    let one = u64::try_from(datagram(43000).len()).unwrap();
    let waited = u64::try_from(MAX_WAITING).unwrap();
    assert_eq!(w.flows.client_traffic(), [GatewayTraffic { gateway: node(2), sent: one * waited, received: 0 }]);

    let mut w = world_internet(map, &[], Duration::from_millis(50), None, client_of(node(2)));
    w.net.0.refuse.lock().unwrap().insert(node(2));
    for port in 0..4 {
        w.app_sends(datagram(43000 + port));
    }
    w.nothing_on_wire().await;
    assert_eq!(w.flows.client_traffic(), [GatewayTraffic { gateway: node(2), sent: 0, received: 0 }], "建连失败，排着的包没有发出去");
}

#[tokio::test]
async fn draining_the_gateway_separates_peers_and_charges_only_forwarded_packets() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false), peer(3, false, false)]), &[]);
    map.me.exit = Some(i3t_model::netmap::ExitRole::default());
    map.internet.clients = vec![node(2), node(3)];
    let ready = Readiness::default();
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    // 请求和回包分开记：出口的流量按这个分两个方向。
    let charged = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let bytes = Arc::clone(&charged);
    let charge = Arc::new(move |leg: Leg, len| {
        bytes[usize::from(leg == Leg::Reply)].fetch_add(len, Ordering::Relaxed);
        true
    });
    let mode = InternetMode::Gateway { ready, charge, connect: Arc::new(|_, _| true) };
    let mut w = world_internet(map.clone(), &[2, 3], Duration::ZERO, None, mode);
    let remote = [11, 22, 33, 44];
    let query = udp(B, remote, (43000, 443), b"hello");
    let syn = tcp(B, remote, (43000, 443), 0x02);
    w.peer_sends(2, internet_frame(&query));
    w.peer_sends(2, internet_frame(&syn));
    assert_eq!(w.kernel_gets().await, query);
    assert_eq!(w.kernel_gets().await, syn);
    assert_eq!(w.flows.active(), 0, "还没有回包的请求不让更新等");
    let answer = udp(remote, B, (443, 43000), b"answer");
    let accepted = tcp(remote, B, (443, 43000), 0x12);
    for reply in [&answer, &accepted] {
        w.app_sends(reply.clone());
        assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(reply)));
    }
    assert_eq!(w.flows.active(), 2);
    w.flows.set_draining(true);
    w.peer_sends(3, internet_frame(&udp(C, remote, (43000, 443), b"other")));
    w.peer_sends(2, internet_frame(&tcp(B, remote, (43001, 443), 0x02)));
    w.peer_sends(2, internet_frame(&query));
    assert_eq!(w.kernel_gets().await, query);
    // 排空时已有的流照常收发：回包也照转。
    w.app_sends(answer.clone());
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&answer)));
    let [requests, replies] = &*charged;
    assert_eq!(requests.load(Ordering::Relaxed), query.len() * 2 + syn.len());
    assert_eq!(replies.load(Ordering::Relaxed), answer.len() * 2 + accepted.len());
    let rst = tcp(remote, B, (443, 43000), 0x04);
    w.app_sends(rst.clone());
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&rst)));
    assert_eq!(w.flows.active(), 1);
    map.internet.clients.clear();
    w.netmap.send_replace(Arc::new(map));
    tokio::time::timeout(SOON, async {
        while w.flows.active() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("即使没有后续报文，撤权的流也不再阻碍更新");
}

#[tokio::test]
async fn internet_only_accepts_replies_for_the_selected_gateway_and_live_flow() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false), peer(3, false, false)]), &[]);
    map.internet.gateways = vec![node(2), node(3)];
    let mut w = world_internet(map.clone(), &[2, 3], Duration::ZERO, Some(NODE_PORT), client_of(node(2)));
    let remote = [11, 22, 33, 44];
    let out = tcp(ME, remote, (43000, 443), 0x02);
    let reply = tcp(remote, ME, (443, 43000), 0x12);
    w.peer_sends(2, internet_frame(&reply));
    w.nothing_to_kernel().await;
    w.app_sends(out.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&out))));
    w.peer_sends(3, internet_frame(&reply));
    w.peer_sends(2, whole(&reply));
    w.peer_sends(2, internet_frame(&tcp(remote, ME, (443, 43001), 0x12)));
    w.peer_sends(2, internet_frame(&tcp(remote, ME, (443, 43000), 0x02)));
    w.peer_sends(2, internet_frame(&reply));
    assert_eq!(w.kernel_gets().await, reply);
    w.nothing_to_kernel().await;
    map.internet.gateways.clear();
    w.netmap.send_replace(Arc::new(map.clone()));
    w.peer_sends(2, internet_frame(&reply));
    w.app_sends(out);
    w.nothing_to_kernel().await;
    w.nothing_on_wire().await;
    map.internet.gateways.push(node(2));
    w.netmap.send_replace(Arc::new(map));
    w.peer_sends(2, internet_frame(&reply));
    w.nothing_to_kernel().await;
}

/// 网关暂时报告没装虚拟网卡（例如它在重装网卡）不算撤权：这段时间收发不了，恢复之后原来的连接接着用，
/// 不用等本机再发一个包把流重新记上。
#[tokio::test]
async fn a_gateway_briefly_without_its_adapter_keeps_the_flows() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut w = world_internet(map.clone(), &[2], Duration::ZERO, Some(NODE_PORT), client_of(node(2)));
    let remote = [11, 22, 33, 44];
    let out = tcp(ME, remote, (43000, 443), 0x02);
    let reply = tcp(remote, ME, (443, 43000), 0x12);
    w.app_sends(out.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&out))));
    map.no_vnet = vec![node(2)];
    w.netmap.send_replace(Arc::new(map.clone()));
    w.peer_sends(2, internet_frame(&reply));
    w.nothing_to_kernel().await;
    map.no_vnet.clear();
    w.netmap.send_replace(Arc::new(map));
    w.peer_sends(2, internet_frame(&reply));
    assert_eq!(w.kernel_gets().await, reply);
}

#[tokio::test]
async fn gateway_rejects_spoofed_sources_lan_and_ungranted_or_revoked_peers() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false), peer(3, true, true)]), &[]);
    map.me.exit = Some(i3t_model::netmap::ExitRole { ports: Some(vec![443]), ..Default::default() });
    map.internet.clients = vec![node(2)];
    let ready = super::Readiness::default();
    ready.set(Some(wan([Ipv4Addr::new(11, 0, 0, 10)])));
    let mode = InternetMode::Gateway { ready: ready.clone(), charge: Arc::new(|_, _| true), connect: Arc::new(|_, _| true) };
    let mut w = world_internet(map.clone(), &[2, 3], Duration::ZERO, Some(NODE_PORT), mode);
    let remote = [11, 22, 33, 44];
    let query = udp(B, remote, (43000, 443), b"hello");
    w.peer_sends(2, whole(&query));
    w.peer_sends(2, whole(&tcp(B, ME, (43000, 443), 0x10)));
    w.peer_sends(2, internet_frame(&udp(C, remote, (43000, 443), b"spoof")));
    w.peer_sends(3, internet_frame(&udp(C, remote, (43000, 443), b"no")));
    w.peer_sends(2, internet_frame(&udp(B, remote, (43000, 53), b"no")));
    for dest in [C, [11, 0, 0, 10], [169, 254, 169, 254], [192, 168, 1, 1], [127, 0, 0, 1]] {
        w.peer_sends(2, internet_frame(&tcp(B, dest, (43000, 443), 0x02)));
    }
    w.peer_sends(2, internet_frame(&query));
    assert_eq!(w.kernel_gets().await, query);
    w.nothing_to_kernel().await;
    // 对账说暂时不能转发（上游断了）：一个也不转。恢复后接着转；本机地址换了马上按新的拒绝，不用重装网卡。
    ready.set(None);
    w.peer_sends(2, internet_frame(&query));
    w.nothing_to_kernel().await;
    ready.set(Some(wan([Ipv4Addr::new(11, 0, 0, 10), Ipv4Addr::from(remote)])));
    w.peer_sends(2, internet_frame(&query));
    w.nothing_to_kernel().await;
    ready.set(Some(wan([Ipv4Addr::new(11, 0, 0, 10)])));
    w.peer_sends(2, internet_frame(&query));
    assert_eq!(w.kernel_gets().await, query);
    map.internet.clients.clear();
    w.netmap.send_replace(Arc::new(map));
    w.peer_sends(2, internet_frame(&query));
    w.nothing_to_kernel().await;
}

/// 网关暂停时回包也不发回入口（也不计费）；流表留着，恢复后原来的连接接着回。
#[tokio::test]
async fn a_paused_gateway_holds_the_replies_too() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.me.exit = Some(i3t_model::netmap::ExitRole::default());
    map.internet.clients = vec![node(2)];
    let ready = super::Readiness::default();
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    let charged = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let charge = {
        let charged = Arc::clone(&charged);
        Arc::new(move |_: Leg, len| {
            charged.fetch_add(len, std::sync::atomic::Ordering::Relaxed);
            true
        })
    };
    let mode = InternetMode::Gateway { ready: ready.clone(), charge, connect: Arc::new(|_, _| true) };
    let mut w = world_internet(map, &[2], Duration::ZERO, Some(NODE_PORT), mode);
    let remote = [11, 22, 33, 44];
    let query = udp(B, remote, (43000, 443), b"hello");
    w.peer_sends(2, internet_frame(&query));
    assert_eq!(w.kernel_gets().await, query);
    let reply = udp(remote, B, (443, 43000), b"world");
    w.app_sends(reply.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&reply))));
    ready.set(None);
    let before = charged.load(std::sync::atomic::Ordering::Relaxed);
    w.app_sends(reply.clone());
    w.nothing_on_wire().await;
    assert_eq!(charged.load(std::sync::atomic::Ordering::Relaxed), before, "没发出去的回包不计费");
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    w.app_sends(reply.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&reply))));
}

/// 网关的内核自己发给客户端的 ICMP 差错（转发时路径 MTU 不够）：源是网关的虚拟 IP，按它引用的包认作经出口的流，
/// 发给客户端；客户端只收所选网关的虚拟 IP 发来的、关于一条活着的流的这种差错。以前两端都把它当组网的包，路径 MTU
/// 探测断掉。
#[tokio::test]
async fn the_gateways_own_icmp_errors_reach_the_client() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false), peer(3, false, false)]), &[]);
    map.me.exit = Some(i3t_model::netmap::ExitRole::default());
    map.internet.clients = vec![node(2)];
    let ready = super::Readiness::default();
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    let mode = InternetMode::Gateway { ready, charge: Arc::new(|_, _| true), connect: Arc::new(|_, _| true) };
    let mut gateway = world_internet(map, &[2, 3], Duration::ZERO, Some(NODE_PORT), mode);
    let remote = [11, 22, 33, 44];
    let request = udp(B, remote, (43000, 443), &[7; 1100]);
    gateway.peer_sends(2, internet_frame(&request));
    assert_eq!(gateway.kernel_gets().await, request);
    let too_big = icmp_error(ME, B, 3, 4, &request[..28]);
    gateway.app_sends(too_big.clone());
    assert_eq!(gateway.on_wire().await, (node(2), Bytes::from(internet_frame(&too_big))));
    // 引用的是客户端在覆盖网里发的包、或者别的节点发的包：不是经出口的流，不走这条路。
    for quoted in [udp(B, C, (43000, 443), b"x"), udp(C, remote, (43000, 443), b"x")] {
        gateway.app_sends(icmp_error(ME, B, 3, 4, &quoted[..28]));
        gateway.nothing_on_wire().await;
    }

    let mut map = netmap(&serde_json::json!([peer(2, false, false), peer(3, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut client = world_internet(map, &[2, 3], Duration::ZERO, Some(NODE_PORT), client_of(node(2)));
    let out = udp(ME, remote, (43000, 443), &[7; 1100]);
    client.app_sends(out.clone());
    assert_eq!(client.on_wire().await, (node(2), Bytes::from(internet_frame(&out))));
    let from_gateway = icmp_error(B, ME, 3, 4, &out[..28]);
    client.peer_sends(2, internet_frame(&from_gateway));
    assert_eq!(client.kernel_gets().await, from_gateway);
    let from_router = icmp_error([11, 0, 0, 9], ME, 11, 0, &out[..28]);
    client.peer_sends(2, internet_frame(&from_router));
    assert_eq!(client.kernel_gets().await, from_router, "公网上的路由器发的照收");
    // 覆盖网里别的地址冒充、关于一条没有的流的：不收。
    client.peer_sends(2, internet_frame(&icmp_error(C, ME, 3, 4, &out[..28])));
    client.peer_sends(2, internet_frame(&icmp_error(B, ME, 3, 4, &udp(ME, remote, (43001, 443), b"x")[..28])));
    client.nothing_to_kernel().await;
}

/// 网关暂停之前已经排着等建连的回包，建连之后也不发。
#[tokio::test]
async fn a_paused_gateway_drops_the_replies_waiting_for_a_connection() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.me.exit = Some(i3t_model::netmap::ExitRole::default());
    map.internet.clients = vec![node(2)];
    let ready = super::Readiness::default();
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    let mode = InternetMode::Gateway { ready: ready.clone(), charge: Arc::new(|_, _| true), connect: Arc::new(|_, _| true) };
    let mut w = world_internet(map, &[], Duration::from_millis(200), Some(NODE_PORT), mode);
    let remote = [11, 22, 33, 44];
    let query = udp(B, remote, (43000, 443), b"hello");
    w.peer_sends(2, internet_frame(&query));
    assert_eq!(w.kernel_gets().await, query);
    let reply = udp(remote, B, (443, 43000), b"world");
    w.app_sends(reply.clone());
    // 等引擎把回包放进等待队列，再暂停。
    tokio::time::sleep(Duration::from_millis(50)).await;
    ready.set(None);
    tokio::time::sleep(Duration::from_millis(250)).await;
    w.nothing_on_wire().await;
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    w.app_sends(reply.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&reply))));
}

/// 客户端这一端没就绪（巡检没确认，或者系统里的放行收回失败）时两个方向都不经网关；流表留着，就绪之后原来的连接接着用。
#[tokio::test]
async fn a_client_whose_gate_is_closed_neither_sends_nor_takes() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let ready = super::Gate::default();
    let mode = InternetMode::Client { gateway: node(2), ready: ready.clone() };
    let mut w = world_internet(map, &[2], Duration::ZERO, Some(NODE_PORT), mode);
    let remote = [11, 22, 33, 44];
    let out = tcp(ME, remote, (43000, 443), 0x02);
    let reply = tcp(remote, ME, (443, 43000), 0x12);
    w.app_sends(out.clone());
    w.nothing_on_wire().await;
    assert!(ready.set(true));
    w.app_sends(out.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&out))));
    assert!(ready.set(false));
    w.peer_sends(2, internet_frame(&reply));
    w.nothing_to_kernel().await;
    w.app_sends(out);
    w.nothing_on_wire().await;
    ready.set(true);
    w.peer_sends(2, internet_frame(&reply));
    assert_eq!(w.kernel_gets().await, reply);
}

/// 合着 `packets` 的一帧。
fn bundle(packets: &[&[u8]]) -> Vec<u8> {
    let mut frame = Vec::new();
    PacketHeader::Bundle.encode(&mut frame);
    for packet in packets {
        Bundled::push(&mut frame, packet).unwrap();
    }
    frame
}

/// 一个"不可达"的 ICMP 包的类型、代码和它带回来的原包的开头。
fn icmp_answer(packet: &[u8]) -> (u8, u8, Vec<u8>) {
    let ip = Ipv4::parse(packet).unwrap();
    let payload = ip.payload();
    (payload[0], payload[1], payload[8..].to_vec())
}

#[tokio::test]
async fn packets_already_waiting_on_the_device_are_handed_down_together_and_then_flushed() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 引擎还没有轮到跑，五个包已经都在网卡上了。
    for _ in 0..5 {
        world.app_sends(icmp(ME, B, 8));
    }
    for _ in 0..5 {
        world.on_wire().await;
    }
    let flushed = || world.net.0.flushed_at.lock().unwrap().clone();
    let deadline = tokio::time::Instant::now() + SOON;
    while flushed().last() != Some(&5) {
        assert!(tokio::time::Instant::now() < deadline, "交下去的包一直没有被发掉：{:?}", flushed());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(flushed(), [5], "五个现成的包一口气交下去，然后发一次，不是每个包发一次");
    let waits = world.device.waits.load(Ordering::Relaxed);
    assert!(waits <= 2, "只等两次：开头等到第一个包，取完现成的之后等下一个。中间和末尾不为了看一眼就开始等：{waits} 次");
}

#[tokio::test]
async fn packets_handed_down_are_sent_before_the_engine_stops_to_answer_one_it_cannot_deliver() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 同一阵里三个包：给 b 的，给一个不存在的节点的（要往网卡里写一个"不可达"，那可能要等），又一个给 b 的。
    world.app_sends(icmp(ME, B, 8));
    world.app_sends(tcp(ME, [10, 66, 0, 9], (40000, 22), 0x02));
    world.app_sends(icmp(ME, B, 8));
    world.kernel_gets().await;
    for _ in 0..2 {
        world.on_wire().await;
    }
    assert_eq!(world.net.0.flushed_at.lock().unwrap().clone(), [2], "给 b 的两个包一起交下去，发一次");
    assert_eq!(world.device.flushes_before_write.lock().unwrap().clone(), [1], "它们发出去了，才去往网卡里写不可达");
}

/// 让引擎把手上的事做完：时间不走，只让出执行权。让得够多，到点的定时器也轮得到（运行时隔几十步才看一次定时器）。
async fn settle() {
    for _ in 0..300 {
        tokio::task::yield_now().await;
    }
}

/// 发给 b 的一个小包，内容各不相同。
fn small(fill: u8) -> Vec<u8> {
    udp(ME, B, (40000, 53), &[fill; 20])
}

/// 发给 b 的一个大包（超过合包的上限）。
fn large(fill: u8) -> Vec<u8> {
    udp(ME, B, (40000, 53), &[fill; 600])
}

fn bundling_world(capacity: usize) -> World {
    let world = world(netmap(&serde_json::json!([peer(2, true, true), peer(3, true, true)]), &[]), &[2, 3], Duration::ZERO);
    world.net.0.bundle.store(capacity, Ordering::Relaxed);
    world
}

#[tokio::test]
async fn small_packets_read_in_one_round_leave_in_one_frame_at_once() {
    let mut world = bundling_world(1200);
    // 引擎还没有轮到跑，这些已经都在网卡上了：五个给 b 的小包，一个给 c 的。
    let to_c = icmp(ME, C, 8);
    for packet in [small(1), small(2), small(3), small(4), small(5), to_c.clone()] {
        world.app_sends(packet);
    }
    let frames = [world.on_wire().await, world.on_wire().await];
    world.nothing_on_wire().await;
    let all: Vec<Vec<u8>> = (1..=5).map(small).collect();
    let all: Vec<&[u8]> = all.iter().map(Vec::as_slice).collect();
    assert!(frames.contains(&(node(2), bundle(&all).into())), "给 b 的五个合成一帧：{frames:?}");
    assert!(frames.contains(&(node(3), whole(&to_c).into())), "给 c 的只有一个：就是普通的一帧");
    assert_eq!(world.snapshot().sent_packets, 6, "按包数算，不按帧数");
    assert_eq!(world.net.0.flushed_at.lock().unwrap().clone(), [2], "这一轮读完就发，不等");
}

#[tokio::test]
async fn a_large_packet_does_not_overtake_the_small_ones_that_came_before_it() {
    let mut world = bundling_world(1200);
    for packet in [small(1), small(2), large(3), small(4), small(5)] {
        world.app_sends(packet);
    }
    assert_eq!(world.on_wire().await.1, bundle(&[&small(1), &small(2)]), "大包之前的两个小包合成一帧，先走");
    assert_eq!(world.on_wire().await.1, whole(&large(3)), "大包不合，也不等");
    assert_eq!(world.on_wire().await.1, bundle(&[&small(4), &small(5)]), "之后的两个另成一帧");
    world.nothing_on_wire().await;
    assert_eq!(world.snapshot().sent_packets, 5);
}

#[tokio::test]
async fn nothing_is_bundled_with_the_switch_off_or_for_a_peer_that_does_not_understand() {
    // 对端不认识合在一起的帧。
    let mut world = bundling_world(0);
    for fill in 1..=3 {
        world.app_sends(small(fill));
    }
    for fill in 1..=3 {
        assert_eq!(world.on_wire().await, (node(2), whole(&small(fill)).into()));
    }

    // 网络的开关关着。
    let mut map = serde_json::to_value(netmap(&serde_json::json!([peer(2, true, true)]), &[])).unwrap();
    map["network"]["bundle_small_packets"] = false.into();
    let mut world = self::world(serde_json::from_value(map).unwrap(), &[2], Duration::ZERO);
    world.net.0.bundle.store(1200, Ordering::Relaxed);
    for fill in 1..=3 {
        world.app_sends(small(fill));
    }
    for fill in 1..=3 {
        assert_eq!(world.on_wire().await, (node(2), whole(&small(fill)).into()));
    }
    world.nothing_on_wire().await;
}

#[tokio::test(start_paused = true)]
async fn small_packets_that_come_thick_wait_a_millisecond_for_company_and_sparse_ones_never_wait() {
    let mut world = bundling_world(1200);
    let step = Duration::from_micros(400);
    // 稀的：到了就走。
    world.app_sends(small(1));
    settle().await;
    assert_eq!(world.wire.try_recv().unwrap(), (node(2), whole(&small(1)).into()));

    // 0.4 毫秒之后又来一个：来得密，攒着。再过 0.4 毫秒又一个，放进同一帧。
    tokio::time::advance(step).await;
    world.app_sends(small(2));
    settle().await;
    assert!(world.wire.try_recv().is_err(), "离上一个小包不到两毫秒：等一会儿");
    tokio::time::advance(step).await;
    world.app_sends(small(3));
    settle().await;
    assert!(world.wire.try_recv().is_err());
    // 从攒下第一个算起一毫秒多一点（定时器的刻度是一毫秒，往上取整）：两个一起走。
    tokio::time::advance(Duration::from_millis(2)).await;
    settle().await;
    assert_eq!(world.wire.try_recv().unwrap(), (node(2), bundle(&[&small(2), &small(3)]).into()));

    // 离上一个小包已经两毫秒了：又算稀的，到了就走。
    world.app_sends(small(4));
    settle().await;
    assert_eq!(world.wire.try_recv().unwrap(), (node(2), whole(&small(4)).into()));

    // 攒着的时候来了大包：攒着的先走，大包跟上，都不等。
    tokio::time::advance(step).await;
    world.app_sends(small(5));
    settle().await;
    assert!(world.wire.try_recv().is_err());
    world.app_sends(large(6));
    settle().await;
    assert_eq!(world.wire.try_recv().unwrap(), (node(2), whole(&small(5)).into()));
    assert_eq!(world.wire.try_recv().unwrap(), (node(2), whole(&large(6)).into()));

    // 隔了很久的小包又是到了就走。
    tokio::time::advance(Duration::from_millis(50)).await;
    world.app_sends(small(7));
    settle().await;
    assert_eq!(world.wire.try_recv().unwrap(), (node(2), whole(&small(7)).into()));
    assert_eq!(world.snapshot().sent_packets, 7);
}

#[tokio::test]
async fn a_bundle_the_connection_cannot_take_is_sent_packet_by_packet() {
    // 连接层说一帧能到 1200 字节，真去发的时候上限已经变成了 150（路径上的包长刚变小）：合好的那一帧发不了。
    let mut world = bundling_world(1200);
    world.net.0.max.store(150, Ordering::Relaxed);
    for fill in 1..=3 {
        world.app_sends(small(fill));
    }
    for fill in 1..=3 {
        assert_eq!(world.on_wire().await, (node(2), whole(&small(fill)).into()), "里面的包各走各的，一个不少");
    }
    world.nothing_on_wire().await;
    assert_eq!(world.snapshot().sent_packets, 3);
}

#[tokio::test]
async fn a_packet_to_a_connected_peer_goes_out_as_one_frame_and_a_reply_comes_in() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    let ping = icmp(ME, B, 8);
    world.app_sends(ping.clone());
    let (to, frame) = world.on_wire().await;
    assert_eq!((to, &frame[..]), (node(2), &whole(&ping)[..]), "一个包一个帧：头一个字节，后面原样");

    let reply = icmp(B, ME, 0);
    world.peer_sends(2, whole(&reply));
    assert_eq!(world.kernel_gets().await, reply, "原样写进网卡");
    let traffic = world.snapshot();
    assert_eq!((traffic.sent_packets, traffic.received_packets), (1, 1));
    assert_eq!((traffic.sent_bytes, traffic.received_bytes), (u64::try_from(ping.len()).unwrap(), u64::try_from(reply.len()).unwrap()));
    assert_eq!(traffic.dropped, VnetDrops::default());
}

#[tokio::test]
async fn packets_to_no_node_or_to_a_node_without_a_nic_are_answered_unreachable_at_once() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true), peer(3, true, true)]), &[3]), &[2, 3], Duration::ZERO);
    let syn = tcp(ME, [10, 66, 0, 9], (40000, 22), 0x02);
    world.app_sends(syn.clone());
    let answer = world.kernel_gets().await;
    let ip = Ipv4::parse(&answer).unwrap();
    assert_eq!((ip.source(), ip.destination()), (Ipv4Addr::new(10, 66, 0, 9), Ipv4Addr::from(ME)), "像是那台主机说的");
    assert_eq!(icmp_answer(&answer), (3, 1, syn.clone()), "主机不可达，带回原包");

    world.app_sends(icmp(ME, C, 8));
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 1, "对端没有网卡");
    world.nothing_on_wire().await;
    assert_eq!(world.snapshot().dropped.unreachable, 2);

    // 组播、广播、不在地址段里的包都不发，组播和广播也不回。
    world.app_sends(udp(ME, [224, 0, 0, 251], (5353, 5353), b"mdns"));
    world.app_sends(udp(ME, [10, 66, 255, 255], (1, 2), b"broadcast"));
    world.nothing_to_kernel().await;
    world.nothing_on_wire().await;
}

#[tokio::test]
async fn new_conversations_to_a_peer_we_may_not_reach_fail_early_but_everything_else_goes() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, false)]), &[]), &[2], Duration::ZERO);
    world.app_sends(tcp(ME, B, (40000, 22), 0x02));
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 13, "被管理员禁止");
    world.app_sends(icmp(ME, B, 8));
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 13);
    // 它可以访问本节点：本节点回它的包照发。
    let syn_ack = tcp(ME, B, (22, 40000), 0x12);
    world.app_sends(syn_ack.clone());
    assert_eq!(&world.on_wire().await.1[1..], &syn_ack[..]);
    let udp_reply = udp(ME, B, (53, 5000), b"answer");
    world.app_sends(udp_reply.clone());
    assert_eq!(&world.on_wire().await.1[1..], &udp_reply[..]);
    assert_eq!(world.snapshot().dropped.not_allowed, 2);
}

#[tokio::test]
async fn packets_sent_while_the_connection_comes_up_are_kept_and_go_out_in_order() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[], Duration::from_millis(200));
    let first: Vec<Vec<u8>> = (0..3u16).map(|seq| udp(ME, B, (5000, 7), &seq.to_be_bytes())).collect();
    for packet in &first {
        world.app_sends(packet.clone());
    }
    for packet in &first {
        let (to, frame) = world.on_wire().await;
        assert_eq!((to, &frame[1..]), (node(2), &packet[..]), "第一个包没有丢，先后不变");
    }
    assert_eq!(world.snapshot().sent_packets, 3);
}

#[tokio::test]
async fn a_peer_that_cannot_be_reached_gets_its_waiting_packets_answered_and_later_ones_at_once() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[], Duration::from_millis(100));
    world.net.0.refuse.lock().unwrap().insert(node(2));
    let syn = tcp(ME, B, (40000, 22), 0x02);
    world.app_sends(syn.clone());
    world.app_sends(icmp(ME, B, 8));
    assert_eq!(icmp_answer(&world.kernel_gets().await), (3, 1, syn), "排着的包在建不起来之后回不可达");
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 1);
    let started = Instant::now();
    world.app_sends(icmp(ME, B, 8));
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 1);
    assert!(started.elapsed() < Duration::from_millis(80), "之后的包当场回，不再去建：{:?}", started.elapsed());
    world.nothing_on_wire().await;
}

#[tokio::test]
async fn a_packet_too_large_for_the_connection_goes_as_two_pieces_and_pieces_are_put_back_together() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    world.net.0.max.store(1162, Ordering::Relaxed);
    let big = udp(ME, B, (5000, 7), &[0x5a; 1252]);
    assert_eq!(big.len(), 1280);
    world.app_sends(big.clone());
    let (_, first) = world.on_wire().await;
    let (_, second) = world.on_wire().await;
    assert_eq!(first.len(), 1162);
    let mut rebuilt = Vec::new();
    for frame in [&first, &second] {
        let (header, piece) = PacketHeader::decode(frame).unwrap();
        assert!(matches!(header, PacketHeader::Piece(Fragment { count: 2, .. })));
        rebuilt.extend_from_slice(piece);
    }
    assert_eq!(rebuilt, big);
    assert_eq!(world.snapshot().sent_packets, 1, "一个包算一个");

    // 对端切过来的两片，后一片先到。
    let reply = udp(B, ME, (7, 5000), &[0xa5; 1252]);
    let pieces: Vec<Vec<u8>> = PacketPieces::split(9, &reply, 1162).unwrap().collect();
    world.peer_sends(2, pieces[1].clone());
    world.peer_sends(2, pieces[0].clone());
    assert_eq!(world.kernel_gets().await, reply);
}

#[tokio::test]
async fn packets_that_arrive_in_one_frame_are_written_one_by_one_in_order_and_each_is_judged_on_its_own() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true), peer(3, true, true)]), &[]), &[], Duration::ZERO);
    let (first, second, third) = (icmp(B, ME, 8), tcp(B, ME, (40000, 22), 0x10), icmp(B, ME, 0));
    world.peer_sends(2, bundle(&[&first, &second, &third]));
    for expected in [&first, &second, &third] {
        assert_eq!(&world.kernel_gets().await, expected);
    }
    let traffic = world.snapshot();
    assert_eq!(traffic.received_packets, 3, "按里面的包数算，不按帧数");
    assert_eq!(traffic.dropped, VnetDrops::default());

    // 中间夹着一个冒充别的节点的、一个不是发给本节点的：只丢这两个。
    world.peer_sends(2, bundle(&[&first, &icmp(C, ME, 8), &icmp(B, [10, 66, 0, 7], 8), &third]));
    assert_eq!(world.kernel_gets().await, first);
    assert_eq!(world.kernel_gets().await, third);
    let dropped = world.snapshot().dropped;
    assert_eq!((dropped.bad_source, dropped.bad_destination, dropped.malformed), (1, 1, 0), "{dropped:?}");

    // 帧本身坏了（最后一个包被截短了）：坏的地方之前的照收，坏的记一次。
    let mut cut = bundle(&[&first, &second]);
    cut.truncate(cut.len() - 3);
    world.peer_sends(2, cut);
    assert_eq!(world.kernel_gets().await, first);
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.malformed, 1);
}

#[tokio::test]
async fn packets_let_in_from_frames_that_came_together_reach_the_device_as_one_batch() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true), peer(3, true, true)]), &[]), &[], Duration::ZERO);
    let data = |fill: u8, len: usize| udp(B, ME, (53, 40000), &vec![fill; len]);
    // 引擎还没有轮到跑，四帧已经都到了：一个整包，一个冒充别的节点的，合着两个小包的一帧，又一个整包。
    world.peer_sends(2, whole(&data(1, 600)));
    world.peer_sends(2, whole(&udp(C, ME, (53, 40000), &[9; 600])));
    world.peer_sends(2, bundle(&[&data(2, 20), &data(3, 20)]));
    world.peer_sends(2, whole(&data(4, 600)));
    for (fill, len) in [(1, 600), (2, 20), (3, 20), (4, 600)] {
        assert_eq!(world.kernel_gets().await, data(fill, len), "顺序不变");
    }
    assert_eq!(world.device.batches.lock().unwrap().clone(), [4], "核对完了一起交给网卡，不是到一帧写一帧");
    let traffic = world.snapshot();
    assert_eq!((traffic.received_packets, traffic.dropped.bad_source), (4, 1), "冒充的那个不在里面");
    assert_eq!(traffic.received_bytes, u64::try_from(2 * data(1, 600).len() + 2 * data(2, 20).len()).unwrap());

    // 后来才到的一帧自己一批：不为了凑一批等它。
    world.peer_sends(2, whole(&data(5, 600)));
    assert_eq!(world.kernel_gets().await, data(5, 600));
    assert_eq!(world.device.batches.lock().unwrap().clone(), [4, 1]);
}

#[tokio::test]
async fn packets_the_device_does_not_take_are_counted_as_dropped_and_the_others_as_received() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[], Duration::ZERO);
    let (taken, refused) = (udp(B, ME, (53, 40000), &[1; 100]), udp(B, ME, (53, 40000), &[2; 300]));
    world.device.unwritable.store(refused.len(), Ordering::Relaxed);
    for packet in [&taken, &refused, &refused, &taken] {
        world.peer_sends(2, whole(packet));
    }
    for _ in 0..2 {
        assert_eq!(world.kernel_gets().await, taken);
    }
    world.nothing_to_kernel().await;
    let traffic = world.snapshot();
    assert_eq!((traffic.received_packets, traffic.dropped.malformed), (2, 2), "{traffic:?}");
    assert_eq!(traffic.received_bytes, u64::try_from(2 * taken.len()).unwrap());
}

#[tokio::test]
async fn packets_from_a_peer_must_carry_its_own_address_and_ours() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true), peer(3, true, true)]), &[]), &[], Duration::ZERO);
    world.peer_sends(2, whole(&icmp(C, ME, 8)));
    world.peer_sends(2, whole(&icmp(B, [10, 66, 0, 7], 8)));
    world.peer_sends(2, whole(&icmp(B, [192, 168, 1, 5], 8)));
    world.peer_sends(9, whole(&icmp([10, 66, 0, 9], ME, 8)));
    world.peer_sends(2, vec![0x04, 0x60, 0, 0]);
    world.peer_sends(2, vec![0x05, 0x45]);
    world.nothing_to_kernel().await;
    let dropped = world.snapshot().dropped;
    assert_eq!((dropped.bad_source, dropped.bad_destination, dropped.malformed), (2, 2, 2), "{dropped:?}");
    let good = icmp(B, ME, 8);
    world.peer_sends(2, whole(&good));
    assert_eq!(world.kernel_gets().await, good, "对的照常进来");
    // 本机发出、来源不是本节点的虚拟 IP 的（经这台机器转发的别人的包）不发。
    world.app_sends(icmp([192, 168, 1, 9], B, 8));
    world.nothing_on_wire().await;
    assert_eq!(world.snapshot().dropped.bad_source, 3);
}

#[tokio::test]
async fn a_peer_that_may_not_reach_us_gets_only_answers_in() {
    let mut world = world(netmap(&serde_json::json!([peer(2, false, true)]), &[]), &[2], Duration::ZERO);
    world.peer_sends(2, whole(&tcp(B, ME, (40000, 22), 0x02)));
    world.peer_sends(2, whole(&icmp(B, ME, 8)));
    world.peer_sends(2, whole(&udp(B, ME, (53, 5000), b"unasked")));
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.not_allowed, 3);

    // 本节点先发了：回包进来。
    let query = udp(ME, B, (5000, 53), b"query");
    world.app_sends(query);
    world.on_wire().await;
    let answer = udp(B, ME, (53, 5000), b"answer");
    world.peer_sends(2, whole(&answer));
    assert_eq!(world.kernel_gets().await, answer);
    let syn_ack = tcp(B, ME, (22, 40000), 0x12);
    world.peer_sends(2, whole(&syn_ack));
    assert_eq!(world.kernel_gets().await, syn_ack);
    let pong = icmp(B, ME, 0);
    world.peer_sends(2, whole(&pong));
    assert_eq!(world.kernel_gets().await, pong);
}

#[tokio::test]
async fn the_engine_follows_the_netmap_and_stops_when_the_device_fails() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2, 3], Duration::ZERO);
    world.app_sends(icmp(ME, C, 8));
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 1, "还不是节点");
    let mut next = netmap(&serde_json::json!([peer(2, true, true), peer(3, true, true)]), &[]);
    next.version = 2;
    world.netmap.send_replace(Arc::new(next));
    world.app_sends(icmp(ME, C, 8));
    assert_eq!(world.on_wire().await.0, node(3), "netmap 换了：它成了节点");

    world.app.send(Err(io::Error::other("网卡没了"))).unwrap();
    let stopped = tokio::time::timeout(SOON, world.engine).await.unwrap().unwrap();
    assert!(matches!(stopped, Stopped::Device(_)), "{stopped:?}");
}

#[tokio::test]
async fn something_read_from_the_device_that_is_not_a_packet_is_counted_and_reading_goes_on() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 网卡说它读到的东西切不成包、已经丢了：这不是网卡坏了。前后的包照常走。
    world.app_sends(icmp(ME, B, 8));
    world.app.send(Err(io::Error::new(io::ErrorKind::InvalidData, "切出来的包太多"))).unwrap();
    world.app_sends(icmp(ME, B, 8));
    for _ in 0..2 {
        world.on_wire().await;
    }
    assert_eq!(world.snapshot().dropped.malformed, 1);
    assert!(!world.engine.is_finished(), "引擎还在搬包");
}

#[tokio::test]
async fn ip_fragments_go_in_together_once_complete_and_never_alone() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    let big = udp(B, ME, (7, 5000), &[0x5a; 3000]);
    let pieces = split(&big, 41, 1232);
    assert_eq!(pieces.len(), 3);
    world.peer_sends(2, whole(&pieces[1]));
    world.peer_sends(2, whole(&pieces[2]));
    world.nothing_to_kernel().await;
    world.peer_sends(2, whole(&pieces[0]));
    for piece in &pieces {
        assert_eq!(&world.kernel_gets().await, piece, "齐了才写进网卡，按先后，第一片在前");
    }
    assert_eq!(world.snapshot().received_packets, 3);

    // 只有后面的片，第一片一直不来：一片也不写进网卡（不占内核的拼片缓存）。
    let orphan = split(&udp(B, ME, (7, 5000), &[1; 3000]), 42, 1232);
    world.peer_sends(2, whole(&orphan[1]));
    world.peer_sends(2, whole(&orphan[2]));
    world.nothing_to_kernel().await;
    // 重叠的片整个扔掉。
    let mut overlap = big[..20 + 1232].to_vec();
    overlap[2..4].copy_from_slice(&1252u16.to_be_bytes());
    world.peer_sends(2, whole(&pieces[0]));
    world.peer_sends(2, whole(&refragment(overlap, 41, 8, true)));
    world.peer_sends(2, whole(&pieces[1]));
    world.peer_sends(2, whole(&pieces[2]));
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.malformed, 1, "重叠的那一片");

    // 后一片是内核拼片之前就会扔的（头的校验和不对）：前一片也不交给内核，不然它会留在内核的拼片缓存里。
    let pair = split(&udp(B, ME, (7, 5000), &[2; 1500]), 43, 1232);
    let mut broken = pair[1].clone();
    broken[11] ^= 0xff;
    world.peer_sends(2, whole(&pair[0]));
    world.peer_sends(2, whole(&broken));
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.malformed, 2);
}

#[tokio::test]
async fn a_fragmented_icmp_error_or_redirect_is_dropped_at_its_first_piece() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    let quoted = udp(ME, B, (5000, 53), &[1; 64]);
    let error = split(&icmp_error(B, ME, 3, 3, &quoted), 50, 48);
    let redirect = split(&icmp_error(B, ME, 5, 1, &quoted), 51, 48);
    world.peer_sends(2, whole(&error[0]));
    world.peer_sends(2, whole(&redirect[0]));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let dropped = world.snapshot().dropped;
    assert_eq!((dropped.malformed, dropped.not_allowed), (1, 1), "第一片一到就扔，不等后面的：{dropped:?}");
    for piece in error[1..].iter().chain(&redirect[1..]) {
        world.peer_sends(2, whole(piece));
    }
    world.nothing_to_kernel().await;
}

#[tokio::test]
async fn tcp_fragments_are_dropped_from_every_peer() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true), peer(3, false, true)]), &[]), &[2, 3], Duration::ZERO);
    for (raw, from) in [(2, B), (3, C)] {
        // RFC 1858：第一片 16 个字节、标志 ACK；偏移 8 的一片把标志改成 SYN。
        let ack = tcp(from, ME, (40000, 22), 0x10);
        let mut head = ack[..36].to_vec();
        head[2..4].copy_from_slice(&36u16.to_be_bytes());
        let syn = tcp(from, ME, (40000, 22), 0x02);
        let mut tail: Vec<u8> = syn[..20].iter().chain(&syn[28..]).copied().collect();
        tail[2..4].copy_from_slice(&32u16.to_be_bytes());
        for piece in [refragment(head, 7, 0, true), refragment(tail, 7, 8, false)] {
            assert!(Ipv4::parse(&piece).is_ok_and(|ip| ip.is_fragment()), "是读得懂的片，扔掉它的是“TCP 被切开了”");
            world.peer_sends(raw, whole(&piece));
        }
    }
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.malformed, 4);
}

#[tokio::test]
async fn a_peer_that_may_not_reach_us_gets_in_only_fragmented_answers() {
    let mut world = world(netmap(&serde_json::json!([peer(2, false, true)]), &[]), &[2], Duration::ZERO);
    // 没问过它：切开的 UDP、别的协议，齐了也不放；单独的后面几片更不放。
    let unasked = split(&udp(B, ME, (53, 5000), &[1; 3000]), 1, 1232);
    let gre = split(&packet(47, B, ME, &[2; 3000]), 2, 1232);
    for piece in unasked.iter().chain(&gre) {
        world.peer_sends(2, whole(piece));
    }
    world.peer_sends(2, whole(&refragment(udp(B, ME, (53, 5000), &[3; 100]), 3, 1232, false)));
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.not_allowed, 2, "齐了的两个包按第一片判断，不放");

    world.app_sends(udp(ME, B, (5000, 53), b"query"));
    world.on_wire().await;
    let answer = split(&udp(B, ME, (53, 5000), &[4; 3000]), 4, 1232);
    for piece in &answer {
        world.peer_sends(2, whole(piece));
    }
    for piece in &answer {
        assert_eq!(&world.kernel_gets().await, piece, "本节点问过的：切开的回答进来");
    }
}

#[tokio::test]
async fn an_icmp_error_must_be_about_a_packet_we_sent_to_that_peer() {
    for inbound in [true, false] {
        let mut world = world(netmap(&serde_json::json!([peer(2, inbound, true), peer(3, true, true)]), &[]), &[2, 3], Duration::ZERO);
        let query = udp(ME, B, (5000, 53), b"query");
        world.app_sends(query.clone());
        world.on_wire().await;
        let about = |quoted: &[u8]| icmp_error(B, ME, 3, 4, &quoted[..28]);
        // 对端借差错报文说别的节点、外面的地址：本机的内核会照着改到那里的路径 MTU。
        world.peer_sends(2, whole(&about(&udp(ME, C, (53, 53), b"x"))));
        world.peer_sends(2, whole(&about(&udp(ME, [192, 0, 2, 7], (53, 53), b"x"))));
        world.peer_sends(2, whole(&about(&udp(C, B, (5000, 53), b"x"))));
        world.peer_sends(2, whole(&icmp_error(B, ME, 11, 0, &query[..12])));
        let error = about(&query);
        let pieces = split(&error, 9, 16);
        for piece in &pieces {
            world.peer_sends(2, whole(piece));
        }
        world.peer_sends(2, whole(&icmp_error(B, ME, 5, 1, &query[..28])));
        world.nothing_to_kernel().await;
        let dropped = world.snapshot().dropped;
        assert_eq!(
            (dropped.bad_source, dropped.bad_destination, dropped.malformed, dropped.not_allowed),
            (2, 1, 2, 1),
            "inbound = {inbound}: {dropped:?}"
        );

        world.peer_sends(2, whole(&error));
        assert_eq!(world.kernel_gets().await, error, "说的是本节点发给它的包：照常进来");
        let ttl = icmp_error(B, ME, 11, 0, &tcp(ME, B, (40000, 22), 0x02)[..28]);
        world.peer_sends(2, whole(&ttl));
        assert_eq!(world.kernel_gets().await, ttl);
        let not_sent = about(&udp(ME, B, (5001, 53), b"x"));
        world.peer_sends(2, whole(&not_sent));
        if inbound {
            assert_eq!(world.kernel_gets().await, not_sent, "它可以访问本节点：本机的端口不核对");
        } else {
            world.nothing_to_kernel().await;
            assert_eq!(world.snapshot().dropped.not_allowed, 2, "它不能访问本节点：UDP 要是本节点发起的会话");
        }
    }
}

#[tokio::test]
async fn udp_from_the_nodes_own_port_never_enters_the_overlay() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 路径层的探测被内核路由进了虚拟网卡：源是虚拟 IP 和节点的端口。发往对端的虚拟 IP、发往地址段里没有节点的地址都一样。
    world.app_sends(udp(ME, B, (NODE_PORT, NODE_PORT), b"PING"));
    world.app_sends(udp(ME, [10, 66, 7, 7], (NODE_PORT, 41000), b"PING"));
    world.nothing_on_wire().await;
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped, VnetDrops { not_allowed: 2, ..VnetDrops::default() }, "不发，也不回 ICMP");

    // 别的端口的 UDP、同一个端口号的 TCP 照常。
    for packet in [udp(ME, B, (NODE_PORT + 1, NODE_PORT), b"app"), tcp(ME, B, (NODE_PORT, 22), 0x02)] {
        world.app_sends(packet.clone());
        assert_eq!(&world.on_wire().await.1[..], &whole(&packet)[..]);
    }
    assert_eq!(world.snapshot().dropped.not_allowed, 2);
}

#[tokio::test]
async fn ip_fragments_of_udp_from_the_nodes_own_port_are_dropped_in_any_order() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    let pieces = split(&udp(ME, B, (NODE_PORT, NODE_PORT), &[0x5a; 3000]), 7, 1232);
    assert_eq!(pieces.len(), 3);
    for piece in &pieces {
        world.app_sends(piece.clone());
    }
    world.nothing_on_wire().await;
    assert_eq!(world.snapshot().dropped.not_allowed, 3, "首片当场丢，后面两片没有端口，照首片的办");

    // 后面的片先到：等首片，首片到了一起丢。
    let pieces = split(&udp(ME, B, (NODE_PORT, NODE_PORT), &[0xa5; 3000]), 8, 1232);
    world.app_sends(pieces[2].clone());
    world.app_sends(pieces[1].clone());
    world.nothing_on_wire().await;
    assert_eq!(world.snapshot().dropped.not_allowed, 3, "还在等首片，没有算丢");
    world.app_sends(pieces[0].clone());
    world.nothing_on_wire().await;
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.not_allowed, 6);
    assert_eq!(world.snapshot().sent_packets, 0);
}

#[tokio::test]
async fn ip_fragments_of_other_udp_go_out_and_later_ones_wait_for_the_first() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    let pieces = split(&udp(ME, B, (5000, NODE_PORT), &[0x5a; 3000]), 7, 1232);
    for piece in &pieces {
        world.app_sends(piece.clone());
        assert_eq!(&world.on_wire().await.1[..], &whole(piece)[..], "首片先到：每一片到了就走");
    }

    let pieces = split(&udp(ME, B, (5000, 7), &[0xa5; 3000]), 8, 1232);
    world.app_sends(pieces[2].clone());
    world.app_sends(pieces[1].clone());
    world.nothing_on_wire().await;
    world.app_sends(pieces[0].clone());
    for piece in [&pieces[0], &pieces[2], &pieces[1]] {
        assert_eq!(&world.on_wire().await.1[..], &whole(piece)[..], "首片到了：它先走，等着它的按到达的先后跟上");
    }
    assert_eq!((world.snapshot().sent_packets, world.snapshot().dropped), (6, VnetDrops::default()));

    // 首片发不出去（地址段里没有这个节点）：等着它的也不发，只有首片得到一个"不可达"。
    let pieces = split(&udp(ME, [10, 66, 7, 7], (5000, 7), &[1; 3000]), 9, 1232);
    world.app_sends(pieces[1].clone());
    world.app_sends(pieces[0].clone());
    assert_eq!(icmp_answer(&world.kernel_gets().await).1, 1);
    world.nothing_on_wire().await;
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.unreachable, 2);
}

#[tokio::test]
async fn what_was_decided_for_one_fragmented_datagram_does_not_carry_over_to_the_next_with_the_same_identification() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 一个应用的数据报，两片，照常发出去。
    let app = split(&udp(ME, B, (5000, 7), &[0x5a; 2000]), 7, 1232);
    assert_eq!(app.len(), 2);
    for piece in &app {
        world.app_sends(piece.clone());
        assert_eq!(&world.on_wire().await.1[..], &whole(piece)[..]);
    }
    // 内核紧接着把同一个标识用在节点端口发往同一个地址的数据报上，它的后续分片先进了网卡。上一个数据报已经发完，
    // 它的"放行"不能落到这一片头上：这一片等自己的首片，首片是节点端口发的，两片都不发。
    let own = split(&udp(ME, B, (NODE_PORT, NODE_PORT), &[0xa5; 2000]), 7, 1232);
    world.app_sends(own[1].clone());
    world.nothing_on_wire().await;
    world.app_sends(own[0].clone());
    world.nothing_on_wire().await;
    world.nothing_to_kernel().await;
    let traffic = world.snapshot();
    assert_eq!((traffic.sent_packets, traffic.dropped), (2, VnetDrops { not_allowed: 2, ..VnetDrops::default() }));

    // 反过来：节点端口的数据报丢完了，同一个标识的应用数据报照常发，后续分片先到也一样。
    let app = split(&udp(ME, B, (5000, 7), &[0x3c; 2000]), 7, 1232);
    world.app_sends(app[1].clone());
    world.nothing_on_wire().await;
    world.app_sends(app[0].clone());
    for piece in [&app[0], &app[1]] {
        assert_eq!(&world.on_wire().await.1[..], &whole(piece)[..]);
    }
    assert_eq!(world.snapshot().dropped.not_allowed, 2);
}

#[tokio::test]
async fn a_fragment_dropped_for_want_of_its_first_piece_is_not_counted_as_the_nodes_own() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 一串后续分片，首片都没来：能暂存的暂存，放不下的那一个丢掉。它是谁发的不知道，不算在"节点端口的包"里。
    let held = u16::try_from(crate::underlay::MAX_HELD).unwrap();
    for id in 0..=held {
        world.app_sends(split(&udp(ME, B, (5000, 7), &[0x5a; 2000]), 100 + id, 1232).remove(1));
    }
    world.nothing_on_wire().await;
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped, VnetDrops { malformed: 1, ..VnetDrops::default() });
}

#[tokio::test]
async fn udp_to_the_nodes_own_port_is_not_let_in_from_the_overlay() {
    let mut world = world(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO);
    // 旧版本的对端把它的探测封进了覆盖网。
    world.peer_sends(2, whole(&udp(B, ME, (NODE_PORT, NODE_PORT), b"PING")));
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped, VnetDrops { not_allowed: 1, ..VnetDrops::default() });
    // 分片的：收齐之后看首片，整个丢掉。
    for piece in split(&udp(B, ME, (41000, NODE_PORT), &[0x5a; 3000]), 9, 1232) {
        world.peer_sends(2, whole(&piece));
    }
    world.nothing_to_kernel().await;
    assert_eq!(world.snapshot().dropped.not_allowed, 2);

    // 别的端口的 UDP、同一个端口号的 TCP 照常。
    for packet in [udp(B, ME, (NODE_PORT, NODE_PORT + 1), b"app"), tcp(B, ME, (40000, NODE_PORT), 0x02)] {
        world.peer_sends(2, whole(&packet));
        assert_eq!(world.kernel_gets().await, packet);
    }
}

#[tokio::test]
async fn a_node_whose_port_is_bound_to_one_address_has_no_underlay_rules() {
    let mut world = world_on(netmap(&serde_json::json!([peer(2, true, true)]), &[]), &[2], Duration::ZERO, None);
    let out = udp(ME, B, (NODE_PORT, NODE_PORT), b"app");
    world.app_sends(out.clone());
    assert_eq!(&world.on_wire().await.1[..], &whole(&out)[..]);
    // 没有规则，也就不用认分片：后面的片不等首片。
    let later = split(&udp(ME, B, (NODE_PORT, NODE_PORT), &[0x5a; 3000]), 7, 1232).remove(1);
    world.app_sends(later.clone());
    assert_eq!(&world.on_wire().await.1[..], &whole(&later)[..]);

    let incoming = udp(B, ME, (NODE_PORT, NODE_PORT), b"app");
    world.peer_sends(2, whole(&incoming));
    assert_eq!(world.kernel_gets().await, incoming);
    assert_eq!(world.snapshot().dropped, VnetDrops::default());
}

fn metered_gateway(map: &Netmap, connected: &[u32], dial_delay: Duration) -> (World, Arc<AtomicUsize>) {
    let ready = Readiness::default();
    ready.set(Some(wan([Ipv4Addr::from(ME)])));
    let charged = Arc::new(AtomicUsize::new(0));
    let bytes = Arc::clone(&charged);
    let charge = Arc::new(move |_: Leg, len| {
        bytes.fetch_add(len, Ordering::Relaxed);
        true
    });
    let mode = InternetMode::Gateway { ready, charge, connect: Arc::new(|_, _| true) };
    (world_internet(map.clone(), connected, dial_delay, None, mode), charged)
}

fn gateway_map(clients: &[u32]) -> Netmap {
    let peers: Vec<_> = clients.iter().map(|id| peer(*id, false, false)).collect();
    let mut map = netmap(&serde_json::Value::Array(peers), &[]);
    map.me.exit = Some(i3t_model::netmap::ExitRole::default());
    map.internet.clients = clients.iter().map(|id| node(*id)).collect();
    map
}

fn company_client(subnets: Vec<Ipv4Net>) -> Netmap {
    let mut map = netmap(&serde_json::json!([peer(2, false, false), peer(3, false, false)]), &[]);
    map.internet.gateways = vec![node(2), node(3)];
    map.internet.policies = vec![
        i3t_model::netmap::GatewayPolicy { gateway: node(2), subnets, domains: vec![] },
        i3t_model::netmap::GatewayPolicy { gateway: node(3), subnets: vec!["192.168.42.0/24".parse().unwrap()], domains: vec![] },
    ];
    map
}

#[tokio::test]
async fn company_client_filters_requests_replies_and_icmp_using_only_the_selected_gateways_policy() {
    let mut map = company_client(vec!["192.168.41.0/24".parse().unwrap()]);
    let ready = Gate::new(true);
    ready.set(true);
    let mode = InternetMode::Client { gateway: node(2), ready };
    let mut w = world_internet(map.clone(), &[2, 3], Duration::ZERO, None, mode);
    let nas = [192, 168, 41, 7];
    for ip in [[11, 1, 2, 3], [192, 168, 42, 7], [192, 168, 41, 255], [169, 254, 169, 254]] {
        w.app_sends(udp(ME, ip, (55000, 443), b"blocked"));
    }
    let request = udp(ME, nas, (55000, 443), b"allowed");
    w.app_sends(request.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&request))));
    let error = icmp_error(B, ME, 3, 4, &request[..28]);
    let reply = udp(nas, ME, (443, 55000), b"answer");
    w.peer_sends(3, internet_frame(&reply));
    w.peer_sends(2, internet_frame(&error));
    w.peer_sends(2, internet_frame(&reply));
    assert_eq!(w.kernel_gets().await, error);
    assert_eq!(w.kernel_gets().await, reply);
    assert_eq!(w.flows.active(), 1);

    map.internet.policies[0].subnets.clear();
    w.netmap.send_replace(Arc::new(map));
    w.app_sends(request);
    w.peer_sends(2, internet_frame(&reply));
    w.peer_sends(2, internet_frame(&error));
    w.nothing_on_wire().await;
    w.nothing_to_kernel().await;
    assert_eq!(w.flows.recorded(), 0);
}

#[tokio::test]
async fn queued_requests_do_not_survive_temporary_subnet_revocation() {
    let map = company_client(vec!["192.168.41.0/24".parse().unwrap()]);
    let mut w = world_internet(map.clone(), &[], Duration::from_millis(300), None, client_of(node(2)));
    w.app_sends(udp(ME, [192, 168, 41, 7], (55000, 443), b"old"));
    tokio::time::timeout(SOON, async {
        while w.flows.recorded() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // 两次连续更新，中间版在 watch 中已不可见。
    w.netmap.send_replace(Arc::new(Netmap { version: 2, ..company_client(vec![]) }));
    w.netmap.send_replace(Arc::new(Netmap { version: 3, ..map }));
    let current = udp(ME, [11, 1, 2, 3], (55000, 443), b"new");
    w.app_sends(current.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&current))));
    assert_eq!(w.flows.recorded(), 1, "旧流也必须从表中移除");
    w.peer_sends(2, internet_frame(&udp([192, 168, 41, 7], ME, (443, 55000), b"stale")));
    w.nothing_to_kernel().await;
    let sent = u64::try_from(current.len()).unwrap();
    assert_eq!(w.flows.client_traffic(), [GatewayTraffic { gateway: node(2), sent, received: 0 }], "撤权时丢掉的排队请求不算");
}

/// 客户端往网卡写回包时被撤权取消了：没写进去的不算收到的流量。
#[tokio::test]
async fn a_client_does_not_count_replies_whose_tun_write_was_cancelled() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut w = world_internet(map.clone(), &[2], Duration::ZERO, None, client_of(node(2)));
    let remote = [11, 22, 33, 44];
    let query = udp(ME, remote, (43000, 443), b"query");
    w.app_sends(query.clone());
    w.on_wire().await;
    let blocked = w.device.blocked.lock().await;
    w.peer_sends(2, internet_frame(&udp(remote, ME, (443, 43000), b"answer")));
    tokio::time::timeout(SOON, async {
        while w.device.batches.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    map.internet.gateways.clear();
    w.netmap.send_replace(Arc::new(map));
    drop(blocked);
    w.nothing_to_kernel().await;
    let sent = u64::try_from(query.len()).unwrap();
    assert_eq!(w.flows.client_traffic(), [GatewayTraffic { gateway: node(2), sent, received: 0 }]);
}

#[tokio::test]
async fn blocked_tun_write_is_cancelled_on_pause_or_revocation() {
    for revoke in [false, true] {
        let ready = Readiness::default();
        ready.set(Some(wan([Ipv4Addr::from(ME)])));
        let mode = InternetMode::Gateway { ready: ready.clone(), connect: Arc::new(|_, _| true), charge: Arc::new(|_, _| true) };
        let mut w = world_internet(gateway_map(&[2]), &[2], Duration::ZERO, None, mode);
        let blocked = w.device.blocked.lock().await;
        w.peer_sends(2, internet_frame(&udp(B, [11, 2, 3, 4], (55000, 443), b"old")));
        tokio::time::timeout(SOON, async {
            while w.device.batches.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        if revoke {
            w.netmap.send_replace(Arc::new(gateway_map(&[])));
        } else {
            ready.set(None);
        }
        drop(blocked);
        w.nothing_to_kernel().await;
    }
}

#[tokio::test]
async fn gateway_checks_each_subnet_and_wan_in_both_directions() {
    let mut map = gateway_map(&[2]);
    let role = map.me.exit.as_mut().unwrap();
    let subnet = "192.168.41.0/24".parse().unwrap();
    role.internet_subnets = vec![subnet, "192.168.42.0/24".parse().unwrap()];
    role.internet_interface = Some("up1".to_owned());
    role.ports = Some(vec![443]);
    let ready = Readiness::default();
    let paths = |wan, subnets| {
        Some(Arc::new(GatewayPaths {
            wan,
            subnets,
            interface: "up1".to_owned(),
            local: [Ipv4Addr::from(ME), Ipv4Addr::new(192, 168, 41, 1)].into(),
        }))
    };
    ready.set(paths(false, vec![subnet]));
    let mode = InternetMode::Gateway { ready: ready.clone(), connect: Arc::new(|_, _| true), charge: Arc::new(|_, _| true) };
    let mut w = world_internet(map.clone(), &[2], Duration::ZERO, None, mode);
    let nas = [192, 168, 41, 7];
    let web = [11, 1, 2, 3];
    let company = udp(B, nas, (55000, 443), b"company");
    let reply = udp(nas, B, (443, 55000), b"reply");
    let error = icmp_error(ME, B, 3, 4, &company[..28]);
    let public = udp(B, web, (55000, 443), b"web");
    for ip in [[192, 168, 41, 1], [192, 168, 42, 3], [192, 168, 43, 3], web] {
        w.peer_sends(2, internet_frame(&udp(B, ip, (55000, 443), b"blocked")));
    }
    w.peer_sends(2, internet_frame(&udp(B, nas, (55000, 445), b"blocked")));
    w.peer_sends(2, internet_frame(&company));
    assert_eq!(w.kernel_gets().await, company);
    w.app_sends(error.clone());
    w.app_sends(reply.clone());
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&error)));
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&reply)));

    ready.set(paths(true, vec![]));
    w.peer_sends(2, internet_frame(&company));
    w.peer_sends(2, internet_frame(&public));
    assert_eq!(w.kernel_gets().await, public);
    w.app_sends(reply.clone());
    w.app_sends(error);
    w.nothing_on_wire().await;

    ready.set(paths(true, vec![subnet]));
    let role = map.me.exit.as_mut().unwrap();
    role.internet_subnets.clear();
    role.internet_interface = Some("up2".to_owned());
    w.netmap.send_replace(Arc::new(map));
    w.peer_sends(2, internet_frame(&company));
    w.peer_sends(2, internet_frame(&public));
    w.app_sends(reply);
    w.nothing_to_kernel().await;
    w.nothing_on_wire().await;
    assert_eq!(w.flows.active(), 0, "已撤权的内网连接不再算活跃");
    ready.set(paths(false, vec![]));
    assert!(ready.verified(), "没有可用业务路由也能单独检查 DNS");
    ready.set(None);
    assert!(!ready.verified());
}

/// 收紧端口白名单之后，已有的流的回包也不再转发、不再计费，等着建连的回包也一样。
#[tokio::test]
async fn narrowing_the_ports_stops_replies_of_existing_flows() {
    let mut map = gateway_map(&[2]);
    let (mut w, charged) = metered_gateway(&map, &[2], Duration::ZERO);
    let remote = [11, 22, 33, 44];
    let start = udp(B, remote, (43000, 8443), b"start");
    let push = udp(remote, B, (8443, 43000), b"push");
    w.peer_sends(2, internet_frame(&start));
    assert_eq!(w.kernel_gets().await, start);
    w.app_sends(push.clone());
    assert_eq!(w.on_wire().await.0, node(2));
    assert_eq!(w.flows.active(), 1);
    let before = charged.load(Ordering::Relaxed);
    map.me.exit.as_mut().unwrap().ports = Some(vec![443]);
    w.netmap.send_replace(Arc::new(map));
    tokio::time::timeout(SOON, async {
        while w.flows.active() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("收紧的端口上的流不再算活跃");
    w.app_sends(push);
    w.nothing_on_wire().await;
    assert_eq!(charged.load(Ordering::Relaxed), before, "不转发的回包不计费");
}

#[tokio::test]
async fn replies_waiting_for_a_connection_follow_the_ports_at_the_time_they_leave() {
    let mut map = gateway_map(&[2]);
    let (mut w, _) = metered_gateway(&map, &[], Duration::from_millis(200));
    let remote = [11, 22, 33, 44];
    let push = udp(remote, B, (8443, 43000), b"push");
    w.app_sends(push);
    // 等引擎把回包放进等待队列，再收紧端口。
    tokio::time::sleep(Duration::from_millis(50)).await;
    map.me.exit.as_mut().unwrap().ports = Some(vec![443]);
    w.netmap.send_replace(Arc::new(map));
    tokio::time::sleep(Duration::from_millis(250)).await;
    w.nothing_on_wire().await;
    let allowed = udp(remote, B, (443, 43001), b"allowed");
    w.app_sends(allowed.clone());
    assert_eq!(w.on_wire().await, (node(2), Bytes::from(internet_frame(&allowed))));
}

/// 网关重启之后流表是空的，内核的连接跟踪还认得原来的连接：回包照转，也记下来让更新等它；排空时同样照转。
#[tokio::test]
async fn the_gateway_counts_a_connection_it_only_sees_replies_of() {
    let map = gateway_map(&[2]);
    let (mut w, _) = metered_gateway(&map, &[2], Duration::ZERO);
    let remote = [11, 22, 33, 44];
    w.flows.set_draining(true);
    let data = tcp(remote, B, (443, 43000), 0x18);
    w.app_sends(data.clone());
    assert_eq!(w.on_wire().await.1, Bytes::from(internet_frame(&data)));
    assert_eq!(w.flows.active(), 1);
    let ack = tcp(B, remote, (43000, 443), 0x10);
    w.peer_sends(2, internet_frame(&ack));
    assert_eq!(w.kernel_gets().await, ack, "排空时已有的连接照常收发");
}

/// 建连失败后的冷却期里丢掉的包：客户端不登记流、不让更新等；网关不计费。
#[tokio::test]
async fn packets_dropped_while_the_peer_is_refused_leave_no_trace() {
    let mut map = netmap(&serde_json::json!([peer(2, false, false)]), &[]);
    map.internet.gateways = vec![node(2)];
    let mut w = world_internet(map, &[], Duration::ZERO, None, client_of(node(2)));
    w.net.0.refuse.lock().unwrap().insert(node(2));
    let remote = [11, 22, 33, 44];
    w.app_sends(udp(ME, remote, (43000, 443), b"init"));
    w.nothing_on_wire().await;
    w.app_sends(udp(ME, remote, (43001, 443), b"cooldown"));
    w.nothing_on_wire().await;
    assert_eq!(w.snapshot().sent_packets, 0);
    assert_eq!(w.flows.active(), 0, "没发出去的包不让更新等");
    assert_eq!(w.flows.recorded(), 1, "冷却期里的包不登记流");

    let map = gateway_map(&[2]);
    let (mut w, charged) = metered_gateway(&map, &[], Duration::ZERO);
    w.net.0.refuse.lock().unwrap().insert(node(2));
    let reply = udp(remote, B, (443, 43000), b"reply");
    w.app_sends(reply.clone());
    w.nothing_on_wire().await;
    let first = charged.load(Ordering::Relaxed);
    w.app_sends(reply);
    w.nothing_on_wire().await;
    assert_eq!(charged.load(Ordering::Relaxed), first, "冷却期里丢掉的回包不计费");
}
