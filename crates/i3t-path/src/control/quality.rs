//! 按需复测一个出站方向。两条路同时发相同数量的大小包，每个请求都有轮号和序号。
//! 对端沿自己的路回答。只看最后查询返回的收包掩码，避免把回程丢包当成去程丢包。
//! 同一对端最多保留一轮发送、一轮接收，和管理员打开的测试窗口完全独立。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use i3t_crypto::{NodeKey, Signature};
use i3t_proto::{NodeId, probe::QualityProbe};

use super::route::{RouteKey, View};
use super::{Control, LOCAL_PROBE_APART, PeerState};
use crate::budget::Budget;
use crate::routing::{Automatic, Candidate, PathId, Proposal, Why};
use crate::table::{self, Hop};
use crate::timing::{EVAL_WINDOW, MIN_DWELL, PROBE_TIMEOUT_MAX};

// 每轮每秒最多两对，给普通的中继复核保留至少四个发送额度。
const MAX_ROUNDS: usize = 6;
const COUNT: u8 = QualityProbe::SAMPLES;
const MASK: u64 = (1 << COUNT) - 1;
const ROUND_LIMIT: Duration = Duration::from_secs(90);
const INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug)]
struct Incoming {
    id: u64,
    started: Instant,
    last: Instant,
    seen: [u64; 2],
}

impl Incoming {
    fn record(&mut self, probe: &QualityProbe, now: Instant) -> Option<u64> {
        if probe.round != self.id {
            // 不允许迟到的旧包把正在采集的掩码清掉。
            if now.saturating_duration_since(self.last) < MIN_DWELL || probe.seq >= COUNT {
                return None;
            }
            *self = Self { id: probe.round, started: now, last: now, seen: [0; 2] };
        }
        let row = &mut self.seen[usize::from(probe.relayed)];
        let bit = 1u64 << probe.seq;
        if *row & bit != 0 || now.saturating_duration_since(self.started) > ROUND_LIMIT {
            return None;
        }
        self.last = now;
        *row |= bit;
        Some(*row & MASK)
    }
}

#[derive(Debug)]
struct Outgoing {
    id: u64,
    route: RouteKey,
    started: Instant,
    next: Instant,
    seq: u8,
    feedback: [Option<u64>; 2],
}

impl Outgoing {
    fn new(route: RouteKey, now: Instant) -> Self {
        Self { id: u64::from_be_bytes(i3t_underlay::random_bytes()), route, started: now, next: now, seq: 0, feedback: [None; 2] }
    }

    fn expects(&self, p: &QualityProbe, now: Instant) -> bool {
        p.round == self.id
            && p.seq >= COUNT
            && p.seq < self.seq
            && self.feedback[usize::from(p.relayed)].is_none()
            && now.saturating_duration_since(self.started) <= ROUND_LIMIT
    }

    fn result(&self, now: Instant) -> Option<Evidence> {
        let [Some(d), Some(r)] = self.feedback else { return None };
        // 位为 1 表示对端确实收到，按十个样本一组看失败是否跨越多个时段。
        let missing = MASK & !d;
        let affected = (0..6).filter(|i| missing & (0x3ff << (10 * i)) != 0).count();
        Some(Evidence { route: self.route, at: now, direct_lost: missing.count_ones(), relay_lost: (MASK & !r).count_ones(), affected })
    }
}

#[derive(Clone, Copy, Debug)]
struct Evidence {
    route: RouteKey,
    at: Instant,
    direct_lost: u32,
    relay_lost: u32,
    affected: usize,
}

impl Evidence {
    fn reliable(self) -> Option<(PathId, u32, u32)> {
        if self.direct_lost < 6 || self.affected < 3 || self.relay_lost > 1 {
            return None;
        }
        Some((self.route.path()?, self.direct_lost, self.relay_lost))
    }
}

pub(super) struct Review {
    pub(super) enabled: bool,
    verify: Budget,
    // 接收端验签被限频时，不能再用这一轮的缺位向发送端证明去程丢包。
    rejected: Option<u64>,
    incoming: Option<Incoming>,
    outgoing: Option<Outgoing>,
    evidence: Option<Evidence>,
    retry: Option<Instant>,
    /// 每条复核失败的路径单独退避，避免前两个候选反复占用探测机会。
    failed: Vec<(PathId, Instant)>,
    /// 因直连丢包迁出后要复测恢复，不靠首次收到保活就回去。
    recovering: bool,
    /// 只在首次建路期间按先到的单跳兜底。不能在下一轮覆盖已经做出的质量选择。
    pub(super) compared: bool,
}

