//! 到一个对端的证据账本：每条测过的路一条记录，存在它的身份（[`Key`]）名下。
//!
//! 读取时用现在的身份去找，会话重建、直连重新验证、换网之后自然找不到以前的记录，所以这里没有「清掉某一类证据」的方法。
//! 有期限的内容都写明到什么时候为止。
//!
//! 一次复测的结局只有 [`Outcome`] 这几种，退避和轮转都由 [`Ledger::settle`] 按结局处理。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use i3t_proto::probe::Size;

use crate::estimate::{ProbePair, ReturnPath};
use crate::identity::{Key, LinkId};
use crate::timing::{EVAL_WINDOW, MIN_DWELL};

/// 连续没有回答的路多久之内不再选。只剩它时照样用，同时继续验证。
const HOLD: Duration = Duration::from_secs(20);
/// 一轮成对复测的结果多久之内有效。
const LOSS_TTL: Duration = Duration::from_secs(60);
/// 不属于任何候选此刻身份、这么久又没有动过的记录可以丢掉。
const KEEP: Duration = Duration::from_secs(120);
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
    /// 不用再测了：路的身份变了，或者没有必要了。
    Withdrawn,
}

/// 一轮成对复测的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Loss {
    pub(super) at: Instant,
    /// 和哪一次验证的直连比的。
    pub(super) direct: Key,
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

    /// 直连不再明显丢包。
    pub(super) fn direct_is_clean(&self) -> bool {
        self.direct_lost <= 3
    }
}

#[derive(Debug, Clone, Copy)]
struct Attempt {
    ended: Instant,
    until: Instant,
    /// 连续第几次发不出去。
    unsent: u32,
}

#[derive(Debug, Default)]
struct Record {
    pair: ProbePair,
    loss: Option<Loss>,
    attempts: [Option<Attempt>; 2],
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

    fn entry(&mut self, key: Key, now: Instant) -> &mut Record {
        self.revision += 1;
        let record = self.records.entry(key).or_default();
        record.touched = Some(now);
        record
    }

    /// 一个按时的签名应答。
    pub(super) fn answered(&mut self, key: Key, size: Size, via: ReturnPath, sent: Instant, now: Instant) {
        self.entry(key, now).pair.record(size, via, sent, now);
    }

    /// 探测超时了：之前凑成的一对不再说明现在的情况。
    pub(super) fn unanswered(&mut self, key: Key, now: Instant) {
        self.entry(key, now).pair = ProbePair::default();
    }

    /// 凑成一对的大小包里，较早那个应答是什么时候到的。
    pub(super) fn answered_since(&self, key: Key) -> Option<Instant> {
        self.records.get(&key)?.pair.since()
    }

    /// 大小包都按时回来过、耗时都不超过 `limit_ms` 时，返回较新那个应答的时刻。
    pub(super) fn confirmed(&self, key: Key, now: Instant, limit_ms: f64, direct: Option<LinkId>) -> Option<Instant> {
        self.records.get(&key)?.pair.confirmed(now, limit_ms, direct)
    }

    /// 大小包都测到了，但是不够好。
    pub(super) fn falls_short(&self, key: Key, now: Instant, limit_ms: f64, direct: Option<LinkId>) -> bool {
        self.records.get(&key).and_then(|record| record.pair.comparison(now, limit_ms, direct)) == Some(false)
    }

    pub(super) fn report_loss(&mut self, key: Key, loss: Loss) {
        self.entry(key, loss.at).loss = Some(loss);
    }

    /// `key` 和现在的直连 `direct` 比过的、还有效的结果。
    pub(super) fn loss(&self, key: Key, direct: Key, now: Instant) -> Option<Loss> {
        let loss = self.records.get(&key)?.loss?;
        (loss.direct == direct && now.saturating_duration_since(loss.at) < LOSS_TTL).then_some(loss)
    }

    /// 现在的直连最近一次成对复测的结果，不管是和哪条中继比的。
    pub(super) fn latest_loss(&self, direct: Key, now: Instant) -> Option<Loss> {
        self.records.keys().filter_map(|&key| self.loss(key, direct, now)).max_by_key(|loss| loss.at)
    }

