//! 入网入口上的路由：设备的三个接口，浏览器的几页（见 [`super`]）。别的路径一律 404。

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::rejection::{FormRejection, JsonRejection, QueryRejection};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use i3t_model::admin::LoginState;
use i3t_model::login::{
    BROWSER, CANCEL, MAX_LABEL_LEN, POLL, Polled, Problem, ProblemCode, START, Start, Started, display_user_code, normalize_user_code,
};
use serde::Deserialize;
use tokio::sync::Semaphore;

use super::config::LoginConfig;
use super::oidc::{OidcError, Provider};
use super::pages::{self, Lang, Said};
use super::{CALLBACK, REVIEW};
use crate::controller::{Choice, Controller, LoginFailure, POLL_INTERVAL_SECS, ReviewFailure};
use crate::gate::Source;
use crate::secret;
use crate::server::blocking;
use crate::store::{DIGEST_LEN, LoginIdentity};

/// 请求体最长多少字节：申请、批准的表单都很小。
const MAX_BODY: usize = 16 * 1024;
/// 浏览器里一次登录（去身份源再回来、核对、批准）最多这么久。
const SESSION_FOR: Duration = Duration::from_secs(15 * 60);
/// 同时最多记着这么多次进行中的登录、这么多个等着批准的确认页。
const MAX_SESSIONS: usize = 10_000;
/// 同一个来源每分钟最多申请、轮询、取消、输错短码这么多次。
const STARTS_PER_MINUTE: u32 = 30;
const POLLS_PER_MINUTE: u32 = 300;
const CANCELS_PER_MINUTE: u32 = 60;
const GUESSES_PER_MINUTE: u32 = 30;
/// 同时在阻塞线程池里调 controller（读写数据库）的请求上限：避免入网入口占满阻塞线程池，拖慢节点和管理 API。
const MAX_IN_FLIGHT_DB: usize = 16;
/// 同时在阻塞线程池里找身份源（发现文档、换令牌、取公钥）的请求上限：身份源慢或不可达时直接拒掉多出来的，不堆积连接。
const MAX_IN_FLIGHT_OIDC: usize = 32;
/// 限速时最多记着这么多个来源。
const MAX_SOURCES: usize = 100_000;
/// 设备轮询比约定的间隔早了这么多以内不算太勤（网络的抖动）。
const POLL_TOLERANCE: Duration = Duration::from_secs(1);
/// 太勤时叫它把间隔加长这么多。
const SLOW_DOWN_STEP_SECS: u64 = 5;
/// 每次登录单独一份 Cookie。同一浏览器里两个标签页可以同时核对不同的设备。
const COOKIE_PREFIX: &str = "i3t_login_";
/// 页面和重定向的 `Referrer-Policy`（见 [`html`]）。
const REFERRER_POLICY: &str = "same-origin";
/// 轮询秘密最长多少字节。再长的不是这里发的。
const MAX_SECRET_LEN: usize = 128;

/// 去身份源登录的一次尝试：回调时按 `state` 找它。
struct Attempt {
    request: u32,
    /// 拼进 Cookie 名和核对页地址。仅知道编号不能访问核对页。
    flow: String,
    /// 发起登录的浏览器的 Cookie 的哈希。
    browser: [u8; DIGEST_LEN],
    nonce: String,
    verifier: String,
    at: Instant,
}

/// 登录之后等着核对、批准的一页。沿用登录开始时的 Cookie 绑定和期限。
#[derive(Clone)]
struct Review {
    browser: [u8; DIGEST_LEN],
    request: u32,
    device: String,
    identity: LoginIdentity,
    choices: Vec<Choice>,
    csrf: String,
    at: Instant,
}

impl Review {
    fn valid(&self) -> bool {
        self.at.elapsed() < SESSION_FOR && self.identity.expires_at > jsonwebtoken::get_current_timestamp()
    }
}

