//! 测试用的身份源：本机随机端口上一个最小的 OIDC 提供方（发现文档、登录、换令牌、公钥）。
//!
//! 打开登录的网址就当作 [`FakeIdp::sign_in_as`] 说的那个人登录了，马上带着授权码回到回调地址（没有人登录时回
//! `access_denied`）。换令牌时核对授权码只能用一次、回调地址、PKCE（S256）和客户端密钥（HTTP Basic），然后签一个
//! RS256 的 ID Token。签名用的是 `testdata/` 里一把固定的、只给测试用的 RSA 密钥（ring 生成不了 RSA 密钥）。
//! [`FakeIdp::tamper`] 让它签各种不该被接受的 ID Token。
//!
//! 它在自己的线程上跑：controller 和身份源之间的请求是阻塞的，测试的运行时卡住时它照样回答。

use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair, RsaKeyPair, RsaPublicKeyComponents};
use serde::Deserialize;
use serde_json::{Value, json};

/// 只给测试用的 RSA 私钥（PKCS#1 DER）。
const RSA_KEY: &[u8] = include_bytes!("testdata/rsa-test-key.der");
/// 签名公钥的编号。
pub const KID: &str = "test-rsa";
/// 这个身份源认的客户端。
pub const CLIENT_ID: &str = "ice3tier-test";
pub const CLIENT_SECRET: &str = "idp-secret";

/// 登录的那个人。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeUser {
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub groups: Vec<String>,
}

impl FakeUser {
    /// 邮箱核实过的一个人。
    #[must_use]
    pub fn verified(subject: &str, email: &str) -> Self {
        Self { subject: subject.to_owned(), email: Some(email.to_owned()), email_verified: true, groups: Vec::new() }
    }
}

/// 让身份源签一个不该被接受的 ID Token。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tamper {
    #[default]
    None,
    WrongNonce,
    WrongAudience,
    WrongParty,
    MissingIssuedAt,
    FutureIssuedAt,
    WrongIssuer,
    Expired,
    BadSignature,
    /// `alg: none`，没有签名。
    AlgNone,
    /// 换成 HS256，拿公钥（JWK 里的 `n`）当密钥。
    Hmac,
    /// 用一把不在公钥列表里的 ES256 密钥签。
    UnknownKey,
}

/// 发出去还没换的授权码。
struct Issued {
    nonce: Option<String>,
    challenge: String,
    redirect: String,
    user: FakeUser,
}

#[derive(Default)]
struct World {
    user: Option<FakeUser>,
    tamper: Tamper,
    codes: HashMap<String, Issued>,
    /// 发现文档、公钥都回 503：身份源"挂了"。
    down: bool,
    /// 换令牌的请求来过几次。
    exchanges: usize,
    /// 发过几个授权码。
    issued: usize,
}

struct Shared {
    issuer: String,
    world: Mutex<World>,
}

impl Shared {
    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 跑着的测试身份源。丢掉它不会停下它的线程：测试进程结束时一起结束。
pub struct FakeIdp {
    pub issuer: String,
    shared: Arc<Shared>,
}

impl FakeIdp {
    /// 在本机的随机端口上开一个。
    ///
    /// # Panics
    ///
    /// 绑不了端口、开不了线程。
    #[must_use]
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定端口");
        listener.set_nonblocking(true).expect("非阻塞");
        let addr: SocketAddr = listener.local_addr().expect("本地地址");
        let issuer = format!("http://{addr}");
        let shared = Arc::new(Shared { issuer: issuer.clone(), world: Mutex::default() });
        let state = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("fake-idp".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("运行时");
                runtime.block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(listener).expect("监听");
                    let router = Router::new()
                        .route("/.well-known/openid-configuration", get(discovery))
                        .route("/authorize", get(authorize))
                        .route("/token", post(token))
                        .route("/jwks", get(jwks))
                        .with_state(state);
                    axum::serve(listener, router).await.expect("测试身份源");
                });
            })
            .expect("开线程");
        Self { issuer, shared }
    }

    /// 之后登录的是这个人；`None` 是没有人登录（在身份源那里取消了）。
    pub fn sign_in_as(&self, user: Option<FakeUser>) {
        self.shared.world().user = user;
    }

    pub fn tamper(&self, tamper: Tamper) {
        self.shared.world().tamper = tamper;
    }

    pub fn set_down(&self, down: bool) {
        self.shared.world().down = down;
    }

    /// 换令牌的请求来过几次。
    #[must_use]
    pub fn exchanges(&self) -> usize {
        self.shared.world().exchanges
    }

    /// 一份指向它的配置文件：入口在 `listen`，入网地址是那里的 HTTP；`allow` 是 `[[allow]]` 规则（TOML）。
    #[must_use]
    pub fn config_text(&self, listen: SocketAddr, allow: &str) -> String {
        format!(
            "listen = \"{listen}\"\npublic_url = \"http://{listen}\"\n\n[oidc]\nissuer = \"{}\"\nclient_id = \"{CLIENT_ID}\"\n\
             client_secret = \"{CLIENT_SECRET}\"\nscopes = [\"email\", \"groups\"]\nname = \"Test IdP\"\n\n{allow}\n",
            self.issuer
        )
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs())
}

