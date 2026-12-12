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
//! 结论是一个数据报的，不是一个标识的：内核过一会儿就会把同一个标识用在发往同一个地址的下一个数据报上。所以结论只留到
//! 这个数据报发完为止：过去的分片的长度加起来够了末片说的总长，就把它忘掉。之后同一个标识的后续分片又要等自己的首片。
//! 一个新的首片到了、同一个标识上一个数据报的结论还在（它没有发完），新的首片说了算，从头算起。
//!
//! 剩下一种认不出来的情况：上一个数据报有分片一直没有进网卡（结论因此留到 [`KEEP`] 到期），这段时间里同一个标识又被
//! 用在另一个数据报上，而且它的后续分片比首片先到。这时那个后续分片按上一个数据报的结论办。首片上带着端口，它总是
//! 按自己是谁发的办，所以 underlay 端口的数据报不会完整地过去，对端拼不出它来。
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

use crate::ipv4::Ipv4;

/// 同时记着多少个被分片的出站 UDP 数据报。
pub const MAX_VERDICTS: usize = 256;

/// 同时暂存多少个还没等到首片的后续分片。
pub const MAX_HELD: usize = 64;

/// 一个没有发完的数据报的结论、等它首片的分片留多久。本机内核发出的分片前后只差微秒。
pub const KEEP: Duration = Duration::from_secs(1);

/// 一个被分片的出站 UDP 数据报。源地址都是本节点的虚拟 IP，协议都是 UDP，所以只要这两项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub destination: Ipv4Addr,
    /// IP 头里的标识。
    pub id: u16,
}

/// 一个分片在它的数据报里占多少：用来算这个数据报发完了没有。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// 这一片的负载有多少字节。
    pub len: usize,
    /// 只有末片知道：整个数据报的负载一共多少字节（它的偏移加上它的长度）。
    pub total: Option<usize>,
}

impl Piece {
    #[must_use]
    pub fn of(ip: &Ipv4<'_>) -> Self {
        let len = ip.payload().len();
        Self { len, total: (!ip.more_fragments()).then(|| ip.fragment_offset() + len) }
    }
}

/// 一个后续分片怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Later {
    /// 它的首片是别的端口发的：转发。
    Pass,
    /// 它的首片是 underlay 端口发的：丢弃。
    Ours,
    /// 还没有看到它的首片：留在表里了。
    Held,
    /// 还没有看到它的首片，也没有地方暂存它：丢弃。是谁发的不知道。
    Full,
}

/// 暂存过、后来没有转发的分片有多少个（[`Fragmented::take_dropped`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dropped {
    /// 等到了首片，首片是 underlay 端口发的。
    pub ours: usize,
    /// 首片一直没来，或者被更新的数据报挤掉了：是谁发的不知道。
    pub orphaned: usize,
}

#[derive(Debug)]
struct Entry {
    /// 首片的结论：`Some(true)` 是 underlay 端口发的。还没有看到首片时是 `None`。
    ours: Option<bool>,
    /// 这一项是什么时候建的。
    since: Instant,
    /// 等着首片的后续分片。有了结论之后是空的。
    held: Vec<(Piece, Bytes)>,
    /// 有了结论之后：这个数据报已经过去了多少字节的负载（转发的、丢弃的都算）。
    seen: usize,
    /// 末片说的总长；还没有看到末片时是 `None`。
    total: Option<usize>,
}

impl Entry {
    fn count(&mut self, piece: Piece) {
        self.seen += piece.len;
        if piece.total.is_some() {
            self.total = piece.total;
        }
    }

    /// 这个数据报的分片都过去了。重复的分片会让它提前算作发完：之后的分片重新等首片，等不到就丢，不会多转发什么。
    fn complete(&self) -> bool {
        self.total.is_some_and(|total| self.seen >= total)
    }
}

/// 出站 UDP 分片的结论表。
#[derive(Debug, Default)]
pub struct Fragmented {
    entries: HashMap<Key, Entry>,
    /// 表里的数据报，按建的先后，每个正好一项。
    order: VecDeque<Key>,
    /// 暂存着的分片一共几个。
    held: usize,
    dropped: Dropped,
}

impl Fragmented {
    /// 一个首片到了，`ours` 是它是不是 underlay 端口发的。等着它的后续分片：不是的话放进 `released`（按到达的先后），
    /// 是的话丢弃。
    pub fn first(&mut self, key: Key, piece: Piece, ours: bool, now: Instant, released: &mut Vec<Bytes>) {
        self.expire(now);
        // 同一个标识上一个数据报的结论还在：它没有发完，这是下一个数据报了，从头算。
        if self.entries.get(&key).is_some_and(|entry| entry.ours.is_some()) {
            self.remove(key);
        }
        let entry = self.entry(key, now);
        entry.ours = Some(ours);
        entry.count(piece);
        let waiting = std::mem::take(&mut entry.held);
        for (piece, _) in &waiting {
            entry.count(*piece);
        }
        let complete = entry.complete();
        self.held -= waiting.len();
        if ours {
            self.dropped.ours += waiting.len();
        } else {
            released.extend(waiting.into_iter().map(|(_, frame)| frame));
        }
        if complete {
            self.remove(key);
        }
    }

