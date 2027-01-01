//! 节点侧保存的骨干延迟矩阵（记录各 relay 最新矩阵行）。帧格式与传输协议见 [`i3t_proto::backbone`]。
//!
//! 本模块仅负责存储与查询；来源会话校验与签名验证由控制任务在写入前完成。
//! 每行均记录接收时间戳并设有效期，因此停止发布的 relay 会在超时后自动从矩阵中失效，
//! 经由其的多级路径也将不再进入候选集。
//!
//! 矩阵行由各 relay 自行上报，签名仅证明发布者身份而不保证数值真实。因此骨干链路须经两端矩阵行共同确认可达方视为有效，
//! 链路质量取两侧测量值中的较差者：恶意 relay 虽可虚报极优质量，但无法篡改对端矩阵行，
//! 因而无法通过虚报低代价诱导多级流量；在其下线后即使有人重放其最后一行，其他 relay 的矩阵行亦已标记其不可达。
//!
//! 这里也记着骨干的每一段从哪一代起没有断过（[`Matrix::unbroken`]）。断开、过期、relay 说自己下线、说它到不了下一段，
//! 都在得知的那一刻记下来；等到重新算候选时再去比较，中间断过又恢复的就看不出来了。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use i3t_proto::NodeId;
use i3t_proto::backbone::{LinkQuality, RelayState, Row};

use crate::identity::Generation;
use crate::timing::ESTIMATE_TTL;

#[derive(Debug)]
struct Stored {
    row: Row,
    /// 原样的帧（带着主人的签名）。本节点是 relay 时要把它传给自己的会话。
    frame: Bytes,
    received: Instant,
    /// 这一行说通着的每一段，和它从哪一代起一直通着，按编号排。
    up: Vec<(NodeId, Generation)>,
}

/// 手上的矩阵。
#[derive(Debug, Default)]
pub(crate) struct Matrix {
    rows: HashMap<NodeId, Stored>,
    /// 每个 relay 最近一次下线是第几代。
    drained: HashMap<NodeId, Generation>,
    /// 通着的段或者 relay 的状态变过几次。
    revision: u64,
}

impl Matrix {
    /// 通着的段、relay 的状态、哪一段中断过，只要有变化就变。
    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    fn fresh(&self, origin: NodeId, now: Instant) -> Option<&Stored> {
        self.rows.get(&origin).filter(|stored| now.saturating_duration_since(stored.received) < ESTIMATE_TTL)
    }

    /// 检查 `origin` 的矩阵行序号是否更新于本地缓存；若非更新则无需验签（重放旧行无法覆盖新行）。
    pub(crate) fn is_news(&self, origin: NodeId, seq: u64, now: Instant) -> bool {
        self.fresh(origin, now).is_none_or(|stored| seq > stored.row.seq)
    }

    /// 放进一行已经验过签名的。返回这个 relay 的状态是不是变了（包括头一次知道它不是正常服务的状态）。
    pub(crate) fn insert(&mut self, row: Row, frame: Bytes, now: Instant) -> bool {
        let changed = self.state(row.origin, now) != row.state;
        // 手上那一行过期了的话，中间断没断过就不知道了，都当作断过。
        let held = self.fresh(row.origin, now).map_or(&[][..], |stored| &stored.up[..]);
        let since = |relay| held.iter().find(|(up, _)| *up == relay).map_or_else(Generation::next, |(_, since)| *since);
        let mut up: Vec<_> = row.links.iter().filter(|link| link.quality.is_some()).map(|link| (link.relay, since(link.relay))).collect();
        up.sort_unstable_by_key(|(relay, _)| *relay);
        self.revision += u64::from(changed || up != held);
        if row.state == RelayState::Draining {
            self.drain(row.origin);
        }
        self.rows.insert(row.origin, Stored { row, frame, received: now, up });
        changed
    }

    /// `from` 说它现在到不了 `to`。两个相同时说的是它不转发任何多级路径。行里写的还是通着，也要当作断过。
    pub(crate) fn interrupt(&mut self, from: NodeId, to: NodeId) {
        let Some(stored) = self.rows.get_mut(&from) else { return };
        for (_, since) in stored.up.iter_mut().filter(|(relay, _)| to == from || *relay == to) {
            *since = Generation::next();
        }
        self.revision += 1;
    }

