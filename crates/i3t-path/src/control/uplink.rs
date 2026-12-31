//! 本机的上联网络有没有换。只有这里能下这个结论，别处只比较编号。
//!
//! 两种迹象：本机网卡上的 IP 集合变了；同一个观察者看到的本节点公网 IP 从一个变成了另一个。端口变化不算，
//! 头一次看到只作基线。不同的观察者之间不比较：它们可能在 NAT 的不同出口后面。
//!
//! 误判的代价只是重测一遍，在用的路照常转发。但一个观察者每次都报不同的地址时（出口在变，或者它在乱说），不能让它
//! 使测量永远重来：它刚引起过一次之后的 [`QUIET`] 里，再变只更新基线。

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use i3t_proto::NodeId;

use crate::identity::Uplink;

const QUIET: Duration = Duration::from_secs(120);

/// 谁看到了本节点的公网地址。同一个 relay 的 UDP 和 TCP 可能从不同的出口出去，分开算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Observer {
    Server(SocketAddr),
    RelayUdp(NodeId),
    RelayTcp(NodeId),
}

#[derive(Debug, Default)]
pub(super) struct Tracker {
    current: Uplink,
    local: Option<BTreeSet<IpAddr>>,
    /// 各个观察者在每个地址族里最近看到的公网 IP。
    seen: HashMap<(Observer, bool), IpAddr>,
    /// 最近因为谁看到的地址变了而换过编号。
    blamed: HashMap<Observer, Instant>,
}

impl Tracker {
    pub(super) const fn current(&self) -> Uplink {
        self.current
    }

    /// 本机网卡上此刻的 IP。返回是不是换网了。
    pub(super) fn local(&mut self, addrs: impl IntoIterator<Item = IpAddr>) -> bool {
        let addrs: BTreeSet<IpAddr> = addrs.into_iter().map(|ip| ip.to_canonical()).collect();
        if self.local.as_ref() == Some(&addrs) {
            return false;
        }
        let known = self.local.replace(addrs).is_some();
        if known {
            // 各个观察者接下来看到的都是新网络里的地址，重新作基线，不要为同一次换网反复换编号。
            self.seen.clear();
            self.advance();
        }
        known
    }

    /// `by` 刚看到本节点从 `ip` 发包。返回是不是换网了。
    pub(super) fn observed(&mut self, by: Observer, ip: IpAddr, now: Instant) -> bool {
        let ip = ip.to_canonical();
        let previous = self.seen.insert((by, ip.is_ipv4()), ip);
        if previous.is_none_or(|previous| previous == ip) {
            return false;
        }
        self.blamed.retain(|_, at| now.saturating_duration_since(*at) < QUIET);
        if self.blamed.contains_key(&by) {
            return false;
        }
        self.blamed.insert(by, now);
        self.seen.retain(|&(observer, _), _| observer == by);
        self.advance();
        true
    }

    fn advance(&mut self) {
        self.current.0 += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_changed_set_of_local_addresses_is_a_new_uplink_but_the_first_one_is_only_a_baseline() {
        let mut tracker = Tracker::default();
        let start = tracker.current();
        assert!(!tracker.local([ip("192.168.1.2"), ip("10.0.0.2")]));
        assert!(!tracker.local([ip("10.0.0.2"), ip("192.168.1.2"), ip("::ffff:10.0.0.2")]), "顺序和写法不同不算变");
        assert_eq!(tracker.current(), start);
        assert!(tracker.local([ip("10.0.0.2")]));
        assert_ne!(tracker.current(), start);
        assert!(!tracker.local([ip("10.0.0.2")]));
    }

    #[test]
    fn only_the_same_observer_seeing_another_public_address_of_the_same_family_counts() {
        let now = Instant::now();
        let relay = NodeId::new(9).unwrap();
        let server = Observer::Server("192.0.2.1:3478".parse().unwrap());
        let mut tracker = Tracker::default();
        let mut saw = |by, addr: &str| tracker.observed(by, ip(addr), now);
        assert!(!saw(server, "198.51.100.1"));
        assert!(!saw(server, "2001:db8::1"), "另一个地址族");
        assert!(!saw(Observer::RelayUdp(relay), "198.51.100.7"), "另一个观察者");
        assert!(!saw(Observer::RelayTcp(relay), "198.51.100.8"), "同一个 relay 的 TCP 另算");
        assert!(!saw(server, "::ffff:198.51.100.1"));

        assert!(saw(Observer::RelayTcp(relay), "203.0.113.8"));
        assert!(!saw(server, "203.0.113.1"), "别的观察者随后看到新地址，还是同一次换网");
        assert!(!saw(Observer::RelayUdp(relay), "203.0.113.7"));
        assert!(saw(server, "203.0.113.2"));
        assert_eq!(tracker.current(), Uplink(2));
    }

    #[test]
    fn an_observer_that_keeps_reporting_new_addresses_cannot_restart_the_measurements_all_the_time() {
        let start = Instant::now();
        let relay = Observer::RelayUdp(NodeId::new(9).unwrap());
        let mut tracker = Tracker::default();
        let changes = (0..120u32).filter(|i| {
            let ip = IpAddr::from([203, 0, 113, u8::try_from(*i).unwrap()]);
            tracker.observed(relay, ip, start + Duration::from_secs(5) * *i)
        });
        assert_eq!(changes.count(), 5, "十分钟里每次应答都变，两分钟最多算一次");
    }
}
