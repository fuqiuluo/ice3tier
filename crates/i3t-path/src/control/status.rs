//! 对外公布的状态：路由表、挂靠、给界面的路径报告、骨干矩阵、试过的 relay。

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use i3t_model::control::{AsRequest, MAX_AS_REQUESTS, MAX_AS_SEGMENTS, MAX_RELAY_TRIES, RelayTry, Route, RouteEntry};
use i3t_model::netmap::{Attachment, RoutingMode};
use i3t_proto::NodeId;
use i3t_proto::backbone::LinkQuality;

use super::route::{RouteKey, Via, View};
use super::{Control, MAX_REPORTED_CANDIDATES, PeerState};
use crate::Status;
use crate::relays::Leg;
use crate::report::{Alternative, BackboneLink, BackboneRow, CandidateReport, LegReport, PathReport, RelayLeg};
use crate::routing::{Candidate, NEAR_EQUAL_RATIO, PathId};
use crate::timing::Rtt;

// 按默认 10 秒一次上报，留足“请求 → 中继获知 → 采集 → 上报 → 转交”的时间。
const REQUEST_WINDOW: Duration = Duration::from_secs(60);

/// 局部信息不能替代整组去程。请求超出单次额度时从首个没轮到的对端继续。
#[derive(Default)]
pub(super) struct RequestWindow {
    version: u64,
    start: Option<NodeId>,
    waiting: Option<NodeId>,
    rotate: Option<Instant>,
}

impl RequestWindow {
    fn select<T>(
        &mut self,
        version: u64,
        now: Instant,
        sorted: &[T],
        id: impl Fn(&T) -> NodeId,
        mut group: impl FnMut(&T, &mut Vec<AsRequest>),
    ) -> Vec<AsRequest> {
        if self.version != version {
            *self = Self { version, ..Self::default() };
        }
        if self.rotate.is_some_and(|at| now >= at) {
            self.start = self.waiting;
            self.rotate = None;
        }
        self.waiting = None;
        let pivot = self.start.map_or(0, |first| sorted.partition_point(|r| id(r) < first));
        let mut batch = Vec::new();
        let mut requested = BTreeSet::new();
        let mut current = Vec::new();
        let mut extra = BTreeSet::new();
        for report in sorted[pivot..].iter().chain(&sorted[..pivot]) {
            current.clear();
            group(report, &mut current);
            if current.is_empty() || current.len() > MAX_AS_REQUESTS {
                continue;
            }
            // 多条链共用同一骨干段时只占一个回答名额。
            extra.clear();
            for request in &current {
                let to = request.relays.iter().copied().skip(1).chain([request.peer]);
                for edge in request.relays.iter().copied().zip(to) {
                    if edge.0 != edge.1 && !requested.contains(&edge) {
                        extra.insert(edge);
                    }
                }
            }
            if extra.len() > MAX_AS_SEGMENTS {
                continue;
            }
            if batch.len() + current.len() > MAX_AS_REQUESTS || requested.len() + extra.len() > MAX_AS_SEGMENTS {
                self.waiting.get_or_insert(id(report));
                continue;
            }
            requested.append(&mut extra);
            batch.append(&mut current);
        }
        if self.waiting.is_some() {
            self.rotate.get_or_insert(now + REQUEST_WINDOW);
        } else {
            self.start = None;
            self.rotate = None;
        }
        batch
    }
}

/// 同一个公网入口后面可能分叉。首段只采一次，下游请求仍须带上各自的中继链。
fn competing_hops(
    candidates: &[Candidate],
    direct: Option<&Candidate>,
    mut usable: impl FnMut(PathId) -> Option<IpAddr>,
    mut collect: impl FnMut(PathId, IpAddr),
) {
    let mut eligible = candidates
        .iter()
        .filter(|c| matches!(c.path, PathId::Relays(_)) && c.settled && direct.is_none_or(|d| c.reliable_alternative_to(d)))
        .peekable();
    let mut limit = None;
    let mut first = None;
    while let Some(candidate) = eligible.next() {
        // 候选已经按代价排序。无竞争者或超出近似等价范围时，不再解析转发条目。
        if limit.is_none() && eligible.peek().is_none() || limit.is_some_and(|max| candidate.cost_ms > max) {
            break;
        }
        let Some(ip) = usable(candidate.path) else { continue };
        if limit.is_none() {
            limit = Some(candidate.cost_ms * (1. + NEAR_EQUAL_RATIO));
            first = Some((candidate.path, ip));
            continue;
        }
        if let Some((path, addr)) = first.take() {
            collect(path, addr);
        }
        collect(candidate.path, ip);
    }
}

