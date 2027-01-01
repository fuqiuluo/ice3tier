//! 到一个对端的证据账本：每条测过的路一条记录，存在它的 [`Key`] 名下。
//!
//! 一条记录里有两样东西，寿命不一样：
//!
//! - **证据**（大小包的往返、成对复测的结果）属于一个 [`Basis`]。写和读都要给出它，和记录里的那一代不一样就当作没有：
//!   这条路中断过，或者以前的证据作废过。作废就是换一代，所以开始测的时候还没作废、作废之后才到的结果也写不进来。
//! - **限制**（退避、暂停）只看 [`Key`]，到写明的时候为止。证据作废多少次都不影响它们。
//!
//! 一次复测的结局只有 [`Outcome`] 这几种，退避和轮转都由 [`Ledger::settle`] 按结局处理。两种复测各自退避，互不耽误；
//! 只有说明整条路不能用的失败才同时挡住两种复测，这期间这条路上的证据也不算：
//!
//! | 结局 | 普通复核 | 成对复测 |
//! |---|---|---|
//! | 没有应答 | **整条路**，以前的证据作废 | 只影响成对复测：两条路都问过，说明不了是哪一条 |
//! | 本机发不出去 | **整条路**，证据留着 | **整条路**，证据留着 |
//! | 不够好 | 只影响普通复核 | 只影响成对复测 |
//! | 中途中断过 | 不等，别的候选先来 | 不等，别的候选先来 |

use std::collections::HashMap;
use std::time::{Duration, Instant};

use i3t_proto::probe::Size;

use crate::estimate::{ProbePair, ReturnPath};
use crate::identity::{Basis, Generation, Key, Line, LinkId};
#[cfg(test)]
use crate::timing::Wait;
use crate::timing::{EVAL_WINDOW, MIN_DWELL};

/// 连续没有回答的路多久之内不再选。只剩它时照样用，同时继续验证。
const HOLD: Duration = Duration::from_secs(20);
/// 一轮成对复测的结果多久之内有效。
const LOSS_TTL: Duration = Duration::from_secs(60);
/// 不属于任何候选此刻身份、这么久又没有动过的记录可以丢掉。丢掉就忘了证据作废过，所以要比任何一次测量都久：
/// 作废之前开始的那些，到这时候都已经有了结果。
const KEEP: Duration = Duration::from_secs(120);
const _: () = assert!(KEEP.as_secs() > super::round::LIMIT.as_secs());
/// 本机发不出去时先等多久，连续发生时加倍到多久为止。
const UNSENT_MIN: Duration = Duration::from_secs(5);
const UNSENT_MAX: Duration = Duration::from_secs(30);

/// 两类复测的准入条件不同，各自轮转。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Check {
    /// 一大一小两个往返，证明这条路能转发、够快。
    Ordinary,
    /// 和直连同时发 60 对样本，比较两条去程各丢多少。
    Paired,
}

/// 一次复测怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// 测完了，这条路没有问题。
    Passed,
    /// 测完了，达不到换路的条件。
    NotBetter,
    /// 发出去了，没有等到应答。
    NoAnswer,
    /// 本机没能把包交给这条路的首跳：队列满了，或者套接字拒发。说明不了链路好坏。
    NotSent,
    /// 没有测成，也不是这条路的问题（对端现在不收、直连一侧发不出去）。多久之后再测。
    Later(Duration),
    /// 测到一半这条路中断过，或者它的证据作废了，这次的结果不能用。它随时可以再测，但是让别的候选先来。
    Interrupted,
    /// 不用再测了：连接换了，或者没有必要了。
    Withdrawn,
}

/// 一轮成对复测的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Loss {
    pub(super) at: Instant,
    /// 和哪一次验证的直连比的。
    pub(super) direct: Basis,
    pub(super) direct_lost: u32,
    pub(super) relay_lost: u32,
    /// 直连的丢包落在几个十包组里。
    pub(super) affected: usize,
}

impl Loss {
    /// 中继明显更可靠。以相同比例降损为准，保留最低样本数和跨时段要求，避免单次突发触发迁移。
    pub(super) fn relay_is_reliable(&self) -> bool {
        self.direct_lost >= 6 && self.affected >= 3 && self.relay_lost * 4 <= self.direct_lost
    }