/// 入网入口手上的东西。
pub struct Entry {
    controller: Arc<Controller>,
    config: LoginConfig,
    provider: Provider,
    attempts: Mutex<HashMap<String, Attempt>>,
    reviews: Mutex<HashMap<String, Review>>,
    /// 每个申请上一次被轮询的时刻（按轮询秘密的哈希）。
    last_poll: Mutex<HashMap<[u8; DIGEST_LEN], Instant>>,
    starts: Limiter,
    polls: Limiter,
    cancels: Limiter,
    guesses: Limiter,
    db_slots: Arc<Semaphore>,
    oidc_slots: Arc<Semaphore>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Entry {
    #[must_use]
    pub fn new(controller: Arc<Controller>, config: LoginConfig) -> Self {
        let provider = Provider::new(config.oidc.clone(), config.callback_url());
        Self {
            controller,
            config,
            provider,
            attempts: Mutex::default(),
            reviews: Mutex::default(),
            last_poll: Mutex::default(),
            starts: Limiter::new(STARTS_PER_MINUTE),
            polls: Limiter::new(POLLS_PER_MINUTE),
            cancels: Limiter::new(CANCELS_PER_MINUTE),
            guesses: Limiter::new(GUESSES_PER_MINUTE),
            db_slots: Arc::new(Semaphore::new(MAX_IN_FLIGHT_DB)),
            oidc_slots: Arc::new(Semaphore::new(MAX_IN_FLIGHT_OIDC)),
        }
    }

    pub(crate) fn config(&self) -> &LoginConfig {
        &self.config
    }

    /// 在阻塞线程池里调用 controller，同时进行的次数受 `db_slots` 限制。
    ///
    /// 名额在异步任务里等待，连接断开时随之取消；拿到之后移进阻塞任务，算完才归还。
    async fn controller_call<T: Send + 'static>(&self, call: impl FnOnce(&Controller) -> T + Send + 'static) -> T {
        let permit = Arc::clone(&self.db_slots).acquire_owned().await.expect("名额从不关闭");
        blocking(&self.controller, move |controller| {
            let _permit = permit;
            call(controller)
        })
        .await
    }

    /// 在阻塞线程池里和身份源打交道，同时进行的次数受 `oidc_slots` 限制。名额已满时直接返回 `503`，不排队。
    async fn oidc_call<T: Send + 'static>(
        self: &Arc<Self>,
        call: impl FnOnce(&Provider) -> Result<T, OidcError> + Send + 'static,
    ) -> Result<Result<T, OidcError>, (StatusCode, Said)> {
        let entry = Arc::clone(self);
        run_oidc(&self.oidc_slots, move || call(&entry.provider)).await
    }

    /// 请求从哪里来：反向代理（`trusted_proxies`）连进来的按它在 `X-Forwarded-For` 里写的最后一个地址算。
    fn source(&self, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.ip().to_canonical();
        if self.config.trusted_proxies.iter().any(|proxy| proxy.to_canonical() == peer)
            && let Some(forwarded) = headers.get_all("x-forwarded-for").iter().next_back().and_then(|value| value.to_str().ok())
            && let Some(client) = forwarded.rsplit(',').next().and_then(|last| last.trim().parse::<IpAddr>().ok())
        {
            return client.to_canonical();
        }
        peer
    }

    /// 浏览器打开的那一页的网址。
    fn browser_url(&self) -> String {
        format!("{}{BROWSER}", self.config.public_url)
    }

    /// 这个申请上一次被轮询到现在还不到约定的间隔。
    fn too_soon(&self, poll: &[u8; DIGEST_LEN]) -> bool {
        let interval = Duration::from_secs(POLL_INTERVAL_SECS);
        lock(&self.last_poll).get(poll).is_some_and(|at| at.elapsed() + POLL_TOLERANCE < interval)
    }

    /// 记下这个申请被轮询的时刻。只记真有的申请：随便编的轮询秘密撑不大这张表。
    fn polled(&self, poll: [u8; DIGEST_LEN]) {
        let now = Instant::now();
        let mut polls = lock(&self.last_poll);
        if polls.len() >= MAX_SESSIONS {
            polls.retain(|_, at| now.duration_since(*at) < Duration::from_secs(60));
        }
        polls.insert(poll, now);
    }

    /// 记下一次去身份源的登录。记满了返回 `false`。
    fn remember_attempt(&self, state: String, attempt: Attempt) -> bool {
        let mut attempts = lock(&self.attempts);
        if attempts.len() >= MAX_SESSIONS {
            attempts.retain(|_, attempt| attempt.at.elapsed() < SESSION_FOR);
            if attempts.len() >= MAX_SESSIONS {
                return false;
            }
        }
        attempts.insert(state, attempt);
        true
    }

    /// 取走 `state` 对应的登录：只能用一次，回调重放时已经没有了。
    fn take_attempt(&self, state: &str, headers: &HeaderMap) -> Option<Attempt> {
        let mut attempts = lock(&self.attempts);
        let attempt = attempts.get(state)?;
        if !matches_browser(headers, &attempt.flow, &attempt.browser) {
            return None;
        }
        attempts.remove(state).filter(|attempt| attempt.at.elapsed() < SESSION_FOR)
    }

    fn remember_review(&self, flow: String, review: Review) -> bool {
        let mut reviews = lock(&self.reviews);
        if reviews.len() >= MAX_SESSIONS {
            reviews.retain(|_, review| review.valid());
            if reviews.len() >= MAX_SESSIONS {
                return false;
            }
        }
        reviews.insert(flow, review);
        true
    }

    fn review(&self, flow: &str, headers: &HeaderMap) -> Option<Review> {
        lock(&self.reviews).get(flow).filter(|review| review.valid() && matches_browser(headers, flow, &review.browser)).cloned()
    }

    /// 锁内核对流程、浏览器、表单令牌和选择，再一次性消费。填写有误不影响其他页，也能重试原表单。
    fn take_review(&self, flow: &str, headers: &HeaderMap, decision: &Decision) -> Result<(Review, Option<Choice>), Said> {
        let mut reviews = lock(&self.reviews);
        let review = reviews.get(flow).ok_or(Said::ExpiredSession)?;
        if !review.valid()
            || !matches_browser(headers, flow, &review.browser)
            || !secret::digests_match(&secret::sha256(review.csrf.as_bytes()), &secret::sha256(decision.csrf.as_bytes()))
        {
            return Err(Said::ExpiredSession);
        }
        let choice = match decision.decision.as_str() {
            "deny" => None,
            "approve" => {
                let target = review.choices.iter().find(|choice| Some(choice.network.0) == decision.network).ok_or(Said::Forbidden)?;
                Some(target.clone())
            }
            _ => return Err(Said::ExpiredSession),
        };
        let review = reviews.remove(flow).ok_or(Said::ExpiredSession)?;
        Ok((review, choice))
    }

    /// 浏览器带来的 `Origin`（有的话）是入网地址的：批准的表单只能从这里的页面提交。
    fn same_origin(&self, headers: &HeaderMap) -> bool {
        let Some(origin) = headers.get(header::ORIGIN) else { return true };
        let Ok(public) = url::Url::parse(&self.config.public_url) else { return false };
        origin.to_str().is_ok_and(|origin| origin == public.origin().ascii_serialization())
    }

    /// 只设置本次流程的 Cookie，传空值时让浏览器立即清除它。
    fn with_cookie(&self, mut response: Response, flow: &str, value: &str) -> Response {
        let secure = if self.config.secure() { "; Secure" } else { "" };
        let age = if value.is_empty() { 0 } else { SESSION_FOR.as_secs() };
        let path = &self.config.cookie_path;
        let cookie = format!("{COOKIE_PREFIX}{flow}={value}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={age}{secure}");
        if let Ok(cookie) = HeaderValue::from_str(&cookie) {
            response.headers_mut().insert(header::SET_COOKIE, cookie);
        }
        response
    }
}

