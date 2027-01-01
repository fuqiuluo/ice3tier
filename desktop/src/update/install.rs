//! 原程序负责试启动和提交，新程序只报告窗口就绪。未收到确认之前磁盘上的入口始终可用。
//! 启动不依赖网络。每次使用缓存前都重新验证签名、版本、平台和 ZIP 摘要。

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use i3t_model::update::{Platform, Sha256, SignedManifest, Version};
use i3t_update::release::Source;
use i3t_update::{FileDigest, TrustedKeys};
use same_file::Handle;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use zip::ZipArchive;

use super::{Release, candidate};

const STORE: &str = ".ice3tier-updates";
const TRIAL_PREFIX: &str = "trial-";
const TRIAL_SUFFIX_LEN: usize = 6;
const TRIAL_ARG: &str = "--desktop-update-trial";
const TIMEOUT: Duration = Duration::from_secs(45);
static TRIAL: OnceLock<PathBuf> = OnceLock::new();

#[cfg(target_os = "macos")]
const FILES: &[&str] = &[
    "ice3tier.app/Contents/MacOS/ice3tier",
    "ice3tier.app/Contents/MacOS/i3t",
    "ice3tier.app/Contents/Info.plist",
    "ice3tier.app/Contents/_CodeSignature/CodeResources",
    "ice3tier.app/Contents/Resources/ice3tier.icns",
    "ice3tier.app/Contents/Resources/LICENSE-APACHE",
    "ice3tier.app/Contents/Resources/LICENSE-MIT",
    "ice3tier.app/Contents/Resources/LICENSE-noto-emoji",
];

#[cfg(windows)]
const FILES: &[&str] =
    &["ice3tier.exe", "i3t.exe", "wintun.dll", "LICENSE-APACHE", "LICENSE-MIT", "LICENSE-noto-emoji", "wintun-LICENSE.txt"];

pub(super) fn in_trial() -> bool {
    TRIAL.get().is_some()
}

pub(super) fn ready_marker() -> Option<PathBuf> {
    static SENT: AtomicBool = AtomicBool::new(false);
    let stage = TRIAL.get()?;
    (!SENT.swap(true, Ordering::Relaxed)).then(|| stage.join("ready"))
}

fn directory(executable: &Path) -> Option<&Path> {
    if !executable.ends_with(FILES[0]) {
        return None;
    }
    executable.ancestors().nth(Path::new(FILES[0]).components().count())
}

pub(super) fn bootstrap() -> Result<bool> {
    let executable = std::env::current_exe()?;
    let Some(dir) = directory(&executable) else { return Ok(false) };
    // 不从参数接受安装路径。子进程的临时目录总在原安装目录下两层。
    if dir.parent().is_some_and(|parent| parent.ends_with(STORE)) {
        if std::env::args_os().nth(1).is_some_and(|arg| arg == TRIAL_ARG)
            && dir.file_name().is_some_and(|name| name.to_string_lossy().starts_with(TRIAL_PREFIX))
        {
            let _ = TRIAL.set(dir.to_owned());
        }
        return Ok(false);
    }
    let Some(target) = Target::at(executable) else { return Ok(false) };
    if !target.store.join("state.json").try_exists()? {
        return Ok(false);
    }
    target.boot(&TrustedKeys::compiled_in(), &env!("CARGO_PKG_VERSION").parse()?)
}

/// macOS 交换 App 后，不能再从原来的临时路径找 i3t。Windows 子进程始终用自己的那份种子。
pub(crate) fn stable_executable() -> Option<PathBuf> {
    Some(TRIAL.get()?.parent()?.parent()?.join(FILES[0]))
}

#[derive(Clone)]
pub(super) struct Target {
    store: PathBuf,
    executable: PathBuf,
    running: Arc<Handle>,
}

/// Windows 的入口和它的配套文件保持不动。active 指向已经试启动成功的整包。
#[derive(Default, Serialize, Deserialize)]
struct State {
    pending: Option<SignedManifest>,
    active: Option<SignedManifest>,
    failed: Option<Version>,
}

