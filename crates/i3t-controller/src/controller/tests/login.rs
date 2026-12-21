//! 浏览器授权入网在 controller 里的那一半：申请、批准和拒绝、领令牌、按规则复核、取消和过期。不经过 HTTP 和身份源
//! （那些在 `tests/login.rs` 里）。

use std::collections::BTreeSet;

use i3t_model::admin::{LoginState, NetworkId, TokenState, action};
use i3t_model::control::{Declared, EnrollToken};
use i3t_model::login::{Polled, Start};
use i3t_proto::PublicKey;

use super::super::login::{LOGIN_LIFETIME_SECS, LoginStarted};
use super::super::testing::{Lab, REMOTE, hello};
use super::super::{Choice, LoginFailure, ReviewFailure};
use crate::Rejection;
use crate::login::{Policy, Rule};
use crate::store::LoginIdentity;

const ISSUER: &str = "https://idp.example.com";

fn person(subject: &str, email: &str) -> LoginIdentity {
    LoginIdentity {
        issuer: ISSUER.to_owned(),
        subject: subject.to_owned(),
        expires_at: u64::MAX,
        email: Some(email.to_owned()),
        email_verified: true,
        name: None,
        groups: Vec::new(),
    }
}

fn alice() -> LoginIdentity {
    person("alice-1", "alice@example.com")
}

/// alice 能往 office 加设备，进 laptops 分组。
fn policy() -> Policy {
    Policy {
        issuer: ISSUER.to_owned(),
        rules: vec![Rule {
            network: "office".to_owned(),
            groups: vec!["laptops".to_owned()],
            emails: BTreeSet::from(["alice@example.com".to_owned()]),
            ..Rule::default()
        }],
    }
}

/// 一个有 office 网络和 laptops 分组的实验室。
fn lab() -> (Lab, NetworkId) {
    let lab = Lab::new();
    let office = lab.network("office").id;
    lab.group(office, "laptops");
    lab.controller.configure_logins(Some(policy())).unwrap();
    (lab, office)
}

fn start(lab: &Lab, key: PublicKey) -> (LoginStarted, u32) {
    let start =
        Start { device: "mac-mini".to_owned(), platform: "macos-aarch64".to_owned(), public_key: key, client: "i3t/test".to_owned() };
    let started = lab.controller.start_login(&start, Some("192.0.2.9".to_owned())).unwrap();
    let id = lab.controller.waiting_login(&started.user_code).unwrap().expect("短码找得到申请").id;
    (started, id)
}

fn poll(lab: &Lab, started: &LoginStarted) -> Polled {
    lab.controller.poll_login(&started.poll_secret).unwrap()
}

fn office_choice(lab: &Lab) -> Choice {
    lab.controller.login_choices(&alice()).unwrap().pop().expect("alice 可以加入 office")
}

fn approved_token(polled: Polled) -> (EnrollToken, String) {
    match polled {
        Polled::Approved { token, network } => (token.parse().unwrap(), network),
        other => panic!("应该批准了：{other:?}"),
    }
}

