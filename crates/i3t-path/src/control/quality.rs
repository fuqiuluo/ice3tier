//! 按需复测一个出站方向。两条路同时发相同数量的大小包，每个请求都有轮号和序号。
//! 对端沿自己的路回答。只看最后查询返回的收包掩码，避免把回程丢包当成去程丢包。
//! 同一对端最多保留一轮发送、一轮接收，和管理员打开的测试窗口完全独立。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use i3t_crypto::{NodeKey, Signature};
use i3t_proto::{NodeId, probe::QualityProbe};

use super::route::{RouteKey, Via, View};
use super::{Control, LOCAL_PROBE_APART, PeerState};
use crate::as_paths::{Evidence as AsEvidence, Overlap};
use crate::budget::Budget;
use crate::routing::{Automatic, Candidate, NEAR_EQUAL_RATIO, PathId, PathQuality, Proposal, Why};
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
    // 以相同比例降损为准，保留最低样本数和跨时段要求，避免单次突发触发迁移。
    fn reliable(self) -> Option<(PathId, u32, u32)> {
        if self.direct_lost < 6 || self.affected < 3 || self.relay_lost * 4 > self.direct_lost {
            return None;
        }
        Some((self.route.path()?, self.direct_lost, self.relay_lost))
    }
}

/// 上一轮没抢到名额的对端优先。只需在已有遍历中保留最多六个最早的请求。
/// 预约只管本次推进，对端离线、改规则或已经不需要复测时，下一次推进就能释放。
#[derive(Default)]
pub(super) struct Rounds {
    running: usize,
    reserved: Vec<(Instant, NodeId)>,
}

impl Rounds {
    pub(super) fn account(&mut self, id: NodeId, review: &Review) {
        if review.running() {
            self.running += 1;
            self.reserved.truncate(MAX_ROUNDS.saturating_sub(self.running));
        } else if let Some(since) = review.waiting_since {
            let request = (since, id);
            let at = self.reserved.partition_point(|&other| other < request);
            let free = MAX_ROUNDS.saturating_sub(self.running);
            if at < free {
                self.reserved.truncate(free - 1);
                self.reserved.insert(at, request);
            }
        }
    }

    fn admit(&mut self, id: NodeId) -> bool {
        if let Some(at) = self.reserved.iter().position(|&(_, peer)| peer == id) {
            self.reserved.swap_remove(at);
        } else if self.running + self.reserved.len() >= MAX_ROUNDS {
            return false;
        }
        self.running += 1;
        true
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
    waiting_since: Option<Instant>,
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
            waiting_since: None,
            failed: Vec::new(),
            recovering: false,
            compared: false,
        }
    }

    pub(super) fn running(&self) -> bool {
        self.outgoing.is_some()
    }

    // 接收方按对端保留轮号。中途固定路径、换地址或改规则，都要等旧轮次和在途包过期，
    // 否则新轮次开头的样本会被接收方忽略，查询时却算成丢包。
    fn interrupt(&mut self, now: Instant) {
        if self.outgoing.take().is_some() {
            self.retry = Some(now + MIN_DWELL + PROBE_TIMEOUT_MAX);
        }
    }

    /// Via::Local 本身不带连接编号。对端改挂另一条会话时不能沿用前一次验证。
    pub(super) fn local_session_changed(&mut self, now: Instant) {
        let local = |route| matches!(route, RouteKey::Relay { via: Via::Local, .. });
        if self.outgoing.as_ref().is_some_and(|r| local(r.route)) {
            self.interrupt(now);
        }
        if self.evidence.is_some_and(|e| local(e.route)) {
            self.evidence = None;
        }
    }

    pub(super) fn reset_path(&mut self, now: Instant) {
        self.interrupt(now);
        self.evidence = None;
        self.waiting_since = None;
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

    pub(super) fn cooling(&self, path: PathId, now: Instant) -> bool {
        self.failed.iter().any(|&(failed, until)| failed == path && now < until)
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
            && e.reliable().is_none()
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
        self.reply_probe(probe.src, &reply.to_bytes(), now);
    }
}

