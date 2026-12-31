//! 到一个对端的候选路径快照，和收包表要用的直连来源地址。
//!
//! 候选只在 [`Inputs`] 里的某一项变了、或者有一条暂停的路到期时重新枚举；只是证据有了更新时，留着候选重新评估。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Instant;

use i3t_proto::NodeId;

use super::PeerState;
use super::ledger::Ledger;
use super::route::View;
use crate::RelaySessionId;
use crate::identity::LinkId;
use crate::routing::{Candidate, PathId};

/// 决定候选有哪些、现在的路还能不能走的全部输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Inputs {
    /// 全体对端共用的：入口会话、骨干、relay 的状态、netmap、上联网络。
    topology: u64,
    /// 第几个评估窗口。延迟、负载这些连续变化的量只在窗口开始时重新读。
    window: u64,
    direct: Option<LinkId>,
    lan: bool,
    local: Option<RelaySessionId>,
    /// 暂停名单的版本。
    holds: u64,
    /// 哪些 relay 说过对端没挂在它上面，第几版。
    refusals: u64,
    /// 选着的路不能走了的话，是哪一条。
    dead: Option<PathId>,
    /// 没有路可走，又有业务在等。
    starved: bool,
}

#[derive(Debug, Default)]
pub(super) struct Registry {
    /// 收包表根据所有对端认领的地址和正在使用的地址确定归属。
    pub(super) sources: Vec<SocketAddr>,
    pub(super) active: Option<SocketAddr>,
    pub(super) candidates: Vec<Candidate>,
    /// 每条候选从什么时候起一直是候选。首跳之后的中继重启、骨干断开，本节点看不到会话换了编号，只看到路有一阵不是候选。
    present: HashMap<PathId, Instant>,
    built: Option<Inputs>,
    /// 到这时候有一条暂停的路可以重新考虑。
    valid_until: Option<Instant>,
    /// 第几次枚举。
    generation: u64,
    /// 候选上的质量是按第几版账本写的。
    assessed: u64,
}

impl Registry {
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// 候选上的证据是按 `ledger` 现在这一版写的。
    pub(super) fn is_current(&self, ledger: &Ledger) -> bool {
        self.assessed == ledger.revision()
    }

    /// `path` 从什么时候起一直是候选。更早的测量说的是断开以前的那条链，不能再用。
    pub(super) fn present_since(&self, path: PathId) -> Option<Instant> {
        self.present.get(&path).copied()
    }
}

impl View<'_> {
    /// 返回收包表的地址归属是否有变化。未变化时不分配新的地址数组。
    pub(super) fn sync_bindings(&self, peer: &mut PeerState) -> bool {
        let paths = &mut peer.paths;
        let direct = self.allow_direct.then_some(&peer.direct);
        let active = direct.and_then(|d| d.active()).map(|(addr, _)| addr);
        let sources = || direct.into_iter().flat_map(|d| d.sources(self.now));
        if paths.active == active && sources().eq(paths.sources.iter().copied()) {
            return false;
        }
        paths.sources.clear();
        paths.sources.extend(sources());
        paths.active = active;
        true
    }

    /// 让候选跟上此刻的情况。返回要不要重新决定走哪条路。
    pub(super) fn refresh_paths(&self, id: NodeId, peer: &mut PeerState) -> bool {
        let current = peer.selector.current();
        let inputs = Inputs {
            topology: self.topology,
            window: self.window,
            direct: peer.direct.link().filter(|_| self.allow_direct),
            lan: peer.direct.is_lan_active(),
            local: self.shared.local_relay.get().and_then(|relay| relay.session_id(id)),
            holds: peer.ledger.holds(),
            refusals: peer.refusals,
            dead: current.filter(|&path| !self.alive(id, peer, path)),
            starved: current.is_none() && peer.slot.is_active(&self.shared.clock),
        };
        if peer.paths.built != Some(inputs) || peer.paths.valid_until.is_some_and(|until| self.now >= until) {
            let mut candidates = self.enumerate(id, peer);
            let since = |path| peer.paths.present_since(path).unwrap_or(self.now);
            peer.paths.present = candidates.iter().map(|c| (c.path, since(c.path))).collect();
            self.assess(id, peer, &mut candidates);
            peer.paths.candidates = candidates;
            peer.paths.built = Some(inputs);
            peer.paths.valid_until = peer.ledger.next_resume(self.now);
            peer.paths.generation += 1;
        } else if !peer.paths.is_current(&peer.ledger) {
            let mut candidates = std::mem::take(&mut peer.paths.candidates);
            self.assess(id, peer, &mut candidates);
            peer.paths.candidates = candidates;
        } else {
            return false;
        }
        peer.paths.assessed = peer.ledger.revision();
        true
    }
}