/// 在阻塞线程池里跑一次与身份源的同步调用，受 `slots` 上限保护；名额已满时直接返回 `503`，不堆积连接。
async fn run_oidc<T: Send + 'static>(
    slots: &Arc<Semaphore>,
    call: impl FnOnce() -> Result<T, OidcError> + Send + 'static,
) -> Result<Result<T, OidcError>, (StatusCode, Said)> {
    let Ok(permit) = Arc::clone(slots).try_acquire_owned() else {
        return Err((StatusCode::SERVICE_UNAVAILABLE, Said::TooMany));
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        call()
    })
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Said::Internal))
}

/// 按来源限速：每个来源每分钟最多 `limit` 次。来源按 IP 算，IPv6 按 /64（[`Source`]）。
struct Limiter {
    limit: u32,
    seen: Mutex<HashMap<Source, (Instant, u32)>>,
}

impl Limiter {
    fn new(limit: u32) -> Self {
        Self { limit, seen: Mutex::default() }
    }

    fn allow(&self, ip: IpAddr) -> bool {
        const WINDOW: Duration = Duration::from_secs(60);
        let now = Instant::now();
        let mut seen = lock(&self.seen);
        let source = Source::from(ip);
        if !seen.contains_key(&source) && seen.len() >= MAX_SOURCES {
            seen.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
            if seen.len() >= MAX_SOURCES {
                return false;
            }
        }
        let (start, count) = seen.entry(source).or_insert((now, 0));
        if now.duration_since(*start) >= WINDOW {
            (*start, *count) = (now, 0);
        }
        *count += 1;
        *count <= self.limit
    }
}

type App = Arc<Entry>;

/// 入网入口的全部路由。
pub fn router(entry: Arc<Entry>) -> Router {
    Router::new()
        .route(START, post(start))
        .route(POLL, post(poll))
        .route(CANCEL, post(cancel))
        .route(BROWSER, get(browser))
        .route(CALLBACK, get(callback))
        .route(REVIEW, get(show_review).post(decide))
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(entry)
}

/// 出错时给设备的应答。
fn problem(status: StatusCode, code: ProblemCode, message: &str) -> Response {
    (status, Json(Problem { code, message: message.to_owned() })).into_response()
}

fn internal(what: &str, error: &impl std::fmt::Display) -> Response {
    tracing::error!("浏览器入网：{what}出错：{error}");
    problem(StatusCode::INTERNAL_SERVER_ERROR, ProblemCode::Internal, "internal error")
}

async fn not_found() -> Response {
    problem(StatusCode::NOT_FOUND, ProblemCode::NotFound, "no such endpoint")
}

