//! controller 作为 OIDC 客户端：OAuth 2.0 授权码流程加 PKCE（S256），验 ID Token。
//!
//! 拼登录的网址、拿授权码换令牌用 `oauth2`；验 ID Token 用 `jsonwebtoken`（ring 做签名验证）。验的是：签名（公钥来自
//! 身份源发现文档里的 `jwks_uri`，只认非对称的算法）、`iss` 和配置的一字不差、`aud` 里有这个客户端（有多个时 `azp`
//! 也要是它）、没过期、`nonce` 是这次登录发出去的那个。`state` 和浏览器的绑定在 [`super::http`] 里查。
//!
//! 和身份源之间的请求都是同步的（ureq），调用方放在阻塞线程上做。发现文档和公钥缓存一阵：身份源换了签名密钥（ID Token
//! 里的 `kid` 不认识）时重新取公钥，最多一分钟一次。身份源连不上只影响新的登录，已经加入的节点重连不经过这里。

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jsonwebtoken::jwk::{AlgorithmParameters, Jwk, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use oauth2::basic::{BasicErrorResponse, BasicRevocationErrorResponse, BasicTokenIntrospectionResponse, BasicTokenType};
use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet, EndpointSet, ExtraTokenFields,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RequestTokenError, Scope, StandardRevocableToken, StandardTokenResponse, TokenUrl,
};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::config::OidcConfig;
use crate::store::LoginIdentity;

/// 和身份源之间的一次请求最多等这么久。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// 身份源的应答最长多少字节。
const MAX_ANSWER_LEN: u64 = 1024 * 1024;
/// 发现文档和公钥缓存多久。
const CACHE_FOR: Duration = Duration::from_secs(60 * 60);
/// 遇到不认识的 `kid` 时重新取公钥，最多这么久一次：不然拿乱写的 `kid` 就能让 controller 一直去敲身份源。
const KEY_REFRESH_EVERY: Duration = Duration::from_secs(60);
/// ID Token 最长多少字节。再长的不去解码。
const MAX_ID_TOKEN_LEN: usize = 16 * 1024;
/// 两边的时钟允许差多少秒。
const LEEWAY_SECS: u64 = 60;

/// 只认这些签名算法：都是非对称的。`none`、HMAC（拿公钥当密钥的把戏）一律不认。
const ALGORITHMS: [Algorithm; 9] = [
    Algorithm::RS256,
    Algorithm::RS384,
    Algorithm::RS512,
    Algorithm::PS256,
    Algorithm::PS384,
    Algorithm::PS512,
    Algorithm::ES256,
    Algorithm::ES384,
    Algorithm::EdDSA,
];

/// 和身份源打交道出的错。给日志和管理员看；给浏览器看的只说"身份源暂时用不了"或者"登录没有成"。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OidcError {
    #[error("连不上身份源：{0}")]
    Unreachable(String),
    #[error("身份源的回答不对：{0}")]
    BadAnswer(String),
    #[error("身份源拒绝了授权码：{0}")]
    Refused(String),
    #[error("ID Token 不对：{0}")]
    BadToken(String),
}

/// 身份源的发现文档里用到的部分。
#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    #[serde(default)]
    id_token_signing_alg_values_supported: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
}

/// 令牌端点的应答里多出来的 `id_token`。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct IdTokenField {
    id_token: String,
}

impl ExtraTokenFields for IdTokenField {}

type Tokens = StandardTokenResponse<IdTokenField, BasicTokenType>;
/// 还没有设端点的客户端。
type Unset =
    oauth2::Client<BasicErrorResponse, Tokens, BasicTokenIntrospectionResponse, StandardRevocableToken, BasicRevocationErrorResponse>;
/// 设好了登录和换令牌两个端点的客户端。
type Client = oauth2::Client<
    BasicErrorResponse,
    Tokens,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    BasicRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointSet,
>;

