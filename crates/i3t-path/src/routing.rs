//! 候选路径和选路。
//!
//! 这里没有 I/O，也不碰会话：外面把此刻的测量值整理成一张图交进来（本节点到各个 relay、骨干矩阵、
//! 目的节点挂靠的 relay、直连），这里列出全部候选路径、算出代价，再按选路模式挑一条。
//!
//! 延迟优先模式的规则：
//!
//! 1. 局域网直连存在就用它，不参与比较。
//! 2. 现在没有路，或者现在的路不在候选里了（断了、relay 要下线）：立刻换到代价最低的候选，不等迟滞。
//! 3. 否则每个评估窗口比一次：有候选比现在的路便宜至少 `max(5ms, 10%)`，并且连续 3 个窗口都是这样，才换过去。
//!    从一条路换到另一条路之后（不管是因为代价还是因为原来的路断了）至少停留 30 秒，才会再因为代价换路；
//!    头一次有路不算换路，所以连接刚建立时不用白等。
//! 4. 挑"最低的"时，代价相差在 5% 以内的候选之间随机取两个，用路径上 relay 负载低的那个。
//!    这样大家不会同时挤到同一个"最优"的 relay 上，又比纯随机更偏向空闲的。
//!
//! 以下两条规则基于真实链路问题补充：当仅支持 TCP 的节点到两个 relay 的链路均不稳定时，
//! 劣化阶段会话每隔十余秒断开一次，但每次重连初期的几个延迟样本偏低。若仅按上述规则，流量会每半分钟切向刚重连的链路，
//! 数秒后再次断开并切回，导致反复震荡。
//!
//! 5. 因为代价换路时，不换到入口 relay 的会话刚断过又连上的路上：要等它重新连上之后保持满一段时间
//!    （[`SETTLE`](crate::timing::SETTLE)）。从没断过的会话不用等。原来的路断了要立刻换的时候不管这一条：有路总比没有强。
//! 6. 换路之后没停留多久（不到停留期的两倍）又换，说明这两条路比不出高下：停留期加倍，最长 8 分钟。
//!    在一条路上留满了停留期的两倍，下一次换路之后停留期回到 30 秒。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use i3t_model::control::Route;
use i3t_proto::NodeId;
use i3t_proto::backbone::LinkQuality;
use i3t_proto::datagram::RelayPath;

use crate::cost::{self, Segment};
use crate::identity::Key;
use crate::matrix::Matrix;
#[cfg(test)]
use crate::timing::Wait;
use crate::timing::{EVIDENCE_TTL, MAX_DWELL, MIN_DWELL, RECHECK_LIMIT, SWITCH_WINDOWS};

/// 新的路至少要便宜这么多毫秒……
const SWITCH_MARGIN_MS: f64 = 5.0;
/// ……并且至少是现在这条路的代价的这个比例，取两者里大的。
const SWITCH_MARGIN_RATIO: f64 = 0.10;
/// 代价和最低的相差在这个比例以内的候选算"差不多"，在它们之间按负载二选一。
const NEAR_EQUAL_RATIO: f64 = 0.05;

/// 一条路径是哪一条。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PathId {
    /// 直连对端的这个地址。
    Direct(SocketAddr),
    /// 按顺序经过这些 relay。
    Relays(RelayPath),
}

impl PathId {
    /// 上报和管理接口里的写法。
    pub(crate) fn to_route(self) -> Route {
        match self {
            Self::Direct(addr) => Route::Direct { addr },
            Self::Relays(relays) => Route::Relay { relays: relays.as_slice().to_vec() },
        }
    }
}

/// 路径上的一段：从谁到谁，测出来是多少。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Leg {
    pub(crate) from: NodeId,
    pub(crate) to: NodeId,
    pub(crate) segment: Segment,
}

/// 候选路径的端到端证据。两项各说明一件事，互不替代；都没有时，逐段的估价只用于排序，仍可以用来首次建路或者断路兜底。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PathQuality {
    /// 已验证的直连，或者大小包都沿这条中继路径按时往返过。
    pub(crate) measured: Option<Measured>,
    /// 成对复测证明去程比直连可靠。不能拿来冒充一次新的 RTT 测量。
    pub(crate) reliable: Option<Reliable>,
    /// 成对复测证明直连比它可靠得多。再快也不为了提速换过去。
    pub(crate) lossier: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Measured {
    pub(crate) at: Instant,
    /// 实测的往返不比直连慢。
    pub(crate) no_slower: bool,
}

/// 直连和中继各丢了多少个样本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reliable {
    pub(crate) direct_lost: u32,
    pub(crate) relay_lost: u32,
}

impl PathQuality {
    #[cfg(test)]
    pub(crate) fn measured(at: Instant, no_slower: bool) -> Self {
        Self { measured: Some(Measured { at, no_slower }), ..Self::default() }
    }

    #[cfg(test)]
    pub(crate) fn reliable(direct_lost: u32, relay_lost: u32) -> Self {
        Self { reliable: Some(Reliable { direct_lost, relay_lost }), ..Self::default() }
    }

    pub(crate) fn measured_at(self) -> Option<Instant> {
        self.measured.map(|measured| measured.at)
    }
}

/// 一条候选路径和它的代价。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) quality: PathQuality,
    pub(crate) path: PathId,
    pub(crate) legs: Vec<Leg>,
    pub(crate) cost_ms: f64,
    /// 路径上负载最高的那个 relay 的带宽占用百分比；直连是 0。
    pub(crate) load_percent: u8,
    /// 是局域网直连。
    pub(crate) lan: bool,
    /// 可以因为代价换到这条路上：到它的入口 relay 的会话不是刚断过又连上的（见模块文档第 5 条）。直连总是 `true`。
    pub(crate) settled: bool,
}

/// 本节点现在能把包交给它的一个 relay：到它的会话是通的。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Entry {
    pub(crate) relay: NodeId,
    /// 到它的链路质量。
    pub(crate) segment: Segment,
    /// 到它的会话信得过：没有断过，或者断了重连之后已经保持了 [`SETTLE`](crate::timing::SETTLE) 那么久。
    pub(crate) settled: bool,
}

/// 到一个对端的直连，已经验证过、现在能用的。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DirectLink {
    pub(crate) addr: SocketAddr,
    pub(crate) segment: Segment,
    pub(crate) lan: bool,
}

/// 本节点视角下的当前网络拓扑图，仅包含已确认可达的边。
pub(crate) struct Graph<'a> {
    pub(crate) me: NodeId,
    /// 一条路径最多经过几个 relay。
    pub(crate) max_hops: usize,
    /// 本节点现在能把包交给它的 relay。
    pub(crate) entries: &'a [Entry],
    pub(crate) matrix: &'a Matrix,
    pub(crate) now: Instant,
    /// 需避开的 relay（即将下线或过载）。
    pub(crate) avoid: &'a dyn Fn(NodeId) -> bool,
    /// 近期被报告不可达的骨干链路（前驱至后继节点）。
    pub(crate) broken: &'a dyn Fn(NodeId, NodeId) -> bool,
}

/// 目标对端信息。
pub(crate) struct Destination<'a> {
    pub(crate) id: NodeId,
    /// 可将数据包送达对端的出口 relay 及对端至该 relay 的链路质量；若对端自身为 relay 则亦包含在内且质量为 `None`（无末跳链路）。
    pub(crate) exits: &'a [(NodeId, Option<Segment>)],
    pub(crate) direct: Option<DirectLink>,
}

/// 枚举到 `dest` 的全部可达候选路径：直连（若可用），以及经 1 至 `max_hops` 个 relay 的每条可达路径。
///
/// 由于 relay 数量通常为个位数且最大跳数不超过 4，直接穷举即可；同时代价公式中的丢包项并非各段线性相加，无法直接使用常规最短路算法。
pub(crate) fn candidates(graph: &Graph<'_>, dest: &Destination<'_>) -> Vec<Candidate> {
    let mut found = Vec::new();
    if let Some(direct) = dest.direct {
        found.push(Candidate {
            quality: PathQuality::default(),
            path: PathId::Direct(direct.addr),
            legs: vec![Leg { from: graph.me, to: dest.id, segment: direct.segment }],
            cost_ms: cost::path_cost(&[direct.segment], 0, 0.0),
            load_percent: 0,
            lan: direct.lan,
            settled: true,
        });
    }
    for entry in graph.entries {
        if (graph.avoid)(entry.relay) {
            continue;
        }
        let first = Leg { from: graph.me, to: entry.relay, segment: entry.segment };
        let mut walk = Walk { relays: vec![entry.relay], legs: vec![first], settled: entry.settled };
        walk.extend(graph, dest, &mut found);
    }
    found
}

/// 穷举时走到一半的路径。
struct Walk {
    relays: Vec<NodeId>,
    legs: Vec<Leg>,
    /// 入口 relay 的会话是不是已经稳定了。
    settled: bool,
}

