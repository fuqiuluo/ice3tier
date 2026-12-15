//! 控制器记录与最后一份快照相互校验。先持久化身份、版本和摘要，后写正文，
//! 中途退出或正文被旧副本覆盖时只用本机信息重连，不恢复任何旧授权。
//! 静态模式直接读用户指定的文件，不经过这个缓存。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::Ipv4Addr;

use anyhow::{Context, ensure};
use i3t_model::Netmap;
use i3t_model::netmap::{Internet, Network};
use i3t_proto::{NodeId, PublicKey};
use ring::digest;
use serde::{Deserialize, Serialize};

use super::{CONTROLLER_FILE, ControllerInfo, NETMAP_FILE, StateDir, ensure_not_reparse_or_symlink};

/// 主记录被占用时独立保存最新决定。两份记录按本机写入顺序比较，不能用可能因备份恢复而回退的版本号。
pub(super) const PENDING: &str = "netmap.pending";

#[derive(Serialize, Deserialize)]
struct Registration {
    #[serde(flatten)]
    controller: ControllerInfo,
    #[serde(default)]
    snapshot: Option<Stamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Stamp {
    controller_key: PublicKey,
    node_key: PublicKey,
    id: NodeId,
    name: String,
    virtual_ip: Ipv4Addr,
    network: Network,
    version: u64,
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    exit: ExitStamp,
    /// 过滤了旧授权时另存原始内容的摘要，用于区分同版重发与冲突。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    received: Option<[u8; 32]>,
    /// 本机生效的正文摘要。无摘要表示控制器已明确吊销或拒绝此节点。
    digest: Option<[u8; 32]>,
}

/// 保留已经确认的授权版本，以及当时仍有效的每条关系及其起始版本。
/// 备份中的旧关系不能借另一个人的新授权复活，即使两次变更之间本节点一直离线。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ExitStamp {
    revision: u64,
    digest: Option<[u8; 32]>,
    suspended: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    gateways: BTreeSet<(NodeId, u64)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    clients: BTreeSet<(NodeId, u64)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    policies: BTreeSet<(NodeId, u64)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    blocked: BTreeSet<NodeId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    blocked_clients: BTreeSet<NodeId>,
}

impl ExitStamp {
    /// 控制器给旧库的存量关系统一标 1。升级时只承认本机也持有的同一份旧授权。
    /// 即使普通配置已追过旧版本，也不能把补出的 1 当成管理员重新授权。
    fn migrate(&mut self, old: &Netmap, incoming: &Netmap) {
        self.revision = 1;
        self.digest = incoming.internet_digest();
        if self.suspended || old.version == 0 || old.me.virtual_ip != incoming.me.virtual_ip || old.network.cidr != incoming.network.cidr {
            return;
        }
        let identity = |map: &Netmap, id| map.peer(id).map(|p| (p.key, p.virtual_ip));
        let same_peer = |id| identity(old, id) == identity(incoming, id);
        for &id in &old.internet.gateways {
            if !same_peer(id) {
                continue;
            }
            self.gateways.insert((id, 1));
            if old.exit_managed(id) == incoming.exit_managed(id)
                && old.exit_subnets(id) == incoming.exit_subnets(id)
                && old.exit_domains(id) == incoming.exit_domains(id)
                && old.exit_dns(id, None) == incoming.exit_dns(id, None)
            {
                self.policies.insert((id, 1));
            }
        }
        self.clients.extend(old.internet.clients.iter().copied().filter(|&id| same_peer(id)).map(|id| (id, 1)));
        if old.me.exit == incoming.me.exit && !self.clients.is_empty() {
            self.policies.insert((old.me.id, 1));
        }
    }

