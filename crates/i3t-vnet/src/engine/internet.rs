//! 每次只选一个出口，切换时重建引擎。物理路径切换不重建 TUN 或流表。
//! 此处只承载透明上网，不接受从出口主动发起的连接。
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use i3t_model::internet::not_public;
use i3t_proto::NodeId;

use super::{Index, PeerInfo};
use crate::ipv4::{Conversation, ICMP, Ipv4, TCP, UDP};

#[derive(Clone, Default)]
pub enum InternetMode {
    #[default]
    Off,
    Client(NodeId),
    /// 节点装好 Linux 转发规则之后才启用。两个方向都扣除出口账期配额。
    Gateway {
        local: Arc<std::collections::BTreeSet<Ipv4Addr>>,
        charge: Arc<dyn Fn(usize) -> bool + Send + Sync>,
        connect: Arc<dyn Fn(NodeId, std::net::SocketAddr) -> bool + Send + Sync>,
    },
}

#[derive(Clone, Default)]
pub(super) struct Internet {
    pub mode: InternetMode,
    flows: Arc<Mutex<Flows>>,
}

#[derive(Default)]
struct Flows {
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
    fn remember(&mut self, flow: Flow, flags: u8, now: Instant) -> bool {
        if flow.protocol == TCP && flags & RST != 0 {
            self.entries.remove(&flow);
            return true;
        }
        if self.swept.is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5)) {
            self.entries.retain(|_, life| life.deadline > now);
            self.swept = Some(now);
        }
        // 留出 DNS 等非 TCP 流量的容量。满时不能挤掉仍有回包的连接。
        let protocol = flow.protocol;
        let limit = if protocol == TCP { MAX_FLOWS - 1024 } else { MAX_FLOWS };
        if self.entries.len() >= limit && !self.entries.contains_key(&flow) {
            return false;
        }
        let life = self.entries.entry(flow).or_insert(Lifetime { deadline: now, closing: false });
        if protocol == TCP {
            life.tcp(flags, now);
        } else {
            life.deadline = now + Duration::from_secs(if protocol == UDP { 180 } else { 30 });
        }
        true
    }

    fn accept(&mut self, flow: &Flow, flags: Option<u8>, now: Instant) -> bool {
        let Some(life) = self.entries.get_mut(flow) else { return false };
        if life.deadline <= now {
            return false;
        }
        if let Some(flags) = flags {
            if flags & RST != 0 {
                self.entries.remove(flow);
            } else {
                life.tcp(flags, now);
            }
        }
        true
    }
}

#[derive(PartialEq, Eq, Hash)]
struct Flow {
    remote: Ipv4Addr,
    protocol: u8,
    local_port: u16,
    remote_port: u16,
}

impl Flow {
    // ICMP 差错里可能只引用了 8 字节 TCP 头，仍然足够取端口。
    fn of(ip: &Ipv4<'_>, reply: bool) -> Option<Self> {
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
        Some(Self { remote: if reply { ip.source() } else { ip.destination() }, protocol: ip.protocol(), local_port, remote_port })
    }
}

fn request(ip: &Ipv4<'_>, index: &Index) -> Option<Flow> {
    let flow = Flow::of(ip, false)?;
    if not_public(flow.remote).is_some() || index.cidr.contains(&flow.remote) || matches!(ip.conversation(), Conversation::Other) {
        return None;
    }
    Some(flow)
}

fn response(ip: &Ipv4<'_>, own: Ipv4Addr, index: &Index) -> Option<Flow> {
    if ip.destination() != own || ip.is_fragment() || ip.header_len() != 20 || index.cidr.contains(&ip.source()) {
        return None;
    }
    if ip.is_icmp_error() {
        let quote = ip.quoted()?;
        return (quote.source() == own).then(|| Flow::of(&quote, false)).flatten();
    }
    if matches!(ip.conversation(), Conversation::TcpOpen | Conversation::Other) || not_public(ip.source()).is_some() {
        return None;
    }
    Flow::of(ip, true)
}

