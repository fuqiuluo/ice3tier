//! 浏览器授权入网的申请（见 [`crate::login`]）。轮询秘密只存哈希；短码存整理过的写法（没有 `-`）。
//! 批准时保存确认页给出的网络和分组。签发、注册各有一次明确的状态转换，删除令牌不会撤回这些记录。
//! 等待批准和完成注册分别有时限，过期由 [`LoginRecord::state_at`] 判断。

use i3t_model::admin::{GroupRef, LoginRequestInfo, LoginState, NetworkId, Timestamp};
use i3t_model::login::display_user_code;
use i3t_proto::PublicKey;
use serde::{Deserialize, Serialize};
use tokio_postgres::Row;

use super::codec::{Blob, Int, Json, Read, SqlKey, SqlNetwork, Unsigned};
use super::{DIGEST_LEN, RETENTION_SECS, Store, StoreError};

/// 在浏览器里批准、拒绝申请的人：身份源在 ID Token 里说的。以 `(issuer, subject)` 认人，别的只用来比对规则和给人看。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LoginIdentity {
    pub issuer: String,
    pub subject: String,
    /// 身份声明的有效期。早期记录缺失时不能继续授权。
    #[serde(default)]
    pub expires_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// 身份源核实过这个邮箱。没核实过的邮箱不拿来比对规则。
    #[serde(default)]
    pub email_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// ID Token 里的 `groups`。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
}

impl LoginIdentity {
    /// 只用核实过的邮箱作别名。按编号或分组获准的人不一定有可以用于审计的邮箱。
    #[must_use]
    pub fn display(&self) -> &str {
        self.email.as_deref().filter(|_| self.email_verified).unwrap_or(&self.subject)
    }
}

/// 浏览器实际显示的授权范围。分组按编号排序，防止同名重建后被当作原来的分组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginTarget {
    pub network: NetworkId,
    pub name: String,
    pub groups: Vec<GroupRef>,
}

/// 存着的申请。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRecord {
    pub id: u32,
    /// 整理过的短码：8 个大写字母，没有 `-`。
    pub user_code: String,
    pub device: String,
    pub platform: String,
    pub client: String,
    pub public_key: PublicKey,
    pub remote: Option<String>,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub state: LoginState,
    pub decided_at: Option<Timestamp>,
    pub identity: Option<LoginIdentity>,
    pub network: Option<NetworkId>,
    pub network_name: Option<String>,
    pub token: Option<u32>,
    pub target: Option<LoginTarget>,
    pub issued_at: Option<Timestamp>,
    pub joined_at: Option<Timestamp>,
    pub ended_at: Option<Timestamp>,
}

impl LoginRecord {
    #[must_use]
    pub fn state_at(&self, now: Timestamp) -> LoginState {
        match self.state {
            LoginState::Pending | LoginState::Approved | LoginState::Issued if self.expires_at <= now => LoginState::Expired,
            state => state,
        }
    }

    /// 在 `now` 这一刻还在等人批准：没有结局，也没过期。
    #[must_use]
    pub fn is_pending(&self, now: Timestamp) -> bool {
        self.state == LoginState::Pending && self.expires_at > now
    }
}