    /// 返回是否过滤了内容。过滤后的正文可以离线使用，原始授权不写入 netmap.json。
    fn apply(&mut self, map: &mut Netmap, rollback: bool) -> bool {
        let revision = map.internet.revision;
        let digest = map.internet_digest();
        // 旧协议没有独立版本，只能沿用同一条未发生回退的普通版本序列。
        let stale = revision < self.revision
            || revision == self.revision && (self.suspended || revision != 0 && digest != self.digest)
            || rollback && revision == 0;
        self.blocked.clear();
        self.blocked_clients.clear();
        if stale {
            // 暂停转发，保留上次确认的起点，待可信版本到来后核对连续有效的其他关系。
            self.suspended = true;
            self.blocked.extend(&map.internet.gateways);
            self.blocked_clients.extend(&map.internet.clients);
            if digest.is_none() && map.internet == Internet::default() {
                return false;
            }
            clear_authorization(map);
            return true;
        }

        self.suspended = false;
        self.digest = digest;
        let previous = std::mem::replace(&mut self.revision, revision);
        if revision == 0 {
            return false;
        }

        let policy = &mut map.internet;
        // 成员资格与网关策略分别核验。新策略不能恢复已撤销的成员，新增成员也不能恢复旧策略。
        // 暂时失去转发能力时 since 仍在，设备恢复后可继续使用同一份授权。
        let mut policies = BTreeSet::new();
        let mut retain = |since: &mut BTreeMap<NodeId, u64>, allowed: &mut BTreeSet<(NodeId, u64)>, gateway: Option<NodeId>| {
            let before = since.len();
            since.retain(|&id, &mut start| {
                let gateway = gateway.unwrap_or(id);
                let Some(&scope) = policy.policy_since.get(&gateway) else { return false };
                let member_ok = start > previous || allowed.contains(&(id, start));
                let policy_ok = start > previous || scope > previous || self.policies.contains(&(gateway, scope));
                let keep = (1..=revision).contains(&start) && (1..=revision).contains(&scope) && member_ok && policy_ok;
                if keep {
                    policies.insert((gateway, scope));
                }
                keep
            });
            *allowed = since.iter().map(|(&id, &start)| (id, start)).collect();
            before != since.len()
        };
        let filtered_gateways = retain(&mut policy.gateway_since, &mut self.gateways, None);
        let filtered_clients = retain(&mut policy.client_since, &mut self.clients, Some(map.me.id));
        self.policies = policies;
        self.blocked.extend(policy.gateways.iter().filter(|id| !policy.gateway_since.contains_key(id)));
        self.blocked_clients.extend(policy.clients.iter().filter(|id| !policy.client_since.contains_key(id)));
        if filtered_gateways || filtered_clients || !self.blocked.is_empty() || !self.blocked_clients.is_empty() {
            policy.clients.retain(|id| !self.blocked_clients.contains(id));
            policy.gateways.retain(|id| !self.blocked.contains(id));
            policy.offline.retain(|id| !self.blocked.contains(id));
            policy.dns.retain(|entry| !self.blocked.contains(&entry.gateway));
            policy.policies.retain(|entry| !self.blocked.contains(&entry.gateway));
            policy.policy_since.retain(|&id, &mut scope| self.policies.contains(&(id, scope)));
            return true;
        }
        false
    }
}

/// 按同一份核实过的策略生成内存副本和磁盘正文。准备阶段失败时不能发布未经校验的内容。
pub(crate) struct Snapshot {
    registration: Registration,
    bytes: Vec<u8>,
}

