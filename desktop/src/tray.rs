//! 菜单栏图标（Windows 上是通知区域的图标）和它的菜单，照 Tailscale 的样子：第一行是连没连上，然后是连接开关、
//! 本机和网络里的设备（点一下复制地址），再是打开窗口、语言和退出。
//!
//! 菜单由系统画（`tray-icon`），和 GPUI 共用主线程的事件循环；点了哪一项经一个通道交回 GPUI。只在菜单的内容变了时
//! 重建它，延迟这种一直在变的数不放进菜单：菜单开着的时候换掉它会闪。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, ClipboardItem, Entity};
use i3t_model::local::CoreState;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::core::{Action, Link, Path};
use crate::desk::{Desk, Tone, headline};
use crate::icon;
use crate::texts::{self, Choice, t};

/// 语言菜单里"跟随系统"那一项。
const FOLLOW_SYSTEM: &str = "language-system";
/// 语言菜单里每种语言那一项的前缀，后面是语言的标记。
const LANGUAGE: &str = "language:";

/// 菜单里有什么。一样的不重建。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    /// 菜单用哪种语言写的。
    language: &'static str,
    /// 语言菜单里勾着的。
    choice: Choice,
    update: Option<(&'static str, String, bool)>,
    headline: String,
    connected: bool,
    /// 连接开关：现在是不是开着、点不点得了。没加入网络时没有。
    toggle: Option<(bool, bool)>,
    /// 本机：名字和地址。
    this_device: Option<(String, String)>,
    /// 网络里的设备：名字和地址（没有地址的点不了）。
    devices: Vec<(String, Option<String>)>,
}

impl Shown {
    fn of(desk: &Desk) -> Self {
        let (headline, tone) = headline(&desk.link);
        let mut shown = Self {
            language: texts::code(),
            choice: desk.language,
            update: desk.updater.as_ref().map(|updater| {
                let id = if matches!(updater.status, crate::update::Status::Ready(_)) { "desktop-restart" } else { "desktop-update" };
                (id, updater.status.menu_label(), updater.status.enabled(desk))
            }),
            headline,
            connected: tone == Tone::Good,
            toggle: None,
            this_device: None,
            devices: Vec::new(),
        };
        if let Link::Connected(node) = &desk.link {
            let operate = node.can_operate() && desk.busy.is_none();
            shown.toggle = match node.state {
                _ if !node.joined() => None,
                CoreState::Down => Some((false, operate)),
                CoreState::Running | CoreState::Backoff { .. } => Some((true, operate)),
                _ => None,
            };
            if node.state == CoreState::Running {
                shown.this_device =
                    node.identity.virtual_ip.map(|address| (node.identity.node.clone().unwrap_or_default(), address.to_string()));
                shown.devices = node
                    .peers
                    .iter()
                    .map(|peer| (peer.name.clone(), peer.address.filter(|_| peer.path != Path::None).map(|address| address.to_string())))
                    .collect();
            }
        }
        shown
    }

    fn menu(&self) -> Menu {
        let menu = Menu::new();
        // 出错只可能是同一个菜单项加了两次，这里不会。
        let _ = menu.append(&MenuItem::with_id("status", format!("ice3tier · {}", self.headline), false, None));
        if let Some((on, enabled)) = self.toggle {
            let (id, label) = if on { ("down", t!("tray-disconnect")) } else { ("up", t!("menu-connect")) };
            let _ = menu.append(&MenuItem::with_id(id, label, enabled, None));
        }
        if self.this_device.is_some() || !self.devices.is_empty() {
            let _ = menu.append(&PredefinedMenuItem::separator());
        }
        if let Some((name, address)) = &self.this_device {
            let label = t!("tray-this-device", name = name.as_str(), address = address.as_str());
            let _ = menu.append(&MenuItem::with_id(copy_id(address), label, true, None));
        }
        if !self.devices.is_empty() {
            let devices = Submenu::new(t!("tray-network-devices"), true);
            for (name, address) in &self.devices {
                let item = match address {
                    Some(address) => MenuItem::with_id(copy_id(address), format!("{name}    {address}"), true, None),
                    None => MenuItem::new(name, false, None),
                };
                let _ = devices.append(&item);
            }
            let _ = menu.append(&devices);
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("open", t!("tray-open"), true, None));
        if let Some((id, label, enabled)) = &self.update {
            let _ = menu.append(&MenuItem::with_id(*id, label, *enabled, None));
        }
        let _ = menu.append(&self.languages());
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("quit", t!("tray-quit"), true, None));
        menu
    }

    /// 语言子菜单："跟随系统"，再是每种语言用自己的文字写的名字。勾着的是选的那一项。
    fn languages(&self) -> Submenu {
        let languages = Submenu::new(t!("language-menu"), true);
        let system = self.choice == Choice::System;
        let _ = languages.append(&CheckMenuItem::with_id(FOLLOW_SYSTEM, t!("language-system"), true, system, None));
        let _ = languages.append(&PredefinedMenuItem::separator());
        for (code, name) in texts::languages() {
            let chosen = self.choice == Choice::Language(code);
            let _ = languages.append(&CheckMenuItem::with_id(format!("{LANGUAGE}{code}"), name, true, chosen, None));
        }
        languages
    }
}