impl Walk {
    fn extend(&mut self, graph: &Graph<'_>, dest: &Destination<'_>, found: &mut Vec<Candidate>) {
        let Some(&last) = self.relays.last() else { return };
        if let Some((_, exit)) = dest.exits.iter().find(|(relay, _)| *relay == last)
            && let Ok(path) = RelayPath::new(&self.relays)
        {
            let mut legs = self.legs.clone();
            legs.extend(exit.map(|segment| Leg { from: last, to: dest.id, segment }));
            let segments: Vec<Segment> = legs.iter().map(|leg| leg.segment).collect();
            let loads = self.relays.iter().map(|relay| graph.matrix.load_percent(*relay, graph.now));
            let load_ms: f64 = loads.clone().map(cost::load_penalty_ms).sum();
            found.push(Candidate {
                quality: PathQuality::default(),
                path: PathId::Relays(path),
                cost_ms: cost::path_cost(&segments, self.relays.len(), load_ms),
                legs,
                load_percent: loads.max().unwrap_or(0),
                lan: false,
                settled: self.settled,
            });
        }
        // 到了对端自己（它是 relay）就不再往前；本节点自己的 relay 只用来把包交给挂在它上面的对端，不从它再绕骨干。
        if self.relays.len() >= graph.max_hops || last == dest.id || last == graph.me {
            return;
        }
        let onward: Vec<(NodeId, LinkQuality)> = graph.matrix.links_from(last, graph.now).collect();
        for (next, quality) in onward {
            if next == graph.me || self.relays.contains(&next) || (graph.avoid)(next) || (graph.broken)(last, next) {
                continue;
            }
            self.relays.push(next);
            self.legs.push(Leg { from: last, to: next, segment: segment_of(quality) });
            self.extend(graph, dest, found);
            self.relays.pop();
            self.legs.pop();
        }
    }
}

fn segment_of(quality: LinkQuality) -> Segment {
    Segment { rtt_ms: f64::from(quality.rtt_ms), jitter_ms: f64::from(quality.jitter_ms), loss: quality.loss() }
}

/// 默认模式的选择：直连可用就走直连，不和 relay 比较；否则只经一个 relay，
/// 按 `relays` 给的顺序取第一个现在能用的。
pub(crate) fn direct_first(
    direct: Option<SocketAddr>,
    relays: impl IntoIterator<Item = NodeId>,
    usable: impl Fn(NodeId) -> bool,
) -> Option<PathId> {
    direct.map(PathId::Direct).or_else(|| {
        let relay = relays.into_iter().find(|relay| usable(*relay))?;
        RelayPath::new(&[relay]).ok().map(PathId::Relays)
    })
}

/// 默认模式在直连与单跳 relay 均不可达时选用的多级 relay 路径：从 `candidates`（当前可达、按代价升序排列的候选集）中
/// 筛选经两个及以上 relay 的路径并取最优者；若当前多级路径（`current`）未被其他路径超出阈值（`max(5ms, 10%)`，见 [`lowest_cost_path`]），
/// 则维持不变。跳数上限已在候选枚举阶段约束；无符合条件候选时返回 `None`。
pub(crate) fn fallback_chain(candidates: &[&Candidate], current: Option<PathId>) -> Option<PathId> {
    let chains: Vec<&Candidate> = candidates
        .iter()
        .copied()
        .filter(|candidate| matches!(candidate.path, PathId::Relays(path) if path.as_slice().len() > 1))
        .collect();
    lowest_cost_path(&chains, current)
}

/// 延迟优先模式基于当前路径 `current` 在可达候选集 `candidates`（按代价升序）中的即时选择：
/// 局域网直连无条件优先；若最低代价候选优于当前路径且超出切换阈值（[`beats_by_margin`]）则选中之，否则保持当前路径；无候选时返回 `None`。
/// 仅比较代价差距：连续评估窗口数与切换停留期属于时间维度条件，单次快照中无法体现。
pub(crate) fn lowest_cost_path(candidates: &[&Candidate], current: Option<PathId>) -> Option<PathId> {
    if let Some(lan) = candidates.iter().find(|candidate| candidate.lan) {
        return Some(lan.path);
    }
    let cheapest = candidates.first()?;
    match current.and_then(|path| candidates.iter().find(|candidate| candidate.path == path)) {
        Some(current) if current.path != cheapest.path && !beats_by_margin(current.cost_ms, cheapest.cost_ms) => Some(current.path),
        Some(_) | None => Some(cheapest.path),
    }
}

/// 代价是 `challenger_ms` 的路比代价是 `current_ms` 的现在的路便宜得够不够换过去：至少 `max(5ms, 10%)`（模块文档第 3 条）。
/// 选路器和主动测试的路由决定（"延迟优先会怎么做"）用的都是它。
pub(crate) fn beats_by_margin(current_ms: f64, challenger_ms: f64) -> bool {
    current_ms - challenger_ms >= (current_ms * SWITCH_MARGIN_RATIO).max(SWITCH_MARGIN_MS)
}

/// 换路的原因。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Why {
    /// 首次建路或故障后的默认顺序。
    Default,
    AutoFaster {
        from_ms: f64,
        to_ms: f64,
    },
    AutoReliable {
        direct_lost: u32,
        relay_lost: u32,
    },
    AutoReturn,
    AutoOverload,
    /// 局域网直连无条件优先。
    Lan,
    /// 之前没有路，现在有了。
    First,
    /// 原来的路不能用了，立刻换到次优的。
    Failover,
    /// 新的路连续几个评估窗口都明显更便宜。两个数是原来的路和新的路此刻的代价。
    Cheaper {
        from_ms: f64,
        to_ms: f64,
    },
    /// 一条能用的路都没有了。
    NoPath,
}

/// 不依赖定时器的选择建议。诊断只读该结果，不能消费样本或推进计数器。
#[derive(Debug, Clone, Copy)]
pub(crate) enum Proposal {
    Keep,
    Now(Option<PathId>, Why),
    Compare(PathId, Why),
}

impl Proposal {
    pub(crate) fn path(self, current: Option<PathId>) -> Option<PathId> {
        match self {
            Self::Keep => current,
            Self::Now(path, _) => path,
            Self::Compare(path, _) => Some(path),
        }
    }
}

impl Candidate {
    pub(crate) fn rtt_ms(&self) -> f64 {
        self.legs.iter().map(|leg| leg.segment.rtt_ms).sum()
    }

    /// 安排探测和最终决策要用相同的准入条件，避免永远只测一条根本不能迁入的路。
    pub(crate) fn reliable_alternative_to(&self, direct: &Self) -> bool {
        let jitter = |c: &Self| c.legs.iter().map(|leg| leg.segment.jitter_ms).sum::<f64>();
        self.settled && self.rtt_ms() - direct.rtt_ms() <= 20.0_f64.max(direct.rtt_ms() * 0.5) && jitter(self) <= 5.0 + jitter(direct)
    }

    pub(crate) fn cheaper_than(&self, current: &Self) -> bool {
        self.settled && self.path != current.path && beats_by_margin(current.cost_ms, self.cost_ms)
    }

    pub(crate) fn faster_than(&self, direct: &Self) -> bool {
        let rtt = direct.rtt_ms();
        self.cheaper_than(direct) && rtt - self.rtt_ms() >= 20.0_f64.max(rtt * 0.20)
    }
}

/// 自动模式的额外输入。路径身份和会话有效性已由控制任务核对。
pub(crate) struct Automatic<'a> {
    /// 直接采用这个默认选择，不和现在的路比较：现在的路不能走了，或者还在建路。
    pub(crate) immediate: Option<Option<PathId>>,
    /// 直连此刻好到可以回去。
    pub(crate) healthy: bool,
    pub(crate) overloaded: &'a dyn Fn(PathId) -> bool,
}

/// 现在没有走直连的话，是怎么离开的。它决定直连怎么才能回去，只在换路的那一刻改变。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Detour {
    /// 走着直连，或者从建路以来还没有走过直连、也没有按质量选过路。直连一通就用。
    #[default]
    Startup,
    /// 直连断过，或者中继明显更好。直连要持续够好一段时间才回去。
    Departed,
    /// 直连丢包。还要有成对复测证明不丢了。`checked`：最近一次成对复测的时刻，还没有测过就是离开的时刻；
    /// 再也测不了、太久没有测成的，按 [`Departed`](Self::Departed) 处理（见 [`Selector::review`]）。
    Lossy { checked: Instant },
}

impl Detour {
    fn after(self, from: Option<PathId>, to: Option<PathId>, why: Why, now: Instant) -> Self {
        if !matches!(to, Some(PathId::Relays(_))) {
            return Self::Startup;
        }
        match (self, why) {
            (_, Why::AutoReliable { .. }) => Self::Lossy { checked: now },
            (Self::Startup, Why::AutoFaster { .. } | Why::Cheaper { .. }) => Self::Departed,
            _ if matches!(from, Some(PathId::Direct(_))) => Self::Departed,
            (detour, _) => detour,
        }
    }
}

/// 比较的一方：哪条路的哪一次连接，最近一份证据是什么时候的。
pub(crate) type Side = (Key, Option<Instant>);

/// 对同一条更好的路的连续观察。
///
/// 两边的身份都不变才算同一次观察。一个窗口里没有等到新的证据只是没有进展，不推翻已经看到的；
/// 相邻两份证据隔得太久，中间就不能算是连续看着的，从头开始。
#[derive(Debug)]
struct Trial {
    sides: [Key; 2],
    /// 从这时候起两边都有证据。
    since: Instant,
    seen: [Instant; 2],
    wins: u8,
}

impl Trial {
    /// 看到的证据覆盖了多久。
    fn span(&self) -> Duration {
        self.seen[0].min(self.seen[1]).saturating_duration_since(self.since)
    }
}

