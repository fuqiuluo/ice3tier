//! 浏览器授权入网（见 [`crate::login`]）在 controller 里的那一半：收申请，批准、拒绝，设备来领令牌，取消。
//!
//! 设备领到的是一张普通的注册令牌，只多了两样：只认申请里的公钥（`expected_key`），指回申请（`login`）。令牌的一次性密钥
//! 由轮询秘密推出来（[`token_secret`]），库里两样都只存哈希：回答丢了的设备再问一次，拿到的还是同一张令牌，不会多出
//! 第二张；数据库里看不到能用的秘密。
//!
//! 确认页、批准、领取、注册共用同一份规则。批准时冻结确认页上的网络与分组，之后只要授权范围改变，
//! 就必须重新申请。签发和注册各有独立的状态，令牌被删后不能重新签发。

use std::collections::BTreeSet;

use i3t_model::admin::{GroupId, LogRef, LoginRequestInfo, LoginState, NetworkId, RefKind, Timestamp, action};
use i3t_model::control::EnrollToken;
use i3t_model::login::{GRANT_SECS, Polled, Start, USER_CODE_ALPHABET, USER_CODE_LEN, display_user_code, fingerprint};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::json;

use super::{Controller, Inner};
use crate::error::{Entity, Error};
use crate::login::{Grant, Policy};
use crate::secret;
pub use crate::store::LoginTarget as Choice;
use crate::store::{LoginIdentity, LoginRecord, NetworkRecord, NewLogin, NewToken, Store, TokenRecord, folded, login_at};

/// 申请多久没有人批准就过期。
pub const LOGIN_LIFETIME_SECS: u64 = 10 * 60;
/// 设备至少隔多少秒轮询一次。
pub const POLL_INTERVAL_SECS: u64 = 5;
/// 同一时刻最多有这么多个申请在等人批准。谁都能来申请，不限的话数据库会被撑满。
pub const MAX_PENDING_LOGINS: u64 = 1000;
/// 由轮询秘密推出令牌密钥时用的标签。
const TOKEN_SECRET_LABEL: &[u8] = b"i3t login enrollment token";

/// 设备接口出的错。
#[derive(Debug)]
pub enum LoginFailure {
    /// 在等人批准的申请太多。
    TooMany,
    /// 没有这个申请（轮询秘密不对，或者已经清掉了）。
    NotFound,
    Internal(Error),
}

impl<E: Into<Error>> From<E> for LoginFailure {
    fn from(error: E) -> Self {
        Self::Internal(error.into())
    }
}

/// 批准、拒绝没有做成的原因。给浏览器里的人看。
#[derive(Debug)]
pub enum ReviewFailure {
    /// 申请已经有结局了，或者过期了：现在的样子。
    Settled(LoginState),
    /// 这个人不能往这个网络加设备（规则不允许，或者网络没有了）。
    Forbidden,
    /// 规则里说的分组在这个网络里没有：要管理员改配置。
    MissingGroup(String),
    /// 这台设备的公钥已经是一个节点了。
    AlreadyNode,
    AlreadyApproved,
    ExpiredIdentity,
    Internal(Error),
}

impl<E: Into<Error>> From<E> for ReviewFailure {
    fn from(error: E) -> Self {
        Self::Internal(error.into())
    }
}

/// 收下的申请。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginStarted {
    pub poll_secret: String,
    /// 整理过的短码（没有 `-`）。
    pub user_code: String,
    pub expires_in: u64,
}

impl Controller {
    /// 收一个申请：生成轮询秘密和短码。
    ///
    /// # Errors
    ///
    /// 在等人批准的申请已经太多（[`MAX_PENDING_LOGINS`]），或者写不进数据库。
    pub fn start_login(&self, start: &Start, remote: Option<String>) -> Result<LoginStarted, LoginFailure> {
        let poll_secret = secret::generate()?;
        let mut inner = self.lock();
        let now = inner.clock.now();
        inner.store.atomically(|store| {
            if store.count_pending_logins(now)? >= MAX_PENDING_LOGINS {
                return Err(LoginFailure::TooMany);
            }
            // 短码只在还在等着的申请之间不重复（过期了还没清掉的也算）。20 的 8 次方种，撞上了换一个。
            let user_code = loop {
                let code = user_code()?;
                if store.pending_login_by_code(&code)?.is_none() {
                    break code;
                }
            };
            let new = NewLogin {
                poll_hash: secret::sha256(poll_secret.as_bytes()),
                user_code: user_code.clone(),
                device: start.device.clone(),
                platform: start.platform.clone(),
                client: start.client.clone(),
                public_key: start.public_key,
                remote,
                created_at: now,
                expires_at: now.saturating_add(LOGIN_LIFETIME_SECS),
            };
            store.insert_login(&new)?;
            Ok(LoginStarted { poll_secret: poll_secret.clone(), user_code, expires_in: LOGIN_LIFETIME_SECS })
        })
    }

