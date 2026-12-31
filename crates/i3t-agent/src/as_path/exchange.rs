//! 上报和接收共用同一条策略。切换到公司出口时立即停用共享，手动表仍供本机诊断。

use std::ffi::OsString;

use i3t_model::control::{AsReport, RelayAsLeg};
use i3t_proto::NodeId;

use crate::runtime::Runtime;

#[derive(Clone, Copy)]
pub(crate) struct Exchange {
    enabled: bool,
}

impl Exchange {
    pub(crate) fn current(runtime: &Runtime) -> Self {
        Self::configured(super::direct_egress(runtime), |name| std::env::var_os(name))
    }

    fn configured(direct: bool, read: impl Fn(&str) -> Option<OsString>) -> Self {
        let enabled = direct && ["I3T_BGP_AUTO", "I3T_AS_SHARE"].iter().all(|key| read(key).is_none_or(|value| value != "0"));
        Self { enabled }
    }

    pub(crate) fn report(self, collect: impl FnOnce() -> Option<Box<AsReport>>) -> Option<Box<AsReport>> {
        self.enabled.then(collect).flatten()
    }

    /// 禁用时仍交付一份空快照，以撤销已收到的采集目标和远端观测。
    pub(crate) fn received(self, version: u64, targets: Vec<NodeId>, legs: Vec<RelayAsLeg>) -> (u64, Vec<NodeId>, Vec<RelayAsLeg>) {
        if self.enabled { (version, targets, legs) } else { Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use i3t_model::control::{AsSegment, AsSource};

    use super::*;

    #[test]
    fn opting_out_suppresses_reports_and_replaces_remote_data_with_an_empty_snapshot() {
        let to = NodeId::new(2).unwrap();
        let leg = RelayAsLeg {
            relay: NodeId::new(3).unwrap(),
            path: AsSegment { to, kind: AsSource::Bgp, asns: vec![64496], age_secs: 1 },
            report_age_secs: 0,
        };
        let incoming = |exchange: Exchange| exchange.received(7, vec![to], vec![leg.clone()]);
        for (direct, disabled) in [(true, "I3T_AS_SHARE"), (true, "I3T_BGP_AUTO"), (false, "")] {
            let exchange = Exchange::configured(direct, |key| (key == disabled).then(|| "0".into()));
            assert!(exchange.report(|| panic!("禁用时不应收集共享信息")).is_none());
            assert_eq!(incoming(exchange), (0, vec![], vec![]));
        }
        // 只关闭本机 ICMP 时，仍可收发中继段。
        for disabled in ["", "I3T_TRACEROUTE"] {
            let exchange = Exchange::configured(true, |key| (key == disabled).then(|| "0".into()));
            assert!(exchange.report(|| Some(Box::default())).is_some());
            assert_eq!(incoming(exchange), (7, vec![to], vec![leg.clone()]));
        }
    }
}