async fn discovery(State(shared): State<Arc<Shared>>) -> Response {
    if shared.world().down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let issuer = &shared.issuer;
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/jwks"),
        "id_token_signing_alg_values_supported": ["RS256", "ES256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic"],
        "code_challenge_methods_supported": ["S256"],
        "response_types_supported": ["code"],
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: String,
    #[serde(default)]
    nonce: Option<String>,
    code_challenge: String,
    code_challenge_method: String,
}

async fn authorize(State(shared): State<Arc<Shared>>, Query(query): Query<AuthorizeQuery>) -> Response {
    let fine = query.response_type == "code"
        && query.client_id == CLIENT_ID
        && query.code_challenge_method == "S256"
        && query.scope.split(' ').any(|scope| scope == "openid");
    if !fine {
        return (StatusCode::BAD_REQUEST, "bad authorization request").into_response();
    }
    let mut world = shared.world();
    let location = match world.user.clone() {
        Some(user) => {
            world.issued += 1;
            let code = format!("code-{}", world.issued);
            let issued = Issued { nonce: query.nonce, challenge: query.code_challenge, redirect: query.redirect_uri.clone(), user };
            world.codes.insert(code.clone(), issued);
            format!("{}?code={code}&state={}", query.redirect_uri, query.state)
        }
        None => format!("{}?error=access_denied&state={}", query.redirect_uri, query.state),
    };
    (StatusCode::FOUND, [(header::LOCATION, location)]).into_response()
}

#[derive(Debug, Deserialize)]
struct TokenForm {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
}

fn oauth_error(error: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))).into_response()
}

async fn token(State(shared): State<Arc<Shared>>, headers: HeaderMap, Form(form): Form<TokenForm>) -> Response {
    let expected = format!("Basic {}", STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}")));
    if headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()) != Some(expected.as_str()) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid_client" }))).into_response();
    }
    let mut world = shared.world();
    world.exchanges += 1;
    if form.grant_type != "authorization_code" {
        return oauth_error("unsupported_grant_type");
    }
    // 授权码只能换一次。
    let Some(issued) = world.codes.remove(&form.code) else { return oauth_error("invalid_grant") };
    if issued.redirect != form.redirect_uri {
        return oauth_error("invalid_grant");
    }
    let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, form.code_verifier.as_bytes()));
    if challenge != issued.challenge {
        return oauth_error("invalid_grant");
    }
    let id_token = sign(&shared.issuer, &issued, world.tamper);
    Json(json!({ "access_token": "access", "token_type": "Bearer", "expires_in": 300, "id_token": id_token })).into_response()
}