    /// 设备来问结果。批准了的，照当前的规则核对一遍，然后给它那张只认它公钥的令牌（第一次来时生成）。
    ///
    /// # Errors
    ///
    /// 没有这个申请，或者读写数据库失败。
    pub fn poll_login(&self, poll_secret: &str) -> Result<Polled, LoginFailure> {
        let mut inner = self.lock();
        let now = inner.clock.now();
        let record = inner.store.login_by_poll(&secret::sha256(poll_secret.as_bytes()))?.ok_or(LoginFailure::NotFound)?;
        match record.state_at(now) {
            LoginState::Pending => Ok(Polled::Pending),
            LoginState::Denied | LoginState::Withdrawn => Ok(Polled::Denied),
            LoginState::Cancelled => Ok(Polled::Cancelled),
            LoginState::Approved | LoginState::Issued | LoginState::Joined => {
                let Inner { store, login_policy, .. } = &mut *inner;
                let secret = token_secret(poll_secret);
                let token = EnrollToken {
                    secret,
                    controller: self.public_addr.clone(),
                    key: self.public_key(),
                    expected_key: Some(record.public_key),
                };
                Ok(store.atomically(|store| claim(store, &record, login_policy.as_ref(), now, &token))?)
            }
            LoginState::Expired | LoginState::Unknown => Ok(Polled::Expired),
        }
    }

    /// 设备不等了，收回没用掉的令牌。返回实际终态，注册先提交时仍是已注册。
    ///
    /// # Errors
    ///
    /// 没有这个申请，或者读写数据库失败。
    pub fn cancel_login(&self, poll_secret: &str) -> Result<LoginState, LoginFailure> {
        let mut inner = self.lock();
        let now = inner.clock.now();
        let hash = secret::sha256(poll_secret.as_bytes());
        inner.store.atomically(|store| {
            let record = store.login_by_poll(&hash)?.ok_or(LoginFailure::NotFound)?;
            // 公开入口未获批的申请只更新状态，不用匿名请求挤掉操作记录。
            let log = record.identity.is_some().then_some(action::LOGIN_CANCEL);
            end(store, &record, LoginState::Cancelled, now, log)?;
            Ok(store.login(record.id)?.ok_or(LoginFailure::NotFound)?.state_at(now))
        })
    }