/// 读出来的申请在 `now` 这一刻给管理员看的样子：还在等、已经过期的标成过期。
#[must_use]
pub fn login_at(record: LoginRecord, now: Timestamp) -> LoginRequestInfo {
    let state = record.state_at(now);
    LoginRequestInfo {
        id: record.id,
        user_code: display_user_code(&record.user_code),
        device: record.device,
        platform: record.platform,
        client: record.client,
        public_key: record.public_key,
        remote: record.remote,
        created_at: record.created_at,
        expires_at: record.expires_at,
        state,
        decided_at: record.decided_at,
        decided_by: record.identity.as_ref().map(|identity| identity.display().to_owned()),
        issuer: record.identity.as_ref().map(|identity| identity.issuer.clone()),
        subject: record.identity.map(|identity| identity.subject),
        ended_at: if state == LoginState::Expired { Some(record.expires_at) } else { record.ended_at },
        network: record.target.as_ref().map(|target| target.network).or(record.network),
        network_name: record.target.as_ref().map(|target| target.name.clone()).or(record.network_name),
        groups: record.target.map(|target| target.groups).unwrap_or_default(),
        issued_at: record.issued_at,
        joined_at: record.joined_at,
        token: record.token,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLogin {
    pub poll_hash: [u8; DIGEST_LEN],
    pub user_code: String,
    pub device: String,
    pub platform: String,
    pub client: String,
    pub public_key: PublicKey,
    pub remote: Option<String>,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

/// 读申请时顺带取出网络现在的名字。
const SELECT: &str = "SELECT login_requests.*, networks.name AS network_name
                      FROM login_requests LEFT JOIN networks ON networks.id = login_requests.network_id";

fn from_row(row: &Row) -> Read<LoginRecord> {
    Ok(LoginRecord {
        id: row.try_get::<_, Int<u32>>("id")?.0,
        user_code: row.try_get("user_code")?,
        device: row.try_get("device")?,
        platform: row.try_get("platform")?,
        client: row.try_get("client")?,
        public_key: row.try_get::<_, SqlKey>("public_key")?.0,
        remote: row.try_get("remote")?,
        created_at: row.try_get::<_, Unsigned>("created_at")?.0,
        expires_at: row.try_get::<_, Unsigned>("expires_at")?.0,
        state: row.try_get::<_, Json<LoginState>>("state")?.0,
        decided_at: row.try_get::<_, Option<Unsigned>>("decided_at")?.map(|at| at.0),
        identity: row.try_get::<_, Option<Json<LoginIdentity>>>("identity")?.map(|identity| identity.0),
        network: row.try_get::<_, Option<SqlNetwork>>("network_id")?.map(|network| network.0),
        network_name: row.try_get("network_name")?,
        target: row.try_get::<_, Option<Json<LoginTarget>>>("target")?.map(|v| v.0),
        issued_at: row.try_get::<_, Option<Unsigned>>("issued_at")?.map(|at| at.0),
        joined_at: row.try_get::<_, Option<Unsigned>>("joined_at")?.map(|at| at.0),
        ended_at: row.try_get::<_, Option<Unsigned>>("ended_at")?.map(|at| at.0),
        token: row.try_get::<_, Option<Int<u32>>>("token_id")?.map(|id| id.0),
    })
}

impl Store {
    /// # Errors
    ///
    /// 写数据库失败，包括短码和另一个还在等着的申请重复。
    pub fn insert_login(&self, new: &NewLogin) -> Result<u32, StoreError> {
        self.insert(
            "INSERT INTO login_requests (poll_hash, user_code, device, platform, client, public_key, remote, created_at, expires_at, state)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             RETURNING id",
            &[
                &Blob(new.poll_hash),
                &new.user_code,
                &new.device,
                &new.platform,
                &new.client,
                &SqlKey(new.public_key),
                &new.remote,
                &Unsigned(new.created_at),
                &Unsigned(new.expires_at),
                &Json(LoginState::Pending),
            ],
        )
    }

    /// # Errors
    ///
    /// 读数据库失败。
    pub fn login(&self, id: u32) -> Result<Option<LoginRecord>, StoreError> {
        self.query_opt(&format!("{SELECT} WHERE login_requests.id = $1"), &[&Int(id)], from_row)
    }

    /// 按轮询秘密的哈希找申请。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn login_by_poll(&self, poll_hash: &[u8; DIGEST_LEN]) -> Result<Option<LoginRecord>, StoreError> {
        self.query_opt(&format!("{SELECT} WHERE login_requests.poll_hash = $1"), &[&Blob(*poll_hash)], from_row)
    }

    /// 按短码（整理过的写法）找还在等着的申请。过期了还没清掉的也在里面，由调用方看时间。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn pending_login_by_code(&self, user_code: &str) -> Result<Option<LoginRecord>, StoreError> {
        let sql = format!("{SELECT} WHERE login_requests.user_code = $1 AND login_requests.state = $2");
        self.query_opt(&sql, &[&user_code, &Json(LoginState::Pending)], from_row)
    }

    /// 按编号倒序翻页，下一页只读编号小于上一页末条的申请。
    pub(crate) fn logins(&self, before: Option<u32>, limit: u32) -> Result<Vec<LoginRecord>, StoreError> {
        let sql = format!("{SELECT} WHERE login_requests.id < $1 ORDER BY login_requests.id DESC LIMIT $2");
        self.query(&sql, &[&before.map_or(i64::MAX, i64::from), &Int(limit)], from_row)
    }

    /// 在 `now` 这一刻还在等人批准的申请有几个。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn count_pending_logins(&self, now: Timestamp) -> Result<u64, StoreError> {
        self.query_one("SELECT COUNT(*) FROM login_requests WHERE state = '\"pending\"' AND expires_at > $1", &[&Unsigned(now)], |row| {
            Ok(row.try_get::<_, Unsigned>(0)?.0)
        })
    }

    /// 尚未批准的申请没有令牌。批量结束，避免为同一公钥提交的大量待批申请逐行写库。
    pub(crate) fn cancel_pending_logins(&self, key: Option<PublicKey>, now: Timestamp) -> Result<(), StoreError> {
        self.execute(
            "UPDATE login_requests SET state = $1, ended_at = $2
             WHERE state = $3 AND expires_at > $2 AND ($4::bytea IS NULL OR public_key = $4)",
            &[&Json(LoginState::Cancelled), &Unsigned(now), &Json(LoginState::Pending), &key.map(SqlKey)],
        )?;
        Ok(())
    }

    /// 只查有效的批准。公钥上的唯一索引限定每台设备至多一条。
    pub(crate) fn open_grants(&self, key: Option<PublicKey>, now: Timestamp) -> Result<Vec<LoginRecord>, StoreError> {
        let sql = format!(
            "{SELECT} WHERE login_requests.state IN ('\"approved\"', '\"issued\"')
            AND login_requests.expires_at > $1"
        );
        match key {
            Some(key) => self.query(&format!("{sql} AND login_requests.public_key = $2"), &[&Unsigned(now), &SqlKey(key)], from_row),
            None => self.query(&sql, &[&Unsigned(now)], from_row),
        }
    }

    /// 只有上一份授权已经过期时才释放它占用的公钥。新申请本身不能挤掉已有授权。
    pub(crate) fn release_expired_login(&self, key: PublicKey, now: Timestamp) -> Result<(), StoreError> {
        self.execute(
            "UPDATE login_requests SET state = $3, ended_at = expires_at
             WHERE public_key = $1 AND expires_at <= $2 AND state IN ('\"approved\"', '\"issued\"')",
            &[&SqlKey(key), &Unsigned(now), &Json(LoginState::Expired)],
        )?;
        Ok(())
    }

    /// 确认页上的决定和所见的范围一起写入。拒绝时没有授权范围。
    pub(crate) fn decide_login(
        &self,
        id: u32,
        at: Timestamp,
        identity: &LoginIdentity,
        target: Option<&LoginTarget>,
        deadline: Timestamp,
    ) -> Result<bool, StoreError> {
        let state = if target.is_some() { LoginState::Approved } else { LoginState::Denied };
        let changed = self.execute(
            "UPDATE login_requests SET state = $2, decided_at = $3, identity = $4, network_id = $5, target = $6, expires_at = $7,
             ended_at = CASE WHEN $6::jsonb IS NULL THEN $3::bigint END
             WHERE id = $1 AND state = $8 AND expires_at > $3",
            &[
                &Int(id),
                &Json(state),
                &Unsigned(at),
                &Json(identity),
                &target.map(|t| SqlNetwork(t.network)),
                &target.map(Json),
                &Unsigned(deadline),
                &Json(LoginState::Pending),
            ],
        )?;
        Ok(changed > 0)
    }

    /// 只能取消或收回未完成的申请。已完成的注册及其审计信息保持不变。
    pub(crate) fn end_login(&self, id: u32, state: LoginState, at: Timestamp) -> Result<bool, StoreError> {
        let changed = self.execute(
            "UPDATE login_requests SET state = $2, ended_at = $3
             WHERE id = $1 AND state IN ('\"pending\"', '\"approved\"', '\"issued\"') AND expires_at > $3",
            &[&Int(id), &Json(state), &Unsigned(at)],
        )?;
        Ok(changed > 0)
    }

    /// 和签发令牌在同一个事务里。条件不满足时 RETURNING 没有行，整个事务回滚。
    pub(crate) fn issue_login(&self, id: u32, token: u32, now: Timestamp) -> Result<(), StoreError> {
        self.query_one(
            "UPDATE login_requests SET token_id = $2, issued_at = $3, state = $4
             WHERE id = $1 AND state = $5 AND issued_at IS NULL AND expires_at > $3 RETURNING id",
            &[&Int(id), &Int(token), &Unsigned(now), &Json(LoginState::Issued), &Json(LoginState::Approved)],
            |_| Ok(()),
        )
    }

    /// 和消费令牌、创建节点在同一个事务里。
    pub(crate) fn join_login(&self, id: u32, token: u32, now: Timestamp) -> Result<(), StoreError> {
        self.query_one(
            "UPDATE login_requests SET joined_at = $3, ended_at = $3, state = $4
             WHERE id = $1 AND token_id = $2 AND state = $5 AND expires_at > $3 RETURNING id",
            &[&Int(id), &Int(token), &Unsigned(now), &Json(LoginState::Joined), &Json(LoginState::Issued)],
            |_| Ok(()),
        )
    }

    /// 清掉结束了已经超过 [`RETENTION_SECS`] 的申请，返回清掉了几个。
    ///
    /// # Errors
    ///
    /// 写数据库失败。
    pub fn purge_logins(&self, now: Timestamp) -> Result<usize, StoreError> {
        // 未主动结束的按实际过期时间算，不能提前按批准时间清掉。
        let before = Unsigned(now.saturating_sub(RETENTION_SECS));
        self.execute("DELETE FROM login_requests WHERE COALESCE(ended_at, expires_at) <= $1", &[&before])
    }
}