#[test]
fn an_approved_request_hands_out_one_token_that_only_the_device_key_can_use() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (started, id) = start(&lab, key);
    assert_eq!(started.expires_in, LOGIN_LIFETIME_SECS);
    assert_eq!(poll(&lab, &started), Polled::Pending);

    let choices = lab.controller.login_choices(&alice()).unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!((choices[0].network, choices[0].groups[0].name.as_str()), (office, "laptops"));
    lab.controller.approve_login(id, &alice(), &choices[0]).unwrap();
    assert_eq!(choices[0].name, "office");

    let first = poll(&lab, &started);
    let (token, network) = approved_token(first.clone());
    assert_eq!((network.as_str(), token.key, token.controller.as_str()), ("office", lab.controller.public_key(), "ctl.example.com:20331"));
    assert_eq!(token.expected_key, Some(key));
    assert_eq!(poll(&lab, &started), first, "回答丢了再问一次，还是同一张令牌");
    let tokens = lab.controller.tokens(office, true).unwrap();
    assert_eq!(tokens.len(), 1, "只生成了一张：{tokens:?}");
    assert_eq!((tokens[0].expected_key, tokens[0].login), (Some(key), Some(id)));

    // 换了公钥：和没有令牌一样，也没把它用掉。
    let thief = lab.fresh_key();
    assert_eq!(lab.enroll(thief, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert_eq!(lab.controller.tokens(office, false).unwrap().len(), 1, "令牌还能用");

    let member = lab.enroll(key, &token.secret, Declared::default()).expect("申请里的公钥用得了");
    let laptops = lab.controller.groups(office).unwrap().into_iter().find(|group| group.name == "laptops").unwrap();
    assert!(laptops.nodes.iter().any(|node| node.id == member.id), "进了规则说的分组");
    assert_eq!(lab.controller.tokens(office, true).unwrap()[0].state, TokenState::Used);
    lab.controller.disconnect(member.session);
    // 回答丢了的节点拿着同一张令牌重试，还是这个节点。
    let again = lab.enroll(key, &token.secret, Declared::default()).expect("同一把公钥重试");
    assert_eq!(again.id, member.id);
    assert_eq!(poll(&lab, &started), first, "用掉之后再问也一样");

    let log = lab.controller.oplog(20).unwrap();
    let find = |name: &str| log.iter().find(|entry| entry.action == name).unwrap_or_else(|| panic!("没有 {name}：{log:#?}"));
    let approve = find(action::LOGIN_APPROVE);
    assert_eq!((approve.params["user"].as_str(), approve.params["network_name"].as_str()), (Some("alice@example.com"), Some("office")));
    assert_eq!(find(action::TOKEN_CREATE).params["login"], id);
    assert_eq!(find(action::NODE_ENROLL).params["login_user"], "alice@example.com");
    for entry in &log {
        let text = format!("{} {}", entry.detail, serde_json::Value::Object(entry.params.clone()));
        assert!(!text.contains(&started.poll_secret) && !text.contains(&token.secret), "记录里没有秘密：{text}");
    }

    let listed = lab.controller.logins().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].state, listed[0].decided_by.as_deref(), listed[0].network),
        (LoginState::Joined, Some("alice@example.com"), Some(office))
    );
    assert_eq!(listed[0].remote.as_deref(), Some("192.0.2.9"));
    assert_eq!(listed[0].ended_at, listed[0].joined_at);
}

#[test]
fn an_unverified_email_is_never_an_audit_alias() {
    let (mut lab, _) = lab();
    let mut policy = policy();
    policy.rules[0].subjects.insert("user-7".into());
    lab.controller.configure_logins(Some(policy)).unwrap();
    let identity = LoginIdentity { email_verified: false, name: Some("Alice".into()), ..person("user-7", "alice@example.com") };
    let key = lab.fresh_key();
    let (request, id) = start(&lab, key);
    let choice = lab.controller.login_choices(&identity).unwrap().pop().unwrap();
    lab.controller.approve_login(id, &identity, &choice).unwrap();
    let (token, _) = approved_token(poll(&lab, &request));
    lab.enroll(key, &token.secret, Declared::default()).unwrap();

    let listed = lab.controller.logins().unwrap().pop().unwrap();
    assert_eq!(listed.decided_by.as_deref(), Some("user-7"));
    assert_eq!((listed.issuer.as_deref(), listed.subject.as_deref()), (Some(ISSUER), Some("user-7")));
    let log = lab.controller.oplog(20).unwrap();
    for action in [action::LOGIN_APPROVE, action::TOKEN_CREATE, action::NODE_ENROLL] {
        let entry = log.iter().find(|entry| entry.action == action).unwrap();
        let prefix = if action == action::NODE_ENROLL { "login_" } else { "" };
        assert_eq!(entry.params[&format!("{prefix}issuer")], ISSUER);
        assert_eq!(entry.params[&format!("{prefix}subject")], "user-7");
        assert_eq!(entry.params[&format!("{prefix}user")], "user-7");
        assert!(!entry.detail.contains("alice@example.com"));
    }
}