    /// `relay` 说自己要下线：等它回来，经它的每条路都要重新测。别的 relay 的从行里看得到，本节点自己的要另外告诉。
    pub(crate) fn drain(&mut self, relay: NodeId) {
        self.drained.insert(relay, Generation::next());
        self.revision += 1;
    }

    /// 依次经过 `relays` 的这一串从哪一代起没有断过。有哪一段现在不通就是 `None`；只有一个 relay 时没有骨干可断。
    pub(crate) fn unbroken(&self, relays: &[NodeId], now: Instant) -> Option<Generation> {
        let up = |from: NodeId, to: NodeId| Some(self.fresh(from, now)?.up.iter().find(|(relay, _)| *relay == to)?.1);
        let mut since = relays.iter().filter_map(|relay| self.drained.get(relay).copied()).max().unwrap_or_default();
        for pair in relays.windows(2) {
            since = since.max(up(pair[0], pair[1])?).max(up(pair[1], pair[0])?);
        }
        Some(since)
    }

    /// 扔掉过期的行。
    pub(crate) fn expire(&mut self, now: Instant) {
        let held = self.rows.len();
        self.rows.retain(|_, stored| now.saturating_duration_since(stored.received) < ESTIMATE_TTL);
        self.revision += u64::from(self.rows.len() != held);
    }

    /// `row` 里有没有一段是它的主人手上那一行（还没有过期的）里断着、现在通了的。手上没有它的行时，列着的通的都算。
    pub(crate) fn brings_up_links(&self, row: &Row, now: Instant) -> bool {
        let held: Vec<NodeId> = self.reported_from(row.origin, now).map(|(relay, _)| relay).collect();
        row.links.iter().any(|link| link.quality.is_some() && !held.contains(&link.relay))
    }

    /// 返回从 `from` 出发可达的相邻 relay 及链路质量。须两端矩阵行均未过期且互报可达，
    /// 质量取两侧测量值中的较差者（见模块文档）。
    pub(crate) fn links_from(&self, from: NodeId, now: Instant) -> impl Iterator<Item = (NodeId, LinkQuality)> + '_ {
        self.reported_from(from, now).filter_map(move |(to, forward)| {
            let back = self.reported_from(to, now).find(|(relay, _)| *relay == from)?.1;
            Some((to, worse(forward, back)))
        })
    }

    /// 返回 `from` 自身矩阵行中上报为可达的相邻 relay。
    fn reported_from(&self, from: NodeId, now: Instant) -> impl Iterator<Item = (NodeId, LinkQuality)> + '_ {
        let links = self.fresh(from, now).map_or(&[][..], |stored| &stored.row.links[..]);
        links.iter().filter_map(|link| Some((link.relay, link.quality?)))
    }

    /// `relay` 现在的状态。没有它的行时当作正常：没有听说它有事。
    pub(crate) fn state(&self, relay: NodeId, now: Instant) -> RelayState {
        self.fresh(relay, now).map_or(RelayState::Serving, |stored| stored.row.state)
    }

    /// `relay` 的行是多久之前收到的。没有它的行时是 `None`。
    pub(crate) fn age(&self, relay: NodeId, now: Instant) -> Option<Duration> {
        self.fresh(relay, now).map(|stored| now.saturating_duration_since(stored.received))
    }

    /// `relay` 上报的带宽占用百分比。没有它的行时是 0。
    pub(crate) fn load_percent(&self, relay: NodeId, now: Instant) -> u8 {
        self.fresh(relay, now).map_or(0, |stored| stored.row.load_percent)
    }

    /// 还没有过期的行，以及它们是多久之前收到的。
    pub(crate) fn rows(&self, now: Instant) -> impl Iterator<Item = (&Row, Duration)> + '_ {
        self.rows.values().filter_map(move |stored| {
            let age = now.saturating_duration_since(stored.received);
            (age < ESTIMATE_TTL).then_some((&stored.row, age))
        })
    }

    /// 还没有过期的行原样的帧。
    pub(crate) fn frames(&self, now: Instant) -> impl Iterator<Item = &Bytes> + '_ {
        self.rows.values().filter(move |stored| now.saturating_duration_since(stored.received) < ESTIMATE_TTL).map(|stored| &stored.frame)
    }

    /// 只留 `keep` 认的 relay 的行：netmap 里已经没有的 relay 不再留着。它回来时要重新建会话、重新发行，都是新的一代。
    pub(crate) fn retain(&mut self, keep: impl Fn(NodeId) -> bool) {
        self.rows.retain(|origin, _| keep(*origin));
        self.drained.retain(|relay, _| keep(*relay));
        self.revision += 1;
    }
}

