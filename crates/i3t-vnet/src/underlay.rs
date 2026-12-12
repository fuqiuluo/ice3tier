//! 本节点 underlay 端口发出的 UDP 被内核分片之后，认出它的后续分片。
//!
//! 节点自己的 UDP 包被路由进虚拟网卡时不能再封装进覆盖网（见 [`crate::engine`]）。没有分片的包和首片带着 UDP 端口，
//! 当场就认得出来；后续分片没有端口，只能靠它和首片共有的（目的地址，IP 标识）认。本模块记下每个首片的结论，
//! 后续分片照着办：
//!
//! - 首片是 underlay 端口发的：这个数据报的分片全部丢弃。
//! - 首片是别的端口发的：后续分片放行。
//! - 后续分片先到：暂存，等它的首片；首片在 [`KEEP`] 之内没有出现就丢弃，不转发。
//!
//! 所以一个后续分片只有在看到了它的首片、而且首片不是 underlay 端口发的之后才会被转发，乱序到达也一样。
//!
//! 对正常应用的影响：内核把一个数据报的分片连续写进网卡，首片先到，后面的查到结论就走，不等待。首片在本机 [`KEEP`]
//! 之内都没有出现，只可能是它在网卡的队列里被丢了，这个数据报对端本来就收不齐。
//!
//! 表是有界的：最多 [`MAX_VERDICTS`] 个数据报的结论、[`MAX_HELD`] 个暂存的分片。满了挤掉最早的那个数据报（连同暂存着
//! 等它的分片）。不设定时器，过期的在下一次查表时清掉。

use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use bytes::Bytes;

/// 同时记着多少个被分片的出站 UDP 数据报。
pub const MAX_VERDICTS: usize = 256;

/// 同时暂存多少个还没等到首片的后续分片。
pub const MAX_HELD: usize = 64;

/// 一个数据报的结论、等它首片的分片留多久。本机内核发出的分片前后只差微秒。
pub const KEEP: Duration = Duration::from_secs(1);

/// 一个被分片的出站 UDP 数据报。源地址都是本节点的虚拟 IP，协议都是 UDP，所以只要这两项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub destination: Ipv4Addr,
    /// IP 头里的标识。
    pub id: u16,
}

/// 一个后续分片怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Later {
    /// 它的首片是别的端口发的：转发。
    Pass,
    /// 它的首片是 underlay 端口发的，或者没有地方暂存它：丢弃。
    Drop,
    /// 还没有看到它的首片：留在表里了。
    Held,
}

#[derive(Debug)]
struct Entry {
    /// 首片的结论：`Some(true)` 是 underlay 端口发的。还没有看到首片时是 `None`。
    ours: Option<bool>,
    /// 第一次见到这个数据报的时刻。同一个标识被内核再用时也不改，所以 [`Fragmented::order`] 里每个数据报只有一项。
    since: Instant,
    held: Vec<Bytes>,
}

/// 出站 UDP 分片的结论表。
#[derive(Debug, Default)]
pub struct Fragmented {
    entries: HashMap<Key, Entry>,
    /// 表里的数据报，按第一次见到的先后。
    order: VecDeque<Key>,
    /// 暂存着的分片一共几个。
    held: usize,
    /// 暂存过、后来没有转发的分片的个数，[`take_dropped`](Self::take_dropped) 取走。
    dropped: usize,
}

impl Fragmented {
    /// 一个首片到了，`ours` 是它是不是 underlay 端口发的。等着它的后续分片：不是的话放进 `released`（按到达的先后），
    /// 是的话丢弃。
    pub fn first(&mut self, key: Key, ours: bool, now: Instant, released: &mut Vec<Bytes>) {
        self.expire(now);
        let entry = self.entry(key, now);
        entry.ours = Some(ours);
        let waiting = std::mem::take(&mut entry.held);
        self.held -= waiting.len();
        if ours {
            self.dropped += waiting.len();
        } else {
            released.extend(waiting);
        }
    }

    /// 一个后续分片到了。返回 [`Later::Held`] 时 `frame` 已经留在表里。
    pub fn later(&mut self, key: Key, frame: &Bytes, now: Instant) -> Later {
        self.expire(now);
        match self.entries.get(&key).map(|entry| entry.ours) {
            Some(Some(true)) => return Later::Drop,
            Some(Some(false)) => return Later::Pass,
            Some(None) | None => {}
        }
        if self.held >= MAX_HELD {
            return Later::Drop;
        }
        self.entry(key, now).held.push(frame.clone());
        self.held += 1;
        Later::Held
    }

    /// 上次调用以来，有多少个暂存过的分片没有被转发（首片是 underlay 端口发的、首片一直没来、或者被挤掉了）。
    pub fn take_dropped(&mut self) -> usize {
        std::mem::take(&mut self.dropped)
    }

    /// 暂存着几个分片。
    #[must_use]
    pub fn held(&self) -> usize {
        self.held
    }

    /// 记着几个数据报。
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `key` 的那一项，没有就新建（满了先挤掉最早的）。
    fn entry(&mut self, key: Key, now: Instant) -> &mut Entry {
        if !self.entries.contains_key(&key) {
            if self.entries.len() >= MAX_VERDICTS
                && let Some(oldest) = self.order.pop_front()
            {
                self.forget(oldest);
            }
            self.order.push_back(key);
        }
        self.entries.entry(key).or_insert_with(|| Entry { ours: None, since: now, held: Vec::new() })
    }