#[test]
fn only_people_the_rules_name_can_approve_and_only_into_their_networks() {
    let (mut lab, office) = lab();
    let lab_network = lab.network("lab").id;
    let key = lab.fresh_key();
    let (started, id) = start(&lab, key);

    let choice = office_choice(&lab);
    let bob = person("bob-1", "bob@example.com");
    assert!(lab.controller.login_choices(&bob).unwrap().is_empty());
    assert!(matches!(lab.controller.approve_login(id, &bob, &choice), Err(ReviewFailure::Forbidden)));
    let unverified = LoginIdentity { email_verified: false, ..alice() };
    assert!(lab.controller.login_choices(&unverified).unwrap().is_empty(), "没核实过的邮箱不算");
    let elsewhere = LoginIdentity { issuer: "https://other.example.com".to_owned(), ..alice() };
    assert!(matches!(lab.controller.approve_login(id, &elsewhere, &choice), Err(ReviewFailure::Forbidden)));
    assert!(
        matches!(
            lab.controller.approve_login(id, &alice(), &Choice { network: lab_network, ..choice.clone() }),
            Err(ReviewFailure::Forbidden)
        ),
        "别的网络不行"
    );
    assert!(matches!(
        lab.controller.approve_login(id, &alice(), &Choice { network: NetworkId(999), ..choice.clone() }),
        Err(ReviewFailure::Forbidden)
    ));

    // 规则说的分组没有了：不列出来，批准不了。
    let mut missing = policy();
    missing.rules[0].groups.push("gone".to_owned());
    lab.controller.configure_logins(Some(missing)).unwrap();
    assert!(lab.controller.login_choices(&alice()).unwrap().is_empty());
    assert!(matches!(lab.controller.approve_login(id, &alice(), &choice), Err(ReviewFailure::MissingGroup(group)) if group == "gone"));

    lab.controller.configure_logins(Some(policy())).unwrap();
    // 公钥已经是一个节点的设备不能再加入。
    let existing = lab.join(office, &[]);
    let (_, taken) = start(&lab, existing.key);
    assert!(matches!(lab.controller.approve_login(taken, &alice(), &office_choice(&lab)), Err(ReviewFailure::AlreadyNode)));

    assert_eq!(poll(&lab, &started), Polled::Pending, "上面都没有改变申请");
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    assert!(matches!(lab.controller.approve_login(id, &alice(), &office_choice(&lab)), Err(ReviewFailure::Settled(LoginState::Approved))));
    assert!(matches!(lab.controller.deny_login(id, &alice()), Err(ReviewFailure::Settled(LoginState::Approved))));
}

#[test]
fn a_permission_withdrawn_after_approval_stops_the_token() {
    let (mut lab, office) = lab();
    let nobody = Policy { issuer: ISSUER.to_owned(), rules: Vec::new() };

    // 来领之前规则改了：不发令牌，申请作废。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    lab.controller.configure_logins(Some(nobody.clone())).unwrap();
    assert_eq!(poll(&lab, &started), Polled::Denied);
    lab.controller.configure_logins(Some(policy())).unwrap();
    assert_eq!(poll(&lab, &started), Polled::Denied, "作废了就不再复活");
    assert!(lab.controller.tokens(office, true).unwrap().is_empty());
    assert!(lab.controller.oplog(5).unwrap().iter().any(|entry| entry.action == action::LOGIN_WITHDRAWN));

    // 领走之后、加入之前规则改了（controller 重启时核对）：令牌收回，用不了了。
    let key = lab.fresh_key();
    let (started, id) = start(&lab, key);
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    let (token, _) = approved_token(poll(&lab, &started));
    assert_eq!(lab.controller.configure_logins(Some(policy())).unwrap(), 0, "规则没变时什么也不做");
    assert_eq!(lab.controller.configure_logins(Some(nobody)).unwrap(), 1);
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert_eq!(poll(&lab, &started), Polled::Denied);

    lab.controller.configure_logins(Some(policy())).unwrap();
    // 规则里的分组删掉了：一样不放进去。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    let laptops = lab.group(office, "laptops");
    lab.controller.delete_group(office, laptops).unwrap();
    assert_eq!(poll(&lab, &started), Polled::Denied);

    // 网络删掉了。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.group(office, "laptops");
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    lab.controller.delete_network(office).unwrap();
    assert_eq!(poll(&lab, &started), Polled::Denied);
}

