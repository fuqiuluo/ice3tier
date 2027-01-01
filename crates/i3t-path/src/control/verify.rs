//! 备选中继的复核：测谁，什么时候发，怎么结束。业务一直走原来的路。
//!
//! 两种复核互不耽误，可以同时进行，也可以测同一条路：普通复核交替发大小包，看能不能转发、够不够快；
//! 成对复测（[`round`](super::round)）比较丢包。一个对端每种最多一项在进行，各自挑目标、各自排队、各自退避。
//! 它们带着开始时那条路的身份（[`Basis`]），身份一变就结束：说的是以前的情况，结果不管是什么都不算。
//! 没有变的话，已经发出去的探测就要等到它的结果：目标换了、对端不活跃了，也先等它回答或者超时，不能当作没有发过。
//!
//! 每一项都从 [`Verifier::finish`] 结束，由账本按结局决定退避和轮转（[`Ledger::settle`]），这里不另外记谁试过、谁失败过。
//! 排队和发包额度由 [`Scheduler`] 在所有对端之间分配，与对端之间的发包间隔由 [`Pacer`](super::pacer::Pacer) 管。
//!
//! 每一轮分两步，中间隔着选路：[`expire_checks`](View::expire_checks) 先把到点的结束掉，选路看到的账本里就没有还没处理的超时；
//! [`send_checks`](View::send_checks) 再按选路的结果挑目标、发下一批。

use std::time::{Duration, Instant};

use i3t_crypto::NodeKey;
use i3t_model::netmap::RoutingMode;
use i3t_proto::NodeId;
use i3t_proto::probe::{RoundFrame, RoundStep, Size};
use i3t_proto::session::Nonce;

use super::PeerState;
use super::ledger::{Check, Ledger, Outcome};
use super::pacer::Stream;
use super::round::{Next, Round, SHORT_WAIT};
use super::route::View;
use super::scheduler::{self, Scheduler};
use crate::identity::{Basis, Key};
use crate::routing::{Candidate, Detour, PathId};
use crate::table::{self, Hop};
#[cfg(test)]
use crate::timing::Wait;
use crate::timing::{EVAL_WINDOW, MIN_DWELL, PROBE_TIMEOUT_MAX, SWITCH_WINDOWS};

/// 普通复核多久发一个。每个评估窗口都有机会收到新样本，也大于等待应答的最长时间。
const INTERVAL: Duration = Duration::from_secs(3);
/// 一次名额用多久：收齐大小包，再连续胜出几个窗口。期满后与其他对端一起重新排队。
const LEASE: Duration = Duration::from_secs(EVAL_WINDOW.as_secs() * (SWITCH_WINDOWS as u64 + 1));

#[derive(Debug)]
struct Ordinary {
    basis: Basis,
    size: Size,
    flight: Option<(Nonce, Instant)>,
    /// 名额到什么时候为止。
    lease: Option<Instant>,
    /// 从什么时候开始等发下一个的额度。
    since: Option<Instant>,
}

impl Ordinary {
    fn new(basis: Basis) -> Self {
        Self { basis, size: Size::default(), flight: None, lease: None, since: None }
    }

    fn is_serving(&self, now: Instant) -> bool {
        self.lease.is_some_and(|until| now < until)
    }

    fn is_overdue(&self, now: Instant) -> bool {
        self.flight.is_some_and(|(_, sent)| now.saturating_duration_since(sent) >= PROBE_TIMEOUT_MAX)
    }
}

/// 现在该测谁。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Goals {
    ordinary: Option<Basis>,
    paired: Option<Basis>,
}

/// 选目标要看的全部输入。都没有变，也没有哪条路的退避到期，上次的目标就还有效，不必每一轮都把多跳组合过一遍。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Inputs {
    candidates: u64,
    ledger: u64,
    current: Option<PathId>,
    pairing: Option<Basis>,
    overload: bool,
}

#[derive(Debug)]
struct Plan {
    inputs: Inputs,
    until: Option<Instant>,
    goals: Goals,
}