/// 两个测量值里每一项都取差的。
fn worse(a: LinkQuality, b: LinkQuality) -> LinkQuality {
    LinkQuality {
        rtt_ms: a.rtt_ms.max(b.rtt_ms),
        jitter_ms: a.jitter_ms.max(b.jitter_ms),
        loss_half_percent: a.loss_half_percent.max(b.loss_half_percent),
    }
}

#[cfg(test)]
mod tests {
    use i3t_proto::backbone::Link;

    use super::*;

    fn node(raw: u32) -> NodeId {
        NodeId::new(raw).unwrap()
    }

    fn quality(rtt_ms: u16) -> LinkQuality {
        LinkQuality { rtt_ms, jitter_ms: 1, loss_half_percent: 0 }
    }

    fn row(origin: u32, seq: u64, state: RelayState, links: &[(u32, Option<u16>)]) -> Row {
        let links = links.iter().map(|&(relay, rtt)| Link { relay: node(relay), quality: rtt.map(quality) }).collect();
        Row { origin: node(origin), seq, state, load_percent: 30, links }
    }

    impl Matrix {
        fn link(&self, from: NodeId, to: NodeId, now: Instant) -> Option<LinkQuality> {
            self.links_from(from, now).find(|(relay, _)| *relay == to).map(|(_, quality)| quality)
        }
    }

    fn insert(matrix: &mut Matrix, row: Row, now: Instant) -> bool {
        let frame = Bytes::from(row.to_bytes(&[0; 64]));
        matrix.insert(row, frame, now)
    }