/// 去身份源登录的网址，和这次登录要记住的东西。
pub struct Authorization {
    pub url: String,
    /// 回调时身份源原样带回来的 `state`。
    pub state: String,
    pub nonce: String,
    /// PKCE 的验证码，换令牌时交给身份源。
    pub verifier: String,
}

#[derive(Default)]
struct Cache {
    discovery: Option<(Arc<Discovery>, Instant)>,
    keys: Option<(Arc<Vec<Jwk>>, Instant)>,
    /// 因未知 `kid` 刷新的完成时间和结果。失败也限频，同期的请求能区分拉取失败与公钥不存在。
    refreshed: Option<(Instant, Result<(), OidcError>)>,
}

impl Cache {
    fn fresh_keys(&self) -> Option<Arc<Vec<Jwk>>> {
        self.keys.as_ref().filter(|(_, at)| at.elapsed() < CACHE_FOR).map(|(keys, _)| Arc::clone(keys))
    }
}

/// 一个身份源。
pub struct Provider {
    config: OidcConfig,
    redirect: String,
    http: ureq::Agent,
    cache: Mutex<Cache>,
    /// 只让一个线程拉取公钥，不阻塞发现文档和仍能命中缓存的验签。
    key_fetch: Mutex<()>,
}

impl Provider {
    /// `redirect` 是固定的回调地址（[`super::config::LoginConfig::callback_url`]）。
    #[must_use]
    pub fn new(config: OidcConfig, redirect: String) -> Self {
        let roots = match &config.ca_pem {
            Some(pem) => {
                let certificates: Vec<_> = ureq::tls::parse_pem(pem)
                    .filter_map(|item| match item {
                        Ok(ureq::tls::PemItem::Certificate(certificate)) => Some(certificate),
                        _ => None,
                    })
                    .collect();
                ureq::tls::RootCerts::new_with_certs(&certificates)
            }
            None => ureq::tls::RootCerts::WebPki,
        };
        // 不跟随重定向：令牌端点被转到别处时，授权码和客户端密钥不能跟着去。
        let http = ureq::Agent::config_builder()
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
            .timeout_global(Some(REQUEST_TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(concat!("i3t-controller/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self { config, redirect, http, cache: Mutex::default(), key_fetch: Mutex::default() }
    }

    /// 登录页上给人看的身份源名字。
    #[must_use]
    pub fn name(&self) -> &str {
        &self.config.name
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 发现文档：缓存着的，过期了重新取。issuer 要和配置的一字不差，端点要是 HTTPS。
    fn discovery(&self) -> Result<Arc<Discovery>, OidcError> {
        if let Some((discovery, at)) = &self.cache().discovery
            && at.elapsed() < CACHE_FOR
        {
            return Ok(Arc::clone(discovery));
        }
        let address = format!("{}/.well-known/openid-configuration", self.config.issuer.trim_end_matches('/'));
        let discovery: Discovery =
            serde_json::from_slice(&self.get(&address)?).map_err(|error| OidcError::BadAnswer(format!("发现文档读不懂：{error}")))?;
        if discovery.issuer != self.config.issuer {
            return Err(OidcError::BadAnswer(format!("发现文档里的 issuer 是 {}，配置的是 {}", discovery.issuer, self.config.issuer)));
        }
        for endpoint in [&discovery.authorization_endpoint, &discovery.token_endpoint, &discovery.jwks_uri] {
            if !self.trusted_address(endpoint) {
                return Err(OidcError::BadAnswer(format!("端点 {endpoint} 不是 HTTPS")));
            }
        }
        if !discovery.code_challenge_methods_supported.is_empty() && !discovery.code_challenge_methods_supported.iter().any(|m| m == "S256")
        {
            return Err(OidcError::BadAnswer("身份源不支持 PKCE 的 S256".to_owned()));
        }
        let discovery = Arc::new(discovery);
        self.cache().discovery = Some((Arc::clone(&discovery), Instant::now()));
        Ok(discovery)
    }

    /// 身份源给的端点：HTTPS；issuer 是回环地址上的 HTTP 时（本机试用），同样的回环地址也行。
    fn trusted_address(&self, address: &str) -> bool {
        let Ok(url) = Url::parse(address) else { return false };
        match url.scheme() {
            "https" => true,
            "http" => {
                let loopback = match url.host() {
                    Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
                    Some(Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(Host::Ipv6(ip)) => ip.is_loopback(),
                    None => false,
                };
                loopback && self.config.issuer.starts_with("http://")
            }
            _ => false,
        }
    }

    /// 签名的公钥。普通命中不等网络，未命中时排队，等到自己时再检查前一个线程的结果。
    fn keys(&self, refresh: bool) -> Result<Arc<Vec<Jwk>>, OidcError> {
        if !refresh && let Some(keys) = self.cache().fresh_keys() {
            return Ok(keys);
        }
        let _fetch = self.key_fetch.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let cache = self.cache();
            if let Some(keys) = cache.fresh_keys() {
                if !refresh {
                    return Ok(keys);
                }
                if let Some((at, result)) = &cache.refreshed
                    && at.elapsed() < KEY_REFRESH_EVERY
                {
                    return result.clone().map(|()| keys);
                }
            }
        }
        let fetched = self.fetch_keys();
        let mut cache = self.cache();
        let now = Instant::now();
        if let Ok(keys) = &fetched {
            cache.keys = Some((Arc::clone(keys), now));
        }
        if refresh {
            cache.refreshed = Some((now, fetched.as_ref().map(|_| ()).map_err(Clone::clone)));
        }
        fetched
    }

    /// 读不懂的、对称的、不是用来签名的公钥跳过。
    fn fetch_keys(&self) -> Result<Arc<Vec<Jwk>>, OidcError> {
        let discovery = self.discovery()?;
        #[derive(Deserialize)]
        struct Set {
            keys: Vec<serde_json::Value>,
        }
        let set: Set = serde_json::from_slice(&self.get(&discovery.jwks_uri)?)
            .map_err(|error| OidcError::BadAnswer(format!("公钥读不懂：{error}")))?;
        let keys: Vec<Jwk> = set
            .keys
            .into_iter()
            .filter_map(|key| serde_json::from_value::<Jwk>(key).ok())
            .filter(|key| !matches!(key.algorithm, AlgorithmParameters::OctetKey(_)))
            .filter(|key| matches!(key.common.public_key_use, None | Some(PublicKeyUse::Signature)))
            .collect();
        Ok(Arc::new(keys))
    }

    /// 取一个 JSON 文档（发现文档、公钥）。
    fn get(&self, address: &str) -> Result<Vec<u8>, OidcError> {
        let mut response = self
            .http
            .get(address)
            .header("Accept", "application/json")
            .call()
            .map_err(|error| OidcError::Unreachable(error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(OidcError::BadAnswer(format!("{address} 回答 HTTP {}", status.as_u16())));
        }
        response.body_mut().with_config().limit(MAX_ANSWER_LEN).read_to_vec().map_err(|error| OidcError::Unreachable(error.to_string()))
    }

    fn client(&self, discovery: &Discovery) -> Result<Client, OidcError> {
        let bad = |error: url::ParseError| OidcError::BadAnswer(error.to_string());
        let methods = &discovery.token_endpoint_auth_methods_supported;
        // 身份源说了只收放在请求体里的客户端密钥时照它；没说、或者收 HTTP Basic 时用 Basic（RFC 6749 推荐的）。
        // 公开客户端（没有密钥）只在请求体里带 client_id。
        let in_body = self.config.client_secret.is_none()
            || (!methods.is_empty()
                && !methods.iter().any(|m| m == "client_secret_basic")
                && methods.iter().any(|m| m == "client_secret_post"));
        let mut client = Unset::new(ClientId::new(self.config.client_id.clone()))
            .set_auth_uri(AuthUrl::new(discovery.authorization_endpoint.clone()).map_err(bad)?)
            .set_token_uri(TokenUrl::new(discovery.token_endpoint.clone()).map_err(bad)?)
            .set_redirect_uri(RedirectUrl::new(self.redirect.clone()).map_err(bad)?)
            .set_auth_type(if in_body { AuthType::RequestBody } else { AuthType::BasicAuth });
        if let Some(secret) = &self.config.client_secret {
            client = client.set_client_secret(ClientSecret::new(secret.clone()));
        }
        Ok(client)
    }

    /// 开始一次登录：去身份源的网址，带着新的 `state`、`nonce` 和 PKCE 的挑战。
    ///
    /// # Errors
    ///
    /// 取不到、读不懂发现文档。
    pub fn authorize(&self) -> Result<Authorization, OidcError> {
        let discovery = self.discovery()?;
        let client = self.client(&discovery)?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let nonce = CsrfToken::new_random().secret().clone();
        let mut request = client.authorize_url(CsrfToken::new_random).set_pkce_challenge(challenge).add_extra_param("nonce", nonce.clone());
        for scope in &self.config.scopes {
            request = request.add_scope(Scope::new(scope.clone()));
        }
        let (url, state) = request.url();
        Ok(Authorization { url: url.into(), state: state.secret().clone(), nonce, verifier: verifier.secret().clone() })
    }

    /// 拿回调里的授权码换令牌，验 ID Token，得到登录的人。
    ///
    /// # Errors
    ///
    /// 连不上身份源、它拒绝了授权码（用过了、过期了、PKCE 对不上），或者 ID Token 验不过。
    pub fn finish(&self, code: &str, verifier: &str, nonce: &str) -> Result<LoginIdentity, OidcError> {
        let discovery = self.discovery()?;
        let client = self.client(&discovery)?;
        let http = |request: oauth2::HttpRequest| call(&self.http, request);
        let tokens = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .set_pkce_verifier(PkceCodeVerifier::new(verifier.to_owned()))
            .request(&http)
            .map_err(|error| match error {
                RequestTokenError::ServerResponse(response) => OidcError::Refused(response.to_string()),
                RequestTokenError::Request(error) => OidcError::Unreachable(error.to_string()),
                RequestTokenError::Parse(error, _) => OidcError::BadAnswer(error.to_string()),
                RequestTokenError::Other(said) => OidcError::BadAnswer(said),
            })?;
        let id_token = &tokens.extra_fields().id_token;
        self.verify(id_token, nonce, &discovery)
    }

    /// 验 ID Token。
    fn verify(&self, id_token: &str, nonce: &str, discovery: &Discovery) -> Result<LoginIdentity, OidcError> {
        let bad = |said: &str| OidcError::BadToken(said.to_owned());
        if id_token.len() > MAX_ID_TOKEN_LEN {
            return Err(bad("太长"));
        }
        let header = jsonwebtoken::decode_header(id_token).map_err(|error| OidcError::BadToken(error.to_string()))?;
        let alg = header.alg;
        if !ALGORITHMS.contains(&alg) {
            return Err(OidcError::BadToken(format!("不接受签名算法 {alg:?}")));
        }
        let listed = &discovery.id_token_signing_alg_values_supported;
        if !listed.is_empty() && !listed.iter().any(|name| name.parse::<Algorithm>().ok() == Some(alg)) {
            return Err(OidcError::BadToken(format!("身份源没有说它用 {alg:?} 签名")));
        }
        let key = match pick(&self.keys(false)?, header.kid.as_deref(), alg) {
            Some(key) => key,
            None => pick(&self.keys(true)?, header.kid.as_deref(), alg).ok_or_else(|| bad("找不到签它的公钥"))?,
        };
        let mut validation = Validation::new(alg);
        validation.set_issuer(&[&self.config.issuer]);
        validation.set_audience(&[&self.config.client_id]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.validate_nbf = true;
        validation.leeway = LEEWAY_SECS;
        let claims =
            jsonwebtoken::decode::<Claims>(id_token, &key, &validation).map_err(|error| OidcError::BadToken(error.to_string()))?.claims;
        // jsonwebtoken 的 required_spec_claims 不处理 iat，由 Claims 要求它是数字。
        if claims.iat > jsonwebtoken::get_current_timestamp().saturating_add(LEEWAY_SECS) || claims.iat >= claims.exp {
            return Err(bad("签发时间无效"));
        }
        if claims.nonce.as_deref() != Some(nonce) {
            return Err(bad("nonce 不是这次登录的"));
        }
        if (claims.azp.is_some() || claims.aud.as_array().is_some_and(|audiences| audiences.len() > 1))
            && claims.azp.as_deref() != Some(self.config.client_id.as_str())
        {
            return Err(bad("azp 必须与客户端编号一致"));
        }
        if claims.sub.is_empty() {
            return Err(bad("没有 sub"));
        }
        Ok(LoginIdentity {
            issuer: claims.iss,
            subject: claims.sub,
            expires_at: claims.exp,
            email: claims.email.filter(|email| !email.is_empty()),
            email_verified: truthy(&claims.email_verified),
            name: claims.name.or(claims.preferred_username).filter(|name| !name.is_empty()),
            groups: match claims.groups {
                serde_json::Value::Array(groups) => groups.into_iter().filter_map(|group| group.as_str().map(str::to_owned)).collect(),
                serde_json::Value::String(group) => vec![group],
                _ => Vec::new(),
            },
        })
    }
}

/// 按 `kid` 和算法找签名的公钥。ID Token 没写 `kid` 时，只有一个能用的公钥才用它。
fn pick(keys: &[Jwk], kid: Option<&str>, alg: Algorithm) -> Option<DecodingKey> {
    let fits = |key: &&Jwk| {
        let family = match key.algorithm {
            AlgorithmParameters::RSA(_) => matches!(
                alg,
                Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512 | Algorithm::PS256 | Algorithm::PS384 | Algorithm::PS512
            ),
            AlgorithmParameters::EllipticCurve(_) => matches!(alg, Algorithm::ES256 | Algorithm::ES384),
            AlgorithmParameters::OctetKeyPair(_) => alg == Algorithm::EdDSA,
            AlgorithmParameters::OctetKey(_) => false,
        };
        let declared = key.common.key_algorithm.is_none_or(|declared| declared.to_string() == format!("{alg:?}"));
        family && declared
    };
    let mut candidates = keys.iter().filter(fits).filter(|key| kid.is_none_or(|kid| key.common.key_id.as_deref() == Some(kid)));
    let key = candidates.next()?;
    if kid.is_none() && candidates.next().is_some() {
        return None;
    }
    DecodingKey::from_jwk(key).ok()
}

/// `email_verified` 有的身份源写成字符串 `"true"`。
fn truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(value) => *value,
        serde_json::Value::String(text) => text.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// ID Token 里用到的声明。`iss`、`aud`、`exp` 由 `jsonwebtoken` 验。
#[derive(Debug, Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    iat: u64,
    exp: u64,
    #[serde(default)]
    aud: serde_json::Value,
    #[serde(default)]
    azp: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: serde_json::Value,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    groups: serde_json::Value,
}

/// 给 `oauth2` 用的同步 HTTP 客户端：用 ureq 发请求，不跟随重定向。
fn call(agent: &ureq::Agent, request: oauth2::HttpRequest) -> Result<oauth2::HttpResponse, ureq::Error> {
    let mut response = agent.run(request)?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.body_mut().with_config().limit(MAX_ANSWER_LEN).read_to_vec()?;
    let mut answer = oauth2::HttpResponse::new(body);
    *answer.status_mut() = status;
    *answer.headers_mut() = headers;
    Ok(answer)
}

#[cfg(test)]
mod tests;
