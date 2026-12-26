//! 现在不能选、不能换公司出口的原因。
//!
//! 本机的命令和 controller 定的出口走同一套检查：命令把说明给人看，controller 定的那一份记下代号报回去。
//! 代号跟着错误从检查的地方带出来，别处不再判断一遍。

use std::borrow::Cow;

use i3t_model::Netmap;
use i3t_model::control::ExitProblem;
use i3t_proto::NodeId;

use crate::config::InvalidConfig;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub(crate) struct Obstacle {
    problem: ExitProblem,
    message: Cow<'static, str>,
}

impl Obstacle {
    pub(crate) fn new(problem: ExitProblem, message: impl Into<Cow<'static, str>>) -> Self {
        Self { problem, message: message.into() }
    }

    pub(crate) fn problem(&self) -> ExitProblem {
        self.problem
    }

    /// 一个错误里说的是哪一种。没有带着代号的（系统命令失败、写不进文件……）都是 [`ExitProblem::Failed`]，详情在日志里。
    pub(crate) fn problem_of(error: &anyhow::Error) -> ExitProblem {
        let found = error.chain().find_map(|cause| {
            let obstacle = cause.downcast_ref::<Self>();
            obstacle.or_else(|| cause.downcast_ref::<InvalidConfig>()?.obstacle.as_ref())
        });
        found.map_or(ExitProblem::Failed, |obstacle| obstacle.problem)
    }
}

/// 现在能不能选 `gateway`。`current` 是已经选着的那个：离线只是 controller 的提示，已经选中的不受影响；
/// 新选一个离线的网关会让本机马上断网，先拦下。
pub(crate) fn selectable(map: &Netmap, gateway: NodeId, current: Option<NodeId>) -> Result<(), Obstacle> {
    if !map.exit_candidates().any(|candidate| candidate == gateway) {
        let granted = map.internet.gateways.contains(&gateway) && map.no_vnet.contains(&gateway);
        let problem = if granted { ExitProblem::GatewayNoVnet } else { ExitProblem::NotGranted };
        return Err(Obstacle::new(problem, format!("exit-node {gateway} is not an available authorized gateway")));
    }
    if map.exit_offline(gateway) && current != Some(gateway) {
        return Err(Obstacle::new(ExitProblem::GatewayOffline, format!("exit-node {gateway} is offline")));
    }
    Ok(())
}