impl View<'_> {
    fn alternative_hops(&self, id: NodeId, peer: &PeerState, hops: &mut BTreeSet<IpAddr>, requests: &mut Vec<AsRequest>) {
        if !self.allow_relay || peer.pin.is_some() || !peer.slot.is_active(&self.shared.clock) {
            return;
        }
        let Some(current) = peer.route.path() else { return };
        let direct = match current {
            // 要在直连出现丢包前备好资料，成对复测开始后不会因排序变化重选。
            PathId::Direct(_) if peer.quality.enabled => {
                let Some(d) = peer.paths.candidates.iter().find(|c| c.path == current && !c.lan) else { return };
                Some(d)
            }
            PathId::Relays(_) if self.overloaded(current) => None,
            _ => return,
        };
        let mut requested_current = false;
        let mut request = |path| {
            if let PathId::Relays(chain) = path
                && chain.first() != self.shared.me
                && chain.as_slice() != [id]
                // 多留一个位置区分整组刚好满额和整组超限。
                && requests.len() <= MAX_AS_REQUESTS
            {
                requests.push(AsRequest { peer: id, relays: chain.as_slice().to_vec() });
            }
        };
        competing_hops(
            &peer.paths.candidates,
            direct,
            |path| {
                let PathId::Relays(chain) = path else { return None };
                if peer.quality.cooling(path, self.now)
                    || self.overloaded(path)
                    || (chain.first() != self.shared.me && !self.relays.get(&chain.first())?.link.is_settled(self.now))
                {
                    return None;
                }
                let ip = self.next_hop_ip(id, path)?.to_canonical();
                (crate::Origins::is_public(ip) && self.alive(id, peer, path)).then_some(ip)
            },
            |path, ip| {
                hops.insert(ip);
                if !requested_current {
                    request(current);
                    requested_current = true;
                }
                request(path);
            },
        );
    }
}

impl Control {
    /// 汇总本节点探测过的各 relay 可达状态并上报给 controller。按已建立会话、可达、不可达排序，最多返回 [`MAX_RELAY_TRIES`] 条。
    pub(super) fn relay_tries(&self, now: Instant) -> Vec<RelayTry> {
        let mut tries: Vec<(bool, RelayTry)> = self
            .relays
            .iter()
            .filter_map(|(&relay, entry)| {
                let (outcome, at) = entry.link.last_try(now)?;
                let age_secs = u32::try_from(now.saturating_duration_since(at).as_secs()).unwrap_or(u32::MAX);
                let seen_as = entry.link.seen_as(now);
                Some((entry.link.leg().is_some(), RelayTry { relay, outcome, age_secs, seen_as }))
            })
            .collect();
        tries.sort_unstable_by_key(|(session, entry)| (!session, !entry.outcome.reached(), entry.age_secs, entry.relay));
        tries.into_iter().take(MAX_RELAY_TRIES).map(|(_, entry)| entry).collect()
    }