/// 设备给的名字、平台：去掉两头的空白，不能有控制字符，不能太长。空的名字记成 `unknown`。
fn label(text: &str, empty: &str) -> Option<String> {
    let text = text.trim();
    if text.len() > MAX_LABEL_LEN || text.chars().any(char::is_control) {
        return None;
    }
    Some(if text.is_empty() { empty.to_owned() } else { text.to_owned() })
}

async fn start(
    State(entry): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<Start>, JsonRejection>,
) -> Response {
    let Ok(Json(start)) = body else {
        return problem(StatusCode::BAD_REQUEST, ProblemCode::BadRequest, "the body must be JSON with device, platform and public_key");
    };
    let source = entry.source(peer, &headers);
    if !entry.starts.allow(source) {
        return problem(StatusCode::TOO_MANY_REQUESTS, ProblemCode::TooMany, "too many requests from this address");
    }
    let (Some(device), Some(platform), Some(client)) =
        (label(&start.device, "unknown"), label(&start.platform, "unknown"), label(&start.client, ""))
    else {
        return problem(StatusCode::BAD_REQUEST, ProblemCode::BadRequest, "device, platform and client must be short text");
    };
    let start = Start { device, platform, client, public_key: start.public_key };
    let remote = source.to_string();
    match entry.controller_call(move |controller| controller.start_login(&start, Some(remote))).await {
        Ok(started) => {
            let code = display_user_code(&started.user_code);
            let browser = entry.browser_url();
            Json(Started {
                poll_secret: started.poll_secret,
                verification_uri_complete: format!("{browser}?code={code}"),
                verification_uri: browser,
                user_code: code,
                expires_in: started.expires_in,
                interval: POLL_INTERVAL_SECS,
            })
            .into_response()
        }
        Err(LoginFailure::TooMany) => problem(StatusCode::TOO_MANY_REQUESTS, ProblemCode::TooMany, "too many requests are waiting"),
        Err(LoginFailure::NotFound) => problem(StatusCode::NOT_FOUND, ProblemCode::NotFound, "no such request"),
        Err(LoginFailure::Internal(error)) => internal("收申请时", &error),
    }
}

/// 请求头里的轮询秘密。
fn bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, secret) = value.split_once(' ')?;
    let secret = secret.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !secret.is_empty() && secret.len() <= MAX_SECRET_LEN).then(|| secret.to_owned())
}

/// 轮询和取消只看请求头，但请求体（节点发的是 `{}`）也要读完再应答：没读完就应答，hyper 会关掉连接，迟到的请求体换来
/// 一个重置，节点可能读不到应答。[`cancel`] 的 `_body` 也是为此。
async fn poll(State(entry): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, _body: Bytes) -> Response {
    let Some(secret) = bearer(&headers) else {
        return problem(StatusCode::UNAUTHORIZED, ProblemCode::BadRequest, "Authorization: Bearer <poll secret> is required");
    };
    let source = entry.source(peer, &headers);
    if !entry.polls.allow(source) {
        return problem(StatusCode::TOO_MANY_REQUESTS, ProblemCode::TooMany, "too many requests from this address");
    }
    let hash = secret::sha256(secret.as_bytes());
    if entry.too_soon(&hash) {
        entry.polled(hash);
        return Json(Polled::SlowDown { interval: POLL_INTERVAL_SECS + SLOW_DOWN_STEP_SECS }).into_response();
    }
    match entry.controller_call(move |controller| controller.poll_login(&secret)).await {
        Ok(polled) => {
            entry.polled(hash);
            Json(polled).into_response()
        }
        Err(LoginFailure::NotFound) => problem(StatusCode::NOT_FOUND, ProblemCode::NotFound, "no such request"),
        Err(LoginFailure::TooMany) => problem(StatusCode::TOO_MANY_REQUESTS, ProblemCode::TooMany, "try again later"),
        Err(LoginFailure::Internal(error)) => internal("回答轮询时", &error),
    }
}

async fn cancel(State(entry): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, _body: Bytes) -> Response {
    let Some(secret) = bearer(&headers) else {
        return problem(StatusCode::UNAUTHORIZED, ProblemCode::BadRequest, "Authorization: Bearer <poll secret> is required");
    };
    let source = entry.source(peer, &headers);
    if !entry.cancels.allow(source) {
        return problem(StatusCode::TOO_MANY_REQUESTS, ProblemCode::TooMany, "too many requests from this address");
    }
    match entry.controller_call(move |controller| controller.cancel_login(&secret)).await {
        Ok(state) => Json(serde_json::json!({ "state": state })).into_response(),
        Err(LoginFailure::NotFound) => problem(StatusCode::NOT_FOUND, ProblemCode::NotFound, "no such request"),
        Err(LoginFailure::TooMany) => problem(StatusCode::TOO_MANY_REQUESTS, ProblemCode::TooMany, "try again later"),
        Err(LoginFailure::Internal(error)) => internal("取消申请时", &error),
    }
}