#[cfg(test)]
mod tests {
    use i3t_model::admin::TokenState;

    use super::*;
    use crate::store::fixtures::store_with_nodes;
    use crate::store::{Missing, NewToken, Scratch, fixtures, schema};

    fn new(hash: u8, code: &str) -> NewLogin {
        NewLogin {
            poll_hash: [hash; DIGEST_LEN],
            user_code: code.to_owned(),
            device: "mac-mini".to_owned(),
            platform: "macos-aarch64".to_owned(),
            client: "i3t/0.2.6".to_owned(),
            public_key: PublicKey::from_bytes([hash; 32]),
            remote: Some("192.0.2.7".to_owned()),
            created_at: 100,
            expires_at: 700,
        }
    }

    fn alice() -> LoginIdentity {
        LoginIdentity {
            issuer: "https://idp.example.com".to_owned(),
            subject: "u-1".to_owned(),
            expires_at: 900,
            email: Some("alice@example.com".to_owned()),
            email_verified: true,
            name: None,
            groups: vec!["eng".to_owned()],
        }
    }

    fn insert_login_token(store: &Store, network: NetworkId, login: u32, seed: u8) -> u32 {
        store
            .insert_token(&NewToken {
                network,
                secret_hash: [seed; DIGEST_LEN],
                prefix: String::new(),
                created_at: 160,
                expires_at: 760,
                groups: Default::default(),
                virtual_ip: None,
                successor_of: None,
                expected_key: Some(fixtures::key(seed)),
                login: Some(login),
            })
            .unwrap()
    }