    pub(super) fn publish_status(&mut self, now: Instant) {
        self.status_refreshed = Some(now);
        self.published_attachments = self.attachment_ids();
        let mut routes: Vec<RouteEntry> = self
            .peers
            .iter()
            .map(|(&id, peer)| RouteEntry { peer: id, route: peer.route.to_route(), rtt_ms: self.route_rtt_ms(id, peer, now) })
            .collect();
        routes.sort_unstable_by_key(|entry| entry.peer);
        let own = self.attached.iter().map(|id| (id, false));
        let shared = self.shared_relays.iter().map(|id| (id, true));
        let mut attached: Vec<Attachment> = own
            .chain(shared)
            .filter_map(|(id, shared)| {
                Some(Attachment { relay: *id, rtt_ms: self.relays.get(id)?.link.reported_rtt(now)?.millis(), shared })
            })
            .collect();
        attached.sort_by_key(|attachment| attachment.rtt_ms);

        let mut reports: Vec<PathReport> = self.peers.iter().map(|(&id, peer)| self.report(id, peer, now)).collect();
        reports.sort_unstable_by_key(|report| report.peer);
        let mut window = std::mem::take(&mut self.as_window);
        let view = self.view(&[], now);
        let mut alternative_hops = BTreeSet::new();
        let as_requests = window.select(
            self.netmap.version,
            now,
            &reports,
            |report| report.peer,
            |report, group| {
                if self.mode == RoutingMode::DirectFirst && report.next_hop_ip.is_some() {
                    view.alternative_hops(report.peer, &self.peers[&report.peer], &mut alternative_hops, group);
                }
            },
        );
        self.as_window = window;
        let mut backbone: Vec<BackboneRow> = self
            .matrix
            .rows(now)
            .map(|(row, age)| BackboneRow {
                relay: row.origin,
                state: row.state,
                load_percent: row.load_percent,
                age_ms: u64::try_from(age.as_millis()).unwrap_or(u64::MAX),
                links: row
                    .links
                    .iter()
                    .map(|link| BackboneLink {
                        to: link.relay,
                        rtt_ms: link.quality.map(|quality| quality.rtt_ms),
                        jitter_ms: link.quality.map_or(0, |quality| quality.jitter_ms),
                        loss: link.quality.map_or(0.0, LinkQuality::loss),
                    })
                    .collect(),
            })
            .collect();
        backbone.sort_unstable_by_key(|row| row.relay);
        let status = Status {
            version: self.netmap.version,
            as_requests,
            needs_origins: reports.iter().any(|report| report.next_hop_ip.is_some()),
            alternative_hops: alternative_hops.into_iter().collect(),
            origins: self.origins.clone(),
            routes,
            endpoints: self.endpoints.clone(),
            public_addresses: self.public_addresses.clone(),
            mapping_varies: self.mapping_varies,
            attached,
            reports,
            backbone,
            relay_tries: self.relay_tries(now),
        };
        let previous = {
            let mut published = self.shared.status.lock().expect("path status mutex poisoned");
            std::mem::replace(&mut *published, status)
        };
        // 快照持有旧表的引用。带显式 AS 路径的大表可能需逐条释放，放到锁外的阻塞池。
        if let Some(old) = previous.origins
            && self.origins.as_ref().is_none_or(|table| !Arc::ptr_eq(table, &old))
        {
            tokio::task::spawn_blocking(move || drop(old));
        }
    }

    /// 现在这条路上的往返延迟。
    pub(super) fn route_rtt_ms(&self, id: NodeId, peer: &PeerState, now: Instant) -> Option<u32> {
        self.path_rtt_ms(id, peer, peer.route.path()?, now)
    }

    /// 一条路径上的往返延迟，和路由表里现在这条路的算法一样。
    pub(super) fn path_rtt_ms(&self, id: NodeId, peer: &PeerState, path: PathId, now: Instant) -> Option<u32> {
        match path {
            PathId::Direct(_) => peer.direct.active().map(|(_, rtt)| rtt.millis()),
            PathId::Relays(path) => match *path.as_slice() {
                [relay] if relay == self.shared.me => {
                    let (segment, _) = self.view(&[], now).local_leg(id, peer)?;
                    Some(Rtt::new(Duration::try_from_secs_f64(segment.rtt_ms / 1000.0).ok()?).millis())
                }
                // 经一个 relay 的延迟是两段之和：本节点到 relay 是自己测的，relay 到对端是对端上报的。
                [relay] => {
                    let near = self.relays.get(&relay).and_then(|entry| entry.link.rtt()).map(|rtt| rtt.millis());
                    let far = peer.attached.iter().find(|attachment| attachment.relay == relay).map(|attachment| attachment.rtt_ms);
                    match (near, far) {
                        // relay 就是对端自己：只有一段。
                        (near, None) if relay == id => near,
                        (near, Some(far)) => Some(near.unwrap_or(0).saturating_add(far)),
                        (_, None) => None,
                    }
                }
                // 多级路径：各段相加，取最近一次算候选时的测量值。
                _ => {
                    let chosen = peer.paths.candidates.iter().find(|candidate| candidate.path == PathId::Relays(path))?;
                    let total: f64 = chosen.legs.iter().map(|leg| leg.segment.rtt_ms).sum();
                    Some(Rtt::new(Duration::try_from_secs_f64(total / 1000.0).ok()?).millis())
                }
            },
        }
    }

