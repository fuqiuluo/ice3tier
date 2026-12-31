//! 对端的转发身份和候选快照。先同步直连地址与本机中继会话，撤销绑定到旧身份的证据，
//! 再向调度器登记仍有效的任务。候选只在评估窗口、绑定变更或故障时重新枚举。

use std::net::SocketAddr;
use std::time::Instant;

use i3t_model::netmap::RoutingMode;
use i3t_proto::NodeId;

use super::PeerState;
use super::route::{RouteKey, Via, View, relay_in_use};
use crate::estimate::Sampler;
use crate::routing::{Candidate, PathId};

#[derive(Debug)]
pub(super) struct Registry {
    /// 收包表根据所有对端认领的地址和正在使用的地址确定归属。
    pub(super) sources: Vec<SocketAddr>,
    pub(super) active: Option<SocketAddr>,
    pub(super) local: Sampler,
    pub(super) candidates: Vec<Candidate>,
    /// 上次比价时，当前路和备选路分别使用的远端入口连接编号。
    pub(super) comparison: [Option<u64>; 2],
    pub(super) changed: bool,
    /// 已经为这条失效路径找过备选。故障持续期间只在窗口或可用性发生变化时重试。
    unavailable: Option<PathId>,
    /// 无路时，首次有业务需求就重查一次。持续发包不会反复触发重查。
    searching: bool,
    #[cfg(test)]
    pub(super) refreshes: usize,
}

impl Registry {
    pub(super) fn new() -> Self {
        Self {
            sources: Vec::new(),
            active: None,
            local: Sampler::new(),
            candidates: Vec::new(),
            comparison: [None; 2],
            changed: true,
            unavailable: None,
            searching: false,
            #[cfg(test)]
            refreshes: 0,
        }
    }
}

impl PeerState {
    pub(super) fn reset_evidence(&mut self, identity_changed: bool, enabled: bool, now: Instant) {
        self.selector.reset(self.policy_route.path());
        self.probe = Default::default();
        if identity_changed {
            self.quality = super::quality::Review::new(now);
            self.paths.local = Sampler::new();
        } else {
            self.quality.reset_path(now);
        }
        self.quality.enabled = enabled;
        self.quality.compared = self.policy_route != RouteKey::None && self.direct.active().is_some();
        self.standby = Default::default();
        self.paths.changed = true;
    }
}

impl View<'_> {
    /// 返回收包表的地址归属是否有变化。未变化时不分配新的地址数组。
    pub(super) fn sync_bindings(&self, id: NodeId, peer: &mut PeerState) -> bool {
        let paths = &mut peer.paths;
        let direct = self.allow_direct.then_some(&peer.direct);
        let active = direct.and_then(|d| d.active()).map(|(addr, _)| addr);
        let sources = || direct.into_iter().flat_map(|d| d.sources(self.now));
        let claims_changed = paths.active != active || !sources().eq(paths.sources.iter().copied());
        if claims_changed {
            paths.sources.clear();
            paths.sources.extend(sources());
        }
        if paths.active != active {
            paths.active = active;
            paths.changed = true;
            peer.standby = Default::default();
            peer.quality.reset_path(self.now);
            peer.selector.clear();
        }

        let session = self.shared.local_relay.get().and_then(|relay| relay.session_id(id));
        let had_local = paths.local.session().is_some();
        if paths.local.bind(session, active) {
            paths.changed = true;
            peer.probe.rebound(peer.route);
            peer.quality.local_session_changed(self.now);
            if matches!(peer.standby.target(), Some(RouteKey::Relay { via: Via::Local, .. })) {
                peer.standby.cancel();
            }
            if had_local {
                peer.selector.clear();
            }
        }
        // 等待应答时首跳可能已被撤销或同地址重建。先释放旧的预约，再登记这轮需求。
        if let Some(route @ RouteKey::Relay { path, via: Via::Udp(_) | Via::Tcp(_) }) = peer.standby.target()
            && self.route_key(id, peer, PathId::Relays(path)) != Some(route)
        {
            peer.standby.cancel();
            peer.paths.changed = true;
        }
        claims_changed
    }

    pub(super) fn refresh_paths(&self, id: NodeId, peer: &mut PeerState, mode: RoutingMode, window: bool, retry: bool) -> bool {
        let current = peer.selector.current();
        let auto = mode == RoutingMode::DirectFirst;
        let waiting = peer.paths.active.is_some()
            && !matches!(current, Some(PathId::Direct(_)))
            && (peer.direct.is_lan_active() || (auto && !peer.quality.compared));
        let startup = auto && matches!(current, Some(PathId::Relays(_))) && relay_in_use(peer, self.now).is_none();
        let unavailable = current.filter(|&path| !self.alive(id, peer, path));
        let changed = std::mem::replace(&mut peer.paths.unavailable, unavailable) != unavailable;
        // 空快照也能复用。直连和本机会话由 sync_bindings 标脏，其他入口、挂靠及骨干变化由 retry 通知。
        let searching = current.is_none() && peer.slot.is_active(&self.shared.clock);
        let demand = searching && !peer.paths.searching;
        peer.paths.searching = searching;
        let recheck = changed || demand || (retry && (current.is_none() || unavailable.is_some()));
        if window || peer.paths.changed || waiting || startup || recheck {
            #[cfg(test)]
            {
                peer.paths.refreshes += 1;
            }
            self.validate_relay_evidence(id, peer);
            peer.paths.candidates = self.candidates(id, peer);
            peer.paths.changed = false;
            return true;
        }
        false
    }
}
