//! 成对复测的一轮，发起和接收两侧的状态机。只管步骤和计时，不收发、不验签。
//!
//! ```text
//! 发起方                          接收方
//! Opening   ── Open{轮号} ──▶     发一个令牌，还不开始记
//!           ◀─ Accept{令牌} ──
//! Sampling  ── 60 对样本 ──▶      收到第一个样本才换掉上一轮
//! Querying  ── Query{令牌} ─▶
//!           ◀─ Report{掩码} ──
//! Done      有了结局，等控制任务核对这条路中途有没有断过，再决定结果算不算
//! ```
//!
//! 丢了多少只看接收方报的掩码。接收方没有答应过、额度不够没验签、重启过不认识令牌的，都不会报成丢失。

use std::time::{Duration, Instant};

use i3t_proto::probe::{ROUND_SAMPLES, RoundStep};

use super::ledger::{Loss, Outcome};
use crate::budget::Budget;
use crate::identity::Basis;
#[cfg(test)]
use crate::timing::Wait;
use crate::timing::{MIN_DWELL, PROBE_TIMEOUT_MAX};

/// 一轮最多多久。排不到发包额度时可能拖得很长，早期和晚期的样本就不能放在一起比了。
pub(super) const LIMIT: Duration = Duration::from_secs(90);
/// 每对样本间隔多久。一轮覆盖 30 秒，短促的突发丢包只影响其中一两组。
const SAMPLE_GAP: Duration = Duration::from_millis(500);
const OPEN_TRIES: u8 = 3;
const QUERY_TRIES: u8 = 4;
/// 遇到和路无关的临时问题时，多久之后再来。
pub(super) const SHORT_WAIT: Duration = Duration::from_secs(SHORT_WAIT_SECS as u64);
const SHORT_WAIT_SECS: u8 = 5;
const MASK: u64 = (1 << ROUND_SAMPLES) - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Opening { tries: u8 },
    Sampling { token: u64, seq: u8 },
    Querying { token: u64, tries: u8 },
    Done(Outcome, Option<Loss>),
}

/// 发起方的一轮。
#[derive(Debug)]
pub(super) struct Round {
    /// 测哪条中继，和哪一次验证的直连比。都是这一轮开始时的身份，结果只有在两个都没变时才算。
    pub(super) relay: Basis,
    pub(super) direct: Basis,
    id: u64,
    stage: Stage,
    next: Instant,
    deadline: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Next {
    Wait,
    /// 该在两条路上各发一份这一步。
    Send,
    /// 有了结局，测成了的还有结果。
    End(Outcome, Option<Loss>),
}

impl Round {
    pub(super) fn new(relay: Basis, direct: Basis, now: Instant) -> Self {
        let id = u64::from_be_bytes(i3t_underlay::random_bytes());
        Self { relay, direct, id, stage: Stage::Opening { tries: 0 }, next: now, deadline: now + LIMIT }
    }

    pub(super) fn poll(&self, now: Instant) -> Next {
        if let Stage::Done(outcome, loss) = self.stage {
            return Next::End(outcome, loss);
        }
        if now >= self.deadline {
            return Next::End(Outcome::Later(MIN_DWELL), None);
        }
        if now < self.next {
            return Next::Wait;
        }
        match self.stage {
            Stage::Opening { tries: OPEN_TRIES } | Stage::Querying { tries: QUERY_TRIES, .. } => Next::End(Outcome::NoAnswer, None),
            _ => Next::Send,
        }
    }

    #[cfg(test)]
    pub(super) fn waits(&self, now: Instant) -> Vec<Wait> {
        let Self { relay: _, direct: _, id: _, stage, next, deadline } = self;
        let step = match stage {
            Stage::Opening { .. } | Stage::Querying { .. } => PROBE_TIMEOUT_MAX,
            Stage::Sampling { .. } => SAMPLE_GAP,
            // 收到报告的同一轮就会结束，不该还留着。
            Stage::Done(..) => Duration::ZERO,
        };
        let whole = Wait { what: "一轮成对复测", until: *deadline, longest: LIMIT };
        Wait::limit("成对复测的下一步", Some(*next), step, now).into_iter().chain([whole]).collect()
    }