    /// 连续没有回答，一段时间内不选它。以前测得再好也不算数了。
    pub(super) fn suspend(&mut self, key: Key, now: Instant) {
        let record = self.entry(key, now);
        record.suspended = Some(now + HOLD);
        record.pair = ProbePair::default();
        record.loss = None;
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

    /// 复测结束时唯一的出口：按结局决定这条路退避多久、要不要让别的候选先试。
    pub(super) fn settle(&mut self, key: Key, check: Check, outcome: Outcome, overload: bool, now: Instant) {
        let unsent = self.records.get(&key).and_then(|record| record.attempts[check as usize]).map_or(0, |attempt| attempt.unsent);
        let (backoff, unsent) = match outcome {
            Outcome::NotBetter | Outcome::NoAnswer => {
                let backoff = match check {
                    Check::Paired => MIN_DWELL * 2,
                    // 两端收到过载通告的时间不完全一致，首次应答可能仍被旧中继丢弃。
                    Check::Ordinary if overload => EVAL_WINDOW,
                    Check::Ordinary => MIN_DWELL,
                };
                (backoff, 0)
            }
            Outcome::NotSent => ((UNSENT_MIN * 2u32.pow(unsent.min(3))).min(UNSENT_MAX), unsent + 1),
            // 不是这条路的问题，下次照样先轮到它。
            Outcome::Passed | Outcome::Later(_) | Outcome::Withdrawn => return,
        };
        self.entry(key, now).attempts[check as usize] = Some(Attempt { ended: now, until: now + backoff, unsent });
    }

    /// 刚测过、没有通过，先不再测它。
    pub(super) fn cooling(&self, key: Key, now: Instant) -> bool {
        self.records.get(&key).is_some_and(|record| record.attempts.iter().flatten().any(|attempt| now < attempt.until))
    }

    /// 最早什么时候有一条路结束退避。
    pub(super) fn next_retry(&self, now: Instant) -> Option<Instant> {
        self.records.values().flat_map(|record| record.attempts.iter().flatten()).map(|attempt| attempt.until).filter(|&at| now < at).min()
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

    fn relay(id: u32, link: u64) -> Key {
        let path = RelayPath::new(&[NodeId::new(id).unwrap()]).unwrap();
        Key { path: PathId::Relays(path), link: LinkId::Remote(link), uplink: Uplink(0) }
    }

    fn direct(link: u64) -> Key {
        Key { path: PathId::Direct("203.0.113.7:4000".parse().unwrap()), link: LinkId::Direct(link), uplink: Uplink(0) }
    }

    fn lost(direct_lost: u32, relay_lost: u32, affected: usize) -> Loss {
        Loss { at: Instant::now(), direct: direct(1), direct_lost, relay_lost, affected }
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
    }

    #[test]
    fn evidence_is_only_found_under_the_identity_it_was_measured_for() {
        let now = Instant::now();
        let mut ledger = Ledger::default();
        for size in [Size::Large, Size::Small] {
            ledger.answered(relay(3, 7), size, ReturnPath::Relayed, now, now + S / 10);
        }
        ledger.report_loss(relay(3, 7), Loss { at: now, ..lost(9, 0, 6) });
        let at = now + S;
        assert!(ledger.confirmed(relay(3, 7), at, 200., None).is_some());
        assert!(ledger.loss(relay(3, 7), direct(1), at).is_some());
        let moved = Key { uplink: Uplink(1), ..relay(3, 7) };
        for other in [relay(3, 8), relay(4, 7), moved] {
            assert!(ledger.confirmed(other, at, 200., None).is_none(), "{other:?}");
            assert!(ledger.loss(other, direct(1), at).is_none(), "{other:?}");
        }
        assert!(ledger.loss(relay(3, 7), direct(2), at).is_none(), "直连重新验证过，以前的比较不算");
        assert!(ledger.latest_loss(direct(1), at).is_some());
        assert!(ledger.latest_loss(direct(1), now + LOSS_TTL).is_none(), "旧结果不能反复触发选路");
    }

    #[test]
    fn a_suspended_path_loses_its_evidence_and_comes_back_when_it_answers() {
        let now = Instant::now();
        let key = relay(3, 7);
        let mut ledger = Ledger::default();
        ledger.report_loss(key, Loss { at: now, ..lost(9, 0, 6) });
        ledger.suspend(key, now);
        assert!(ledger.suspended(key, now + S) && !ledger.suspended(relay(3, 8), now + S));
        assert_eq!(ledger.loss(key, direct(1), now + S), None, "已停止转发的路不能凭旧结果再次获选");
        assert_eq!(ledger.next_resume(now + S), Some(now + HOLD));
        assert!(!ledger.suspended(key, now + HOLD));
        let before = ledger.holds();
        ledger.resume(key);
        assert!(!ledger.suspended(key, now + S));
        assert_ne!(ledger.holds(), before);
        ledger.resume(key);
        assert_eq!(ledger.holds(), before + 1, "没有变化就不通知");
    }

    /// 每种结局的退避和轮转。左边是结局，右边是退避多久，没有退避的下次照样先轮到它。
    #[test]
    fn every_outcome_decides_how_long_the_path_waits_and_whether_others_go_first() {
        let cases = [
            (Check::Ordinary, Outcome::Passed, false, None),
            (Check::Ordinary, Outcome::NotBetter, false, Some(30)),
            (Check::Ordinary, Outcome::NoAnswer, false, Some(30)),
            (Check::Ordinary, Outcome::NoAnswer, true, Some(5)),
            (Check::Ordinary, Outcome::NotSent, false, Some(5)),
            (Check::Ordinary, Outcome::Withdrawn, false, None),
            (Check::Paired, Outcome::Passed, false, None),
            (Check::Paired, Outcome::NotBetter, false, Some(60)),
            (Check::Paired, Outcome::NoAnswer, true, Some(60)),
            (Check::Paired, Outcome::NotSent, false, Some(5)),
            (Check::Paired, Outcome::Later(5 * S), false, None),
            (Check::Paired, Outcome::Withdrawn, false, None),
        ];
        let now = Instant::now();
        let key = relay(3, 7);
        for (check, outcome, overload, backoff) in cases {
            let mut ledger = Ledger::default();
            ledger.settle(key, check, outcome, overload, now);
            let until = backoff.map(|secs| now + secs * S);
            assert_eq!(ledger.next_retry(now), until, "{check:?} {outcome:?}");
            assert_eq!(ledger.last_attempt(key, check), until.map(|_| now), "{check:?} {outcome:?}");
            assert_eq!(ledger.cooling(key, now), until.is_some());
            assert!(until.is_none_or(|until| !ledger.cooling(key, until)));
            assert!(!ledger.cooling(relay(3, 8), now), "新会话不背旧会话的退避");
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
        ledger.settle(key, Check::Ordinary, Outcome::NoAnswer, false, now);
        now += MIN_DWELL;
        ledger.settle(key, Check::Ordinary, Outcome::NotSent, false, now);
        assert_eq!(ledger.next_retry(now), Some(now + UNSENT_MIN));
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
