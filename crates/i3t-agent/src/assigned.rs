//! 跟着 controller 定的出口走（[`Internet::assigned`]）：什么时候该看一眼，要不要动。
//!
//! 只在本机打开了 `i3t set exit-control`、节点运行着、和 controller 连着的时候看：这时手上的快照是它刚确认过的。动手在
//! Core（`daemon`）里，和本机的命令走同一条路。现在做不到的记下原因，内容变了马上再看，没变就隔一会儿再试。

use std::sync::Arc;
use std::time::Duration;

use i3t_model::Netmap;
use i3t_model::control::ExitProblem;
use i3t_model::netmap::{ExitAssignment, ExitMode, Internet};
use i3t_proto::NodeId;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::config::{self, Change, Network};
use crate::control::LinkState;
use crate::runtime::Runtime;
use crate::vnet::selectable;

/// 照着 controller 改了一次之后，至少隔这么久才改下一次。每改一次节点都要在进程内重启：controller 来回改的时候，
/// 本机的命令也要插得进来。测试里不等这么久。
pub(crate) const PACE: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(10) };
/// 做不到时第一次隔多久再试。正在解除、正在切换的一直隔这么久。
const FIRST_RETRY: Duration = Duration::from_secs(5);
/// 之后每次翻倍，最长隔这么久。能让它变得做得到的事多半会换一份 netmap（网关上线、给了授权），那时马上就看，不靠这个。
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// 看过之后的结论。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// 不用动：没有定，或者已经照着做了。后一种情况下仍可能有原因让它实际上不通。
    Rest(Option<ExitProblem>),
    /// 照着做要改这几项。
    Change(Vec<Change>),
}

/// controller 定的 `assigned` 和本机现在选的比。`unsettled` 是上一次改出口还没了结的事。
pub(crate) fn judge(assigned: ExitAssignment, network: &Network, map: &Netmap, unsettled: Option<ExitProblem>) -> Verdict {
    let mode = match assigned.mode {
        ExitMode::Full => config::ExitMode::Full,
        ExitMode::Subnets => config::ExitMode::Subnets,
        ExitMode::Unknown => return Verdict::Rest(Some(ExitProblem::Unsupported)),
    };
    let Some(gateway) = assigned.gateway else {
        return if network.exit_node.is_none() { Verdict::Rest(unsettled) } else { Verdict::Change(vec![Change::ExitNode(None)]) };
    };
    if network.exit_node != Some(gateway) || network.exit_mode != mode {
        return Verdict::Change(vec![Change::ExitMode(mode), Change::ExitNode(Some(gateway))]);
    }
    // 选着的网关丢了授权或最后一条内网范围时，保留已有保护，只报告原因。
    let lost = || selectable(map, gateway, Some(gateway)).err().map(|obstacle| obstacle.problem());
    if let Some(problem) = unsettled.or_else(lost) {
        return Verdict::Rest(Some(problem));
    }
    let empty = mode == config::ExitMode::Subnets && map.exit_subnets(gateway).is_empty() && map.exit_domains(gateway).is_empty();
    Verdict::Rest(empty.then_some(ExitProblem::NoSubnets))
}

/// 会改变结论的那些内容。它们没变，也没到重试的时候，就不用看。
#[derive(PartialEq, Eq)]
struct Offer {
    internet: Internet,
    candidates: Vec<NodeId>,
    /// 本机是不是公司网关。
    serving: bool,
}

impl Offer {
    fn of(map: &Netmap) -> Self {
        Self {
            internet: map.internet.clone(),
            candidates: map.exit_candidates().collect(),
            serving: map.me.exit.as_ref().is_some_and(|role| role.internet_interface.is_some()),
        }
    }
}

/// 什么时候该看一眼。一次运行一个。
pub(crate) struct Follower {
    netmap: watch::Receiver<Arc<Netmap>>,
    /// 静态模式下没有 controller，netmap 就是本机的人写的那一份。
    link: Option<watch::Receiver<LinkState>>,
    seen: Option<Offer>,
    again: Option<Instant>,
    delay: Duration,
}

impl Follower {
    pub(crate) fn new(runtime: &Runtime) -> Self {
        Self::watching(runtime.netmap.clone(), runtime.link.clone())
    }

    fn watching(netmap: watch::Receiver<Arc<Netmap>>, link: Option<watch::Receiver<LinkState>>) -> Self {
        Self { netmap, link, seen: None, again: None, delay: FIRST_RETRY }
    }