    /// 浏览器里输入的短码对应的、还在等人批准的申请。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn waiting_login(&self, user_code: &str) -> Result<Option<LoginRecord>, Error> {
        let inner = self.lock();
        let now = inner.clock.now();
        Ok(inner.store.pending_login_by_code(user_code)?.filter(|record| record.is_pending(now)))
    }

    /// 一个申请现在的样子（浏览器里的确认页要用）。过期了的标成过期。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn login_request(&self, id: u32) -> Result<Option<(LoginRecord, LoginState)>, Error> {
        let inner = self.lock();
        let now = inner.clock.now();
        Ok(inner.store.login(id)?.map(|record| {
            let state = record.state_at(now);
            (record, state)
        }))
    }

    /// 这个人在浏览器里能选的网络：规则允许的、现在有的，规则说的分组也都在。按网络的名字排。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn login_choices(&self, identity: &LoginIdentity) -> Result<Vec<Choice>, Error> {
        let inner = self.lock();
        if identity.expires_at <= inner.clock.now() {
            return Ok(Vec::new());
        }
        let Some(policy) = &inner.login_policy else { return Ok(Vec::new()) };
        let mut choices = Vec::new();
        for grant in policy.grants(identity) {
            if let Some(network) = inner.store.network_by_name(&grant.network)? {
                match resolve(&inner.store, &network, &grant) {
                    Ok(target) => choices.push(target),
                    Err(Missing::Group(_)) => continue,
                    Err(Missing::Store(error)) => return Err(error.into()),
                }
            }
        }
        Ok(choices)
    }

    /// 只批准确认页实际显示的网络和分组。浏览器只提交网络编号，完整的选择保存在服务端。
    ///
    /// # Errors
    ///
    /// 申请或身份过期、授权范围改变、同一公钥已经入网或获批、读写数据库失败。
    pub fn approve_login(&self, id: u32, identity: &LoginIdentity, choice: &Choice) -> Result<(), ReviewFailure> {
        let mut inner = self.lock();
        let now = inner.clock.now();
        let Inner { store, login_policy, .. } = &mut *inner;
        let policy = login_policy.as_ref().ok_or(ReviewFailure::Forbidden)?;
        store.atomically(|store| {
            let record = store.login(id)?.ok_or(ReviewFailure::Settled(LoginState::Unknown))?;
            if !record.is_pending(now) {
                return Err(ReviewFailure::Settled(record.state_at(now)));
            }
            if identity.expires_at <= now {
                return Err(ReviewFailure::ExpiredIdentity);
            }
            let network = store.network(choice.network)?.ok_or(ReviewFailure::Forbidden)?;
            let grant = policy.grant(identity, &network.name).ok_or(ReviewFailure::Forbidden)?;
            let target = resolve(store, &network, &grant).map_err(|missing| match missing {
                Missing::Group(name) => ReviewFailure::MissingGroup(name),
                Missing::Store(error) => ReviewFailure::Internal(error.into()),
            })?;
            if &target != choice {
                return Err(ReviewFailure::Forbidden);
            }
            if store.node_by_key(&record.public_key)?.is_some() {
                return Err(ReviewFailure::AlreadyNode);
            }
            store.release_expired_login(record.public_key, now)?;
            if !store.open_grants(Some(record.public_key), now)?.is_empty() {
                return Err(ReviewFailure::AlreadyApproved);
            }
            let deadline = now.saturating_add(GRANT_SECS).min(identity.expires_at);
            if !store.decide_login(id, now, identity, Some(choice), deadline)? {
                return Err(ReviewFailure::Settled(LoginState::Unknown));
            }
            let groups = &choice.groups;
            let group_names: Vec<_> = groups.iter().map(|group| json!({ "group": group.id, "group_name": group.name })).collect();
            store.log_refs(
                now,
                Some(network.id),
                action::LOGIN_APPROVE,
                &format!(
                    "{} 在浏览器里批准设备 {}（{}，公钥 {}）加入网络 {}",
                    identity.display(),
                    record.device,
                    record.platform,
                    fingerprint(&record.public_key),
                    network.name
                ),
                &[LogRef::new(RefKind::Network, network.id.0)],
                json!({
                    "request": id,
                    "device": record.device,
                    "platform": record.platform,
                    "key": fingerprint(&record.public_key),
                    "network": network.id,
                    "network_name": network.name,
                    "groups": group_names,
                    "user": identity.display(),
                    "issuer": identity.issuer,
                    "subject": identity.subject,
                }),
            )?;
            Ok(())
        })
    }

    /// 在浏览器里拒绝。
    ///
    /// # Errors
    ///
    /// 申请已经有结局或者过期了，或者读写数据库失败。
    pub fn deny_login(&self, id: u32, identity: &LoginIdentity) -> Result<(), ReviewFailure> {
        let mut inner = self.lock();
        let now = inner.clock.now();
        inner.store.atomically(|store| {
            let record = store.login(id)?.ok_or(ReviewFailure::Settled(LoginState::Unknown))?;
            if !record.is_pending(now) {
                return Err(ReviewFailure::Settled(record.state_at(now)));
            }
            if identity.expires_at <= now {
                return Err(ReviewFailure::ExpiredIdentity);
            }
            if !store.decide_login(id, now, identity, None, record.expires_at)? {
                return Err(ReviewFailure::Settled(LoginState::Unknown));
            }
            store.log(
                now,
                None,
                action::LOGIN_DENY,
                &format!("{} 在浏览器里拒绝了设备 {}（{}）", identity.display(), record.device, record.platform),
                json!({
                    "request": id,
                    "device": record.device,
                    "platform": record.platform,
                    "key": fingerprint(&record.public_key),
                    "user": identity.display(),
                    "issuer": identity.issuer,
                    "subject": identity.subject,
                }),
            )?;
            Ok(())
        })
    }

    /// 管理 API 默认页，按申请编号倒序。结束了的留 30 天。
    ///
    /// # Errors
    ///
    /// 读数据库失败。
    pub fn logins(&self) -> Result<Vec<LoginRequestInfo>, Error> {
        self.logins_before(None, crate::admin::DEFAULT_LOG_LIMIT)
    }

    /// 给管理员翻页。读出这一页就释放 controller 锁。
    pub(crate) fn logins_before(&self, before: Option<u32>, limit: u32) -> Result<Vec<LoginRequestInfo>, Error> {
        let (records, now) = {
            let inner = self.lock();
            (inner.store.logins(before, limit.min(crate::admin::MAX_LOG_LIMIT))?, inner.clock.now())
        };
        Ok(records.into_iter().map(|record| login_at(record, now)).collect())
    }

    /// 管理员取消一个申请：还在等着的不能再批准，批准了的领不走令牌，已经领走、还没用掉的令牌收回。
    /// 已经用它加入的节点不受影响，要撤销它照常删节点。
    ///
    /// # Errors
    ///
    /// 没有这个申请，或者读写数据库失败。
    pub fn cancel_login_request(&self, id: u32) -> Result<LoginRequestInfo, Error> {
        let mut inner = self.lock();
        let now = inner.clock.now();
        inner.store.atomically(|store| {
            let record = store.login(id)?.ok_or(Error::NotFound(Entity::Login))?;
            end(store, &record, LoginState::Cancelled, now, Some(action::LOGIN_CANCEL))?;
            let record = store.login(id)?.ok_or(Error::NotFound(Entity::Login))?;
            Ok(login_at(record, now))
        })
    }

    /// 启动时统一安装策略。复核失败时保持关闭，已入网节点和手工令牌不依赖它。
    pub(crate) fn configure_logins(&self, policy: Option<Policy>) -> Result<usize, Error> {
        let mut inner = self.lock();
        inner.login_policy = None;
        let now = inner.clock.now();
        let withdrawn = inner.store.atomically(|store| {
            let mut withdrawn = 0;
            if policy.is_none() {
                store.cancel_pending_logins(None, now)?;
            }
            for record in store.open_grants(None, now)? {
                if !authorized(store, &record, policy.as_ref(), now)? {
                    withdraw(store, &record, now)?;
                    withdrawn += 1;
                }
            }
            Ok::<_, Error>(withdrawn)
        })?;
        inner.login_policy = policy;
        Ok(withdrawn)
    }
}

