//! 一个数据报上下文在出口这一侧的一生。
//!
//! 一个上下文就是出口上的一个 UDP 端口。发起节点发来的每个数据报带着它要去的目标，都从这个端口发出去，
//! 所以不同的目标看到的来源端口是同一个（与目的地址无关的映射）；目标发回来的报文带着来源送回发起节点。
//!
//! 每个目标第一次出现时按和流一样的规则检查一遍（出口有没有启用、端口、解析之后的地址、局域网开关、端口转发有没有下发），
//! 结果记一分钟：通过的直接发，没通过的直接丢。netmap 里只有入口分流表变化时保留缓存，其他配置变化时重新检查。
//! 放行它们的能力被收回了的（出口、局域网开关、端口转发，见 `grant` 模块）当场作废，从它们回来的报文也不再收。
//! 检查是在上下文自己的任务里做的：目标是一个还没解析过的域名时，这个上下文后面的报文要等它解析完，
//! 等的时候排在上下文的队列里，队列满了丢新来的。别的上下文不受影响。
//!
//! 回来的报文只收"往它发过报文的地址"发来的：别的地址发到这个端口上的东西和发起节点没有关系，不替它们转。
//!
//! 上下文没有报文往来超过 [`IDLE_TIMEOUT`] 就回收，发起方下次要用时再开。
//!
//! 对组网里的节点开着（监听在本节点的虚拟 IP 或者全部地址上）、目标是别的节点的 UDP 端口转发要接力：目标第一次出现时，本节点到转发的目标节点开一个自己的
//! 数据报上下文（访问规则两段都要允许），之后发往这个端口的报文都从那个上下文转过去，回来的报文报成从这个端口来的。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use i3t_conn::contract::{DatagramSender, Datagrams};
use i3t_conn::{Connector, RecvStream, SendStream};
use i3t_flow::datagram::{Context, ContextEnd, ContextSender, Opener, OutboundSocket, Received};
use i3t_model::Netmap;
use i3t_model::netmap::ForwardProtocol;
use i3t_proto::NodeId;
use i3t_proto::flow::{Class, Host, Origin, Reason, Reply, Status, Target};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time;

use crate::grant::Grant;
use crate::handler::{check_allow_list, forward_at_node_port, virtual_forward_target};
use crate::limits::Limits;
use crate::outbound::{Asker, Outbound};
use crate::stats::Counters;
use crate::system::System;

/// 上下文没有报文往来多久之后回收。
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// 一个对端同时能开多少个上下文。每个上下文占一个 UDP 端口（一个文件描述符）、一块接收缓冲和一个队列，
/// 所以要有上限：对端再怎么开，占掉的也就是这么多。
///
/// 对端的入口按"每个客户端地址一个上下文"开 UDP 端口转发的会话，一条对外开放的转发最多开
/// `i3t_access` 里每条转发的会话上限（64）这么多。这里取它的两倍：一条转发被人占满时，
/// 该节点经本节点发起的其他 UDP 流量（SOCKS5 UDP 关联、其他转发）仍留有一半配额，不会随之不可用。
pub(crate) const MAX_CONTEXTS_PER_PEER: usize = 128;

/// 一个上下文最多记多少个目标的检查结果。满了就全部清掉重新记，和域名解析的缓存一个做法。
const MAX_DESTINATIONS: usize = 256;

/// 一个目标的检查结果用多久。域名隔这么久重新解析一次，被拒绝的目标隔这么久再检查一次。
const VERDICT_TTL: Duration = Duration::from_secs(60);

/// 一个 UDP 报文最长这么多，收的缓冲区按它开。
const MAX_UDP_PAYLOAD: usize = 65_535;

/// 接力的上下文送回来、等着交给发起节点的报文最多排这么多个。
const ONWARD_BACKLOG: usize = 64;

/// 每个对端开着多少个上下文。
#[derive(Debug, Default)]
pub(crate) struct ContextLimit {
    open: Mutex<HashMap<NodeId, usize>>,
}

impl ContextLimit {
    /// 为 `peer` 申请一个上下文配额。已达上限时返回 `None`；返回的守卫被丢弃时归还配额。
    pub(crate) fn acquire(&self, peer: NodeId) -> Option<ContextSlot<'_>> {
        let mut open = self.open.lock().expect("context limit mutex poisoned");
        let count = open.entry(peer).or_insert(0);
        if *count >= MAX_CONTEXTS_PER_PEER {
            return None;
        }
        *count += 1;
        Some(ContextSlot { limit: self, peer })
    }
}

