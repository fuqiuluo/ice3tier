//! 对端在本节点自己的 relay 上的会话的端到端采样，连同它测的是哪一次会话。
//!
//! 延迟的估计跟着会话走（[`Key`]）；每一次采样能不能当证据，看的是发出时的 [`Basis`]。

use std::time::Instant;

use i3t_proto::probe::Size;
use i3t_proto::session::Nonce;

use crate::estimate::{Answer, Estimate, ReturnPath, Sampler};
use crate::identity::{Basis, Key, LinkId, Uplink};
#[cfg(test)]
use crate::timing::Wait;

/// 刚问的那一个有了结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Heard {
    Timely { size: Size, sent: Instant },
    Late,
}

#[derive(Debug)]
pub(super) struct LocalSampler {
    key: Option<Key>,
    /// 测的是 `key` 那一次会话、那个上联网络。
    sampler: Sampler,
    /// 在等的那一个是替哪一份证据问的。这条路当时走不通、只是还在用，就没有。
    asked: Option<Basis>,
}

impl LocalSampler {
    pub(super) const fn new() -> Self {
        Self { key: None, sampler: Sampler::new(Uplink(0)), asked: None }
    }

    /// 这一次会话上测到的。
    pub(super) fn measured(&self, key: Key, direct: Option<LinkId>) -> Option<&Estimate> {
        if self.key == Some(key) { self.sampler.measured(direct) } else { None }
    }

    /// 现在的会话是 `key`，没有会话是 `None`：换了就从头测，在等的那些全部作废。
    fn follow(&mut self, key: Option<Key>) {
        if self.key != key {
            *self = Self { key, sampler: Sampler::new(key.map_or(Uplink(0), |key| key.uplink)), asked: None };
        }
    }

    /// 在等的那个超时了的话，返回它是替哪一份证据问的。没有会话也要推进：会话没了，等的那些就不会再有结果。
    pub(super) fn expire(&mut self, key: Option<Key>, now: Instant) -> Option<Basis> {
        self.follow(key);
        if self.sampler.expire(now) { self.asked.take() } else { None }
    }

    /// 没有在等的，就给出下一个的随机数。
    pub(super) fn ask(&mut self, key: Key, basis: Option<Basis>, now: Instant) -> Option<Nonce> {
        self.follow(Some(key));
        let nonce = self.sampler.ask(now)?;
        self.asked = basis;
        Some(nonce)
    }

    #[cfg(test)]
    pub(super) fn pending_timeout(&self, nonce: &Nonce) -> Option<std::time::Duration> {
        self.sampler.pending_timeout(nonce)
    }

    #[cfg(test)]
    pub(super) fn waits(&self, now: Instant) -> Vec<Wait> {
        let Self { key: _, sampler, asked: _ } = self;
        sampler.waits(now)
    }

    pub(super) const fn size(&self) -> Size {
        self.sampler.size()
    }

    pub(super) fn unsent(&mut self) {
        self.sampler.unsent();
        self.asked = None;
    }

    pub(super) fn expected_size(&self, nonce: &Nonce) -> Option<Size> {
        self.sampler.expected_size(nonce)
    }

    pub(super) fn forwarded(&mut self, nonce: &Nonce) {
        if self.sampler.forwarded(nonce) {
            self.asked = None;
        }
    }

    /// 一个验过签名的回答。它回答的是在等的那个时，返回结果和它是替哪一份证据问的；早就当作超时处理过的只补延迟样本。
    pub(super) fn on_reply(&mut self, nonce: &Nonce, via: ReturnPath, now: Instant) -> Option<(Basis, Heard)> {
        let heard = match self.sampler.on_reply(nonce, via, now) {
            Answer::Timely { size, sent } => Heard::Timely { size, sent },
            Answer::Overdue => Heard::Late,
            Answer::Late | Answer::Unexpected => return None,
        };
        self.asked.take().map(|basis| (basis, heard))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use i3t_proto::NodeId;
    use i3t_proto::datagram::RelayPath;

    use super::*;
    use crate::identity::Generation;
    use crate::routing::PathId;
    use crate::timing::PROBE_TIMEOUT_MAX;
    use crate::{RelaySessionId, SessionLeg};

    #[test]
    fn a_new_session_or_uplink_is_measured_from_scratch() {
        let key = |generation, uplink| Key {
            path: PathId::Relays(RelayPath::new(&[NodeId::new(1).unwrap()]).unwrap()),
            link: LinkId::Local(RelaySessionId { leg: SessionLeg::Udp, generation }),
            uplink: Uplink(uplink),
        };
        let now = Instant::now();
        let later = now + Duration::from_millis(20);
        let basis = |key| Some(Basis { key, generation: Generation::next() });
        let mut local = LocalSampler::new();
        let asked = basis(key(1, 0));
        let nonce = local.ask(key(1, 0), asked, now).unwrap();
        let heard = local.on_reply(&nonce, ReturnPath::Relayed, later);
        assert!(matches!(heard, Some((basis, Heard::Timely { sent, .. })) if Some(basis) == asked && sent == now));
        assert!(local.measured(key(1, 0), None).is_some());
        for other in [key(2, 0), key(1, 1)] {
            assert!(local.measured(other, None).is_none());
        }
        let stale = local.ask(key(1, 0), asked, later).unwrap();
        assert!(local.expire(Some(key(2, 0)), later + PROBE_TIMEOUT_MAX).is_none(), "作废不是超时");
        assert_eq!(local.expected_size(&stale), None, "旧会话上的探测已作废");
        assert!(local.measured(key(1, 0), None).is_none());
        local.ask(key(2, 0), asked, later).unwrap();
        assert!(local.expire(None, later).is_none() && local.waits(later).is_empty(), "会话没了，不留着没有人处理的探测");
    }

    /// 一次采样只有一个结果：按时、迟到，或者超时。超时处理过之后才到的回答不再算一次，不然会把之后测到的也作废。
    #[test]
    fn a_sample_has_exactly_one_result() {
        let now = Instant::now();
        let key = Key {
            path: PathId::Relays(RelayPath::new(&[NodeId::new(1).unwrap()]).unwrap()),
            link: LinkId::Local(RelaySessionId { leg: SessionLeg::Udp, generation: 1 }),
            uplink: Uplink(0),
        };
        let basis = Basis { key, generation: Generation::next() };
        let late = now + PROBE_TIMEOUT_MAX;
        let mut local = LocalSampler::new();
        let nonce = local.ask(key, Some(basis), now).unwrap();
        assert_eq!(local.on_reply(&nonce, ReturnPath::Relayed, late), Some((basis, Heard::Late)));
        assert_eq!(local.expire(Some(key), late), None, "回答已经处理过了");

        let mut local = LocalSampler::new();
        let nonce = local.ask(key, Some(basis), now).unwrap();
        assert_eq!(local.expire(Some(key), late), Some(basis));
        assert_eq!(local.on_reply(&nonce, ReturnPath::Relayed, late + PROBE_TIMEOUT_MAX / 2), None, "已经当作超时处理过了");
        assert!(local.measured(key, None).is_some(), "延迟照样记");

        let mut local = LocalSampler::new();
        let nonce = local.ask(key, None, now).unwrap();
        assert_eq!(local.on_reply(&nonce, ReturnPath::Relayed, now), None, "不替哪一份证据问的，不算证据");
    }
}