fn language(headers: &HeaderMap) -> Lang {
    Lang::from_header(headers.get(header::ACCEPT_LANGUAGE).and_then(|value| value.to_str().ok()))
}

/// 一页 HTML。不缓存，不许别的网站把它放进框架里（批准的按钮不能被叠在别的页面下面骗人点），Referer 只给同源的请求
/// （回调的网址里有授权码）。不能用 `no-referrer`：那样浏览器提交批准的表单时 `Origin` 是 `null`，来源的检查就过不了。
fn html(status: StatusCode, body: String) -> Response {
    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static(REFERRER_POLICY));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'"),
    );
    response
}

fn failure(status: StatusCode, lang: Lang, said: &Said) -> Response {
    html(status, pages::failure(lang, &said.text(lang)))
}

/// 去 `location`。
fn see_other(location: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    if let Ok(location) = HeaderValue::from_str(location) {
        headers.insert(header::LOCATION, location);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static(REFERRER_POLICY));
    response
}

/// 只有本次登录的 Cookie 才有效。
fn matches_browser(headers: &HeaderMap, flow: &str, expected: &[u8; DIGEST_LEN]) -> bool {
    headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok()).flat_map(|value| value.split(';')).any(|pair| {
        let Some((name, value)) = pair.trim().split_once('=') else { return false };
        name.strip_prefix(COOKIE_PREFIX) == Some(flow)
            && !value.is_empty()
            && secret::digests_match(expected, &secret::sha256(value.as_bytes()))
    })
}

#[derive(Debug, Default, Deserialize)]
struct BrowserQuery {
    #[serde(default)]
    code: Option<String>,
}

async fn browser(
    State(entry): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    query: Result<Query<BrowserQuery>, QueryRejection>,
) -> Response {
    let lang = language(&headers);
    let action = entry.browser_url();
    let Some(code) = query.ok().and_then(|Query(query)| query.code).filter(|code| !code.trim().is_empty()) else {
        return html(StatusCode::OK, pages::enter_code(lang, &action, None));
    };
    if !entry.guesses.allow(entry.source(peer, &headers)) {
        return html(StatusCode::TOO_MANY_REQUESTS, pages::enter_code(lang, &action, Some(&Said::TooMany.text(lang))));
    }
    let wrong = || html(StatusCode::NOT_FOUND, pages::enter_code(lang, &action, Some(&Said::WrongCode.text(lang))));
    let Some(code) = normalize_user_code(&code) else { return wrong() };
    let record = match entry.controller_call(move |controller| controller.waiting_login(&code)).await {
        Ok(Some(record)) => record,
        Ok(None) => return wrong(),
        Err(error) => {
            tracing::error!("浏览器入网：按短码找申请时出错：{error}");
            return failure(StatusCode::INTERNAL_SERVER_ERROR, lang, &Said::Internal);
        }
    };
    let authorization = match entry.oidc_call(Provider::authorize).await {
        Ok(Ok(authorization)) => authorization,
        Ok(Err(error)) => {
            tracing::warn!("浏览器入网：{error}");
            return failure(StatusCode::BAD_GATEWAY, lang, &Said::ProviderDown);
        }
        Err((status, said)) => return failure(status, lang, &said),
    };
    let (flow, cookie) = match (secret::generate(), secret::generate()) {
        (Ok(flow), Ok(cookie)) => (flow, cookie),
        (Err(error), _) | (_, Err(error)) => return internal_page(lang, "生成 Cookie 时", &error),
    };
    let response = entry.with_cookie(see_other(&authorization.url), &flow, &cookie);
    let attempt = Attempt {
        request: record.id,
        flow,
        browser: secret::sha256(cookie.as_bytes()),
        nonce: authorization.nonce,
        verifier: authorization.verifier,
        at: Instant::now(),
    };
    if !entry.remember_attempt(authorization.state, attempt) {
        return failure(StatusCode::SERVICE_UNAVAILABLE, lang, &Said::TooMany);
    }
    response
}

