use std::path::Path;

use super::*;
use crate::login::LoginConfig;
use crate::login::testing::{FakeIdp, FakeUser, Tamper};

const ALLOW: &str = "[[allow]]\nnetwork = \"office\"\nemail_domains = [\"example.com\"]\n";

fn provider(idp: &FakeIdp) -> Provider {
    let config = LoginConfig::parse(&idp.config_text("127.0.0.1:20333".parse().unwrap(), ALLOW), Path::new(".")).unwrap();
    Provider::new(config.oidc.clone(), config.callback_url())
}

/// 像浏览器一样打开登录的网址，拿到身份源回调时带的授权码和 `state`。
fn sign_in(authorization: &Authorization) -> Result<(String, String), String> {
    let agent = ureq::Agent::config_builder().max_redirects(0).http_status_as_error(false).build().new_agent();
    let response = agent.get(&authorization.url).call().unwrap();
    let location = response.headers().get("location").expect("身份源让浏览器回到回调地址").to_str().unwrap().to_owned();
    assert!(location.starts_with("http://127.0.0.1:20333/login/callback?"), "{location}");
    let url = Url::parse(&location).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query.get("state"), Some(&authorization.state), "state 原样带回来");
    match query.get("code") {
        Some(code) => Ok((code.clone(), query["state"].clone())),
        None => Err(query.get("error").cloned().unwrap_or_default()),
    }
}

#[test]
fn a_signed_in_user_comes_back_with_verified_claims() {
    let idp = FakeIdp::start();
    let mut alice = FakeUser::verified("alice-1", "alice@example.com");
    alice.groups = vec!["ops".to_owned()];
    idp.sign_in_as(Some(alice));
    let provider = provider(&idp);
    let authorization = provider.authorize().unwrap();
    let url = Url::parse(&authorization.url).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["response_type"], "code");
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["scope"], "openid email groups");
    assert_eq!(query["nonce"], authorization.nonce);
    assert_eq!(query["redirect_uri"], "http://127.0.0.1:20333/login/callback");
    assert!(!authorization.url.contains(&authorization.verifier), "PKCE 的验证码不进网址");

    let (code, _) = sign_in(&authorization).unwrap();
    let identity = provider.finish(&code, &authorization.verifier, &authorization.nonce).unwrap();
    assert_eq!(identity.issuer, idp.issuer);
    assert_eq!(identity.subject, "alice-1");
    assert_eq!(identity.email.as_deref(), Some("alice@example.com"));
    assert!(identity.email_verified);
    assert_eq!(identity.groups, ["ops"]);
    assert_eq!(identity.name.as_deref(), Some("Test User"));

    // 授权码只能换一次。
    let again = provider.finish(&code, &authorization.verifier, &authorization.nonce).unwrap_err();
    assert!(matches!(again, OidcError::Refused(_)), "{again:?}");
}

#[test]
fn a_wrong_pkce_verifier_is_refused_by_the_provider() {
    let idp = FakeIdp::start();
    idp.sign_in_as(Some(FakeUser::verified("alice-1", "alice@example.com")));
    let provider = provider(&idp);
    let authorization = provider.authorize().unwrap();
    let (code, _) = sign_in(&authorization).unwrap();
    let other = provider.authorize().unwrap();
    let error = provider.finish(&code, &other.verifier, &authorization.nonce).unwrap_err();
    assert!(matches!(error, OidcError::Refused(_)), "{error:?}");
}

#[test]
fn id_tokens_that_must_not_count_are_refused() {
    for tamper in [
        Tamper::WrongNonce,
        Tamper::WrongAudience,
        Tamper::WrongParty,
        Tamper::MissingIssuedAt,
        Tamper::FutureIssuedAt,
        Tamper::WrongIssuer,
        Tamper::Expired,
        Tamper::BadSignature,
        Tamper::AlgNone,
        Tamper::Hmac,
        Tamper::UnknownKey,
    ] {
        let idp = FakeIdp::start();
        idp.sign_in_as(Some(FakeUser::verified("alice-1", "alice@example.com")));
        idp.tamper(tamper);
        let provider = provider(&idp);
        let authorization = provider.authorize().unwrap();
        let (code, _) = sign_in(&authorization).unwrap();
        let error = provider.finish(&code, &authorization.verifier, &authorization.nonce).unwrap_err();
        assert!(matches!(error, OidcError::BadToken(_)), "{tamper:?}: {error:?}");
    }
}

