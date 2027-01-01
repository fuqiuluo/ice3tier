//! ice3tier 的桌面程序：菜单栏图标加一个小窗口（`docs/design/core-service.md` 第 7.2、7.3 节，阶段 C）。
//!
//! 它只是系统服务里那个节点程序（Core）的客户端，和命令行 `i3t` 一样经本机 RPC 说话，自己碰不到状态目录。
//! 服务没装、停着、这个账户没有权限时，拉起随附的 `i3t` 提权执行一条命令（[`service`]），桌面程序自己从不提权。
//!
//! `--state-dir <目录>` 换一个节点问（终端里 `i3t --state-dir <目录> run` 起来的那个），开发时用。

// Windows 上不要黑色的控制台窗口。
#![cfg_attr(windows, windows_subsystem = "windows")]

// `#[gpui_kit::test]` 展开出来的代码按 `gpui` 这个名字找它。
#[cfg(test)]
extern crate gpui_kit as gpui;

mod core;
mod desk;
#[cfg(any(target_os = "macos", windows))]
mod icon;
#[cfg(windows)]
mod instance;
mod login;
mod service;
mod settings;
mod texts;
#[cfg(any(target_os = "macos", windows))]
mod tray;
#[cfg(any(target_os = "macos", windows))]
mod update;
mod window;

use std::path::PathBuf;

use gpui_kit::{App, Entity, Global, KeyBinding, QuitMode, actions};
use i3t_local::Endpoint;

use crate::core::Target;
use crate::desk::Desk;
use crate::texts::Choice;

actions!(ice3tier, [Quit]);

/// 有菜单栏图标的系统上，关掉窗口程序还在；没有的（Linux）关掉窗口就退出。
const HAS_TRAY: bool = cfg!(any(target_os = "macos", windows));

/// 程序里唯一的那个 [`Desk`]，程序在运行时又被打开（[`reopen`]）时用。
struct Shared(Entity<Desk>);

impl Global for Shared {}

fn main() {
    let endpoint = Endpoint::of(&state_dir());
    #[cfg(any(target_os = "macos", windows))]
    if update::bootstrap(&endpoint) {
        return;
    }
    // Windows 上已经有一个在运行：叫它打开窗口，这个退出。
    #[cfg(windows)]
    let Some(reopens) = instance::claim(&instance::name(&endpoint)) else { return };
    let quit_mode = if HAS_TRAY { QuitMode::Explicit } else { QuitMode::LastWindowClosed };
    // 组件库的图标（转圈、关掉提示的叉、菜单里的勾、语言菜单的地球）要自己交给 GPUI，不交就是空的。
    let application = gpui_kit::application().with_assets(gpui_kit::assets::Assets).with_quit_mode(quit_mode);
    // macOS 上用户又从 Finder、启动台打开它：系统不起第二个进程，告诉这一个。
    application.on_reopen(reopen);
    application.run(move |cx| {
        start(&endpoint, cx);
        #[cfg(windows)]
        cx.spawn(async move |cx| {
            while reopens.next().await {
                cx.update(reopen);
                reopens.answer();
            }
        })
        .detach();
    });
}

/// 程序已经在运行，用户又打开它：打开窗口，开着的话拿到前面来。
fn reopen(cx: &mut App) {
    if let Some(desk) = cx.try_global::<Shared>().map(|shared| shared.0.clone()) {
        window::open(desk, cx);
    }
}

fn start(endpoint: &Endpoint, cx: &mut App) {
    gpui_kit::init(cx);
    // 菜单栏程序：不在 Dock 里占位置。
    #[cfg(target_os = "macos")]
    cx.set_activation_policy(gpui_kit::ActivationPolicy::Accessory);
    let (quit, close) = if cfg!(target_os = "macos") { ("cmd-q", "cmd-w") } else { ("ctrl-q", "ctrl-w") };
    cx.bind_keys([KeyBinding::new(quit, Quit, None), KeyBinding::new(close, window::CloseWindow, None)]);
    cx.on_action(|_: &Quit, cx| cx.quit());

    // 先定下语言：和 Core 握手时就要告诉它。
    let settings = settings::path();
    let language = Choice::of(settings.as_deref().and_then(settings::language).as_deref());
    texts::choose(language);
    let (updates, received) = smol::channel::unbounded();
    let requests = core::spawn(Target::new(endpoint.clone()), updates);
    let desk = Desk::new(requests, received, endpoint.is_system(), language, settings, cx);
    cx.set_global(Shared(desk.clone()));
    #[cfg(any(target_os = "macos", windows))]
    {
        update::start(&desk, cx);
        tray::install(&desk, cx);
    }
    window::open(desk, cx);
}

/// 问哪一个节点：命令行上的 `--state-dir`，没给就是系统服务的。
fn state_dir() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--state-dir"
            && let Some(dir) = args.next()
        {
            return PathBuf::from(dir);
        }
    }
    i3t_local::system_state_dir().unwrap_or_else(|| PathBuf::from("/var/lib/i3t"))
}