#[derive(Debug, Default, Deserialize)]
struct CallbackQuery {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

async fn callback(State(entry): State<App>, headers: HeaderMap, query: Result<Query<CallbackQuery>, QueryRejection>) -> Response {
    let lang = language(&headers);
    let expired = || failure(StatusCode::BAD_REQUEST, lang, &Said::ExpiredSession);
    let query = query.map(|Query(query)| query).unwrap_or_default();
    let reply = match (query.code, query.error) {
        (Some(code), None) if !code.is_empty() => Ok(code),
        (None, Some(error)) if !error.is_empty() => Err(error),
        _ => return expired(),
    };
    let Some(attempt) = query.state.as_deref().and_then(|state| entry.take_attempt(state, &headers)) else { return expired() };
    let flow = attempt.flow.clone();
    let result = match reply {
        Ok(code) => prepare_review(&entry, attempt, code).await,
        Err(error) => {
            let error: String = error.chars().filter(|c| !c.is_control()).take(100).collect();
            Err((StatusCode::BAD_REQUEST, Said::NotFinished(error)))
        }
    };
    match result {
        Ok(location) => see_other(&location),
        Err((status, said)) => entry.with_cookie(failure(status, lang, &said), &flow, ""),
    }
}

async fn prepare_review(entry: &App, attempt: Attempt, code: String) -> Result<String, (StatusCode, Said)> {
    let (verifier, nonce) = (attempt.verifier, attempt.nonce);
    let identity = match entry.oidc_call(move |provider| provider.finish(&code, &verifier, &nonce)).await? {
        Ok(identity) => identity,
        Err(error) => {
            tracing::warn!("浏览器入网：登录没有成：{error}");
            let said = if matches!(error, OidcError::Unreachable(_)) { Said::ProviderDown } else { Said::ProviderRefused };
            return Err((StatusCode::BAD_GATEWAY, said));
        }
    };
    let request = attempt.request;
    let (record, state) = entry
        .controller_call(move |controller| controller.login_request(request))
        .await
        .map_err(|error| internal_failure("读申请时", &error))?
        .ok_or((StatusCode::GONE, Said::Settled(LoginState::Expired)))?;
    if state != LoginState::Pending {
        return Err((StatusCode::CONFLICT, Said::Settled(state)));
    }
    let asking = identity.clone();
    let choices = entry
        .controller_call(move |controller| controller.login_choices(&asking))
        .await
        .map_err(|error| internal_failure("找能选的网络时", &error))?;
    if choices.is_empty() {
        tracing::info!(user = identity.display(), subject = %identity.subject, "浏览器入网：这个人没有往任何网络添加设备的权限");
        return Err((StatusCode::FORBIDDEN, Said::NoNetworks(identity.display().to_owned())));
    }
    let flow = attempt.flow;
    // 地址里只有公开的流程编号；POST 时表单令牌同时指明流程，仍然提交到固定的 /login/review。
    let csrf = secret::generate().map_err(|error| internal_failure("生成表单的令牌时", &error))?;
    let csrf = format!("{flow}.{csrf}");
    let review = Review { request, device: record.device, identity, choices, csrf, browser: attempt.browser, at: attempt.at };
    if !review.valid() {
        return Err((StatusCode::BAD_REQUEST, Said::ExpiredSession));
    }
    let location = format!("{}{REVIEW}?flow={flow}", entry.config.public_url);
    if !entry.remember_review(flow, review) {
        return Err((StatusCode::SERVICE_UNAVAILABLE, Said::TooMany));
    }
    Ok(location)
}

fn internal_failure(what: &str, error: &impl std::fmt::Display) -> (StatusCode, Said) {
    tracing::error!("浏览器入网：{what}出错：{error}");
    (StatusCode::INTERNAL_SERVER_ERROR, Said::Internal)
}

fn internal_page(lang: Lang, what: &str, error: &impl std::fmt::Display) -> Response {
    let (status, said) = internal_failure(what, error);
    failure(status, lang, &said)
}

#[derive(Deserialize)]
struct ReviewQuery {
    flow: String,
}

async fn show_review(State(entry): State<App>, headers: HeaderMap, query: Result<Query<ReviewQuery>, QueryRejection>) -> Response {
    let lang = language(&headers);
    let Some(review) = query.ok().and_then(|Query(query)| entry.review(&query.flow, &headers)) else {
        return failure(StatusCode::BAD_REQUEST, lang, &Said::ExpiredSession);
    };
    let request = review.request;
    let (record, state) = match entry.controller_call(move |controller| controller.login_request(request)).await {
        Ok(Some(found)) => found,
        Ok(None) => return failure(StatusCode::GONE, lang, &Said::Settled(LoginState::Expired)),
        Err(error) => return internal_page(lang, "读申请时", &error),
    };
    if state != LoginState::Pending {
        return failure(StatusCode::CONFLICT, lang, &Said::Settled(state));
    }
    let action = format!("{}{REVIEW}", entry.config.public_url);
    html(StatusCode::OK, pages::review(lang, &action, &record, &review.identity, entry.provider.name(), &review.choices, &review.csrf))
}

#[derive(Debug, Deserialize)]
struct Decision {
    csrf: String,
    decision: String,
    #[serde(default)]
    network: Option<u32>,
}

async fn decide(State(entry): State<App>, headers: HeaderMap, form: Result<Form<Decision>, FormRejection>) -> Response {
    let lang = language(&headers);
    let refused = || failure(StatusCode::FORBIDDEN, lang, &Said::ExpiredSession);
    if !entry.same_origin(&headers) {
        return refused();
    }
    let Ok(Form(decision)) = form else { return refused() };
    let Some((flow, _)) = decision.csrf.split_once('.') else { return refused() };
    let (review, choice) = match entry.take_review(flow, &headers, &decision) {
        Ok(review) => review,
        Err(said) => return failure(StatusCode::FORBIDDEN, lang, &said),
    };
    let (request, identity) = (review.request, review.identity.clone());
    let done = match choice {
        None => entry.controller_call(move |controller| controller.deny_login(request, &identity)).await.map(|()| None),
        Some(choice) => {
            entry.controller_call(move |controller| controller.approve_login(request, &identity, &choice).map(|()| Some(choice))).await
        }
    };
    let response = match done {
        Ok(Some(choice)) => {
            tracing::info!(user = review.identity.display(), device = %review.device, network = %choice.name, "浏览器入网：批准了一台设备");
            html(StatusCode::OK, pages::approved(lang, &review.device, &choice.name))
        }
        Ok(None) => html(StatusCode::OK, pages::denied(lang)),
        Err(ReviewFailure::Settled(state)) => failure(StatusCode::CONFLICT, lang, &Said::Settled(state)),
        Err(ReviewFailure::Forbidden) => failure(StatusCode::FORBIDDEN, lang, &Said::Forbidden),
        Err(ReviewFailure::MissingGroup(group)) => failure(StatusCode::CONFLICT, lang, &Said::MissingGroup(group)),
        Err(ReviewFailure::ExpiredIdentity) => failure(StatusCode::BAD_REQUEST, lang, &Said::ExpiredSession),
        Err(ReviewFailure::AlreadyApproved) => failure(StatusCode::CONFLICT, lang, &Said::AlreadyApproved),
        Err(ReviewFailure::AlreadyNode) => failure(StatusCode::CONFLICT, lang, &Said::AlreadyNode),
        Err(ReviewFailure::Internal(error)) => internal_page(lang, "批准、拒绝时", &error),
    };
    entry.with_cookie(response, flow, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_runs_out_of_tries_and_others_do_not() {
        let limiter = Limiter::new(3);
        let (one, two) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        assert!((0..3).all(|_| limiter.allow(one)));
        assert!(!limiter.allow(one));
        assert!(limiter.allow(two));
        // 同一个 /64 里的 IPv6 地址算一个来源。
        let (a, b) = ("2001:db8::1".parse().unwrap(), "2001:db8::2".parse().unwrap());
        assert!((0..3).all(|_| limiter.allow(a)));
        assert!(!limiter.allow(b));
    }

    #[test]
    fn the_poll_secret_comes_only_from_a_bearer_header() {
        let mut headers = HeaderMap::new();
        assert_eq!(bearer(&headers), None);
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer abc"));
        assert_eq!(bearer(&headers).as_deref(), Some("abc"));
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert_eq!(bearer(&headers), None);
        headers.insert(header::AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {}", "x".repeat(200))).unwrap());
        assert_eq!(bearer(&headers), None);
    }

    #[test]
    fn the_browser_cookie_is_found_among_others() {
        let mut headers = HeaderMap::new();
        headers.append(header::COOKIE, HeaderValue::from_static("a=1; i3t_login_a=xyz; i3t_login_b=abc; b=2"));
        headers.append(header::COOKIE, HeaderValue::from_static("i3t_login_c="));
        assert!(matches_browser(&headers, "a", &secret::sha256(b"xyz")));
        assert!(matches_browser(&headers, "b", &secret::sha256(b"abc")));
        assert!(!matches_browser(&headers, "b", &secret::sha256(b"xyz")));
        assert!(!matches_browser(&headers, "c", &secret::sha256(b"")));
    }

    #[test]
    fn the_review_expires_with_the_original_session_or_the_identity() {
        let mut review = Review {
            browser: secret::sha256(b"browser"),
            request: 1,
            device: String::new(),
            identity: LoginIdentity { expires_at: u64::MAX, ..Default::default() },
            choices: vec![],
            csrf: String::new(),
            at: Instant::now(),
        };
        assert!(review.valid());
        review.identity.expires_at = jsonwebtoken::get_current_timestamp();
        assert!(!review.valid());
        review.identity.expires_at = u64::MAX;
        review.at -= SESSION_FOR;
        assert!(!review.valid());
    }

    #[test]
    fn labels_are_short_plain_text() {
        assert_eq!(label("  mac-mini ", "unknown").as_deref(), Some("mac-mini"));
        assert_eq!(label("", "unknown").as_deref(), Some("unknown"));
        assert_eq!(label("a\u{7}b", "unknown"), None);
        assert_eq!(label(&"x".repeat(MAX_LABEL_LEN + 1), "unknown"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn oidc_calls_return_service_unavailable_when_all_slots_are_busy() {
        let slots = Arc::new(Semaphore::new(1));
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first = {
            let slots = Arc::clone(&slots);
            tokio::spawn(async move {
                run_oidc(&slots, move || {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv();
                    Ok::<_, OidcError>(42u32)
                })
                .await
            })
        };
        entered_rx.await.unwrap();
        assert_eq!(slots.available_permits(), 0);
        let rejected = run_oidc(&slots, || Ok::<_, OidcError>(99u32)).await;
        assert_eq!(rejected, Err((StatusCode::SERVICE_UNAVAILABLE, Said::TooMany)));
        release_tx.send(()).unwrap();
        assert_eq!(first.await.unwrap().unwrap().unwrap(), 42);
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(run_oidc(&slots, || Ok::<_, OidcError>(7u32)).await.unwrap().unwrap(), 7);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn poll_cancel_and_oidc_guards_protect_controller_and_provider() {
        use std::path::Path;

        use axum::body::Body;
        use axum::http::Request;
        use i3t_crypto::NodeKey;
        use tower::ServiceExt;

        use crate::Timing;
        use crate::store::Store;

        let config = LoginConfig::parse(
            "listen = \"127.0.0.1:20333\"\npublic_url = \"http://127.0.0.1:20333\"\ntrusted_proxies = [\"127.0.0.1\"]\n\
             [oidc]\nissuer = \"http://127.0.0.1:1\"\nclient_id = \"ice3tier\"\n\
             [[allow]]\nnetwork = \"office\"\nemails = [\"alice@example.com\"]\n",
            Path::new("."),
        )
        .unwrap();
        let controller = Arc::new(
            Controller::new(Store::temporary(), NodeKey::generate().unwrap(), "ctl.example.com:20331".to_owned(), Timing::default())
                .unwrap(),
        );
        let entry = Arc::new(Entry::new(Arc::clone(&controller), config));
        let app = router(Arc::clone(&entry));

        let send = |app: Router, mut request: Request<Body>| async move {
            request.extensions_mut().insert(ConnectInfo("127.0.0.1:40000".parse::<SocketAddr>().unwrap()));
            app.oneshot(request).await.unwrap().status()
        };

        // 先占满 OIDC 名额：拿到有效短码后不调身份源，直接回 503。
        let started = controller
            .start_login(
                &Start {
                    device: "box".into(),
                    platform: "linux-x86_64".into(),
                    client: String::new(),
                    public_key: NodeKey::generate().unwrap().public(),
                },
                None,
            )
            .unwrap();
        let oidc_held = Arc::clone(&entry.oidc_slots).acquire_many_owned(u32::try_from(MAX_IN_FLIGHT_OIDC).unwrap()).await.unwrap();
        let browser_req = Request::builder().uri(format!("{BROWSER}?code={}", started.user_code)).body(Body::empty()).unwrap();
        assert_eq!(send(app.clone(), browser_req).await, StatusCode::SERVICE_UNAVAILABLE);
        drop(oidc_held);

        // 先把同一来源的 poll 和 cancel 限速打满，再占满全部数据库名额：超限请求必须立刻回 429，不碰 controller/数据库。
        let attacker: IpAddr = "203.0.113.50".parse().unwrap();
        assert!((0..POLLS_PER_MINUTE).all(|_| entry.polls.allow(attacker)));
        assert!((0..CANCELS_PER_MINUTE).all(|_| entry.cancels.allow(attacker)));
        let db_held = Arc::clone(&entry.db_slots).acquire_many_owned(u32::try_from(MAX_IN_FLIGHT_DB).unwrap()).await.unwrap();
        let poll_req = Request::builder()
            .method("POST")
            .uri(POLL)
            .header(header::AUTHORIZATION, "Bearer bogus-token")
            .header("x-forwarded-for", attacker.to_string())
            .body(Body::empty())
            .unwrap();
        let cancel_req = Request::builder()
            .method("POST")
            .uri(CANCEL)
            .header(header::AUTHORIZATION, "Bearer bogus-token")
            .header("x-forwarded-for", attacker.to_string())
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(app.clone(), poll_req).await, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(send(app.clone(), cancel_req).await, StatusCode::TOO_MANY_REQUESTS);

        // 另一来源的合法请求会等待数据库名额，释放后立即继续并返回结果。
        let other_req = Request::builder()
            .method("POST")
            .uri(POLL)
            .header(header::AUTHORIZATION, "Bearer bogus-token")
            .header("x-forwarded-for", "203.0.113.51")
            .body(Body::empty())
            .unwrap();
        let waiting = tokio::spawn(send(app, other_req));
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "数据库名额占满时等待，不穿透到阻塞线程池");
        drop(db_held);
        assert_eq!(waiting.await.unwrap(), StatusCode::NOT_FOUND);
    }
}