impl Snapshot {
    fn new(
        controller: &ControllerInfo,
        node_key: PublicKey,
        map: &mut Netmap,
        previous: Option<Stamp>,
        first: bool,
    ) -> anyhow::Result<Self> {
        ensure!(map.version != 0, "netmap 版本不能为零");
        let mut bytes = serde_json::to_vec_pretty(map)?;
        let original = sha256(&bytes);
        let (generation, mut exit, rollback) = if let Some(stamp) = previous {
            ensure!(stamp.controller_key == controller.key && stamp.node_key == node_key && map.me.id == stamp.id, "netmap 身份不符");
            let rollback = map.version < stamp.version
                || map.version == stamp.version && (stamp.digest.is_none() || stamp.received.or(stamp.digest) != Some(original));
            ensure!(first || !rollback, "同一连接收到过期或冲突的 netmap");
            if rollback {
                tracing::warn!(
                    previous = stamp.version,
                    version = map.version,
                    "controller 重连后普通组网版本回退或冲突，单独核验公司出口授权"
                );
            }
            (stamp.generation.checked_add(1).context("本机快照序号耗尽")?, stamp.exit, rollback)
        } else {
            (1, ExitStamp::default(), false)
        };
        let filtered = exit.apply(map, rollback);
        let digest = if filtered {
            tracing::warn!(revision = exit.revision, "公司出口授权过期或冲突，已阻止旧授权");
            bytes = serde_json::to_vec_pretty(map)?;
            sha256(&bytes)
        } else {
            original
        };
        let stamp = Stamp {
            controller_key: controller.key,
            node_key,
            id: map.me.id,
            name: map.me.name.clone(),
            virtual_ip: map.me.virtual_ip,
            network: map.network.clone(),
            version: map.version,
            generation,
            exit,
            received: filtered.then_some(original),
            digest: Some(digest),
        };
        Ok(Self { registration: Registration { controller: controller.clone(), snapshot: Some(stamp) }, bytes })
    }

    pub(crate) fn persist(self, state: &StateDir) -> anyhow::Result<()> {
        state.write_registration(&self.registration)?;
        state.write(NETMAP_FILE, &self.bytes)
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut result = [0; 32];
    result.copy_from_slice(digest::digest(&digest::SHA256, bytes).as_ref());
    result
}

impl Stamp {
    /// 版本 0 表示尚未收到可信快照，便于区分“权限未知”和“已收到撤权”。
    fn reconnect(&self, bound: bool) -> anyhow::Result<Netmap> {
        Ok(serde_json::from_value(serde_json::json!({
            "version": if bound && self.digest.is_none() { self.version } else { 0 },
            "network": self.network,
            "me": { "id": self.id, "name": self.name, "virtual_ip": self.virtual_ip },
        }))?)
    }
}

pub(crate) fn clear_authorization(map: &mut Netmap) {
    map.internet = Internet::default();
    if let Some(role) = &mut map.me.exit {
        role.clear_internet();
    }
}

impl StateDir {
    fn registration(&self) -> anyhow::Result<Option<Registration>> {
        let Some(mut record) = self.read_json::<Registration>(CONTROLLER_FILE)? else { return Ok(None) };
        let unsaved = self.unsaved.lock().expect("netmap stamp").clone();
        for pending in self.read_json::<Stamp>(PENDING)?.into_iter().chain(unsaved) {
            if pending.controller_key == record.controller.key
                && record.snapshot.as_ref().is_none_or(|old| {
                    // 主记录刚写完、尚未来得及删除 pending 就断电时，同版本任意一边明确撤权都优先。
                    old.id == pending.id
                        && old.node_key == pending.node_key
                        && (pending.generation, pending.version, pending.digest.is_none())
                            > (old.generation, old.version, old.digest.is_none())
                })
            {
                record.snapshot = Some(pending);
            }
        }
        Ok(Some(record))
    }

    fn write_registration(&self, record: &Registration) -> anyhow::Result<()> {
        if let Err(error) = self.write_json(CONTROLLER_FILE, record) {
            // 主记录不可替换时仍需使旧授权失效。保留重试所需的版本和摘要，不能把失败当成已经确认。
            let backup = self.write_json(PENDING, &record.snapshot);
            *self.unsaved.lock().expect("netmap stamp") = if backup.is_err() { record.snapshot.clone() } else { None };
            backup.context("无法保存最新授权决定")?;
            return Err(error);
        }
        *self.unsaved.lock().expect("netmap stamp") = None;
        self.remove(PENDING)
    }

