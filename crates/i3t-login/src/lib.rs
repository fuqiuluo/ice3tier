//! 浏览器授权入网的客户端一侧（协议见 [`i3t_model::login`]）：命令行的 `i3t login` 和桌面程序共用。
//!
//! 1. [`JoinUrl::parse`]：用户填的入网地址。只认 HTTPS；回环地址上的 HTTP 只给测试和本机试用。
//! 2. [`Request::start`]：带着这台机器的名字、平台和 Core 的公钥（[`Device`]）申请，拿到给人核对的短码和浏览器要打开的网址。
//! 3. [`browser::open`]：打开系统浏览器。打不开时（没有图形界面）调用方把网址和短码给人看，在别的设备上完成。
//! 4. [`Request::wait`]：按 controller 说的间隔轮询，直到批准、拒绝、过期或取消。批准时拿到注册令牌，交给 Core 的 `join`。
//! 5. 不等了（用户取消、换了地址）：[`Request::cancel`]。
//!
//! 网络请求是同步的（ureq），[`Request::wait`] 把它们放到 tokio 的阻塞线程上。一个 [`Request`] 只对着申请时的那个地址：
//! 换了地址就是另一个申请，旧申请之后被批准了，它的令牌也不会出现在新申请的结果里。
//!
//! 轮询秘密和注册令牌只在这里的内存里，不进 `Debug` 输出。

pub mod browser;

use std::fmt;
use std::time::Duration;

use i3t_model::login::{self, MAX_LABEL_LEN, Polled, Problem, ProblemCode, Start, Started};
use i3t_model::update::Platform;
use i3t_proto::PublicKey;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use url::{Host, Url};

/// 一次请求最多等多久（连接、发送、读完应答一共）。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// 应答最长多少字节。这里的应答都很小，再长的不是这个协议。
const MAX_ANSWER_LEN: u64 = 64 * 1024;
/// 轮询的间隔最少一秒，controller 说的再短也不听。
const MIN_INTERVAL: Duration = Duration::from_secs(1);
/// 客户端自行增加的间隔最多这么久。controller 要求更长时仍听它的。
const MAX_INTERVAL: Duration = Duration::from_secs(60);
/// 叫慢一点时至少加多少（RFC 8628 第 3.5 节）。
const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);
/// 轮询一直连不上（或者 controller 一直出错）这么久就不等了。偶尔一两次失败照样接着问。
const GIVE_UP_AFTER: Duration = Duration::from_secs(60);
/// 最后时刻批准的申请还有注册窗口。优先采用 controller 的终态，本地计时只防止一直挂起。
const GRANT_WINDOW: Duration = Duration::from_secs(login::GRANT_SECS);
/// 取消时最多等这些时间。超时只说明本机停止等待，不能推断 controller 上的结果。
const CANCEL_WAIT: Duration = Duration::from_secs(5);

/// 入网地址：自托管 controller 对外的 HTTPS 地址，可以带路径前缀。
#[derive(Clone, PartialEq, Eq)]
pub struct JoinUrl(Url);

/// 入网地址写得不对。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("没有填写入网地址")]
    Empty,
    #[error("不是一个网址")]
    Invalid,
    /// 不是 HTTPS（回环地址上的 HTTP 除外）：登录的结果是一张能加入网络的令牌，不能明文传。
    #[error("入网地址要用 https://")]
    NotHttps,
    #[error("入网地址里不能带用户名和密码")]
    Credentials,
    #[error("入网地址里不能带查询参数和 #")]
    Query,
}

impl JoinUrl {
    /// 读用户填的入网地址。只写了主机名（`join.example.com`）时当作 `https://`；末尾的 `/` 不算。
    ///
    /// # Errors
    ///
    /// 空的、不是网址、不是 HTTPS（回环地址上的 HTTP 除外）、带着用户名密码或查询参数。
    pub fn parse(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AddressError::Empty);
        }
        let with_scheme = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
        let mut url = Url::parse(&with_scheme).map_err(|_| AddressError::Invalid)?;
        if url.host().is_none() {
            return Err(AddressError::Invalid);
        }
        if !allowed_scheme(&url) {
            return Err(AddressError::NotHttps);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddressError::Credentials);
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(AddressError::Query);
        }
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
        Ok(Self(url))
    }

    /// 接口的完整网址：入网地址后面接上 `path`（以 `/` 开头）。
    fn endpoint(&self, path: &str) -> String {
        format!("{self}{path}")
    }

    /// 浏览器只打开用户选择的入网站点。回环 HTTP 也必须与输入的地址同源。
    fn verification_page(&self, address: &str) -> Result<String, Error> {
        let invalid = || Error::BadAnswer("验证页必须与入网地址同源，且不能带用户名或密码".to_owned());
        let page = Url::parse(address).map_err(|_| invalid())?;
        if page.scheme() != self.0.scheme() || page.origin() != self.0.origin() || !page.username().is_empty() || page.password().is_some()
        {
            return Err(invalid());
        }
        Ok(page.into())
    }
}

