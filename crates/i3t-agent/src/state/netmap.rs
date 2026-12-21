//! 控制器记录与最后一份快照相互校验。先持久化身份、版本和摘要，后写正文，
//! 中途退出或正文被旧副本覆盖时只用本机信息重连，不恢复任何旧授权。
//! 静态模式直接读用户指定的文件，不经过这个缓存。
//!
//! 公司出口授权另有自己的版本（[`ExitStamp`]）：节点不接受比确认过的更旧的，重连时把确认过的那一版报给 controller。
//! 数据库被恢复到旧备份时由 controller 认出来、停发授权，节点这边不逐条判断哪些关系是备份里复活的。

use std::fs;
use std::net::Ipv4Addr;

use anyhow::{Context, ensure};
use i3t_model::Netmap;
use i3t_model::control::InternetTip;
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
    /// 首份快照可能只写完了 controller.json。核实结果为拒绝时只清理本次操作留下的记录。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enrollment: Option<[u8; 32]>,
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

/// 本节点确认过的最后一版公司出口授权：版本和 controller 签发的凭据。
///
/// 节点只做一件事：不接受比它旧的。新的一版里哪些关系该不该有，节点凭自己的记忆判断不了（新成员、重装的机器
/// 根本没有记忆），那是 controller 的事：重连时把这一版报给它（[`StateDir::internet_tip`]），它发现自己的数据库
/// 比节点见过的旧，就停发整个网络的出口授权，等管理员核对。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ExitStamp {
    revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tag: String,
    /// 收到过更旧的或者同版不同内容的授权，或者被 controller 明确吊销：转发停着，等一个更新的版本。
    suspended: bool,
}

