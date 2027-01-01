//! 那个小窗口：顶上是节点连没连上和连接开关；中间是本机和网络里的设备，或者节点不在运行时下一步该做什么
//! （安装服务、启动服务、把我加进来、加入网络……）；底下是版本和不常用的两件事（离开网络、卸载服务）。

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Context, Entity, FontWeight, Global, Hsla,
    InteractiveElement, IntoElement, ParentElement, PromptLevel, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, px, size,
};
use i3t_model::local::CoreState;

use crate::core::{Action, Exit, ExitOptions, ExitState, Kind, Link, Node, Path};
use crate::desk::{Desk, Joined, Notice, Tone, headline, node_headline};
use crate::login::{LoginView, Phase};
use crate::service::{Elevated, Service};
use crate::texts::{self, Choice, t};

actions!(ice3tier, [CloseWindow]);

/// 退避页上的倒计时多久重画一次：不到一秒，每个秒数都显示得到。
const COUNTDOWN: std::time::Duration = std::time::Duration::from_millis(500);

/// 看系统服务日志的命令，写在"服务在运行，接口没有打开"里。
const SERVICE_LOGS: &str = if cfg!(windows) { "i3t service logs" } else { "sudo i3t service logs" };

/// 开着的那个窗口。
struct Opened(AnyWindowHandle);

impl Global for Opened {}

/// 打开窗口；已经开着时把它拿到前面来。
pub fn open(desk: Entity<Desk>, cx: &mut App) {
    if let Some(Opened(handle)) = cx.try_global::<Opened>().map(|opened| Opened(opened.0))
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        cx.activate(true);
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(360.), px(540.)), cx))),
        titlebar: Some(TitlebarOptions { title: Some("ice3tier".into()), ..TitlebarOptions::default() }),
        app_id: Some("com.github.fuqiuluo.ice3tier.desktop".into()),
        ..WindowOptions::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Panel::new(desk, window, cx))) {
        Ok((handle, _)) => {
            cx.set_global(Opened(handle));
            #[cfg(any(target_os = "macos", windows))]
            let _ = handle.update(cx, |_, window, _| window.on_next_frame(|_, cx| crate::update::window_ready(cx)));
            cx.activate(true);
            #[cfg(feature = "snapshot")]
            snapshots(handle, cx);
        }
        Err(error) => eprintln!("打不开窗口：{error:#}"),
    }
}

/// 开发用：每秒把窗口渲染进 `I3T_DESKTOP_SNAPSHOT` 指的 PNG。
#[cfg(feature = "snapshot")]
fn snapshots(handle: AnyWindowHandle, cx: &mut App) {
    let Some(path) = std::env::var_os("I3T_DESKTOP_SNAPSHOT") else { return };
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let rendered = handle.update(cx, |_, window, _| window.render_to_image());
            match rendered {
                Ok(Ok(image)) => {
                    if let Err(error) = image.save(&path) {
                        eprintln!("截图写不进去：{error}");
                    }
                }
                Ok(Err(error)) => eprintln!("截不了图：{error:#}"),
                Err(_) => break,
            }
        }
    })
    .detach();
}