    #[test]
    fn upgrading_from_0004_preserves_manual_tokens_and_enforces_login_constraints() {
        let scratch = Scratch::new();
        let store = Store::prepare(&scratch.database(), &schema::MIGRATIONS[..4], Missing::Create).unwrap();
        let network = store.insert_network(&fixtures::home()).unwrap();
        let manual: u32 = store
            .insert(
                "INSERT INTO enroll_tokens (network_id, secret_hash, prefix, created_at, expires_at)
                 VALUES ($1, $2, 'i3t-manual', 100, 900)
                 RETURNING id",
                &[&SqlNetwork(network), &Blob([9; DIGEST_LEN])],
            )
            .unwrap();
        drop(store);

        let store = Store::open(&scratch.database()).unwrap();
        let existing = store.token(manual).unwrap().unwrap();
        assert_eq!((existing.state, existing.expected_key, existing.login), (TokenState::Pending, None, None));

        let first = store.insert_login(&new(1, "BCDFGHJK")).unwrap();
        let second =
            store.insert_login(&NewLogin { poll_hash: [2; DIGEST_LEN], user_code: "CDFGHJKL".into(), ..new(1, "BCDFGHJK") }).unwrap();
        let target = LoginTarget { network, name: "office".into(), groups: vec![] };
        assert!(store.decide_login(first, 150, &alice(), Some(&target), 270).unwrap());
        assert!(store.decide_login(second, 155, &alice(), Some(&target), 275).is_err(), "同一公钥只能有一份有效授权");

        let token = insert_login_token(&store, network, first, 1);
        store.issue_login(first, token, 160).unwrap();
        assert!(
            store
                .insert_token(&NewToken {
                    network,
                    secret_hash: [3; DIGEST_LEN],
                    prefix: String::new(),
                    created_at: 165,
                    expires_at: 270,
                    groups: Default::default(),
                    virtual_ip: None,
                    successor_of: None,
                    expected_key: Some(fixtures::key(1)),
                    login: Some(first),
                })
                .is_err(),
            "每个申请只能关联一张令牌"
        );
        store.consume_token(token, 180).unwrap();
        store.join_login(first, token, 180).unwrap();
        let joined = store.login(first).unwrap().unwrap();
        assert_eq!(
            (joined.state, joined.decided_at, joined.issued_at, joined.joined_at, joined.ended_at),
            (LoginState::Joined, Some(150), Some(160), Some(180), Some(180))
        );
    }