impl Review {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            enabled: false,
            rejected: None,
            verify: Budget::new(10., 12., now),
            incoming: None,
            outgoing: None,
            evidence: None,
            retry: None,
            failed: Vec::new(),
            recovering: false,
            compared: false,
        }
    }

    pub(super) fn running(&self) -> bool {
        self.outgoing.is_some()
    }

    pub(super) fn reset_path(&mut self) {
        self.evidence = None;
        self.outgoing = None;
        self.retry = None;
        self.failed.clear();
        self.recovering = false;
    }

    pub(super) fn selected(&mut self, why: Option<Why>, path: Option<PathId>) {
        if matches!(why, Some(Why::AutoReliable { .. })) {
            self.recovering = true;
        }
        if matches!(why, Some(Why::Cheaper { .. })) {
            self.compared = true;
        }
        if matches!(path, Some(PathId::Direct(_))) {
            self.recovering = false;
            self.compared = true;
        }
        if path.is_none() {
            self.compared = false;
        }
    }

    fn fresh(&self, now: Instant) -> Option<Evidence> {
        self.evidence.filter(|e| now.saturating_duration_since(e.at) < MIN_DWELL * 2)
    }

    fn healthy(&self, peer: &PeerState, now: Instant) -> bool {
        if peer.direct.last_answer().is_none_or(|at| now.saturating_duration_since(at) > 2 * EVAL_WINDOW) || peer.direct.in_doubt() {
            return false;
        }
        if let Some(e) = self.fresh(now) {
            return e.direct_lost <= 3;
        }
        // 断开后重新验证的地址还没有丢包记录，样本不够时不能算恢复。局域网直连无条件优先，验证通过就用。
        let measured = peer.direct.is_lan_active() || peer.direct.loss_measured();
        measured && !self.recovering && !peer.direct.loss_suspected()
    }

    fn finish(&mut self, now: Instant) {
        self.evidence = self.outgoing.take().and_then(|round| round.result(now));
        if let Some(e) = self.evidence
            && e.relay_lost > 1
        {
            self.failed.extend(e.route.path().map(|p| (p, now + MIN_DWELL * 2)));
        }
        self.retry = Some(now + MIN_DWELL);
    }
}

impl Control {
    pub(super) fn on_quality(&mut self, from: SocketAddr, relayed: bool, probe: &QualityProbe, now: Instant) {
        if probe.dst != self.shared.me || !self.allow_direct || !self.allow_relay || (!relayed && self.guard().covers(from.ip())) {
            return;
        }
        let Some(peer) = self.peers.get_mut(&probe.src) else { return };
        let review = &mut peer.quality;
        if !review.enabled || (!relayed && !peer.direct.sources(now).any(|source| source == from)) {
            return;
        }
        if probe.received.is_some() {
            // 普通样本的回包不参与估算，只验最后几个查询的回答。
            if !review.outgoing.as_ref().is_some_and(|s| s.expects(probe, now)) {
                return;
            }
        } else if relayed != probe.relayed || review.rejected == Some(probe.round) {
            return;
        }
        if !review.verify.take(now) || !self.quality_verify.take(now) {
            if probe.received.is_none() {
                review.rejected = Some(
                    review
                        .incoming
                        .as_ref()
                        .filter(|round| now.saturating_duration_since(round.last) < MIN_DWELL)
                        .map_or(probe.round, |round| round.id),
                );
            }
            return;
        }
        if i3t_crypto::verify(&peer.key, probe.purpose(), &probe.signed_message(), &Signature::from_bytes(probe.signature)).is_err() {
            return;
        }
        if let Some(mask) = probe.received {
            if let Some(s) = &mut review.outgoing {
                s.feedback[usize::from(probe.relayed)] = Some(mask);
                if s.feedback.iter().all(Option::is_some) {
                    review.finish(now);
                }
            }
            return;
        }
        if review.incoming.is_none() && probe.seq >= COUNT {
            return;
        }
        let incoming = review.incoming.get_or_insert(Incoming { id: probe.round, started: now, last: now, seen: [0; 2] });
        let Some(received) = incoming.record(probe, now) else { return };
        // 不为每个样本回包。末尾独立查询避免最后一个样本丢失就拿不到统计。
        if probe.seq < COUNT {
            return;
        }
        let mut reply = QualityProbe { src: self.shared.me, dst: probe.src, received: Some(received), ..*probe };
        reply.signature = *self.key.sign(reply.purpose(), &reply.signed_message()).as_bytes();
        peer.slot.send_frame(&self.shared, &reply.to_bytes());
    }
}