    /// 反过来，直连明显更可靠。差得不多时只是样本的起伏，不算。
    pub(super) fn direct_is_reliable(&self) -> bool {
        self.relay_lost >= 6 && self.direct_lost * 4 <= self.relay_lost
    }

    /// 直连不再明显丢包。
    pub(super) fn direct_is_clean(&self) -> bool {
        self.direct_lost <= 3
    }
}

#[derive(Debug, Clone, Copy)]
struct Attempt {
    ended: Instant,
    /// 这种复测什么时候可以再做。
    until: Instant,
}

/// 这一代里测到的。
#[derive(Debug, Default)]
struct Evidence {
    generation: Generation,
    pair: ProbePair,
    loss: Option<Loss>,
}

impl Evidence {
    fn new(generation: Generation) -> Self {
        Self { generation, ..Self::default() }
    }
}

#[derive(Debug, Default)]
struct Record {
    evidence: Evidence,
    attempts: [Option<Attempt>; 2],
    /// 复测说明整条路不能用，到什么时候为止。
    blocked: Option<Instant>,
    /// 连续第几次发不出去。
    unsent: u32,
    suspended: Option<Instant>,
    touched: Option<Instant>,
}

#[derive(Debug, Default)]
pub(super) struct Ledger {
    records: HashMap<Key, Record>,
    /// 内容每变一次加一。
    revision: u64,
    /// 暂停名单每变一次加一。
    holds: u64,
}