/// 一个开着的上下文占着的名额。
#[derive(Debug)]
pub(crate) struct ContextSlot<'a> {
    limit: &'a ContextLimit,
    peer: NodeId,
}

impl Drop for ContextSlot<'_> {
    fn drop(&mut self) {
        let mut open = self.limit.open.lock().expect("context limit mutex poisoned");
        if let Some(count) = open.get_mut(&self.peer) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.peer);
            }
        }
    }
}

/// 一个目标检查之后的结论。
#[derive(Debug, Clone, Copy)]
enum Outcome {
    /// 可以发，报文实际发到 `real`。`exit_traffic` 为真时这是出口流量（互联网或局域网目标），要记配额。
    Allowed {
        real: SocketAddr,
        exit_traffic: bool,
        grant: Grant,
    },
    /// 对组网里的节点开着、目标是 `node` 的 UDP 端口转发：经本节点到 `node` 的上下文接力。
    Onward {
        forward: u32,
        node: NodeId,
        grant: Grant,
    },
    Refused,
}

impl Outcome {
    /// 放行凭的是什么；没有放行时是 `None`。
    const fn grant(&self) -> Option<&Grant> {
        match self {
            Self::Allowed { grant, .. } | Self::Onward { grant, .. } => Some(grant),
            Self::Refused => None,
        }
    }
}

/// 往它发过报文的一个地址：从它回来的报文报成什么来源，那是不是出口流量，以及当初凭什么放行的。
#[derive(Debug, Clone)]
struct Source {
    /// 检查通过的那个地址（经过 [`System::udp_route`] 之前的）。
    addr: SocketAddr,
    target: Target,
    exit_traffic: bool,
    grant: Grant,
}

#[derive(Debug)]
struct Verdict {
    outcome: Outcome,
    expires: Instant,
}

/// 一个上下文记着的目标：检查的结论，以及哪些地址发回来的报文可以收。
#[derive(Debug, Default)]
struct Destinations {
    /// 这些结论仍适用的快照。没有快照时，下次发送前重新检查。
    netmap: Option<Arc<Netmap>>,
    /// 这些结论是按程序自己的 UDP 监听的哪一版得出的（`i3t_access::OwnListeners::generation`）。
    listeners_generation: u64,
    verdicts: HashMap<Target, Verdict>,
    /// 往它发过报文的地址，以及从它回来的报文报成什么来源。
    sources: HashMap<SocketAddr, Source>,
}

impl Destinations {
    /// 收到快照和发包时都跟进。仅入口的分流表变化不会影响出口的判定，也不能丢掉途中其他目标的回包。
    /// 若 watch 合并过多版快照，中间可能收回过权限，仍按原来的方式重新检查。
    fn observe(&mut self, netmap: &Arc<Netmap>) {
        let Some(old) = &self.netmap else { return };
        if Arc::ptr_eq(old, netmap) {
            return;
        }
        let unchanged = netmap == old || netmap.is_split_only_update_of(old);
        self.netmap = unchanged.then(|| Arc::clone(netmap));
    }

    /// 出口的能力、端口、访问关系等可能变了，之前的结论全部作废。
    ///
    /// 程序自己的 UDP 监听变了（`listeners` 是那张表的版本）：和它有关的只有"本节点的端口"和局域网目标，
    /// 这两种的结论下次重新得出；记着的来源只去掉现在成了程序自己的监听的那些（`held`）。别的都不动：
    /// 一个上下文往好几个目标发报文，全清掉的话，别的目标在路上的回包就送不回去了。
    fn follow(&mut self, netmap: &Arc<Netmap>, listeners: u64, held: impl Fn(SocketAddr) -> bool) {
        self.observe(netmap);
        if self.netmap.is_none() {
            self.netmap = Some(Arc::clone(netmap));
            self.listeners_generation = listeners;
            self.verdicts.clear();
            self.sources.clear();
        } else if self.listeners_generation != listeners {
            self.listeners_generation = listeners;
            self.verdicts.retain(|target, _| !matches!(target, Target::Node { .. } | Target::Lan { .. }));
            self.sources.retain(|_, source| !(matches!(source.grant, Grant::NodeService | Grant::Lan) && held(source.addr)));
        }
    }

    fn verdict(&self, target: &Target, now: Instant) -> Option<Outcome> {
        self.verdicts.get(target).filter(|verdict| verdict.expires > now).map(|verdict| verdict.outcome)
    }

    fn remember(&mut self, target: Target, outcome: Outcome, now: Instant) {
        if self.verdicts.len() >= MAX_DESTINATIONS && !self.verdicts.contains_key(&target) {
            self.verdicts.clear();
            self.sources.clear();
        }
        self.verdicts.insert(target, Verdict { outcome, expires: now + VERDICT_TTL });
    }