impl fmt::Display for JoinUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str().trim_end_matches('/'))
    }
}

impl fmt::Debug for JoinUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JoinUrl({self})")
    }
}

/// 网址的协议能不能用：HTTPS，或者回环地址上的 HTTP。
fn allowed_scheme(url: &Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// 申请加入的这台设备。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// 给批准的人看的名字。
    pub name: String,
    pub platform: String,
    /// Core 的公钥（本机 RPC 的 `identity`）。领到的令牌只有它能用。
    pub public_key: PublicKey,
    /// 发申请的程序和它的版本，例如 `i3t/0.2.6`。
    pub client: String,
}

impl Device {
    /// 这台机器：名字是主机名，平台是这个程序编译的平台（和 Core 报给 controller 的一样）。
    #[must_use]
    pub fn this_machine(public_key: PublicKey, client: &str) -> Self {
        let name = gethostname::gethostname().into_string().unwrap_or_default();
        Self { name: clip(&name), platform: Platform::current().as_str().to_owned(), public_key, client: clip(client) }
    }
}

/// 截到 [`MAX_LABEL_LEN`] 字节以内，不切开一个字符。
fn clip(text: &str) -> String {
    let mut end = text.len().min(MAX_LABEL_LEN);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// 申请、轮询、取消出的错。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// 连不上入网地址：域名解析不了、连接不上、超时。写的是底层的原因。
    #[error("{0}")]
    Unreachable(String),
    /// TLS 握手没过：多半是证书不受这台机器信任，或者不是这个域名的。
    #[error("{0}")]
    Certificate(String),
    /// 对面没有开浏览器登录：没有这个路径，或者回答的不是这个协议。
    #[error("这个地址没有启用浏览器登录")]
    NotEnabled,
    /// 本地等待到期，controller 仍没有返回终态。
    #[error("等待入网结果超时")]
    WaitTimeout,
    /// controller 拒绝了：HTTP 状态码和它说的原因。
    #[error("{} (HTTP {status})", problem.message)]
    Refused { status: u16, problem: Problem },
    /// 回答读不懂。
    #[error("{0}")]
    BadAnswer(String),
}

impl Error {
    /// 过一会儿再试可能就好了：连不上、controller 暂时出错或者忙。
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Unreachable(_) => true,
            Self::Refused { status, problem } => *status >= 500 || problem.code == ProblemCode::TooMany,
            Self::Certificate(_) | Self::NotEnabled | Self::BadAnswer(_) | Self::WaitTimeout => false,
        }
    }
}

/// 批准了：注册令牌和要加入的网络。
#[derive(Clone, PartialEq, Eq)]
pub struct Approved {
    /// 绑定这台设备公钥的注册令牌，交给 Core 的 `join`。
    pub token: String,
    /// 网络的名字。
    pub network: String,
}

/// 注册令牌不能进日志。
impl fmt::Debug for Approved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Approved").field("network", &self.network).finish_non_exhaustive()
    }
}

/// 申请的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Approved(Approved),
    /// 浏览器里拒绝了，或者批准之后权限被收回了。
    Denied,
    /// 等待批准或注册的期限已过。
    Expired,
    /// 取消了（这台设备自己，或者管理员）。
    Cancelled,
}

/// 取消与注册可能交错，只有 controller 能裁决谁先完成。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelOutcome {
    Cancelled,
    Joined,
    Denied,
    Withdrawn,
    Expired,
    /// 连接出错、旧版空回复、非终态或不认识的状态。
    #[default]
    #[serde(other)]
    Unknown,
}

/// 发出去的一个申请。
#[derive(Clone)]
pub struct Request {
    agent: ureq::Agent,
    url: JoinUrl,
    poll_secret: String,
    /// 给人核对的短码，`BCDF-GHJK`。
    pub user_code: String,
    /// 在别的设备上打开它、手动输入短码。
    pub verification_uri: String,
    /// 带着短码的网址，打开就去登录。
    pub verification_uri_complete: String,
    /// 这个时刻之后申请就过期了（tokio 的时钟：测试里可以拨快）。
    pub expires_at: Instant,
    interval: Duration,
}