fn sign(issuer: &str, issued: &Issued, tamper: Tamper) -> String {
    let now = now();
    let mut claims = json!({
        "iss": issuer,
        "sub": issued.user.subject,
        "aud": CLIENT_ID,
        "iat": now,
        "exp": now + 300,
        "nonce": issued.nonce,
        "email": issued.user.email,
        "email_verified": issued.user.email_verified,
        "groups": issued.user.groups,
        "name": "Test User",
    });
    match tamper {
        Tamper::WrongNonce => claims["nonce"] = json!("someone-elses"),
        Tamper::WrongParty => claims["azp"] = json!("another-client"),
        Tamper::MissingIssuedAt => {
            claims.as_object_mut().expect("ID Token 声明是 JSON 对象").remove("iat");
        }
        Tamper::FutureIssuedAt => claims["iat"] = json!(now + 180),
        Tamper::WrongAudience => claims["aud"] = json!("another-client"),
        Tamper::WrongIssuer => claims["iss"] = json!("https://evil.example.com"),
        Tamper::Expired => {
            claims["iat"] = json!(now - 1200);
            claims["exp"] = json!(now - 600);
        }
        _ => {}
    }
    let header = Header { kid: Some(KID.to_owned()), ..Header::new(Algorithm::RS256) };
    match tamper {
        Tamper::AlgNone => {
            let header = URL_SAFE_NO_PAD.encode(json!({ "alg": "none", "typ": "JWT", "kid": KID }).to_string());
            format!("{header}.{}.", URL_SAFE_NO_PAD.encode(claims.to_string()))
        }
        Tamper::Hmac => {
            let header = Header { kid: Some(KID.to_owned()), ..Header::new(Algorithm::HS256) };
            jsonwebtoken::encode(&header, &claims, &EncodingKey::from_secret(components().0.as_bytes())).expect("签名")
        }
        Tamper::UnknownKey => {
            let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).expect("生成密钥");
            let header = Header { kid: Some("other".to_owned()), ..Header::new(Algorithm::ES256) };
            jsonwebtoken::encode(&header, &claims, &EncodingKey::from_ec_der(pkcs8.as_ref())).expect("签名")
        }
        Tamper::BadSignature => {
            let token = jsonwebtoken::encode(&header, &claims, &EncodingKey::from_rsa_der(RSA_KEY)).expect("签名");
            let (signed, signature) = token.rsplit_once('.').expect("三段");
            let mut bytes = URL_SAFE_NO_PAD.decode(signature).expect("base64url");
            bytes[0] ^= 1;
            format!("{signed}.{}", URL_SAFE_NO_PAD.encode(bytes))
        }
        Tamper::None
        | Tamper::MissingIssuedAt
        | Tamper::FutureIssuedAt
        | Tamper::WrongParty
        | Tamper::WrongNonce
        | Tamper::WrongAudience
        | Tamper::WrongIssuer
        | Tamper::Expired => jsonwebtoken::encode(&header, &claims, &EncodingKey::from_rsa_der(RSA_KEY)).expect("签名"),
    }
}

/// 签名公钥的模数和指数（base64url）。
fn components() -> (String, String) {
    let pair = RsaKeyPair::from_der(RSA_KEY).expect("测试用的 RSA 密钥");
    let public = RsaPublicKeyComponents::<Vec<u8>>::from(pair.public());
    (URL_SAFE_NO_PAD.encode(public.n), URL_SAFE_NO_PAD.encode(public.e))
}

async fn jwks(State(shared): State<Arc<Shared>>) -> Response {
    if shared.world().down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let (n, e) = components();
    let random = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).expect("生成密钥");
    let ec = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &random).expect("读密钥");
    let point = ec.public_key().as_ref();
    let keys: Vec<Value> = vec![
        json!({ "kty": "RSA", "kid": KID, "use": "sig", "alg": "RS256", "n": n, "e": e }),
        // 一把加密用的公钥和一把读不懂的：都应该被跳过，不影响别的。
        json!({ "kty": "EC", "kid": "enc", "use": "enc", "crv": "P-256", "x": URL_SAFE_NO_PAD.encode(&point[1..33]), "y": URL_SAFE_NO_PAD.encode(&point[33..]) }),
        json!({ "kty": "weird", "kid": "future" }),
    ];
    Json(json!({ "keys": keys })).into_response()
}