impl State {
    fn load(store: &Path) -> Result<Self> {
        match fs::read(store.join("state.json")) {
            Ok(json) => Ok(serde_json::from_slice(&json).unwrap_or_else(|error| {
                // 无法解析的缓存不能启动，也不应阻止之后用新的签名清单恢复。
                eprintln!("ice3tier desktop update cache: {error}");
                Self::default()
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, store: &Path) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(store)?;
        serde_json::to_writer(&mut file, self)?;
        file.as_file().sync_all()?;
        file.into_temp_path().persist(store.join("state.json"))?;
        Ok(())
    }

    fn take_pending(&mut self, store: &Path, keys: &TrustedKeys, floor: &Version) -> Result<Option<Release>> {
        let Some(signed) = self.pending.as_ref() else { return Ok(None) };
        let next = candidate(signed.clone(), keys, floor, &Platform::current());
        // 尝试前就消费 pending。即使进程或机器中途退出，下次也能回到上一个版本。
        let failed = match &next {
            Ok(Some(release)) => Some(release.version.clone()),
            _ => self.failed.clone(),
        };
        let attempted = State { pending: None, active: self.active.clone(), failed };
        attempted.save(store)?;
        *self = attempted;
        next
    }

    #[cfg(any(windows, test))]
    fn confirm_windows(&mut self, store: &Path, release: &Release) -> Result<()> {
        // 回退到已确认的包时保留失败记录，避免下一轮检查又下载刚失败的版本。
        if self.active.as_ref() != Some(&release.signed) {
            let next = State { active: Some(release.signed.clone()), ..Self::default() };
            next.save(store)?;
            *self = next;
        }
        Ok(())
    }
}

impl Target {
    pub(super) fn current() -> Option<Self> {
        let path = stable_executable().or_else(|| std::env::current_exe().ok())?;
        if directory(&path)?.parent()?.ends_with(STORE) {
            return None;
        }
        Self::at(path)
    }

    fn at(executable: PathBuf) -> Option<Self> {
        let dir = directory(&executable)?;
        #[cfg(windows)]
        {
            if !dir.join("i3t.exe").is_file() || !dir.join("wintun.dll").is_file() {
                return None;
            }
            if let Some(service) = crate::service::installed()
                && service.try_exists().ok()?
                && same_file::is_same_file(&service, dir.join("i3t.exe")).ok()?
            {
                return None;
            }
        }
        let running = Arc::new(Handle::from_path(&executable).ok()?);
        Some(Self { store: dir.join(STORE), executable, running })
    }

    pub(super) fn restart_path(&self) -> PathBuf {
        #[cfg(target_os = "macos")]
        return self.store.with_file_name("ice3tier.app");
        #[cfg(windows)]
        return self.executable.clone();
    }

    fn lock(&self) -> Result<File> {
        let file = File::options().create(true).truncate(false).write(true).open(self.store.join("lock"))?;
        file.try_lock()?;
        self.unchanged()?;
        Ok(file)
    }

    fn unchanged(&self) -> Result<()> {
        ensure!(Handle::from_path(&self.executable)? == *self.running, "desktop app changed during update");
        Ok(())
    }

    fn archive(&self, release: &Release) -> PathBuf {
        self.store.join(format!("{}.zip", release.package.sha256))
    }

    pub(super) fn queue(&self, source: &Source, release: &Release, manual: bool) -> Result<Option<Version>> {
        self.queue_with_keys(source, release, manual, &TrustedKeys::compiled_in())
    }

    fn queue_with_keys(&self, source: &Source, release: &Release, manual: bool, keys: &TrustedKeys) -> Result<Option<Version>> {
        fs::create_dir_all(&self.store)?;
        if !manual && State::load(&self.store)?.failed.as_ref() == Some(&release.version) {
            return Ok(None);
        }
        // 下载慢时不占用启动锁。旧包直到新包完整落盘且状态原子替换后才可删除。
        let cache = tempfile::tempdir_in(&self.store)?;
        let path = source.fetch(&release.version, &release.package, cache.path())?;
        // 即使发布清单的哈希正确，缺少主程序等文件的包也不能挤掉已有的待安装版本。
        open_zip(&path, FILES)?;
        let _lock = self.lock()?;
        let mut state = State::load(&self.store)?;
        if !manual && state.failed.as_ref() == Some(&release.version) {
            return Ok(None);
        }
        for signed in [&state.pending, &state.active].into_iter().flatten() {
            if let Ok(manifest) = keys.verify(signed)
                && !manifest.is_prerelease()
                && manifest.version >= release.version
            {
                return Ok(Some(manifest.version));
            }
        }
        fs::rename(path, self.archive(release))?;
        state.pending = Some(release.signed.clone());
        state.save(&self.store)?;
        self.prune(&state, keys);
        Ok(Some(release.version.clone()))
    }

    fn prune(&self, state: &State, keys: &TrustedKeys) {
        let keep = [&state.pending, &state.active]
            .into_iter()
            .flatten()
            .filter_map(|signed| {
                let release = candidate(signed.clone(), keys, &Version::new(0, 0, 0), &Platform::current()).ok()??;
                Some(self.archive(&release))
            })
            .collect::<Vec<_>>();
        let Ok(entries) = fs::read_dir(&self.store) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "zip")
                && path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.parse::<Sha256>().is_ok())
                && !keep.contains(&path)
            {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn prepare(&self, release: &Release) -> Result<TempDir> {
        let archive = self.archive(release);
        ensure!(FileDigest::of_file(&archive)?.matches(&release.package), "cached desktop package changed");
        let mut builder = tempfile::Builder::new();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let staging = builder.prefix(TRIAL_PREFIX).rand_bytes(TRIAL_SUFFIX_LEN).tempdir_in(&self.store)?;
        extract(&archive, staging.path(), FILES)?;
        #[cfg(target_os = "macos")]
        verify_app(&staging.path().join("ice3tier.app"), &release.version)?;
        Ok(staging)
    }

    fn boot(&self, keys: &TrustedKeys, running: &Version) -> Result<bool> {
        let lock = match self.lock() {
            Ok(lock) => lock,
            // 两次启动撞在一起时，第二份程序不能先占住 GUI 的单实例名。
            Err(error) if matches!(error.downcast_ref::<fs::TryLockError>(), Some(fs::TryLockError::WouldBlock)) => return Ok(true),
            Err(error) => return Err(error),
        };
        // 在安装锁内、解压新包前回收旧目录。此时没有别的启动器在创建或试启新版本。
        #[cfg(windows)]
        prune_trials(&self.store);
        let mut state = State::load(&self.store)?;
        let active = state.active.clone().and_then(|signed| {
            candidate(signed, keys, running, &Platform::current()).unwrap_or_else(|error| {
                eprintln!("ice3tier active desktop update: {error:#}");
                None
            })
        });
        if active.is_none() && state.active.is_some() {
            state.active = None;
            state.save(&self.store)?;
        }
        let floor = active.as_ref().map_or(running, |release| &release.version);
        let pending = state.take_pending(&self.store, keys, floor).unwrap_or_else(|error| {
            eprintln!("ice3tier pending desktop update: {error:#}");
            None
        });
        for release in pending.iter().chain(active.iter()) {
            match self.launch(release, &mut state) {
                Ok((mut child, staging)) => {
                    self.prune(&state, keys);
                    drop(lock);
                    let _ = fs::remove_file(staging.path().join("ready"));
                    // Windows 的 GUI 还在用临时目录里的 exe、i3t 和 DLL，等它退出再清理。
                    if cfg!(windows) {
                        let _ = child.wait();
                    }
                    return Ok(true);
                }
                Err(error) => eprintln!("ice3tier desktop {}: {error:#}", release.version),
            }
        }
        if let Some(active) = active {
            state.active = None;
            state.failed = state.failed.max(Some(active.version));
            state.save(&self.store)?;
        }
        self.prune(&state, keys);
        Ok(false)
    }

    fn launch(&self, release: &Release, state: &mut State) -> Result<(Child, TempDir)> {
        let stage = self.prepare(release)?;
        let mut command = Command::new(stage.path().join(FILES[0]));
        command.arg(TRIAL_ARG);
        let child = trial(command, stage.path(), &release.version, TIMEOUT, || {
            self.unchanged()?;
            #[cfg(target_os = "macos")]
            {
                exchange(&self.restart_path(), &stage.path().join("ice3tier.app"))?;
                state.failed = None;
                let _ = state.save(&self.store);
            }
            #[cfg(windows)]
            state.confirm_windows(&self.store, release)?;
            Ok(())
        })?;
        Ok((child, stage))
    }
}

/// 父进程可能在 GUI 之前退出。用 Windows 的文件共享限制检查整套文件，
/// 不依赖父进程 PID、目录年龄或上次是否来得及写就绪标记。
#[cfg(windows)]
fn prune_trials(store: &Path) {
    let Ok(entries) = fs::read_dir(store) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(TRIAL_PREFIX)) else { continue };
        if suffix.len() == TRIAL_SUFFIX_LEN && suffix.bytes().all(|c| c.is_ascii_alphanumeric()) {
            // 目录或其中某个文件仍被占用、权限不足等都留到下次启动再试。
            let _ = remove_idle_trial(&entry.path());
        }
    }
}

#[cfg(windows)]
fn remove_idle_trial(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE};

