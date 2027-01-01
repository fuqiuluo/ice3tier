//! 一轮控制：先看清楚现在的情况，再决定走哪条路，最后安排下一批探测。
//!
//! 顺序是固定的，前一步没有对所有对端做完，不进入后一步：
//!
//! 1. 处理收到的事件（控制任务的主循环，在这之前已经做完），直连和到 relay 的会话推进自己的定时器。
//! 2. [`advance`](View::advance)：到点的超时、过期的限制、已经没有意义的复核全部结束，结果记进账本。
//! 3. [`decide`](View::decide)：按这一版账本评估候选，马上用它决定。中间不再改账本。
//! 4. [`commit`](View::commit)：把决定写进收发路径。
//! 5. [`send_health`](View::send_health)、[`send_checks`](View::send_checks)：按新的路发下一批探测。发不出去这类结果记进账本，下一轮再看。
//!
//! 所以决定不会用到同一轮里已经超时的证据，也不会因为对端的遍历顺序不同而不同。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use i3t_crypto::NodeKey;
use i3t_model::control::{RouteCause, RouteHint};
use i3t_model::netmap::RoutingMode;
use i3t_proto::NodeId;

use super::route::{Reason, RouteKey, Via, View, explain, relay_in_use};
use super::scheduler::Scheduler;
use super::{Control, PeerState};
use crate::RouteChange;
use crate::diag::TestPath;
use crate::routing::{Entry, PathId, Why};
use crate::table::{Hop, Table};

/// 控制任务拆成两半：不再变的那一刻的状态，和要改的各个对端。
pub(super) struct Parts<'a> {
    pub(super) view: View<'a>,
    pub(super) peers: &'a mut HashMap<NodeId, PeerState>,
    pub(super) key: &'a NodeKey,
    pub(super) scheduler: &'a mut Scheduler,
}

impl Control {
    /// 要按此刻的状态改对端时用。`entries` 同 [`Control::view`](Control::view)。
    pub(super) fn parts<'a>(&'a mut self, entries: &'a [Entry], now: Instant) -> Parts<'a> {
        let view = View {
            shared: &self.shared,
            relays: &self.relays,
            legs: &self.legs,
            matrix: &self.matrix,
            broken: &self.broken,
            entries,
            allow_direct: self.allow_direct,
            allow_relay: self.allow_relay,
            max_hops: self.max_hops,
            mode: self.mode,
            uplink: self.uplink.current(),
            topology: self.topology,
            window: self.window,
            now,
        };
        Parts { view, peers: &mut self.peers, key: &self.key, scheduler: &mut self.scheduler }
    }

    /// 重新看一遍到每个对端走哪条路，把变化写进收发路径上的表（见模块文档）。`window`：这一轮是不是一个评估窗口的开始。
    /// 返回有没有变化。
    pub(super) fn update_routes(&mut self, now: Instant, window: bool) -> bool {
        self.window += u64::from(window);
        let held = self.broken.len();
        self.broken.retain(|(_, _, until)| now < *until);
        self.topology += u64::from(self.broken.len() != held);
        self.matrix.expire(now);
        self.sync_links();
        let entries = self.entries(now);
        let Parts { view, peers, key, scheduler } = self.parts(&entries, now);

        let mut claims_changed = false;
        for (&id, peer) in peers.iter_mut() {
            claims_changed |= view.sync_bindings(peer);
            view.advance(id, peer);
        }
        if claims_changed {
            rebuild_direct(&mut view.shared.table_mut(), peers);
        }

        let mut announcements = Vec::new();
        for (&id, peer) in peers.iter_mut() {
            let why = view.decide(id, peer, window);
            announcements.extend(view.commit(id, peer, why).map(|(key, reason)| (id, key, reason)));
            if window {
                let candidates: Vec<_> = peer.paths.candidates.iter().filter_map(|c| view.identity(id, peer, c.path)).collect();
                peer.ledger.prune(now, |key| candidates.contains(&key));
            }
        }

        // 先登记所有对端的请求，再开始发：额度分给谁不取决于遍历的顺序。
        scheduler.begin();
        for (&id, peer) in peers.iter() {
            scheduler.account(id, peer.verifier.in_round(), peer.verifier.queued(), peer.verifier.request(now));
        }
        for (&id, peer) in peers.iter_mut() {
            view.send_health(id, peer, key);
            view.send_checks(id, peer, key, scheduler);
        }

        let changed = !announcements.is_empty();
        for (id, key, reason) in announcements {
            self.announce(id, key, reason);
        }
        changed
    }

    /// 每一次换路都记一条带原因的日志，并且通知订阅的人。
    pub(super) fn announce(&self, peer: NodeId, key: RouteKey, reason: Reason) {
        let route = key.to_route();
        tracing::info!(%peer, path = %key, reason = reason.text.as_str(), "到对端的路变了");
        // 没有人订阅时发送会失败，那就是没有人要听。
        let _subscribers = self.shared.changes.send(RouteChange { peer, route, reason: reason.text, cause: reason.cause });
        self.shared.route_changed.notify_waiters();
    }
}