#[derive(Debug, Default)]
pub(super) struct Verifier {
    ordinary: Option<Ordinary>,
    paired: Option<Round>,
    /// 成对复测从什么时候开始等名额。等的时候普通复核照常进行。
    queued: Option<Instant>,
    /// 在这之前不开始新的一轮成对复测。
    rest: Option<Instant>,
    plan: Option<Plan>,
}

impl Verifier {
    pub(super) const fn in_round(&self) -> bool {
        self.paired.is_some()
    }

    pub(super) const fn round_mut(&mut self) -> Option<&mut Round> {
        self.paired.as_mut()
    }

    pub(super) const fn queued(&self) -> Option<Instant> {
        self.queued
    }

    pub(super) fn request(&self, now: Instant) -> Option<scheduler::Ordinary> {
        let run = self.ordinary.as_ref()?;
        if run.is_serving(now) { Some(scheduler::Ordinary::Serving(run.since)) } else { run.since.map(scheduler::Ordinary::Waiting) }
    }

    /// 离开一项复核的唯一出口。没有在进行的就什么都不做。
    pub(super) fn finish(&mut self, check: Check, ledger: &mut Ledger, outcome: Outcome, overload: bool, now: Instant) {
        let key = match check {
            Check::Ordinary => self.ordinary.take().map(|run| run.basis.key),
            Check::Paired => self.paired.take().map(|round| round.relay.key),
        };
        let Some(key) = key else { return };
        ledger.settle(key, check, outcome, overload, now);
        if check == Check::Paired {
            let rest = match outcome {
                Outcome::Passed | Outcome::NotBetter | Outcome::NoAnswer => MIN_DWELL,
                Outcome::Later(wait) => wait,
                // 这条中继自己会退避或者排到后面，别的可以马上测。
                Outcome::NotSent | Outcome::Interrupted | Outcome::Withdrawn => return,
            };
            self.rest = Some(now + rest);
        }
    }

    fn flight(&self, nonce: &Nonce, now: Instant) -> Option<&Ordinary> {
        let run = self.ordinary.as_ref()?;
        (run.flight.is_some_and(|(flight, sent)| flight == *nonce && now >= sent) && !run.is_overdue(now)).then_some(run)
    }

    pub(super) fn expected_size(&self, nonce: &Nonce, now: Instant) -> Option<Size> {
        self.flight(nonce, now).map(|run| run.size)
    }

    /// 在等的探测得到了验过签名的回答。返回它是替哪一份证据发的、哪种大小、什么时候发的。
    pub(super) fn answered(&mut self, nonce: &Nonce, now: Instant) -> Option<(Basis, Size, Instant)> {
        self.flight(nonce, now)?;
        let run = self.ordinary.as_mut()?;
        let (_, sent) = run.flight.take()?;
        let size = run.size;
        run.size = size.alternate();
        Some((run.basis, size, sent))
    }

    #[cfg(test)]
    pub(super) fn waits(&self, now: Instant) -> Vec<Wait> {
        // 等额度、等名额都没有自己的期限，由调度器保证轮得到（见 `World::check_waits`）。`plan` 只是记下来的目标，输入一变就重算。
        let Self { ordinary, paired, queued: _, rest, plan: _ } = self;
        let mut waits: Vec<Wait> = paired.iter().flat_map(|round| round.waits(now)).collect();
        if let Some(Ordinary { basis: _, size: _, flight, lease, since: _ }) = ordinary {
            waits.extend(flight.map(|(_, sent)| Wait::from("普通复核的探测", sent, PROBE_TIMEOUT_MAX)));
            waits.extend(Wait::limit("普通复核的名额", *lease, LEASE, now));
        }
        waits.extend(Wait::limit("下一轮成对复测", *rest, MIN_DWELL, now));
        waits
    }

    #[cfg(test)]
    pub(super) fn ordinary(&self) -> Option<Basis> {
        self.ordinary.as_ref().map(|run| run.basis)
    }
}