    /// 读取上次确认的快照。旧版没有绑定凭据，只沿用普通组网，等控制器重新确认公司授权。
    ///
    /// # Errors
    ///
    /// 无法读取注册信息，或旧版缓存损坏且没有重连所需的身份信息。
    pub fn netmap(&self) -> anyhow::Result<Option<Netmap>> {
        let registration = self.registration()?;
        let Some(Registration { controller, snapshot: Some(stamp) }) = registration else {
            let Some(mut map) = self.read_json::<Netmap>(NETMAP_FILE)? else { return Ok(None) };
            clear_authorization(&mut map);
            map.version = 0;
            return Ok(Some(map));
        };
        let path = self.root.join(NETMAP_FILE);
        ensure_not_reparse_or_symlink(&path)?;
        let bound = stamp.controller_key == controller.key && self.key()?.is_some_and(|key| stamp.node_key == key.public());
        if bound
            && let Ok(bytes) = fs::read(&path)
            && stamp.digest == Some(sha256(&bytes))
            && let Ok(map) = serde_json::from_slice::<Netmap>(&bytes)
            && map.version == stamp.version
            && map.me.id == stamp.id
            && map.network == stamp.network
            && map.me.virtual_ip == stamp.virtual_ip
        {
            return Ok(Some(map));
        }
        tracing::warn!("无法确认 netmap 的身份、版本或完整性，等待 controller 重新下发");
        stamp.reconnect(bound).map(Some)
    }

    /// # Errors
    ///
    /// 节点尚未加入网络，或无法写入缓存。
    pub fn save_netmap(&self, netmap: &Netmap) -> anyhow::Result<()> {
        let controller = self.controller()?.context("缺少 controller 身份")?;
        let key = self.key()?.context("缺少节点密钥")?;
        self.prepare_snapshot(&controller, key.public(), &mut netmap.clone(), false)?.persist(self)
    }

    /// 使用新令牌成功加入时建立新的身份绑定。
    pub(crate) fn save_snapshot(&self, controller: &ControllerInfo, node_key: PublicKey, map: &mut Netmap) -> anyhow::Result<()> {
        Snapshot::new(controller, node_key, map, None, true)?.persist(self)
    }

    /// 只有通过身份验证的新连接的首帧可以重新确定普通组网的版本起点。
    /// 同一连接内仍拒绝乱序和同版冲突。ACK 和磁盘上的普通配置保持控制器给出的原版本。
    pub(crate) fn prepare_snapshot(
        &self,
        controller: &ControllerInfo,
        key: PublicKey,
        map: &mut Netmap,
        first: bool,
    ) -> anyhow::Result<Snapshot> {
        let record = self.registration()?;
        if let Some(record) = &record {
            ensure!(controller.key == record.controller.key, "controller 身份已改变");
        }
        let mut previous = record.and_then(|r| r.snapshot);
        if let Some(stamp) = &mut previous
            && stamp.exit.revision == 0
            && map.internet.revision != 0
            && let Some(old) = self.netmap()?
        {
            stamp.exit.migrate(&old, map);
        }
        Snapshot::new(controller, key, map, previous, first)
    }

    pub(crate) fn exit_restore_error(&self, gateway: Option<NodeId>) -> Option<String> {
        let exit = self.registration().ok()??.snapshot?.exit;
        let message = if gateway.is_some_and(|id| exit.blocked.contains(&id)) {
            "公司出口授权版本回退或冲突，已暂停转发".to_owned()
        } else if !exit.blocked_clients.is_empty() {
            format!("公司出口授权版本回退或冲突，已阻止 {} 个客户端转发", exit.blocked_clients.len())
        } else {
            return None;
        };
        Some(format!("{message}。请确认控制器已升级，撤销受影响的授权，待两端确认后重新授权。"))
    }

