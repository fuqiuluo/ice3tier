//! 界面这一侧的状态：后台最新交来的 [`Link`]、哪件事正在做、要给人看的一句话。窗口和菜单栏图标都看着它。

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Task};
use i3t_model::local::CoreState;
use tokio::sync::mpsc;

use crate::core::{Action, ExitState, Kind, Link, Node, Request, Update};
use crate::login::{self, Attempt, LoginView, Phase};
use crate::service::{Elevated, Service};
use crate::settings;
use crate::texts::{self, Choice, t};

/// 一句"已复制"之类的话显示多久。
const NOTE: Duration = Duration::from_secs(2);

/// 给人看的一句话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// 没做成：留着，直到下一件事开始或者被关掉。
    Error(String),
    /// 做成了的小事（复制了地址）：过一会儿自己消失。
    Note(String),
}

/// 加入网络成功了（Core 回答了 `join`，用令牌或者经浏览器授权）：窗口据此清掉输入框里的令牌。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Joined;

pub struct Desk {
    #[cfg(any(target_os = "macos", windows))]
    pub updater: Option<crate::update::Updater>,
    pub link: Link,
    pub last_exit: Option<(String, crate::core::Exit)>,
    /// 正在做的事：它的按钮转圈，别的按钮置灰。
    pub busy: Option<Kind>,
    pub notice: Option<Notice>,
    /// 正在等浏览器里批准的申请。
    pub login: Option<LoginView>,
    /// 停止等待后，只显示这次取消的回执。开始下一件事就丢弃旧回执。
    cancelling: Option<Attempt>,
    /// 端点是系统服务的：没人在听时才谈得上安装、启动服务。
    pub system: bool,
    /// 语言菜单里选的。
    pub language: Choice,
    /// 设置文件（[`settings::path`]）；没有时选了语言也不记。
    settings: Option<PathBuf>,
    requests: mpsc::UnboundedSender<Request>,
    fading: Option<Task<()>>,
}

impl Desk {
    /// 开始听后台交来的更新。`language` 已经用 [`texts::choose`] 定下了。
    pub fn new(
        requests: mpsc::UnboundedSender<Request>,
        updates: smol::channel::Receiver<Update>,
        system: bool,
        language: Choice,
        settings: Option<PathBuf>,
        cx: &mut App,
    ) -> Entity<Self> {
        let desk = cx.new(|_| Self {
            #[cfg(any(target_os = "macos", windows))]
            updater: None,
            link: Link::Connecting,
            last_exit: None,
            busy: None,
            notice: None,
            login: None,
            cancelling: None,
            system,
            language,
            settings,
            requests,
            fading: None,
        });
        let weak = desk.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(update) = updates.recv().await {
                if weak.update(cx, |desk, cx| desk.apply(update, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        desk
    }

    fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Link(link) => {
                if let Link::Connected(node) = &link {
                    self.last_exit = node
                        .exit
                        .clone()
                        .filter(crate::core::Exit::locked)
                        .map(|exit| (i3t_model::local::timestamp(std::time::SystemTime::now(), false), exit));
                }
                self.link = link;
            }
            Update::Recovered => {
                self.last_exit = None;
                self.notice = Some(Notice::Note(t!("exit-recovered")));
            }
            Update::Done(kind, done) => {
                if self.busy == Some(kind) {
                    // 启动服务可以和等待批准同时进行，启动命令结束后继续显示原申请。
                    self.busy = self.login.as_ref().map(|_| Kind::Login);
                }
                match done {
                    Ok(()) if matches!(kind, Kind::Join | Kind::Login) => cx.emit(Joined),
                    Ok(()) => {}
                    Err(said) => self.notice = Some(Notice::Error(said)),
                }
            }
            Update::Login(Some(view)) if !view.attempt.open() && !matches!(view.phase, Phase::Joining { .. }) => return,
            Update::Login(view) => self.login = view,
            Update::Cancellation(attempt, outcome) => {
                if self.cancelling.take_if(|last| last.same(&attempt)).is_none() {
                    return;
                }
                let message = login::cancellation(outcome);
                if matches!(outcome, i3t_login::CancelOutcome::Unknown | i3t_login::CancelOutcome::Joined) {
                    self.notice = Some(Notice::Error(message));
                } else {
                    self.note(message, cx);
                }
            }
        }
        cx.notify();
    }

    /// 做一件事。已经有一件在做时不做：按钮这时是灰的，菜单栏菜单里的可能还点得到。
    pub fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        let start_during_login = self.busy == Some(Kind::Login)
            && matches!(self.link, Link::Absent(Service::Stopped))
            && matches!(action, Action::Elevated(Elevated::Start))
            && self.login.as_ref().is_some_and(|view| view.attempt.open());
        if self.busy.is_some() && !start_during_login {
            return;
        }
        self.busy = Some(action.kind());
        self.cancelling = None;
        self.notice = None;
        if self.requests.send(Request::Act(action)).is_err() {
            self.busy = self.login.as_ref().map(|_| Kind::Login);
            self.notice = Some(Notice::Error(t!("error-not-connected")));
        }
        cx.notify();
    }