#[test]
fn requests_expire_and_can_be_cancelled_by_the_device_or_the_admin() {
    let (mut lab, _) = lab();
    lab.controller.freeze_clock();

    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.controller.advance_clock(LOGIN_LIFETIME_SECS - 1);
    assert_eq!(poll(&lab, &started), Polled::Pending);
    lab.controller.advance_clock(1);
    assert_eq!(poll(&lab, &started), Polled::Expired);
    assert_eq!(lab.controller.cancel_login(&started.poll_secret).unwrap(), LoginState::Expired);
    assert!(lab.controller.waiting_login(&started.user_code).unwrap().is_none(), "过期了短码就找不到了");
    assert!(matches!(lab.controller.approve_login(id, &alice(), &office_choice(&lab)), Err(ReviewFailure::Settled(LoginState::Expired))));

    // 设备取消。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    assert_eq!(lab.controller.cancel_login(&started.poll_secret).unwrap(), LoginState::Cancelled);
    let ended = lab.controller.cancel_login_request(id).unwrap();
    assert_eq!((ended.decided_at, ended.ended_at), (None, Some(lab.controller.lock().clock.now())));
    assert_eq!(poll(&lab, &started), Polled::Cancelled);
    assert!(matches!(lab.controller.approve_login(id, &alice(), &office_choice(&lab)), Err(ReviewFailure::Settled(LoginState::Cancelled))));

    // 拒绝之后取消不改变结局。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.controller.deny_login(id, &alice()).unwrap();
    assert_eq!(lab.controller.cancel_login(&started.poll_secret).unwrap(), LoginState::Denied);
    assert_eq!(poll(&lab, &started), Polled::Denied);
    assert!(lab.controller.oplog(3).unwrap().iter().any(|entry| entry.action == action::LOGIN_DENY));

    // 管理员取消领走了的：令牌收回。
    let key = lab.fresh_key();
    let (started, id) = start(&lab, key);
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    let (token, _) = approved_token(poll(&lab, &started));
    let cancelled = lab.controller.cancel_login_request(id).unwrap();
    assert_eq!(cancelled.state, LoginState::Cancelled);
    assert_eq!(poll(&lab, &started), Polled::Cancelled);
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert!(lab.controller.oplog(3).unwrap().iter().any(|entry| entry.action == action::LOGIN_CANCEL));

    // 批准之后太久没来领。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    lab.controller.advance_clock(10 * 60 + 1);
    assert_eq!(poll(&lab, &started), Polled::Expired);

    // 领走了的令牌过期没用。
    let (started, id) = {
        let key = lab.fresh_key();
        start(&lab, key)
    };
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    approved_token(poll(&lab, &started));
    lab.controller.advance_clock(10 * 60);
    assert_eq!(poll(&lab, &started), Polled::Expired);

    assert!(matches!(lab.controller.poll_login("not-a-secret"), Err(LoginFailure::NotFound)));
    assert!(matches!(lab.controller.cancel_login("not-a-secret"), Err(LoginFailure::NotFound)));
}

fn issued(lab: &Lab, key: PublicKey) -> (LoginStarted, u32, EnrollToken) {
    let (request, id) = start(lab, key);
    lab.controller.approve_login(id, &alice(), &office_choice(lab)).unwrap();
    let (token, _) = approved_token(poll(lab, &request));
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Issued);
    (request, id, token)
}

#[test]
fn withdrawing_a_token_through_the_token_api_cannot_reissue_it() {
    let (mut lab, office) = lab();
    lab.controller.freeze_clock();
    let key = lab.fresh_key();
    let (request, id, token) = issued(&lab, key);
    let approved_at = lab.controller.lock().clock.now();
    let first = lab.controller.tokens(office, false).unwrap()[0].id;
    lab.controller.advance_clock(10);
    lab.controller.delete_token(office, first).unwrap();
    assert_eq!(poll(&lab, &request), Polled::Cancelled);
    assert!(lab.controller.tokens(office, true).unwrap().is_empty());
    let (record, state) = lab.controller.login_request(id).unwrap().unwrap();
    assert_eq!(state, LoginState::Cancelled);
    assert!(record.issued_at.is_some());
    assert_eq!((record.decided_at, record.ended_at), (Some(approved_at), Some(approved_at + 10)));
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
}

