//! 实机回归。两块临时设备分别接收直连和隧道流量，只改变文档测试地址的路由和过滤。
//! 不经过物理网卡、不更换默认路由、系统 DNS 或现有出口规则。
use super::{Plan, Policy, native::probe::Scope};
use crate::device::{Device, DeviceSpec, Platform, Tun};
use crate::ipv4::{Ipv4, TCP, UDP};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;
use tokio::time::{sleep, timeout};

pub(super) const TARGET: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 122);
pub(super) const LOCAL: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 113);
const EXIT: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 113);

async fn device(own: Ipv4Addr, prefix: u8) -> (Tun, Plan) {
    let cidr = ipnet::Ipv4Net::new(own, prefix).unwrap().trunc();
    assert!(!if_addrs::get_if_addrs().unwrap().iter().any(|i| matches!(i.ip(), std::net::IpAddr::V4(ip) if cidr.contains(&ip))));
    let mut spec = DeviceSpec::new(Platform::CURRENT, own, cidr, Some(&std::env::current_exe().unwrap()));
    if cfg!(windows) {
        spec.name = Some(format!("i3t-test-{}-{prefix}", std::process::id()));
    }
    let tun = Tun::create(&spec).unwrap();
    let plan = Plan { device: tun.name().into(), own, cidr };
    for _ in 0..50 {
        if if_addrs::get_if_addrs().unwrap().iter().any(|i| i.name == plan.device && i.ip() == own) {
            println!("test adapter {} {own}/{prefix}", plan.device);
            return (tun, plan);
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("test address missing on {plan:?}");
}

async fn expect_route(own: Ipv4Addr) {
    for _ in 0..50 {
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        if socket.connect((TARGET, 443)).is_ok() && socket.local_addr().unwrap().ip() == own {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("no test route via {own}");
}

async fn capture(tun: &Tun, proto: u8, port: u16) -> Option<Vec<u8>> {
    let read = async {
        let mut buf = vec![0_u8; 65535];
        loop {
            let len = tun.recv(&mut buf).await.unwrap();
            let Ok(ip) = Ipv4::parse(&buf[..len]) else { continue };
            if ip.destination() == TARGET && ip.protocol() == proto && ip.payload().get(2..4) == Some(&port.to_be_bytes()) {
                buf.truncate(len);
                return buf;
            }
        }
    };
    timeout(Duration::from_millis(850), read).await.ok()
}

async fn observed(tun: &Tun, proto: u8, port: u16) -> bool {
    capture(tun, proto, port).await.is_some()
}

async fn establish(tun: &Tun) -> tokio::net::TcpStream {
    let connect = tokio::net::TcpStream::connect(SocketAddr::from((TARGET, 11443)));
    let reply = async {
        let request = capture(tun, TCP, 11443).await.expect("missing SYN");
        let syn = Ipv4::parse(&request).unwrap();
        tun.send(&crate::ipv4::testing::syn_ack(&syn)).await.unwrap();
        assert!(observed(tun, TCP, 11443).await, "missing handshake ACK");
    };
    let (tcp, ()) = tokio::join!(timeout(Duration::from_secs(3), connect), reply);
    tcp.unwrap().unwrap()
}

// 跟实际节点一样先绑定底层接口，拿到源端口后才经防火墙登记本次拨号。
type Dial = (u16, SocketAddr, std::sync::mpsc::Sender<()>);
static REGISTER: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<Dial>> = std::sync::OnceLock::new();

fn register(port: u16, addr: SocketAddr) -> std::io::Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    REGISTER.get().unwrap().send((port, addr, tx)).map_err(std::io::Error::other)?;
    rx.recv_timeout(Duration::from_secs(10)).map_err(std::io::Error::other)
}

async fn underlay(scope: &mut Scope, policy: &mut Policy, local: &Tun, node: &i3t_underlay::UdpPort) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    REGISTER.set(tx).unwrap();
    let remote = SocketAddr::from((TARGET, 8443));
    let dial = tokio::spawn(i3t_underlay::tcp_mss::connect_underlay(remote));
    let (port, addr, ready) = timeout(Duration::from_secs(3), rx.recv()).await.unwrap().unwrap();
    policy.register(port, addr);
    scope.apply(policy);
    ready.send(()).unwrap();
    let tcp = observed(local, TCP, 8443).await;
    if dial.is_finished() {
        println!("controller TCP result {:?}", dial.await);
    } else {
        dial.abort();
    }
    node.send_datagram(b"node", SocketAddr::from((TARGET, 20330)));
    let udp = observed(local, UDP, 20330).await;
    println!("underlay TCP {tcp}, UDP {udp}");
    #[cfg(target_os = "macos")]
    if !tcp || !udp {
        scope.diagnose();
    }
    assert!(tcp, "registered controller TCP did not use the uplink");
    assert!(udp, "node UDP did not use the uplink");
    println!("tunnel active: controller TCP and node UDP used the selected uplink");
}

async fn traffic(tun: &Tun, label: &str, expected: bool) {
    let udp = UdpSocket::bind("0.0.0.0:0").unwrap();
    let send = udp.send_to(b"test", (TARGET, 53));
    let seen = observed(tun, UDP, 53).await;
    println!("{label} DNS udp={seen}, send={send:?}");
    assert_eq!(seen, expected, "{label} UDP");
    let dial = tokio::net::TcpStream::connect(SocketAddr::from((TARGET, 443)));
    let (seen, _) = tokio::join!(observed(tun, TCP, 443), timeout(Duration::from_millis(450), dial));
    println!("{label} tcp={seen}");
    assert_eq!(seen, expected, "{label} TCP");
}

#[tokio::test]
#[ignore = "requires elevated privileges and two temporary tunnel devices"]
async fn real_desktop_exit() {
    let (local, _) = device(LOCAL, 28).await;
    expect_route(LOCAL).await;
    traffic(&local, "before", true).await;
    let existing = UdpSocket::bind((LOCAL, 0)).unwrap();
    existing.connect((TARGET, 11953)).unwrap();
    existing.send(b"before").unwrap();
    assert!(observed(&local, UDP, 11953).await);

    let mut stream = establish(&local).await;
    let mut scope = Scope::new();
    let mut policy = Policy::default();
    scope.apply(&policy);
    use tokio::io::AsyncWriteExt;
    let _ = stream.write_all(b"after").await;
    assert!(!observed(&local, TCP, 11443).await, "established TCP bypassed guard");
    let _ = existing.send(b"after");
    assert!(!observed(&local, UDP, 11953).await, "existing socket bypassed guard");
    traffic(&local, "locked", false).await;

    println!("existing TCP and UDP blocked");
    let index = if_addrs::get_if_addrs().unwrap().into_iter().find(|i| i.ip() == LOCAL).unwrap().index.unwrap();
    i3t_underlay::desktop::configure(index, register);
    i3t_underlay::set_gateway_bypass(true);
    let node = i3t_underlay::UdpPort::bind("0.0.0.0:0".parse().unwrap()).unwrap();
    policy.udp = Some(node.local_addr().port());
    scope.apply(&policy);
    node.send_datagram(b"node", SocketAddr::from((TARGET, 20330)));
    assert!(observed(&local, UDP, 20330).await, "node UDP blocked");
    traffic(&local, "node only", false).await;

    let (tunnel, plan) = device(EXIT, 30).await;
    scope.route(&plan);
    policy.tunnel = Some(plan);
    scope.apply(&policy);
    expect_route(EXIT).await;
    traffic(&tunnel, "tunnel", true).await;
    underlay(&mut scope, &mut policy, &local, &node).await;
    drop(tunnel);
    // 先意外丢失网卡，再模拟巡检撤回网卡许可。两个阶段都不能走本地。
    policy.tunnel = None;
    traffic(&local, "lost tunnel", false).await;
    scope.apply(&policy);
    traffic(&local, "suspended", false).await;
    scope.apply(&Policy::default());
    node.send_datagram(b"stopped", SocketAddr::from((TARGET, 20330)));
    assert!(!observed(&local, UDP, 20330).await);
    i3t_underlay::set_gateway_bypass(false);
    drop(scope);
    expect_route(LOCAL).await;
    traffic(&local, "explicit off", true).await;
}
