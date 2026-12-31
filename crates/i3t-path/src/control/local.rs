//! 对端在本节点自己的 relay 上的会话的端到端采样，连同它测的是哪一次会话。

use std::time::Instant;

use i3t_proto::probe::Size;
use i3t_proto::session::Nonce;

use crate::estimate::{Answer, Estimate, ReturnPath, Sampler};
use crate::identity::{Key, LinkId, Uplink};
#[cfg(test)]
use crate::timing::Wait;

#[derive(Debug)]
pub(super) struct LocalSampler {
    key: Option<Key>,
    /// 测的是 `key` 那一次会话、那个上联网络。
    sampler: Sampler,
}

impl LocalSampler {
    pub(super) const fn new() -> Self {
        Self { key: None, sampler: Sampler::new(Uplink(0)) }
    }

    /// 在测哪一次会话。迟到的应答也记在它名下。
    pub(super) const fn key(&self) -> Option<Key> {
        self.key
    }

    /// 这一次会话上测到的。
    pub(super) fn measured(&self, key: Key, direct: Option<LinkId>) -> Option<&Estimate> {
        if self.key == Some(key) { self.sampler.measured(direct) } else { None }
    }

    /// 现在的会话是 `key`，没有会话是 `None`：换了就从头测，在等的那些全部作废。
    fn follow(&mut self, key: Option<Key>) {
        if self.key != key {
            *self = Self { key, sampler: Sampler::new(key.map_or(Uplink(0), |key| key.uplink)) };
        }
    }

    /// 在等的那个超时了没有。没有会话也要推进：会话没了，等的那些就不会再有结果。
    pub(super) fn expire(&mut self, key: Option<Key>, now: Instant) -> bool {
        self.follow(key);
        self.sampler.expire(now)
    }

    /// 没有在等的，就给出下一个的随机数。
    pub(super) fn ask(&mut self, key: Key, now: Instant) -> Option<Nonce> {
        self.follow(Some(key));
        self.sampler.ask(now)
    }

    #[cfg(test)]
    pub(super) fn waits(&self, now: Instant) -> Vec<Wait> {
        let Self { key: _, sampler } = self;
        sampler.waits(now)
    }

    pub(super) const fn size(&self) -> Size {
        self.sampler.size()
    }

    pub(super) fn unsent(&mut self) {
        self.sampler.unsent();
    }

    pub(super) fn expected_size(&self, nonce: &Nonce) -> Option<Size> {
        self.sampler.expected_size(nonce)
    }

    pub(super) fn forwarded(&mut self, nonce: &Nonce) {
        self.sampler.forwarded(nonce);
    }

    pub(super) fn on_reply(&mut self, nonce: &Nonce, via: ReturnPath, now: Instant) -> Answer {
        self.sampler.on_reply(nonce, via, now)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use i3t_proto::NodeId;
    use i3t_proto::datagram::RelayPath;

    use super::*;
    use crate::routing::PathId;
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
        let mut local = LocalSampler::new();
        let nonce = local.ask(key(1, 0), now).unwrap();
        assert!(matches!(local.on_reply(&nonce, ReturnPath::Relayed, later), Answer::Timely { .. }));
        assert!(local.measured(key(1, 0), None).is_some());
        for other in [key(2, 0), key(1, 1)] {
            assert!(local.measured(other, None).is_none());
        }
        let stale = local.ask(key(1, 0), later).unwrap();
        assert!(!local.expire(Some(key(2, 0)), later), "作废不是超时");
        assert_eq!(local.expected_size(&stale), None, "旧会话上的探测已作废");
        assert!(local.measured(key(1, 0), None).is_none());
        local.ask(key(2, 0), later).unwrap();
        assert!(!local.expire(None, later) && local.waits(later).is_empty(), "会话没了，不留着没有人处理的探测");
    }
}
