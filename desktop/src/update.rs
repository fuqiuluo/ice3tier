//! 桌面程序直接取正式版，和 Core 的安装、RPC 版本及更新策略无关。
//! 运行中只下载。下一次启动时，由原程序等到新版能打开窗口再提交切换。

mod install;
#[cfg(target_os = "macos")]
pub(crate) use install::stable_executable;
#[cfg(test)]
mod tests;

use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{App, Context, Entity};
use i3t_model::update::{Artifact, Platform, SignedManifest, Version};
use i3t_update::TrustedKeys;
use i3t_update::release::{DEFAULT_SOURCE, FetchError, Source};

use crate::desk::Desk;
use crate::texts::t;
use install::Target;

const INTERVAL: Duration = Duration::from_hours(6);
const MAX_PACKAGE: u64 = 128 * 1024 * 1024;

pub enum Status {
    Checking,
    Downloading(Version),
    Current,
    Failed(Failure),
    Ready(Version),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Fetch,
    Invalid,
    Install,
    Startup,
}

impl Failure {
    fn report(self, error: &anyhow::Error) -> Self {
        eprintln!("ice3tier desktop update: {error:#}");
        match error.downcast_ref::<FetchError>() {
            Some(FetchError::BadSignatureFile | FetchError::Mismatch { .. } | FetchError::BadFileName(_)) => Self::Invalid,
            Some(FetchError::Io { .. }) => Self::Install,
            Some(_) => Self::Fetch,
            None => self,
        }
    }
}

impl Status {
    pub fn label(&self) -> String {
        match self {
            Self::Checking => t!("update-checking"),
            Self::Downloading(version) => t!("update-downloading", version = version.to_string()),
            Self::Current => t!("update-check"),
            Self::Failed(Failure::Fetch) => t!("update-fetch-failed"),
            Self::Failed(Failure::Invalid) => t!("update-invalid"),
            Self::Failed(Failure::Install) => t!("update-install-failed"),
            Self::Failed(Failure::Startup) => t!("update-startup-failed"),
            Self::Ready(version) => t!("update-ready", version = version.to_string()),
        }
    }

    pub fn menu_label(&self) -> String {
        match self {
            Self::Ready(version) => t!("update-restart-version", version = version.to_string()),
            Self::Failed(_) => t!("update-retry"),
            _ => self.label(),
        }
    }

    pub fn enabled(&self, desk: &Desk) -> bool {
        match self {
            Self::Current | Self::Failed(_) => true,
            Self::Ready(_) => desk.busy.is_none() && desk.login.is_none(),
            _ => false,
        }
    }
}

fn enabled(system: bool) -> bool {
    cfg!(feature = "desktop-auto-update")
        && env!("CARGO_PKG_VERSION_PRE").is_empty()
        && system
        && !std::env::args_os().any(|arg| arg == "--state-dir")
}

/// 在 GPUI 和 Windows 单实例控制之前运行。返回 true 表示新版已接手。
pub fn bootstrap(endpoint: &i3t_local::Endpoint) -> bool {
    if !enabled(endpoint.is_system()) {
        return false;
    }
    #[cfg(windows)]
    if crate::instance::running(&crate::instance::name(endpoint)) {
        // main 里的 claim 会负责唤醒现有窗口。
        return false;
    }
    install::bootstrap().unwrap_or_else(|error| {
        eprintln!("ice3tier desktop startup: {error:#}");
        false
    })
}

pub fn start(desk: &Entity<Desk>, cx: &mut App) {
    if !enabled(desk.read(cx).system) || install::in_trial() {
        return;
    }
    start_checks(desk, cx);
}

/// 只有成功创建窗口并处理了首帧的 GUI 才能确认。等旧程序提交后再读安装目录和检查下一版。
pub fn window_ready(cx: &mut App) {
    let Some(ready) = install::ready_marker() else { return };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(1)).await;
        if std::fs::write(&ready, env!("CARGO_PKG_VERSION")).is_err() {
            return;
        }
        for _ in 0..300 {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            if !ready.exists() {
                cx.update(|cx| {
                    if let Some(desk) = cx.try_global::<crate::Shared>().map(|shared| shared.0.clone()) {
                        start_checks(&desk, cx);
                    }
                });
                break;
            }
        }
    })
    .detach();
}