    /// 等到该看一眼的时候。可以随时取消，取消了不会漏。
    pub(crate) async fn due(&mut self) {
        loop {
            // 没连着时手上的是以前的快照，controller 可能已经改了主意：等它确认。
            let online = self.link.as_mut().is_none_or(|link| *link.borrow_and_update() == LinkState::Online);
            if online {
                let offer = Offer::of(&self.netmap.borrow_and_update());
                if self.seen.as_ref() != Some(&offer) {
                    self.seen = Some(offer);
                    self.delay = FIRST_RETRY;
                    self.again = None;
                    return;
                }
            }
            let again = self.again.filter(|_| online);
            let link = async {
                match self.link.as_mut() {
                    Some(link) => link.changed().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                Ok(()) = self.netmap.changed() => {}
                Ok(()) = link => {}
                () = async { match again { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending().await } } => {
                    self.again = None;
                    return;
                }
                // 节点停了，不会再有变化。
                else => std::future::pending().await,
            }
        }
    }

    /// 不管内容变没变，过 `wait` 再看一次。
    pub(crate) fn look_again_in(&mut self, wait: Duration) {
        self.again = Some(Instant::now() + wait);
    }

    /// 看过了。有原因让它没起作用的，隔一会儿再看：内容没变也可能好了（解除完了、别的程序让开了）。
    pub(crate) fn looked(&mut self, problem: Option<ExitProblem>) {
        match problem {
            None => self.again = None,
            Some(ExitProblem::Releasing | ExitProblem::Switching) => self.look_again_in(FIRST_RETRY),
            Some(_) => {
                self.look_again_in(self.delay);
                self.delay = (self.delay * 2).min(LONGEST_RETRY);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::testing::netmap;
    use i3t_model::netmap::{ExitRole, GatewayPolicy};

    fn id(raw: u32) -> NodeId {
        NodeId::new(raw).unwrap()
    }

    /// 授权了 5 和 6，都在线。
    fn granted() -> Netmap {
        let mut map = netmap(1);
        map.peers = [5_u8, 6]
            .into_iter()
            .map(|raw| {
                serde_json::from_value(serde_json::json!({
                    "id": raw, "key": i3t_proto::PublicKey::from_bytes([raw; 32]).to_string(), "name": format!("gw{raw}"),
                    "virtual_ip": format!("10.66.0.{raw}"), "inbound": false, "outbound": false
                }))
                .unwrap()
            })
            .collect();
        map.internet = Internet { revision: 3, tag: "t".into(), gateways: vec![id(5), id(6)], ..Internet::default() };
        map
    }

    fn assign(gateway: Option<u32>, mode: ExitMode) -> ExitAssignment {
        ExitAssignment { gateway: gateway.map(id), mode }
    }

    #[test]
    fn an_assignment_that_is_already_in_effect_changes_nothing() {
        let mut map = granted();
        map.internet.policies.push(GatewayPolicy { gateway: id(5), subnets: vec![], domains: vec!["corp.example".into()] });
        let off = Network::default();
        let on = Network { exit_node: Some(id(5)), exit_mode: config::ExitMode::Subnets, ..Network::default() };
        let rest = Verdict::Rest(None);
        assert_eq!(judge(assign(None, ExitMode::Subnets), &off, &map, None), rest);
        assert_eq!(judge(assign(None, ExitMode::Full), &off, &map, None), rest, "没有网关时方式不起作用");
        assert_eq!(judge(assign(Some(5), ExitMode::Subnets), &on, &map, None), rest);

        assert_eq!(judge(assign(None, ExitMode::Subnets), &on, &map, None), Verdict::Change(vec![Change::ExitNode(None)]));
        let full = vec![Change::ExitMode(config::ExitMode::Full), Change::ExitNode(Some(id(5)))];
        assert_eq!(judge(assign(Some(5), ExitMode::Full), &on, &map, None), Verdict::Change(full), "只差方式也要改");
        let other = vec![Change::ExitMode(config::ExitMode::Subnets), Change::ExitNode(Some(id(6)))];
        assert_eq!(judge(assign(Some(6), ExitMode::Subnets), &on, &map, None), Verdict::Change(other));
    }

    #[test]
    fn a_selected_subnets_exit_reports_loss_and_recovery_of_its_scope() {
        let mut map = granted();
        let on = Network { exit_node: Some(id(5)), exit_mode: config::ExitMode::Subnets, ..Network::default() };
        let check = |map: &Netmap| judge(assign(Some(5), ExitMode::Subnets), &on, map, None);
        let empty = Verdict::Rest(Some(ExitProblem::NoSubnets));
        map.internet.policies.push(GatewayPolicy { gateway: id(5), subnets: vec!["192.168.42.0/24".parse().unwrap()], domains: vec![] });
        assert_eq!(check(&map), Verdict::Rest(None));
        map.internet.policies[0].subnets.clear();
        assert_eq!(check(&map), empty);
        map.internet.gateways.retain(|gateway| *gateway != id(5));
        assert_eq!(check(&map), Verdict::Rest(Some(ExitProblem::NotGranted)), "撤权优先于范围为空");
        map.internet.gateways.push(id(5));
        assert_eq!(check(&map), empty);
        map.internet.policies[0].domains.push("corp.example".into());
        assert_eq!(check(&map), Verdict::Rest(None), "只有域名也能用");
        map.internet.policies[0].gateway = id(6);
        assert_eq!(check(&map), empty, "别的网关的范围不算");
    }

    #[test]
    fn an_incomplete_or_unknown_assignment_cannot_change_or_release_the_exit() {
        let map = granted();
        let on = Network { exit_node: Some(id(5)), ..Network::default() };
        for wire in [r#"{}"#, r#"{"gateway":6}"#, r#"{"mode":"full"}"#, r#"{"gateway":null,"mode":"per_app"}"#] {
            let offer = serde_json::from_str(wire).unwrap();
            for network in [&on, &Network::default()] {
                assert_eq!(judge(offer, network, &map, None), Verdict::Rest(Some(ExitProblem::Unsupported)), "{wire}");
            }
        }
        let off = serde_json::from_str(r#"{"gateway":null,"mode":"subnets"}"#).unwrap();
        assert_eq!(judge(off, &on, &map, None), Verdict::Change(vec![Change::ExitNode(None)]));
    }

    #[test]
    fn a_selection_that_matches_may_still_not_work_and_says_why() {
        let mut map = granted();
        let on = Network { exit_node: Some(id(5)), ..Network::default() };
        let same = assign(Some(5), ExitMode::Full);
        let releasing = Some(ExitProblem::Releasing);
        assert_eq!(judge(assign(None, ExitMode::Full), &Network::default(), &map, releasing), Verdict::Rest(releasing), "还没解除完");
        map.internet.offline = vec![id(5)];
        assert_eq!(judge(same, &on, &map, None), Verdict::Rest(None), "已经选中的，离线只是提示");
        map.no_vnet = vec![id(5)];
        assert_eq!(judge(same, &on, &map, None), Verdict::Rest(Some(ExitProblem::GatewayNoVnet)));
        map.internet.gateways.clear();
        assert_eq!(judge(same, &on, &map, None), Verdict::Rest(Some(ExitProblem::NotGranted)), "授权没了：锁着，不放开");
        let newer = assign(Some(5), ExitMode::Unknown);
        assert_eq!(judge(newer, &Network::default(), &map, None), Verdict::Rest(Some(ExitProblem::Unsupported)));
    }

    /// `due` 现在就到不到。
    async fn is_due(follower: &mut Follower) -> bool {
        tokio::time::timeout(Duration::from_millis(1), follower.due()).await.is_ok()
    }

    #[tokio::test(start_paused = true)]
    async fn it_looks_when_the_controller_confirms_something_new_and_backs_off_otherwise() {
        let (maps, netmap) = watch::channel(Arc::new(granted()));
        let (states, link) = watch::channel(LinkState::Offline);
        let mut follower = Follower::watching(netmap, Some(link));
        assert!(!is_due(&mut follower).await, "还没连上：手上的是旧的");
        states.send_replace(LinkState::Online);
        assert!(is_due(&mut follower).await);
        assert!(!is_due(&mut follower).await, "看过了");

        let mut map = granted();
        map.version = 9;
        map.peers[0].endpoints.push("192.0.2.1:1".parse().unwrap());
        maps.send_replace(Arc::new(map.clone()));
        assert!(!is_due(&mut follower).await, "和出口无关的变化");
        map.internet.offline.push(id(5));
        maps.send_replace(Arc::new(map.clone()));
        assert!(is_due(&mut follower).await);
        map.me.exit = Some(ExitRole { internet_interface: Some("eth0".into()), ..ExitRole::default() });
        maps.send_replace(Arc::new(map.clone()));
        assert!(is_due(&mut follower).await, "本机成了网关");

        // 做不到：5、10、20、40 秒之后再看，之后一直是 60 秒。
        for wait in [5, 10, 20, 40, 60, 60] {
            follower.looked(Some(ExitProblem::Failed));
            tokio::time::sleep(Duration::from_secs(wait) - Duration::from_millis(10)).await;
            assert!(!is_due(&mut follower).await, "{wait} 秒还没到");
            tokio::time::sleep(Duration::from_millis(10)).await;
            assert!(is_due(&mut follower).await, "{wait} 秒到了");
        }
        // 断开的时候不看，连上了接着看。
        follower.looked(Some(ExitProblem::Releasing));
        states.send_replace(LinkState::Offline);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(!is_due(&mut follower).await);
        states.send_replace(LinkState::Online);
        assert!(is_due(&mut follower).await);
        // 内容变了：不等，间隔从头算。
        follower.looked(Some(ExitProblem::Failed));
        map.internet.offline.clear();
        maps.send_replace(Arc::new(map));
        assert!(is_due(&mut follower).await);
        follower.looked(None);
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert!(!is_due(&mut follower).await, "照着做了就不再看");
        drop((maps, states));
        assert!(!is_due(&mut follower).await, "节点停了");
    }
}