#[test]
fn nobody_signing_in_comes_back_as_an_error() {
    let idp = FakeIdp::start();
    idp.sign_in_as(None);
    let provider = provider(&idp);
    let authorization = provider.authorize().unwrap();
    assert_eq!(sign_in(&authorization), Err("access_denied".to_owned()));
}

#[test]
fn a_provider_that_is_down_or_lies_about_its_issuer_is_not_used() {
    let idp = FakeIdp::start();
    idp.set_down(true);
    let error = provider(&idp).authorize().err().unwrap();
    assert!(matches!(error, OidcError::BadAnswer(_)), "{error:?}");

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let gone = listener.local_addr().unwrap();
    drop(listener);
    let config = OidcConfig {
        issuer: format!("http://{gone}"),
        client_id: "x".into(),
        client_secret: None,
        scopes: vec!["openid".into()],
        ca_pem: None,
        name: "gone".into(),
    };
    let error = Provider::new(config, "http://127.0.0.1:20333/login/callback".into()).authorize().err().unwrap();
    assert!(matches!(error, OidcError::Unreachable(_)), "{error:?}");

    // 配置写的 issuer 和发现文档里的差一个 `/` 也不行。
    let idp = FakeIdp::start();
    let mut config = LoginConfig::parse(&idp.config_text("127.0.0.1:20333".parse().unwrap(), ALLOW), Path::new(".")).unwrap().oidc;
    config.issuer.push('/');
    let error = Provider::new(config, "http://127.0.0.1:20333/login/callback".into()).authorize().err().unwrap();
    assert!(matches!(error, OidcError::BadAnswer(_)), "{error:?}");
}

#[test]
fn concurrent_unknown_kids_share_the_new_key_set() {
    let idp = FakeIdp::start();
    let provider = provider(&idp);
    // 本地缓存还在有效期内，但没有身份源当前使用的公钥。
    provider.cache().keys = Some((Arc::new(Vec::new()), Instant::now()));
    let ready = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    assert!(provider.keys(false).unwrap().is_empty());
                    ready.wait();
                    provider.keys(true).unwrap()
                })
            })
            .collect();
        let sets: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
        assert!(pick(&sets[0], Some(crate::login::testing::KID), Algorithm::RS256).is_some());
        assert!(sets.iter().all(|keys| Arc::ptr_eq(keys, &sets[0])));
        assert!(Arc::ptr_eq(&provider.keys(false).unwrap(), &sets[0]));
    });
}

#[test]
fn failed_refresh_is_rate_limited_without_replacing_usable_keys() {
    let idp = FakeIdp::start();
    let provider = provider(&idp);
    let original = provider.keys(false).unwrap();
    idp.set_down(true);
    let failed = provider.keys(true).unwrap_err();
    idp.set_down(false);
    assert_eq!(provider.keys(true).unwrap_err(), failed);
    assert!(Arc::ptr_eq(&original, &provider.keys(false).unwrap()));
    provider.cache().refreshed = None;
    assert!(!Arc::ptr_eq(&original, &provider.keys(true).unwrap()));
}

#[test]
fn keys_are_picked_by_kid_and_algorithm_family() {
    let rsa: Jwk =
        serde_json::from_value(serde_json::json!({ "kty": "RSA", "kid": "a", "alg": "RS256", "n": "sXch", "e": "AQAB" })).unwrap();
    let other: Jwk = serde_json::from_value(serde_json::json!({ "kty": "RSA", "kid": "b", "n": "sXch", "e": "AQAB" })).unwrap();
    let keys = vec![rsa, other];
    assert!(pick(&keys, Some("a"), Algorithm::RS256).is_some());
    assert!(pick(&keys, Some("a"), Algorithm::PS256).is_none(), "公钥写明了只用于 RS256");
    assert!(pick(&keys, Some("b"), Algorithm::PS256).is_some());
    assert!(pick(&keys, Some("c"), Algorithm::RS256).is_none());
    assert!(pick(&keys, None, Algorithm::RS256).is_none(), "没有 kid 又有两把能用的，不猜");
    assert!(pick(&keys, Some("a"), Algorithm::ES256).is_none());
    assert!(truthy(&serde_json::json!("TRUE")) && truthy(&serde_json::json!(true)) && !truthy(&serde_json::json!("yes")));
}