/// 只为劣化路径安排优先复测。同档候选按与原路共享的 AS 数量从少到多选择，平局维持代价顺序。
/// 最便宜的合格路径是固定比较基准，不能通过连续换基准跨越 5% 的代价上限。
fn probe_target<'a, 't>(
    candidates: &'a [Candidate],
    preferred: Option<PathId>,
    degraded: Option<PathId>,
    eligible: impl Fn(&Candidate) -> bool,
    path: impl Fn(PathId) -> Option<AsEvidence<'t>>,
) -> Option<&'a Candidate> {
    if let Some(target) = preferred.and_then(|p| candidates.iter().find(|c| c.path == p && eligible(c))) {
        return Some(target);
    }
    let mut choices = candidates.iter().filter(|c| eligible(c));
    let best = choices.next()?;
    let Some(old) = degraded.and_then(&path) else { return Some(best) };
    let compare = |c: &Candidate| {
        let candidate = path(c.path)?;
        let local = old.first.overlap(candidate.first)?;
        let full = old
            .whole
            .as_ref()
            .zip(candidate.whole.as_ref())
            .map(|(a, b)| Overlap { shared: a.intersection(b).count(), same_first: local.same_first });
        Some((local, full))
    };
    let Some((local, full)) = compare(best) else { return Some(best) };
    let limit = best.cost_ms * (1. + NEAR_EQUAL_RATIO);
    let mut first = (best, local);
    let mut whole = full.map(|score| (best, score));
    for candidate in choices.take_while(|c| c.cost_ms <= limit) {
        // 在同一组候选上分别算两种排序。任一路段缺失，不拿短路径和完整路径直接比。
        let Some((local, full)) = compare(candidate) else {
            whole = None;
            continue;
        };
        if local < first.1 {
            first = (candidate, local);
        }
        whole = whole.zip(full).map(|(previous, score)| if score < previous.1 { (candidate, score) } else { previous });
    }
    Some(whole.unwrap_or(first).0)
}