/// 一个对端共用一份换路状态，规则改变时只保留仍可用的当前路径。
#[derive(Debug, Default)]
pub(crate) struct Selector {
    current: Option<PathId>,
    detour: Detour,
    switched: Option<Instant>,
    dwell: Duration,
    trial: Option<Trial>,
}

impl Selector {
    pub(crate) const fn current(&self) -> Option<PathId> {
        self.current
    }

    pub(crate) const fn detour(&self) -> Detour {
        self.detour
    }

    #[cfg(test)]
    pub(crate) fn waits(&self, now: Instant) -> Vec<Wait> {
        // 连续观察只有凑够了才起作用，中断太久、路或者身份变了就从头来，不会挡住别的。
        let Self { current: _, detour, switched, dwell, trial: _ } = self;
        let mut waits: Vec<Wait> = Wait::limit("换路之后的停留", switched.map(|at| at + *dwell), MAX_DWELL, now).into_iter().collect();
        match detour {
            // 直连一通就用；持续够好一段时间就回去。都不等别的。
            Detour::Startup | Detour::Departed => {}
            Detour::Lossy { checked } => waits.push(Wait::from("成对复测证明直连恢复", *checked, RECHECK_LIMIT)),
        }
        waits
    }

    /// 选路规则变了。`direct`：直连此刻可用。放着可用的直连没走，说明是按质量选的，不能当作还在建路。
    pub(crate) fn reset(&mut self, current: Option<PathId>, direct: bool) {
        let detour = if direct && matches!(current, Some(PathId::Relays(_))) { Detour::Departed } else { Detour::Startup };
        *self = Self { current, detour, ..Self::default() };
    }

    /// 推进换路状态自己的期限，在每一轮决定之前调用。
    ///
    /// 因为丢包离开直连之后，要成对复测证明恢复了才回去。这个条件得一直有机会满足：`pairing` 是假的（对端不再支持、
    /// 换了模式、不许用直连或者中继）就永远等不到；`checked`（现在的直连最近一次测成的时刻）太久没有更新，说明一直测不成。
    /// 这两种情况下退回一般的条件：包列的丢包率正常，并且持续够好一段时间。
    pub(crate) fn review(&mut self, now: Instant, pairing: bool, latest: Option<Instant>) {
        let Detour::Lossy { checked } = &mut self.detour else { return };
        *checked = latest.map_or(*checked, |at| at.max(*checked));
        if !pairing || now.saturating_duration_since(*checked) >= RECHECK_LIMIT {
            self.detour = Detour::Departed;
        }
    }

    /// 自动模式的决定，从上到下第一条适用的算数：
    ///
    /// 1. 现在的路不能走了，或者还在建路：用默认顺序选的。
    /// 2. 局域网直连通着就用它，不和中继比较，也不因为丢包离开。
    /// 3. 在用的中继过载：马上换到健康的直连，没有的话换到验证过的别的中继。
    /// 4. 走着直连：中继证实更可靠，或者明显更快，才离开。
    /// 5. 走着中继：直连健康、中继又没有明显优势，就回直连；不然看有没有更便宜的中继。
    pub(crate) fn automatic(&self, candidates: &[Candidate], auto: &Automatic<'_>, pick: &mut dyn FnMut(usize) -> usize) -> Proposal {
        if let Some(route) = auto.immediate {
            return Proposal::Now(route, Why::Default);
        }
        let Some(current) = self.current else { return Proposal::Keep };
        let direct = candidates.iter().find(|c| matches!(c.path, PathId::Direct(_)));
        if let Some(lan) = direct.filter(|c| c.lan && (c.path == current || auto.healthy)) {
            return if lan.path == current { Proposal::Keep } else { Proposal::Now(Some(lan.path), Why::Lan) };
        }
        let relays: Vec<_> =
            candidates.iter().filter(|c| c.settled && matches!(c.path, PathId::Relays(_)) && !(auto.overloaded)(c.path)).collect();
        if (auto.overloaded)(current) {
            let replacement =
                direct.filter(|_| auto.healthy).or_else(|| relays.iter().copied().find(|c| c.quality.measured_at().is_some()));
            return replacement.map_or(Proposal::Keep, |c| Proposal::Now(Some(c.path), Why::AutoOverload));
        }
        let Some(old) = candidates.iter().find(|c| c.path == current) else { return Proposal::Keep };
        if matches!(current, PathId::Direct(_)) {
            for relay in relays.iter().filter(|c| c.reliable_alternative_to(old)) {
                if let Some(Reliable { direct_lost, relay_lost }) = relay.quality.reliable {
                    return Proposal::Compare(relay.path, Why::AutoReliable { direct_lost, relay_lost });
                }
            }
            let faster =
                |c: &&&Candidate| c.quality.measured.is_some_and(|measured| measured.no_slower) && !c.quality.lossier && c.faster_than(old);
            let faster = relays.iter().find(faster);
            return faster.map_or(Proposal::Keep, |relay| {
                Proposal::Compare(relay.path, Why::AutoFaster { from_ms: old.rtt_ms(), to_ms: relay.rtt_ms() })
            });
        }
        if let Some(d) = direct.filter(|_| auto.healthy)
            && (d.rtt_ms() - old.rtt_ms() <= 10.0_f64.max(d.rtt_ms() * 0.1) || old.cost_ms >= d.cost_ms)
        {
            return Proposal::Compare(d.path, Why::AutoReturn);
        }
        self.cheaper(old, &relays, pick)
    }

    fn cheaper(&self, current: &Candidate, candidates: &[&Candidate], pick: &mut dyn FnMut(usize) -> usize) -> Proposal {
        let cheaper: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|candidate| candidate.quality.measured_at().is_some() && candidate.cheaper_than(current))
            .collect();
        let near = near_best(&cheaper);
        let observed = self.trial.as_ref().and_then(|trial| near.iter().copied().find(|c| c.path == trial.sides[1].path));
        let Some(best) = observed.or_else(|| two_choice(&near, pick)) else { return Proposal::Keep };
        Proposal::Compare(best.path, Why::Cheaper { from_ms: current.cost_ms, to_ms: best.cost_ms })
    }

    pub(crate) fn latency(&self, candidates: &[Candidate], pick: &mut dyn FnMut(usize) -> usize) -> Proposal {
        if let Some(lan) = candidates.iter().find(|candidate| candidate.lan) {
            return Proposal::Now(Some(lan.path), Why::Lan);
        }
        let all: Vec<_> = candidates.iter().collect();
        if let Some(current) = candidates.iter().find(|c| Some(c.path) == self.current) {
            return self.cheaper(current, &all, pick);
        }
        let chosen = two_choice(&near_best(&all), pick).map(|c| c.path);
        let why = match (self.current, chosen) {
            (_, None) => Why::NoPath,
            (Some(_), Some(_)) => Why::Failover,
            (None, Some(_)) => Why::First,
        };
        Proposal::Now(chosen, why)
    }

    /// 提交一个从 `candidates` 里得出的建议，返回换路了没有、为什么。`sides` 是比较的两边：现在的路和建议的路。
    ///
    /// 窗口之间只处理必须马上换的。比较在每个窗口最多推进一步，要两边都有新的证据，不能把同一份测量连着读几次。
    pub(crate) fn apply(
        &mut self,
        now: Instant,
        candidates: &[Candidate],
        proposal: Proposal,
        window: bool,
        sides: Option<[Side; 2]>,
    ) -> Option<Why> {
        // 对手中途不再是候选（例如对端重启、它的挂靠还没有报上来），回来时身份可能没有变，但以前的观察不能接着算。
        self.trial.take_if(|trial| !candidates.iter().any(|c| c.path == trial.sides[1].path));
        let (path, why) = match proposal {
            Proposal::Now(target, why) => return self.switch_to(target, why, now),
            _ if !window => return None,
            Proposal::Keep => {
                self.trial = None;
                return None;
            }
            Proposal::Compare(path, why) => (path, why),
        };
        let proven = match why {
            // 收包掩码已覆盖六组独立样本，不必再等三个窗口。
            Why::AutoReliable { .. } => true,
            Why::AutoReturn => self.observe(sides?, now)?.span() >= MIN_DWELL,
            _ => self.observe(sides?, now)?.wins >= SWITCH_WINDOWS,
        };
        let dwelled = self.switched.is_none_or(|at| now.saturating_duration_since(at) >= self.dwell);
        if proven && dwelled { self.switch_to(Some(path), why, now) } else { None }
    }

    /// 两边都有新的证据时把观察推进一步。没有进展时返回 `None`，已经看到的留着。
    fn observe(&mut self, sides: [Side; 2], now: Instant) -> Option<&Trial> {
        let [(old, a), (new, b)] = sides;
        self.trial.take_if(|trial| trial.sides != [old, new]);
        let seen = [a?, b?];
        if seen.iter().any(|at| now.saturating_duration_since(*at) > EVIDENCE_TTL) {
            return None;
        }
        let gap = |trial: &Trial| (0..2).map(|i| seen[i].saturating_duration_since(trial.seen[i])).max().unwrap_or_default();
        self.trial.take_if(|trial| gap(trial) > EVIDENCE_TTL);
        match &mut self.trial {
            Some(trial) if (0..2).any(|i| seen[i] <= trial.seen[i]) => return None,
            Some(trial) => {
                trial.seen = seen;
                trial.wins = trial.wins.saturating_add(1);
            }
            None => self.trial = Some(Trial { sides: [old, new], since: seen[0].max(seen[1]), seen, wins: 1 }),
        }
        self.trial.as_ref()
    }

    fn switch_to(&mut self, path: Option<PathId>, why: Why, now: Instant) -> Option<Why> {
        self.trial = None;
        if self.current == path {
            return None;
        }
        if self.current.is_some() && path.is_some() {
            let again_soon = self.switched.is_some_and(|at| now.saturating_duration_since(at) < self.dwell * 2);
            self.dwell = if again_soon { (self.dwell * 2).min(MAX_DWELL) } else { MIN_DWELL };
            self.switched = Some(now);
        }
        self.detour = self.detour.after(self.current, path, why, now);
        self.current = path;
        Some(why)
    }
}