    /// 这一步在一条路上发的内容。
    pub(super) const fn step(&self, relayed: bool) -> Option<RoundStep> {
        Some(match self.stage {
            Stage::Opening { .. } => RoundStep::Open { round: self.id },
            Stage::Sampling { token, seq } => RoundStep::Sample { token, seq, relayed },
            Stage::Querying { token, .. } => RoundStep::Query { token },
            Stage::Done(..) => return None,
        })
    }

    /// 两条路上都交出去了。
    pub(super) fn sent(&mut self, now: Instant) {
        self.next = now + PROBE_TIMEOUT_MAX;
        match &mut self.stage {
            Stage::Opening { tries } | Stage::Querying { tries, .. } => *tries += 1,
            Stage::Sampling { token, seq } => {
                *seq += 1;
                if *seq < ROUND_SAMPLES {
                    self.next = now + SAMPLE_GAP;
                } else {
                    // 等最后一对样本也到了再问。
                    self.stage = Stage::Querying { token: *token, tries: 0 };
                }
            }
            Stage::Done(..) => {}
        }
    }

    /// 在等这个应答吗。不是的话不值得验签。
    pub(super) fn expects(&self, step: &RoundStep) -> bool {
        match (*step, self.stage) {
            (RoundStep::Accept { round, .. }, Stage::Opening { .. }) => round == self.id,
            (RoundStep::Refuse { id, .. }, Stage::Opening { .. }) => id == self.id,
            (RoundStep::Refuse { id: answered, .. } | RoundStep::Unknown { token: answered }, Stage::Sampling { token, .. }) => {
                answered == token
            }
            (
                RoundStep::Report { token: answered, .. } | RoundStep::Refuse { id: answered, .. } | RoundStep::Unknown { token: answered },
                Stage::Querying { token, tries },
            ) => tries > 0 && answered == token,
            _ => false,
        }
    }

    /// 一个验过签名、[`expects`](Self::expects) 的应答。有了结局也只是记在这里：结果算不算，由 [`poll`](Self::poll) 的一方核对过身份再定。
    pub(super) fn on_reply(&mut self, step: &RoundStep, now: Instant) {
        // 控制任务先收应答再 poll。只让期限内收到的应答进入 Done，即使结算时已经过期。
        if now >= self.deadline {
            return;
        }
        self.stage = match *step {
            RoundStep::Accept { token, .. } => {
                self.next = now;
                Stage::Sampling { token, seq: 0 }
            }
            RoundStep::Refuse { wait_secs, .. } => {
                Stage::Done(Outcome::Later(Duration::from_secs(u64::from(wait_secs)).clamp(SHORT_WAIT, MIN_DWELL)), None)
            }
            RoundStep::Unknown { .. } => Stage::Done(Outcome::Later(SHORT_WAIT), None),
            RoundStep::Report { direct, relayed, .. } => {
                let loss = compare(self.direct, direct, relayed, now);
                let outcome = if loss.relay_lost > 1 && !loss.relay_is_reliable() { Outcome::NotBetter } else { Outcome::Passed };
                Stage::Done(outcome, Some(loss))
            }
            RoundStep::Open { .. } | RoundStep::Sample { .. } | RoundStep::Query { .. } => return,
        };
    }
}

/// 位为 1 表示对端确实收到，按十个样本一组看失败是否跨越多个时段。
fn compare(direct: Basis, direct_seen: u64, relay_seen: u64, at: Instant) -> Loss {
    let missing = MASK & !direct_seen;
    let affected = (0..u32::from(ROUND_SAMPLES) / 10).filter(|group| missing & (0x3ff << (10 * group)) != 0).count();
    Loss { at, direct, direct_lost: missing.count_ones(), relay_lost: (MASK & !relay_seen).count_ones(), affected }
}

/// 接收方答应过的一轮。
#[derive(Debug)]
struct Intake {
    round: u64,
    token: u64,
    seen: [u64; 2],
    /// 有样本因为验签的额度不够没有记。这一轮的缺位不能当成丢包报出去。
    limited: bool,
}

/// 接收方：对每个对端最多记着一轮在收的和一轮答应了还没开始的。
#[derive(Debug)]
pub(super) struct Receiver {
    budget: Budget,
    active: Option<Intake>,
    offered: Option<Intake>,
}

impl Receiver {
    pub(super) const fn new(now: Instant) -> Self {
        Self { budget: Budget::new(10., 12., now), active: None, offered: None }
    }