impl Ledger {
    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) const fn holds(&self) -> u64 {
        self.holds
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.records.len()
    }

    #[cfg(test)]
    pub(super) fn waits(&self, now: Instant) -> Vec<Wait> {
        let limits = |record: &Record| {
            // 往返和丢包的结果有期限，读的时候才看；`touched` 决定什么时候丢掉整条记录。
            let Record { evidence: _, attempts, blocked, unsent: _, suspended, touched: _ } = record;
            let [ordinary, paired] = attempts.map(|attempt| attempt.map(|Attempt { ended: _, until }| until));
            [
                Wait::limit("普通复核的退避", ordinary, MIN_DWELL, now),
                Wait::limit("成对复测的退避", paired, MIN_DWELL * 2, now),
                Wait::limit("整条路的退避", *blocked, MIN_DWELL, now),
                Wait::limit("暂停", *suspended, HOLD, now),
            ]
        };
        let Self { records, revision: _, holds: _ } = self;
        records.values().flat_map(limits).flatten().collect()
    }

    fn entry(&mut self, key: Key, now: Instant) -> &mut Record {
        self.revision += 1;
        let record = self.records.entry(key).or_default();
        record.touched = Some(now);
        record
    }

    /// 从现在起在这条路上测的，都属于哪一份证据。
    pub(crate) fn basis(&self, line: Line) -> Basis {
        let voided = self.records.get(&line.key).map_or(Generation::default(), |record| record.evidence.generation);
        Basis { key: line.key, generation: line.since.max(voided) }
    }

    /// 写证据的唯一入口。`basis` 是开始测的时候定下来的：那之后已经换过代的，结果说的是以前，不收。
    fn record(&mut self, basis: Basis, now: Instant, write: impl FnOnce(&mut Record)) {
        if self.records.get(&basis.key).is_some_and(|record| record.evidence.generation > basis.generation) {
            return;
        }
        let record = self.entry(basis.key, now);
        if record.evidence.generation != basis.generation {
            record.evidence = Evidence::new(basis.generation);
        }
        write(record);
    }

    /// 读证据的唯一入口。`basis` 是此刻的。
    fn evidence(&self, basis: Basis) -> Option<&Evidence> {
        self.records.get(&basis.key).map(|record| &record.evidence).filter(|evidence| evidence.generation == basis.generation)
    }

    /// 这条路此刻走不通：到现在为止测到的、还在测的全部作废。限制照旧。
    fn void(&mut self, key: Key, now: Instant) {
        self.entry(key, now).evidence = Evidence::new(Generation::next());
    }

    /// 一个按时的签名应答。
    pub(super) fn answered(&mut self, basis: Basis, size: Size, via: ReturnPath, sent: Instant, now: Instant) {
        self.record(basis, now, |record| {
            record.evidence.pair.record(size, via, sent, now);
            record.unsent = 0;
        });
    }

    /// 对端在本节点的 relay 上的会话的采样没有按时回来。对端可能只是限了频，所以这条路照样可以测
    /// （见 [`Sampler`](crate::estimate::Sampler)），但之前测到的不再说明现在的情况。
    pub(super) fn unanswered(&mut self, key: Key, now: Instant) {
        self.void(key, now);
    }

    /// 大小包都按时回来过、耗时都不超过 `limit_ms` 时，返回较新那个应答的时刻。
    pub(super) fn confirmed(&self, basis: Basis, now: Instant, limit_ms: f64, direct: Option<LinkId>) -> Option<Instant> {
        self.evidence(basis)?.pair.confirmed(now, limit_ms, direct)
    }

    /// 大小包都测到了，但是不够好。
    pub(super) fn falls_short(&self, basis: Basis, now: Instant, limit_ms: f64, direct: Option<LinkId>) -> bool {
        self.evidence(basis).and_then(|evidence| evidence.pair.comparison(now, limit_ms, direct)) == Some(false)
    }

    /// 在 `relay` 上做完的一轮成对复测。
    pub(super) fn report_loss(&mut self, relay: Basis, loss: Loss) {
        self.record(relay, loss.at, |record| {
            record.evidence.loss = Some(loss);
            record.unsent = 0;
        });
    }

    /// `relay` 和现在的直连 `direct` 比过的、还有效的结果。
    pub(super) fn loss(&self, relay: Basis, direct: Basis, now: Instant) -> Option<Loss> {
        self.evidence(relay)?.loss.filter(|loss| loss.direct == direct && now.saturating_duration_since(loss.at) < LOSS_TTL)
    }

    /// 现在的直连最近一次成对复测的结果，不管是和哪条中继比的。它说的是直连，所以不看那条中继后来中断过没有；
    /// 那条中继的证据作废时它跟着没了，等下一轮就是。
    pub(super) fn latest_loss(&self, direct: Basis, now: Instant) -> Option<Loss> {
        let found = self.records.values().filter_map(|record| record.evidence.loss);
        found.filter(|loss| loss.direct == direct && now.saturating_duration_since(loss.at) < LOSS_TTL).max_by_key(|loss| loss.at)
    }

    /// 连续没有回答，一段时间内不选它。以前测得再好也不算数了。
    pub(super) fn suspend(&mut self, key: Key, now: Instant) {
        self.void(key, now);
        self.entry(key, now).suspended = Some(now + HOLD);
        self.holds += 1;
    }

    /// 它又有回答了。
    pub(super) fn resume(&mut self, key: Key) {
        if let Some(record) = self.records.get_mut(&key)
            && record.suspended.take().is_some()
        {
            self.revision += 1;
            self.holds += 1;
        }
    }

    pub(super) fn suspended(&self, key: Key, now: Instant) -> bool {
        self.records.get(&key).and_then(|record| record.suspended).is_some_and(|until| now < until)
    }

    /// 最早什么时候有一条路结束暂停。
    pub(super) fn next_resume(&self, now: Instant) -> Option<Instant> {
        self.records.values().filter_map(|record| record.suspended).filter(|&until| now < until).min()
    }

    /// 复测结束时唯一的出口：按结局决定退避多久、只退避这一种还是整条路、要不要让别的候选先试（见模块文档）。
    pub(super) fn settle(&mut self, key: Key, check: Check, outcome: Outcome, overload: bool, now: Instant) {
        let (rest, block) = match (outcome, check) {
            (Outcome::NotBetter, Check::Ordinary) => (MIN_DWELL, Duration::ZERO),
            (Outcome::NotBetter | Outcome::NoAnswer, Check::Paired) => (MIN_DWELL * 2, Duration::ZERO),
            // 两端收到过载通告的时间不完全一致，首次应答可能仍被旧中继丢弃。
            (Outcome::NoAnswer, Check::Ordinary) => (Duration::ZERO, if overload { EVAL_WINDOW } else { MIN_DWELL }),
            (Outcome::NotSent, _) => {
                let unsent = self.records.get(&key).map_or(0, |record| record.unsent);
                (Duration::ZERO, (UNSENT_MIN * 2u32.pow(unsent.min(3))).min(UNSENT_MAX))
            }
            (Outcome::Interrupted, _) => (Duration::ZERO, Duration::ZERO),
            // 不是这条路的问题，下次照样先轮到它。
            (Outcome::Passed | Outcome::Later(_) | Outcome::Withdrawn, _) => return,
        };
        let record = self.entry(key, now);
        record.attempts[check as usize] = Some(Attempt { ended: now, until: now + rest });
        record.unsent = match outcome {
            Outcome::NotSent => record.unsent + 1,
            // 中断的是首跳后面，说明不了本机现在发不发得出去。
            Outcome::Interrupted => record.unsent,
            _ => 0,
        };
        if !block.is_zero() {
            record.blocked = Some(now + block);
        }
        if (outcome, check) == (Outcome::NoAnswer, Check::Ordinary) {
            self.void(key, now);
        }
    }

    /// 复测说明整条路不能用：先不测它，它的证据也不算。
    pub(super) fn blocked(&self, key: Key, now: Instant) -> bool {
        self.records.get(&key).and_then(|record| record.blocked).is_some_and(|until| now < until)
    }

    /// 先不对它做这一种复测。
    pub(super) fn cooling(&self, key: Key, check: Check, now: Instant) -> bool {
        self.blocked(key, now)
            || self.records.get(&key).and_then(|record| record.attempts[check as usize]).is_some_and(|attempt| now < attempt.until)
    }

    /// 最早什么时候有一条路结束退避。
    pub(super) fn next_retry(&self, now: Instant) -> Option<Instant> {
        let ends =
            self.records.values().flat_map(|record| record.attempts.iter().flatten().map(|attempt| attempt.until).chain(record.blocked));
        ends.filter(|&at| now < at).min()
    }

    /// 上次这样测它、没有通过是什么时候。没有试过的排在最前面，试过的里面先轮到最久以前的，候选再多也都轮得到。
    pub(super) fn last_attempt(&self, key: Key, check: Check) -> Option<Instant> {
        self.records.get(&key)?.attempts[check as usize].map(|attempt| attempt.ended)
    }

    /// 丢掉很久没有动过、也不属于任何候选此刻身份的记录。路还是候选、身份换过的，旧身份的也要丢。
    pub(super) fn prune(&mut self, now: Instant, is_candidate: impl Fn(Key) -> bool) {
        self.records.retain(|&key, record| record.touched.is_some_and(|at| now.saturating_duration_since(at) < KEEP) || is_candidate(key));
    }
}

