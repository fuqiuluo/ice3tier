//! 自动选路与延迟优先共用的探测调度器。成对复测每轮每秒最多两对，同时最多六轮。
//! 一对样本或一个普通探测消耗一个令牌。每秒补充 16 个，在途每轮预留一个，剩余额度分批完成普通复核。

use std::time::{Duration, Instant};

use i3t_proto::NodeId;

use crate::budget::Budget;

pub(super) const MAX_ROUNDS: usize = 6;
const BURST: usize = 8;
const RATE: usize = 16;
const PAIRS_PER_SECOND: usize = 2;

// 每个评估窗口至少一份新样本，给排队和应答留出余量。即使六轮复测同时进行，
// 也能按每四秒一包的节奏维持 16 个普通复核。实际发包仍受令牌桶和最小间隔约束。
const SECONDS_PER_PROBE: usize = 4;

#[derive(Clone, Copy)]
pub(super) enum Ordinary {
    Waiting(Instant),
    Serving(Option<Instant>),
}

/// 每次推进时从仍在等待的对端重建。只保留本批有机会获准的最早几个请求，
/// 时间相同用节点编号打破平局。失效的预约至多保留到下一批。
#[derive(Default)]
struct Waiters(Vec<(Instant, NodeId)>);

impl Waiters {
    fn record(&mut self, id: NodeId, since: Option<Instant>, limit: usize) {
        let Some(since) = since else { return };
        let request = (since, id);
        let at = self.0.partition_point(|&other| other < request);
        if at < limit {
            self.0.truncate(limit - 1);
            self.0.insert(at, request);
        }
    }

    /// 新请求排在仍未服务的老请求之后。已经服务的请求不能再占用本批的名额。
    fn ahead(&self, id: NodeId) -> usize {
        self.0.iter().position(|&(_, peer)| peer == id).unwrap_or(self.0.len())
    }

    fn served(&mut self, position: usize) {
        if position < self.0.len() {
            self.0.remove(position);
        }
    }
}

pub(super) struct Scheduler {
    budget: Budget,
    running: usize,
    paired: Waiters,
    serving: usize,
    continuing: Waiters,
    waiting: Waiters,
}

impl Scheduler {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            budget: Budget::new(RATE as f64, BURST as f64, now),
            running: 0,
            paired: Waiters::default(),
            serving: 0,
            continuing: Waiters::default(),
            waiting: Waiters::default(),
        }
    }

    pub(super) fn begin(&mut self) {
        self.running = 0;
        self.paired.0.clear();
        self.serving = 0;
        self.continuing.0.clear();
        self.waiting.0.clear();
    }

    /// 借用选路前已有的对端遍历，令额度分配不依赖 HashMap 的遍历顺序。
    pub(super) fn account(&mut self, id: NodeId, running: bool, paired: Option<Instant>, ordinary: Option<Ordinary>) {
        if running {
            self.running += 1;
        } else {
            self.paired.record(id, paired, MAX_ROUNDS);
            match ordinary {
                Some(Ordinary::Serving(since)) => {
                    self.serving += 1;
                    self.continuing.record(id, since, BURST);
                }
                Some(Ordinary::Waiting(since)) => self.waiting.record(id, Some(since), BURST),
                None => {}
            }
        }
    }

    pub(super) fn can_start(&self, id: NodeId) -> bool {
        self.running + self.paired.ahead(id) < MAX_ROUNDS
    }

    /// 确认有合格的中继后才占用名额。等名额时普通复核仍可独立推进。
    pub(super) fn start(&mut self, id: NodeId) -> bool {
        if !self.can_start(id) {
            return false;
        }
        self.paired.served(self.paired.ahead(id));
        self.continuing.served(self.continuing.ahead(id));
        self.waiting.served(self.waiting.ahead(id));
        self.running += 1;
        true
    }

    pub(super) fn take_pair(&mut self, now: Instant) -> bool {
        self.budget.take(now)
    }

    /// 空位优先分给已排队的新对端。已开始的复核等满一秒就优先续测，避免
    /// 大量短时失败释放空位后，新请求不断挤占已有复核的后续样本。
    fn reserve(&self, id: NodeId, now: Instant, continuing: bool) -> Option<usize> {
        let limit = (RATE - self.running * PAIRS_PER_SECOND) * SECONDS_PER_PROBE;
        let slots = limit.saturating_sub(self.serving);
        let urgent = self.continuing.0.partition_point(|&(since, _)| now.saturating_duration_since(since) >= Duration::from_secs(1));
        if continuing {
            let ahead = self.continuing.ahead(id);
            let admissions = if ahead < urgent { 0 } else { slots.min(self.waiting.0.len()) };
            return Some(self.running + ahead + admissions);
        }
        let ahead = self.waiting.ahead(id);
        (ahead < slots).then_some(self.running + urgent + ahead)
    }

    pub(super) fn can_send_ordinary(&mut self, id: NodeId, now: Instant, continuing: bool) -> bool {
        self.reserve(id, now, continuing).is_some_and(|reserved| self.budget.has_spare(now, reserved))
    }

    pub(super) fn take_ordinary(&mut self, id: NodeId, now: Instant, continuing: bool) -> bool {
        if !self.reserve(id, now, continuing).is_some_and(|reserved| self.budget.take_spare(now, reserved)) {
            return false;
        }
        if continuing {
            self.continuing.served(self.continuing.ahead(id));
        } else {
            self.serving += 1;
            self.waiting.served(self.waiting.ahead(id));
        }
        true
    }
}