#[test]
fn approval_is_bound_to_the_reviewed_group_ids_and_the_exact_policy() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (request, id) = start(&lab, key);
    let shown = office_choice(&lab);
    lab.controller.delete_group(office, shown.groups[0].id).unwrap();
    lab.group(office, "laptops");
    assert!(matches!(lab.controller.approve_login(id, &alice(), &shown), Err(ReviewFailure::Forbidden)));
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    let mut wider = policy();
    lab.group(office, "admins");
    wider.rules[0].groups.push("admins".into());
    assert_eq!(lab.controller.configure_logins(Some(wider)).unwrap(), 1);
    assert_eq!(poll(&lab, &request), Polled::Denied);
    assert!(lab.controller.tokens(office, true).unwrap().is_empty());

    lab.controller.configure_logins(Some(policy())).unwrap();
    let (req, _, token) = issued(&lab, key);
    let mut narrower = policy();
    narrower.rules[0].groups.clear();
    assert_eq!(lab.controller.configure_logins(Some(narrower)).unwrap(), 1);
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert_eq!(poll(&lab, &req), Polled::Denied);
}

#[test]
fn deleting_a_group_withdraws_an_issued_token_even_without_another_poll() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (req, _, token) = issued(&lab, key);
    lab.controller.delete_group(office, lab.group(office, "laptops")).unwrap();
    lab.group(office, "laptops");
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert_eq!(poll(&lab, &req), Polled::Denied);
}

#[test]
fn registration_rechecks_and_commits_withdrawal_even_if_startup_review_did_not_run() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (request, id, token) = issued(&lab, key);
    // 直接改存储，跳过管理接口的主动收回，单独验证注册事务。
    let group = lab.group(office, "laptops");
    lab.controller.lock().store.delete_group(group).unwrap();
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Withdrawn);
    assert_eq!(lab.controller.cancel_login(&request.poll_secret).unwrap(), LoginState::Withdrawn);
    assert!(lab.controller.tokens(office, false).unwrap().is_empty());
    assert_eq!(poll(&lab, &request), Polled::Denied);
}

#[test]
fn only_one_approval_per_key_and_joined_history_survives_cancellation_and_removal() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (other, other_id) = start(&lab, key);
    let (request, id, token) = issued(&lab, key);
    let choice = office_choice(&lab);
    assert!(matches!(lab.controller.approve_login(other_id, &alice(), &choice), Err(ReviewFailure::AlreadyApproved)));
    let member = lab.enroll(key, &token.secret, Declared::default()).unwrap();
    assert_eq!(poll(&lab, &other), Polled::Cancelled);
    assert_eq!(lab.controller.cancel_login(&request.poll_secret).unwrap(), LoginState::Joined);
    let history = lab.controller.cancel_login_request(id).unwrap();
    assert_eq!(history.state, LoginState::Joined);
    assert!(history.joined_at.is_some() && history.issued_at.is_some());
    assert_eq!(history.groups, choice.groups);
    let (later, _) = start(&lab, key);
    lab.controller.disconnect(member.session);
    lab.controller.delete_node(office, member.id).unwrap();
    assert_eq!(poll(&lab, &later), Polled::Cancelled);
    assert_eq!(poll(&lab, &request), Polled::Cancelled);
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Joined);
    assert!(lab.controller.tokens(office, false).unwrap().is_empty());
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
}

#[test]
fn disabling_on_bind_only_withdraws_unfinished_browser_grants() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (request, _, token) = issued(&lab, key);
    let manual = lab.secret(office, &i3t_model::admin::CreateEnrollToken::default());
    let (pending, _) = start(&lab, key);
    let controller = std::sync::Arc::new(lab.controller);
    let options = crate::ServeOptions {
        node_listen: "127.0.0.1:0".parse().unwrap(),
        admin_listen: "127.0.0.1:0".parse().unwrap(),
        webui: Default::default(),
        follow_releases: false,
        login: None,
    };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let server = rt.block_on(crate::Server::bind(controller.clone(), options)).unwrap();
    assert!(server.login_addr().unwrap().is_none());
    drop(server);
    let mut lab = Lab::around(std::sync::Arc::into_inner(controller).unwrap());
    assert_eq!(poll(&lab, &pending), Polled::Cancelled);
    assert_eq!(poll(&lab, &request), Polled::Denied);
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    lab.enroll(key, &manual, Declared::default()).expect("手工令牌仍可注册");
}