    let metadata = dir.symlink_metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let metadata = entry.metadata()?;
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !name.to_str().is_some_and(|name| FILES.contains(&name) || name == "ready")
        {
            return Ok(());
        }
        // 不截断文件。运行中的 EXE、已加载的 DLL 或其他读写句柄会阻止独占打开。
        // 全部打开后才开始删，持有句柄直到删完，防止中途又从这里启动程序。
        let path = entry.path();
        let guard = File::options().write(true).share_mode(FILE_SHARE_DELETE).open(&path)?;
        files.push((path, guard));
    }
    for (path, _) in &files {
        fs::remove_file(path)?;
    }
    drop(files);
    fs::remove_dir(dir)
}

/// 父进程只终止自己启动的候选进程。启动失败、无响应或提交失败都回到原 GUI。
fn trial(mut command: Command, dir: &Path, version: &Version, timeout: Duration, commit: impl FnOnce() -> Result<()>) -> Result<Child> {
    let mut child = command.spawn()?;
    let ready = dir.join("ready");
    let start = Instant::now();
    let result = (|| {
        loop {
            ensure!(child.try_wait()?.is_none(), "desktop exited before confirmation");
            ensure!(start.elapsed() < timeout, "desktop startup timed out");
            if fs::read_to_string(&ready).is_ok_and(|value| value == version.to_string()) {
                return commit();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })();
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

fn open_zip(archive: &Path, files: &[&str]) -> Result<ZipArchive<File>> {
    let mut zip = ZipArchive::new(File::open(archive)?)?;
    let mut remaining = 256 * 1024 * 1024;
    for &name in files {
        let entry = zip.by_name(name).with_context(|| format!("missing {name}"))?;
        let size = entry.size();
        ensure!(entry.is_file() && size > 0 && size <= remaining, "invalid file {name}");
        remaining -= size;
    }
    Ok(zip)
}

fn extract(archive: &Path, staging: &Path, files: &[&str]) -> Result<()> {
    let mut zip = open_zip(archive, files)?;
    for &name in files {
        let mut entry = zip.by_name(name)?;
        let size = entry.size();
        let path = staging.join(name);
        fs::create_dir_all(path.parent().context("missing parent")?)?;
        let mut out = File::create_new(path)?;
        ensure!(io::copy(&mut entry.by_ref().take(size + 1), &mut out)? == size, "invalid size for {name}");
        #[cfg(target_os = "macos")]
        if name.starts_with("ice3tier.app/Contents/MacOS/") {
            use std::os::unix::fs::PermissionsExt;
            out.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        out.sync_all()?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_app(app: &Path, version: &Version) -> Result<()> {
    use std::process::Command;

    let plist = plist::Value::from_file(app.join("Contents/Info.plist"))?;
    let info = plist.as_dictionary().context("invalid Info.plist")?;
    for (key, expected) in [
        ("CFBundleIdentifier", "com.github.fuqiuluo.ice3tier.desktop"),
        ("CFBundleShortVersionString", &version.to_string()),
        ("CFBundleExecutable", "ice3tier"),
    ] {
        ensure!(info.get(key).and_then(plist::Value::as_string) == Some(expected), "unexpected {key}");
    }
    let result = Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(app).output()?;
    ensure!(result.status.success(), "codesign: {}", String::from_utf8_lossy(&result.stderr));
    Ok(())
}

#[cfg(target_os = "macos")]
fn exchange(current: &Path, next: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let current = CString::new(current.as_os_str().as_bytes())?;
    let next = CString::new(next.as_os_str().as_bytes())?;
    // SAFETY: 两个路径都有 NUL 结尾，在系统调用期间有效。失败时两个目录仍在原处。
    if unsafe { libc::renamex_np(current.as_ptr(), next.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