    /// 给界面看的：到这个对端考虑过哪些路、现在走哪条、为什么。
    pub(super) fn report(&self, id: NodeId, peer: &PeerState, now: Instant) -> PathReport {
        let current = peer.route.path();
        let next_hop_ip = current.and_then(|path| {
            let view = self.view(&[], now);
            // 只认仍能解析为同一转发条目的路径，防止直连失效或中继重连后沿用旧地址。
            let (resolved, _) = view.resolve(id, peer, path)?;
            if resolved != peer.route {
                return None;
            }
            let ip = view.next_hop_ip(id, path)?.to_canonical();
            crate::Origins::is_public(ip).then_some(ip)
        });
        let candidates = peer
            .paths
            .candidates
            .iter()
            .take(MAX_REPORTED_CANDIDATES)
            .map(|candidate| CandidateReport {
                route: candidate.path.to_route(),
                cost_ms: candidate.cost_ms,
                legs: candidate
                    .legs
                    .iter()
                    .map(|leg| LegReport {
                        from: leg.from,
                        to: leg.to,
                        rtt_ms: leg.segment.rtt_ms,
                        jitter_ms: leg.segment.jitter_ms,
                        loss: leg.segment.loss,
                    })
                    .collect(),
                load_percent: candidate.load_percent,
                current: Some(candidate.path) == current,
                relay_leg: match candidate.path {
                    PathId::Direct(_) => None,
                    PathId::Relays(path) => self.relays.get(&path.first()).and_then(|entry| entry.link.leg()).map(|leg| match leg {
                        Leg::Udp(_) => RelayLeg::Udp,
                        Leg::Tcp => RelayLeg::Tcp,
                    }),
                },
            })
            .collect();
        PathReport {
            peer: id,
            mode: self.mode,
            route: peer.route.to_route(),
            next_hop_ip,
            origin: next_hop_ip.and_then(|ip| self.origins.as_ref()?.lookup(ip)).map(crate::origins::OriginRef::to_owned),
            direct: matches!(peer.route, RouteKey::Direct(_)).then(|| peer.direct.kind()).flatten(),
            relay_leg: match peer.route {
                RouteKey::Relay { via: Via::Udp(_), .. } => Some(RelayLeg::Udp),
                RouteKey::Relay { via: Via::Tcp(_), .. } => Some(RelayLeg::Tcp),
                RouteKey::Relay { via: Via::Local, .. } | RouteKey::Direct(_) | RouteKey::None => None,
            },
            reason: peer.reason.text.clone(),
            cause: Some(peer.reason.cause.clone()),
            since_switch_ms: peer.switched.map(|at| u64::try_from(now.saturating_duration_since(at).as_millis()).unwrap_or(u64::MAX)),
            direct_status: peer.direct.status(now),
            alternative: peer.other_mode.filter(|other| *other != current).map(|other| Alternative {
                route: other.map_or(Route::None, PathId::to_route),
                rtt_ms: other.and_then(|path| self.path_rtt_ms(id, peer, path, now)),
            }),
            candidates,
        }
    }
}

#[cfg(test)]
mod tests {
    use i3t_proto::datagram::RelayPath;

    use super::*;
    use crate::routing::PathQuality;