#[cfg(test)]
mod tests {
    use i3t_proto::NodeId;
    use i3t_proto::datagram::RelayPath;

    use super::*;
    use crate::identity::Uplink;
    use crate::routing::PathId;

    const S: Duration = Duration::from_secs(1);

    /// 一直没有中断过时的身份。
    fn steady(key: Key) -> Basis {
        Basis { key, generation: Generation::default() }
    }

    fn relay(id: u32, link: u64) -> Key {
        let path = RelayPath::new(&[NodeId::new(id).unwrap()]).unwrap();
        Key { path: PathId::Relays(path), link: LinkId::Remote(link), uplink: Uplink(0) }
    }

    fn direct(link: u64) -> Key {
        Key { path: PathId::Direct("203.0.113.7:4000".parse().unwrap()), link: LinkId::Direct(link), uplink: Uplink(0) }
    }

    fn lost(direct_lost: u32, relay_lost: u32, affected: usize) -> Loss {
        Loss { at: Instant::now(), direct: steady(direct(1)), direct_lost, relay_lost, affected }
    }

    #[test]
    fn a_reliable_relay_needs_persistent_direct_losses_and_a_fourfold_reduction() {
        assert!(!lost(6, 0, 1).relay_is_reliable(), "集中在一组里是突发");
        assert!(!lost(5, 0, 5).relay_is_reliable());
        assert!(!lost(6, 2, 3).relay_is_reliable(), "中继也丢了两个");
        assert!(lost(6, 1, 3).relay_is_reliable());
        assert!(lost(8, 2, 6).relay_is_reliable());
        assert!(!lost(8, 3, 6).relay_is_reliable());
        assert!(lost(3, 0, 3).direct_is_clean() && !lost(4, 0, 3).direct_is_clean());
        assert!(lost(1, 6, 1).direct_is_reliable() && lost(2, 8, 2).direct_is_reliable());
        assert!(!lost(0, 5, 0).direct_is_reliable() && !lost(5, 8, 3).direct_is_reliable());
    }