    /// 这个对端的验签额度，发起和接收共用。
    pub(super) fn take(&mut self, now: Instant) -> bool {
        self.budget.take(now)
    }

    fn find(&mut self, token: u64) -> Option<&mut Intake> {
        self.active.iter_mut().chain(&mut self.offered).find(|intake| intake.token == token)
    }

    /// 值不值得验签。样本要从它自己说的那条路来，属于答应过的一轮，还没有记过。
    pub(super) fn expects(&mut self, step: &RoundStep, over_relay: bool) -> bool {
        match *step {
            RoundStep::Sample { token, seq, relayed } => {
                relayed == over_relay && self.find(token).is_some_and(|intake| intake.seen[usize::from(relayed)] & (1 << seq) == 0)
            }
            step => step.is_request(),
        }
    }

    /// 额度不够，没有验签就放弃了这一个。`shared`：不够的是全体对端共用的那一份，要告诉发起方不是路的问题。
    pub(super) fn skipped(&mut self, step: &RoundStep, shared: bool) -> Option<RoundStep> {
        match *step {
            RoundStep::Sample { token, .. } => {
                if let Some(intake) = self.find(token) {
                    intake.limited = true;
                }
                None
            }
            RoundStep::Open { round } if shared => Some(refuse(round)),
            _ => None,
        }
    }

    /// 一个验过签名的请求。返回要回答的内容。
    pub(super) fn on_request(&mut self, step: &RoundStep) -> Option<RoundStep> {
        match *step {
            RoundStep::Open { round } => {
                // 两条路上各来一份，也可能重发。同一轮始终是同一个令牌。
                let known = self.active.iter().chain(&self.offered).find(|intake| intake.round == round).map(|intake| intake.token);
                let token = known.unwrap_or_else(|| {
                    let token = u64::from_be_bytes(i3t_underlay::random_bytes());
                    self.offered = Some(Intake { round, token, seen: [0; 2], limited: false });
                    token
                });
                Some(RoundStep::Accept { round, token })
            }
            RoundStep::Sample { token, seq, relayed } => {
                if self.offered.as_ref().is_some_and(|intake| intake.token == token) {
                    self.active = self.offered.take();
                }
                if let Some(intake) = self.active.as_mut().filter(|intake| intake.token == token) {
                    intake.seen[usize::from(relayed)] |= 1 << seq;
                }
                None
            }
            RoundStep::Query { token } => Some(match self.find(token) {
                None => RoundStep::Unknown { token },
                Some(intake) if intake.limited => refuse(token),
                Some(intake) => RoundStep::Report { token, direct: intake.seen[0], relayed: intake.seen[1] },
            }),
            _ => None,
        }
    }
}

const fn refuse(id: u64) -> RoundStep {
    RoundStep::Refuse { id, wait_secs: SHORT_WAIT_SECS }
}

#[cfg(test)]
mod tests {
    use i3t_proto::NodeId;
    use i3t_proto::datagram::RelayPath;

    use super::*;
    use crate::identity::{Generation, Key, LinkId, Uplink};
    use crate::routing::PathId;

    const MS: Duration = Duration::from_millis(1);

    fn sides() -> (Basis, Basis) {
        let basis = |path, link| Basis { key: Key { path, link, uplink: Uplink(0) }, generation: Generation::default() };
        let relay = PathId::Relays(RelayPath::new(&[NodeId::new(3).unwrap()]).unwrap());
        (basis(relay, LinkId::Remote(7)), basis(PathId::Direct("203.0.113.7:4000".parse().unwrap()), LinkId::Direct(1)))
    }

    /// 两台机器之间的一轮：按各自的状态机推进，`lost` 决定哪一帧到不了（步骤、是不是经中继、是不是应答）。
    struct Pair {
        round: Round,
        receiver: Receiver,
        now: Instant,
    }

    impl Pair {
        fn new() -> Self {
            let now = Instant::now();
            let (relay, direct) = sides();
            Self { round: Round::new(relay, direct, now), receiver: Receiver::new(now), now }
        }