    /// 按新的 netmap 去掉放行凭据已经不成立的结论和来源：发往它们的报文下次重新检查（会被拒绝），
    /// 从它们回来的报文不再送回发起节点。返回去掉了几项。
    fn withdraw(&mut self, netmap: &Arc<Netmap>, peer: NodeId) -> usize {
        self.observe(netmap);
        let holds = |grant: &Grant| grant.withdrawn(netmap, peer, ForwardProtocol::Udp, None).is_none();
        let before = self.verdicts.len() + self.sources.len();
        self.verdicts.retain(|_, verdict| verdict.outcome.grant().is_none_or(holds));
        self.sources.retain(|_, source| holds(&source.grant));
        before - self.verdicts.len() - self.sources.len()
    }
}

/// 一个上下文里来往了多少报文。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Tally {
    pub to_target: u64,
    pub from_target: u64,
    /// 没有通过检查、被丢掉的。
    pub refused: u64,
}

/// 一个上下文是怎么结束的。
#[derive(Debug)]
pub(crate) enum Ended {
    /// 没有报文往来超过了时限，出口这一侧回收了它。
    Idle,
    /// 发起方结束了它，或者连接断了。
    Peer(ContextEnd),
    /// 访问规则不再允许发起节点访问本节点。
    Revoked,
}

/// 一个开着的上下文。
pub(crate) struct Session<'a, S, C: Datagrams> {
    pub outbound: &'a Outbound<S>,
    pub netmap: watch::Receiver<Arc<Netmap>>,
    pub counters: &'a Counters,
    pub limits: &'a Limits,
    /// 接力 UDP 端口转发时到目标节点开上下文用的；没有时这种转发上的报文被拒绝。
    pub opener: Option<&'a Opener<C>>,
    pub peer: NodeId,
    /// 发起方的上下文的等级和来源说明，接力时原样带过去。
    pub class: Class,
    pub origin: Origin,
    pub socket: OutboundSocket,
    pub idle_timeout: Duration,
}

/// 到一个端口转发的目标节点的接力上下文。它的任务把回来的报文放进会话的队列；丢掉它，任务就正常关掉上下文
/// （目标节点看到的是正常结束，不算异常）。
struct OnwardLeg<T> {
    /// 回来的报文报成从哪里来：开它时发起节点发往的那个虚拟 IP 上的端口。
    source: Target,
    /// 当初凭哪条端口转发放行的。它不成立了，这个接力上下文就关掉。
    grant: Grant,
    sender: ContextSender<T>,
    task: JoinHandle<()>,
    /// 丢掉它就是叫任务关掉上下文。
    _stop: oneshot::Sender<()>,
}

/// 接力回来的一个报文：报成从哪里来（发起节点当初发往的那个虚拟 IP 上的端口），和内容。
type Returned = (Target, Bytes);