/// 只有 Approved 可以签发。Issued 和 Joined 只返回原凭证，而且不会延长有效期。
fn claim(store: &Store, record: &LoginRecord, policy: Option<&Policy>, now: Timestamp, token: &EnrollToken) -> Result<Polled, Error> {
    let text = token.to_string();
    if record.state == LoginState::Joined {
        if record.expires_at <= now {
            return Ok(Polled::Expired);
        }
        let hash = secret::sha256(token.secret.as_bytes());
        if store.node_by_key(&record.public_key)?.is_none_or(|node| node.enrolled_with != Some(hash)) {
            return Ok(Polled::Cancelled);
        }
        return Ok(Polled::Approved { token: text, network: record.network_name.clone().unwrap_or_default() });
    }
    if !authorized(store, record, policy, now)? {
        withdraw(store, record, now)?;
        return Ok(Polled::Denied);
    }
    let target = record.target.as_ref().ok_or(Error::NotFound(Entity::Login))?;
    if record.state == LoginState::Issued {
        let issued = record.token.map(|id| store.token(id)).transpose()?.flatten();
        if issued.as_ref().is_none_or(|issued| !matches_token(record, issued)) {
            withdraw(store, record, now)?;
            return Ok(Polled::Denied);
        }
    } else {
        let prefix: String = text.chars().take(EnrollToken::VISIBLE_PREFIX_LEN).collect();
        let new = NewToken {
            network: target.network,
            secret_hash: secret::sha256(token.secret.as_bytes()),
            prefix: prefix.clone(),
            created_at: now,
            expires_at: record.expires_at,
            groups: target.groups.iter().map(|group| group.id).collect::<BTreeSet<GroupId>>(),
            virtual_ip: None,
            successor_of: None,
            expected_key: Some(record.public_key),
            login: Some(record.id),
        };
        let id = store.insert_token(&new)?;
        store.issue_login(record.id, id, now)?;
        let who = record.identity.as_ref().map(LoginIdentity::display).unwrap_or_default();
        let group_names: Vec<_> = target.groups.iter().map(|group| json!({ "group": group.id, "group_name": group.name })).collect();
        store.log_refs(
            now,
            Some(target.network),
            action::TOKEN_CREATE,
            &format!("为设备 {} 生成注册令牌 #{id}（{prefix}…），只认它的公钥（{who} 在浏览器里批准）", record.device),
            &[LogRef::new(RefKind::Token, id)],
            json!({
                "token": id,
                "prefix": prefix,
                "expires_at": new.expires_at,
                "groups": group_names,
                "virtual_ip": null,
                "successor_of": null,
                "login": record.id,
                "user": who,
                "issuer": record.identity.as_ref().map(|identity| &identity.issuer),
                "subject": record.identity.as_ref().map(|identity| &identity.subject),
            }),
        )?;
    }
    Ok(Polled::Approved { token: text, network: target.name.clone() })
}

