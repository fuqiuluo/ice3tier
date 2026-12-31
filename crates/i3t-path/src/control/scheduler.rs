//! 自动选路与延迟优先共用的探测调度器。成对复测每轮每秒最多两对，同时最多六轮。
//! 一对样本或一个普通探测消耗一个令牌。每秒补充 16 个，在途每轮预留一个，其余按普通复核等待时间分配。

use std::time::Instant;

use i3t_proto::NodeId;

use crate::budget::Budget;

pub(super) const MAX_ROUNDS: usize = 6;
const BURST: usize = 8;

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
    ordinary: Waiters,
}

impl Scheduler {
    pub(super) fn new(now: Instant) -> Self {
        Self { budget: Budget::new(16., BURST as f64, now), running: 0, paired: Waiters::default(), ordinary: Waiters::default() }
    }

    pub(super) fn begin(&mut self) {
        self.running = 0;
        self.paired.0.clear();
        self.ordinary.0.clear();
    }

    /// 借用选路前已有的对端遍历，令额度分配不依赖 HashMap 的遍历顺序。
    pub(super) fn account(&mut self, id: NodeId, running: bool, paired: Option<Instant>, ordinary: Option<Instant>) {
        if running {
            self.running += 1;
        } else {
            self.paired.record(id, paired, MAX_ROUNDS);
            self.ordinary.record(id, ordinary, BURST);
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
        self.ordinary.served(self.ordinary.ahead(id));
        self.running += 1;
        true
    }

    pub(super) fn take_pair(&mut self, now: Instant) -> bool {
        self.budget.take(now)
    }

    pub(super) fn can_send_ordinary(&mut self, id: NodeId, now: Instant) -> bool {
        self.budget.has_spare(now, self.running + self.ordinary.ahead(id))
    }

    pub(super) fn take_ordinary(&mut self, id: NodeId, now: Instant) -> bool {
        let ahead = self.ordinary.ahead(id);
        if !self.budget.take_spare(now, self.running + ahead) {
            return false;
        }
        self.ordinary.served(ahead);
        true
    }
}