/// 轮询秘密不能进日志。
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("url", &self.url)
            .field("user_code", &self.user_code)
            .field("verification_uri_complete", &self.verification_uri_complete)
            .finish_non_exhaustive()
    }
}

impl Request {
    /// 向入网地址申请加入。
    ///
    /// # Errors
    ///
    /// 连不上、证书不对、对面没有开浏览器登录、controller 拒绝，或者回答无效（如验证页不同源）。
    pub fn start(url: &JoinUrl, device: &Device) -> Result<Self, Error> {
        let agent = agent(&device.client);
        let body = Start {
            device: device.name.clone(),
            platform: device.platform.clone(),
            public_key: device.public_key,
            client: device.client.clone(),
        };
        let started: Started = post(&agent, &url.endpoint(login::START), None, &body)?;
        let verification_uri = url.verification_page(&started.verification_uri)?;
        let verification_uri_complete = url.verification_page(&started.verification_uri_complete)?;
        let expires_at = Instant::now()
            .checked_add(Duration::from_secs(started.expires_in))
            .filter(|at| at.checked_add(GRANT_WINDOW).is_some())
            .ok_or_else(|| Error::BadAnswer("expires_in".into()))?;
        Ok(Self {
            agent,
            url: url.clone(),
            poll_secret: started.poll_secret,
            user_code: started.user_code,
            verification_uri,
            verification_uri_complete,
            expires_at,
            interval: Duration::from_secs(started.interval).max(MIN_INTERVAL),
        })
    }

    /// 申请时用的入网地址。
    #[must_use]
    pub fn url(&self) -> &JoinUrl {
        &self.url
    }

    /// 问一次结果。
    ///
    /// # Errors
    ///
    /// 和 [`Request::start`] 一样；申请不在了（轮询秘密不对、清掉了）是 [`ProblemCode::NotFound`]。
    pub fn poll(&self) -> Result<Polled, Error> {
        post(&self.agent, &self.url.endpoint(login::POLL), Some(&self.poll_secret), &serde_json::json!({}))
    }