    #[test]
    fn evidence_is_only_found_under_the_identity_it_was_measured_for() {
        let now = Instant::now();
        let mut ledger = Ledger::default();
        let measured = steady(relay(3, 7));
        for size in [Size::Large, Size::Small] {
            ledger.answered(measured, size, ReturnPath::Relayed, now, now + S / 10);
        }
        ledger.report_loss(measured, Loss { at: now, ..lost(9, 0, 6) });
        let at = now + S;
        let [first, second] = [1, 2].map(|link| steady(direct(link)));
        assert!(ledger.confirmed(measured, at, 200., None).is_some());
        assert!(ledger.loss(measured, first, at).is_some());
        let moved = steady(Key { uplink: Uplink(1), ..relay(3, 7) });
        let interrupted = Basis { generation: Generation::next(), ..measured };
        for other in [steady(relay(3, 8)), steady(relay(4, 7)), moved, interrupted] {
            assert!(ledger.confirmed(other, at, 200., None).is_none(), "{other:?}");
            assert!(ledger.loss(other, first, at).is_none(), "{other:?}");
        }
        assert!(ledger.loss(measured, second, at).is_none(), "直连重新验证过，以前的比较不算");
        assert!(ledger.latest_loss(first, at).is_some());
        assert!(ledger.latest_loss(first, now + LOSS_TTL).is_none(), "旧结果不能反复触发选路");
    }

    /// 一条路中断过，或者它的证据作废过：那之前开始的测量不管什么时候到都写不进来，那之后测的才算，以前的也不会和它混在一起。
    #[test]
    fn a_result_from_before_an_interruption_or_a_void_is_not_recorded_however_late_it_arrives() {
        let now = Instant::now();
        let key = relay(3, 7);
        let voided: [fn(&mut Ledger, Key, Instant) -> Line; 4] = [
            |_, key, _| Line { key, since: Generation::next() },
            |ledger, key, now| {
                ledger.settle(key, Check::Ordinary, Outcome::NoAnswer, false, now);
                Line { key, since: Generation::default() }
            },
            |ledger, key, now| {
                ledger.suspend(key, now);
                Line { key, since: Generation::default() }
            },
            |ledger, key, now| {
                ledger.unanswered(key, now);
                Line { key, since: Generation::default() }
            },
        ];
        for (case, void) in voided.into_iter().enumerate() {
            let mut ledger = Ledger::default();
            let before = ledger.basis(Line { key, since: Generation::default() });
            ledger.answered(before, Size::Large, ReturnPath::Relayed, now, now);
            let line = void(&mut ledger, key, now);
            let after = ledger.basis(line);
            assert!(after.generation > before.generation, "{case}");
            // 之前发的小包和之前开始的一轮，结果现在才到。
            ledger.answered(before, Size::Small, ReturnPath::Relayed, now, now + S);
            ledger.report_loss(before, Loss { at: now + S, ..lost(9, 0, 6) });
            let seen = |ledger: &Ledger| {
                (ledger.confirmed(after, now + S, 2000., None).is_some(), ledger.loss(after, steady(direct(1)), now + S).is_some())
            };
            assert_eq!(seen(&ledger), (false, false), "{case}");
            ledger.answered(after, Size::Small, ReturnPath::Relayed, now, now + S);
            assert_eq!(seen(&ledger), (false, false), "{case}：不能和以前的大包凑成一对");
            ledger.answered(after, Size::Large, ReturnPath::Relayed, now, now + S);
            ledger.report_loss(after, Loss { at: now + S, ..lost(9, 0, 6) });
            assert_eq!(seen(&ledger), (true, true), "{case}");
            ledger.answered(before, Size::Large, ReturnPath::Relayed, now, now + S);
            assert_eq!(seen(&ledger), (true, true), "{case}：迟到的也不能把新的冲掉");
            assert_eq!(ledger.basis(line), after, "{case}：测到东西不换代");
        }
    }