/// 每次都按原来的网络编号查找，并对比批准时的完整范围。名称相同但编号不同也要重新批准。
fn authorized(store: &Store, record: &LoginRecord, policy: Option<&Policy>, now: Timestamp) -> Result<bool, Error> {
    let (Some(policy), Some(target), Some(identity)) = (policy, &record.target, &record.identity) else { return Ok(false) };
    if identity.expires_at <= now || record.network != Some(target.network) {
        return Ok(false);
    }
    let Some(network) = store.network(target.network)? else { return Ok(false) };
    let Some(grant) = policy.grant(identity, &network.name) else { return Ok(false) };
    match resolve(store, &network, &grant) {
        Ok(current) => Ok(&current == target),
        Err(Missing::Group(_)) => Ok(false),
        Err(Missing::Store(error)) => Err(error.into()),
    }
}

fn matches_token(record: &LoginRecord, token: &TokenRecord) -> bool {
    record.state == LoginState::Issued
        && record.token == Some(token.id)
        && token.login == Some(record.id)
        && token.used_at.is_none()
        && token.expected_key == Some(record.public_key)
        && token.expires_at == record.expires_at
        && token.successor_of.is_none()
        && token.virtual_ip.is_none()
        && record.target.as_ref().is_some_and(|target| {
            target.network == token.network
                && target.groups.iter().map(|g| g.id).collect::<BTreeSet<_>>() == token.groups.iter().map(|g| g.id).collect()
        })
}

/// 在注册事务内做最后一次核对。拒绝时也要提交授权收回的记录。
pub(super) fn accept_token(store: &Store, token: &TokenRecord, policy: Option<&Policy>, now: Timestamp) -> Result<bool, Error> {
    let Some(id) = token.login else { return Ok(token.expected_key.is_none()) };
    let Some(record) = store.login(id)? else { return Ok(false) };
    if record.state_at(now) != LoginState::Issued {
        return Ok(false);
    }
    if !matches_token(&record, token) || !authorized(store, &record, policy, now)? {
        withdraw(store, &record, now)?;
        return Ok(false);
    }
    store.join_login(id, token.id, now)?;
    Ok(true)
}

/// 注册、删除或继任节点时同时关闭同公钥的其它申请。新申请没有公钥所有权证明，不能靠发申请取消别人的授权。
pub(super) fn close_for_key(store: &Store, key: i3t_proto::PublicKey, now: Timestamp) -> Result<(), Error> {
    store.cancel_pending_logins(Some(key), now)?;
    for record in store.open_grants(Some(key), now)? {
        end(store, &record, LoginState::Cancelled, now, Some(action::LOGIN_CANCEL))?;
    }
    Ok(())
}

/// 网络删除或分组改名、删除时，立即收回所有依赖它的未完成授权，恢复旧名称也不再生效。
pub(super) fn withdraw_target(store: &Store, network: NetworkId, group: Option<GroupId>, now: Timestamp) -> Result<(), Error> {
    for record in store.open_grants(None, now)? {
        if record.network == Some(network)
            && group.is_none_or(|id| record.target.as_ref().is_some_and(|target| target.groups.iter().any(|g| g.id == id)))
        {
            withdraw(store, &record, now)?;
        }
    }
    Ok(())
}

