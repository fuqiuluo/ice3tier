//! 经浏览器授权加入网络（[`i3t_login`]）在桌面程序里的那一半：向入网地址申请、打开浏览器、等人批准；批准了把令牌交回
//! 后台（[`crate::core`]），由它照常请 Core `join`。
//!
//! 一个申请在后台运行时上的一个任务里等，不挡住后台对 Core 的轮询。同一时刻只有一个申请：开始新的、取消（要换地址得先
//! 取消）时旧的任务被丢掉，它的结局带着申请标识交回后台，标识对不上的不用。所以换了地址之后，旧申请就算被批准了，这台设备
//! 也不会加入旧地址的网络。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use i3t_login::{AddressError, Approved, CancelOutcome, Device, Error, JoinUrl, Outcome, Request as LoginRequest, browser};
use i3t_model::login::{ProblemCode, fingerprint};
use tokio::sync::{mpsc, oneshot};

use crate::core::{Request, Update};
use crate::texts::t;

/// 界面取消和后台开始 join 只能有一方胜出。只靠消息队列时，批准可能排在取消前面，
/// 用户已经改了地址，后台却还会用旧令牌加入。
#[derive(Clone, Debug, Default)]
pub struct Attempt(Arc<AtomicBool>);

impl Attempt {
    pub fn claim(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    pub fn open(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// 界面上看到的申请。
#[derive(Debug, Clone)]
pub struct LoginView {
    pub attempt: Attempt,
    /// 入网地址（整理过的写法）。
    pub url: String,
    /// 设备名和平台。
    pub device: String,
    pub fingerprint: String,
    pub phase: Phase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// 正在向入网地址申请。
    Starting,
    /// 等人在浏览器里批准：短码，不带短码的网址（在别的设备上打开），带着短码的网址。
    Waiting { code: String, verification_uri: String, verification_uri_complete: String },
    /// 浏览器已经批准，尚未交给 Core。仍可取消、过期或被撤回。
    WaitingForCore { network: String },
    /// 批准了，Core 正在加入这个网络。
    Joining { network: String },
}

/// 后台手上正在等的申请。
pub struct Pending {
    pub device: Device,
    /// 申请时界面上看到的样子：批准之后据此显示"正在加入"。
    pub view: LoginView,
    task: tokio::task::JoinHandle<()>,
    /// 申请发出去之后有它：取消时要告诉 controller。
    request: oneshot::Receiver<LoginRequest>,
    /// Core 暂时接不下这次批准时，继续轮询同一份申请。
    retry: mpsc::Sender<()>,
}

impl Pending {
    #[cfg(all(test, unix))]
    pub fn simulated(device: Device, view: LoginView) -> (Self, mpsc::Receiver<()>) {
        let (_, request) = oneshot::channel();
        let (retry, resume) = mpsc::channel(1);
        let task = tokio::spawn(async {});
        (Self { device, view, task, request, retry }, resume)
    }

    pub fn retry(&self) -> bool {
        self.retry.try_send(()).is_ok()
    }

    /// 不等了：立即停掉轮询，取消结果异步交回，不妨碍用户改地址或启动服务。
    pub fn cancel(self, updates: smol::channel::Sender<Update>) {
        let attempt = self.view.attempt.clone();
        tokio::spawn(async move {
            let _ = updates.try_send(Update::Cancellation(attempt, self.withdraw().await));
        });
    }

    /// 取消与 start 的回复可能交错。短码还没交到界面时也能收回原申请。
    pub async fn withdraw(self) -> CancelOutcome {
        self.task.abort();
        LoginRequest::cancel_pending(async { self.request.await.ok() }).await
    }
}

pub fn cancellation(outcome: CancelOutcome) -> String {
    match outcome {
        CancelOutcome::Cancelled => t!("login-cancelled"),
        CancelOutcome::Joined => t!("login-registration-finished"),
        CancelOutcome::Denied | CancelOutcome::Withdrawn => t!("login-denied"),
        CancelOutcome::Expired => t!("login-expired"),
        CancelOutcome::Unknown => t!("login-cancel-unconfirmed"),
    }
}

/// 申请这台设备的样子：入网地址、设备名、指纹，还没有短码。
pub fn view(url: &JoinUrl, device: &Device) -> LoginView {
    LoginView {
        attempt: Attempt::default(),
        url: url.to_string(),
        device: format!("{} ({})", device.name, device.platform),
        fingerprint: fingerprint(&device.public_key),
        phase: Phase::Starting,
    }
}

/// 在后台运行时上开始一个申请（要在运行时里调用）。拿到短码时交给界面；有了结局（批准、拒绝、过期、出错）时带着标识
/// 交回后台（`again`）。
pub fn start(
    url: JoinUrl,
    device: Device,
    view: LoginView,
    updates: smol::channel::Sender<Update>,
    again: mpsc::WeakUnboundedSender<Request>,
) -> Pending {
    let (slot, request) = oneshot::channel();
    let (retry, mut resume) = mpsc::channel(1);
    let shown = view.clone();
    let asking = device.clone();
    let task = tokio::spawn(async move {
        let started = begin(url, asking, slot, &shown, &updates).await;
        loop {
            let ended = match &started {
                Ok(request) => wait(request).await,
                Err(said) => Err(said.clone()),
            };
            let approved = ended.is_ok();
            let Some(sender) = again.upgrade() else { return };
            if sender.send(Request::LoginEnded { attempt: shown.attempt.clone(), ended }).is_err() || !approved {
                return;
            }
            drop(sender);
            // 每次只交一次批准。Core 离线时按原间隔重问 controller，原期限不变。
            if resume.recv().await.is_none() {
                return;
            }
        }
    });
    Pending { device, view, task, request, retry }
}

/// 申请，打开浏览器。重连 Core 不重复这一步。
async fn begin(
    url: JoinUrl,
    device: Device,
    slot: oneshot::Sender<LoginRequest>,
    shown: &LoginView,
    updates: &smol::channel::Sender<Update>,
) -> Result<LoginRequest, String> {
    let started = {
        let url = url.clone();
        tokio::task::spawn_blocking(move || {
            let request = LoginRequest::start(&url, &device)?;
            if let Err(late) = slot.send(request.clone()) {
                // 取消已经等超时了。阻塞线程最终收到 start 回复时仍尽力收回。
                let _ = late.cancel();
            }
            Ok(request)
        })
        .await
        .map_err(|error| error.to_string())?
    };
    let request = started.map_err(|error| explain(&url, error))?;
    if !shown.attempt.open() {
        return Err(t!("login-cancel-unconfirmed"));
    }
    let phase = Phase::Waiting {
        code: request.user_code.clone(),
        verification_uri: request.verification_uri.clone(),
        verification_uri_complete: request.verification_uri_complete.clone(),
    };
    let _ = updates.try_send(Update::Login(Some(LoginView { phase, ..shown.clone() })));
    // 打不开也无妨：页面上有网址和"打开浏览器"的按钮。
    let address = request.verification_uri_complete.clone();
    let _ = tokio::task::spawn_blocking(move || browser::open(&address)).await;
    Ok(request)
}

async fn wait(request: &LoginRequest) -> Result<Approved, String> {
    match request.wait().await {
        Ok(Outcome::Approved(approved)) => Ok(approved),
        Ok(Outcome::Denied) => Err(t!("login-denied")),
        Ok(Outcome::Expired) => Err(t!("login-expired")),
        Ok(Outcome::Cancelled) => Err(t!("login-cancelled")),
        Err(error) => Err(format!("{}\n{}", explain(request.url(), error), cancellation(request.cancel_bounded().await))),
    }
}

/// 入网地址写得不对，按当前语言说。
pub fn address(problem: AddressError) -> String {
    match problem {
        AddressError::Empty => t!("login-address-empty"),
        AddressError::Invalid => t!("login-address-invalid"),
        AddressError::NotHttps => t!("login-address-not-https"),
        AddressError::Credentials => t!("login-address-credentials"),
        AddressError::Query => t!("login-address-query"),
    }
}

/// 申请、轮询出的错，按当前语言说。
fn explain(url: &JoinUrl, error: Error) -> String {
    let url = url.to_string();
    match error {
        Error::Unreachable(reason) => t!("login-unreachable", url = url, error = reason),
        Error::Certificate(reason) => t!("login-certificate", url = url, error = reason),
        Error::NotEnabled => t!("login-not-enabled", url = url),
        Error::Refused { problem, .. } if problem.code == ProblemCode::TooMany => t!("login-too-many"),
        Error::Refused { status, problem } => {
            t!("login-refused", message = if problem.message.is_empty() { format!("HTTP {status}") } else { problem.message })
        }
        Error::BadAnswer(reason) => t!("login-bad-answer", error = reason),
        Error::WaitTimeout => t!("login-wait-timeout"),
    }
}

#[cfg(test)]
mod tests {
    use i3t_model::login::Problem;

    use super::*;

    #[test]
    fn every_failure_names_the_address_it_was_about() {
        let url = JoinUrl::parse("https://join.example.com").unwrap();
        for error in [Error::Unreachable("refused".into()), Error::Certificate("unknown issuer".into()), Error::NotEnabled] {
            assert!(explain(&url, error.clone()).contains("https://join.example.com"), "{error:?}");
        }
        let refused = Error::Refused { status: 403, problem: Problem { code: ProblemCode::BadRequest, message: String::new() } };
        assert!(explain(&url, refused).contains("HTTP 403"), "没有说明时写状态码");
    }
}
