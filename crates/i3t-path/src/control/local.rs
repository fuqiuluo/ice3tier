//! 对端在本节点自己的 relay 上的会话的端到端采样，连同它测的是哪一次会话。

use std::time::Instant;

use i3t_proto::probe::Size;
use i3t_proto::session::Nonce;

use crate::estimate::{Answer, Estimate, Polled, ReturnPath, Sampler};
use crate::identity::{Key, LinkId};

#[derive(Debug)]
pub(super) struct LocalSampler {
    key: Option<Key>,
    sampler: Sampler,
}

impl LocalSampler {
    pub(super) const fn new() -> Self {
        Self { key: None, sampler: Sampler::new() }
    }

    /// 在测哪一次会话。迟到的应答也记在它名下。
    pub(super) const fn key(&self) -> Option<Key> {
        self.key
    }

    /// 这一次会话上测到的。
    pub(super) fn measured(&self, key: Key, direct: Option<LinkId>) -> Option<&Estimate> {
        if self.key == Some(key) { self.sampler.measured(direct) } else { None }
    }

    /// 推进一步。会话换了就从头测。
    pub(super) fn poll(&mut self, key: Key, now: Instant, send: bool) -> Polled {
        if self.key != Some(key) {
            *self = Self { key: Some(key), sampler: Sampler::new() };
        }
        self.sampler.poll(now, send)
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
    use crate::identity::Uplink;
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
        let nonce = local.poll(key(1, 0), now, true).nonce.unwrap();
        assert!(matches!(local.on_reply(&nonce, ReturnPath::Relayed, later), Answer::Timely { .. }));
        assert!(local.measured(key(1, 0), None).is_some());
        for other in [key(2, 0), key(1, 1)] {
            assert!(local.measured(other, None).is_none());
        }
        let stale = local.poll(key(1, 0), later, true).nonce.unwrap();
        local.poll(key(2, 0), later, false);
        assert_eq!(local.expected_size(&stale), None, "旧会话上的探测已作废");
        assert!(local.measured(key(1, 0), None).is_none());
    }
}