    #[test]
    fn a_link_counts_only_when_the_rows_at_both_ends_report_it() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        insert(&mut matrix, row(8, 1, RelayState::Serving, &[(9, Some(140)), (7, None), (6, Some(20))]), now);
        assert_eq!(matrix.link(node(8), node(9), now), None, "9 的行还没有收到：只有 8 自己这么说");
        insert(&mut matrix, row(9, 1, RelayState::Serving, &[(8, Some(150))]), now);
        insert(&mut matrix, row(7, 1, RelayState::Serving, &[(8, Some(10))]), now);
        insert(&mut matrix, row(6, 1, RelayState::Serving, &[]), now);
        assert_eq!(matrix.link(node(8), node(9), now), Some(quality(150)), "两头测的取差的那个");
        assert_eq!(matrix.link(node(9), node(8), now), Some(quality(150)));
        assert_eq!(matrix.link(node(8), node(7), now), None, "8 的行里写着连不上");
        assert_eq!(matrix.link(node(7), node(8), now), None, "另一头说连不上，这一头说连得上也不算");
        assert_eq!(matrix.link(node(8), node(6), now), None, "6 的行里没有列 8");
        assert_eq!(matrix.links_from(node(8), now).collect::<Vec<_>>(), [(node(9), quality(150))]);
        assert_eq!(matrix.load_percent(node(8), now), 30);
        assert_eq!(matrix.load_percent(node(5), now), 0);
    }

    #[test]
    fn a_relay_cannot_make_its_own_links_look_better_than_its_neighbours_measured_them() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        // 恶意的 relay 6 说它到谁都是 1ms、不丢包；8 和 9 测到的它是 200ms、丢一成。
        insert(&mut matrix, row(6, 1, RelayState::Serving, &[(8, Some(1)), (9, Some(1))]), now);
        let lossy = |rtt_ms| LinkQuality { rtt_ms, jitter_ms: 30, loss_half_percent: 20 };
        let honest = |origin| {
            let links = vec![Link { relay: node(6), quality: Some(lossy(200)) }];
            Row { origin: node(origin), seq: 1, state: RelayState::Serving, load_percent: 0, links }
        };
        for origin in [8, 9] {
            let row = honest(origin);
            let frame = Bytes::from(row.to_bytes(&[0; 64]));
            matrix.insert(row, frame, now);
        }
        assert_eq!(matrix.link(node(6), node(8), now), Some(lossy(200)));
        assert_eq!(matrix.link(node(8), node(6), now), Some(lossy(200)));
    }

    #[test]
    fn only_a_newer_row_replaces_the_one_held() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        assert!(matrix.is_news(node(8), 5, now), "头一行总是新的");
        insert(&mut matrix, row(8, 5, RelayState::Serving, &[(9, Some(140))]), now);
        assert!(!matrix.is_news(node(8), 5, now), "同一行再来一遍");
        assert!(!matrix.is_news(node(8), 4, now), "重放的旧行");
        assert!(matrix.is_news(node(8), 6, now));
        assert!(matrix.is_news(node(9), 1, now), "别的 relay 各算各的");
    }

    #[test]
    fn a_row_that_reports_a_link_back_up_is_told_apart_from_one_that_only_repeats_or_loses_links() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        let first = row(8, 1, RelayState::Serving, &[(9, Some(140)), (7, None)]);
        assert!(matrix.brings_up_links(&first, now), "头一行：通的都算");
        insert(&mut matrix, first, now);
        assert!(!matrix.brings_up_links(&row(8, 2, RelayState::Serving, &[(9, Some(150)), (7, None)]), now), "还是那几段");
        assert!(!matrix.brings_up_links(&row(8, 2, RelayState::Serving, &[(9, None), (7, None)]), now), "只是断了一段");
        insert(&mut matrix, row(8, 2, RelayState::Serving, &[(9, None), (7, None)]), now);
        assert!(matrix.brings_up_links(&row(8, 3, RelayState::Serving, &[(9, Some(140)), (7, None)]), now), "断着的那段又通了");
        assert!(matrix.brings_up_links(&row(8, 3, RelayState::Serving, &[(9, None), (7, Some(10))]), now));
    }

    #[test]
    fn a_state_change_is_reported_once() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        assert_eq!(matrix.state(node(8), now), RelayState::Serving, "没有听说过的 relay 当作正常");
        assert!(!insert(&mut matrix, row(8, 1, RelayState::Serving, &[]), now));
        assert!(insert(&mut matrix, row(8, 2, RelayState::Draining, &[]), now), "变成即将下线");
        assert!(!insert(&mut matrix, row(8, 3, RelayState::Draining, &[]), now), "还是即将下线，不算变化");
        assert_eq!(matrix.state(node(8), now), RelayState::Draining);
        assert!(insert(&mut matrix, row(8, 4, RelayState::Serving, &[]), now), "它回来了");
        assert!(insert(&mut matrix, row(9, 1, RelayState::Overloaded, &[]), now), "头一行就是过载");
    }

    #[test]
    fn rows_expire_and_then_any_sequence_number_is_news_again() {
        let start = Instant::now();
        let mut matrix = Matrix::default();
        insert(&mut matrix, row(8, 100, RelayState::Draining, &[(9, Some(140))]), start);
        insert(&mut matrix, row(9, 100, RelayState::Serving, &[(8, Some(140))]), start + ESTIMATE_TTL / 2);
        let later = start + ESTIMATE_TTL;
        assert_eq!(matrix.link(node(8), node(9), later - Duration::from_millis(1)), Some(quality(140)));
        assert_eq!(matrix.link(node(8), node(9), later), None, "过期作废：9 的行还新鲜，但 8 的过期了");
        assert_eq!(matrix.state(node(8), later), RelayState::Serving, "过期的通知也不再算数");
        assert_eq!((matrix.rows(later).count(), matrix.frames(later).count()), (1, 1), "只剩 9 的那一行");
        assert!(matrix.is_news(node(8), 1, later), "relay 重启之后时钟往回跳了也不会一直被拒绝");
    }

    #[test]
    fn rows_of_relays_that_left_the_netmap_are_dropped() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        insert(&mut matrix, row(8, 1, RelayState::Serving, &[]), now);
        insert(&mut matrix, row(9, 1, RelayState::Serving, &[]), now);
        assert_eq!(matrix.frames(now).count(), 2);
        matrix.retain(|relay| relay == node(9));
        assert_eq!(matrix.rows(now).map(|(row, _)| row.origin).collect::<Vec<_>>(), [node(9)]);
    }

    /// 一段骨干两头都说通着才有，从较晚的那一头算起。同样的行再来一遍不算中断，断开之后再通就是新的一代。
    #[test]
    fn a_chain_lasts_until_any_of_its_segments_is_interrupted() {
        let now = Instant::now();
        let mut matrix = Matrix::default();
        let mut seq = 0;
        let mut tell = |matrix: &mut Matrix, origin: u32, state, links: &[(u32, Option<u16>)], at| {
            seq += 1;
            insert(matrix, row(origin, seq, state, links), at);
        };
        let path = [8, 9].map(node);
        assert_eq!(matrix.unbroken(&path[..1], now), Some(Generation::default()), "只有一个 relay，没有骨干可断");
        tell(&mut matrix, 8, RelayState::Serving, &[(9, Some(140)), (7, Some(10))], now);
        assert_eq!(matrix.unbroken(&path, now), None, "另一头还没有说");
        tell(&mut matrix, 9, RelayState::Serving, &[(8, Some(140))], now);
        let first = matrix.unbroken(&path, now).unwrap();
        assert_eq!(matrix.unbroken(&[9, 8].map(node), now), Some(first), "两个方向是同一段");

        let held = matrix.revision();
        tell(&mut matrix, 8, RelayState::Overloaded, &[(7, Some(20)), (9, Some(150))], now);
        assert_ne!(matrix.revision(), held, "过载了");
        assert_eq!(matrix.unbroken(&path, now), Some(first), "延迟、次序、过载都不是中断");
        let held = matrix.revision();
        tell(&mut matrix, 8, RelayState::Overloaded, &[(9, Some(150)), (7, Some(20))], now);
        assert_eq!(matrix.revision(), held, "什么都没有变");

        tell(&mut matrix, 9, RelayState::Serving, &[(8, None)], now);
        assert_ne!(matrix.revision(), held);
        assert_eq!(matrix.unbroken(&path, now), None, "一头说断了就是断了");
        tell(&mut matrix, 9, RelayState::Serving, &[(8, Some(140))], now);
        let second = matrix.unbroken(&path, now).unwrap();
        assert!(second > first, "断过一次，哪怕一次都没有人看过它");

        matrix.interrupt(node(8), node(7));
        assert_eq!(matrix.unbroken(&path, now), Some(second), "断的是别的一段");
        matrix.interrupt(node(8), node(9));
        let third = matrix.unbroken(&path, now).unwrap();
        matrix.interrupt(node(9), node(9));
        let fourth = matrix.unbroken(&path, now).unwrap();
        assert!(third > second && fourth > third, "说到不了这一段、说哪里都不转发，都算");

        for state in [RelayState::Draining, RelayState::Serving] {
            tell(&mut matrix, 9, state, &[(8, Some(140))], now);
        }
        let fifth = matrix.unbroken(&path, now).unwrap();
        assert!(fifth > fourth && matrix.unbroken(&path[1..], now) == Some(fifth), "下线过的 relay，经它的单跳也重新算");
        assert_eq!(matrix.unbroken(&path[..1], now), Some(Generation::default()));
    }

    /// 行过期之后再收到新的，中间断没断过不知道，当作断过。
    #[test]
    fn a_segment_whose_row_expired_starts_over() {
        let start = Instant::now();
        let later = start + ESTIMATE_TTL;
        for swept in [false, true] {
            let mut matrix = Matrix::default();
            insert(&mut matrix, row(8, 1, RelayState::Serving, &[(9, Some(140))]), start);
            insert(&mut matrix, row(9, 1, RelayState::Serving, &[(8, Some(140))]), start + Duration::from_secs(1));
            let first = matrix.unbroken(&[8, 9].map(node), start + Duration::from_secs(1)).unwrap();
            assert_eq!(matrix.unbroken(&[8, 9].map(node), later), None);
            let held = matrix.revision();
            if swept {
                matrix.expire(later);
                assert_ne!(matrix.revision(), held, "候选要重新算");
                matrix.expire(later);
                assert_eq!(matrix.revision(), held + 1);
            }
            insert(&mut matrix, row(8, 2, RelayState::Serving, &[(9, Some(140))]), later);
            assert!(matrix.unbroken(&[8, 9].map(node), later).unwrap() > first);
        }
    }
}