fn start_checks(desk: &Entity<Desk>, cx: &mut App) {
    let Some(target) = Target::current() else { return };
    desk.update(cx, |desk, cx| {
        desk.updater = Some(Updater { target, status: Status::Current, checking: false });
        refresh(desk, cx, false);
    });
    let desk = desk.downgrade();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(INTERVAL).await;
            if desk.update(cx, |desk, cx| refresh(desk, cx, false)).is_err() {
                break;
            }
        }
    })
    .detach();
}

pub struct Updater {
    target: Target,
    pub status: Status,
    checking: bool,
}

impl Updater {
    // 已经准备好的版本仍可重启。下一次检查只能用更新的完整包替代它。
    fn begin(&mut self) -> Option<Version> {
        if self.checking {
            return None;
        }
        self.checking = true;
        if let Status::Ready(version) = &self.status {
            return Some(version.clone());
        }
        self.status = Status::Checking;
        Some(env!("CARGO_PKG_VERSION").parse().expect("cargo version"))
    }

    fn progress(&mut self, status: Status) {
        if let Status::Ready(current) = &self.status
            && !matches!(&status, Status::Ready(new) if new > current)
        {
            return;
        }
        self.status = status;
    }
}

pub fn restart(desk: &mut Desk, cx: &mut Context<Desk>) {
    let Some(updater) = &desk.updater else { return };
    if matches!(updater.status, Status::Ready(_)) && updater.status.enabled(desk) {
        cx.set_restart_path(updater.target.restart_path());
        cx.restart();
    }
}

pub fn check(desk: &mut Desk, cx: &mut Context<Desk>) {
    refresh(desk, cx, true);
}

fn refresh(desk: &mut Desk, cx: &mut Context<Desk>, manual: bool) {
    let Some(updater) = &mut desk.updater else { return };
    let Some(floor) = updater.begin() else { return };
    let target = updater.target.clone();
    cx.notify();
    cx.spawn(async move |desk, cx| {
        let source = Source::Http(DEFAULT_SOURCE.to_owned());
        let release = smol::unblock(move || -> Result<_> {
            let keys = TrustedKeys::compiled_in();
            let release = latest(&source, &keys, &floor, &Platform::current())?;
            Ok((source, release))
        })
        .await;
        let status = match release {
            Err(error) => Status::Failed(Failure::Invalid.report(&error)),
            Ok((_, None)) => Status::Current,
            Ok((source, Some(release))) => {
                let version = release.version.clone();
                if desk
                    .update(cx, |desk, cx| {
                        if let Some(updater) = &mut desk.updater {
                            updater.progress(Status::Downloading(version.clone()));
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
                match smol::unblock(move || target.queue(&source, &release, manual)).await {
                    Ok(Some(version)) => Status::Ready(version),
                    Ok(None) => Status::Failed(Failure::Startup),
                    Err(error) => Status::Failed(Failure::Install.report(&error)),
                }
            }
        };
        let _ = desk.update(cx, |desk, cx| {
            if let Some(updater) = &mut desk.updater {
                updater.checking = false;
                updater.progress(status);
                cx.notify();
            }
        });
    })
    .detach();
}

struct Release {
    signed: SignedManifest,
    version: Version,
    package: Artifact,
}

fn latest(source: &Source, keys: &TrustedKeys, floor: &Version, platform: &Platform) -> Result<Option<Release>> {
    candidate(source.latest()?, keys, floor, platform)
}

fn candidate(signed: SignedManifest, keys: &TrustedKeys, floor: &Version, platform: &Platform) -> Result<Option<Release>> {
    let manifest = keys.verify(&signed)?;
    if manifest.is_prerelease() || manifest.version <= *floor {
        return Ok(None);
    }
    let name = format!("i3t-desktop-{platform}.zip");
    let package = manifest.files.get(&name).context("desktop package missing from signed manifest")?;
    ensure!(package.file == name && (1..=MAX_PACKAGE).contains(&package.size), "invalid desktop package entry");
    Ok(Some(Release { signed, version: manifest.version, package: package.clone() }))
}