impl View<'_> {
    fn overload(&self, peer: &PeerState) -> bool {
        self.mode == RoutingMode::DirectFirst && peer.policy_route.path().is_some_and(|path| self.overloaded(path))
    }

    /// 能和中继成对比较的直连。局域网直连不因为丢包离开，不用测。
    fn pairing_direct(&self, id: NodeId, peer: &PeerState) -> Option<Basis> {
        if self.mode != RoutingMode::DirectFirst || !peer.quality_probes || !self.allow_direct || peer.direct.is_lan_active() {
            return None;
        }
        let (addr, _) = peer.direct.active()?;
        self.basis(id, peer, PathId::Direct(addr))
    }

    /// 直连丢包迁到这条中继之后，还要用它来复测直连恢复没有，过载也照样测。
    fn recovering_on(&self, peer: &PeerState, path: PathId) -> bool {
        matches!(peer.selector.detour(), Detour::Lossy { .. }) && peer.policy_route.path() == Some(path)
    }

    /// 要不要复核这个对端的备选中继。
    fn verifies(&self, peer: &PeerState) -> bool {
        self.allow_relay && peer.pin.is_none() && peer.slot.is_active(&self.shared.clock)
    }

    /// `basis` 变了的一项复核怎么结束。连接换了的话以前那条路已经没有了，还是那次连接就让别的候选先来。
    fn outdated(&self, id: NodeId, peer: &PeerState, basis: Basis) -> Outcome {
        if self.identity(id, peer, basis.key.path) == Some(basis.key) { Outcome::Interrupted } else { Outcome::Withdrawn }
    }

    /// 到点的、有了结果的、没有意义了的复核都结束掉。在选路之前做；让出来的名额这一轮就能给别的对端。
    ///
    /// 先看身份，再看结果：说的不是现在的情况，没有应答也不能算在这条路头上。普通复核在前：它说这条路走不通时证据作废，
    /// 同一条路上的成对复测也跟着结束，不管报告是不是刚好也到了。
    pub(super) fn expire_checks(&self, id: NodeId, peer: &mut PeerState) {
        let now = self.now;
        if !self.verifies(peer) {
            peer.verifier.queued = None;
        }
        if let Some(run) = &peer.verifier.ordinary {
            let outcome = if !self.current(id, peer, run.basis) {
                Some(self.outdated(id, peer, run.basis))
            } else if run.is_overdue(now) {
                Some(Outcome::NoAnswer)
            } else {
                (run.flight.is_none() && !self.verifies(peer)).then_some(Outcome::Withdrawn)
            };
            if let Some(outcome) = outcome {
                let overload = self.overload(peer);
                peer.verifier.finish(Check::Ordinary, &mut peer.ledger, outcome, overload, now);
            }
        }
        if let Some(round) = &peer.verifier.paired {
            let (relay, path) = (round.relay, round.relay.key.path);
            let needed = self.verifies(peer)
                && self.pairing_direct(id, peer) == Some(round.direct)
                && (!self.overloaded(path) || self.recovering_on(peer, path));
            let (outcome, loss) = match round.poll(now) {
                _ if !self.current(id, peer, relay) => (self.outdated(id, peer, relay), None),
                _ if !needed => (Outcome::Withdrawn, None),
                Next::End(outcome, loss) => (outcome, loss),
                Next::Wait | Next::Send => return,
            };
            if let Some(loss) = loss {
                peer.ledger.report_loss(relay, loss);
            }
            peer.verifier.finish(Check::Paired, &mut peer.ledger, outcome, false, now);
        }
    }

    /// 按选路之后的情况挑目标，发下一批。
    pub(super) fn send_checks(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey, scheduler: &mut Scheduler) {
        if !self.verifies(peer) {
            return;
        }
        let direct = self.pairing_direct(id, peer);
        let goals = self.goals(id, peer, direct);
        if let (Some(relay), Some(direct)) = (goals.paired, direct) {
            // 确认有值得测的中继之后才占用名额。
            if scheduler.start(id) {
                peer.verifier.queued = None;
                peer.verifier.paired = Some(Round::new(relay, direct, self.now));
            } else {
                peer.verifier.queued.get_or_insert(self.now);
            }
        } else {
            peer.verifier.queued = None;
        }
        self.send_round(id, peer, key, scheduler);
        self.send_ordinary(id, peer, key, scheduler, goals.ordinary);
    }

    fn goals(&self, id: NodeId, peer: &mut PeerState, direct: Option<Basis>) -> Goals {
        let now = self.now;
        let rested = peer.verifier.rest.is_none_or(|until| now >= until);
        let suspicious = peer.direct.loss_suspected() || matches!(peer.selector.detour(), Detour::Lossy { .. });
        let pairing = direct.filter(|_| rested && suspicious && !peer.verifier.in_round());
        let overload = self.overload(peer);
        let inputs = |peer: &PeerState| Inputs {
            candidates: peer.paths.generation(),
            ledger: peer.ledger.revision(),
            current: peer.policy_route.path(),
            pairing,
            overload,
        };
        if let Some(plan) = &peer.verifier.plan
            && plan.inputs == inputs(peer)
            && plan.until.is_none_or(|until| now < until)
        {
            return plan.goals;
        }
        let ordinary = self.ordinary_target(id, peer, overload);
        let goals = Goals { ordinary, paired: pairing.and_then(|direct| self.paired_target(id, peer, direct)) };
        peer.verifier.plan = Some(Plan { inputs: inputs(peer), until: peer.ledger.next_retry(now), goals });
        goals
    }

    /// 普通复核的准入与提速、降价、过载迁移保持一致，避免一直测一条根本不能迁入的路。
    fn ordinary_target(&self, id: NodeId, peer: &mut PeerState, overload: bool) -> Option<Basis> {
        let now = self.now;
        let auto = self.mode == RoutingMode::DirectFirst;
        let current = peer.policy_route.path();
        let candidates = &peer.paths.candidates;
        let old = candidates.iter().find(|c| Some(c.path) == current);
        let speed = auto && matches!(current, Some(PathId::Direct(_)));
        let better =
            |c: &Candidate| overload || old.is_some_and(|old| !old.lan && if speed { c.faster_than(old) } else { c.cheaper_than(old) });
        let eligible: Vec<Basis> = candidates
            .iter()
            // 候选按代价排好了，没有过载时更贵的不用看。
            .take_while(|c| overload || old.is_some_and(|old| c.cost_ms < old.cost_ms))
            .filter(|c| {
                let PathId::Relays(path) = c.path else { return false };
                // 本机会话已有独立采样器，不要让两条探测流互相限频。
                let sampled = path.first() == self.shared.me && (!speed || self.needs_local_probe(id, peer));
                c.settled && Some(c.path) != current && !(auto && self.overloaded(c.path)) && !sampled && better(c)
            })
            .filter_map(|c| self.verifiable(id, peer, c.path, Check::Ordinary))
            .collect();
        let mut next = eligible.as_slice();
        let rest: Vec<Basis>;
        if let Some(run) = &peer.verifier.ordinary
            && eligible.contains(&run.basis)
        {
            let running = run.basis;
            let limit = old.filter(|_| speed).map_or(f64::INFINITY, Candidate::rtt_ms);
            // 对端先切换时，大小包的回程可能不同。没有别的候选时继续采样即可，有的话让出机会，发出去的先等到结果。
            if eligible.len() == 1 || run.flight.is_some() || !peer.ledger.falls_short(running, now, limit, peer.direct.link()) {
                return Some(running);
            }
            peer.verifier.finish(Check::Ordinary, &mut peer.ledger, Outcome::NotBetter, overload, now);
            rest = eligible.iter().copied().filter(|&basis| basis != running).collect();
            next = &rest;
        }
        next.iter().copied().min_by_key(|basis| peer.ledger.last_attempt(basis.key, Check::Ordinary))
    }

    /// 成对复测有单独的延迟和抖动上限。优先和在用的中继比较。
    fn paired_target(&self, id: NodeId, peer: &PeerState, direct: Basis) -> Option<Basis> {
        let current = peer.policy_route.path();
        let candidates = &peer.paths.candidates;
        let direct = candidates.iter().find(|c| c.path == direct.key.path)?;
        candidates
            .iter()
            .filter(|c| {
                let fits = || !self.overloaded(c.path) && c.reliable_alternative_to(direct);
                matches!(c.path, PathId::Relays(_)) && c.settled && (self.recovering_on(peer, c.path) || fits())
            })
            .filter_map(|c| self.verifiable(id, peer, c.path, Check::Paired))
            .min_by_key(|basis| (Some(basis.key.path) != current, peer.ledger.last_attempt(basis.key, Check::Paired)))
    }

    /// 能转发、不在退避里的路。
    fn verifiable(&self, id: NodeId, peer: &PeerState, path: PathId, check: Check) -> Option<Basis> {
        let free = |key: Key| !peer.ledger.cooling(key, check, self.now) && !peer.ledger.suspended(key, self.now);
        self.basis(id, peer, path).filter(|basis| free(basis.key))
    }

    pub(super) fn send_ordinary(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey, scheduler: &mut Scheduler, goal: Option<Basis>) {
        let now = self.now;
        if peer.verifier.ordinary.as_ref().map(|run| run.basis) != goal {
            if peer.verifier.ordinary.as_ref().is_some_and(|run| run.flight.is_some()) {
                return;
            }
            peer.verifier.finish(Check::Ordinary, &mut peer.ledger, Outcome::Withdrawn, false, now);
            peer.verifier.ordinary = goal.map(Ordinary::new);
        }
        let Some(run) = &mut peer.verifier.ordinary else { return };
        if run.flight.is_some() || !peer.pacer.ready(Stream::Standby, INTERVAL, now) {
            return;
        }
        let serving = run.is_serving(now);
        if !scheduler.take_ordinary(id, now, serving) {
            run.since.get_or_insert(now);
            return;
        }
        run.since = None;
        let (path, size) = (run.basis.key.path, run.size);
        let nonce = i3t_underlay::random_bytes();
        peer.pacer.sent(Stream::Standby, now);
        let sent = self.resolve(id, peer, path).is_some_and(|(_, hop)| self.send_ping(id, key, &hop, nonce, size));
        if !sent {
            let overload = self.overload(peer);
            peer.verifier.finish(Check::Ordinary, &mut peer.ledger, Outcome::NotSent, overload, now);
        } else if let Some(run) = &mut peer.verifier.ordinary {
            run.flight = Some((nonce, now));
            if !serving {
                run.lease = Some(now + LEASE);
            }
        }
    }

    fn send_round(&self, id: NodeId, peer: &mut PeerState, key: &NodeKey, scheduler: &mut Scheduler) {
        let now = self.now;
        let Some(round) = &peer.verifier.paired else { return };
        if round.poll(now) != Next::Send || !scheduler.take_pair(now) {
            return;
        }
        let send = |relayed: bool| {
            let path = if relayed { round.relay.key.path } else { round.direct.key.path };
            let hop = self.resolve(id, peer, path).map(|(_, hop)| hop);
            hop.zip(round.step(relayed)).is_some_and(|(hop, step)| self.send_step(id, key, &hop, step))
        };
        // 只要不能保证两份都交出去就放弃整轮，绝不把本机队列不足当成丢包。
        let failed = if !send(false) {
            Some(Outcome::Later(SHORT_WAIT))
        } else if !send(true) {
            Some(Outcome::NotSent)
        } else {
            None
        };
        if let Some(outcome) = failed {
            peer.verifier.finish(Check::Paired, &mut peer.ledger, outcome, false, now);
        } else if let Some(round) = peer.verifier.round_mut() {
            round.sent(now);
        }
    }

    fn send_step(&self, id: NodeId, key: &NodeKey, hop: &Hop, step: RoundStep) -> bool {
        table::send_frame_via(self.shared, id, hop, &signed(self.shared.me, id, key, step).to_bytes())
    }
}

/// 给成对复测的一步签名。
pub(super) fn signed(src: NodeId, dst: NodeId, key: &NodeKey, step: RoundStep) -> RoundFrame {
    let mut frame = RoundFrame { src, dst, step, signature: [0; 64] };
    frame.signature = *key.sign(frame.purpose(), &frame.signed_message()).as_bytes();
    frame
}