    #[test]
    fn over_capacity_requests_rotate_whole_peer_groups_after_several_reports() {
        let mut window = RequestWindow::default();
        let start = Instant::now();
        let node = |id| NodeId::new(id).unwrap();
        let peers = (1..=33).map(node).collect::<Vec<_>>();
        let select = |window: &mut RequestWindow, version, now, peers: &[NodeId]| {
            window.select(
                version,
                now,
                peers,
                |p| *p,
                |&peer, batch| {
                    for relay in [node(100), node(101)] {
                        batch.push(AsRequest { peer, relays: vec![relay] });
                    }
                },
            )
        };
        let first = select(&mut window, 5, start, &peers);
        assert_eq!(first.len(), MAX_AS_REQUESTS);
        assert!(!first.iter().any(|r| r.peer == node(33)));
        for offset in [1, 10, 20, 30, 40, 50, 59] {
            assert_eq!(select(&mut window, 5, start + Duration::from_secs(offset), &peers), first);
        }
        let next = start + REQUEST_WINDOW;
        let second = select(&mut window, 5, next, &peers);
        assert_eq!(second.len(), MAX_AS_REQUESTS);
        assert_eq!(second.first().unwrap().peer, node(33));
        let (pairs, remainder) = second.as_chunks::<2>();
        assert!(remainder.is_empty());
        assert!(pairs.iter().all(|[a, b]| a.peer == b.peer));
        assert_eq!(select(&mut window, 6, next, &peers), first, "新配置不继承等待队列");
        assert!(select(&mut window, 6, next + REQUEST_WINDOW, &[]).is_empty());
        assert_eq!(select(&mut window, 6, next + REQUEST_WINDOW, &peers), first);
    }

    #[test]
    fn over_capacity_segments_leave_room_for_whole_groups() {
        let mut window = RequestWindow::default();
        let node = |id| NodeId::new(id).unwrap();
        let peers = (1..=12).map(node).collect::<Vec<_>>();
        let pick = |window: &mut RequestWindow, now| {
            window.select(
                5,
                now,
                &peers,
                |p| *p,
                |&peer, group| {
                    for i in 0..3 {
                        let start = peer.get() * 100 + 10 * i;
                        group.push(AsRequest { peer, relays: (start..start + 4).map(node).collect() });
                    }
                },
            )
        };
        let start = Instant::now();
        let first = pick(&mut window, start);
        assert_eq!(first.len(), 30, "每组三条不同的四跳链，最多十组");
        let second = pick(&mut window, start + REQUEST_WINDOW);
        assert_eq!(second[0].peer, node(11));
        let (groups, remainder) = second.as_chunks::<3>();
        assert!(remainder.is_empty());
        assert!(groups.iter().all(|[a, b, c]| a.peer == b.peer && b.peer == c.peer));
    }

    #[test]
    fn only_usable_near_ties_warrant_collecting_as_paths_even_with_a_shared_first_hop() {
        let node = |id| NodeId::new(id).unwrap();
        let relay = |id, rtt, cost_ms| Candidate {
            path: PathId::Relays(RelayPath::new(&[node(id)]).unwrap()),
            quality: PathQuality::Estimated,
            legs: vec![crate::routing::Leg { from: node(1), to: node(id), segment: crate::Segment::from_rtt_ms(rtt) }],
            cost_ms,
            load_percent: 0,
            lan: false,
            settled: true,
        };
        let direct = Candidate { path: PathId::Direct("8.8.8.8:80".parse().unwrap()), ..relay(2, 30., 35.) };
        let mut routes =
            [relay(3, 51., 60.), relay(4, 40., 80.), relay(5, 40., 90.), relay(6, 42., 100.), relay(7, 42., 105.), relay(8, 42., 106.)];
        routes[1].settled = false;
        let a = "1.1.1.1".parse().unwrap();
        let b = "9.9.9.9".parse().unwrap();
        let mut hops = BTreeSet::new();
        competing_hops(
            &routes,
            Some(&direct),
            |path| match path {
                p if p == routes[2].path => None,
                p if p == routes[3].path => Some(a),
                p if p == routes[4].path => Some(b),
                _ => panic!("延迟超标、未稳定或超出同档的中继不用解析"),
            },
            |_, ip| {
                hops.insert(ip);
            },
        );
        assert_eq!(hops, BTreeSet::from([a, b]));
        competing_hops(&routes[3..4], None, |_| panic!("只有一个候选"), |_, _| panic!());
        let mut requested = Vec::new();
        competing_hops(&routes[3..], None, |_| Some(a), |path, _| requested.push(path));
        assert_eq!(requested, [routes[3].path, routes[4].path]);
    }
}