/// `candidates` 里代价和最低的相差在 5% 以内的那些。
fn near_best<'a>(candidates: &[&'a Candidate]) -> Vec<&'a Candidate> {
    let Some(best) = candidates.iter().map(|candidate| candidate.cost_ms).min_by(f64::total_cmp) else { return Vec::new() };
    candidates.iter().copied().filter(|candidate| candidate.cost_ms <= best * (1.0 + NEAR_EQUAL_RATIO)).collect()
}

/// 在差不多的候选之间随机取两个，用负载低的；负载一样就用先取到的那个（也就是随机的）。
fn two_choice<'a>(near: &[&'a Candidate], pick: &mut dyn FnMut(usize) -> usize) -> Option<&'a Candidate> {
    match *near {
        [] => None,
        [only] => Some(only),
        _ => {
            let first = pick(near.len()) % near.len();
            // 第二个从剩下的里面取，保证和第一个不是同一个。
            let second = (first + 1 + pick(near.len() - 1) % (near.len() - 1)) % near.len();
            let (first, second) = (near[first], near[second]);
            Some(if second.load_percent < first.load_percent { second } else { first })
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use i3t_proto::backbone::{Link, RelayState, Row};

    use super::*;
    use crate::identity::{LinkId, Uplink};
    use crate::timing::EVAL_WINDOW;

    const A: u32 = 1;
    const B: u32 = 8;
    const C: u32 = 9;
    const D: u32 = 2;

    fn node(raw: u32) -> NodeId {
        NodeId::new(raw).unwrap()
    }

    fn addr() -> SocketAddr {
        "203.0.113.7:20330".parse().unwrap()
    }

    fn segment(rtt_ms: f64, loss_percent: f64) -> Segment {
        Segment { rtt_ms, jitter_ms: 0.0, loss: loss_percent / 100.0 }
    }

    fn relays(ids: &[u32]) -> PathId {
        PathId::Relays(RelayPath::new(&ids.iter().map(|&id| node(id)).collect::<Vec<_>>()).unwrap())
    }

    /// 一行矩阵：`origin` 到 `links` 里各个 relay 的延迟（毫秒）和丢包（单位 0.5%）。
    fn row(matrix: &mut Matrix, origin: u32, load_percent: u8, links: &[(u32, u16, u8)], now: Instant) {
        let links = links
            .iter()
            .map(|&(relay, rtt_ms, loss_half_percent)| Link {
                relay: node(relay),
                quality: Some(LinkQuality { rtt_ms, jitter_ms: 0, loss_half_percent }),
            })
            .collect();
        let row = Row { origin: node(origin), seq: 1, state: RelayState::Serving, load_percent, links };
        let frame = Bytes::from(row.to_bytes(&[0; 64]));
        matrix.insert(row, frame, now);
    }

    /// 和 `crate::cost` 测试里同一个算例。骨干 B—C 的丢包是 0.1%，矩阵的刻度是 0.5%，所以这里写成 0：代价差不到 0.3ms，四舍五入之后一样。
    struct Example {
        matrix: Matrix,
        now: Instant,
        entries: Vec<Entry>,
        exits: Vec<(NodeId, Option<Segment>)>,
    }

    fn entry(relay: u32, segment: Segment) -> Entry {
        Entry { relay: node(relay), segment, settled: true }
    }

    impl Example {
        fn new() -> Self {
            let now = Instant::now();
            let mut matrix = Matrix::default();
            row(&mut matrix, B, 0, &[(C, 140, 0)], now);
            row(&mut matrix, C, 0, &[(B, 140, 0)], now);
            Self {
                matrix,
                now,
                entries: vec![entry(B, segment(35.0, 0.2)), entry(C, segment(200.0, 3.0))],
                exits: vec![(node(C), Some(segment(8.0, 0.0))), (node(B), Some(segment(170.0, 0.5)))],
            }
        }

        fn candidates(&self, max_hops: usize, direct: bool) -> Vec<Candidate> {
            let graph = Graph {
                me: node(A),
                max_hops,
                entries: &self.entries,
                matrix: &self.matrix,
                now: self.now,
                avoid: &|_| false,
                broken: &|_, _| false,
            };
            let direct = direct.then(|| DirectLink { addr: addr(), segment: segment(190.0, 4.0), lan: false });
            candidates(&graph, &Destination { id: node(D), exits: &self.exits, direct })
        }
    }

    fn cost_of(candidates: &[Candidate], path: PathId) -> f64 {
        candidates.iter().find(|candidate| candidate.path == path).unwrap_or_else(|| panic!("候选里应该有 {path:?}")).cost_ms.round()
    }

    /// 不随机：总是取第一个。
    fn first(_: usize) -> usize {
        0
    }

    #[test]
    fn the_worked_example_lists_the_four_candidates_with_the_costs_in_the_design() {
        let example = Example::new();
        let found = example.candidates(2, true);
        assert_eq!(cost_of(&found, PathId::Direct(addr())), 201.0);
        assert_eq!(cost_of(&found, relays(&[C])), 218.0);
        assert_eq!(cost_of(&found, relays(&[B])), 208.0);
        assert_eq!(cost_of(&found, relays(&[B, C])), 186.0);
        // 还有一条绕远的 A→C→B→D，它也是走得通的候选，只是代价高得多。
        assert_eq!(found.len(), 5);
        assert!(cost_of(&found, relays(&[C, B])) > 500.0);

        let two_hop = found.iter().find(|candidate| candidate.path == relays(&[B, C])).unwrap();
        let hops: Vec<(NodeId, NodeId)> = two_hop.legs.iter().map(|leg| (leg.from, leg.to)).collect();
        assert_eq!(hops, [(node(A), node(B)), (node(B), node(C)), (node(C), node(D))], "每一段从谁到谁都记着，给界面用");
    }

    #[test]
    fn each_mode_picks_the_path_the_design_says() {
        let example = Example::new();
        let now = example.now;

        // 延迟优先，最大级数 2：走 A→B→C→D。
        let mut selector = Selector::default();
        assert_eq!(selector.choose(now, &example.candidates(2, true), true, &mut first), Some(Why::First));
        assert_eq!(selector.current(), Some(relays(&[B, C])));

        // 延迟优先，最大级数 1：不考虑两级路径，剩下的候选里直连最低。
        let mut selector = Selector::default();
        let one_hop = example.candidates(1, true);
        assert_eq!(one_hop.len(), 3);
        selector.choose(now, &one_hop, true, &mut first);
        assert_eq!(selector.current(), Some(PathId::Direct(addr())));

        // 默认模式：直连可用就走直连，不比较。
        let attached = [node(C), node(B)];
        assert_eq!(direct_first(Some(addr()), attached, |_| true), Some(PathId::Direct(addr())));
        // 直连建不起来时只用一个 relay：离 D 最近的 C，约 208ms（200 + 8，默认模式不算代价）。
        assert_eq!(direct_first(None, attached, |_| true), Some(relays(&[C])));
        // 首选不可用时用 D 的下一个。
        assert_eq!(direct_first(None, attached, |relay| relay != node(C)), Some(relays(&[B])));
        assert_eq!(direct_first(None, attached, |_| false), None);
    }

    #[test]
    fn only_edges_that_really_connect_are_walked() {
        let mut example = Example::new();
        // B 的行里没有 C 了（连不上）：只有 C 一头说连得上不算，两个方向的两级路径都不存在。
        example.matrix = Matrix::default();
        row(&mut example.matrix, B, 0, &[], example.now);
        row(&mut example.matrix, C, 0, &[(B, 140, 0)], example.now);
        let found = example.candidates(2, false);
        let paths: Vec<PathId> = found.iter().map(|candidate| candidate.path).collect();
        assert_eq!(paths, [relays(&[B]), relays(&[C])]);

        // 没有直连、没有能进去的 relay：没有候选。
        example.entries.clear();
        assert!(example.candidates(4, false).is_empty());
    }

    #[test]
    fn relays_to_avoid_and_broken_links_are_left_out() {
        let example = Example::new();
        let graph = |avoid: &dyn Fn(NodeId) -> bool, broken: &dyn Fn(NodeId, NodeId) -> bool| {
            let graph =
                Graph { me: node(A), max_hops: 2, entries: &example.entries, matrix: &example.matrix, now: example.now, avoid, broken };
            let found = candidates(&graph, &Destination { id: node(D), exits: &example.exits, direct: None });
            found.iter().map(|candidate| candidate.path).collect::<Vec<_>>()
        };
        // C 即将下线：经过它的每一条路径都不是候选，不管它排在第几个。
        assert_eq!(graph(&|relay| relay == node(C), &|_, _| false), [relays(&[B])]);
        // B 说它到 C 没有骨干连接：只少了 A→B→C→D。
        assert_eq!(graph(&|_| false, &|from, to| (from, to) == (node(B), node(C))), [relays(&[B]), relays(&[C]), relays(&[C, B])]);
    }

    #[test]
    fn a_path_never_visits_a_relay_twice_and_respects_the_hop_limit() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        // 五个 relay 两两相通。
        let ids = [11, 12, 13, 14, 15];
        for origin in ids {
            let links: Vec<(u32, u16, u8)> = ids.iter().filter(|&&other| other != origin).map(|&other| (other, 10, 0)).collect();
            row(&mut matrix, origin, 0, &links, now);
        }
        let entries = [entry(11, segment(5.0, 0.0))];
        let exits = [(node(15), Some(segment(5.0, 0.0)))];
        let count = |max_hops| {
            let graph = Graph { me: node(A), max_hops, entries: &entries, matrix: &matrix, now, avoid: &|_| false, broken: &|_, _| false };
            let found = candidates(&graph, &Destination { id: node(D), exits: &exits, direct: None });
            for candidate in &found {
                let PathId::Relays(path) = candidate.path else { panic!("没有直连") };
                assert!(path.as_slice().len() <= max_hops);
                assert_eq!((path.first(), path.last()), (node(11), node(15)));
            }
            found.len()
        };
        // 11 → 15；中间再插 1 个（3 种）；再插 2 个（3×2 种）。
        assert_eq!((count(1), count(2), count(3), count(4)), (0, 1, 4, 10));
    }

    #[test]
    fn a_destination_that_is_itself_a_relay_ends_the_path_and_this_nodes_own_relay_is_not_a_transit() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        row(&mut matrix, B, 0, &[(D, 30, 0), (C, 10, 0), (A, 5, 0)], now);
        row(&mut matrix, D, 0, &[(C, 10, 0), (B, 30, 0)], now);
        row(&mut matrix, A, 0, &[(B, 5, 0)], now);
        // 对端 D 自己是 relay；本节点 A 也是 relay，D 在 A 上有会话。
        let entries = [entry(B, segment(20.0, 0.0)), entry(D, segment(60.0, 0.0)), entry(A, segment(0.0, 0.0))];
        let exits = [(node(D), None), (node(A), Some(segment(60.0, 0.0)))];
        let graph = Graph { me: node(A), max_hops: 3, entries: &entries, matrix: &matrix, now, avoid: &|_| false, broken: &|_, _| false };
        let found = candidates(&graph, &Destination { id: node(D), exits: &exits, direct: None });
        let paths: Vec<PathId> = found.iter().map(|candidate| candidate.path).collect();
        assert_eq!(paths, [relays(&[B, D]), relays(&[D]), relays(&[A])], "到了 D 就停；A 自己的 relay 不再往骨干上绕");
        assert_eq!(found[0].legs.len(), 2, "对端自己是最后一个 relay，没有再往后的一段");
        assert!((found[0].cost_ms - 52.0).abs() < 1e-9);
    }

    /// 两个岛：本节点 A 只够得着 B（自己局域网里的 relay），对端 D 只挂在 C 上（它那边的 relay），B 和 C 之间有骨干，还有一条绕 E 的远路。
    fn islands() -> Example {
        const E: u32 = 10;
        let now = Instant::now();
        let mut matrix = Matrix::default();
        row(&mut matrix, B, 0, &[(C, 40, 0), (E, 10, 0)], now);
        row(&mut matrix, C, 0, &[(B, 40, 0), (E, 10, 0)], now);
        row(&mut matrix, E, 0, &[(B, 10, 0), (C, 10, 0)], now);
        Example { matrix, now, entries: vec![entry(B, segment(5.0, 0.0))], exits: vec![(node(C), Some(segment(5.0, 0.0)))] }
    }

    #[test]
    fn with_no_direct_path_and_no_single_relay_the_default_mode_takes_the_cheapest_chain_within_the_hop_limit() {
        let islands = islands();
        let found = |max_hops| {
            let mut found = islands.candidates(max_hops, false);
            found.sort_by(|a, b| a.cost_ms.total_cmp(&b.cost_ms));
            found
        };
        let three = found(3);
        let usable: Vec<&Candidate> = three.iter().collect();
        // 经 E 的那一串更便宜（10 + 10 对 40），三级以内的都算。
        assert_eq!(fallback_chain(&usable, None), Some(relays(&[B, 10, C])));
        let two = found(2);
        let usable: Vec<&Candidate> = two.iter().collect();
        assert_eq!(fallback_chain(&usable, None), Some(relays(&[B, C])), "网络只允许两级时就是 B → C");
        assert_eq!(fallback_chain(&[], None), None, "没有候选就没有路");
        // 一个 relay 的候选不算一串：它要是走得了，默认模式在这之前就选了它。
        let single = candidate(relays(&[B]), 10.0);
        assert_eq!(fallback_chain(&[&single], None), None);
    }

    #[test]
    fn the_default_mode_keeps_its_chain_unless_another_is_cheaper_by_the_selectors_margin() {
        let (current, close, far_cheaper) = (relays(&[B, C]), relays(&[B, 10, C]), relays(&[11, C]));
        let options = [candidate(close, 95.0), candidate(current, 100.0)];
        let usable: Vec<&Candidate> = options.iter().collect();
        assert_eq!(fallback_chain(&usable, Some(current)), Some(current), "便宜 5ms 不够 10%：不跟着测量的起伏换");
        let options = [candidate(far_cheaper, 80.0), candidate(current, 100.0)];
        let usable: Vec<&Candidate> = options.iter().collect();
        assert_eq!(fallback_chain(&usable, Some(current)), Some(far_cheaper));
        // 现在那一串走不了了（不在候选里）：换到剩下的里面最便宜的。
        let options = [candidate(close, 95.0)];
        let usable: Vec<&Candidate> = options.iter().collect();
        assert_eq!(fallback_chain(&usable, Some(current)), Some(close));
    }

    fn candidate(path: PathId, cost_ms: f64) -> Candidate {
        Candidate {
            quality: PathQuality::measured(Instant::now(), true),
            path,
            legs: Vec::new(),
            cost_ms,
            load_percent: 0,
            lan: false,
            settled: true,
        }
    }

    fn side(path: PathId, link: u64, at: Instant) -> Side {
        (Key { path, link: LinkId::Remote(link), uplink: Uplink::default() }, Some(at))
    }

    impl Selector {
        /// 当作两边都刚得到新的证据。
        fn fresh(&self, proposal: Proposal, now: Instant) -> Option<[Side; 2]> {
            self.current.zip(proposal.path(None)).map(|(old, new)| [side(old, 0, now), side(new, 0, now)])
        }

        fn choose(&mut self, now: Instant, candidates: &[Candidate], window: bool, pick: &mut dyn FnMut(usize) -> usize) -> Option<Why> {
            let proposal = self.latency(candidates, pick);
            self.apply(now, candidates, proposal, window, self.fresh(proposal, now))
        }
    }

    fn measured(path: PathId, rtt: f64, loss: f64, load: u8) -> Candidate {
        let leg = Leg { from: node(A), to: node(D), segment: segment(rtt, loss) };
        let hops = usize::from(matches!(path, PathId::Relays(_)));
        let cost_ms = cost::path_cost(&[leg.segment], hops, cost::load_penalty_ms(load));
        Candidate { legs: vec![leg], load_percent: load, ..candidate(path, cost_ms) }
    }

    #[test]
    fn automatic_and_latency_compare_the_same_six_scenarios() {
        let (d, r) = (PathId::Direct(addr()), relays(&[B]));
        let start = Instant::now();
        // 初始路径、直连与中继 RTT、直连丢包百分比、中继负载、自动模式的结果及换路窗口、延迟优先的结果。
        for (initial, d_ms, r_ms, loss, load, expected, when, latency) in [
            (d, 100., 88., 0., 0, d, None, r),
            (d, 240., 150., 0., 0, r, Some(3), r),
            (d, 30., 45., 15., 0, r, Some(1), d),
            (r, 240., 150., 0., 95, d, Some(1), r),
            (r, 158., 150., 0., 0, d, Some(7), r),
            (r, 100., 88., 0., 0, r, None, r),
        ] {
            let mut paths = [measured(d, d_ms, loss, 0), measured(r, r_ms, 0., load)];
            if loss > 0. {
                paths[1].quality = PathQuality::reliable(9, 0);
            }
            let mut selector = Selector::default();
            selector.reset(Some(initial), true);
            let auto = Automatic { immediate: None, healthy: loss == 0., overloaded: &|p| p == r && load >= 95 };
            let mut switched = None;
            for i in 1..=16 {
                let now = start + EVAL_WINDOW * i;
                let action = selector.automatic(&paths, &auto, &mut first);
                if selector.apply(now, &paths, action, true, selector.fresh(action, now)).is_some() {
                    assert!(switched.replace(i).is_none(), "稳定输入不能触发反向切换");
                }
            }
            assert_eq!((selector.current(), switched), (Some(expected), when), "{paths:?}");
            selector.reset(Some(initial), true);
            windows_until_switch(&mut selector, start, &paths, 10);
            assert_eq!(selector.current(), Some(latency), "{paths:?}");
        }
    }

    #[test]
    fn only_evidence_that_is_newer_on_both_sides_advances_a_comparison() {
        let (d, r) = (PathId::Direct(addr()), relays(&[B]));
        let mut paths = [measured(d, 240., 0., 0), measured(r, 150., 0., 0)];
        let mut s = Selector::default();
        s.reset(Some(d), true);
        let auto = Automatic { immediate: None, healthy: true, overloaded: &|_| false };
        paths[1].quality = PathQuality::default();
        assert!(matches!(s.automatic(&paths, &auto, &mut first), Proposal::Keep));
        paths[1].quality = PathQuality::measured(Instant::now(), true);
        let action = s.automatic(&paths, &auto, &mut first);
        let start = Instant::now();
        let at = |window: u32| start + EVAL_WINDOW * window;
        let mut step = |now: u32, relay: Option<u32>| {
            s.apply(at(now), &paths, action, true, Some([side(d, 0, at(now)), (side(r, 0, start).0, relay.map(at))]))
        };
        assert_eq!(step(0, Some(0)), None);
        assert_eq!((step(1, Some(0)), step(2, None)), (None, None), "同一份测量不能连着算几次");
        assert_eq!(step(3, Some(3)), None, "中间没有新证据，已经看到的还算数");
        assert!(matches!(step(4, Some(4)), Some(Why::AutoFaster { .. })));
    }

    #[test]
    fn a_comparison_starts_over_when_either_side_reconnects_or_the_watch_was_interrupted() {
        let (d, r) = (PathId::Direct(addr()), relays(&[B]));
        let action = Proposal::Compare(r, Why::AutoFaster { from_ms: 240., to_ms: 150. });
        let both = [candidate(d, 240.), candidate(r, 150.)];
        let start = Instant::now();
        let at = |window: u32| start + EVAL_WINDOW * window;
        // 每一项是第几个窗口、两边的连接编号。
        let windows = |steps: &[(u32, u64, u64)]| {
            let mut s = Selector::default();
            s.reset(Some(d), true);
            let mut step = |&(window, old, new): &(u32, u64, u64)| {
                s.apply(at(window), &both, action, true, Some([side(d, old, at(window)), side(r, new, at(window))])).is_some()
            };
            steps.iter().position(&mut step)
        };
        assert_eq!(windows(&[(0, 1, 1), (1, 1, 1), (2, 1, 1)]), Some(2));
        assert_eq!(windows(&[(0, 1, 1), (1, 1, 1), (2, 1, 2), (3, 1, 2), (4, 1, 2)]), Some(4), "备选重建了会话");
        assert_eq!(windows(&[(0, 1, 1), (1, 1, 1), (2, 2, 1), (3, 2, 1), (4, 2, 1)]), Some(4), "现在的路重新验证过");
        assert_eq!(windows(&[(0, 1, 1), (3, 1, 1), (6, 1, 1)]), Some(2), "隔 15 秒还算连续");
        assert_eq!(windows(&[(0, 1, 1), (1, 1, 1), (5, 1, 1), (6, 1, 1), (7, 1, 1)]), Some(4), "机器休眠过");
    }

    /// 回到直连要看 30 秒。其间某一次应答来得晚，错过了一个窗口，不能从头再来。
    #[test]
    fn direct_recovery_takes_thirty_seconds_of_evidence_even_if_one_answer_is_late() {
        let (d, r) = (PathId::Direct(addr()), relays(&[B]));
        let action = Proposal::Compare(d, Why::AutoReturn);
        let both = [candidate(d, 100.), candidate(r, 100.)];
        let start = Instant::now();
        for late in [None, Some(3)] {
            let mut s = Selector::default();
            s.reset(Some(r), true);
            let returned = (0..20u32).find(|&i| {
                let now = start + EVAL_WINDOW * i;
                let answered = if late == Some(i) { now - EVAL_WINDOW } else { now };
                s.apply(now, &both, action, true, Some([side(r, 0, now), side(d, 0, answered)])).is_some()
            });
            assert_eq!(returned, Some(6), "{late:?}");
        }
        let mut s = Selector::default();
        s.reset(Some(r), true);
        let quiet = |i: u32| if i < 2 { i } else { i + 4 };
        let returned = (0..20u32).find(|&i| {
            let now = start + EVAL_WINDOW * quiet(i);
            s.apply(now, &both, action, true, Some([side(r, 0, now), side(d, 0, now)])).is_some()
        });
        assert_eq!(returned, Some(8), "中间断了 25 秒，从头看");

        // 中继上一次的回答在直连重新验证通过之前十秒。直连自己要看满 30 秒。
        let mut s = Selector::default();
        s.reset(Some(r), true);
        let returned = (2..20u32).find(|&i| {
            let now = start + EVAL_WINDOW * i;
            let relay = if i == 2 { start } else { now };
            s.apply(now, &both, action, true, Some([side(r, 0, relay), side(d, 0, now)])).is_some()
        });
        assert_eq!(returned, Some(8), "不能把只有中继有证据的时间也算进去");
    }

    /// 怎么离开直连决定怎么回去。每一项是从哪里、到哪里、为什么，和之后的状态。
    #[test]
    fn how_the_direct_path_was_left_is_remembered_until_it_is_back() {
        let (d, r, other) = (Some(PathId::Direct(addr())), Some(relays(&[B])), Some(relays(&[C])));
        let cheaper = Why::Cheaper { from_ms: 100., to_ms: 50. };
        let lossy = Why::AutoReliable { direct_lost: 9, relay_lost: 0 };
        let now = Instant::now();
        let still = Detour::Lossy { checked: now };
        let cases: [&[(Option<PathId>, Why, Detour)]; 6] = [
            &[(r, Why::Default, Detour::Startup), (other, Why::Default, Detour::Startup), (d, Why::Default, Detour::Startup)],
            &[(r, Why::Default, Detour::Startup), (other, cheaper, Detour::Departed), (r, Why::AutoOverload, Detour::Departed)],
            &[(d, Why::Default, Detour::Startup), (r, Why::Default, Detour::Departed), (d, Why::AutoReturn, Detour::Startup)],
            &[(d, Why::Default, Detour::Startup), (r, lossy, still), (other, cheaper, still), (r, Why::Default, still)],
            &[
                (d, Why::Default, Detour::Startup),
                (r, lossy, still),
                (None, Why::NoPath, Detour::Startup),
                (r, Why::First, Detour::Startup),
            ],
            &[(d, Why::Lan, Detour::Startup), (r, Why::Failover, Detour::Departed)],
        ];
        for steps in cases {
            let mut s = Selector::default();
            for &(to, why, expected) in steps {
                s.switch_to(to, why, now);
                assert_eq!(s.detour(), expected, "{steps:?}");
            }
        }
        let mut s = Selector::default();
        s.reset(r, true);
        assert_eq!(s.detour(), Detour::Departed, "放着可用的直连没走");
        s.reset(r, false);
        assert_eq!(s.detour(), Detour::Startup);
    }

    /// 因为丢包离开之后要等成对复测。复测做不了、或者太久没有做成，就不能一直等下去。
    #[test]
    fn a_path_left_for_its_losses_stops_waiting_for_a_recheck_that_cannot_come() {
        let start = Instant::now();
        let left = || {
            let mut s = Selector::default();
            s.reset(Some(PathId::Direct(addr())), true);
            s.switch_to(Some(relays(&[B])), Why::AutoReliable { direct_lost: 9, relay_lost: 0 }, start);
            s
        };
        let mut s = left();
        s.review(start + EVAL_WINDOW, false, None);
        assert_eq!(s.detour(), Detour::Departed, "对端不再支持");

        let mut s = left();
        s.review(start + RECHECK_LIMIT - EVAL_WINDOW, true, None);
        assert_eq!(s.detour(), Detour::Lossy { checked: start });
        // 测成过一次，从那时候重新算。
        let checked = start + RECHECK_LIMIT / 2;
        s.review(start + RECHECK_LIMIT, true, Some(checked));
        assert_eq!(s.detour(), Detour::Lossy { checked });
        s.review(checked + RECHECK_LIMIT, true, None);
        assert_eq!(s.detour(), Detour::Departed);
    }

    #[test]
    fn a_lan_path_is_never_left_for_a_relay_and_is_taken_as_soon_as_it_answers() {
        let (d, r) = (PathId::Direct(addr()), relays(&[B]));
        let mut paths = [measured(d, 30., 15., 0), measured(r, 1., 0., 0)];
        paths[0].lan = true;
        paths[1].quality = PathQuality::reliable(30, 0);
        let mut auto = Automatic { immediate: None, healthy: false, overloaded: &|_| false };
        let mut s = Selector::default();
        s.reset(Some(d), true);
        assert!(matches!(s.automatic(&paths, &auto, &mut first), Proposal::Keep), "丢包也不离开");
        s.reset(Some(r), true);
        assert!(matches!(s.automatic(&paths, &auto, &mut first), Proposal::Keep), "还没有回答");
        auto.healthy = true;
        assert!(matches!(s.automatic(&paths, &auto, &mut first), Proposal::Now(Some(path), Why::Lan) if path == d));
    }

    #[test]
    fn overloaded_relay_remains_a_last_resort_and_never_wins_on_speed() {
        let (d, r) = (PathId::Direct(addr()), relays(&[B]));
        let paths = [measured(d, 240., 0., 0), measured(r, 20., 0., 98)];
        let mut s = Selector::default();
        let mut auto = Automatic { immediate: None, healthy: false, overloaded: &|p| p == r };
        s.reset(Some(d), true);
        assert!(matches!(s.automatic(&paths, &auto, &mut first), Proposal::Keep));
        s.reset(Some(r), true);
        assert!(matches!(s.automatic(&paths[1..], &auto, &mut first), Proposal::Keep));
        assert!(matches!(s.automatic(&paths, &auto, &mut first), Proposal::Keep));
        auto.healthy = true;
        let action = s.automatic(&paths, &auto, &mut first);
        assert_eq!(s.apply(Instant::now(), &paths, action, false, None), Some(Why::AutoOverload));
        assert_eq!(s.current(), Some(d));
    }

    /// 从 `start` 起每个评估窗口调用一次，返回第几个窗口（从 1 数）换了路。
    fn windows_until_switch(selector: &mut Selector, start: Instant, candidates: &[Candidate], limit: u32) -> Option<u32> {
        (1..=limit).find(|&window| selector.choose(start + EVAL_WINDOW * window, candidates, true, &mut first).is_some())
    }

    #[test]
    fn a_cheaper_path_must_win_three_consecutive_windows_before_the_switch() {
        let start = Instant::now();
        let (old, new) = (relays(&[B]), relays(&[C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(old, 100.0)], true, &mut first);

        let better = [candidate(old, 100.0), candidate(new, 80.0)];
        assert_eq!(selector.choose(start + EVAL_WINDOW, &better, true, &mut first), None);
        assert_eq!(selector.choose(start + EVAL_WINDOW * 2, &better, true, &mut first), None);
        // 窗口之间的调用不算数：多调用几次也不会提前。
        assert_eq!(selector.choose(start + EVAL_WINDOW * 2 + Duration::from_millis(50), &better, false, &mut first), None);
        assert_eq!(selector.current(), Some(old));
        assert_eq!(selector.choose(start + EVAL_WINDOW * 3, &better, true, &mut first), Some(Why::Cheaper { from_ms: 100.0, to_ms: 80.0 }));
        assert_eq!(selector.current(), Some(new));

        // 中间有一个窗口不够好，就要重新数三个。
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(old, 100.0)], true, &mut first);
        let barely = [candidate(old, 100.0), candidate(new, 95.0)];
        selector.choose(start + EVAL_WINDOW, &better, true, &mut first);
        selector.choose(start + EVAL_WINDOW * 2, &better, true, &mut first);
        assert_eq!(selector.choose(start + EVAL_WINDOW * 3, &barely, true, &mut first), None);
        assert_eq!(windows_until_switch(&mut selector, start + EVAL_WINDOW * 3, &better, 10), Some(3));
    }

    #[test]
    fn the_margin_is_five_milliseconds_or_ten_percent_whichever_is_larger() {
        let start = Instant::now();
        let (old, new) = (relays(&[B]), relays(&[C]));
        let switches = |old_ms: f64, new_ms: f64| {
            let mut selector = Selector::default();
            selector.choose(start, &[candidate(old, old_ms)], true, &mut first);
            windows_until_switch(&mut selector, start, &[candidate(old, old_ms), candidate(new, new_ms)], 10).is_some()
        };
        // 低延迟：10% 不到 5ms，按 5ms 算。
        assert!(!switches(20.0, 15.5));
        assert!(switches(20.0, 15.0));
        // 高延迟：按 10% 算。
        assert!(!switches(200.0, 181.0));
        assert!(switches(200.0, 180.0));
    }

    #[test]
    fn a_failover_also_starts_the_dwell_but_the_first_route_does_not() {
        let start = Instant::now();
        let (one, two) = (relays(&[B]), relays(&[C]));
        // 头一次有路：不算换路，更便宜的候选连续赢三个窗口就换，不用等 30 秒。
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(one, 100.0)], true, &mut first);
        assert_eq!(windows_until_switch(&mut selector, start, &[candidate(one, 100.0), candidate(two, 50.0)], 10), Some(3));

        // 原来的路断了，立刻换到另一条；断的那条马上又好了，而且便宜得多：也要在新的路上停满 30 秒。
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(one, 50.0), candidate(two, 100.0)], true, &mut first);
        assert_eq!(selector.choose(start + EVAL_WINDOW, &[candidate(two, 100.0)], false, &mut first), Some(Why::Failover));
        let recovered = [candidate(one, 50.0), candidate(two, 100.0)];
        let back = windows_until_switch(&mut selector, start + EVAL_WINDOW, &recovered, 20).unwrap();
        assert_eq!(EVAL_WINDOW * back, MIN_DWELL, "断了又好的路不会让连接每隔十几秒来回换一次");
    }

    #[test]
    fn after_a_cost_based_switch_the_route_stays_for_thirty_seconds() {
        let start = Instant::now();
        let (first_path, second_path) = (relays(&[B]), relays(&[C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(first_path, 100.0)], true, &mut first);
        let towards_second = [candidate(first_path, 100.0), candidate(second_path, 50.0)];
        assert_eq!(windows_until_switch(&mut selector, start, &towards_second, 10), Some(3));
        let switched = start + EVAL_WINDOW * 3;

        // 条件马上反过来：三个窗口之后还不到 30 秒，继续等；满 30 秒的那个窗口才换回去。
        let towards_first = [candidate(first_path, 50.0), candidate(second_path, 100.0)];
        let back = windows_until_switch(&mut selector, switched, &towards_first, 20).unwrap();
        assert_eq!(EVAL_WINDOW * back, MIN_DWELL, "换回去发生在停留满 30 秒的时候，而不是 15 秒");
        assert_eq!(selector.current(), Some(first_path));
    }

    /// 两条路轮流显得更便宜：在哪条上，另一条就便宜一半。从 `start` 起每个评估窗口调用一次，
    /// 返回头 `count` 次换路各自离上一次换路（头一次是离 `start`）多久。
    fn gaps_between_switches(selector: &mut Selector, start: Instant, count: usize) -> Vec<Duration> {
        let (one, two) = (relays(&[B]), relays(&[C]));
        let mut last = start;
        let mut gaps = Vec::new();
        for window in 1u32.. {
            let now = start + EVAL_WINDOW * window;
            let cost = |path| if selector.current() == Some(path) { 200.0 } else { 100.0 };
            let options = [candidate(one, cost(one)), candidate(two, cost(two))];
            if selector.choose(now, &options, true, &mut first).is_some() {
                gaps.push(now.saturating_duration_since(last));
                last = now;
            }
            if gaps.len() == count {
                break;
            }
        }
        gaps
    }

    #[test]
    fn two_paths_that_keep_trading_places_are_switched_between_less_and_less_often() {
        let start = Instant::now();
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(relays(&[B]), 100.0)], true, &mut first);

        let seconds: Vec<u64> = gaps_between_switches(&mut selector, start, 7).iter().map(Duration::as_secs).collect();
        // 头一次换路只等三个评估窗口；之后每一次都紧跟着停留期满，所以停留期一路加倍到上限。
        assert_eq!(seconds, [15, 30, 60, 120, 240, 480, 480]);
    }

    #[test]
    fn keeping_a_route_for_twice_its_dwell_brings_the_dwell_back_to_thirty_seconds() {
        let start = Instant::now();
        let (one, two) = (relays(&[B]), relays(&[C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(one, 100.0)], true, &mut first);
        let gaps = gaps_between_switches(&mut selector, start, 3);
        assert_eq!(gaps[2], MIN_DWELL * 2, "来回换了几次，停留期已经是 60 秒");
        let switched = start + gaps.iter().sum::<Duration>();
        let on = selector.current().unwrap();
        let off = if on == one { two } else { one };

        // 这一次两条路一样好，安安稳稳留了很久（超过停留期的两倍）……
        let quiet = switched + MIN_DWELL * 8;
        let level = [candidate(on, 100.0), candidate(off, 100.0)];
        assert_eq!(windows_until_switch(&mut selector, switched, &level, 48), None);
        // ……之后另一条路真的变好了：换过去，并且这一次换路之后的停留期是从头算的 30 秒。
        let better = [candidate(on, 200.0), candidate(off, 100.0)];
        assert_eq!(windows_until_switch(&mut selector, quiet, &better, 10), Some(3));
        let there = quiet + EVAL_WINDOW * 3;
        let back = [candidate(on, 100.0), candidate(off, 200.0)];
        assert_eq!(windows_until_switch(&mut selector, there, &back, 40).map(|windows| EVAL_WINDOW * windows), Some(MIN_DWELL));
    }

    #[test]
    fn a_path_through_a_relay_that_just_connected_is_not_switched_to_on_cost() {
        let start = Instant::now();
        let (steady, fresh) = (relays(&[B]), relays(&[C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(steady, 500.0)], true, &mut first);

        // 刚重连的 relay 头几个测量值很漂亮，但它还没有证明自己稳得住：便宜再多也不换。
        let unsettled = [candidate(steady, 500.0), Candidate { settled: false, ..candidate(fresh, 50.0) }];
        assert_eq!(windows_until_switch(&mut selector, start, &unsettled, 20), None);
        // 会话保持够久之后和别的候选一样比，而且要从这时起连续赢三个窗口。
        let later = start + EVAL_WINDOW * 20;
        assert_eq!(windows_until_switch(&mut selector, later, &[candidate(steady, 500.0), candidate(fresh, 50.0)], 10), Some(3));
    }

    #[test]
    fn a_path_through_a_relay_that_just_connected_is_still_taken_when_the_current_one_dies() {
        let start = Instant::now();
        let (steady, fresh) = (relays(&[B]), relays(&[C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(steady, 500.0)], true, &mut first);
        let only_fresh = [Candidate { settled: false, ..candidate(fresh, 50.0) }];
        assert_eq!(selector.choose(start + Duration::from_millis(50), &only_fresh, false, &mut first), Some(Why::Failover));
        assert_eq!(selector.current(), Some(fresh));
    }

    #[test]
    fn a_route_that_dies_right_after_being_chosen_is_not_returned_to_for_twice_as_long() {
        let start = Instant::now();
        let (steady, flaky) = (relays(&[B]), relays(&[C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(steady, 200.0)], true, &mut first);
        let both = [candidate(steady, 200.0), candidate(flaky, 100.0)];
        assert_eq!(windows_until_switch(&mut selector, start, &both, 10), Some(3));
        // 换过去 3 秒它就断了：立刻换回来。
        let died = start + EVAL_WINDOW * 3 + Duration::from_secs(3);
        assert_eq!(selector.choose(died, &[candidate(steady, 200.0)], false, &mut first), Some(Why::Failover));
        // 它重连之后又显得更便宜。这一回要等 60 秒而不是 30 秒才会再换过去。
        let back = windows_until_switch(&mut selector, died, &both, 40).unwrap();
        assert_eq!(EVAL_WINDOW * back, MIN_DWELL * 2);
    }

    #[test]
    fn a_dead_path_is_left_at_once_without_waiting_for_windows_or_dwell() {
        let start = Instant::now();
        let (old, new, worse) = (relays(&[B]), relays(&[C]), relays(&[B, C]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(old, 100.0), candidate(new, 120.0), candidate(worse, 300.0)], true, &mut first);
        assert_eq!(selector.current(), Some(old));

        // 原来的路不在候选里了（它的 relay 断了，或者宣布要下线）。不是评估窗口的边界也立刻换到次优的。
        let without_old = [candidate(new, 120.0), candidate(worse, 300.0)];
        assert_eq!(selector.choose(start + Duration::from_millis(50), &without_old, false, &mut first), Some(Why::Failover));
        assert_eq!(selector.current(), Some(new));

        // 一条都没有了：没有路。恢复之后是"有路了"，同样不等。
        assert_eq!(selector.choose(start + Duration::from_millis(100), &[], false, &mut first), Some(Why::NoPath));
        assert_eq!(selector.current(), None);
        assert_eq!(selector.choose(start + Duration::from_millis(150), &[], false, &mut first), None);
        assert_eq!(selector.choose(start + Duration::from_millis(200), &without_old, false, &mut first), Some(Why::First));
    }

    #[test]
    fn a_lan_path_wins_unconditionally_and_immediately() {
        let start = Instant::now();
        let relay = relays(&[B]);
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(relay, 10.0)], true, &mut first);
        // 局域网直连的代价更高（比如无线信号差）也照样用它，不等窗口。
        let lan = Candidate { lan: true, ..candidate(PathId::Direct(addr()), 40.0) };
        assert_eq!(
            selector.choose(start + Duration::from_millis(50), &[candidate(relay, 10.0), lan.clone()], false, &mut first),
            Some(Why::Lan)
        );
        assert_eq!(selector.current(), Some(PathId::Direct(addr())));
        assert_eq!(selector.choose(start + EVAL_WINDOW, &[candidate(relay, 10.0), lan], true, &mut first), None, "之后一直留在它上面");
        // 不是局域网的直连没有这个待遇：要按代价比。
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(relay, 10.0)], true, &mut first);
        let wan = candidate(PathId::Direct(addr()), 40.0);
        assert_eq!(selector.choose(start + EVAL_WINDOW, &[candidate(relay, 10.0), wan], true, &mut first), None);
        assert_eq!(selector.current(), Some(relay));
    }

    /// 一个可以重现的随机数序列（SplitMix64）：相邻的种子给出的序列互不相关，可以拿种子当"第几个节点"用。
    fn sequence(seed: u64) -> impl FnMut(usize) -> usize {
        let mut state = seed;
        move |bound| {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut mixed = state;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            mixed ^= mixed >> 31;
            usize::try_from(mixed % u64::try_from(bound).unwrap()).unwrap()
        }
    }

    #[test]
    fn near_equal_relays_share_the_nodes_instead_of_all_taking_the_single_best() {
        let start = Instant::now();
        // 三个 relay 的代价相差不到 5%，第四个差得远。
        let paths = [relays(&[11]), relays(&[12]), relays(&[13]), relays(&[14])];
        let options = [candidate(paths[0], 100.0), candidate(paths[1], 102.0), candidate(paths[2], 104.0), candidate(paths[3], 130.0)];
        let mut chosen = [0u32; 4];
        for node_seed in 0..300 {
            let mut selector = Selector::default();
            selector.choose(start, &options, true, &mut sequence(node_seed));
            let index = paths.iter().position(|path| Some(*path) == selector.current()).unwrap();
            chosen[index] += 1;
        }
        assert_eq!(chosen[3], 0, "差得远的那个没有人选");
        assert!(chosen[..3].iter().all(|&count| count > 60), "差不多的三个各分到一批节点，而不是全挤在最便宜的那个上：{chosen:?}");
    }

    #[test]
    fn between_two_near_equal_relays_the_less_loaded_one_is_preferred() {
        let start = Instant::now();
        let (busy, idle, other) = (relays(&[11]), relays(&[12]), relays(&[13]));
        let options = [
            Candidate { load_percent: 70, ..candidate(busy, 100.0) },
            Candidate { load_percent: 10, ..candidate(idle, 103.0) },
            Candidate { load_percent: 40, ..candidate(other, 104.0) },
        ];
        let mut chosen = [0u32; 3];
        for node_seed in 0..300 {
            let mut selector = Selector::default();
            selector.choose(start, &options, true, &mut sequence(node_seed));
            let index = [busy, idle, other].iter().position(|path| Some(*path) == selector.current()).unwrap();
            chosen[index] += 1;
        }
        // 随机取两个、用负载低的：最闲的那个只要被取到就赢（三分之二），最忙的那个只要被取到就输。
        assert_eq!(chosen[0], 0, "{chosen:?}");
        assert!(chosen[1] > chosen[2] && chosen[2] > 60, "{chosen:?}");
    }

    #[test]
    fn the_challenger_is_not_re_drawn_every_window() {
        let start = Instant::now();
        let (old, one, two) = (relays(&[B]), relays(&[11]), relays(&[12]));
        let mut selector = Selector::default();
        selector.choose(start, &[candidate(old, 200.0)], true, &mut first);
        // 两条差不多便宜的新路。每个窗口都重新随机的话，很难连续三次抽到同一条，路就永远换不过去。
        let options = [candidate(old, 200.0), candidate(one, 100.0), candidate(two, 101.0)];
        let mut random = sequence(7);
        let switched =
            (1..=3).find_map(|window| selector.choose(start + EVAL_WINDOW * window, &options, true, &mut random).map(|_| window));
        assert_eq!(switched, Some(3), "第一个窗口抽中的那条连续赢三个窗口就换");
    }

    /// 对端重启时，经它挂靠的 relay 的路会短暂地不再是候选。本端的会话没有变，所以两边的身份也没有变。
    #[test]
    fn a_challenger_that_stops_being_a_candidate_between_windows_starts_over() {
        let start = Instant::now();
        let (old, new) = (relays(&[B]), relays(&[11]));
        let both = [candidate(old, 200.0), candidate(new, 100.0)];
        let mut selector = Selector::default();
        selector.choose(start, &both[..1], true, &mut first);
        for window in 1..=2 {
            assert_eq!(selector.choose(start + EVAL_WINDOW * window, &both, true, &mut first), None);
        }
        selector.choose(start + EVAL_WINDOW * 2 + Duration::from_secs(1), &both[..1], false, &mut first);
        let switched = (3..=9).find(|&window| selector.choose(start + EVAL_WINDOW * window, &both, true, &mut first).is_some());
        assert_eq!(switched, Some(5), "回来之后要重新连续领先三个窗口");
    }

    #[test]
    fn relay_load_is_part_of_the_cost_and_the_busiest_relay_on_the_path_is_reported() {
        let mut example = Example::new();
        example.matrix = Matrix::default();
        row(&mut example.matrix, B, 90, &[(C, 140, 0)], example.now);
        row(&mut example.matrix, C, 30, &[(B, 140, 0)], example.now);
        let found = example.candidates(2, false);
        // B 的占用到了 90%：经过它的路径各加 25ms。
        assert_eq!(cost_of(&found, relays(&[B])), 233.0);
        assert_eq!(cost_of(&found, relays(&[B, C])), 211.0);
        assert_eq!(cost_of(&found, relays(&[C])), 218.0);
        let load = |path: PathId| found.iter().find(|candidate| candidate.path == path).unwrap().load_percent;
        assert_eq!((load(relays(&[B, C])), load(relays(&[C]))), (90, 30));
    }
}