impl View<'_> {
    /// 两种模式共享同一份证据。首跳保活和挂靠报告可以估价，不能确认完整的备选转发链。
    pub(super) fn assess(&self, id: NodeId, peer: &PeerState, candidates: &mut [Candidate]) {
        let direct = candidates.iter().find(|c| matches!(c.path, PathId::Direct(_))).map(Candidate::rtt_ms);
        let reliable = peer.quality.fresh(self.now).filter(|e| e.reliable().is_some());
        for c in candidates {
            if matches!(c.path, PathId::Direct(_)) {
                if let Some(at) = peer.direct.last_answer().filter(|at| self.now.saturating_duration_since(*at) <= EVAL_WINDOW * 2) {
                    c.quality = PathQuality::Measured { at, no_slower: true };
                }
                continue;
            }
            let observed = matches!(c.path, PathId::Relays(path) if path.first() == self.shared.me)
                || peer.standby.target().and_then(RouteKey::path) == Some(c.path)
                || reliable.and_then(|e| e.route.path()) == Some(c.path);
            if !observed || !c.settled || peer.quality.cooling(c.path, self.now) || !self.alive(id, peer, c.path) {
                continue;
            }
            let Some((route, _)) = self.resolve(id, peer, c.path) else { continue };
            if let Some(e) = reliable.filter(|e| e.route == route) {
                c.quality = PathQuality::Reliable { direct_lost: e.direct_lost, relay_lost: e.relay_lost };
                continue;
            }
            let confirmed = |limit| {
                if matches!(route, RouteKey::Relay { via: Via::Local, .. })
                    && let Some(at) = peer.local_leg.confirmed(self.now, limit)
                {
                    return Some(at);
                }
                peer.standby.confirmed(route, self.now, limit)
            };
            if let Some(at) = confirmed(f64::INFINITY) {
                c.quality = PathQuality::Measured { at, no_slower: direct.is_some_and(|ms| confirmed(ms) == Some(at)) };
            }
        }
    }

    /// 两种模式都先验证可能迁入的中继。自动模式还可发起直连与中继的去程丢包复测。
    pub(super) fn poll_quality(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey, budget: &mut Budget, rounds: Option<&mut Rounds>) {
        let now = self.now;
        let waiting = peer.quality.waiting_since.take();
        if !peer.slot.is_active(&self.shared.clock) || peer.pin.is_some() || !self.allow_relay {
            peer.quality.interrupt(now);
            peer.standby = Default::default();
            return;
        }
        let auto = rounds.is_some();
        let reserve = rounds.as_ref().map_or(0, |r| r.running);
        let current = peer.policy_route.path();
        let old = current.and_then(|p| peer.candidates.iter().find(|c| c.path == p));
        let addr = peer.direct.active().filter(|_| self.allow_direct).map(|(addr, _)| addr);
        let direct = addr.and_then(|addr| peer.candidates.iter().find(|c| c.path == PathId::Direct(addr)));
        if direct.is_none() || !auto {
            peer.quality.interrupt(now);
        }
        let overload = auto && current.is_some_and(|p| self.overloaded(p));
        let wanted = auto && direct.is_some() && peer.quality.enabled && (peer.direct.loss_suspected() || peer.quality.recovering);
        let paired = peer.quality.running() || (wanted && peer.quality.retry.is_none_or(|at| now >= at));
        peer.quality.failed.retain(|(_, until)| now < *until);
        let speed = auto && matches!(current, Some(PathId::Direct(_)));
        let limit = direct.filter(|_| speed).map_or(f64::INFINITY, Candidate::rtt_ms);
        let eligible = |peer: &PeerState, c: &Candidate| {
            let PathId::Relays(path) = c.path else { return false };
            if !c.settled || (auto && self.overloaded(c.path) && !(paired && peer.quality.recovering && Some(c.path) == current)) {
                return false;
            }
            if paired {
                // 迁出后的恢复测试和已开始的复测不受瞬时排序影响。
                return peer.quality.outgoing.as_ref().is_some_and(|o| o.route.path() == Some(c.path))
                    || (peer.quality.recovering && Some(c.path) == current)
                    || direct.is_some_and(|d| c.reliable_alternative_to(d));
            }
            if Some(c.path) == current || (path.first() == self.shared.me && (!speed || self.needs_local_probe(id, peer))) {
                // 本机会话已有独立采样器，不要让两条探测流互相限频。
                return false;
            }
            overload || old.is_some_and(|d| !d.lan && if speed { c.faster_than(d) } else { c.cheaper_than(d) })
        };
        let valid =
            |peer: &PeerState, c: &Candidate| eligible(peer, c) && !peer.quality.cooling(c.path, now) && self.alive(id, peer, c.path);
        if let Some(path) = peer.standby.target().and_then(|key| key.path())
            && peer.standby.should_defer(now, limit, || !paired && peer.candidates.iter().any(|c| c.path != path && valid(peer, c)))
        {
            // 两侧收到过载通告的时间不完全一致，首次应答可能仍被旧中继丢弃。
            let backoff = if overload { EVAL_WINDOW } else { MIN_DWELL };
            peer.quality.failed.push((path, now + backoff));
            peer.standby.poll(None, (self.shared, key, id), now, budget, reserve);
        }
        let preferred = if paired {
            peer.quality.outgoing.as_ref().and_then(|s| s.route.path()).or(current)
        } else {
            peer.standby.target().and_then(|k| k.path())
        };
        let degraded = current.filter(|_| overload || paired);
        let observations = degraded.map(|_| self.shared.as_paths.snapshot());
        let relay = probe_target(
            &peer.candidates,
            preferred,
            degraded,
            |c| valid(peer, c),
            |p| {
                let snapshot = observations.as_ref()?;
                let first = snapshot.path(self.next_hop_ip(id, p)?, self.origins, now)?;
                Some(snapshot.evidence(first, p, self.shared.me, id, self.version, now))
            },
        );
        let Some((route, hop)) = relay.and_then(|c| self.resolve(id, peer, c.path)) else {
            peer.quality.interrupt(now);
            peer.standby = Default::default();
            return;
        };
        let review = &mut peer.quality;
        if review.outgoing.as_ref().is_some_and(|r| {
            r.route != route
                || now.saturating_duration_since(r.started) > ROUND_LIMIT
                || (r.seq == QualityProbe::SEQUENCES && now >= r.next)
        }) {
            review.failed.extend(review.outgoing.as_ref().and_then(|s| s.route.path()).map(|p| (p, now + MIN_DWELL * 2)));
            review.interrupt(now);
            return;
        }
        if paired
            && review.outgoing.is_none()
            && let Some(rounds) = rounds
        {
            if rounds.admit(id) {
                // 常规探测的迟到应答或超时不应干扰正在进行的成对复测。
                peer.standby = Default::default();
                review.outgoing = Some(Outgoing::new(route, now));
            } else {
                review.waiting_since = Some(waiting.unwrap_or(now));
            }
        }
        if peer.probe.last_sent.is_some_and(|t| now.saturating_duration_since(t) < LOCAL_PROBE_APART)
            || peer.local_leg.last_sent().is_some_and(|t| now.saturating_duration_since(t) < LOCAL_PROBE_APART)
        {
            return;
        }
        if let Some(round) = &mut review.outgoing {
            let Some(addr) = addr else { return };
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
                review.interrupt(now);
                return;
            }
            round.seq += 1;
            round.next = now + if round.seq == COUNT || round.seq == QualityProbe::SEQUENCES { PROBE_TIMEOUT_MAX } else { INTERVAL };
            return;
        }
        peer.standby.poll((!paired).then_some((route, hop)), (self.shared, key, id), now, budget, reserve);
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
        let auto = Automatic { immediate, healthy: peer.quality.healthy(peer, self.now), overloaded: &|p| self.overloaded(p) };
        peer.selector.automatic(candidates, &auto, pick)
    }
}

#[cfg(test)]
mod tests;