    /// 证据作废不解除限制，限制到期也不让作废的证据回来。
    #[test]
    fn voiding_evidence_and_lifting_limits_do_not_affect_each_other() {
        let now = Instant::now();
        let key = relay(3, 7);
        let mut ledger = Ledger::default();
        let limits = |ledger: &Ledger, at| (ledger.suspended(key, at), ledger.blocked(key, at), ledger.cooling(key, Check::Paired, at));
        ledger.suspend(key, now);
        ledger.settle(key, Check::Ordinary, Outcome::NoAnswer, false, now);
        ledger.settle(key, Check::Paired, Outcome::NotBetter, false, now);
        assert_eq!(limits(&ledger, now), (true, true, true));
        let interrupted = ledger.basis(Line { key, since: Generation::next() });
        ledger.unanswered(key, now);
        ledger.answered(interrupted, Size::Large, ReturnPath::Relayed, now, now);
        assert_eq!(limits(&ledger, now), (true, true, true), "中断、作废、又测到了东西，该等的照样等");

        let mut ledger = Ledger::default();
        let steady = Line { key, since: Generation::default() };
        for size in [Size::Large, Size::Small] {
            ledger.answered(ledger.basis(steady), size, ReturnPath::Relayed, now, now);
        }
        ledger.suspend(key, now);
        ledger.resume(key);
        assert!(!ledger.suspended(key, now));
        assert_eq!(ledger.confirmed(ledger.basis(steady), now, 200., None), None, "又有回答了，以前测的也不回来");
    }

    #[test]
    fn a_suspended_path_loses_its_evidence_and_comes_back_when_it_answers() {
        let now = Instant::now();
        let key = relay(3, 7);
        let mut ledger = Ledger::default();
        let line = Line { key, since: Generation::default() };
        ledger.report_loss(ledger.basis(line), Loss { at: now, ..lost(9, 0, 6) });
        ledger.suspend(key, now);
        assert!(ledger.suspended(key, now + S) && !ledger.suspended(relay(3, 8), now + S));
        assert_eq!(ledger.loss(ledger.basis(line), steady(direct(1)), now + S), None, "已停止转发的路不能凭旧结果再次获选");
        assert_eq!(ledger.next_resume(now + S), Some(now + HOLD));
        assert!(!ledger.suspended(key, now + HOLD));
        let before = ledger.holds();
        ledger.resume(key);
        assert!(!ledger.suspended(key, now + S));
        assert_ne!(ledger.holds(), before);
        ledger.resume(key);
        assert_eq!(ledger.holds(), before + 1, "没有变化就不通知");
    }

    /// 每种结局的退避和轮转。左边是结局，右边是退避多久、退避的是不是整条路，没有退避的下次照样先轮到它。
    #[test]
    fn every_outcome_decides_what_waits_for_how_long_and_whether_others_go_first() {
        const CHECK: bool = false;
        const PATH: bool = true;
        let cases = [
            (Check::Ordinary, Outcome::Passed, false, None),
            (Check::Ordinary, Outcome::NotBetter, false, Some((30, CHECK))),
            (Check::Ordinary, Outcome::NoAnswer, false, Some((30, PATH))),
            (Check::Ordinary, Outcome::NoAnswer, true, Some((5, PATH))),
            (Check::Ordinary, Outcome::NotSent, false, Some((5, PATH))),
            (Check::Ordinary, Outcome::Interrupted, false, Some((0, CHECK))),
            (Check::Ordinary, Outcome::Withdrawn, false, None),
            (Check::Paired, Outcome::Passed, false, None),
            (Check::Paired, Outcome::NotBetter, false, Some((60, CHECK))),
            (Check::Paired, Outcome::NoAnswer, true, Some((60, CHECK))),
            (Check::Paired, Outcome::NotSent, false, Some((5, PATH))),
            (Check::Paired, Outcome::Later(5 * S), false, None),
            (Check::Paired, Outcome::Interrupted, false, Some((0, CHECK))),
            (Check::Paired, Outcome::Withdrawn, false, None),
        ];
        let now = Instant::now();
        let key = relay(3, 7);
        for (check, outcome, overload, backoff) in cases {
            let mut ledger = Ledger::default();
            ledger.settle(key, check, outcome, overload, now);
            let until = backoff.map(|(secs, _)| now + secs * S);
            let whole = backoff.is_some_and(|(_, reach)| reach == PATH);
            let other = if check == Check::Ordinary { Check::Paired } else { Check::Ordinary };
            let waits = until.filter(|&until| now < until);
            assert_eq!(ledger.next_retry(now), waits, "{check:?} {outcome:?}");
            assert_eq!(ledger.last_attempt(key, check), until.map(|_| now), "{check:?} {outcome:?}");
            assert_eq!(ledger.last_attempt(key, other), None, "轮转也是各算各的");
            assert_eq!(ledger.cooling(key, check, now), waits.is_some());
            assert_eq!((ledger.blocked(key, now), ledger.cooling(key, other, now)), (whole, whole), "{check:?} {outcome:?}");
            assert!(until.is_none_or(|until| !ledger.cooling(key, check, until) && !ledger.blocked(key, until)));
            assert!(!ledger.cooling(relay(3, 8), check, now), "新会话不背旧会话的退避");
        }
    }