    #[test]
    fn a_request_is_found_by_its_secret_and_by_its_code_while_it_waits() {
        let (store, network, _) = store_with_nodes(1);
        let id = store.insert_login(&new(1, "BCDFGHJK")).unwrap();
        let found = store.login_by_poll(&[1; DIGEST_LEN]).unwrap().unwrap();
        assert_eq!((found.id, found.state, found.public_key), (id, LoginState::Pending, PublicKey::from_bytes([1; 32])));
        assert!(found.is_pending(699) && !found.is_pending(700));
        assert_eq!(store.pending_login_by_code("BCDFGHJK").unwrap().map(|record| record.id), Some(id));
        assert_eq!(store.login_by_poll(&[2; DIGEST_LEN]).unwrap(), None);
        assert_eq!(store.count_pending_logins(200).unwrap(), 1);
        assert_eq!(store.count_pending_logins(700).unwrap(), 0, "过期的不算");

        assert!(store.decide_login(id, 150, &alice(), Some(&LoginTarget { network, name: "office".into(), groups: vec![] }), 760).unwrap());
        assert!(!store.decide_login(id, 160, &alice(), None, 700).unwrap(), "有了结局就不再改");
        assert_eq!(store.pending_login_by_code("BCDFGHJK").unwrap(), None, "批准了就不按短码找了");
        let approved = store.login(id).unwrap().unwrap();
        assert_eq!((approved.state, approved.decided_at, approved.network), (LoginState::Approved, Some(150), Some(network)));
        assert_eq!(approved.identity, Some(alice()));
        assert!(approved.network_name.is_some());

        // 同一个短码可以给新的申请用了。
        let again = store.insert_login(&new(3, "BCDFGHJK")).unwrap();
        assert_ne!(again, id);
        assert!(store.insert_login(&new(4, "BCDFGHJK")).is_err(), "还在等着的申请之间短码不重复");
        assert!(store.insert_login(&new(3, "ZZZZZZZZ")).is_err(), "轮询秘密不重复");
    }