fn copy_id(address: &str) -> String {
    format!("copy:{address}")
}

/// 图标：三块冰叠成的标志，连上了是原色的，没连上是灰的（[`icon::rgba`]）。macOS 上按每点两个像素画。
fn icon(connected: bool) -> Option<Icon> {
    let rgba = icon::rgba(connected)?;
    if cfg!(target_os = "macos") {
        Icon::from_rgba_with_scale(rgba, icon::SIZE, icon::SIZE, icon::SCALE).ok()
    } else {
        Icon::from_rgba(rgba, icon::SIZE, icon::SIZE).ok()
    }
}

/// 放上菜单栏图标，跟着 `desk` 更新。放不上（比如 Windows 上没有通知区域）时只有窗口。
pub fn install(desk: &Entity<Desk>, cx: &mut App) {
    let (clicked, clicks) = smol::channel::unbounded::<MenuId>();
    let handler: Arc<dyn Fn(MenuEvent) + Send + Sync> = Arc::new(move |event: MenuEvent| {
        let _ = clicked.try_send(event.id);
    });
    MenuEvent::set_event_handler(Some(handler));
    let first = Shown::of(desk.read(cx));
    let mut builder = TrayIconBuilder::new().with_tooltip("ice3tier").with_menu(Box::new(first.menu()));
    if let Some(icon) = icon(first.connected) {
        builder = builder.with_icon(icon);
    }
    let tray: TrayIcon = match builder.build() {
        Ok(tray) => tray,
        Err(error) => {
            eprintln!("放不上菜单栏图标：{error}");
            return;
        }
    };
    // 现在的菜单里是什么；`None` 是和系统画着的对不上了，下次一定重建。
    let shown = Rc::new(RefCell::new(Some(first)));
    let watched = shown.clone();
    cx.observe(desk, move |desk, cx| {
        let now = Shown::of(desk.read(cx));
        let mut shown = watched.borrow_mut();
        if shown.as_ref() == Some(&now) {
            return;
        }
        if shown.as_ref().is_none_or(|shown| shown.connected != now.connected) {
            let _ = tray.set_icon(icon(now.connected));
        }
        tray.set_menu(Some(Box::new(now.menu())));
        *shown = Some(now);
    })
    .detach();
    let desk = desk.clone();
    cx.spawn(async move |cx| {
        while let Ok(id) = clicks.recv().await {
            cx.update(|cx| clicked_on(&id, &desk, &shown, cx));
        }
    })
    .detach();
}

fn clicked_on(id: &MenuId, desk: &Entity<Desk>, shown: &RefCell<Option<Shown>>, cx: &mut App) {
    let language = match id.as_ref() {
        "open" => return crate::window::open(desk.clone(), cx),
        "quit" => return cx.quit(),
        "desktop-update" => return desk.update(cx, crate::update::check),
        "desktop-restart" => return desk.update(cx, crate::update::restart),
        "up" => return desk.update(cx, |desk, cx| desk.act(Action::Up, cx)),
        "down" => return desk.update(cx, |desk, cx| desk.act(Action::Down, cx)),
        FOLLOW_SYSTEM => Choice::System,
        other => {
            if let Some(address) = other.strip_prefix("copy:") {
                cx.write_to_clipboard(ClipboardItem::new_string(address.to_owned()));
            }
            match other.strip_prefix(LANGUAGE) {
                Some(code) => Choice::of(Some(code)),
                None => return,
            }
        }
    };
    // 系统在点的时候已经把那一项的勾翻了过来：点的是已经勾着的那一项时，它现在没有勾了。重建，让勾和选的对上。
    *shown.borrow_mut() = None;
    desk.update(cx, |desk, cx| desk.choose_language(language, cx));
}