    /// 一个后续分片到了。返回 [`Later::Held`] 时 `frame` 已经留在表里。
    pub fn later(&mut self, key: Key, piece: Piece, frame: &Bytes, now: Instant) -> Later {
        self.expire(now);
        if let Some(entry) = self.entries.get_mut(&key)
            && let Some(ours) = entry.ours
        {
            entry.count(piece);
            if entry.complete() {
                self.remove(key);
            }
            return if ours { Later::Ours } else { Later::Pass };
        }
        if self.held >= MAX_HELD {
            return Later::Full;
        }
        self.entry(key, now).held.push((piece, frame.clone()));
        self.held += 1;
        Later::Held
    }

    /// 上次调用以来，暂存过的分片里有多少个没有被转发。
    pub fn take_dropped(&mut self) -> Dropped {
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
        self.entries.entry(key).or_insert_with(|| Entry { ours: None, since: now, held: Vec::new(), seen: 0, total: None })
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

    /// 不等到期就忘掉 `key`：它发完了，或者同一个标识的下一个数据报来了。刚发完的那个通常是最新的一项，从后往前找。
    fn remove(&mut self, key: Key) {
        if let Some(at) = self.order.iter().rposition(|listed| *listed == key) {
            self.order.remove(at);
        }
        self.forget(key);
    }

    /// 忘掉 `key`（它在 `order` 里的那一项由调用的一方拿走）。还暂存着等它的分片跟着丢。
    fn forget(&mut self, key: Key) {
        if let Some(entry) = self.entries.remove(&key) {
            self.held -= entry.held.len();
            self.dropped.orphaned += entry.held.len();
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

    /// 一个不是末片的分片，负载 `len` 字节。
    fn piece(len: usize) -> Piece {
        Piece { len, total: None }
    }

    /// 末片：负载 `len` 字节，从 `offset` 开始。
    fn last(offset: usize, len: usize) -> Piece {
        Piece { len, total: Some(offset + len) }
    }

    fn dropped(ours: usize, orphaned: usize) -> Dropped {
        Dropped { ours, orphaned }
    }

    #[test]
    fn later_pieces_follow_what_their_first_piece_was() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        table.first(key(1), piece(1480), true, now, &mut released);
        table.first(key(2), piece(1480), false, now, &mut released);
        assert_eq!(table.later(key(1), piece(1480), &frame(1), now), Later::Ours, "首片是 underlay 端口发的");
        assert_eq!(table.later(key(2), piece(1480), &frame(2), now), Later::Pass, "首片是别的端口发的");
        assert_eq!(
            table.later(Key { destination: Ipv4Addr::new(10, 66, 0, 3), id: 1 }, piece(1480), &frame(3), now),
            Later::Held,
            "发往别处的同一个标识是另一个数据报"
        );
        assert!(released.is_empty());
        assert_eq!((table.len(), table.held(), table.take_dropped()), (3, 1, dropped(0, 0)));
    }

    #[test]
    fn pieces_that_come_before_their_first_piece_wait_for_it() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        assert_eq!(table.later(key(1), piece(1480), &frame(12), now), Later::Held);
        assert_eq!(table.later(key(1), piece(1480), &frame(11), now), Later::Held);
        assert_eq!(table.later(key(2), piece(1480), &frame(21), now), Later::Held);
        assert_eq!(table.held(), 3);

        table.first(key(1), piece(1480), false, now, &mut released);
        assert_eq!(released, [frame(12), frame(11)], "别的端口发的：按到达的先后放行");
        assert_eq!(table.later(key(1), piece(1480), &frame(13), now), Later::Pass, "之后到的不再等");

        released.clear();
        table.first(key(2), piece(1480), true, now, &mut released);
        assert!(released.is_empty(), "underlay 端口发的：等着它的一起丢");
        assert_eq!((table.held(), table.take_dropped(), table.take_dropped()), (0, dropped(1, 0), dropped(0, 0)));
    }

    #[test]
    fn a_verdict_lasts_only_until_its_datagram_has_gone_by() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        // 一个应用的数据报，两片，都过去了：结论不留着。
        table.first(key(7), piece(1480), false, now, &mut released);
        assert_eq!(table.later(key(7), last(1480, 520), &frame(1), now), Later::Pass);
        assert!(table.is_empty(), "发完了就忘掉");

        // 内核紧接着把同一个标识用在 underlay 端口发往同一个地址的数据报上，后续分片先到：它要等自己的首片，
        // 不能沿用上一个数据报的"放行"。
        assert_eq!(table.later(key(7), last(1480, 520), &frame(2), now), Later::Held);
        table.first(key(7), piece(1480), true, now, &mut released);
        assert!(released.is_empty());
        assert_eq!(table.take_dropped(), dropped(1, 0));
        assert!(table.is_empty(), "这一个也发完了：它的结论同样不留给下一个数据报");

        // 反过来也一样：underlay 端口的发完了，同一个标识的应用数据报的后续分片先到，等到首片就放行。
        table.first(key(8), piece(1480), true, now, &mut released);
        assert_eq!(table.later(key(8), last(1480, 520), &frame(3), now), Later::Ours);
        assert_eq!(table.later(key(8), last(1480, 520), &frame(4), now), Later::Held);
        table.first(key(8), piece(1480), false, now, &mut released);
        assert_eq!(released, [frame(4)]);
        assert!(table.is_empty());
    }