#[test]
fn grant_deadline_is_bounded_by_identity_and_polling_cannot_extend_it() {
    let (mut lab, _) = lab();
    lab.controller.freeze_clock();
    let key = lab.fresh_key();
    let (req, id) = start(&lab, key);
    let now = lab.controller.lock().clock.now();
    let choice = office_choice(&lab);
    let expired = LoginIdentity { expires_at: now, ..alice() };
    assert!(lab.controller.login_choices(&expired).unwrap().is_empty());
    assert!(matches!(lab.controller.deny_login(id, &expired), Err(ReviewFailure::ExpiredIdentity)));
    assert!(matches!(lab.controller.approve_login(id, &expired, &choice), Err(ReviewFailure::ExpiredIdentity)));
    let short = LoginIdentity { expires_at: now + 30, ..alice() };
    lab.controller.approve_login(id, &short, &choice).unwrap();
    lab.controller.advance_clock(29);
    let (token, _) = approved_token(poll(&lab, &req));
    lab.controller.advance_clock(1);
    assert_eq!(poll(&lab, &req), Polled::Expired);
    assert_eq!(lab.controller.cancel_login_request(id).unwrap().state, LoginState::Expired);
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    let (_, id, _) = issued(&lab, key);
    lab.controller.advance_clock(120);
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Expired);
    issued(&lab, key);
}

#[test]
fn failed_token_deletion_rolls_back_device_cancellation() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (request, id, token) = issued(&lab, key);
    lab.controller.lock().store.block("keep_token", "DELETE ON enroll_tokens", None);
    assert!(lab.controller.cancel_login(&request.poll_secret).is_err());
    lab.controller.lock().store.unblock("keep_token", "enroll_tokens");
    let (record, state) = lab.controller.login_request(id).unwrap().unwrap();
    assert_eq!((state, record.ended_at), (LoginState::Issued, None));
    assert_eq!(approved_token(poll(&lab, &request)).0, token);
    assert_eq!(lab.controller.tokens(office, false).unwrap().len(), 1);
    assert_eq!(lab.controller.cancel_login(&request.poll_secret).unwrap(), LoginState::Cancelled);
    assert!(lab.controller.tokens(office, false).unwrap().is_empty());
}

#[test]
fn registration_recovery_outlives_login_history_but_ends_with_the_original_node() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    lab.controller.freeze_clock();
    let (_, _, token) = issued(&lab, key);
    let operation = crate::secret::sha256(token.secret.as_bytes());
    let member = lab.enroll(key, &token.secret, Declared::default()).unwrap();
    let controller = &lab.controller;
    controller.disconnect(member.session);
    controller.configure_logins(None).unwrap();
    controller.advance_clock(31 * 24 * 60 * 60);
    {
        let inner = controller.lock();
        let now = inner.clock.now();
        assert_eq!(inner.store.purge_expired_tokens(now).unwrap(), 1);
        assert_eq!(inner.store.purge_logins(now).unwrap(), 1);
    }
    let resolve = |lab: &Lab| {
        let (outbox, _inbox) = tokio::sync::mpsc::channel(64);
        lab.controller.resolve_enrollment(key, operation, &hello(Declared::default()), REMOTE, outbox)
    };
    let recovered = resolve(&lab).unwrap();
    assert_eq!(recovered.node, member.id);
    controller.disconnect(recovered);
    controller.delete_node(office, member.id).unwrap();
    let manual = lab.secret(office, &i3t_model::admin::CreateEnrollToken::default());
    let replacement = lab.enroll(key, &manual, Declared::default()).unwrap();
    assert_ne!(replacement.id, member.id);
    assert_eq!(resolve(&lab).err(), Some(Rejection::BadToken));
    lab.controller.disconnect(replacement.session);
}

#[test]
fn manual_registration_closes_only_browser_requests_for_the_same_key() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let other_key = lab.fresh_key();
    let (request, _, token) = issued(&lab, key);
    let (pending, _) = start(&lab, key);
    let (other, _, _) = issued(&lab, other_key);
    let manual = lab.secret(office, &i3t_model::admin::CreateEnrollToken::default());
    let member = lab.enroll(key, &manual, Declared::default()).unwrap();
    assert_eq!(poll(&lab, &pending), Polled::Cancelled);
    assert_eq!(poll(&lab, &request), Polled::Cancelled);
    assert!(matches!(poll(&lab, &other), Polled::Approved { .. }));
    let open = lab.controller.tokens(office, false).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].expected_key, Some(other_key));
    lab.controller.disconnect(member.session);
    lab.controller.delete_node(office, member.id).unwrap();
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
}