    /// 不等了：申请作废，已经发出的、还没用掉的令牌收回。已经有结局的申请也可以取消，什么也不变。
    ///
    /// # Errors
    ///
    /// 和 [`Request::poll`] 一样。
    pub fn cancel(&self) -> Result<CancelOutcome, Error> {
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            state: CancelOutcome,
        }
        let reply: Reply = post(&self.agent, &self.url.endpoint(login::CANCEL), Some(&self.poll_secret), &serde_json::json!({}))?;
        Ok(reply.state)
    }

    /// 用于尚未提交或 Core 确认已中止的申请。调用者退出时不应等待仍在执行的阻塞请求。
    pub async fn cancel_bounded(&self) -> CancelOutcome {
        Self::cancel_pending(std::future::ready(Some(self.clone()))).await
    }

    /// 取消可能早于 start 回复。等待轮询秘密和取消回执共用同一个期限。
    pub async fn cancel_pending(starting: impl Future<Output = Option<Self>>) -> CancelOutcome {
        let cancel = async {
            let request = starting.await?;
            tokio::task::spawn_blocking(move || request.cancel()).await.ok()?.ok()
        };
        tokio::time::timeout(CANCEL_WAIT, cancel).await.ok().flatten().unwrap_or_default()
    }

    /// 按 controller 说的间隔轮询，直到有结局。偶尔连不上照样接着问，一直连不上 [`GIVE_UP_AFTER`] 才返回错误。
    /// 不想等了就丢掉这个 future（再调用 [`Request::cancel`]）：已经发出去的那一次轮询在阻塞线程上做完，结果没有人要。
    ///
    /// # Errors
    ///
    /// 一直连不上、controller 一直出错，或者出了重试也没有用的错（证书不对、对面不是这个协议）。
    pub async fn wait(&self) -> Result<Outcome, Error> {
        let mut interval = self.interval;
        let deadline = self.expires_at + GRANT_WINDOW;
        let mut failure: Option<(Instant, Error)> = None;
        loop {
            let retry_until = failure.as_ref().map_or(deadline, |(until, _)| deadline.min(*until));
            let next = Instant::now().checked_add(interval).unwrap_or(retry_until);
            tokio::time::sleep_until(next.min(retry_until)).await;
            if Instant::now() >= retry_until {
                return Err(failure.map_or(Error::WaitTimeout, |(_, err)| err));
            }
            let request = self.clone();
            let polled = match tokio::time::timeout_at(retry_until, tokio::task::spawn_blocking(move || request.poll())).await {
                Ok(result) => result.unwrap_or_else(|error| Err(Error::Unreachable(error.to_string()))),
                Err(_) => return Err(failure.map_or(Error::WaitTimeout, |(_, err)| err)),
            };
            match polled {
                Ok(Polled::Pending | Polled::Unknown) => failure = None,
                Ok(Polled::SlowDown { interval: wanted }) => {
                    failure = None;
                    let slower = interval.saturating_add(SLOW_DOWN_STEP).min(MAX_INTERVAL);
                    interval = interval.max(slower).max(Duration::from_secs(wanted));
                }
                Ok(Polled::Approved { token, network }) => return Ok(Outcome::Approved(Approved { token, network })),
                Ok(Polled::Denied) => return Ok(Outcome::Denied),
                Ok(Polled::Expired) => return Ok(Outcome::Expired),
                Ok(Polled::Cancelled) => return Ok(Outcome::Cancelled),
                // 申请不在了：过期之后被清掉了。
                Err(Error::Refused { problem: Problem { code: ProblemCode::NotFound, .. }, .. }) => return Ok(Outcome::Expired),
                Err(error) if error.is_transient() => {
                    failure.get_or_insert_with(|| (Instant::now() + GIVE_UP_AFTER, error));
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// 发请求用的 HTTP 客户端：证书按操作系统信任的验，不跟随重定向（申请和轮询都是 `POST`，带着轮询秘密，不能被转到别处），
/// 状态码不当作错误（出错时的应答体里有原因）。代理照环境变量（`HTTPS_PROXY` 等）。
fn agent(client: &str) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(if client.is_empty() { "i3t-login" } else { client })
        .build()
        .new_agent()
}

/// `POST` 一个 JSON，读回 JSON。`bearer` 是轮询秘密。
fn post<T: DeserializeOwned>(agent: &ureq::Agent, address: &str, bearer: Option<&str>, body: &impl Serialize) -> Result<T, Error> {
    let body = serde_json::to_vec(body).map_err(|error| Error::BadAnswer(error.to_string()))?;
    let mut request = agent.post(address).header("Content-Type", "application/json").header("Accept", "application/json");
    if let Some(secret) = bearer {
        request = request.header("Authorization", &format!("Bearer {secret}"));
    }
    let mut response = request.send(&body[..]).map_err(transport)?;
    let status = response.status().as_u16();
    let text = response.body_mut().with_config().limit(MAX_ANSWER_LEN).read_to_string().map_err(transport)?;
    answer(status, &text)
}

/// 按状态码和应答体分出结果。
fn answer<T: DeserializeOwned>(status: u16, text: &str) -> Result<T, Error> {
    if (200..300).contains(&status) {
        return serde_json::from_str(text).map_err(|error| {
            // 2xx 却不是 JSON（多半是反向代理后面的网页）：对面不是 controller 的入网入口。
            if serde_json::from_str::<serde_json::Value>(text).is_err() { Error::NotEnabled } else { Error::BadAnswer(error.to_string()) }
        });
    }
    match serde_json::from_str::<Problem>(text) {
        Ok(problem) => Err(Error::Refused { status, problem }),
        // 反向代理找不到后面的 controller。
        Err(_) if matches!(status, 502..=504) => Err(Error::Unreachable(format!("HTTP {status}"))),
        Err(_) => Err(Error::NotEnabled),
    }
}

/// 连接、TLS、读写出的错。
fn transport(error: ureq::Error) -> Error {
    match error {
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => Error::Certificate(error.to_string()),
        // 握手时 rustls 的错（证书不受信任、不是这个域名的）包在 I/O 的错里出来。
        ureq::Error::Io(ref io) if io.get_ref().is_some_and(|inner| inner.is::<rustls::Error>()) => {
            Error::Certificate(io.get_ref().map(ToString::to_string).unwrap_or_default())
        }
        ureq::Error::BodyExceedsLimit(_) => Error::NotEnabled,
        other => Error::Unreachable(other.to_string()),
    }
}

#[cfg(test)]
mod tests;