    #[test]
    fn a_request_points_at_its_token_and_both_outlive_each_other() {
        let (store, network, _) = store_with_nodes(1);
        let id = store.insert_login(&new(1, "BCDFGHJK")).unwrap();
        assert!(store.decide_login(id, 150, &alice(), Some(&LoginTarget { network, name: "office".into(), groups: vec![] }), 760).unwrap());
        let token = insert_login_token(&store, network, id, 1);
        store.issue_login(id, token, 160).unwrap();
        let record = store.token(token).unwrap().unwrap();
        assert_eq!(
            (record.login, record.expected_key, record.state),
            (Some(id), Some(PublicKey::from_bytes([1; 32])), TokenState::Pending)
        );
        assert_eq!(store.login(id).unwrap().unwrap().token, Some(token));

        assert!(store.delete_token(token).unwrap());
        assert_eq!(store.login(id).unwrap().unwrap().token, None, "令牌收回了，申请还在");
        assert!(store.end_login(id, LoginState::Cancelled, 170).unwrap());
        assert!(!store.end_login(id, LoginState::Cancelled, 180).unwrap(), "取消过的不再改");
        let cancelled = store.login(id).unwrap().unwrap();
        assert_eq!((cancelled.decided_at, cancelled.ended_at), (Some(150), Some(170)));
    }

    #[test]
    fn deleting_the_network_leaves_the_request_without_one() {
        let (store, network, _) = store_with_nodes(0);
        let id = store.insert_login(&new(1, "BCDFGHJK")).unwrap();
        assert!(store.decide_login(id, 150, &alice(), Some(&LoginTarget { network, name: "office".into(), groups: vec![] }), 760).unwrap());
        store.delete_network(network).unwrap();
        let record = store.login(id).unwrap().unwrap();
        assert_eq!((record.state, record.network, record.network_name), (LoginState::Approved, None, None));
    }

    #[test]
    fn ended_requests_are_purged_after_the_retention() {
        let (store, network, _) = store_with_nodes(1);
        store.insert_login(&new(1, "BCDFGHJK")).unwrap();
        let denied = store.insert_login(&new(2, "CDFGHJKL")).unwrap();
        assert!(store.decide_login(denied, 200, &alice(), None, 700).unwrap());
        let approved = store.insert_login(&new(3, "DFGHJKLM")).unwrap();
        let target = LoginTarget { network, name: "office".into(), groups: vec![] };
        assert!(store.decide_login(approved, 650, &alice(), Some(&target), 750).unwrap());
        assert_eq!(store.login(denied).unwrap().unwrap().ended_at, Some(200));
        assert_eq!(store.purge_logins(199 + RETENTION_SECS).unwrap(), 0);
        assert_eq!(store.purge_logins(200 + RETENTION_SECS).unwrap(), 1);
        assert_eq!(store.purge_logins(700 + RETENTION_SECS).unwrap(), 1);
        assert_eq!(store.purge_logins(749 + RETENTION_SECS).unwrap(), 0);
        assert_eq!(store.purge_logins(750 + RETENTION_SECS).unwrap(), 1);
        assert_eq!(store.logins(None, 1).unwrap(), Vec::new());
    }

    #[test]
    fn what_the_admin_sees_marks_a_stale_request_expired() {
        let (store, _, _) = store_with_nodes(1);
        let id = store.insert_login(&new(1, "BCDFGHJK")).unwrap();
        let record = store.login(id).unwrap().unwrap();
        assert_eq!(login_at(record.clone(), 699).state, LoginState::Pending);
        let shown = login_at(record, 700);
        assert_eq!((shown.state, shown.user_code.as_str(), shown.decided_by), (LoginState::Expired, "BCDF-GHJK", None));
        assert_eq!((shown.decided_at, shown.ended_at), (None, Some(700)));
    }
}