impl Internet {
    pub(super) fn new(mode: InternetMode) -> Self {
        Self { mode, ..Self::default() }
    }

    pub(super) fn updated(&self, index: &Index) {
        if let InternetMode::Client(id) = self.mode
            && !index.by_id.get(&id).is_some_and(|peer| self.authorized(*peer))
        {
            self.flows.lock().expect("internet mutex poisoned").entries.clear();
        }
    }

    pub(super) fn authorized(&self, peer: PeerInfo) -> bool {
        if peer.no_vnet {
            return false;
        }
        match self.mode {
            InternetMode::Off => false,
            InternetMode::Client(id) => id == peer.id && peer.gateway,
            InternetMode::Gateway { .. } => peer.client,
        }
    }

    /// 从 TUN 读到本机发往公网的请求，或经内核反向 NAT 后发往入口的回包。
    pub(super) fn route(&self, ip: &Ipv4<'_>, index: &Index) -> Option<NodeId> {
        let now = Instant::now();
        match &self.mode {
            InternetMode::Off => None,
            InternetMode::Client(id) => {
                let gateway = index.by_id.get(id)?;
                if !gateway.gateway || gateway.no_vnet || ip.source() != index.own {
                    return None;
                }
                let flow = request(ip, index)?;
                let flags = if flow.protocol == TCP { ip.payload()[13] } else { 0 };
                self.flows.lock().expect("internet mutex poisoned").remember(flow, flags, now).then_some(*id)
            }
            InternetMode::Gateway { charge, .. } => {
                let peer = index.by_ip.get(&ip.destination())?;
                if !peer.client || peer.no_vnet {
                    return None;
                }
                response(ip, peer.ip, index)?;
                charge(ip.len()).then_some(peer.id)
            }
        }
    }

    pub(super) fn admit(&self, ip: &Ipv4<'_>, peer: PeerInfo, index: &Index) -> bool {
        if !self.authorized(peer) || !ip.header_checksum_ok() {
            return false;
        }
        match &self.mode {
            InternetMode::Off => false,
            InternetMode::Gateway { charge, connect, local } => {
                if ip.source() != peer.ip || local.is_empty() || local.contains(&ip.destination()) {
                    return false;
                }
                let Some(flow) = request(ip, index) else { return false };
                if let Some(ports) = &index.ports
                    && (flow.protocol == ICMP || !ports.contains(&flow.remote_port))
                {
                    return false;
                }
                if matches!(ip.conversation(), Conversation::TcpOpen) && !connect(peer.id, (flow.remote, flow.remote_port).into()) {
                    return false;
                }
                charge(ip.len())
            }
            InternetMode::Client(_) => {
                let Some(flow) = response(ip, index.own, index) else { return false };
                // ICMP 差错只检查引用的会话，不能续期或关闭它。
                let flags = (ip.protocol() == TCP).then(|| ip.payload()[13]);
                self.flows.lock().expect("internet mutex poisoned").accept(&flow, flags, Instant::now())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(port: u16) -> Flow {
        Flow { remote: Ipv4Addr::new(11, 0, 0, 1), protocol: TCP, local_port: port, remote_port: 443 }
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
        assert!(flows.accept(&key(1), Some(RST), now));
        assert!(!flows.accept(&key(1), Some(0x10), now));
        assert!(flows.remember(key(2), RST, now));
        assert!(!flows.accept(&key(2), Some(0x10), now));
        assert!(flows.accept(&key(3), Some(FIN), now));
        assert!(flows.remember(key(3), 0x10, now));
        assert!(flows.remember(key(4), 0x10, now));
        assert!(flows.remember(key(5), FIN, now));
        assert!(flows.accept(&key(5), Some(0x10), now));
        let later = now + Duration::from_secs(121);
        assert!(flows.remember(key(65_000), SYN, later));
        assert!(flows.accept(&key(4), Some(0x10), later));
        assert_eq!(flows.entries.len(), 3);
    }
}