    fn expire(&mut self, now: Instant) {
        while let Some(&oldest) = self.order.front() {
            let expired = self.entries.get(&oldest).is_none_or(|entry| now.saturating_duration_since(entry.since) >= KEEP);
            if !expired {
                break;
            }
            self.order.pop_front();
            self.forget(oldest);
        }
    }

    fn forget(&mut self, key: Key) {
        if let Some(entry) = self.entries.remove(&key) {
            self.held -= entry.held.len();
            self.dropped += entry.held.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: u16) -> Key {
        Key { destination: Ipv4Addr::new(10, 66, 0, 2), id }
    }

    fn frame(fill: u8) -> Bytes {
        Bytes::from(vec![fill; 8])
    }

    #[test]
    fn later_pieces_follow_what_their_first_piece_was() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        table.first(key(1), true, now, &mut released);
        table.first(key(2), false, now, &mut released);
        assert_eq!(table.later(key(1), &frame(1), now), Later::Drop, "首片是 underlay 端口发的");
        assert_eq!(table.later(key(2), &frame(2), now), Later::Pass, "首片是别的端口发的");
        assert_eq!(
            table.later(Key { destination: Ipv4Addr::new(10, 66, 0, 3), id: 1 }, &frame(3), now),
            Later::Held,
            "发往别处的同一个标识是另一个数据报"
        );
        assert!(released.is_empty());
        assert_eq!((table.len(), table.held(), table.take_dropped()), (3, 1, 0));
    }

    #[test]
    fn pieces_that_come_before_their_first_piece_wait_for_it() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        assert_eq!(table.later(key(1), &frame(12), now), Later::Held);
        assert_eq!(table.later(key(1), &frame(11), now), Later::Held);
        assert_eq!(table.later(key(2), &frame(21), now), Later::Held);
        assert_eq!(table.held(), 3);

        table.first(key(1), false, now, &mut released);
        assert_eq!(released, [frame(12), frame(11)], "别的端口发的：按到达的先后放行");
        assert_eq!(table.later(key(1), &frame(13), now), Later::Pass, "之后到的不再等");

        released.clear();
        table.first(key(2), true, now, &mut released);
        assert!(released.is_empty(), "underlay 端口发的：等着它的一起丢");
        assert_eq!((table.held(), table.take_dropped(), table.take_dropped()), (0, 1, 0));
    }

    #[test]
    fn a_piece_whose_first_piece_never_comes_is_dropped_not_forwarded() {
        let (mut table, start, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        assert_eq!(table.later(key(1), &frame(1), start), Later::Held);
        let late = start + KEEP;
        // 过了期限首片才到：先前那一片已经丢了，这个首片照常记下结论。
        table.first(key(1), false, late, &mut released);
        assert!(released.is_empty());
        assert_eq!((table.held(), table.take_dropped()), (0, 1));
        assert_eq!(table.later(key(1), &frame(2), late), Later::Pass);
    }

    #[test]
    fn a_verdict_is_forgotten_after_a_while_and_replaced_when_the_identification_is_used_again() {
        let (mut table, start, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        table.first(key(1), true, start, &mut released);
        // 内核把同一个标识用在了下一个数据报上：新的首片说了算。
        table.first(key(1), false, start + KEEP / 2, &mut released);
        assert_eq!(table.later(key(1), &frame(1), start + KEEP / 2), Later::Pass);
        table.first(key(1), true, start + KEEP / 2, &mut released);
        assert_eq!(table.later(key(1), &frame(1), start + KEEP / 2), Later::Drop);
        assert_eq!(table.len(), 1, "同一个数据报在表里只有一项");
        // 结论到期之后，后续分片又要等首片。
        assert_eq!(table.later(key(1), &frame(1), start + KEEP), Later::Held);
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn the_table_is_bounded_and_the_oldest_gives_way() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        for id in 0..MAX_HELD {
            assert_eq!(table.later(key(u16::try_from(id).unwrap()), &frame(0), now), Later::Held);
        }
        assert_eq!(table.later(key(9000), &frame(0), now), Later::Drop, "没有地方暂存：丢弃，不转发");
        assert_eq!((table.held(), table.len()), (MAX_HELD, MAX_HELD));

        for id in 1000..1000 + MAX_VERDICTS {
            table.first(key(u16::try_from(id).unwrap()), true, now, &mut released);
        }
        assert_eq!(table.len(), MAX_VERDICTS);
        assert_eq!((table.held(), table.take_dropped()), (0, MAX_HELD), "最早的那些被挤掉，暂存着等它们的分片跟着丢");
        assert_eq!(table.later(key(1000), &frame(0), now), Later::Drop, "留下来的结论还在");
        table.first(key(5000), false, now, &mut released);
        assert_eq!(table.len(), MAX_VERDICTS);
        assert_eq!(table.later(key(1000), &frame(0), now), Later::Held, "被挤掉的那个数据报的分片重新等首片");
        assert!(released.is_empty());
    }
}