        fn run(&mut self, lost: impl Fn(&RoundStep, bool) -> bool) -> (Outcome, Option<Loss>) {
            loop {
                match self.round.poll(self.now) {
                    Next::Wait => {}
                    Next::End(outcome, loss) => return (outcome, loss),
                    Next::Send => {
                        let steps = [false, true].map(|relayed| (self.round.step(relayed).unwrap(), relayed));
                        self.round.sent(self.now);
                        for (step, relayed) in steps.into_iter().filter(|(step, relayed)| !lost(step, *relayed)) {
                            self.deliver(&step, relayed, &lost);
                        }
                    }
                }
                self.now += 50 * MS;
            }
        }

        fn deliver(&mut self, step: &RoundStep, relayed: bool, lost: impl Fn(&RoundStep, bool) -> bool) {
            if !self.receiver.expects(step, relayed) {
                return;
            }
            let reply = if self.receiver.take(self.now) { self.receiver.on_request(step) } else { self.receiver.skipped(step, false) };
            if let Some(reply) = reply.filter(|reply| !lost(reply, false) && self.round.expects(reply)) {
                self.round.on_reply(&reply, self.now);
            }
        }
    }

    #[test]
    fn a_round_reports_exactly_what_was_lost_on_each_way_there() {
        let (outcome, loss) = Pair::new().run(|_, _| false);
        let loss = loss.unwrap();
        assert_eq!((outcome, loss.direct_lost, loss.relay_lost, loss.affected), (Outcome::Passed, 0, 0, 0));

        let dropped = |step: &RoundStep, relayed: bool| match step {
            RoundStep::Sample { seq, .. } => {
                if relayed {
                    *seq == 5
                } else {
                    seq % 10 == 3
                }
            }
            _ => false,
        };
        let (outcome, loss) = Pair::new().run(dropped);
        let loss = loss.unwrap();
        assert_eq!((outcome, loss.direct_lost, loss.relay_lost, loss.affected), (Outcome::Passed, 6, 1, 6));
        assert!(loss.relay_is_reliable() && loss.direct == sides().1);

        let both = |step: &RoundStep, _| matches!(step, RoundStep::Sample { seq, .. } if seq % 10 == 3);
        assert_eq!(Pair::new().run(both).0, Outcome::NotBetter, "两边一样差");
    }

    #[test]
    fn a_receiver_that_never_agreed_or_forgot_the_round_is_not_reported_as_loss() {
        let mut pair = Pair::new();
        let start = pair.now;
        assert_eq!(pair.run(|step, _| matches!(step, RoundStep::Accept { .. })), (Outcome::NoAnswer, None));
        assert_eq!(pair.now, start + 3 * PROBE_TIMEOUT_MAX);

        // 接收方在采样途中重启：以前收到的都忘了，只能说不认识这个令牌。
        let mut pair = Pair::new();
        while !matches!(pair.round.stage, Stage::Sampling { seq: 30, .. }) {
            assert_eq!(pair.round.poll(pair.now), Next::Send);
            let step = pair.round.step(false).unwrap();
            pair.round.sent(pair.now);
            pair.deliver(&step, false, |_, _| false);
            pair.now += PROBE_TIMEOUT_MAX;
        }
        pair.receiver = Receiver::new(pair.now);
        pair.round.deadline += LIMIT;
        assert_eq!(pair.run(|_, _| false), (Outcome::Later(SHORT_WAIT), None));

        // 应答一直到不了：这一轮没有结论。
        assert_eq!(Pair::new().run(|step, _| matches!(step, RoundStep::Report { .. })), (Outcome::NoAnswer, None));
    }

    /// 发起方重启之后立刻开始新的一轮，上一轮的包还在路上。
    #[test]
    fn a_restarted_sender_starts_a_clean_round_at_once() {
        let mut pair = Pair::new();
        let old = pair.receiver.on_request(&RoundStep::Open { round: 1 });
        let Some(RoundStep::Accept { token: old, .. }) = old else { panic!("应答应") };
        for seq in 0..5 {
            let sample = RoundStep::Sample { token: old, seq, relayed: false };
            assert!(pair.receiver.expects(&sample, false));
            pair.receiver.on_request(&sample);
        }
        let (outcome, loss) = pair.run(|_, _| false);
        assert_eq!(outcome, Outcome::Passed);
        assert_eq!(loss.map(|loss| (loss.direct_lost, loss.relay_lost)), Some((0, 0)), "上一轮不影响新的一轮");
        assert!(!pair.receiver.expects(&RoundStep::Sample { token: old, seq: 9, relayed: false }, false), "迟到的旧样本不再认");
        assert_eq!(pair.receiver.on_request(&RoundStep::Query { token: old }), Some(RoundStep::Unknown { token: old }));
    }

