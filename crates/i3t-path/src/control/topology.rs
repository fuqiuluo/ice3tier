//! 拓扑信息只在已合格的复测候选间排序，缺失时保持代价顺序，不参与故障判断。
use crate::as_paths::{Evidence as AsEvidence, Overlap};
use crate::routing::{Candidate, NEAR_EQUAL_RATIO, PathId};

/// 只为劣化路径安排优先复测。同档候选按与原路共享的 AS 数量从少到多选择，平局维持代价顺序。
/// 最便宜的合格路径是固定比较基准，不能通过连续换基准跨越 5% 的代价上限。
pub(super) fn probe_target<'a, 't>(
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
