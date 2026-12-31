//! 经中继发给一个对端的探测的节奏。
//!
//! 对端对这类探测有频率限制（[`PATH_PING_MIN_GAP`](super::PATH_PING_MIN_GAP)），不管它们是为什么发的。所以三种探测共用一个间隔，
//! 另外各有自己的周期。发送时刻属于对端，换路、换目标、取消探测都不影响它。

use std::time::{Duration, Instant};

use super::PATH_PROBE_APART;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stream {
    /// 验证在用的路。
    InUse,
    /// 测量对端在本节点的 relay 上的会话。
    Local,
    /// 复核备选。
    Standby,
}

#[derive(Debug, Default)]
pub(super) struct Pacer {
    any: Option<Instant>,
    streams: [Option<Instant>; 3],
}

impl Pacer {
    /// 离上一个探测（不管哪一种）够远了。
    pub(super) fn clear(&self, now: Instant) -> bool {
        self.any.is_none_or(|at| now.saturating_duration_since(at) >= PATH_PROBE_APART)
    }

    /// 这一种的周期到了，也不会和别的撞上。
    pub(super) fn ready(&self, stream: Stream, interval: Duration, now: Instant) -> bool {
        self.clear(now) && self.streams[stream as usize].is_none_or(|at| now.saturating_duration_since(at) >= interval)
    }

    pub(super) fn sent(&mut self, stream: Stream, now: Instant) {
        self.any = Some(now);
        self.streams[stream as usize] = Some(now);
    }

    /// 这一种不用等满周期。和别的探测之间的间隔照旧。
    pub(super) fn hurry(&mut self, stream: Stream) {
        self.streams[stream as usize] = None;
    }

    #[cfg(test)]
    pub(super) fn last(&self, stream: Stream) -> Option<Instant> {
        self.streams[stream as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_keep_their_own_period_and_a_common_distance() {
        const S: Duration = Duration::from_secs(1);
        let start = Instant::now();
        let mut pacer = Pacer::default();
        assert!(pacer.ready(Stream::InUse, 5 * S, start));
        pacer.sent(Stream::InUse, start);
        assert!(!pacer.ready(Stream::Standby, 3 * S, start + PATH_PROBE_APART / 2));
        assert!(pacer.ready(Stream::Standby, 3 * S, start + PATH_PROBE_APART));
        assert!(!pacer.ready(Stream::InUse, 5 * S, start + 4 * S));
        pacer.sent(Stream::Standby, start + 4 * S);
        pacer.hurry(Stream::InUse);
        assert!(!pacer.ready(Stream::InUse, 5 * S, start + 4 * S), "催促不能绕开共同的间隔");
        assert!(pacer.ready(Stream::InUse, 5 * S, start + 4 * S + PATH_PROBE_APART));
        assert!(!pacer.ready(Stream::Standby, 3 * S, start + 5 * S), "催促一种不影响另一种");
    }
}