impl<S: System, C: Connector + Datagrams> Session<'_, S, C> {
    /// 在上下文和它的 UDP 端口之间搬运报文，直到上下文结束。返回时上下文和端口都已经关掉。
    pub(crate) async fn run<Snd: SendStream, Rcv: RecvStream, T: DatagramSender>(
        self,
        mut context: Context<Snd, Rcv, T>,
    ) -> (Ended, Tally) {
        let mut revocations = self.netmap.clone();
        let sender = context.sender();
        let mut destinations = Destinations::default();
        let mut tally = Tally::default();
        let mut buf = vec![0; MAX_UDP_PAYLOAD];
        let mut legs: HashMap<u32, OnwardLeg<C::Sender>> = HashMap::new();
        let (returns, mut returned) = mpsc::channel::<Returned>(ONWARD_BACKLOG);
        let idle = time::sleep(self.idle_timeout);
        tokio::pin!(idle);
        let mut following = true;
        loop {
            let forwarded = tokio::select! {
                biased;
                changed = revocations.changed(), if following => {
                    match changed {
                        // 发送端没了说明节点在关闭，不是权限变了。上下文留给连接的关闭去结束。
                        Err(_) => following = false,
                        Ok(()) => {
                            let netmap = Arc::clone(&revocations.borrow_and_update());
                            if !netmap.peer(self.peer).is_some_and(|initiator| initiator.inbound) {
                                tracing::info!(peer = %self.peer, "访问规则不再允许这个节点访问本节点，重置它的数据报上下文");
                                context.abort(Reason::AccessRevoked);
                                return (Ended::Revoked, tally);
                            }
                            self.withdraw(&netmap, &mut destinations, &mut legs);
                        }
                    }
                    false
                }
                received = context.recv() => match received {
                    Ok(datagram) => self.send_to_target(&datagram, &mut destinations, &mut tally, Onward { legs: &mut legs, returns: &returns }).await,
                    Err(end) => return (Ended::Peer(end), tally),
                },
                Some((source, payload)) = returned.recv() => match sender.send(&source, &payload).await {
                    Ok(()) => {
                        tally.from_target += 1;
                        self.counters.datagram_from_target(payload.len());
                        true
                    }
                    Err(error) => {
                        tracing::debug!(peer = %self.peer, %error, "向发起节点返回接力报文失败");
                        false
                    }
                },
                received = self.socket.recv_from(&mut buf) => match received {
                    Ok((len, from)) => self.return_from_target(from, &buf[..len], &sender, &destinations, &mut tally).await,
                    Err(error) => {
                        // 有的系统把上一次发送引起的"端口不可达"报在这里。它不影响这个端口继续用。
                        tracing::debug!(peer = %self.peer, %error, "数据报上下文的 UDP 端口收报文时出错");
                        false
                    }
                },
                () = &mut idle => {
                    context.close().await;
                    return (Ended::Idle, tally);
                }
            };
            // 只有真的搬过去了的报文才算往来：一直被拒绝的上下文照样到时回收。
            if forwarded {
                idle.as_mut().reset(time::Instant::now() + self.idle_timeout);
            }
        }
    }

    /// netmap 变了：放行凭据不再成立的目标当场作废，接力到端口转发目标节点的上下文跟着关掉。
    fn withdraw(&self, netmap: &Arc<Netmap>, destinations: &mut Destinations, legs: &mut HashMap<u32, OnwardLeg<C::Sender>>) {
        let legs_before = legs.len();
        legs.retain(|_, leg| leg.grant.withdrawn(netmap, self.peer, ForwardProtocol::Udp, None).is_none());
        let removed = destinations.withdraw(netmap, self.peer) + (legs_before - legs.len());
        if removed > 0 {
            tracing::info!(peer = %self.peer, removed, "数据报目标的放行权限已收回，将停止双向转发");
        }
    }

    /// 把发起节点发来的一个报文发往它的目标。返回有没有发出去。
    async fn send_to_target(&self, datagram: &Received, destinations: &mut Destinations, tally: &mut Tally, onward: Onward<'_, C>) -> bool {
        let netmap = Arc::clone(&self.netmap.borrow());
        let listeners = self.outbound.own_listeners().generation(ForwardProtocol::Udp);
        destinations.follow(&netmap, listeners, |addr| self.outbound.own_listener_holds(ForwardProtocol::Udp, addr));
        let now = Instant::now();
        let outcome = match destinations.verdict(&datagram.target, now) {
            Some(outcome) => outcome,
            None => {
                let outcome = match self.check(&netmap, &datagram.target).await {
                    Ok(Checked::Address(Destination { addr, source, exit_traffic, grant })) => {
                        let real = self.outbound.udp_route(addr);
                        destinations.sources.insert(real, Source { addr, target: source, exit_traffic, grant });
                        Outcome::Allowed { real, exit_traffic, grant }
                    }
                    Ok(Checked::Onward { forward, node, grant }) => Outcome::Onward { forward, node, grant },
                    Err(reply) => {
                        self.counters.failed(reply.status);
                        tracing::info!(
                            peer = %self.peer,
                            kind = datagram.target.kind(),
                            status = ?reply.status,
                            detail = %reply.detail,
                            "已拒绝发往目标的数据报；{VERDICT_TTL:?} 内发往该目标的报文将直接丢弃"
                        );
                        Outcome::Refused
                    }
                };
                destinations.remember(datagram.target.clone(), outcome, now);
                outcome
            }
        };
        let (real, exit_traffic) = match outcome {
            Outcome::Allowed { real, exit_traffic, .. } => (real, exit_traffic),
            Outcome::Onward { forward, node, grant } => return self.relay_onward(datagram, (forward, node, grant), tally, onward).await,
            Outcome::Refused => {
                tally.refused += 1;
                self.counters.datagram_refused();
                return false;
            }
        };
        if exit_traffic && !self.limits.admit_datagram(datagram.payload.len()) {
            self.counters.datagram_limited();
            tracing::trace!(peer = %self.peer, "已丢弃发往目标的数据报：出口配额已耗尽");
            return false;
        }
        match self.socket.send_to(&datagram.payload, real).await {
            Ok(()) => {
                tally.to_target += 1;
                self.counters.datagram_to_target(datagram.payload.len());
                true
            }
            Err(error) => {
                tracing::debug!(peer = %self.peer, kind = datagram.target.kind(), %error, "发送数据报失败");
                false
            }
        }
    }

    /// 把 UDP 端口上收到的一个报文送回发起节点。返回有没有送出去。
    async fn return_from_target<T: DatagramSender>(
        &self,
        from: SocketAddr,
        payload: &[u8],
        sender: &ContextSender<T>,
        destinations: &Destinations,
        tally: &mut Tally,
    ) -> bool {
        let Some(source) = destinations.sources.get(&from) else {
            tracing::trace!(peer = %self.peer, "已丢弃 UDP 端口收到的报文：来源地址无对应的发送记录");
            return false;
        };
        if source.exit_traffic && !self.limits.admit_datagram(payload.len()) {
            self.counters.datagram_limited();
            tracing::trace!(peer = %self.peer, "已丢弃目标返回的数据报：出口配额已耗尽");
            return false;
        }
        match sender.send(&source.target, payload).await {
            Ok(()) => {
                tally.from_target += 1;
                self.counters.datagram_from_target(payload.len());
                true
            }
            Err(error) => {
                tracing::debug!(peer = %self.peer, %error, "向发起节点返回目标报文失败");
                false
            }
        }
    }

    /// 经接力上下文把报文转给端口转发的目标节点。上下文还没有（或者已经结束了）就新开一个；开不成时这个报文丢掉。
    async fn relay_onward(&self, datagram: &Received, via: (u32, NodeId, Grant), tally: &mut Tally, onward: Onward<'_, C>) -> bool {
        let Onward { legs, returns } = onward;
        let (forward, node, grant) = via;
        // 转发改了监听的端口（编号没变）时，回来的报文要报新的来源，所以也重开。
        if legs.get(&forward).is_none_or(|leg| leg.task.is_finished() || leg.source != datagram.target || leg.grant != grant) {
            let Some(opener) = self.opener else { return false };
            // 开上下文要等目标节点答应；这期间这个会话后面的报文排在它自己的队列里。
            let mut context = match opener.open(node, self.class, self.origin.clone()).await {
                Ok(context) => context,
                Err(error) => {
                    tracing::info!(peer = %self.peer, %node, forward, ?error, "到端口转发目标节点建立数据报上下文失败，已丢弃该报文");
                    legs.remove(&forward);
                    return false;
                }
            };
            tracing::debug!(peer = %self.peer, %node, forward, "接力 UDP 端口转发的上下文建立");
            let (source, returns) = (datagram.target.clone(), returns.clone());
            let sender = context.sender();
            let (stop, mut stopped) = oneshot::channel::<()>();
            let task = tokio::spawn({
                let source = source.clone();
                async move {
                    loop {
                        tokio::select! {
                            received = context.recv() => match received {
                                Ok(received) => {
                                    if returns.send((source.clone(), received.payload)).await.is_err() {
                                        return context.close().await;
                                    }
                                }
                                Err(_) => return,
                            },
                            _ = &mut stopped => return context.close().await,
                        }
                    }
                }
            });
            legs.insert(forward, OnwardLeg { source, grant, sender, task, _stop: stop });
        }
        let Some(leg) = legs.get(&forward) else { return false };
        match leg.sender.send(&Target::Forward { id: forward }, &datagram.payload).await {
            Ok(()) => {
                tally.to_target += 1;
                self.counters.datagram_to_target(datagram.payload.len());
                true
            }
            Err(error) => {
                tracing::debug!(peer = %self.peer, %node, forward, %error, "向端口转发目标节点转发报文失败，后续报文将重新建立上下文");
                legs.remove(&forward);
                false
            }
        }
    }

    /// 检查一个目标。访问规则、本节点的能力和出站策略都和流的一样。
    async fn check(&self, netmap: &Netmap, target: &Target) -> Result<Checked, Reply> {
        let Some(initiator) = netmap.peer(self.peer).filter(|initiator| initiator.inbound) else {
            return Err(Reply::new(Status::AccessDenied, "访问规则不允许发起节点访问这个节点"));
        };
        let (addr, grant) = match target {
            Target::Internet { host, port } => {
                let addr = self.outbound.udp_internet(netmap, host, *port, Asker::Peer(self.peer)).await?;
                // 目标写的是域名时，回来的报文报的是解析出来的地址。
                let source = Target::Internet { host: Host::Ip(addr.ip()), port: addr.port() };
                return Ok(Checked::Address(Destination { addr, source, exit_traffic: true, grant: Grant::Internet { port: *port } }));
            }
            Target::Lan { addr } => {
                let addr = self.outbound.lan_target(netmap, *addr, ForwardProtocol::Udp)?;
                return Ok(Checked::Address(Destination { addr, source: target.clone(), exit_traffic: true, grant: Grant::Lan }));
            }
            Target::Node { port } => match forward_at_node_port(netmap, *port, ForwardProtocol::Udp, self.outbound.own_listeners()) {
                Some(forward) if forward.target != netmap.me.id => {
                    // 访问规则两段：发起节点能访问本节点（上面查过），本节点能访问目标节点。目标节点还会按编号再查一遍。
                    check_allow_list(initiator, forward)?;
                    if !netmap.peer(forward.target).is_some_and(|target| target.outbound) {
                        return Err(Reply::new(
                            Status::UnknownForward,
                            "这条端口转发的目标节点不在本节点的 netmap 里，或者访问规则不允许本节点访问它",
                        ));
                    }
                    let grant = Grant::VirtualForward { id: forward.id, bind: forward.bind, target: forward.target, addr: None };
                    return Ok(Checked::Onward { forward: forward.id, node: forward.target, grant });
                }
                Some(forward) => {
                    let addr = virtual_forward_target(netmap, initiator, forward)?.addr;
                    self.outbound.forwardable(addr)?;
                    (addr, Grant::VirtualForward { id: forward.id, bind: forward.bind, target: forward.target, addr: Some(addr) })
                }
                None => (self.outbound.udp_node(*port)?, Grant::NodeService),
            },
            Target::Forward { id } => {
                let listed = netmap
                    .me
                    .forward_targets
                    .iter()
                    .find(|entry| entry.id == *id && entry.listener == self.peer && entry.protocol == ForwardProtocol::Udp);
                match listed {
                    Some(entry) => {
                        self.outbound.forwardable(entry.addr)?;
                        (entry.addr, Grant::Forward { id: *id, addr: entry.addr })
                    }
                    None => return Err(Reply::new(Status::UnknownForward, "没有下发给这个节点、由发起节点监听的这条 UDP 端口转发")),
                }
            }
        };
        Ok(Checked::Address(Destination { addr, source: target.clone(), exit_traffic: false, grant }))
    }
}