impl View<'_> {
    /// 对直连和一条有希望的中继做成对复测。没有中继或对端不支持时不启动。
    pub(super) fn poll_quality(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey, budget: &mut Budget, rounds: Option<&mut usize>) {
        let now = self.now;
        let active = peer.slot.is_active(&self.shared.clock) && peer.pin.is_none() && self.allow_direct && self.allow_relay;
        let Some((addr, _)) = peer.direct.active().filter(|_| active) else {
            peer.quality.outgoing = None;
            peer.standby = Default::default();
            return;
        };
        let current = peer.policy_route.path();
        let direct = peer.candidates.iter().find(|c| c.path == PathId::Direct(addr));
        let speed = |c: &Candidate| matches!(current, Some(PathId::Direct(_))) && direct.is_some_and(|d| !d.lan && c.faster_than(d));
        let wanted = rounds.is_some() && peer.quality.enabled && (peer.direct.loss_suspected() || peer.quality.recovering);
        let paired = peer.quality.running() || wanted;
        if !paired && !matches!(current, Some(PathId::Direct(_))) {
            peer.standby = Default::default();
            return;
        }
        peer.quality.failed.retain(|(_, until)| now < *until);
        let valid = |peer: &PeerState, c: &Candidate| {
            matches!(c.path, PathId::Relays(_))
                && c.settled
                && !peer.quality.failed.iter().any(|&(path, _)| c.path == path)
                && self.alive(id, peer, c.path)
                // 因丢包迁出后，即使当前中继过载，也要能继续复测直连是否已经恢复。
                && (!self.overloaded(c.path) || (peer.quality.recovering && Some(c.path) == current))
        };
        if let Some(path) = peer.standby.target().and_then(|key| key.path())
            && direct.is_some_and(|d| {
                peer.standby.should_defer(now, d.rtt_ms(), || {
                    !paired && peer.candidates.iter().any(|c| c.path != path && speed(c) && valid(peer, c))
                })
            })
        {
            peer.quality.failed.push((path, now + MIN_DWELL));
            peer.standby.poll(None, (self.shared, key, id), now, budget);
        }
        // 复测期间不随排序变化更换目标。平时只复核同时达到 RTT 和代价门槛的路径。
        let previous = peer.quality.outgoing.as_ref().and_then(|s| s.route.path()).or(current);
        let standby = peer.standby.target().and_then(|k| k.path());
        let preferred = if paired { previous } else { standby };
        let relay = peer
            .candidates
            .iter()
            .find(|c| Some(c.path) == preferred && (paired || speed(c)) && valid(peer, c))
            .or_else(|| peer.candidates.iter().find(|c| (paired || speed(c)) && valid(peer, c)));
        let Some((candidate, (route, hop))) = relay.and_then(|c| Some((c, self.resolve(id, peer, c.path)?))) else {
            if peer.quality.outgoing.take().is_some() {
                peer.quality.retry = Some(now + MIN_DWELL);
            }
            peer.standby = Default::default();
            return;
        };
        let compare = speed(candidate);
        let review = &mut peer.quality;
        if review.outgoing.as_ref().is_some_and(|r| {
            r.route != route
                || now.saturating_duration_since(r.started) > ROUND_LIMIT
                || (r.seq == QualityProbe::SEQUENCES && now >= r.next)
        }) {
            review.failed.extend(review.outgoing.take().and_then(|s| s.route.path()).map(|p| (p, now + MIN_DWELL * 2)));
            review.retry = Some(now + MIN_DWELL);
        }
        if wanted
            && review.outgoing.is_none()
            && review.retry.is_none_or(|at| now >= at)
            && let Some(count) = rounds
            && *count < MAX_ROUNDS
        {
            *count += 1;
            // 常规探测的迟到应答或超时不应干扰正在进行的成对复测。
            peer.standby = Default::default();
            review.outgoing = Some(Outgoing::new(route, now));
        }
        if peer.probe.last_sent.is_some_and(|t| now.saturating_duration_since(t) < LOCAL_PROBE_APART)
            || peer.local_leg.last_sent().is_some_and(|t| now.saturating_duration_since(t) < LOCAL_PROBE_APART)
        {
            return;
        }
        if let Some(round) = &mut review.outgoing {
            if now < round.next || round.seq >= QualityProbe::SEQUENCES || !budget.take(now) {
                return;
            }
            let send = |relayed: bool, via: &Hop| {
                let mut frame = QualityProbe {
                    src: self.shared.me,
                    dst: id,
                    round: round.id,
                    seq: round.seq,
                    relayed,
                    received: None,
                    signature: [0; 64],
                };
                frame.signature = *key.sign(frame.purpose(), &frame.signed_message()).as_bytes();
                table::send_frame_via(self.shared, id, via, &frame.to_bytes())
            };
            // 只要本地不能保证两份都提交，就放弃整轮，绝不把本地队列不足当成直连丢包。
            if !send(false, &Hop::Direct(addr)) || !send(true, &hop) {
                review.outgoing = None;
                review.retry = Some(now + MIN_DWELL);
                return;
            }
            round.seq += 1;
            round.next = now + if round.seq == COUNT || round.seq == QualityProbe::SEQUENCES { PROBE_TIMEOUT_MAX } else { INTERVAL };
            return;
        }
        peer.standby.poll(compare.then_some((route, hop)), (self.shared, key, id), now, budget);
    }

    /// 真实选择与另一模式的诊断快照共用。只给出建议，调用方负责计时和落表。
    pub(super) fn automatic(
        &self,
        id: NodeId,
        peer: &PeerState,
        candidates: &[Candidate],
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Proposal {
        let current = peer.policy_route.path();
        let direct = candidates.iter().find(|c| matches!(c.path, PathId::Direct(_)));
        let fallback = self.default_route(id, peer, candidates, current);
        let broken = current.is_none_or(|p| !self.alive(id, peer, p));
        let mut immediate = broken.then_some(fallback);
        if let Some(PathId::Relays(path)) = current {
            let start = super::route::relay_in_use(peer, self.now).is_none();
            // TCP 会话可能在启动宽限期后才建立。建路时一旦能直接交给对端的会话，
            // 就不再经第三方绕行。已按质量选出的路径仍按正常门槛比较。
            let endpoint = |relay| relay == id || relay == self.shared.me;
            let shortcut = !peer.quality.compared
                && matches!(fallback, Some(PathId::Relays(p)) if p.as_slice().len() == 1
                    && (path.as_slice().len() > 1 || (!endpoint(path.first()) && endpoint(p.first()))));
            if (start || shortcut || (!peer.quality.compared && direct.is_some()))
                && fallback != current
                && fallback.is_some_and(|p| !self.overloaded(p))
                && !current.is_some_and(|p| self.overloaded(p))
            {
                immediate = Some(fallback);
            }
        }
        let reliable = peer
            .quality
            .fresh(self.now)
            .filter(|e| e.route.path().and_then(|p| self.resolve(id, peer, p)).is_some_and(|(key, _)| key == e.route))
            .and_then(Evidence::reliable);
        let verified = direct.and_then(|d| {
            candidates.iter().find_map(|c| {
                if !matches!(c.path, PathId::Relays(_)) || !c.faster_than(d) || self.overloaded(c.path) {
                    return None;
                }
                let (key, _) = self.resolve(id, peer, c.path)?;
                peer.standby.confirmed(key, self.now, d.rtt_ms()).map(|_| c.path)
            })
        });
        let auto =
            Automatic { immediate, healthy: peer.quality.healthy(peer, self.now), overloaded: &|p| self.overloaded(p), verified, reliable };
        peer.selector.automatic(candidates, &auto, pick)
    }
}

#[cfg(test)]
mod tests;
