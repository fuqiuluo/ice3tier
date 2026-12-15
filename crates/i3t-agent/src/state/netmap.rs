//! 控制器记录与最后一份快照相互校验。先持久化身份、版本和摘要，后写正文，
//! 中途退出或正文被旧副本覆盖时只用本机信息重连，不恢复任何旧授权。
//! 静态模式直接读用户指定的文件，不经过这个缓存。

use std::fs;
use std::net::Ipv4Addr;

use anyhow::{Context, ensure};
use i3t_model::Netmap;
use i3t_model::netmap::{Internet, Network};
use i3t_proto::{NodeId, PublicKey};
use ring::digest;
use serde::{Deserialize, Serialize};

use super::{CONTROLLER_FILE, ControllerInfo, NETMAP_FILE, StateDir, ensure_not_reparse_or_symlink};

/// 主记录被占用时独立保存最新版本下限。仅覆盖相同登记的较旧记录。
pub(super) const PENDING: &str = "netmap.pending";

#[derive(Serialize, Deserialize)]
struct Registration {
    #[serde(flatten)]
    controller: ControllerInfo,
    #[serde(default)]
    snapshot: Option<Stamp>,
}

#[derive(Serialize, Deserialize)]
struct Stamp {
    controller_key: PublicKey,
    node_key: PublicKey,
    id: NodeId,
    name: String,
    virtual_ip: Ipv4Addr,
    network: Network,
    version: u64,
    /// 有摘要但正文缺失时只允许重试相同内容。无摘要表示控制器已明确吊销或拒绝此节点。
    digest: Option<[u8; 32]>,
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
        if let Some(pending) = self.read_json::<Stamp>(PENDING)?
            && pending.controller_key == record.controller.key
            && record.snapshot.as_ref().is_none_or(|old| {
                // 主记录刚写完、尚未来得及删除 pending 就断电时，同版本任意一边明确撤权都优先。
                old.id == pending.id
                    && old.node_key == pending.node_key
                    && (pending.version > old.version || (pending.version == old.version && pending.digest.is_none()))
            })
        {
            record.snapshot = Some(pending);
        }
        Ok(Some(record))
    }

    fn write_registration(&self, record: &Registration) -> anyhow::Result<()> {
        if let Err(error) = self.write_json(CONTROLLER_FILE, record) {
            // 主记录不可替换时仍需使旧授权失效。保留重试所需的版本和摘要，不能把失败当成已经确认。
            self.write_json(PENDING, &record.snapshot).context("无法保存最新授权版本下限")?;
            return Err(error);
        }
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
        self.check_snapshot(controller.key, key.public(), netmap)?;
        self.save_snapshot(&controller, key.public(), netmap)
    }

    pub(crate) fn save_snapshot(&self, controller: &ControllerInfo, node_key: PublicKey, map: &Netmap) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec_pretty(map)?;
        let stamp = Stamp {
            controller_key: controller.key,
            node_key,
            id: map.me.id,
            name: map.me.name.clone(),
            virtual_ip: map.me.virtual_ip,
            network: map.network.clone(),
            version: map.version,
            digest: Some(sha256(&bytes)),
        };
        let registration = Registration { controller: controller.clone(), snapshot: Some(stamp) };
        self.write_registration(&registration)?;
        self.write(NETMAP_FILE, &bytes)
    }

    /// 正文不可用时，重连仍然不能回到撤权之前的旧版本。
    pub(crate) fn check_snapshot(&self, controller: PublicKey, key: PublicKey, map: &Netmap) -> anyhow::Result<()> {
        let Some(record) = self.registration()? else { return Ok(()) };
        ensure!(controller == record.controller.key, "controller 身份已改变");
        if let Some(stamp) = record.snapshot
            && stamp.controller_key == controller
            && stamp.node_key == key
        {
            ensure!(map.me.id == stamp.id && map.version >= stamp.version, "netmap 身份不符或版本过旧");
            if map.version == stamp.version {
                let digest = stamp.digest.context("这个版本的授权已经撤回，等待新版本")?;
                if digest != sha256(&serde_json::to_vec_pretty(map)?) {
                    // 节点升级后，重新序列化的格式可能不同。只有已验证且内容一致才可沿用相同版本。
                    ensure!(self.netmap()?.as_ref() == Some(map), "同版本 netmap 内容冲突");
                }
            }
        }
        Ok(())
    }

    /// 明确撤权排除最后一次授权的整个版本。即便控制器重发同一版也不得恢复。
    pub(crate) fn revoke_snapshot(&self) {
        // 即使一份旧正文随后被拷回，也不能恢复之前的授权。两个写入独立尝试。
        if let Ok(Some(mut record)) = self.registration()
            && let Some(stamp) = &mut record.snapshot
        {
            stamp.digest = None;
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
        state.save_snapshot(&controller, key, &map).unwrap();
        (dir, state, controller, key, map)
    }

    fn check_recovery(state: &StateDir, source: &Netmap) {
        let map = state.netmap().unwrap().unwrap();
        assert_eq!(map.version, 0);
        assert_eq!((map.me.id, map.me.virtual_ip), (source.me.id, source.me.virtual_ip));
        assert_eq!(map.internet, Internet::default());
        assert!(map.me.exit.is_none() && map.peers.is_empty());
    }

    #[test]
    fn missing_damaged_or_unrelated_maps_reconnect_without_grants() {
        let (_dir, state, controller, key, map) = cache();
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
        assert!(state.check_snapshot(controller.key, key, &other).is_err());
        state.save_snapshot(&controller, PublicKey::from_bytes([3; 32]), &map).unwrap();
        check_recovery(&state, &map);
        state.save_snapshot(&controller, key, &map).unwrap();
        let mut record = state.read_json::<Registration>(CONTROLLER_FILE).unwrap().unwrap();
        record.controller.key = PublicKey::from_bytes([4; 32]);
        state.write_json(CONTROLLER_FILE, &record).unwrap();
        check_recovery(&state, &map);
    }

    #[test]
    fn stale_grants_do_not_replace_a_persisted_revocation() {
        let (_dir, state, controller, key, old) = cache();
        let revoked = netmap(13);
        state.save_netmap(&revoked).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), revoked);
        assert!(state.save_netmap(&old).is_err());
        state.write_json(NETMAP_FILE, &old).unwrap();
        check_recovery(&state, &old);
        assert!(state.check_snapshot(controller.key, key, &old).is_err());
        let conflict = Netmap { version: 13, ..old.clone() };
        assert!(state.check_snapshot(controller.key, key, &conflict).is_err());
        state.check_snapshot(controller.key, key, &revoked).unwrap();
        state.save_netmap(&revoked).unwrap();
        assert_eq!(state.netmap().unwrap().unwrap(), revoked);
    }

    #[test]
    fn revocation_wins_a_same_version_tie_in_either_file() {
        for primary in [false, true] {
            let (_dir, state, controller, key, old) = cache();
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
            assert!(reopened.check_snapshot(controller.key, key, &old).is_err());
        }
    }

    #[test]
    fn a_blocked_registration_write_still_blocks_replay_across_restart() {
        for terminal in [false, true] {
            let (_dir, state, controller, key, old) = cache();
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
            assert!(reopened.check_snapshot(controller.key, key, &old).is_err());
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