impl ExitStamp {
    /// 核对收到的授权，过期或冲突时从 `map` 里拿掉。返回是否改了 `map`：改过的正文可以离线使用，原始授权不写入 netmap.json。
    fn apply(&mut self, map: &mut Netmap) -> bool {
        let Internet { revision, tag, .. } = &map.internet;
        // 没有版本的授权无从核对。同一版只能是同一份内容；停着的时候重发同一版不算数。
        let stale = *revision < self.revision
            || *revision == self.revision && (self.suspended || *tag != self.tag)
            || *revision == 0 && map.internet_digest().is_some();
        if !stale {
            self.suspended = false;
            self.revision = *revision;
            self.tag.clone_from(tag);
            return false;
        }
        // 暂停转发，保留确认过的版本：重连时照旧报它，controller 才知道该从哪里往上发。
        self.suspended = true;
        let before = map.clone();
        clear_authorization(map);
        *map != before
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
        let (generation, mut exit) = if let Some(stamp) = previous {
            ensure!(stamp.controller_key == controller.key && stamp.node_key == node_key && map.me.id == stamp.id, "netmap 身份不符");
            let rollback = map.version < stamp.version
                || map.version == stamp.version && (stamp.digest.is_none() || stamp.received.or(stamp.digest) != Some(original));
            ensure!(first || !rollback, "同一连接收到过期或冲突的 netmap");
            if rollback {
                tracing::warn!(
                    previous = stamp.version,
                    version = map.version,
                    "controller 重连后普通组网版本回退或冲突，公司出口授权按它自己的版本核对"
                );
            }
            (stamp.generation.checked_add(1).context("本机快照序号耗尽")?, stamp.exit)
        } else {
            (1, ExitStamp::default())
        };
        let filtered = exit.apply(map);
        let digest = if filtered {
            tracing::warn!(revision = exit.revision, "公司出口授权过期或冲突，已暂停转发，等 controller 发来更新的版本");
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
        Ok(Self { registration: Registration { controller: controller.clone(), enrollment: None, snapshot: Some(stamp) }, bytes })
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
        let Some(Registration { controller, snapshot: Some(stamp), .. }) = registration else {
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
    pub(crate) fn save_snapshot(
        &self,
        controller: &ControllerInfo,
        node_key: PublicKey,
        map: &mut Netmap,
        enrollment: Option<[u8; 32]>,
    ) -> anyhow::Result<()> {
        let mut snapshot = Snapshot::new(controller, node_key, map, None, true)?;
        snapshot.registration.enrollment = enrollment;
        snapshot.persist(self)
    }

    pub(crate) fn discard_enrollment(&self, controller: &ControllerInfo, operation: [u8; 32]) -> anyhow::Result<()> {
        if self.read_json::<Registration>(CONTROLLER_FILE)?.is_some_and(|r| r.enrollment == Some(operation) && &r.controller == controller)
        {
            return self.forget_network();
        }
        self.clear_enrollment()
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
        Snapshot::new(controller, key, map, record.and_then(|r| r.snapshot), first)
    }

    /// 本节点确认过的最后一版公司出口授权，每次连上 controller 时报给它。读不出来时不报：controller 当它没有记忆。
    #[must_use]
    pub fn internet_tip(&self) -> InternetTip {
        let exit = self.registration().ok().flatten().and_then(|record| record.snapshot).map(|stamp| stamp.exit).unwrap_or_default();
        InternetTip { revision: exit.revision, tag: exit.tag }
    }

    /// 转发因为授权版本停着时给用户看的原因。
    pub(crate) fn exit_restore_error(&self) -> Option<String> {
        let exit = self.registration().ok()??.snapshot?.exit;
        exit.suspended
            .then(|| "公司出口授权版本回退或冲突，已暂停转发。请确认控制器已升级，并由管理员在控制台核对、确认出口授权。".to_owned())
    }

    /// 明确撤权排除最后一次授权的整个版本。即便控制器重发同一版也不得恢复。
    pub(crate) fn revoke_snapshot(&self) {
        // 即使一份旧正文随后被拷回，也不能恢复之前的授权。两个写入独立尝试。
        if let Ok(Some(mut record)) = self.registration()
            && let Some(stamp) = &mut record.snapshot
        {
            stamp.digest = None;
            stamp.exit.suspended |= stamp.exit.revision != 0;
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
        map.internet.revision = 1;
        map.internet.tag = "issued-1".to_owned();
        map.internet.clients.push(NodeId::new(2).unwrap());
        map.me.exit = Some(ExitRole { internet_interface: Some("en0".to_owned()), ..ExitRole::default() });
        state.save_snapshot(&controller, key, &mut map, None).unwrap();
        (dir, state, controller, key, map)
    }

    fn check_recovery(state: &StateDir, source: &Netmap) {
        let map = state.netmap().unwrap().unwrap();
        assert_eq!(map.version, 0);
        assert_eq!((map.me.id, map.me.virtual_ip), (source.me.id, source.me.virtual_ip));
        assert_eq!(map.internet, Internet::default());
        assert!(map.me.exit.is_none() && map.peers.is_empty());
    }

    /// 一份带授权的 netmap：可以经 2 号网关上网。`tag` 是 controller 给这一版签发的凭据，节点不解释。
    fn grant(version: u64, revision: u64, tag: &str) -> Netmap {
        let gateway = NodeId::new(2).unwrap();
        let mut map = netmap(version);
        map.internet.revision = revision;
        map.internet.tag = tag.to_owned();
        map.internet.gateways.push(gateway);
        map.internet.offline.push(gateway);
        map.internet.dns.push(i3t_model::netmap::GatewayDns { gateway, address: "192.168.0.1".parse().unwrap() });
        map.internet.policies.push(i3t_model::netmap::GatewayPolicy { gateway, subnets: vec![], domains: vec!["corp.example".into()] });
        map
    }

    /// 撤回了全部授权的 netmap：内容空了，版本照样往上走。
    fn revoked(version: u64, revision: u64, tag: &str) -> Netmap {
        let mut map = netmap(version);
        map.internet.revision = revision;
        map.internet.tag = tag.to_owned();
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
        state.save_netmap(&revoked(24, 200, "r200")).unwrap();
        let blocker = state.root.join("controller.json.tmp");
        fs::create_dir(&blocker).unwrap();
        let restored = grant(8, 100, "g100");
        let mut applied = restored.clone();
        let snapshot = state.prepare_snapshot(&controller, key, &mut applied, true).unwrap();
        assert_eq!(applied, netmap(8));
        assert!(snapshot.persist(&state).is_err());
        let reopened = StateDir::open(state.path()).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap().version, 0);
        fs::remove_dir(blocker).unwrap();
        reopened.save_netmap(&restored).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), netmap(8));
        assert!(reopened.exit_restore_error().is_some());
        assert!(!state.root.join(PENDING).exists());
        // 停着的时候报的还是确认过的那一版：controller 要从它往上发。
        assert_eq!(reopened.internet_tip(), InternetTip { revision: 200, tag: "r200".to_owned() });
        reopened.save_netmap(&grant(30, 100, "g100")).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), netmap(30));
        let renewed = grant(31, 201, "g201");
        reopened.save_netmap(&renewed).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), renewed);
        assert!(reopened.exit_restore_error().is_none());
        assert_eq!(reopened.internet_tip(), InternetTip { revision: 201, tag: "g201".to_owned() });
    }

    /// 节点只认一条：不接受比确认过的更旧的。新的一版里有什么，不由节点逐条判断。
    /// 以前节点按每条关系的起点自己判断哪些是备份里复活的，新成员的起点会连带认可旧的网关策略。
    #[test]
    fn a_newer_revision_is_taken_whole_and_an_older_one_is_refused_whole() {
        let (_dir, state, _, _, _) = cache();
        let first = grant(13, 100, "g100");
        state.save_netmap(&first).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), first);
        assert_eq!(state.internet_tip(), InternetTip { revision: 100, tag: "g100".to_owned() });
        let mut wider = grant(14, 101, "g101");
        wider.internet.gateways.push(NodeId::new(3).unwrap());
        state.save_netmap(&wider).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), wider);
        // 普通组网的版本照常往上走，授权的版本却回去了：整份授权都不用，本机记着的还是 101。
        state.save_netmap(&grant(15, 100, "g100")).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), netmap(15));
        assert!(state.exit_restore_error().is_some());
        assert_eq!(state.internet_tip(), InternetTip { revision: 101, tag: "g101".to_owned() });
        // 重发确认过的那一版也不恢复：停着之后要等更新的版本。
        let mut again = wider.clone();
        again.version = 16;
        state.save_netmap(&again).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), netmap(16));
        let renewed = grant(17, 102, "g102");
        state.save_netmap(&renewed).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), renewed);
        assert!(state.exit_restore_error().is_none());
    }

    #[test]
    fn the_same_revision_with_another_tag_and_grants_without_a_revision_are_refused() {
        let (_dir, state, _, _, _) = cache();
        state.save_netmap(&grant(13, 200, "g200")).unwrap();
        // 同一版只能是同一份内容。凭据不同，说明 controller 那边同一个版本号发过两份。
        let mut conflict = grant(14, 200, "other");
        conflict.internet.dns.clear();
        state.save_netmap(&conflict).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), netmap(14));
        assert_eq!(state.internet_tip(), InternetTip { revision: 200, tag: "g200".to_owned() });

        let (_dir, state, _, _, _) = cache();
        state.save_netmap(&revoked(13, 5, "r5")).unwrap();
        for version in [14, 15] {
            // 没有版本的授权无从核对，哪怕本机什么都没确认过。
            let unversioned = grant(version, 0, "");
            state.save_netmap(&unversioned).unwrap();
            assert_eq!(state.netmap().unwrap().unwrap(), netmap(version));
        }
        let fresh = tempfile::tempdir().unwrap();
        let state = StateDir::open(fresh.path()).unwrap();
        let key = state.key_or_generate().unwrap().public();
        let controller = ControllerInfo { address: "control.example:443".to_owned(), key: PublicKey::from_bytes([5; 32]) };
        let mut unversioned = grant(3, 0, "");
        state.save_snapshot(&controller, key, &mut unversioned, None).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), netmap(3));
        assert!(state.internet_tip().is_none());
    }

    #[test]
    fn a_node_that_never_had_a_grant_reports_no_tip() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        assert!(state.internet_tip().is_none(), "没有加入网络");
        let key = state.key_or_generate().unwrap().public();
        let controller = ControllerInfo { address: "control.example:443".to_owned(), key: PublicKey::from_bytes([5; 32]) };
        state.save_snapshot(&controller, key, &mut netmap(4), None).unwrap();
        assert!(state.internet_tip().is_none());
        assert!(state.exit_restore_error().is_none());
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
        state.save_snapshot(&controller, PublicKey::from_bytes([3; 32]), &mut map, None).unwrap();
        check_recovery(&state, &map);
        state.save_snapshot(&controller, key, &mut map, None).unwrap();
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
        let mut renewed = Netmap { version: old.version + 1, ..old.clone() };
        reopened.save_netmap(&renewed).unwrap();
        assert_eq!(
            reopened.netmap().unwrap().unwrap().internet,
            Internet::default(),
            "吊销排除的是那一整版授权，换个普通版本号重发也不恢复"
        );
        renewed.version += 1;
        renewed.internet.revision += 1;
        renewed.internet.tag = "issued-2".to_owned();
        reopened.save_netmap(&renewed).unwrap();
        assert_eq!(reopened.netmap().unwrap().unwrap(), renewed);
        state.save_controller(&controller).unwrap();
        let legacy = state.netmap().unwrap().unwrap();
        assert_eq!(legacy.version, 0);
        assert_eq!(legacy.internet, Internet::default());
        assert_eq!(legacy.me.exit, Some(ExitRole::default()));
    }
}
