//! 一个对端挂靠在哪些 relay 上，以及从什么时候起没有断过。
//!
//! 挂靠表由 controller 随 netmap 下发；relay 也会说某个对端不在它上面，这时先躲开它一段时间。
//! 从表里消失过、被 relay 否认过的，再回来时都是新的一代：经它的路以前测出来的不能再用（[`Generation`]）。

use std::collections::HashMap;
use std::time::Instant;

use i3t_model::netmap::Attachment;
use i3t_proto::NodeId;

use super::UNATTACHED_HOLD;
use crate::identity::Generation;
#[cfg(test)]
use crate::timing::Wait;

#[derive(Debug, Default)]
pub(super) struct Attachments {
    /// 对端报的，按它到 relay 的延迟排。
    listed: Vec<Attachment>,
    /// 说过对端不在它上面的 relay，和躲开它到什么时候为止。
    refused: Vec<(NodeId, Instant)>,
    /// 经每个 relay 的挂靠最近一次中断之后是第几代。不删：删了就成了从来没有断过。最多和 netmap 里出现过的 relay 一样多。
    since: HashMap<NodeId, Generation>,
    /// 上面有变化就加一。
    revision: u64,
}

impl Attachments {
    pub(super) fn listed(&self) -> &[Attachment] {
        &self.listed
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    /// controller 下发了新的挂靠表。延迟和次序变了不算中断。
    pub(super) fn list(&mut self, listed: &[Attachment]) {
        if self.listed == listed {
            return;
        }
        for attachment in listed.iter().filter(|new| self.listed.iter().all(|old| old.relay != new.relay)) {
            self.since.insert(attachment.relay, Generation::next());
        }
        self.listed = listed.to_vec();
        self.revision += 1;
    }

    /// `relay` 说对端不在它上面。躲开的这段时间里再说几次，只是躲得更久。
    pub(super) fn refuse(&mut self, relay: NodeId, now: Instant) {
        let until = now + UNATTACHED_HOLD;
        if let Some(held) = self.refused.iter_mut().find(|(refused, _)| *refused == relay) {
            held.1 = until;
            return;
        }
        self.refused.push((relay, until));
        self.since.insert(relay, Generation::next());
        self.revision += 1;
    }

    /// 躲开的时间到了的去掉。
    pub(super) fn expire(&mut self, now: Instant) {
        let held = self.refused.len();
        self.refused.retain(|(_, until)| now < *until);
        self.revision += u64::from(self.refused.len() != held);
    }

    pub(super) fn is_refused(&self, relay: NodeId) -> bool {
        self.refused.iter().any(|(refused, _)| *refused == relay)
    }

    /// 经 `relay` 的挂靠从哪一代起没有断过。表里有没有它、是不是正躲着它，另外看。
    pub(super) fn since(&self, relay: NodeId) -> Generation {
        self.since.get(&relay).copied().unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn waits(&self) -> Vec<Wait> {
        let Self { listed: _, refused, since: _, revision: _ } = self;
        refused.iter().map(|&(_, until)| Wait { what: "中继说对端没有挂靠", until, longest: UNATTACHED_HOLD }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(relay: u32, rtt_ms: u32) -> Attachment {
        Attachment { relay: NodeId::new(relay).unwrap(), rtt_ms, shared: false }
    }

    #[test]
    fn an_attachment_lasts_until_it_leaves_the_list_or_its_relay_denies_it() {
        let now = Instant::now();
        let relay = NodeId::new(3).unwrap();
        let mut attachments = Attachments::default();
        attachments.list(&[at(3, 10), at(4, 20)]);
        let first = attachments.since(relay);
        let held = attachments.revision();
        attachments.list(&[at(3, 10), at(4, 20)]);
        assert_eq!(attachments.revision(), held, "没有变化");
        attachments.list(&[at(4, 5), at(3, 30)]);
        assert_eq!(attachments.since(relay), first, "只是延迟和次序变了");
        assert_ne!(attachments.revision(), held);

        attachments.list(&[at(4, 5)]);
        attachments.list(&[at(3, 30), at(4, 5)]);
        let second = attachments.since(relay);
        assert!(second > first, "从表里消失过");

        attachments.refuse(relay, now);
        let third = attachments.since(relay);
        let held = attachments.revision();
        assert!(third > second && attachments.is_refused(relay));
        attachments.refuse(relay, now + UNATTACHED_HOLD / 2);
        assert_eq!((attachments.since(relay), attachments.revision()), (third, held), "还是同一次中断");
        attachments.expire(now + UNATTACHED_HOLD);
        assert!(attachments.is_refused(relay), "后来又说了一次，从那时算起");
        attachments.expire(now + UNATTACHED_HOLD * 2);
        assert!(!attachments.is_refused(relay) && attachments.revision() > held);
        assert_eq!(attachments.since(relay), third);
        attachments.refuse(relay, now + UNATTACHED_HOLD * 2);
        assert!(attachments.since(relay) > third);
    }
}