    #[test]
    fn a_datagram_is_done_whatever_order_its_pieces_came_in() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        // 三片：末片、中间的、首片。
        assert_eq!(table.later(key(1), last(2960, 100), &frame(3), now), Later::Held);
        assert_eq!(table.later(key(1), piece(1480), &frame(2), now), Later::Held);
        table.first(key(1), piece(1480), false, now, &mut released);
        assert_eq!(released, [frame(3), frame(2)]);
        assert!(table.is_empty() && table.held() == 0);

        // 末片先过去了、中间的还没到：没有发完，结论还在。
        table.first(key(2), piece(1480), false, now, &mut released);
        assert_eq!(table.later(key(2), last(2960, 100), &frame(3), now), Later::Pass);
        assert_eq!(table.len(), 1);
        assert_eq!(table.later(key(2), piece(1480), &frame(2), now), Later::Pass);
        assert!(table.is_empty());
    }

    #[test]
    fn a_piece_whose_first_piece_never_comes_is_dropped_not_forwarded() {
        let (mut table, start, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        assert_eq!(table.later(key(1), piece(1480), &frame(1), start), Later::Held);
        let late = start + KEEP;
        // 过了期限首片才到：先前那一片已经丢了，这个首片照常记下结论。是谁发的那一片，不知道。
        table.first(key(1), piece(1480), false, late, &mut released);
        assert!(released.is_empty());
        assert_eq!((table.held(), table.take_dropped()), (0, dropped(0, 1)));
        assert_eq!(table.later(key(1), piece(1480), &frame(2), late), Later::Pass);
    }

    #[test]
    fn a_verdict_whose_datagram_never_finished_is_replaced_by_the_next_first_piece_and_forgotten_after_a_while() {
        let (mut table, start, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        table.first(key(1), piece(1480), true, start, &mut released);
        // 这个数据报的末片一直没有进网卡，内核把同一个标识用在了下一个数据报上：新的首片说了算。
        let soon = start + KEEP / 2;
        table.first(key(1), piece(1480), false, soon, &mut released);
        assert_eq!(table.later(key(1), piece(1480), &frame(1), soon), Later::Pass);
        table.first(key(1), piece(1480), true, soon, &mut released);
        assert_eq!(table.later(key(1), piece(1480), &frame(1), soon), Later::Ours);
        assert_eq!(table.len(), 1, "同一个标识在表里只有一项");
        // 新的首片来了就从它算起：上一个数据报留下的期限不算数。
        assert_eq!(table.later(key(1), piece(1480), &frame(1), start + KEEP), Later::Ours);
        // 结论到期之后，后续分片又要等首片。
        assert_eq!(table.later(key(1), piece(1480), &frame(1), soon + KEEP), Later::Held);
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn the_table_is_bounded_and_the_oldest_gives_way() {
        let (mut table, now, mut released) = (Fragmented::default(), Instant::now(), Vec::new());
        for id in 0..MAX_HELD {
            assert_eq!(table.later(key(u16::try_from(id).unwrap()), piece(1480), &frame(0), now), Later::Held);
        }
        assert_eq!(table.later(key(9000), piece(1480), &frame(0), now), Later::Full, "没有地方暂存：丢弃，不转发");
        assert_eq!((table.held(), table.len()), (MAX_HELD, MAX_HELD));

        for id in 1000..1000 + MAX_VERDICTS {
            table.first(key(u16::try_from(id).unwrap()), piece(1480), true, now, &mut released);
        }
        assert_eq!(table.len(), MAX_VERDICTS);
        assert_eq!(
            (table.held(), table.take_dropped()),
            (0, dropped(0, MAX_HELD)),
            "最早的那些被挤掉，暂存着等它们的分片跟着丢：它们是谁发的不知道"
        );
        assert_eq!(table.later(key(1000), piece(1480), &frame(0), now), Later::Ours, "留下来的结论还在");
        table.first(key(5000), piece(1480), false, now, &mut released);
        assert_eq!(table.len(), MAX_VERDICTS);
        assert_eq!(table.later(key(1000), piece(1480), &frame(0), now), Later::Held, "被挤掉的那个数据报的分片重新等首片");
        assert!(released.is_empty());
    }
}