pub(super) fn cancel_token(store: &Store, id: u32, now: Timestamp) -> Result<(), Error> {
    if let Some(record) = store.login(id)? {
        end(store, &record, LoginState::Cancelled, now, Some(action::LOGIN_CANCEL))?;
    }
    Ok(())
}

fn withdraw(store: &Store, record: &LoginRecord, now: Timestamp) -> Result<(), Error> {
    end(store, record, LoginState::Withdrawn, now, Some(action::LOGIN_WITHDRAWN))
}

enum Missing {
    Group(String),
    Store(crate::store::StoreError),
}

/// 规则说的分组（名字，不分大小写）在这个网络里对应的分组。内置的 `All` 不算：每个节点本来就在里面。
fn resolve(store: &Store, network: &NetworkRecord, grant: &Grant) -> Result<Choice, Missing> {
    let groups = store.groups(network.id).map_err(Missing::Store)?;
    let mut groups = grant
        .groups
        .iter()
        .filter_map(|name| {
            let found = groups.iter().find(|group| folded(&group.name) == folded(name));
            match found {
                Some(group) if group.builtin => None,
                Some(group) => Some(Ok(group.to_ref())),
                None => Some(Err(Missing::Group(name.clone()))),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    groups.sort_by_key(|group| group.id);
    groups.dedup_by_key(|group| group.id);
    Ok(Choice { network: network.id, name: network.name.clone(), groups })
}

/// 让申请作废（取消，或者权限收回了），收回已经领走、还没用掉的令牌。`logged` 时记一条操作。已经拒绝、取消的不变。
fn end(store: &Store, record: &LoginRecord, state: LoginState, now: Timestamp, logged: Option<&str>) -> Result<(), Error> {
    if !store.end_login(record.id, state, now)? {
        return Ok(());
    }
    if let Some(token) = record.token
        && store.token(token)?.is_some_and(|token| token.used_at.is_none() && token.login == Some(record.id))
    {
        store.delete_token(token)?;
    }
    let Some(action) = logged else { return Ok(()) };
    let who = record.identity.as_ref().map(LoginIdentity::display).unwrap_or_default();
    let detail = if action == action::LOGIN_WITHDRAWN {
        format!("已收回 {who} 批准设备 {} 入网的授权", record.device)
    } else {
        format!("取消了设备 {} 的浏览器入网申请（短码 {}）", record.device, display_user_code(&record.user_code))
    };
    store.log(
        now,
        record.network,
        action,
        &detail,
        json!({
            "request": record.id,
            "device": record.device,
            "platform": record.platform,
            "key": fingerprint(&record.public_key),
            "network": record.network,
            "network_name": record.network_name,
            "user": who,
            "issuer": record.identity.as_ref().map(|identity| &identity.issuer),
            "subject": record.identity.as_ref().map(|identity| &identity.subject),
        }),
    )?;
    Ok(())
}

/// 由轮询秘密推出令牌的一次性密钥：同一个申请无论来领几次都是同一张令牌。
fn token_secret(poll_secret: &str) -> String {
    use base64::Engine;
    let key = hmac::Key::new(hmac::HMAC_SHA256, poll_secret.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hmac::sign(&key, TOKEN_SECRET_LABEL))
}

/// 一个新的短码（整理过的写法）。
fn user_code() -> Result<String, Error> {
    let random = SystemRandom::new();
    let mut code = String::with_capacity(USER_CODE_LEN);
    while code.len() < USER_CODE_LEN {
        let mut byte = [0];
        random.fill(&mut byte).map_err(|_| Error::Random)?;
        // 只要 0..240：20 的整数倍，取余不偏向哪个字母。
        if usize::from(byte[0]) < 240 {
            code.push(char::from(USER_CODE_ALPHABET[usize::from(byte[0]) % USER_CODE_ALPHABET.len()]));
        }
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_codes_use_the_alphabet_and_read_back() {
        for _ in 0..200 {
            let code = user_code().unwrap();
            assert_eq!(i3t_model::login::normalize_user_code(&display_user_code(&code)).as_deref(), Some(code.as_str()));
        }
    }

    #[test]
    fn the_token_secret_follows_from_the_poll_secret_alone() {
        assert_eq!(token_secret("a"), token_secret("a"));
        assert_ne!(token_secret("a"), token_secret("b"));
        assert_ne!(token_secret("a"), "a");
        assert_eq!(token_secret("a").len(), 43);
    }
}
