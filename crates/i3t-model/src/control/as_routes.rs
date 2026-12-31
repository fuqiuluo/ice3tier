//! 中继去程 AS 的临时请求与回答。传递的是节点编号和 ASN，不包含公网 IP 或跳点地址。

use i3t_proto::NodeId;
use serde::{Deserialize, Serialize};

pub const MAX_AS_REQUESTS: usize = 64;
pub const MAX_AS_SEGMENTS: usize = 128;
/// 控制连接每 10 秒刷新。连续三轮没有更新就退回本机观测。
pub const AS_ROUTE_TTL_SECS: u16 = 30;
/// 从采集时算起，不因重复上报延长。
pub const AS_SAMPLE_TTL_SECS: u16 = 1800;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsReport {
    pub version: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<AsRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<AsSegment>,
}

/// 一条有机会参加复测的候选链，按去程顺序列出中继。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AsRequest {
    pub peer: NodeId,
    pub relays: Vec<NodeId>,
}

/// 起源 ASN 无法描述经过的网络，不作为中继段交换。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsSource {
    Bgp,
    Trace,
}

/// 发送方由 controller 根据上报连接确定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsSegment {
    pub to: NodeId,
    pub kind: AsSource,
    pub asns: Vec<u32>,
    pub age_secs: u16,
}

impl AsSegment {
    /// 太长的段整体舍弃，不能截断后当成完整的路径。
    #[must_use]
    pub fn valid(&self) -> bool {
        let limit = match self.kind {
            AsSource::Bgp => 255,
            AsSource::Trace => 24,
        };
        self.age_secs < AS_SAMPLE_TTL_SECS
            && (1..=limit).contains(&self.asns.len())
            && self.asns.iter().all(|&asn| !matches!(asn, 0 | 65535 | u32::MAX))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayAsLeg {
    pub relay: NodeId,
    pub path: AsSegment,
    /// 上一次中继上报后又经过了多久。转交不能刷新这份上报的有效期。
    pub report_age_secs: u16,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Report, ToNode};
    use serde_json::json;

    #[test]
    fn reports_distinguish_v8_omission_from_an_empty_update() {
        let old: Report = serde_json::from_value(json!({"flows": 2})).unwrap();
        assert!(old.as_routes.is_none());
        assert!(serde_json::to_value(&old).unwrap().get("as_routes").is_none());
        for routes in [
            json!({"version": 42}),
            json!({
                "version": 42, "requests": [{"peer": 5, "relays": [2, 3]}],
                "paths": [{"to": 4, "kind": "bgp", "asns": [64496, 64496, 65536], "age_secs": 12}]
            }),
        ] {
            let report: Report = serde_json::from_value(json!({"as_routes": routes})).unwrap();
            let wire = serde_json::to_value(&report).unwrap();
            assert_eq!(wire["as_routes"], routes);
            assert_eq!(serde_json::from_value::<Report>(wire).unwrap(), report);
        }
    }

    #[test]
    fn as_routes_round_trip_preserves_direction_and_both_ages() {
        let wire = json!({
            "type": "as_routes", "version": 42, "targets": [3],
            "legs": [{"relay": 2, "report_age_secs": 8,
                      "path": {"to": 5, "kind": "trace", "asns": [64496, 64497], "age_secs": 17}}]
        });
        let update: ToNode = serde_json::from_value(wire.clone()).unwrap();
        assert!(matches!(update, ToNode::AsRoutes { .. }));
        assert_eq!(serde_json::to_value(update).unwrap(), wire);
    }

    #[test]
    fn segments_require_a_fresh_sample_and_a_complete_bounded_as_sequence() {
        for (kind, limit) in [(AsSource::Bgp, 255), (AsSource::Trace, 24)] {
            let mut path = AsSegment { to: NodeId::new(5).unwrap(), kind, asns: vec![65536; limit], age_secs: AS_SAMPLE_TTL_SECS - 1 };
            assert!(path.valid());
            path.asns.push(64496);
            assert!(!path.valid());
            path.asns.clear();
            assert!(!path.valid());
            for reserved in [0, 65535, u32::MAX] {
                path.asns = vec![64496, reserved, 64497];
                assert!(!path.valid());
            }
            path.asns = vec![64496];
            assert!(path.valid());
            path.age_secs = AS_SAMPLE_TTL_SECS;
            assert!(!path.valid());
        }
    }
}
