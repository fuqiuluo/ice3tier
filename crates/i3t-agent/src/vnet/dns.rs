//! 只在本机接收系统 DNS。公司查询通过一条独立的加密流发送，不暴露任意目标端口，
//! 也不要求客户端同时拥有访问网关本机服务的权限。
use super::{Endpoint, InternetMode, Netmap, Parts, names_of};
use i3t_conn::{Connector, RecvStream, SendStream};
use i3t_proto::{NodeId, flow::OpenDns};
use i3t_vnet::{ExitScope, engine::Readiness, names::query_name};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(5);
const MAX_QUERY: usize = 4096;
const MAX_REPLY: usize = 65535;

async fn read_frame(stream: &mut (impl AsyncRead + Unpin), limit: usize) -> io::Result<Vec<u8>> {
    let len = usize::from(stream.read_u16().await?);
    if !(12..=limit).contains(&len) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn write_frame(stream: &mut (impl AsyncWrite + Unpin), data: &[u8]) -> io::Result<()> {
    stream.write_u16(u16::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?).await?;
    stream.write_all(data).await
}

fn valid_reply(reply: &[u8], query: &[u8]) -> bool {
    reply.len() >= 12 && reply[2] & 0x80 != 0 && reply[..2] == query[..2]
}

fn nameservers(text: &str) -> impl Iterator<Item = IpAddr> + '_ {
    text.lines().filter_map(|line| {
        let mut tokens = line.split_whitespace();
        if tokens.next()? != "nameserver" {
            return None;
        }
        tokens.next()?.parse().ok()
    })
}