    /// 普通复核没有应答，说明这条路此刻不能转发：之前测的不管是哪一种，退避结束之后也不能再用。别的失败不碰证据。
    #[test]
    fn only_an_unanswered_round_trip_voids_what_was_measured_before() {
        let now = Instant::now();
        let key = relay(3, 7);
        for (check, outcome, kept) in [
            (Check::Ordinary, Outcome::NoAnswer, false),
            (Check::Ordinary, Outcome::NotBetter, true),
            (Check::Ordinary, Outcome::NotSent, true),
            (Check::Paired, Outcome::NoAnswer, true),
            (Check::Paired, Outcome::NotBetter, true),
        ] {
            let mut ledger = Ledger::default();
            let line = Line { key, since: Generation::default() };
            for size in [Size::Large, Size::Small] {
                ledger.answered(ledger.basis(line), size, ReturnPath::Relayed, now, now + S / 10);
            }
            ledger.report_loss(ledger.basis(line), Loss { at: now, ..lost(9, 0, 6) });
            ledger.settle(key, check, outcome, false, now + S);
            let now = now + S;
            let basis = ledger.basis(line);
            let left = (ledger.confirmed(basis, now, 200., None).is_some(), ledger.loss(basis, steady(direct(1)), now).is_some());
            assert_eq!(left, (kept, kept), "{check:?} {outcome:?}");
        }
    }

    #[test]
    fn repeated_local_send_failures_back_off_further_until_something_else_happens() {
        let mut now = Instant::now();
        let key = relay(3, 7);
        let mut ledger = Ledger::default();
        for secs in [5, 10, 20, 30, 30] {
            ledger.settle(key, Check::Ordinary, Outcome::NotSent, false, now);
            assert_eq!(ledger.next_retry(now), Some(now + secs * S));
            now += secs * S;
        }
        // 复核到一半路中断过，不说明发得出去了，不能因此又从头退避。
        ledger.settle(key, Check::Ordinary, Outcome::Interrupted, false, now);
        ledger.settle(key, Check::Ordinary, Outcome::NotSent, false, now);
        assert_eq!(ledger.next_retry(now), Some(now + UNSENT_MAX));
        now += UNSENT_MAX;
        let basis = steady(key);
        let sent: [fn(&mut Ledger, Basis, Instant); 3] = [
            |ledger, basis, now| ledger.answered(basis, Size::Small, ReturnPath::Relayed, now, now),
            |ledger, basis, now| ledger.report_loss(basis, Loss { at: now, ..lost(9, 0, 6) }),
            |ledger, basis, now| ledger.settle(basis.key, Check::Ordinary, Outcome::NoAnswer, false, now),
        ];
        for sent in sent {
            sent(&mut ledger, basis, now);
            now += MIN_DWELL;
            for secs in [5, 10] {
                ledger.settle(key, Check::Ordinary, Outcome::NotSent, false, now);
                assert_eq!(ledger.next_retry(now), Some(now + secs * S), "发出去过，从头算");
                now += secs * S;
            }
        }
    }

    #[test]
    fn only_idle_records_of_paths_that_are_no_longer_candidates_are_dropped() {
        let now = Instant::now();
        let mut ledger = Ledger::default();
        for id in [3, 4] {
            ledger.settle(relay(id, 7), Check::Paired, Outcome::NoAnswer, false, now);
        }
        ledger.settle(relay(5, 7), Check::Paired, Outcome::NoAnswer, false, now + S);
        ledger.prune(now + KEEP, |key| key == relay(4, 7));
        let tried = [3, 4, 5].map(|id| ledger.last_attempt(relay(id, 7), Check::Paired).is_some());
        assert_eq!(tried, [false, true, true], "还是候选的不能丢，不然轮转会忘记它刚试过");
    }
}