#[test]
fn cancellation_and_enrollment_agree_on_the_same_outcome() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (request, id, token) = issued(&lab, key);
    let controller = &lab.controller;
    let (outbox, _inbox) = tokio::sync::mpsc::channel(64);
    let (state, enrolled) = std::thread::scope(|scope| {
        let cancel = scope.spawn(|| controller.cancel_login(&request.poll_secret).unwrap());
        let joined = controller.enroll(key, &token.secret, &hello(Declared::default()), REMOTE, outbox);
        (cancel.join().unwrap(), joined)
    });
    match state {
        LoginState::Joined => {
            controller.disconnect(enrolled.unwrap());
            assert_eq!(controller.nodes(office).unwrap().len(), 1);
        }
        LoginState::Cancelled => {
            assert_eq!(enrolled.err(), Some(Rejection::BadToken));
            assert!(controller.nodes(office).unwrap().is_empty());
        }
        _ => panic!("注册和取消应有一方成功，实际为 {state:?}"),
    }
    assert_eq!(controller.cancel_login_request(id).unwrap().state, state);
    assert_eq!(controller.cancel_login(&request.poll_secret).unwrap(), state);
    assert!(controller.tokens(office, false).unwrap().is_empty());
}

#[test]
fn login_history_pages_have_an_exclusive_cursor_and_a_hard_limit() {
    use crate::admin::{DEFAULT_LOG_LIMIT, MAX_LOG_LIMIT};

    let (lab, _) = lab();
    lab.controller.lock().store.execute_batch(&format!(
        "INSERT INTO login_requests (poll_hash, user_code, device, platform, client, public_key, created_at, expires_at, state)
         SELECT decode(lpad(to_hex(i), 64, '0'), 'hex'), 'BCDFGHJK', 'host', 'linux', 'test',
                decode(repeat('00', 32), 'hex'), 100, 700, '\"expired\"'
         FROM generate_series(1, {}) AS i",
        MAX_LOG_LIMIT + 1
    ));
    let first = lab.controller.logins().unwrap();
    assert_eq!(first.len(), DEFAULT_LOG_LIMIT as usize);
    assert_eq!(first[0].id, MAX_LOG_LIMIT + 1);
    let next = lab.controller.logins_before(Some(first.last().unwrap().id), 2).unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!(next[0].id, first.last().unwrap().id - 1);
    assert!(lab.controller.logins_before(Some(1), 2).unwrap().is_empty());
    assert_eq!(lab.controller.logins_before(None, u32::MAX).unwrap().len(), MAX_LOG_LIMIT as usize);
}

#[test]
fn concurrent_collection_and_a_failed_node_insert_leave_exactly_one_retryable_token() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (request, id) = start(&lab, key);
    lab.controller.approve_login(id, &alice(), &office_choice(&lab)).unwrap();
    let controller = &lab.controller;
    let first = std::thread::scope(|scope| {
        let collect = || controller.poll_login(&request.poll_secret).unwrap();
        let other = scope.spawn(collect);
        let first = collect();
        assert_eq!(first, other.join().unwrap());
        first
    });
    let (token, _) = approved_token(first.clone());
    assert_eq!(controller.tokens(office, true).unwrap().len(), 1);

    lab.controller.lock().store.block("no_node", "INSERT ON nodes", None);
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::Internal));
    lab.controller.lock().store.unblock("no_node", "nodes");
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Issued);
    assert_eq!(poll(&lab, &request), first);
    lab.enroll(key, &token.secret, Declared::default()).expect("建节点失败时不消耗令牌");
    assert_eq!(lab.controller.nodes(office).unwrap().len(), 1);
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Joined);
}

#[test]
fn failed_startup_review_does_not_keep_the_old_policy() {
    let (mut lab, office) = lab();
    let key = lab.fresh_key();
    let (_, id, token) = issued(&lab, key);
    lab.controller.lock().store.block("no_review", "UPDATE ON login_requests", None);
    assert!(lab.controller.configure_logins(Some(Policy::default())).is_err());
    lab.controller.lock().store.unblock("no_review", "login_requests");
    assert!(lab.controller.login_choices(&alice()).unwrap().is_empty());
    assert_eq!(lab.enroll(key, &token.secret, Declared::default()).err(), Some(Rejection::BadToken));
    assert_eq!(lab.controller.login_request(id).unwrap().unwrap().1, LoginState::Withdrawn);
    assert!(lab.controller.tokens(office, false).unwrap().is_empty());
}