async fn upstream(addr: IpAddr, query: &[u8], _local: bool) -> io::Result<Vec<u8>> {
    let server = SocketAddr::new(addr, 53);
    let socket = UdpSocket::bind(if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
    #[cfg(target_os = "linux")]
    if _local {
        i3t_underlay::mark_underlay(&socket)?;
    }
    socket.connect(server).await?;
    socket.send(query).await?;
    let mut reply = vec![0; MAX_REPLY];
    let size = socket.recv(&mut reply).await?;
    reply.truncate(size);
    if !valid_reply(&reply, query) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if reply[2] & 2 != 0 {
        let socket = if addr.is_ipv4() { tokio::net::TcpSocket::new_v4()? } else { tokio::net::TcpSocket::new_v6()? };
        #[cfg(target_os = "linux")]
        if _local {
            i3t_underlay::mark_underlay(&socket)?;
        }
        let mut tcp = socket.connect(server).await?;
        write_frame(&mut tcp, query).await?;
        reply = read_frame(&mut tcp, MAX_REPLY).await?;
        if !valid_reply(&reply, query) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(reply)
}

async fn resolve(query: &[u8], server: Option<Ipv4Addr>, local: bool, overlay: ipnet::Ipv4Net) -> Option<Vec<u8>> {
    if let Some(addr) = server {
        return upstream(addr.into(), query, false).await.ok();
    }
    let mut config = tokio::fs::read_to_string("/etc/resolv.conf").await.ok()?;
    // 不向 systemd-resolved 的本地 stub 再发一次被重定向过的普通查询。
    if local
        && nameservers(&config).any(|ip| ip.is_loopback())
        && let Ok(real) = tokio::fs::read_to_string("/run/systemd/resolve/resolv.conf").await
    {
        config = real;
    }
    for addr in nameservers(&config).take(3) {
        if (local && addr.is_loopback()) || matches!(addr, IpAddr::V4(ip) if overlay.contains(&ip)) {
            continue;
        }
        if let Ok(Ok(reply)) = timeout(Duration::from_secs(2), upstream(addr, query, local)).await {
            return Some(reply);
        }
    }
    None
}

/// 一次查询的各阶段共享同一份策略。只有连续的分流表更新可以保留在途查询。
struct QueryPolicy {
    map: Arc<Netmap>,
    snapshots: watch::Receiver<Arc<Netmap>>,
    changes: watch::Receiver<()>,
}

impl QueryPolicy {
    fn follow(&mut self) -> Option<()> {
        if self.changes.has_changed().ok()? {
            return None;
        }
        let next = self.snapshots.borrow_and_update();
        if !Arc::ptr_eq(&self.map, &next) {
            if !next.is_split_only_update_of(&self.map) {
                return None;
            }
            self.map = Arc::clone(&next);
        }
        Some(())
    }

    /// 变更优先于请求完成。即使撤销后又恢复，旧请求也不能继续。
    async fn while_current<T>(&mut self, request: impl Future<Output = Option<T>>) -> Option<T> {
        tokio::pin!(request);
        loop {
            tokio::select! {
                biased;
                _ = self.changes.changed() => return None,
                changed = self.snapshots.changed() => {
                    changed.ok()?;
                    self.follow()?;
                }
                result = &mut request => {
                    self.follow()?;
                    return result;
                }
            }
        }
    }
}

pub(crate) struct Gateway {
    ready: Option<Readiness>,
    netmap: watch::Receiver<Arc<Netmap>>,
    limit: Semaphore,
}

impl Gateway {
    pub(crate) fn new(mode: &InternetMode, netmap: watch::Receiver<Arc<Netmap>>) -> Self {
        let ready = match mode {
            InternetMode::Gateway { ready, .. } => Some(ready.clone()),
            _ => None,
        };
        Self { ready, netmap, limit: Semaphore::new(64) }
    }

    pub(crate) fn admits(&self, peer: NodeId) -> bool {
        let map = self.netmap.borrow();
        self.ready.as_ref().is_some_and(Readiness::verified)
            && map.me.exit.is_some()
            && map.internet.clients.contains(&peer)
            && map.peer(peer).is_some()
    }

    pub(crate) async fn serve(&self, peer: NodeId, mut send: impl SendStream, mut recv: impl RecvStream) {
        let Ok(_permit) = self.limit.try_acquire() else { return };
        let Some(ready) = &self.ready else { return };
        let changes = ready.changes();
        let mut snapshots = self.netmap.clone();
        let map = snapshots.borrow_and_update().clone();
        if !self.admits(peer) {
            return;
        }
        let mut policy = QueryPolicy { map, snapshots, changes };
        let request = async {
            let query = policy.while_current(async { read_frame(&mut recv, MAX_QUERY).await.ok() }).await?;
            query_name(&query)?;
            let server = policy.map.me.exit.as_ref()?.internet_dns;
            if !self.admits(peer) {
                return None;
            }
            let reply = policy.while_current(resolve(&query, server, false, policy.map.network.cidr)).await?;
            if !self.admits(peer) {
                return None;
            }
            policy
                .while_current(async {
                    write_frame(&mut send, &reply).await.ok()?;
                    send.shutdown().await.ok()
                })
                .await
        };
        let _ = timeout(DEADLINE, request).await;
    }
}

fn matches(name: &str, domain: &str) -> bool {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    !domain.is_empty() && (name == domain || name.strip_suffix(&domain).is_some_and(|p| p.ends_with('.')))
}

struct Resolver {
    scope: Option<ExitScope>,
    endpoint: Arc<Endpoint>,
    netmap: watch::Receiver<Arc<Netmap>>,
    mode: InternetMode,
}

impl Resolver {
    async fn answer(&self, query: &[u8]) -> Option<Vec<u8>> {
        let name = query_name(query)?;
        let mut snapshots = self.netmap.clone();
        let map = snapshots.borrow_and_update().clone();
        if matches(&name, &map.network.domain) || self.scope.is_none() {
            return names_of(&map).answer(query);
        }
        let scope = self.scope.as_ref()?;
        let InternetMode::Client { gateway, ready } = &self.mode else { return None };
        let changes = ready.changes();
        let current = map.exit_domains(*gateway).iter().any(|suffix| matches(&name, suffix));
        let retained = scope.domains.iter().any(|suffix| matches(&name, suffix));
        let mut policy = QueryPolicy { map, snapshots, changes };
        if scope.subnets_only && !current && !retained {
            #[cfg(target_os = "linux")]
            if !scope.domains.is_empty() {
                return policy.while_current(resolve(query, None, true, policy.map.network.cidr)).await;
            }
            return None;
        }
        if !ready.is_open() || !policy.map.internet.gateways.contains(gateway) || (scope.subnets_only && !current) {
            return None;
        }
        // 建流可能等待路径恢复。撤权或切换后不能把排队的查询交给旧网关。
        let (mut send, mut recv) = policy.while_current(async { self.endpoint.open(*gateway).await.ok() }).await?;
        if !ready.is_open() {
            return None;
        }
        let reply = policy
            .while_current(async {
                let mut open = Vec::new();
                OpenDns.encode(&mut open);
                send.write_all(&open).await.ok()?;
                write_frame(&mut send, query).await.ok()?;
                send.shutdown().await.ok()?;
                read_frame(&mut recv, MAX_REPLY).await.ok()
            })
            .await?;
        (ready.is_open() && valid_reply(&reply, query)).then_some(reply)
    }

    async fn reply(&self, query: &[u8]) -> Option<Vec<u8>> {
        if let Ok(Some(reply)) = timeout(Duration::from_millis(2400), self.answer(query)).await {
            return Some(reply);
        }
        // 向本机明确报告 SERVFAIL。绝不把一次失败当作改用另一个解析器的理由。
        if query.len() < 12 || query[2] & 0x80 != 0 {
            return None;
        }
        let mut failure = query.to_vec();
        failure[2] = 0x80 | (query[2] & 1);
        failure[3] = 0x82;
        Some(failure)
    }
}

pub(super) async fn start(parts: &Parts, own: Ipv4Addr, socket: UdpSocket, tcp: TcpListener) -> tokio::task::JoinHandle<()> {
    let client = matches!(parts.mode, InternetMode::Client { .. });
    let scope = if client { super::blocking(|_| super::client_lock().scope.clone()).await } else { None };
    let resolver = Arc::new(Resolver { scope, endpoint: parts.endpoint.clone(), netmap: parts.netmap.clone(), mode: parts.mode.clone() });
    let mut local = vec![IpAddr::V4(own)];
    if client && cfg!(target_os = "linux") {
        local.extend(i3t_underlay::ifaddr::interface_addresses().into_iter().map(|i| i.ip));
    }
    tokio::spawn(async move {
        let socket = Arc::new(socket);
        let mut tasks = JoinSet::new();
        let mut buf = [0; MAX_QUERY + 1];
        let allowed = |from: SocketAddr| from.ip().is_loopback() || local.contains(&from.ip());
        loop {
            tokio::select! {
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                udp = socket.recv_from(&mut buf), if tasks.len() < 64 => {
                    let Ok((len, addr)) = udp else { break };
                    if len > MAX_QUERY || !allowed(addr) { continue; }
                    let (socket, resolver, query) = (socket.clone(), resolver.clone(), buf[..len].to_vec());
                    tasks.spawn(async move {
                        if let Some(reply) = resolver.reply(&query).await { let _ = socket.send_to(&reply, addr).await; }
                    });
                }
                stream = tcp.accept(), if tasks.len() < 64 => {
                    let Ok((mut stream, addr)) = stream else { break };
                    if !allowed(addr) { continue; }
                    let resolver = resolver.clone();
                    tasks.spawn(async move { let _ = timeout(DEADLINE + Duration::from_secs(1), answer_tcp(&mut stream, &resolver)).await; });
                }
            }
        }
    })
}

async fn answer_tcp(socket: &mut TcpStream, resolver: &Resolver) -> io::Result<()> {
    let query = read_frame(socket, MAX_QUERY).await?;
    if let Some(reply) = resolver.reply(&query).await {
        write_frame(socket, &reply).await?;
    }
    socket.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_partial_query_cannot_outlive_a_policy_or_readiness_change() {
        use crate::control::testing::netmap;
        use i3t_vnet::engine::Gate;
        for change_policy in [false, true] {
            let map = Arc::new(netmap(1));
            let (tx, snapshots) = watch::channel(map.clone());
            let gate = Gate::new(true);
            gate.set(true);
            let (mut writer, mut reader) = tokio::io::duplex(64);
            writer.write_u16(12).await.unwrap();
            let mut policy = QueryPolicy { map, snapshots, changes: gate.changes() };
            let pending = policy.while_current(async { read_frame(&mut reader, MAX_QUERY).await.ok() });
            tokio::pin!(pending);
            tokio::select! {
                biased;
                _ = &mut pending => panic!("incomplete frame must wait"),
                () = tokio::task::yield_now() => {}
            }
            if change_policy {
                tx.send_replace(Arc::new(netmap(2)));
                tx.send_replace(Arc::new(netmap(3)));
            } else {
                gate.set(false);
                gate.set(true);
            }
            writer.write_all(&[0; 12]).await.unwrap();
            assert!(pending.await.is_none());
        }
    }

    #[tokio::test]
    async fn only_split_updates_can_continue_a_partial_query() {
        use crate::control::testing::netmap;
        use i3t_vnet::engine::Gate;
        let map = Arc::new(netmap(1));
        let (tx, snapshots) = watch::channel(map.clone());
        let gate = Gate::new(true);
        gate.set(true);
        let mut policy = QueryPolicy { map, snapshots, changes: gate.changes() };
        let (mut writer, mut reader) = tokio::io::duplex(64);
        writer.write_u16(12).await.unwrap();
        {
            let pending = policy.while_current(async { read_frame(&mut reader, MAX_QUERY).await.ok() });
            tokio::pin!(pending);
            for version in 1..=3 {
                if version > 1 {
                    tx.send_replace(Arc::new(Netmap { split_routes_revision: version - 1, ..netmap(version) }));
                }
                tokio::select! {
                    biased;
                    _ = &mut pending => panic!("分流表更新不能打断部分读完的帧"),
                    () = tokio::task::yield_now() => {}
                }
            }
            writer.write_all(&[7; 12]).await.unwrap();
            drop(writer);
            assert_eq!(pending.await.unwrap(), [7; 12]);
        }
        // 同一查询的下个阶段也要以最后跟进的快照为准。
        tx.send_replace(Arc::new(Netmap { split_routes_revision: 3, ..netmap(4) }));
        assert_eq!(policy.while_current(async { Some(1) }).await, Some(1));
        let mut changed = Netmap { split_routes_revision: 4, ..netmap(5) };
        changed.internet.revision = 1;
        tx.send_replace(Arc::new(changed));
        assert_eq!(policy.while_current(async { Some(2) }).await, None);
    }

    #[test]
    fn company_suffix_requires_a_label_boundary() {
        assert!(matches("office.example", "Office.Example."));
        assert!(matches("nas.office.example", "office.example"));
        assert!(!matches("notoffice.example", "office.example"));
        assert!(!matches("office.example.net", "office.example"));
    }
}