    #[test]
    fn a_sample_skipped_for_lack_of_budget_makes_the_round_inconclusive_instead_of_lossy() {
        let mut pair = Pair::new();
        let skipping = std::cell::Cell::new(false);
        let result = loop {
            match pair.round.poll(pair.now) {
                Next::Send => {}
                Next::Wait => {
                    pair.now += 50 * MS;
                    continue;
                }
                Next::End(outcome, loss) => break (outcome, loss),
            }
            let step = pair.round.step(true).unwrap();
            pair.round.sent(pair.now);
            if matches!(step, RoundStep::Sample { seq: 20, .. }) {
                // 同一时刻有人用伪造的包把额度耗光了。
                while pair.receiver.take(pair.now) {}
                skipping.set(true);
            }
            pair.deliver(&step, true, |_, _| false);
        };
        assert!(skipping.get());
        assert_eq!(result, (Outcome::Later(SHORT_WAIT), None));

        let mut receiver = Receiver::new(pair.now);
        assert_eq!(receiver.skipped(&RoundStep::Open { round: 9 }, true), Some(RoundStep::Refuse { id: 9, wait_secs: 5 }));
        assert_eq!(receiver.skipped(&RoundStep::Open { round: 9 }, false), None, "这个对端自己发得太多，不回答");
    }

    #[test]
    fn samples_only_count_once_and_only_on_the_way_they_claim() {
        let mut receiver = Receiver::new(Instant::now());
        let Some(RoundStep::Accept { token, .. }) = receiver.on_request(&RoundStep::Open { round: 1 }) else { panic!("应答应") };
        assert_eq!(receiver.on_request(&RoundStep::Open { round: 1 }), Some(RoundStep::Accept { round: 1, token }), "另一条路上的那一份");
        let sample = RoundStep::Sample { token, seq: 0, relayed: true };
        assert!(!receiver.expects(&sample, false), "中继不能把样本改从直连送来");
        assert!(receiver.expects(&sample, true));
        receiver.on_request(&sample);
        assert!(!receiver.expects(&sample, true), "重放");
        assert!(!receiver.expects(&RoundStep::Sample { token: token ^ 1, seq: 1, relayed: true }, true), "没有答应过的令牌");
        assert!(!receiver.expects(&RoundStep::Unknown { token }, true), "应答不当请求处理");
        assert_eq!(receiver.on_request(&RoundStep::Open { round: 1 }), Some(RoundStep::Accept { round: 1, token }), "开始之后才到的那一份");
    }

    /// 先处理本批应答再推进定时器。两步之间跨过期限，按收到报告的时刻判断。
    #[test]
    fn a_report_must_arrive_before_the_deadline_even_when_polled_later() {
        let start = Instant::now();
        let deadline = start + LIMIT;
        let (relay, direct) = sides();
        let report = RoundStep::Report { token: 7, direct: MASK, relayed: MASK };
        for received in [deadline - MS, deadline, deadline + MS] {
            let mut round = Round::new(relay, direct, start);
            round.stage = Stage::Querying { token: 7, tries: 1 };
            assert!(round.expects(&report));
            round.on_reply(&report, received);
            let result = round.poll(deadline + 2 * MS);
            if received < deadline {
                assert!(matches!(result, Next::End(Outcome::Passed, Some(loss)) if loss.at == received));
            } else {
                assert_eq!(result, Next::End(Outcome::Later(MIN_DWELL), None));
            }
        }
    }

    #[test]
    fn a_round_that_cannot_get_its_packets_out_in_time_is_dropped() {
        let pair = Pair::new();
        assert_eq!(pair.round.poll(pair.now + LIMIT - MS), Next::Send);
        assert_eq!(pair.round.poll(pair.now + LIMIT), Next::End(Outcome::Later(MIN_DWELL), None));
    }
}