impl View<'_> {
    /// 选路之前把这个对端到点的超时和状态转换全部做完。之后到做出决定为止，账本不再变。
    fn advance(&self, id: NodeId, peer: &mut PeerState) {
        peer.attachments.expire(self.now);
        if peer.pin.is_some_and(|pin| self.now >= pin.until) {
            tracing::info!(peer = %id, "主动测试的固定路由已到期，自动解除");
            peer.pin = None;
        }
        self.expire_health(id, peer);
        self.expire_checks(id, peer);
        self.review_detour(id, peer);
    }

    /// 把选路的结果写进收发路径。`why` 是这一轮换路的原因。走的路变了就返回新的路和对外公布的原因。
    fn commit(&self, id: NodeId, peer: &mut PeerState, why: Option<Why>) -> Option<(RouteKey, Reason)> {
        let now = self.now;
        let path = peer.selector.current();
        let (policy_key, policy_hop) = path.and_then(|path| self.resolve(id, peer, path)).unwrap_or((RouteKey::None, Hop::None));
        peer.policy_route = policy_key;
        // 若固定路径当前不可达（直连失效或首个 relay 会话断开），则仍按常规选路规则转发，确保尽量保持连通。
        let pinned = peer.pin.and_then(|pin| {
            let path = match pin.path {
                TestPath::Direct => PathId::Direct(peer.direct.active()?.0),
                TestPath::Relays(relays) => PathId::Relays(relays),
            };
            self.resolve(id, peer, path)
        });
        let was_pinned = peer.pinned;
        peer.pinned = pinned.is_some();
        let (key, hop) = pinned.unwrap_or((policy_key, policy_hop));
        let suspended = |path| self.is_suspended(id, peer, PathId::Relays(path));
        let forwarding_doubt = |path| key == peer.route && (peer.health.in_doubt() || suspended(path));
        let doubt = match key {
            RouteKey::None => true,
            RouteKey::Direct(_) => peer.direct.in_doubt(),
            RouteKey::Relay { path, via: Via::Local } => forwarding_doubt(path),
            RouteKey::Relay { path, via: Via::Udp(_) | Via::Tcp(_) } => {
                forwarding_doubt(path) || self.relays.get(&path.first()).is_some_and(|entry| entry.link.in_doubt())
            }
        };
        let changed = key != peer.route;
        // 可疑的路又通了，或者换了一条路（包括从没有路到有路）：把攒着的包补发出去。
        let restored = key != RouteKey::None && (changed || (peer.doubt && !doubt));
        let mut announced = None;
        if changed {
            // 刚有路时先连上的一个 relay 换成对端排在前面的另一个；从一串 relay 换到一个不算这一种（那是少绕了路）。
            if matches!((peer.route, key), (RouteKey::Relay { path, .. }, RouteKey::Relay { .. }) if path.as_slice().len() == 1)
                && self.mode == RoutingMode::DirectFirst
                && relay_in_use(peer, now).is_none()
                && peer.hint.is_none()
            {
                peer.hint = Some(RouteHint::PreferredRelayReady);
            }
            let hint = peer.hint.take();
            let reason = if peer.pinned {
                Reason::new(format!("主动测试暂时把路固定在{key}"), RouteCause::TestPinned)
            } else if was_pinned {
                Reason::new(format!("主动测试结束，回到选路规则选的{key}"), RouteCause::TestEnded)
            } else {
                explain(id, self.mode, why.unwrap_or(Why::Default), key, peer.route, &peer.paths.candidates, hint)
            };
            peer.slot.set_hop(hop);
            peer.reason.clone_from(&reason);
            peer.switched = Some(now);
            if peer.route == RouteKey::None {
                peer.first_route = Some(now);
            }
            announced = Some((key, reason));
            peer.route = key;
        }
        if doubt != peer.doubt {
            peer.slot.set_doubt(doubt);
            peer.doubt = doubt;
        }
        if restored {
            peer.slot.flush(self.shared, now);
        }
        announced
    }
}

/// 按每个对端认领的来源地址重建收包表里的直连部分。
///
/// 同一个地址可能被几个对端认领：重放的 PING、网络里的恶意成员自己签的 PING，都能让一个对端认领别的对端在用的地址。
/// 所以不能每个对端各改各的条目（那样后来的会覆盖先来的，过期时又会把别人的条目删掉）。按这个顺序归属：
///
/// 1. 正在把它当作直连地址用的对端（它的保活一直在证明这个地址）；
/// 2. 原来就登记着、现在还认领它的对端；
/// 3. 编号最小的那个。
pub(super) fn rebuild_direct(table: &mut Table, peers: &HashMap<NodeId, PeerState>) {
    let previous = std::mem::take(&mut table.direct);
    let mut ordered: Vec<(&NodeId, &PeerState)> = peers.iter().collect();
    ordered.sort_unstable_by_key(|(id, _)| **id);
    let claims = |id: NodeId, addr: &SocketAddr| peers.get(&id).is_some_and(|peer| peer.paths.sources.contains(addr));
    for (_, peer) in &ordered {
        if let Some(addr) = peer.paths.active.filter(|addr| peer.paths.sources.contains(addr)) {
            table.direct.entry(addr).or_insert_with(|| Arc::clone(&peer.slot));
        }
    }
    for &(&id, peer) in &ordered {
        for addr in &peer.paths.sources {
            if let Some(owner) = table.direct.get(addr) {
                if owner.id != id {
                    tracing::debug!(%addr, owner = %owner.id, claimant = %id, "多个对端声明同一条直连地址，仅保留归属对端");
                }
                continue;
            }
            let owner = previous.get(addr).filter(|owner| claims(owner.id, addr)).unwrap_or(&peer.slot);
            table.direct.insert(*addr, Arc::clone(owner));
        }
    }
}