/// 发送时要用到的接力上下文：已经开着的，和回来的报文排的队。
struct Onward<'a, C: Datagrams> {
    legs: &'a mut HashMap<u32, OnwardLeg<C::Sender>>,
    returns: &'a mpsc::Sender<Returned>,
}

/// 一个目标检查之后去哪里。
enum Checked {
    Address(Destination),
    Onward { forward: u32, node: NodeId, grant: Grant },
}

/// 一个通过了检查的目标。
struct Destination {
    /// 报文发往的地址（经过 [`System::udp_route`] 之前的）。
    addr: SocketAddr,
    /// 从它回来的报文带给发起节点的来源。
    source: Target,
    /// 这是出口流量（互联网或局域网目标）。
    exit_traffic: bool,
    grant: Grant,
}

impl Ended {
    /// 发起方结束上下文时带的原因码里，[`Reason::Cancelled`] 之外的才值得当成异常记下来。
    pub(crate) fn is_abnormal(&self) -> bool {
        match self {
            Self::Idle | Self::Peer(ContextEnd::Finished) => false,
            Self::Revoked => true,
            Self::Peer(ContextEnd::Aborted(aborted)) => aborted.code().0 != Reason::Cancelled.to_wire(),
            // `ContextEnd` 后续可能新增结束类型；无法识别的统一按异常结束处理。
            Self::Peer(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(raw: u32) -> NodeId {
        NodeId::new(raw).unwrap()
    }

    #[test]
    fn a_peer_may_hold_a_bounded_number_of_contexts_and_gets_slots_back_when_they_end() {
        let limit = ContextLimit::default();
        let mut slots: Vec<_> = (0..MAX_CONTEXTS_PER_PEER).map(|_| limit.acquire(node(1)).expect("还没到上限")).collect();
        assert!(limit.acquire(node(1)).is_none(), "到了上限");
        assert!(limit.acquire(node(2)).is_some(), "别的对端各算各的");

        slots.pop();
        assert!(limit.acquire(node(1)).is_some(), "结束一个就空出一个");
        drop(slots);
        assert!(limit.open.lock().unwrap().is_empty(), "没有上下文的对端不留记录");
    }

    #[test]
    fn verdicts_expire_and_are_forgotten_when_the_netmap_changes_or_the_table_is_full() {
        let target = |port| Target::Node { port };
        let real: SocketAddr = "192.168.77.5:53".parse().unwrap();
        let mut destinations = Destinations::default();
        let now = Instant::now();

        let allowed = Outcome::Allowed { real, exit_traffic: false, grant: Grant::NodeService };
        let source = || Source { addr: real, target: target(53), exit_traffic: false, grant: Grant::NodeService };
        destinations.remember(target(53), allowed, now);
        destinations.remember(target(54), Outcome::Refused, now);
        destinations.sources.insert(real, source());
        assert!(matches!(destinations.verdict(&target(53), now), Some(Outcome::Allowed { real: addr, .. }) if addr == real));
        assert!(matches!(destinations.verdict(&target(54), now + VERDICT_TTL - Duration::from_millis(1)), Some(Outcome::Refused)));
        assert!(destinations.verdict(&target(54), now + VERDICT_TTL).is_none(), "过了时限要重新检查");
        assert!(destinations.verdict(&target(55), now).is_none());

        // 表满了：全部清掉，只留新来的。
        for port in 100..100 + u16::try_from(MAX_DESTINATIONS).unwrap() {
            destinations.remember(target(port), Outcome::Refused, now);
        }
        assert!(destinations.verdicts.len() <= MAX_DESTINATIONS);
        assert!(destinations.verdict(&target(53), now).is_none() && destinations.sources.is_empty());

        // netmap 换了一版：结论和可以收的来源都作废。
        destinations.remember(target(53), allowed, now);
        destinations.sources.insert(real, source());
        let mut netmap = Arc::new(netmap());
        let nothing_held = |_: SocketAddr| false;
        destinations.follow(&netmap, 0, nothing_held);
        assert!(destinations.verdicts.is_empty() && destinations.sources.is_empty());
        destinations.remember(target(53), allowed, now);
        destinations.follow(&netmap, 0, nothing_held);
        assert_eq!(destinations.verdicts.len(), 1, "同一版 netmap 不清");
        Arc::make_mut(&mut netmap).version += 1;
        destinations.follow(&netmap, 0, nothing_held);
        assert!(destinations.verdicts.is_empty());
    }

    #[test]
    fn a_change_in_the_programs_own_listeners_redoes_node_and_lan_verdicts_only_and_keeps_replies_on_their_way() {
        let at = |text: &str| text.parse::<SocketAddr>().unwrap();
        let internet = Target::Internet { host: Host::Ip(at("93.184.216.34:443").ip()), port: 443 };
        let (node, lan, forward) = (Target::Node { port: 53 }, Target::Lan { addr: at("192.168.77.20:161") }, Target::Forward { id: 7 });
        let grants = [
            (internet.clone(), at("93.184.216.34:443"), Grant::Internet { port: 443 }),
            (node.clone(), at("192.168.77.5:53"), Grant::NodeService),
            (lan.clone(), at("192.168.77.20:161"), Grant::Lan),
            (forward.clone(), at("127.0.0.1:5353"), Grant::Forward { id: 7, addr: at("127.0.0.1:5353") }),
        ];
        let netmap = Arc::new(netmap());
        let now = Instant::now();
        let filled = || {
            let mut destinations = Destinations::default();
            destinations.follow(&netmap, 0, |_| false);
            for (target, addr, grant) in grants.clone() {
                destinations.remember(target.clone(), Outcome::Allowed { real: addr, exit_traffic: false, grant }, now);
                destinations.sources.insert(addr, Source { addr, target, exit_traffic: false, grant });
            }
            destinations
        };

        // 别的监听变了，记着的地址上没有：两种和监听有关的结论重新得出，回包的来源一个不少。
        let mut destinations = filled();
        destinations.follow(&netmap, 1, |_| false);
        assert!(destinations.verdict(&internet, now).is_some() && destinations.verdict(&forward, now).is_some());
        assert!(destinations.verdict(&node, now).is_none() && destinations.verdict(&lan, now).is_none());
        assert_eq!(destinations.sources.len(), 4);

        // 本节点的那个端口上现在是程序自己的监听：只有它的来源去掉。
        let mut destinations = filled();
        destinations.follow(&netmap, 1, |addr| addr == at("192.168.77.5:53"));
        let kept: Vec<bool> = grants.iter().map(|(_, addr, _)| destinations.sources.contains_key(addr)).collect();
        assert_eq!(kept, [true, false, true, true]);

        // 互联网目标和端口转发的地址即使被说成"是"，也和程序自己的监听无关，不动。
        let mut destinations = filled();
        destinations.follow(&netmap, 1, |_| true);
        let kept: Vec<bool> = grants.iter().map(|(_, addr, _)| destinations.sources.contains_key(addr)).collect();
        assert_eq!(kept, [true, false, false, true]);

        // 同时下发分流表时，仍须单独核对程序自己的监听。
        let mut destinations = filled();
        let next = Arc::new(Netmap { version: netmap.version + 1, split_routes_revision: 1, ..(*netmap).clone() });
        destinations.follow(&next, 1, |addr| addr == at("192.168.77.20:161"));
        let kept: Vec<bool> = grants.iter().map(|(_, addr, _)| destinations.sources.contains_key(addr)).collect();
        assert_eq!(kept, [true, true, false, true]);
        assert!(destinations.verdict(&lan, now).is_none());
    }

    #[test]
    fn split_updates_preserve_unaffected_datagrams_but_never_mask_other_changes() {
        let mut netmap = Arc::new(crate::grant::tests::netmap());
        let mut destinations = Destinations::default();
        let addr: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let target = Target::Internet { host: Host::Ip(addr.ip()), port: addr.port() };
        let grant = Grant::Internet { port: addr.port() };
        let now = Instant::now();
        destinations.follow(&netmap, 0, |_| false);
        destinations.remember(target.clone(), Outcome::Allowed { real: addr, exit_traffic: true, grant }, now);
        destinations.sources.insert(addr, Source { addr, target: target.clone(), exit_traffic: true, grant });

        // 两次发送之间可以收到多次分流更新。已跟进每版时保留原结论和来源，并及时释放旧快照。
        for _ in 0..2 {
            let old = Arc::downgrade(&netmap);
            let next = Arc::make_mut(&mut netmap);
            next.version += 1;
            next.split_routes_revision += 1;
            assert_eq!(destinations.withdraw(&netmap, node(1)), 0);
            assert!(old.upgrade().is_none());
        }
        destinations.follow(&netmap, 0, |_| false);
        assert!(destinations.verdict(&target, now).is_some() && destinations.sources.contains_key(&addr));

        // 与分流表同时下发的撤权要立即生效，无须等待发下一个报文。
        let next = Arc::make_mut(&mut netmap);
        next.version += 1;
        next.split_routes_revision += 1;
        next.me.exit.as_mut().unwrap().ports = Some(vec![80]);
        assert_eq!(destinations.withdraw(&netmap, node(1)), 2);
        assert!(destinations.verdicts.is_empty() && destinations.sources.is_empty());

        // 授权恢复时，缓存的拒绝也必须重新检查，即使先收到待发报文再收到变更通知。
        destinations.follow(&netmap, 0, |_| false);
        destinations.remember(target.clone(), Outcome::Refused, now);
        let next = Arc::make_mut(&mut netmap);
        next.version += 1;
        next.split_routes_revision += 1;
        next.me.exit.as_mut().unwrap().ports = None;
        destinations.follow(&netmap, 0, |_| false);
        assert!(destinations.verdict(&target, now).is_none());

        // 跳过中间版本时，即使当前配置相同也不能复用旧结论。
        destinations.remember(target.clone(), Outcome::Allowed { real: addr, exit_traffic: true, grant }, now);
        let next = Arc::make_mut(&mut netmap);
        next.version += 2;
        next.split_routes_revision += 2;
        destinations.follow(&netmap, 0, |_| false);
        assert!(destinations.verdict(&target, now).is_none());
    }

    /// 一份最小的 netmap。
    fn netmap() -> Netmap {
        use i3t_model::netmap::{LocalNode, Network};
        Netmap {
            version: 7,
            network: Network {
                name: "home".into(),
                domain: "home.i3t".into(),
                cidr: "10.66.0.0/16".parse().unwrap(),
                routing: Default::default(),
                max_relay_hops: 2,
                reach: Default::default(),
                class: None,
                ack_eliciting_threshold: 3,
                max_ack_delay_ms: 2,
                bundle_small_packets: true,
                vnet_offload: true,
                vnet_mtu: 1280,
            },
            me: LocalNode {
                id: node(2),
                name: "gw".into(),
                virtual_ip: [10, 66, 0, 2].into(),
                routing: None,
                reach: None,
                dial_out_only: false,
                relay: None,
                exit: None,
                proxies: Vec::new(),
                forwards: Vec::new(),
                forward_targets: Vec::new(),
                pinned_relays: Vec::new(),
                profile: None,
                shared_relays: Vec::new(),
            },
            peers: Vec::new(),
            relays: Vec::new(),
            relay_clients: Vec::new(),
            no_vnet: Vec::new(),
            internet: Default::default(),
            split_routes: Default::default(),
            split_routes_revision: 0,
        }
    }
}