pub struct Panel {
    desk: Entity<Desk>,
    token: Entity<InputState>,
    /// 经浏览器授权加入时填的入网地址。加入之后也留着，下次不用再填。
    address: Entity<InputState>,
    exit_draft: Option<ExitOptions>,
    troubleshooting: bool,
    /// 画的时候用的语言：换了语言时输入框的提示跟着换。
    language: &'static str,
    /// 节点在退避时，按时重画倒计时：后台只在 Core 的回答变了时才交来更新，退避时它每次都一样。
    countdown: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Panel {
    fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let token = cx.new(|cx| InputState::new(window, cx).placeholder(t!("page-token")));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(t!("page-login-address")));
        let subscriptions = vec![
            cx.observe_in(&desk, window, |this, _, window, cx| {
                if this.language != texts::code() {
                    this.language = texts::code();
                    this.token.update(cx, |state, cx| state.set_placeholder(t!("page-token"), window, cx));
                    this.address.update(cx, |state, cx| state.set_placeholder(t!("page-login-address"), window, cx));
                }
                cx.notify();
            }),
            // 加入成功了才清掉令牌：它只能用一次，已经用掉了。没成时留着，改一改再试。
            // 不按"加入过网络"来清：被吊销、被拒绝的节点还记着原来的网络，那时清掉就把刚贴进去的令牌丢了。
            cx.subscribe_in(&desk, window, |this, _, _: &Joined, window, cx| {
                this.token.update(cx, |state, cx| state.set_value("", window, cx));
            }),
            cx.subscribe_in(&token, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.join(cx);
                }
            }),
            cx.subscribe_in(&address, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.login(cx);
                }
            }),
        ];
        Self {
            desk,
            token,
            address,
            exit_draft: None,
            troubleshooting: false,
            language: texts::code(),
            countdown: None,
            _subscriptions: subscriptions,
        }
    }

    fn act(&self, action: Action, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| desk.act(action, cx));
    }

    /// 加入按钮和输入框里的回车都走这里：按钮置灰时（只能看的账户）回车也不发。
    fn join(&self, cx: &mut Context<Self>) {
        let allowed = matches!(&self.desk.read(cx).link, Link::Connected(node) if node.can_operate() && !node.exit.as_ref().is_some_and(Exit::locked));
        let token = self.token.read(cx).value().trim().to_owned();
        if allowed && !token.is_empty() {
            self.act(Action::Join(token), cx);
        }
    }

    /// 浏览器登录的按钮和地址框里的回车都走这里。和加入一样，只能看的账户不发。
    fn login(&self, cx: &mut Context<Self>) {
        let allowed = matches!(&self.desk.read(cx).link, Link::Connected(node) if node.can_operate() && !node.exit.as_ref().is_some_and(Exit::locked));
        let address = self.address.read(cx).value().trim().to_owned();
        if allowed && !address.is_empty() {
            self.act(Action::Login(address), cx);
        }
    }

    /// 节点在退避时开着倒计时的定时重画，不在了就停。
    fn count_down(&mut self, link: &Link, cx: &mut Context<Self>) {
        let backoff = matches!(link, Link::Connected(node) if matches!(node.state, CoreState::Backoff { .. }));
        if !backoff {
            self.countdown = None;
        } else if self.countdown.is_none() {
            self.countdown = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(COUNTDOWN).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn copy(&self, address: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(address.to_owned()));
        self.desk.update(cx, |desk, cx| desk.note(t!("device-copied", address = address), cx));
    }

    /// 在后台线程打开系统浏览器，避免阻塞界面；打不开时按错误提示，不自动消失。
    fn open_browser(&self, address: &str, cx: &mut Context<Self>) {
        let address = address.to_owned();
        cx.spawn(async move |this, cx| {
            let opened = cx.background_executor().spawn(async move { i3t_login::browser::open(&address) }).await;
            if let Err(error) = opened {
                let _ = this.update(cx, |this, cx| this.desk.update(cx, |desk, cx| desk.error(error.to_string(), cx)));
            }
        })
        .detach();
    }

    /// 先问一句，确定了才做。
    fn confirm(&self, question: &str, detail: &str, yes: &str, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let cancel = t!("menu-cancel");
        let answer = window.prompt(PromptLevel::Warning, question, Some(detail), &[yes, &cancel], cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.act(action, cx));
            }
        })
        .detach();
    }

    fn header(&self, link: &Link, busy: Option<Kind>, cx: &mut Context<Self>) -> AnyElement {
        let (said, tone) = headline(link);
        let network = match link {
            Link::Connected(node) => node.identity.network.clone(),
            _ => None,
        };
        let subtitle = network.map_or_else(|| said.to_owned(), |network| format!("{said} · {network}"));
        // 加入过网络、不在等人处理的阶段时才有开关；转圈的阶段里置灰。
        let switch = match link {
            Link::Connected(node) if node.joined() => match node.state {
                CoreState::Unjoined | CoreState::Revoked | CoreState::Rejected | CoreState::ConfigError { .. } | CoreState::Unknown => None,
                CoreState::Down => Some((false, true)),
                CoreState::Running | CoreState::Backoff { .. } => Some((true, true)),
                CoreState::Starting | CoreState::Joining | CoreState::Restarting { .. } | CoreState::Stopping => Some((true, false)),
            }
            .map(|(on, settled)| (on, settled && node.can_operate() && busy.is_none())),
            _ => None,
        };
        let theme = cx.theme();
        h_flex()
            .px_4()
            .py_3()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .child(dot(tone_color(tone, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("ice3tier"))
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(subtitle)),
            )
            .when_some(switch, |this, (on, enabled)| {
                this.child(
                    Switch::new("connect")
                        .checked(on)
                        .disabled(!enabled)
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.act(if *on { Action::Up } else { Action::Down }, cx))),
                )
            })
            .into_any_element()
    }

    fn notice(&self, notice: &Notice, cx: &mut Context<Self>) -> AnyElement {
        let alert = match notice {
            Notice::Error(said) => Alert::error("notice", said.clone()),
            Notice::Note(said) => Alert::success("notice", said.clone()),
        };
        div()
            .px_4()
            .pt_3()
            .child(alert.on_close(cx.listener(|this, _, _, cx| this.desk.update(cx, |desk, cx| desk.dismiss(cx)))))
            .into_any_element()
    }

    fn body(&self, link: &Link, busy: Option<Kind>, system: bool, cx: &mut Context<Self>) -> AnyElement {
        let elevated = |id: &'static str, label: String, elevated: Elevated, cx: &mut Context<Self>| {
            Button::new(id)
                .primary()
                .label(label)
                .loading(busy == Some(Kind::Elevated(elevated)))
                .disabled(busy.is_some() && !(busy == Some(Kind::Login) && elevated == Elevated::Start))
                .on_click(cx.listener(move |this, _, _, cx| this.act(Action::Elevated(elevated), cx)))
        };
        if let Some(login) = self.desk.read(cx).login.clone() {
            let start = matches!(link, Link::Absent(Service::Stopped)).then(|| elevated("start", t!("page-start"), Elevated::Start, cx));
            return self.login_pending(&login, start, cx);
        }
        let retry = |cx: &mut Context<Self>| {
            Button::new("retry")
                .label(t!("page-retry"))
                .on_click(cx.listener(|this, _, _, cx| this.desk.update(cx, |desk, cx| desk.refresh(cx))))
        };
        match link {
            Link::Connecting => waiting(&t!("page-connecting")),
            Link::Absent(Service::NotInstalled | Service::Unknown) => {
                let install = elevated("install", t!("page-install"), Elevated::Install, cx);
                page(&t!("page-install-title"), t!("page-install-body"), Some(install), cx)
            }
            Link::Absent(Service::Stopped) => {
                let start = elevated("start", t!("page-start"), Elevated::Start, cx);
                page(&t!("page-start-title"), t!("page-start-body"), Some(start), cx)
            }
            Link::Absent(Service::Running) => {
                page(&t!("page-unreachable-title"), t!("page-no-endpoint", logs = SERVICE_LOGS), Some(retry(cx)), cx)
            }
            Link::Missing(endpoint) => {
                page(&t!("page-unreachable-title"), t!("page-not-found", endpoint = endpoint.as_str()), Some(retry(cx)), cx)
            }
            Link::Failed(said) => page(&t!("page-unreachable-title"), said.clone(), Some(retry(cx)), cx),
            // 只有系统服务才替人提权加进去；`--state-dir` 指定的节点是自己在终端里运行的。
            Link::Unauthorized(said) => {
                let allow = system.then(|| elevated("allow", t!("page-allow-me"), Elevated::AllowMe, cx));
                page(&t!("page-allow-title"), said.clone(), allow, cx)
            }
            Link::Connected(node) => self.node(node, busy, cx),
        }
    }

    /// 连上了：按节点的阶段。
    fn node(&self, node: &Node, busy: Option<Kind>, cx: &mut Context<Self>) -> AnyElement {
        let operate = node.can_operate() && busy.is_none();
        let restart = |id: &'static str, label: String, cx: &mut Context<Self>| {
            Button::new(id)
                .primary()
                .label(label)
                .loading(busy == Some(Kind::Restart))
                .disabled(!operate)
                .on_click(cx.listener(|this, _, _, cx| this.act(Action::Restart, cx)))
        };
        let page = match &node.state {
            CoreState::Running => return self.devices(node, cx),
            CoreState::Unjoined => self.join_form(&t!("page-join-title"), &t!("page-join-body"), node, busy, cx),
            CoreState::Revoked => self.join_form(&t!("status-revoked"), &t!("page-revoked-body"), node, busy, cx),
            CoreState::Rejected => self.join_form(&t!("status-rejected"), &t!("page-rejected-body"), node, busy, cx),
            CoreState::Down => {
                let up = Button::new("up")
                    .primary()
                    .label(t!("menu-connect"))
                    .loading(busy == Some(Kind::Up))
                    .disabled(!operate)
                    .on_click(cx.listener(|this, _, _, cx| this.act(Action::Up, cx)));
                page(&t!("status-down"), t!("page-down-body"), Some(up), cx)
            }
            CoreState::ConfigError { message, path } => {
                // Core 的说明里一般已经写了是哪个文件。
                let said = if message.contains(path.as_str()) {
                    message.clone()
                } else {
                    format!("{message}\n\n{}", t!("page-config-path", path = path.as_str()))
                };
                page(&t!("page-config-error-title"), said, Some(restart("reload", t!("page-reload"), cx)), cx)
            }
            CoreState::Backoff { message, retry_at } => {
                let left = i3t_model::local::parse_timestamp(retry_at)
                    .and_then(|at| at.duration_since(std::time::SystemTime::now()).ok())
                    .map(|left| t!("page-retry-in", seconds = left.as_secs().max(1)));
                let said = left.map_or_else(|| message.clone(), |left| format!("{message}\n\n{left}"));
                page(&t!("page-backoff-title"), said, Some(restart("retry-now", t!("page-retry-now"), cx)), cx)
            }
            CoreState::Starting | CoreState::Joining | CoreState::Restarting { .. } | CoreState::Stopping | CoreState::Unknown => {
                return waiting(&node_headline(node).0);
            }
        };
        if node.can_operate() {
            page
        } else {
            let read_only = div().px_4().text_xs().text_color(cx.theme().muted_foreground).child(t!("page-read-only"));
            v_flex().child(page).child(read_only).into_any_element()
        }
    }

    fn join_form(&self, title: &str, body: &str, node: &Node, busy: Option<Kind>, cx: &mut Context<Self>) -> AnyElement {
        let blocked = !node.can_operate() || busy.is_some() || node.exit.as_ref().is_some_and(Exit::locked);
        let button = Button::new("join")
            .primary()
            .label(t!("page-join"))
            .loading(busy == Some(Kind::Join))
            .disabled(blocked)
            .on_click(cx.listener(|this, _, _, cx| this.join(cx)));
        let login = Button::new("login")
            .label(t!("page-login"))
            .loading(busy == Some(Kind::Login))
            .disabled(blocked)
            .on_click(cx.listener(|this, _, _, cx| this.login(cx)));
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .p_4()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
            .child(div().text_sm().text_color(muted).child(body.to_owned()))
            .child(Input::new(&self.token))
            .child(h_flex().justify_end().child(button))
            .child(div().pt_2().text_sm().text_color(muted).child(t!("page-login-or")))
            .child(Input::new(&self.address))
            .child(h_flex().justify_end().child(login))
            .into_any_element()
    }

    /// 提交给 Core 前都能取消，断开时可以启动服务，不用重新申请。
    fn login_pending(&self, login: &LoginView, start: Option<Button>, cx: &mut Context<Self>) -> AnyElement {
        let cancel = Button::new("login-cancel")
            .ghost()
            .label(t!("page-login-cancel"))
            .on_click(cx.listener(|this, _, _, cx| this.desk.update(cx, |desk, cx| desk.cancel_login(cx))));
        let (code, uri, complete) = match &login.phase {
            Phase::Starting | Phase::WaitingForCore { .. } => {
                let message = if let Phase::WaitingForCore { network } = &login.phase {
                    t!("page-login-wait-core", network = network.as_str())
                } else {
                    t!("page-login-starting", url = login.url.as_str())
                };
                return v_flex()
                    .child(waiting(&message))
                    .child(h_flex().px_4().gap_2().justify_end().child(cancel).when_some(start, |this, start| this.child(start)))
                    .into_any_element();
            }
            Phase::Joining { network } => return waiting(&t!("page-login-joining", network = network.as_str())),
            Phase::Waiting { code, verification_uri, verification_uri_complete } => {
                (code.clone(), verification_uri.clone(), verification_uri_complete.clone())
            }
        };
        let muted = cx.theme().muted_foreground;
        let field = |label: String, value: String| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().w(px(96.)).flex_none().text_color(muted).child(label))
                .child(div().flex_1().min_w_0().truncate().child(value))
        };
        let open = Button::new("login-open")
            .label(t!("page-login-open"))
            .on_click(cx.listener(move |this, _, _, cx| this.open_browser(&complete, cx)));
        let copy = uri.clone();
        v_flex()
            .gap_3()
            .p_4()
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(t!("page-login-title")))
            .when(!matches!(self.desk.read(cx).link, Link::Connected(_)), |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .child(div().text_sm().flex_1().child(t!("login-core-offline")))
                        .when_some(start, |this, start| this.child(start)),
                )
            })
            .child(div().text_sm().text_color(muted).child(t!("page-login-body")))
            .child(
                v_flex()
                    .child(div().text_xs().text_color(muted).child(t!("page-login-code")))
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(code)),
            )
            .child(field(t!("page-login-device"), login.device.clone()))
            .child(field(t!("page-login-fingerprint"), login.fingerprint.clone()))
            .child(
                div()
                    .id("login-uri")
                    .text_xs()
                    .text_color(muted)
                    .cursor_pointer()
                    .child(t!("page-login-elsewhere", uri = uri.as_str()))
                    .on_click(cx.listener(move |this, _, _, cx| this.copy(&copy, cx))),
            )
            .child(h_flex().gap_2().justify_end().child(cancel).child(open))
            .into_any_element()
    }

    /// 公司出口与节点的连接开关独立。停机、失联和撤权时仍展示原选择。
    fn company_exit(&self, node: &Node, exit: &Exit, busy: Option<Kind>, cx: &mut Context<Self>) -> AnyElement {
        let can_change = busy.is_none() && node.can_operate();
        let can_pick = can_change && node.state == CoreState::Running && exit.can_select;

        let (hint, tone) = match exit.state {
            ExitState::Unsupported => (t!("exit-unsupported"), Tone::Quiet),
            ExitState::NeedsNetwork => (t!("exit-needs-network"), Tone::Quiet),
            ExitState::GuardUnknown if exit.phase == "releasing" => (t!("exit-releasing"), Tone::Busy),
            ExitState::GuardUnknown if exit.guard == Some(false) => (t!("exit-guard-partial"), Tone::Bad),
            ExitState::GuardUnknown => (t!("exit-guard-unknown"), Tone::Bad),
            ExitState::Blocked => (t!("exit-blocked"), Tone::Bad),
            ExitState::Waiting => (t!("exit-waiting"), Tone::Busy),
            ExitState::Routed => (t!("exit-routed"), Tone::Good),
            ExitState::Local => (t!("exit-hint"), Tone::Quiet),
        };
        let title = exit.label().unwrap_or_else(|| if exit.locked() { t!("exit-locked") } else { t!("exit-local") });
        let (border, muted) = (cx.theme().border, cx.theme().muted_foreground);
        let choosing = self.exit_draft.is_some() && can_pick;
        let current = exit.options;
        let mut card = v_flex()
            .id("company-exit")
            .px_4()
            .py_3()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_2()
                    .child(dot(tone_color(tone, cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_xs().text_color(muted).child(format!("{} · {}", t!("exit-title"), exit.phase_label())))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(title)),
                    )
                    .when(!exit.candidates.is_empty() && !matches!(exit.state, ExitState::Unsupported | ExitState::NeedsNetwork), |row| {
                        row.child(
                            Button::new("exit-picker")
                                .small()
                                .label(if choosing { t!("menu-cancel") } else { t!("exit-choose") })
                                .disabled(!can_pick)
                                .loading(busy == Some(Kind::ExitNode))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.exit_draft = (!choosing).then_some(current);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(div().text_xs().text_color(if tone == Tone::Bad { tone_color(tone, cx) } else { muted }).child(hint));
        if exit.locked() && exit.selected.is_some() {
            card = card.child(Self::exit_details(exit, cx));
        }
        if let Some(error) = &exit.error {
            card = card.child(div().text_xs().text_color(tone_color(Tone::Bad, cx)).child(error.clone()));
        }
        if let Some(draft) = self.exit_draft.filter(|_| choosing) {
            card = card.child(self.exit_picker(exit, draft, cx));
        }
        if exit.can_disable() {
            card = card.child(
                h_flex().justify_end().child(
                    Button::new("exit-off")
                        .ghost()
                        .xsmall()
                        .label(if exit.phase == "releasing" { t!("page-retry") } else { t!("exit-off") })
                        .disabled(!can_change)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.exit_draft = None;
                            this.confirm(&t!("exit-question"), &t!("exit-detail"), &t!("exit-confirm"), Action::ExitNode(None), window, cx);
                        })),
                ),
            );
        }
        card.into_any_element()
    }

    fn exit_details(exit: &Exit, cx: &Context<Self>) -> AnyElement {
        let current = exit.options;
        let mode = if current.subnets_only { t!("exit-subnets") } else { t!("exit-full") };
        let lan = if current.subnets_only || current.allow_lan { t!("exit-lan-on") } else { t!("exit-lan-off") };
        let mut auth = match exit.authorization.as_str() {
            "granted" => t!("exit-granted"),
            "revoked" => t!("exit-revoked"),
            _ => t!("exit-unverified"),
        };
        if exit.cached {
            auth = format!("{auth} · {}", t!("exit-cached"));
        }
        let mut details = v_flex().gap_1().text_xs().text_color(cx.theme().muted_foreground).child(format!("{mode} · {lan}")).child(auth);
        let state = exit.path_label();
        if !current.subnets_only {
            let ipv6 = if exit.guard == Some(true) && exit.phase == "protected" { t!("exit-ipv6-block") } else { t!("exit-unchecked") };
            details = details.child(format!("IPv4 · {state}    IPv6 · {ipv6}"));
        }
        if !exit.subnets.is_empty() {
            details = details.child(format!("{} · {state}", exit.subnets.join(", ")));
        }
        if !current.subnets_only || !exit.domains.is_empty() {
            let domains = if current.subnets_only { exit.domains.join(", ") } else { t!("exit-all-domains") };
            let dns = if exit.dns_failed && exit.state != ExitState::Blocked { t!("exit-dns-failed") } else { state };
            details = details.child(format!("DNS · {domains} · {dns}"));
        }
        details.into_any_element()
    }

    fn exit_picker(&self, exit: &Exit, draft: ExitOptions, cx: &mut Context<Self>) -> AnyElement {
        let current = exit.options;
        let muted = cx.theme().muted_foreground;
        let mut card = v_flex().gap_2();
        let mut modes = h_flex().gap_1();
        for (name, label, subnets_only) in [("exit-full", t!("exit-full"), false), ("exit-subnets", t!("exit-subnets"), true)] {
            modes = modes.child(
                Button::new(name).small().label(label).when(draft.subnets_only == subnets_only, |button| button.primary()).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.exit_draft = Some(ExitOptions { subnets_only, ..draft });
                        cx.notify();
                    }),
                ),
            );
        }
        card = card.child(modes);
        if !draft.subnets_only {
            card = card.child(
                Button::new("exit-lan").small().label(if draft.allow_lan { t!("exit-lan-on") } else { t!("exit-lan-off") }).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.exit_draft = Some(ExitOptions { allow_lan: !draft.allow_lan, ..draft });
                        cx.notify();
                    }),
                ),
            );
        }
        card = card.child(div().text_xs().text_color(muted).child(t!("exit-apply-hint")));
        for gateway in &exit.candidates {
            let id = gateway.id;
            let chosen = Some(id) == exit.selected;
            let warn = exit.selected.is_some()
                && (!chosen
                    || (draft.subnets_only && !current.subnets_only)
                    || (!draft.subnets_only && draft.allow_lan && !current.allow_lan));
            let label = if gateway.offline { format!("{} · {}", gateway.label, t!("exit-offline")) } else { gateway.label.clone() };
            let label = if chosen { format!("✓ {label}") } else { label };
            card = card.child(
                Button::new(SharedString::from(format!("exit-node-{id}")))
                    .small()
                    .w_full()
                    .label(label)
                    .disabled(if chosen { current == draft } else { gateway.offline })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.exit_draft = None;
                        let action = Action::ExitNode(Some((id, draft)));
                        if warn {
                            this.confirm(
                                &t!("exit-change-question"),
                                &t!("exit-change-detail"),
                                &t!("exit-change-confirm"),
                                action,
                                window,
                                cx,
                            );
                        } else {
                            this.act(action, cx);
                        }
                    })),
            );
        }

        card.into_any_element()
    }

    fn gateway(report: &crate::core::GatewayReport, cx: &Context<Self>) -> AnyElement {
        let phase = match report.phase.as_str() {
            "ready" => t!("exit-ready"),
            "partial" => t!("exit-partial"),
            "paused" => t!("exit-paused"),
            "cleaning" => t!("exit-cleaning"),
            _ => t!("exit-wait"),
        };
        let mut card = v_flex()
            .px_4()
            .py_3()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("{} · {phase}", t!("exit-gateway"))));
        if let Some(interface) = &report.interface {
            let wan = if report.wan { t!("exit-ready") } else { t!("exit-paused") };
            card = card.child(div().text_xs().child(format!("IPv4 · {interface} · {wan}")));
        }
        if !report.subnets.is_empty() {
            card = card.child(div().text_xs().child(format!("{} · {}", report.subnets.join(", "), t!("exit-ready"))));
        }
        card.into_any_element()
    }

    /// 节点在运行：本机，和网络里的设备。点一行复制它的地址。
    fn devices(&self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        let name = node.identity.node.clone().unwrap_or_default();
        let this_device = node.identity.virtual_ip.map(|address| {
            let detail = node.identity.fqdn.clone().unwrap_or_default();
            self.row("self", 0, &name, &detail, address.to_string(), Some(Path::Direct), cx)
        });
        let rows: Vec<AnyElement> = node
            .peers
            .iter()
            .enumerate()
            .map(|(index, peer)| {
                let route = match (peer.path, peer.rtt_ms) {
                    (Path::Direct, Some(rtt)) => format!("{} · {rtt} ms", t!("device-direct")),
                    (Path::Relay, Some(rtt)) => format!("{} · {rtt} ms", t!("device-relay")),
                    (Path::Direct, None) => t!("device-direct"),
                    (Path::Relay, None) => t!("device-relay"),
                    (Path::None, _) => t!("device-unreachable"),
                };
                let address = peer.address.map(|address| address.to_string()).unwrap_or_default();
                self.row("peer", index, &peer.name, &route, address, Some(peer.path), cx)
            })
            .collect();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_1()
            .p_2()
            .child(section(&t!("device-this-device"), muted))
            .children(this_device)
            .child(section(&t!("device-devices", count = rows.len()), muted))
            .when(rows.is_empty(), |this| this.child(div().px_2().py_1().text_sm().text_color(muted).child(t!("device-no-devices"))))
            .children(rows)
            .into_any_element()
    }

    #[expect(clippy::too_many_arguments, reason = "一行的各个部分")]
    fn row(
        &self,
        id: &'static str,
        index: usize,
        name: &str,
        detail: &str,
        address: String,
        path: Option<Path>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let color = match path {
            Some(Path::Direct) => theme.success,
            Some(Path::Relay) => theme.warning,
            _ => theme.muted_foreground,
        };
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let copyable = !address.is_empty();
        h_flex()
            .id((id, index))
            .px_2()
            .py_1p5()
            .gap_3()
            .rounded_md()
            .child(dot(color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(name.to_owned()))
                    .child(div().text_xs().text_color(muted).truncate().child(detail.to_owned())),
            )
            .child(div().text_sm().text_color(muted).child(address.clone()))
            .when(copyable, |this| {
                this.cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.copy(&address, cx)))
            })
            .into_any_element()
    }

    #[cfg(any(target_os = "macos", windows))]
    fn desktop_update(&self, cx: &Context<Self>) -> Option<AnyElement> {
        use crate::update::Status;

        let desk = self.desk.read(cx);
        let status = &desk.updater.as_ref()?.status;
        let action = match status {
            Status::Current => return None,
            Status::Checking | Status::Downloading(_) => None,
            Status::Failed(_) => Some(t!("page-retry")),
            Status::Ready(_) => Some(t!("update-restart")),
        };
        let restart = matches!(status, Status::Ready(_));
        let theme = cx.theme();
        let row = h_flex().px_4().py_2().gap_2().border_t_1().border_color(theme.border);
        let row = row
            .when(action.is_none(), |row| row.child(Spinner::new()))
            .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).child(status.label()));
        Some(
            row.when_some(action, |row, label| {
                row.child(Button::new("desktop-update").xsmall().label(label).disabled(!status.enabled(desk)).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if restart {
                            this.desk.update(cx, crate::update::restart);
                        } else {
                            this.desk.update(cx, crate::update::check);
                        }
                    },
                )))
            })
            .into_any_element(),
        )
    }

    fn footer(&self, link: &Link, busy: Option<Kind>, system: bool, cx: &mut Context<Self>) -> AnyElement {
        let desktop = env!("CARGO_PKG_VERSION");
        let version = match link {
            Link::Connected(node) => t!("menu-version-with-core", desktop = desktop, core = node.version.as_str()),
            _ => t!("menu-version", desktop = desktop),
        };
        let leave = matches!(link, Link::Connected(node) if node.can_leave());
        // 服务装着（连得上，或者服务管理器说它在）时才谈得上卸载。
        let locked = matches!(link, Link::Connected(node) if node.exit.as_ref().is_some_and(Exit::locked));
        let installed = system
            && !locked
            && matches!(link, Link::Connected(_) | Link::Unauthorized(_) | Link::Absent(Service::Stopped | Service::Running));
        let theme = cx.theme();
        h_flex()
            .px_4()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(version))
            .when(leave, |this| {
                this.child(Button::new("leave").ghost().xsmall().label(t!("menu-leave")).disabled(busy.is_some()).on_click(cx.listener(
                    |this, _, window, cx| {
                        let (question, detail, yes) = (t!("menu-leave-question"), t!("menu-leave-detail"), t!("menu-leave-confirm"));
                        this.confirm(&question, &detail, &yes, Action::Leave, window, cx);
                    },
                )))
            })
            .when(installed, |this| {
                this.child(Button::new("uninstall").ghost().xsmall().label(t!("menu-uninstall")).disabled(busy.is_some()).on_click(
                    cx.listener(|this, _, window, cx| {
                        let (question, detail) = (t!("menu-uninstall-question"), t!("menu-uninstall-detail"));
                        let yes = t!("menu-uninstall-confirm");
                        this.confirm(&question, &detail, &yes, Action::Elevated(Elevated::Uninstall), window, cx);
                    }),
                ))
            })
            .when(system && matches!(link, Link::Connected(_)), |row| {
                row.child(Button::new("network-settings").ghost().xsmall().label(t!("exit-settings")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.troubleshooting = !this.troubleshooting;
                        cx.notify();
                    },
                )))
            })
            .child(self.language_menu(cx))
            .into_any_element()
    }

    fn troubleshooting(&self, link: &Link, busy: Option<Kind>, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mut panel = v_flex().px_4().py_2().gap_1().child(div().text_sm().child(t!("exit-troubleshoot")));
        if !matches!(link, Link::Connected(_))
            && let Some((at, exit)) = &self.desk.read(cx).last_exit
        {
            let state = format!("{} · {}", exit.label().unwrap_or_else(|| t!("exit-title")), exit.phase_label());
            panel = panel.child(div().text_xs().text_color(muted).child(t!("exit-last", at = at.as_str(), state = state)));
        }
        panel
            .child(div().text_xs().text_color(muted).child(t!("exit-recover-hint")))
            .child(
                Button::new("exit-recover")
                    .small()
                    .label(t!("exit-recover"))
                    .disabled(busy.is_some())
                    .loading(busy == Some(Kind::Elevated(Elevated::Recover)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.confirm(
                            &t!("exit-recover-question"),
                            &t!("exit-recover-detail"),
                            &t!("exit-recover"),
                            Action::Elevated(Elevated::Recover),
                            window,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    }

    /// 语言菜单：地球的图标，点开是"跟随系统"和每种语言（用它自己的文字写的名字），勾着的是选的那一项。Linux 上没有
    /// 菜单栏图标，只有这里能换；macOS、Windows 上菜单栏菜单里也有一个。
    fn language_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.desk.read(cx).language;
        let desk = self.desk.clone();
        Button::new("language").ghost().xsmall().icon(IconName::Globe).tooltip(t!("language-menu")).dropdown_menu_with_anchor(
            Anchor::BottomRight,
            move |menu, _, _| {
                let item = |label: String, choice: Choice| {
                    let desk = desk.clone();
                    PopupMenuItem::new(label)
                        .checked(chosen == choice)
                        .on_click(move |_, _, cx| desk.update(cx, |desk, cx| desk.choose_language(choice, cx)))
                };
                let menu = menu.item(item(t!("language-system"), Choice::System)).separator();
                texts::languages().into_iter().fold(menu, |menu, (code, name)| menu.item(item(name, Choice::Language(code))))
            },
        )
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (link, busy, notice, system) = {
            let desk = self.desk.read(cx);
            (desk.link.clone(), desk.busy, desk.notice.clone(), desk.system)
        };
        self.count_down(&link, cx);
        let header = self.header(&link, busy, cx);
        let notice = notice.map(|notice| self.notice(&notice, cx));
        let exit = match &link {
            Link::Connected(node) => node.exit.as_ref().map(|exit| self.company_exit(node, exit, busy, cx)),
            _ => None,
        };
        let gateway = match &link {
            Link::Connected(node) => node.gateway.as_ref().map(|report| Self::gateway(report, cx)),
            _ => None,
        };
        let body = self.body(&link, busy, system, cx);
        let footer = self.footer(&link, busy, system, cx);
        #[cfg(any(target_os = "macos", windows))]
        let footer = v_flex().children(self.desktop_update(cx)).child(footer);
        let recovery = (system && (self.troubleshooting || !matches!(link, Link::Connected(_) | Link::Connecting)))
            .then(|| self.troubleshooting(&link, busy, cx));
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .child(header)
            .children(notice)
            .child(div().id("body").flex_1().min_h_0().overflow_y_scroll().children(gateway).children(exit).children(recovery).child(body))
            .child(footer)
    }
}

/// 一页说明：标题、一段话、一个按钮。
fn page(title: &str, body: impl Into<SharedString>, button: Option<Button>, cx: &App) -> AnyElement {
    v_flex()
        .gap_3()
        .p_4()
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child(body.into()))
        .when_some(button, |this, button| this.child(h_flex().justify_end().child(button)))
        .into_any_element()
}

fn waiting(said: &str) -> AnyElement {
    h_flex().gap_2().p_4().child(Spinner::new()).child(div().text_sm().child(said.to_owned())).into_any_element()
}

fn section(title: &str, color: Hsla) -> impl IntoElement {
    div().px_2().pt_3().pb_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(color).child(title.to_owned())
}

fn dot(color: Hsla) -> impl IntoElement {
    div().flex_none().size(px(8.)).rounded_full().bg(color)
}

fn tone_color(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Good => theme.success,
        Tone::Busy => theme.warning,
        Tone::Bad => theme.danger,
        Tone::Quiet => theme.muted_foreground,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use i3t_model::local::{Identity, Role};
    use tokio::sync::mpsc;

    use super::*;
    use crate::core::{Request, Update};

    fn node(state: CoreState, role: Role) -> Node {
        let joined = state != CoreState::Unjoined;
        let identity = Identity {
            network: joined.then(|| "corp".to_owned()),
            controller: joined.then(|| "https://controller.example".to_owned()),
            node: joined.then(|| "mac-mini".to_owned()),
            virtual_ip: joined.then(|| std::net::Ipv4Addr::new(10, 66, 0, 1)),
            ..Identity::default()
        };
        Node { version: "0.1.34".into(), role, state, identity, peers: Vec::new(), exit: None, gateway: None }
    }

    /// 开一个窗口，界面看到的是 `link`。返回窗口、窗口里的界面，和界面发给后台的请求。
    fn open(cx: &mut TestAppContext, link: Link) -> (Entity<Panel>, &mut VisualTestContext, mpsc::UnboundedReceiver<Request>) {
        let (panel, window, sent, _) = open_live(cx, link);
        (panel, window, sent)
    }

    /// 同 [`open`]，另外给出往界面送更新的一头。
    fn open_live(
        cx: &mut TestAppContext,
        link: Link,
    ) -> (Entity<Panel>, &mut VisualTestContext, mpsc::UnboundedReceiver<Request>, smol::channel::Sender<Update>) {
        open_with_settings(cx, link, None)
    }

    /// 同 [`open_live`]，选了语言时记进 `settings`。
    fn open_with_settings(
        cx: &mut TestAppContext,
        link: Link,
        settings: Option<std::path::PathBuf>,
    ) -> (Entity<Panel>, &mut VisualTestContext, mpsc::UnboundedReceiver<Request>, smol::channel::Sender<Update>) {
        cx.update(gpui_kit::init);
        let (requests, sent) = mpsc::unbounded_channel();
        let (updates, received) = smol::channel::unbounded();
        let desk = cx.update(|cx| Desk::new(requests, received, true, Choice::System, settings, cx));
        updates.try_send(Update::Link(link)).unwrap();
        let (panel, window) = cx.add_window_view(|window, cx| Panel::new(desk, window, cx));
        window.run_until_parked();
        (panel, window, sent, updates)
    }

    fn click(window: &mut VisualTestContext, id: &'static str) {
        window.update(|window, cx| window.click(id, cx));
        window.run_until_parked();
    }

    fn acted(sent: &mut mpsc::UnboundedReceiver<Request>) -> Option<Action> {
        match sent.try_recv() {
            Ok(Request::Act(action)) => Some(action),
            _ => None,
        }
    }

    fn connected(state: CoreState, role: Role) -> Link {
        Link::Connected(Box::new(node(state, role)))
    }

    /// 往输入框里填令牌，返回输入框。
    fn type_token(panel: &Entity<Panel>, window: &mut VisualTestContext, text: &str) -> Entity<InputState> {
        let token = window.read(|cx| panel.read(cx).token.clone());
        window.update(|window, cx| token.update(cx, |state, cx| state.set_value(text.to_owned(), window, cx)));
        token
    }

    fn token_text(window: &mut VisualTestContext, token: &Entity<InputState>) -> String {
        window.read(|cx| token.read(cx).value().to_string())
    }

    /// 在输入框里按回车。
    fn press_enter(window: &mut VisualTestContext, token: &Entity<InputState>) {
        window.update(|window, cx| token.update(cx, |state, cx| state.focus(window, cx)));
        window.simulate_keystrokes("enter");
        window.run_until_parked();
    }

    #[gpui_kit::test]
    fn without_the_service_the_one_thing_to_do_is_install_it(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, Link::Absent(Service::NotInstalled));
        click(window, "install");
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::Install)));
        // 在做的时候再点不再发。
        click(window, "install");
        assert_eq!(acted(&mut sent), None);
    }

    #[gpui_kit::test]
    fn a_stopped_service_is_started_and_a_refused_account_asks_to_be_let_in(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, Link::Absent(Service::Stopped));
        click(window, "start");
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::Start)));

        let (_, window, mut sent) = open(cx, Link::Unauthorized("ask an admin".into()));
        click(window, "allow");
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::AllowMe)));
    }

    #[gpui_kit::test]
    fn the_token_typed_in_is_what_join_sends(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let token = type_token(&panel, window, "  i3t-token  ");
        click(window, "join");
        assert_eq!(acted(&mut sent), Some(Action::Join("i3t-token".into())));
        // 加入了：输入框里的令牌清掉。
        updates.try_send(Update::Done(Kind::Join, Ok(()))).unwrap();
        updates.try_send(Update::Link(connected(CoreState::Running, Role::Operator))).unwrap();
        window.run_until_parked();
        assert_eq!(token_text(window, &token), "");
    }

    #[gpui_kit::test]
    fn a_revoked_node_keeps_the_new_token_until_the_join_works(cx: &mut TestAppContext) {
        // 被吊销的节点还记着原来的网络。
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Revoked, Role::Operator));
        let token = type_token(&panel, window, "i3t-new");
        click(window, "join");
        assert_eq!(acted(&mut sent), Some(Action::Join("i3t-new".into())));
        assert_eq!(token_text(window, &token), "i3t-new", "等 Core 回答时还在");
        updates.try_send(Update::Done(Kind::Join, Err("expired".into()))).unwrap();
        window.run_until_parked();
        assert_eq!(token_text(window, &token), "i3t-new", "没加入成，留着再试");
        click(window, "join");
        assert_eq!(acted(&mut sent), Some(Action::Join("i3t-new".into())));
        updates.try_send(Update::Done(Kind::Join, Ok(()))).unwrap();
        window.run_until_parked();
        assert_eq!(token_text(window, &token), "");
    }

    #[gpui_kit::test]
    fn enter_joins_like_the_button_and_not_for_a_reader(cx: &mut TestAppContext) {
        let (panel, window, mut sent) = open(cx, connected(CoreState::Unjoined, Role::Operator));
        let token = type_token(&panel, window, "i3t-token");
        press_enter(window, &token);
        assert_eq!(acted(&mut sent), Some(Action::Join("i3t-token".into())));

        let (panel, window, mut sent) = open(cx, connected(CoreState::Unjoined, Role::Reader));
        let token = type_token(&panel, window, "i3t-token");
        press_enter(window, &token);
        assert_eq!(acted(&mut sent), None, "只能看的账户按回车也不发令牌");
    }

    fn waiting_for_approval() -> LoginView {
        LoginView {
            attempt: crate::login::Attempt::default(),
            url: "https://join.example.com".into(),
            device: "mac-mini (macos-aarch64)".into(),
            fingerprint: "AAAA BBBB CCCC DDDD".into(),
            phase: Phase::Waiting {
                code: "BCDF-GHJK".into(),
                verification_uri: "https://join.example.com/login".into(),
                verification_uri_complete: "https://join.example.com/login?code=BCDF-GHJK".into(),
            },
        }
    }

    #[gpui_kit::test]
    fn the_address_typed_in_is_what_browser_login_sends_and_not_for_a_reader(cx: &mut TestAppContext) {
        let (panel, window, mut sent) = open(cx, connected(CoreState::Unjoined, Role::Operator));
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("  join.example.com ", window, cx)));
        click(window, "login");
        assert_eq!(acted(&mut sent), Some(Action::Login("join.example.com".into())));
        click(window, "join");
        assert_eq!(acted(&mut sent), None, "申请时不能同时用令牌加入");

        let (panel, window, mut sent) = open(cx, connected(CoreState::Unjoined, Role::Reader));
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("join.example.com", window, cx)));
        press_enter(window, &address);
        assert_eq!(acted(&mut sent), None, "只能看的账户不申请");
    }

    #[gpui_kit::test]
    fn waiting_for_approval_shows_the_code_and_can_be_cancelled(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("join.example.com", window, cx)));
        click(window, "login");
        assert_eq!(acted(&mut sent), Some(Action::Login("join.example.com".into())));
        updates.try_send(Update::Login(Some(waiting_for_approval()))).unwrap();
        window.run_until_parked();
        window.update(|window, _| {
            assert!(window.try_find("login-cancel").is_some() && window.try_find("login-open").is_some(), "等批准的那一页");
            assert!(window.try_find("join").is_none(), "等批准时不显示令牌的输入");
        });
        click(window, "login-cancel");
        assert!(matches!(sent.try_recv(), Ok(Request::CancelLogin)));
        window.update(|window, _| assert!(window.try_find("login-cancel").is_none(), "取消了，回到加入的那一页"));
        assert!(window.read(|cx| panel.read(cx).desk.read(cx).login.is_none()));
        // 放开了：可以改了地址再申请。
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("other.example.com", window, cx)));
        click(window, "login");
        assert_eq!(acted(&mut sent), Some(Action::Login("other.example.com".into())));
    }

    #[gpui_kit::test]
    fn cancelling_while_core_is_offline_releases_start_and_ignores_old_updates(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("join.example.com", window, cx)));
        click(window, "login");
        assert!(matches!(acted(&mut sent), Some(Action::Login(_))));
        let old = waiting_for_approval();
        updates.try_send(Update::Login(Some(old.clone()))).unwrap();
        updates.try_send(Update::Link(Link::Absent(Service::Stopped))).unwrap();
        window.run_until_parked();
        click(window, "login-cancel");
        assert!(matches!(sent.try_recv(), Ok(Request::CancelLogin)));
        assert!(!old.attempt.claim(), "取消之后迟到的批准不能再交给 Core");
        updates.try_send(Update::Login(Some(old.clone()))).unwrap();
        window.run_until_parked();
        click(window, "start");
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::Start)));
        updates.try_send(Update::Cancellation(old.attempt, i3t_login::CancelOutcome::Unknown)).unwrap();
        window.run_until_parked();
        assert!(window.read(|cx| panel.read(cx).desk.read(cx).notice.is_none()));
    }

    #[gpui_kit::test]
    fn starting_the_stopped_service_keeps_the_approval_and_allows_cancellation(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("join.example.com", window, cx)));
        click(window, "login");
        assert!(matches!(acted(&mut sent), Some(Action::Login(_))));
        let mut view = waiting_for_approval();
        updates.try_send(Update::Login(Some(view.clone()))).unwrap();
        updates.try_send(Update::Link(Link::Absent(Service::Stopped))).unwrap();
        window.run_until_parked();
        click(window, "start");
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::Start)));
        view.phase = Phase::WaitingForCore { network: "office".into() };
        updates.try_send(Update::Login(Some(view.clone()))).unwrap();
        updates.try_send(Update::Done(Kind::Elevated(Elevated::Start), Ok(()))).unwrap();
        window.run_until_parked();
        assert!(view.attempt.open());
        assert_eq!(window.read(|cx| panel.read(cx).desk.read(cx).busy), Some(Kind::Login));
        click(window, "start");
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::Start)));
        click(window, "login-cancel");
        assert!(matches!(sent.try_recv(), Ok(Request::CancelLogin)));
        assert!(!view.attempt.open());
        assert_eq!(window.read(|cx| panel.read(cx).desk.read(cx).busy), Some(Kind::Elevated(Elevated::Start)));
    }

    #[gpui_kit::test]
    fn cannot_cancel_after_join_was_dispatched_even_if_its_view_is_delayed(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("join.example.com", window, cx)));
        click(window, "login");
        assert!(matches!(acted(&mut sent), Some(Action::Login(_))));
        let old = waiting_for_approval();
        updates.try_send(Update::Login(Some(old.clone()))).unwrap();
        window.run_until_parked();
        assert!(old.attempt.claim());
        click(window, "login-cancel");
        assert!(sent.try_recv().is_err());
        assert_eq!(window.read(|cx| panel.read(cx).desk.read(cx).busy), Some(Kind::Login));
    }

    #[gpui_kit::test]
    fn failing_to_open_the_browser_shows_a_persistent_error_notice(cx: &mut TestAppContext) {
        let (panel, window, _, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let mut view = waiting_for_approval();
        view.phase = Phase::Waiting {
            code: "BCDF-GHJK".into(),
            verification_uri: "https://join.example.com/login".into(),
            verification_uri_complete: "file:///etc/passwd".into(),
        };
        updates.try_send(Update::Login(Some(view))).unwrap();
        window.run_until_parked();

        // 先放一条会自动消失的提示，再触发打开失败：失败提示按错误显示，且不会随定时器消失。
        let desk = window.read(|cx| panel.read(cx).desk.clone());
        window.update(|_, cx| desk.update(cx, |desk, cx| desk.note("copied".into(), cx)));
        click(window, "login-open");
        assert!(matches!(window.read(|cx| desk.read(cx).notice.clone()), Some(Notice::Error(said)) if !said.is_empty()));
        window.executor().advance_clock(std::time::Duration::from_secs(5));
        window.run_until_parked();
        assert!(matches!(window.read(|cx| desk.read(cx).notice.clone()), Some(Notice::Error(_))));
    }

    #[gpui_kit::test]
    fn a_login_that_ends_in_a_join_clears_the_token_and_a_failure_is_shown(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, connected(CoreState::Unjoined, Role::Operator));
        let token = type_token(&panel, window, "i3t-half-typed");
        let address = window.read(|cx| panel.read(cx).address.clone());
        window.update(|window, cx| address.update(cx, |state, cx| state.set_value("join.example.com", window, cx)));
        click(window, "login");
        assert_eq!(acted(&mut sent), Some(Action::Login("join.example.com".into())));
        updates.try_send(Update::Login(None)).unwrap();
        updates.try_send(Update::Done(Kind::Login, Err("denied".into()))).unwrap();
        window.run_until_parked();
        assert_eq!(window.read(|cx| panel.read(cx).desk.read(cx).notice.clone()), Some(Notice::Error("denied".into())));
        assert_eq!(token_text(window, &token), "i3t-half-typed");
        click(window, "login");
        assert_eq!(acted(&mut sent), Some(Action::Login("join.example.com".into())), "没成可以再试");
        updates.try_send(Update::Done(Kind::Login, Ok(()))).unwrap();
        window.run_until_parked();
        assert_eq!(token_text(window, &token), "", "加入了，令牌框也清掉");
    }

    #[gpui_kit::test]
    fn the_retry_countdown_ticks_only_while_backing_off(cx: &mut TestAppContext) {
        let retry_at = i3t_model::local::timestamp(std::time::SystemTime::now() + std::time::Duration::from_secs(30), false);
        let backoff = CoreState::Backoff { message: "port taken".into(), retry_at };
        let (panel, window, _, updates) = open_live(cx, connected(backoff, Role::Operator));
        // 后台没有再交来更新，窗口也每隔一会儿重画。
        let redrawn = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = redrawn.clone();
        let _watch = window.update(|_, cx| cx.observe(&panel, move |_, _| counted.set(counted.get() + 1)));
        let after_a_second = |window: &mut VisualTestContext| {
            let before = redrawn.get();
            window.executor().advance_clock(std::time::Duration::from_secs(1));
            window.run_until_parked();
            redrawn.get() - before
        };
        assert!(after_a_second(window) >= 2);
        updates.try_send(Update::Link(connected(CoreState::Running, Role::Operator))).unwrap();
        window.run_until_parked();
        assert!(window.read(|cx| panel.read(cx).countdown.is_none()));
        assert_eq!(after_a_second(window), 0, "不在退避了就不再重画");
    }

    #[gpui_kit::test]
    fn the_switch_disconnects_a_running_node_and_the_button_connects_a_stopped_one(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, Link::Connected(Box::new(node(CoreState::Running, Role::Operator))));
        click(window, "connect");
        assert_eq!(acted(&mut sent), Some(Action::Down));

        let (_, window, mut sent) = open(cx, Link::Connected(Box::new(node(CoreState::Down, Role::Operator))));
        click(window, "up");
        assert_eq!(acted(&mut sent), Some(Action::Up));
    }

    #[gpui_kit::test]
    fn a_reader_can_look_but_not_change(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, Link::Connected(Box::new(node(CoreState::Running, Role::Reader))));
        click(window, "connect");
        assert_eq!(acted(&mut sent), None);
        window.update(|window, _| assert!(window.try_find("leave").is_none(), "只能看的账户没有离开网络"));

        let (_, window, mut sent) = open(cx, Link::Connected(Box::new(node(CoreState::Unjoined, Role::Reader))));
        click(window, "join");
        assert_eq!(acted(&mut sent), None);
    }

    #[gpui_kit::test]
    fn a_static_node_cannot_leave(cx: &mut TestAppContext) {
        let mut running = node(CoreState::Running, Role::Operator);
        window_has_leave(cx, Link::Connected(Box::new(running.clone())), true);
        running.identity.controller = None;
        window_has_leave(cx, Link::Connected(Box::new(running)), false);
    }

    #[gpui_kit::test]
    fn leave_is_offered_only_where_the_core_takes_it(cx: &mut TestAppContext) {
        let backoff = CoreState::Backoff { message: "port taken".into(), retry_at: String::new() };
        for state in [CoreState::Running, CoreState::Down, backoff, CoreState::Revoked, CoreState::Rejected] {
            window_has_leave(cx, connected(state, Role::Operator), true);
        }
        // 已经加入过的节点在这些阶段也还有网络和 controller，Core 却一定拒绝 `leave`。
        let broken = CoreState::ConfigError { message: "bad port".into(), path: "/etc/i3t/config.toml".into() };
        let restarting = CoreState::Restarting { reason: i3t_model::local::RestartReason::Settings };
        for state in [broken, CoreState::Starting, restarting, CoreState::Joining, CoreState::Stopping, CoreState::Unknown] {
            window_has_leave(cx, connected(state, Role::Operator), false);
        }
    }

    fn with_exit(role: Role, selected: Option<u32>) -> Link {
        let mut node = node(CoreState::Running, role);
        node.exit = Some(Exit {
            selected,
            candidates: vec![crate::core::Gateway { id: 7, label: "Office · #7".to_owned(), offline: false }],
            state: if selected.is_some() { ExitState::Routed } else { ExitState::Local },
            can_select: true,
            phase: if selected.is_some() { "protected" } else { "off" }.into(),
            authorization: "granted".into(),
            cached: false,
            options: ExitOptions { subnets_only: false, allow_lan: true },
            subnets: vec![],
            domains: vec![],
            error: None,
            guard: selected.map(|_| true),
            dns_failed: false,
        });
        Link::Connected(Box::new(node))
    }

    #[gpui_kit::test]
    fn the_picker_only_sends_a_chosen_gateway_and_never_falls_back_on_withdrawal(cx: &mut TestAppContext) {
        let (_, window, mut sent, updates) = open_live(cx, with_exit(Role::Operator, None));
        click(window, "exit-picker");
        assert!(acted(&mut sent).is_none());
        click(window, "exit-node-7");
        assert_eq!(acted(&mut sent), Some(Action::ExitNode(Some((7, ExitOptions { subnets_only: false, allow_lan: true })))));
        updates.try_send(Update::Done(Kind::ExitNode, Ok(()))).unwrap();
        updates.try_send(Update::Link(with_exit(Role::Operator, Some(7)))).unwrap();
        let mut stopped = node(CoreState::Down, Role::Operator);
        let Link::Connected(active) = with_exit(Role::Operator, Some(7)) else { unreachable!() };
        stopped.exit = Some(Exit { candidates: vec![], state: ExitState::Blocked, can_select: false, ..active.exit.unwrap() });
        updates.try_send(Update::Link(Link::Connected(Box::new(stopped)))).unwrap();
        window.run_until_parked();
        assert!(acted(&mut sent).is_none());
        window.update(|window, _| assert!(window.try_find("exit-picker").is_none()));
        click(window, "exit-off");
        assert!(window.has_pending_prompt());
        assert!(acted(&mut sent).is_none());
        window.simulate_prompt_answer(&t!("menu-cancel"));
        window.run_until_parked();
        assert!(acted(&mut sent).is_none());
        click(window, "exit-off");
        window.simulate_prompt_answer(&t!("exit-confirm"));
        window.run_until_parked();
        assert_eq!(acted(&mut sent), Some(Action::ExitNode(None)));
    }

    #[gpui_kit::test]
    fn narrowing_scope_requires_confirmation_and_sends_one_change(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, with_exit(Role::Operator, Some(7)));
        window.update(|window, _| {
            assert!(window.try_find("leave").is_none());
            assert!(window.try_find("uninstall").is_none());
        });
        click(window, "exit-picker");
        click(window, "exit-subnets");
        assert!(acted(&mut sent).is_none());
        click(window, "exit-node-7");
        assert!(window.has_pending_prompt());
        assert!(acted(&mut sent).is_none());
        window.simulate_prompt_answer(&t!("exit-change-confirm"));
        window.run_until_parked();
        assert_eq!(acted(&mut sent), Some(Action::ExitNode(Some((7, ExitOptions { subnets_only: true, allow_lan: true })))));
        assert!(acted(&mut sent).is_none());
    }

    #[gpui_kit::test]
    fn first_choice_includes_lan_toggle(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, with_exit(Role::Operator, None));
        click(window, "exit-picker");
        click(window, "exit-lan");
        assert!(acted(&mut sent).is_none());
        click(window, "exit-node-7");
        assert_eq!(acted(&mut sent), Some(Action::ExitNode(Some((7, ExitOptions { subnets_only: false, allow_lan: false })))));
    }

    #[gpui_kit::test]
    fn recovery_is_explicit_and_available_without_a_live_core(cx: &mut TestAppContext) {
        let (panel, window, mut sent, updates) = open_live(cx, with_exit(Role::Operator, Some(7)));
        click(window, "network-settings");
        click(window, "exit-recover");
        window.simulate_prompt_answer(&t!("menu-cancel"));
        window.run_until_parked();
        assert!(acted(&mut sent).is_none());
        click(window, "network-settings");
        updates.try_send(Update::Link(Link::Failed("timeout".into()))).unwrap();
        window.run_until_parked();
        assert!(window.read(|cx| panel.read(cx).desk.read(cx).last_exit.is_some()));
        assert!(acted(&mut sent).is_none());
        click(window, "exit-recover");
        assert!(window.has_pending_prompt());
        window.simulate_prompt_answer(&t!("exit-recover"));
        window.run_until_parked();
        assert_eq!(acted(&mut sent), Some(Action::Elevated(Elevated::Recover)));
    }

    /// controller 说离线的网关列出来但不能新选：选了本机马上断网。已经选中的照常显示。
    #[gpui_kit::test]
    fn an_offline_gateway_is_listed_but_cannot_be_chosen(cx: &mut TestAppContext) {
        let mut link = with_exit(Role::Operator, None);
        if let Link::Connected(node) = &mut link {
            node.exit.as_mut().unwrap().candidates[0].offline = true;
        }
        let (_, window, mut sent) = open(cx, link);
        click(window, "exit-picker");
        click(window, "exit-node-7");
        assert!(acted(&mut sent).is_none());
    }

    #[gpui_kit::test]
    fn a_reader_cannot_choose_or_disable_an_exit(cx: &mut TestAppContext) {
        let (_, window, mut sent) = open(cx, with_exit(Role::Reader, Some(7)));
        click(window, "exit-picker");
        click(window, "exit-off");
        assert!(!window.has_pending_prompt());
        assert!(acted(&mut sent).is_none());
        window.update(|window, _| assert!(window.try_find("exit-node-7").is_none()));
    }

    #[gpui_kit::test]
    fn a_chosen_language_redraws_the_window_is_remembered_and_reaches_the_core(cx: &mut TestAppContext) {
        texts::choose(Choice::Language("zh-CN"));
        let dir = std::env::temp_dir().join(format!("i3t-desktop-language-{}", std::process::id()));
        let path = dir.join("desktop.json");
        let (panel, window, mut sent, _) = open_with_settings(cx, connected(CoreState::Unjoined, Role::Operator), Some(path.clone()));
        window.update(|window, _| assert!(window.try_find("language").is_some(), "窗口里有语言菜单"));
        let token = window.read(|cx| panel.read(cx).token.clone());
        let placeholder = |window: &mut VisualTestContext| window.read(|cx| token.read(cx).presentation().placeholder().to_string());
        assert_eq!(placeholder(window), "注册令牌");

        let desk = window.read(|cx| panel.read(cx).desk.clone());
        window.update(|_, cx| desk.update(cx, |desk, cx| desk.choose_language(Choice::Language("ja"), cx)));
        window.run_until_parked();
        assert_eq!(placeholder(window), "登録トークン", "输入框的提示跟着换");
        assert!(matches!(sent.try_recv(), Ok(Request::Language("ja"))), "和 Core 重新握手");
        assert_eq!(crate::settings::language(&path).as_deref(), Some("ja"));

        // 选的还是现在说的那种：不用重新握手。
        window.update(|_, cx| desk.update(cx, |desk, cx| desk.choose_language(Choice::Language("ja"), cx)));
        window.run_until_parked();
        assert!(sent.try_recv().is_err());
        window.update(|_, cx| desk.update(cx, |desk, cx| desk.choose_language(Choice::System, cx)));
        window.run_until_parked();
        assert_eq!(crate::settings::language(&path), None, "跟随系统时不记语言");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui_kit::test]
    fn the_language_menu_in_the_window_switches_the_language(cx: &mut TestAppContext) {
        texts::choose(Choice::Language("zh-CN"));
        let (panel, window, mut sent) = open(cx, Link::Absent(Service::NotInstalled));
        click(window, "language");
        // 菜单是"跟随系统"、分隔线、按标记排的每种语言（en、ja、zh-CN）。第一下选中第一项，再往下两项是日文。
        window.simulate_keystrokes("down down down enter");
        window.run_until_parked();
        assert_eq!(window.read(|cx| panel.read(cx).desk.read(cx).language), Choice::Language("ja"));
        assert_eq!(texts::code(), "ja");
        assert!(matches!(sent.try_recv(), Ok(Request::Language("ja"))));
    }

    fn window_has_leave(cx: &mut TestAppContext, link: Link, expected: bool) {
        let (_, window, _) = open(cx, link);
        window.update(|window, _| assert_eq!(window.try_find("leave").is_some(), expected));
    }
}