    /// 明确撤权排除最后一次授权的整个版本。即便控制器重发同一版也不得恢复。
    pub(crate) fn revoke_snapshot(&self) {
        // 即使一份旧正文随后被拷回，也不能恢复之前的授权。两个写入独立尝试。
        if let Ok(Some(mut record)) = self.registration()
            && let Some(stamp) = &mut record.snapshot
        {
            stamp.digest = None;
            stamp.exit.suspended |= stamp.exit.revision != 0;
            stamp.exit.gateways.clear();
            stamp.exit.clients.clear();
            stamp.exit.policies.clear();
            stamp.exit.blocked.clear();
            stamp.exit.blocked_clients.clear();
            if let Err(err) = self.write_registration(&record) {
                tracing::error!("未能写入 netmap 撤权主记录：{err:#}");
            }
        }
        self.discard_snapshot_body();
    }

    /// 持久化失败时只删除正文，保留已写入的新版本和摘要以便重试。
    pub(crate) fn discard_snapshot_body(&self) {
        if let Err(err) = self.remove(NETMAP_FILE) {
            tracing::error!("无法清除旧 netmap：{err:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::testing::netmap;
    use i3t_model::netmap::ExitRole;

    fn cache() -> (tempfile::TempDir, StateDir, ControllerInfo, PublicKey, Netmap) {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let key = state.key_or_generate().unwrap().public();
        let controller = ControllerInfo { address: "control.example:443".to_owned(), key: PublicKey::from_bytes([5; 32]) };
        let mut map = netmap(12);
        map.internet.clients.push(NodeId::new(2).unwrap());
        map.me.exit = Some(ExitRole { internet_interface: Some("en0".to_owned()), ..ExitRole::default() });
        state.save_snapshot(&controller, key, &mut map).unwrap();
        (dir, state, controller, key, map)
    }

    fn check_recovery(state: &StateDir, source: &Netmap) {
        let map = state.netmap().unwrap().unwrap();
        assert_eq!(map.version, 0);
        assert_eq!((map.me.id, map.me.virtual_ip), (source.me.id, source.me.virtual_ip));
        assert_eq!(map.internet, Internet::default());
        assert!(map.me.exit.is_none() && map.peers.is_empty());
    }

    fn grant(version: u64, revision: u64, since: u64) -> Netmap {
        let gateway = NodeId::new(2).unwrap();
        let mut map = netmap(version);
        map.internet.revision = revision;
        map.internet.gateways.push(gateway);
        map.internet.gateway_since.insert(gateway, since);
        map.internet.policy_since.insert(gateway, since);
        map.internet.offline.push(gateway);
        map.internet.dns.push(i3t_model::netmap::GatewayDns { gateway, address: "192.168.0.1".parse().unwrap() });
        map.internet.policies.push(i3t_model::netmap::GatewayPolicy { gateway, subnets: vec![], domains: vec!["corp.example".into()] });
        map
    }

    #[test]
    fn only_authenticated_reconnects_can_reset_the_network_version() {
        let (_dir, state, controller, key, _) = cache();
        for version in [7, 12] {
            let mut map = netmap(version);
            assert!(state.prepare_snapshot(&controller, key, &mut map, false).is_err());
            let other = PublicKey::from_bytes([3; 32]);
            assert!(state.prepare_snapshot(&ControllerInfo { key: other, ..controller.clone() }, key, &mut map, true).is_err());
            assert!(state.prepare_snapshot(&controller, other, &mut map, true).is_err());
            map.me.id = NodeId::new(99).unwrap();
            assert!(state.prepare_snapshot(&controller, key, &mut map, true).is_err());
        }
        assert!(state.prepare_snapshot(&controller, key, &mut netmap(0), true).is_err());
        state.prepare_snapshot(&controller, key, &mut netmap(12), true).unwrap().persist(&state).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), netmap(12));
    }

    #[test]
    fn pending_rollback_beats_the_larger_wire_version_even_after_restart() {
        let (_dir, state, controller, key, _) = cache();
        let mut revoked = netmap(24);
        revoked.internet.revision = 200;
        state.save_netmap(&revoked).unwrap();
        let blocker = state.root.join("controller.json.tmp");
        fs::create_dir(&blocker).unwrap();
        let restored = grant(8, 100, 100);
        let mut applied = restored.clone();
        let snapshot = state.prepare_snapshot(&controller, key, &mut applied, true).unwrap();
        assert_eq!(applied, netmap(8));
        assert!(snapshot.persist(&state).is_err());
        let reopened = StateDir::open(state.path()).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap().version, 0);
        fs::remove_dir(blocker).unwrap();
        reopened.save_netmap(&restored).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), netmap(8));
        assert!(reopened.exit_restore_error(NodeId::new(2)).is_some());
        assert!(!state.root.join(PENDING).exists());
        reopened.save_netmap(&grant(30, 100, 100)).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), netmap(30));
    }

    #[test]
    fn a_new_grant_does_not_renew_a_revoked_peer_while_offline() {
        let (_dir, state, _, _, _) = cache();
        let mut revoked = netmap(15);
        revoked.internet.revision = 200;
        state.save_netmap(&revoked).unwrap();
        // 第一次收到恢复后的配置时，普通版本和授权版本都已超过旧值。
        let other = NodeId::new(3).unwrap();
        let mut restored = grant(16, 300, 100);
        restored.internet.gateways.push(other);
        restored.internet.gateway_since.insert(other, 300);
        restored.internet.policy_since.insert(other, 300);
        state.save_netmap(&restored).unwrap();
        state.save_netmap(&restored).unwrap();
        let accepted = state.netmap().unwrap().unwrap().internet;
        assert_eq!(accepted.gateways, [other]);
        assert_eq!(accepted.gateway_since, BTreeMap::from([(other, 300)]));
        assert!(accepted.offline.is_empty() && accepted.policies.is_empty() && accepted.dns.is_empty());
        let renewed = grant(17, 400, 400);
        state.save_netmap(&renewed).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), renewed);
    }

    #[test]
    fn capability_changes_do_not_break_an_uninterrupted_grant_or_authorize_an_old_policy() {
        let (_dir, state, _, _, _) = cache();
        state.save_netmap(&grant(13, 200, 200)).unwrap();
        let mut unavailable = netmap(14);
        unavailable.internet.revision = 300;
        unavailable.internet.gateway_since = grant(13, 200, 200).internet.gateway_since;
        unavailable.internet.policy_since = unavailable.internet.gateway_since.clone();
        state.save_netmap(&unavailable).unwrap();
        let available = grant(15, 400, 200);
        state.save_netmap(&available).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), available);
        state.save_netmap(&grant(16, 500, 100)).unwrap();
        assert!(state.netmap().unwrap().unwrap().internet.gateways.is_empty());
    }

    #[test]
    fn equal_revision_conflicts_and_missing_or_impossible_grant_starts_are_blocked() {
        for start in [None, Some(0), Some(301)] {
            let (_dir, state, _, _, _) = cache();
            state.save_netmap(&grant(13, 200, 200)).unwrap();
            let mut conflict = grant(14, 200, 200);
            conflict.internet.dns.clear();
            state.save_netmap(&conflict).unwrap();
            assert_eq!(state.netmap().unwrap().unwrap(), netmap(14));
            let mut invalid = grant(15, 300, start.unwrap_or(0));
            if start.is_none() {
                invalid.internet.gateway_since.clear();
            }
            state.save_netmap(&invalid).unwrap();
            assert!(state.netmap().unwrap().unwrap().internet.gateways.is_empty());
        }
    }

    #[test]
    fn an_upgraded_database_cannot_regrant_a_revoked_legacy_relationship() {
        for revoked in [false, true] {
            let (_dir, state, controller, key, _) = cache();
            let mut old = if revoked { netmap(15) } else { grant(15, 0, 0) };
            old.internet.gateway_since.clear();
            old.internet.policy_since.clear();
            state.save_snapshot(&controller, key, &mut old).unwrap();
            let mut record = state.read_json::<serde_json::Value>(CONTROLLER_FILE).unwrap().unwrap();
            let stamp = record["snapshot"].as_object_mut().unwrap();
            stamp.remove("exit");
            stamp.remove("generation");
            state.write_json(CONTROLLER_FILE, &record).unwrap();
            state.save_netmap(&grant(20, 1, 1)).unwrap();
            assert_eq!(state.netmap().unwrap().unwrap().internet.gateways.is_empty(), revoked);
            let renewed = grant(21, 200, 200);
            state.save_netmap(&renewed).unwrap();
            assert_eq!(state.netmap().unwrap().unwrap(), renewed);
        }
    }

    #[test]
    fn membership_and_policy_rollbacks_are_independent() {
        let gateway = NodeId::new(2).unwrap();
        for revoked in [false, true] {
            let (_dir, state, _, _, _) = cache();
            state.save_netmap(&grant(13, 100, 100)).unwrap();
            let mut policy = if revoked { netmap(14) } else { grant(14, 200, 100) };
            policy.internet.revision = 200;
            if !revoked {
                policy.internet.policy_since.insert(gateway, 200);
                policy.internet.policies[0].domains.clear();
            }
            state.save_netmap(&policy).unwrap();
            // 新 DNS 不能恢复已撤权的成员。其他成员的加入也不能恢复已收窄的旧策略。
            let mut restored = grant(15, 300, 100);
            if revoked {
                restored.internet.policy_since.insert(gateway, 300);
                restored.internet.dns.clear();
            }
            state.save_netmap(&restored).unwrap();
            assert!(state.netmap().unwrap().unwrap().internet.gateways.is_empty());
        }
    }

    #[test]
    fn an_unrelated_grant_during_upgrade_preserves_the_other_legacy_member() {
        let (_dir, state, _, _, old) = cache();
        let first = old.internet.clients[0];
        let second = NodeId::new(3).unwrap();
        let mut upgraded = old;
        upgraded.version += 1;
        upgraded.internet.revision = 50;
        upgraded.internet.clients.push(second);
        upgraded.internet.client_since = BTreeMap::from([(first, 1), (second, 50)]);
        upgraded.internet.policy_since.insert(upgraded.me.id, 1);
        state.save_netmap(&upgraded).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), upgraded);
    }

    #[test]
    fn a_legacy_rollback_stays_blocked_until_a_versioned_regrant() {
        let (_dir, state, controller, key, mut old) = cache();
        old.version -= 1;
        state.prepare_snapshot(&controller, key, &mut old.clone(), true).unwrap().persist(&state).unwrap();
        old.version = 100;
        state.save_netmap(&old).unwrap();
        assert!(state.netmap().unwrap().unwrap().internet.clients.is_empty());
        old.version += 1;
        old.internet.revision = 500;
        old.internet.client_since.insert(old.internet.clients[0], 500);
        old.internet.policy_since.insert(old.me.id, 500);
        state.save_netmap(&old).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), old);
    }

    #[test]
    fn policy_changes_during_an_upgrade_do_not_invalidate_continuous_membership() {
        let (_dir, state, controller, key, _) = cache();
        let mut old = grant(15, 0, 0);
        old.internet.gateway_since.clear();
        old.internet.policy_since.clear();
        state.save_snapshot(&controller, key, &mut old).unwrap();
        let mut upgraded = grant(16, 20, 1);
        upgraded.internet.dns.clear();
        upgraded.internet.policy_since.insert(NodeId::new(2).unwrap(), 20);
        state.save_netmap(&upgraded).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), upgraded);
    }

    #[test]
    fn missing_damaged_or_unrelated_maps_reconnect_without_grants() {
        let (_dir, state, controller, key, mut map) = cache();
        assert_eq!(state.netmap().unwrap().unwrap(), map);
        let path = state.root.join(NETMAP_FILE);
        fs::remove_file(&path).unwrap();
        check_recovery(&state, &map);
        fs::write(&path, b"{").unwrap();
        check_recovery(&state, &map);
        let mut other = map.clone();
        other.me.id = NodeId::new(7).unwrap();
        state.write_json(NETMAP_FILE, &other).unwrap();
        check_recovery(&state, &map);
        assert!(state.save_netmap(&other).is_err());
        state.save_snapshot(&controller, PublicKey::from_bytes([3; 32]), &mut map).unwrap();
        check_recovery(&state, &map);
        state.save_snapshot(&controller, key, &mut map).unwrap();
        let mut record = state.read_json::<Registration>(CONTROLLER_FILE).unwrap().unwrap();
        record.controller.key = PublicKey::from_bytes([4; 32]);
        state.write_json(CONTROLLER_FILE, &record).unwrap();
        check_recovery(&state, &map);
    }

    #[test]
    fn stale_grants_do_not_replace_a_persisted_revocation() {
        let (_dir, state, _, _, old) = cache();
        let revoked = netmap(13);
        state.save_netmap(&revoked).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), revoked);
        assert!(state.save_netmap(&old).is_err());
        state.write_json(NETMAP_FILE, &old).unwrap();
        check_recovery(&state, &old);
        assert!(state.save_netmap(&old).is_err());
        let conflict = Netmap { version: 13, ..old.clone() };
        assert!(state.save_netmap(&conflict).is_err());
        state.save_netmap(&revoked).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), revoked);
    }

    #[test]
    fn revocation_wins_a_same_version_tie_in_either_file() {
        for primary in [false, true] {
            let (_dir, state, _, _, old) = cache();
            let mut registration = state.read_json::<Registration>(CONTROLLER_FILE).unwrap().unwrap();
            let mut pending = state.read_json::<Registration>(CONTROLLER_FILE).unwrap().unwrap().snapshot.unwrap();
            if primary {
                registration.snapshot.as_mut().unwrap().digest = None;
            } else {
                pending.digest = None;
            }
            state.write_json(CONTROLLER_FILE, &registration).unwrap();
            state.write_json(PENDING, &pending).unwrap();
            let reopened = StateDir::open(state.path()).unwrap();
            assert_eq!(reopened.netmap().unwrap().unwrap().internet, Internet::default());
            assert!(reopened.save_netmap(&old).is_err());
        }
    }

    #[test]
    fn a_blocked_registration_write_still_blocks_replay_across_restart() {
        for terminal in [false, true] {
            let (_dir, state, _, _, old) = cache();
            let blocker = state.root.join("controller.json.tmp");
            fs::create_dir(&blocker).unwrap();
            let revoked = netmap(old.version + 1);
            if terminal {
                state.revoke_snapshot();
            } else {
                assert!(state.save_netmap(&revoked).is_err());
            }
            state.write_json(NETMAP_FILE, &old).unwrap();
            let reopened = StateDir::open(state.path()).unwrap();
            assert_eq!(reopened.netmap().unwrap().unwrap().internet, Internet::default());
            assert!(reopened.save_netmap(&old).is_err());
            fs::remove_dir(blocker).unwrap();
            reopened.save_netmap(&revoked).unwrap();
            assert_eq!(reopened.netmap().unwrap().unwrap(), revoked);
            assert!(!state.root.join(PENDING).exists());
        }
    }

    #[test]
    fn invalidation_is_persistent_and_legacy_maps_keep_only_ordinary_networking() {
        let (_dir, state, controller, _, old) = cache();
        state.revoke_snapshot();
        state.write_json(NETMAP_FILE, &old).unwrap();
        let reopened = StateDir::open(state.path()).unwrap();
        let revoked = reopened.netmap().unwrap().unwrap();
        assert_eq!(revoked.version, old.version);
        assert_eq!(revoked.internet, Internet::default());
        assert!(reopened.save_netmap(&old).is_err(), "不能重放撤权前的同一版授权");
        let renewed = Netmap { version: old.version + 1, ..old.clone() };
        reopened.save_netmap(&renewed).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), renewed);
        state.save_controller(&controller).unwrap();
        let legacy = state.netmap().unwrap().unwrap();
        assert_eq!(legacy.version, 0);
        assert_eq!(legacy.internet, Internet::default());
        assert_eq!(legacy.me.exit, Some(ExitRole::default()));
    }
}