    /// 不等浏览器里的批准了。马上不再显示申请、放开按钮，后台随后告诉 controller 申请作废；Core 已经在加入时
    /// （批准之后）取消不了，界面上那时也没有取消的按钮。
    pub fn cancel_login(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.login.take_if(|view| view.attempt.claim()) else { return };
        if self.busy == Some(Kind::Login) {
            self.busy = None;
        }
        self.cancelling = Some(view.attempt);
        if self.requests.send(Request::CancelLogin).is_err() {
            self.notice = Some(Notice::Error(t!("login-cancel-unconfirmed")));
        }
        cx.notify();
    }

    /// 马上重新问一次。
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        let _ = self.requests.send(Request::Refresh);
        cx.notify();
    }

    /// 显示一句过一会儿就消失的话。
    pub fn note(&mut self, text: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice::Note(text.clone()));
        self.fading = Some(cx.spawn(async move |desk, cx| {
            cx.background_executor().timer(NOTE).await;
            let _ = desk.update(cx, |desk, cx| {
                if desk.notice == Some(Notice::Note(text)) {
                    desk.notice = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// 显示一条出错提示，留到下一件事开始或被关掉。
    pub fn error(&mut self, text: String, cx: &mut Context<Self>) {
        self.fading = None;
        self.notice = Some(Notice::Error(text));
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        cx.notify();
    }

    /// 换一种语言（语言菜单）：窗口和菜单栏菜单马上用它重画，选择记进设置文件；和 Core 重新握手，之后 Core 回的说明
    /// 也是这种语言（Core 只会中英两种，别的语言回英文）。记不下来时这次照样换，说一句。
    pub fn choose_language(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let before = texts::code();
        self.language = choice;
        let now = texts::choose(choice);
        if let Some(path) = &self.settings
            && let Err(error) = settings::set_language(path, choice.code())
        {
            self.notice = Some(Notice::Error(t!("error-settings", path = path.display().to_string(), error = error.to_string())));
        }
        if now != before {
            let _ = self.requests.send(Request::Language(now));
        }
        cx.notify();
    }
}

impl EventEmitter<Joined> for Desk {}

/// 状态的颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// 连上了，节点在运行。
    Good,
    /// 正在变：连接、启动、加入。
    Busy,
    /// 要有人处理。
    Bad,
    /// 停着，等人去开。
    Quiet,
}

/// 一个短语说清现在怎么样：窗口顶上、菜单栏菜单的第一行。
pub fn headline(link: &Link) -> (String, Tone) {
    match link {
        Link::Connecting => (t!("status-connecting"), Tone::Busy),
        Link::Absent(Service::NotInstalled) => (t!("status-not-installed"), Tone::Quiet),
        Link::Absent(Service::Stopped) => (t!("status-stopped"), Tone::Quiet),
        Link::Absent(Service::Running | Service::Unknown) | Link::Missing(_) | Link::Failed(_) => (t!("status-unreachable"), Tone::Bad),
        Link::Unauthorized(_) => (t!("status-not-allowed"), Tone::Bad),
        Link::Connected(node) => node_headline(node),
    }
}

/// 连上了时，按节点的阶段。
pub fn node_headline(node: &Node) -> (String, Tone) {
    match &node.state {
        CoreState::Running => match node.exit.as_ref().map(|exit| exit.state) {
            Some(ExitState::GuardUnknown) => (t!("status-exit-warning"), Tone::Bad),
            Some(ExitState::Waiting | ExitState::Blocked) => (t!("status-exit-waiting"), Tone::Busy),
            _ => (t!("status-running"), Tone::Good),
        },
        CoreState::Down => (t!("status-down"), Tone::Quiet),
        CoreState::Unjoined => (t!("status-unjoined"), Tone::Quiet),
        CoreState::Revoked => (t!("status-revoked"), Tone::Bad),
        CoreState::Rejected => (t!("status-rejected"), Tone::Bad),
        CoreState::Joining => (t!("status-joining"), Tone::Busy),
        CoreState::Starting => (t!("status-starting"), Tone::Busy),
        CoreState::Restarting { .. } => (t!("status-restarting"), Tone::Busy),
        CoreState::Stopping => (t!("status-stopping"), Tone::Busy),
        CoreState::ConfigError { .. } => (t!("status-config-error"), Tone::Bad),
        CoreState::Backoff { .. } => (t!("status-backoff"), Tone::Bad),
        CoreState::Unknown => (t!("status-unknown"), Tone::Quiet),
    }
}
