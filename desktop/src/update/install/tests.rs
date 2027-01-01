use std::io::Write;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;

#[test]
fn extraction_uses_only_known_files_and_rejects_missing_files_and_links() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("package.zip");
    let mut zip = ZipWriter::new(File::create_new(&archive).unwrap());
    let opts = SimpleFileOptions::default();
    for name in ["../outside", "extra", "nested/program"] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(b"program").unwrap();
    }
    zip.add_symlink("link", "../outside", opts).unwrap();
    zip.finish().unwrap();
    let staging = dir.path().join("staging");
    extract(&archive, &staging, &["nested/program"]).unwrap();
    assert_eq!(fs::read(staging.join("nested/program")).unwrap(), b"program");
    assert!(!dir.path().join("outside").exists() && !staging.join("extra").exists());
    for bad in ["link", "missing"] {
        assert!(extract(&archive, &staging, &[bad]).is_err());
        assert!(!staging.join(bad).exists());
    }
}

use i3t_crypto::NodeKey;
use i3t_model::update::{Artifact, Manifest};

fn package(dir: &Path) -> Target {
    for &name in FILES {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"old").unwrap();
    }
    Target::at(dir.join(FILES[0])).unwrap()
}

fn published(mirror: &Path, key: &NodeKey, patch: u64) -> Release {
    published_files(mirror, key, patch, FILES)
}

fn published_files(mirror: &Path, key: &NodeKey, patch: u64, files: &[&str]) -> Release {
    let version = Version::new(1, 0, patch);
    let platform = Platform::current();
    let file = format!("i3t-desktop-{platform}.zip");
    let path = mirror.join(version.release_dir()).join(&file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    for &name in files {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(version.to_string().as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let digest = FileDigest::of_file(&path).unwrap();
    let package = Artifact { file: file.clone(), size: digest.size, sha256: digest.sha256 };
    let manifest = Manifest {
        version: version.clone(),
        min_controller: version.clone(),
        published: 0,
        security_floor: None,
        artifacts: Default::default(),
        files: [(file, package.clone())].into(),
    };
    let signed = i3t_update::sign_manifest(key, serde_json::to_string(&manifest).unwrap());
    Release { signed, version, package }
}

#[test]
fn pending_advances_only_after_complete_download_and_before_restart() {
    let app = tempfile::tempdir().unwrap();
    let target = package(app.path());
    let mirror = tempfile::tempdir().unwrap();
    let source = Source::Dir(mirror.path().to_owned());
    let key = NodeKey::generate().unwrap();
    let keys = TrustedKeys::from(key.public());
    let first = published(mirror.path(), &key, 1);
    let second = published(mirror.path(), &key, 2);
    let queue = |release: &Release| target.queue_with_keys(&source, release, false, &keys);
    assert_eq!(queue(&first).unwrap(), Some(first.version.clone()));
    let path = mirror.path().join(second.version.release_dir()).join(&second.package.file);
    let expected = fs::read(&path).unwrap();
    fs::write(&path, "corrupt").unwrap();
    assert!(queue(&second).is_err());
    let incomplete = published_files(mirror.path(), &key, 3, &FILES[1..]);
    assert!(queue(&incomplete).unwrap_err().to_string().contains(FILES[0]));
    assert_eq!(State::load(&target.store).unwrap().pending, Some(first.signed.clone()));
    assert!(target.archive(&first).exists());
    fs::write(path, expected).unwrap();
    assert_eq!(queue(&second).unwrap(), Some(second.version.clone()));
    assert_eq!(queue(&first).unwrap(), Some(second.version.clone()));
    assert_eq!(State::load(&target.store).unwrap().pending, Some(second.signed.clone()));
    assert!(target.archive(&second).exists());
    assert!(!target.archive(&first).exists());
    assert_eq!(fs::read(&target.executable).unwrap(), b"old");
}

#[test]
fn interrupted_trial_keeps_the_windows_launcher_active_version_and_seed_intact() {
    let app = tempfile::tempdir().unwrap();
    let target = package(app.path());
    let mirror = tempfile::tempdir().unwrap();
    let source = Source::Dir(mirror.path().to_owned());
    let key = NodeKey::generate().unwrap();
    let keys = TrustedKeys::from(key.public());
    let previous = published(mirror.path(), &key, 1);
    let next = published(mirror.path(), &key, 2);
    fs::create_dir(&target.store).unwrap();
    let previous_zip = mirror.path().join(previous.version.release_dir()).join(&previous.package.file);
    fs::copy(previous_zip, target.archive(&previous)).unwrap();
    State::default().confirm_windows(&target.store, &previous).unwrap();
    target.queue_with_keys(&source, &next, false, &keys).unwrap();
    let mut state = State::load(&target.store).unwrap();
    assert!(state.take_pending(&target.store, &keys, &previous.version).unwrap().is_some());
    // 在启动候选版本前中断，后续进程只能看见之前确认成功的一整包。
    let mut restarted = State::load(&target.store).unwrap();
    restarted.confirm_windows(&target.store, &previous).unwrap();
    assert!(target.archive(&previous).is_file());
    assert_eq!(restarted.active, Some(previous.signed.clone()));
    assert!(restarted.pending.is_none());
    assert_eq!(restarted.failed, Some(next.version.clone()));
    for &file in FILES {
        assert_eq!(fs::read(app.path().join(file)).unwrap(), b"old");
    }
    assert!(target.queue_with_keys(&source, &next, false, &keys).unwrap().is_none());
    assert_eq!(target.queue_with_keys(&source, &next, true, &keys).unwrap(), Some(next.version.clone()));
    let mut state = State::load(&target.store).unwrap();
    let retry = state.take_pending(&target.store, &keys, &previous.version).unwrap().unwrap();
    state.confirm_windows(&target.store, &retry).unwrap();
    let confirmed = State::load(&target.store).unwrap();
    assert_eq!(confirmed.active, Some(next.signed));
    assert!(confirmed.pending.is_none() && confirmed.failed.is_none());
    target.prune(&confirmed, &keys);
    assert!(!target.archive(&previous).exists());
    assert_eq!(fs::read(&target.executable).unwrap(), b"old");
}

#[test]
fn boot_rechecks_signature_digest_and_version_before_launch() {
    let app = tempfile::tempdir().unwrap();
    let target = package(app.path());
    let mirror = tempfile::tempdir().unwrap();
    let source = Source::Dir(mirror.path().to_owned());
    let key = NodeKey::generate().unwrap();
    let keys = TrustedKeys::from(key.public());
    let next = published(mirror.path(), &key, 2);
    let running = Version::new(1, 0, 1);
    target.queue_with_keys(&source, &next, false, &keys).unwrap();
    fs::write(target.archive(&next), "corrupt").unwrap();
    assert!(target.prepare(&next).unwrap_err().to_string().contains("changed"));
    assert!(!target.boot(&keys, &running).unwrap());
    assert_eq!(State::load(&target.store).unwrap().failed, Some(next.version.clone()));
    target.queue_with_keys(&source, &next, true, &keys).unwrap();
    let untrusted = TrustedKeys::from(NodeKey::generate().unwrap().public());
    assert!(!target.boot(&untrusted, &running).unwrap());
    assert!(State::load(&target.store).unwrap().pending.is_none());
    target.queue_with_keys(&source, &next, true, &keys).unwrap();
    assert!(!target.boot(&keys, &next.version).unwrap());
    assert!(State::load(&target.store).unwrap().pending.is_none());
    assert_eq!(fs::read(&target.executable).unwrap(), b"old");
}

// 用当前的测试程序做真实子进程，避免启动 GUI、托盘或系统服务。
#[gpui_kit::test]
fn trial_child(cx: &mut gpui_kit::TestAppContext) {
    let Some(dir) = std::env::var_os("I3T_TEST_TRIAL_DIR") else { return };
    let dir = Path::new(&dir);
    match std::env::var("I3T_TEST_TRIAL_RESULT").unwrap().as_str() {
        "exit" => return,
        "hang" => {}
        "window" => {
            TRIAL.set(dir.to_owned()).unwrap();
            let (requests, _sent) = tokio::sync::mpsc::unbounded_channel();
            let (_updates, received) = smol::channel::unbounded();
            cx.update(|cx| {
                gpui_kit::init(cx);
                let desk = crate::desk::Desk::new(requests, received, true, crate::texts::Choice::System, None, cx);
                crate::window::open(desk, cx);
            });
            cx.run_until_parked();
            assert!(!dir.join("ready").exists());
            let handle = cx.windows()[0];
            cx.update(|cx| handle.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap());
            cx.run_until_parked();
            assert!(!dir.join("ready").exists());
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert_eq!(fs::read_to_string(dir.join("ready")).unwrap(), env!("CARGO_PKG_VERSION"));
        }
        version => fs::write(dir.join("ready"), version).unwrap(),
    }
    std::thread::sleep(Duration::from_secs(10));
}

#[test]
fn only_confirmed_child_can_commit_and_failed_commit_returns_to_old_gui() {
    let version: Version = env!("CARGO_PKG_VERSION").parse().unwrap();
    for outcome in ["exit", "hang", "wrong-version", "window", "commit-error"] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "update::install::tests::trial_child"])
            .env("I3T_TEST_TRIAL_DIR", dir.path())
            .env("I3T_TEST_TRIAL_RESULT", if outcome == "commit-error" { env!("CARGO_PKG_VERSION") } else { outcome })
            .stdout(std::process::Stdio::null());
        let timeout = if matches!(outcome, "hang" | "wrong-version") { Duration::from_millis(300) } else { Duration::from_secs(5) };
        let mut called = false;
        let result = trial(cmd, dir.path(), &version, timeout, || {
            called = true;
            ensure!(outcome != "commit-error", "commit failed");
            Ok(())
        });
        assert_eq!(called, matches!(outcome, "window" | "commit-error"));
        assert_eq!(result.is_ok(), outcome == "window");
        if let Ok(mut child) = result {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_swaps_complete_bundles_and_rejects_a_stale_install() {
    let dir = tempfile::tempdir().unwrap();
    let target = package(dir.path());
    let executable = &target.executable;
    let stage = tempfile::tempdir_in(dir.path()).unwrap();
    let next = package(stage.path());
    fs::write(&next.executable, b"new").unwrap();
    fs::rename(executable, executable.with_extension("original")).unwrap();
    fs::write(executable, b"manual").unwrap();
    assert!(target.unchanged().is_err());
    assert_eq!(fs::read(executable).unwrap(), b"manual");
    exchange(&target.restart_path(), &next.restart_path()).unwrap();
    assert_eq!(fs::read(executable).unwrap(), b"new");
    assert_eq!(fs::read(&next.executable).unwrap(), b"manual");
}

#[test]
#[ignore = "从 GitHub 下载当前的正式版，只在临时目录中验证，不启动 GUI"]
fn live_signed_release() -> Result<()> {
    use i3t_update::release::DEFAULT_SOURCE;
    let dir = tempfile::tempdir()?;
    let target = package(dir.path());
    let source = std::env::var_os("I3T_DESKTOP_TEST_RELEASE_DIR")
        .map_or_else(|| Source::Http(DEFAULT_SOURCE.to_owned()), |path| Source::Dir(path.into()));
    let keys = TrustedKeys::compiled_in();
    let floor = Version::new(0, 0, 0);
    let release = super::super::latest(&source, &keys, &floor, &Platform::current())?.context("no stable release")?;
    target.queue(&source, &release, false)?;
    let release = State::load(&target.store)?.take_pending(&target.store, &keys, &floor)?.context("missing pending")?;
    let stage = target.prepare(&release)?;
    for &name in FILES {
        assert!(stage.path().join(name).metadata()?.len() > 3);
    }
    #[cfg(target_os = "macos")]
    {
        exchange(&target.restart_path(), &stage.path().join("ice3tier.app"))?;
        verify_app(&target.restart_path(), &release.version)?;
    }
    println!("verified desktop {}", release.version);
    Ok(())
}

#[gpui_kit::test]
fn ready_keeps_checking_without_interrupting_login_or_the_node(cx: &mut gpui_kit::TestAppContext) {
    use crate::core::Kind;
    use crate::desk::Desk;
    use crate::texts::Choice;
    use crate::update::{Failure, Status, Updater};

    let dir = tempfile::tempdir().unwrap();
    let target = package(dir.path());
    let version = Version::new(1, 2, 3);
    let mut updater = Updater { target, status: Status::Ready(version.clone()), checking: false };
    assert_eq!(updater.begin(), Some(version.clone()));
    assert!(updater.begin().is_none());
    updater.progress(Status::Downloading(Version::new(1, 2, 4)));
    updater.progress(Status::Failed(Failure::Fetch));
    updater.progress(Status::Current);
    updater.progress(Status::Ready(Version::new(1, 2, 2)));
    assert!(matches!(&updater.status, Status::Ready(v) if *v == version));
    updater.progress(Status::Ready(Version::new(1, 2, 4)));
    assert!(matches!(&updater.status, Status::Ready(v) if *v == Version::new(1,2,4)));
    let (requests, mut sent) = tokio::sync::mpsc::unbounded_channel();
    let (_update, received) = smol::channel::unbounded();
    let desk = cx.update(|cx| Desk::new(requests, received, true, Choice::System, None, cx));
    desk.update(cx, |desk, _| {
        assert!(updater.status.enabled(desk));
        desk.busy = Some(Kind::Login);
        assert!(!updater.status.enabled(desk));
        desk.updater = Some(updater);
    });
    assert!(sent.try_recv().is_err());
}

#[test]
fn release_channel_requires_explicit_opt_in_and_a_system_endpoint() {
    assert!(!super::super::enabled(false));
    assert_eq!(super::super::enabled(true), cfg!(feature = "desktop-auto-update") && env!("CARGO_PKG_VERSION_PRE").is_empty());
}

#[test]
fn concurrent_boot_does_not_consume_pending_or_start_a_second_gui() {
    let app = tempfile::tempdir().unwrap();
    let target = package(app.path());
    let mirror = tempfile::tempdir().unwrap();
    let key = NodeKey::generate().unwrap();
    let keys = TrustedKeys::from(key.public());
    let next = published(mirror.path(), &key, 1);
    fs::create_dir(&target.store).unwrap();
    fs::write(target.store.join("state.json"), "{").unwrap();
    target.queue_with_keys(&Source::Dir(mirror.path().to_owned()), &next, false, &keys).unwrap();
    let _lock = target.lock().unwrap();
    assert!(target.boot(&keys, &Version::new(1, 0, 0)).unwrap());
    assert_eq!(State::load(&target.store).unwrap().pending, Some(next.signed));
}

#[cfg(windows)]
#[test]
fn boot_reclaims_only_idle_windows_trial_directories() -> Result<()> {
    let app = tempfile::tempdir()?;
    let target = package(app.path());
    fs::create_dir(&target.store)?;
    let stage = || -> Result<PathBuf> {
        let dir = tempfile::Builder::new().prefix(TRIAL_PREFIX).tempdir_in(&target.store)?.keep();
        for &name in FILES {
            fs::write(dir.join(name), b"old")?;
        }
        Ok(dir)
    };
    let abandoned = stage()?;
    fs::write(abandoned.join("ready"), "1.0.0")?;
    let partial = stage()?;
    fs::remove_file(partial.join(FILES[0]))?;
    let busy = stage()?;
    let seed = File::open(busy.join("i3t.exe"))?;
    let unknown = stage()?;
    fs::write(unknown.join("user.txt"), "mine")?;
    let unrelated = target.store.join("trial-personal");
    fs::create_dir(&unrelated)?;
    fs::write(unrelated.join("ice3tier.exe"), "mine")?;

    let boot = || target.boot(&TrustedKeys::compiled_in(), &Version::new(1, 0, 0));
    assert!(!boot()?);
    assert!(!abandoned.exists() && !partial.exists());
    for dir in [&busy, &unknown] {
        for &name in FILES {
            assert_eq!(fs::read(dir.join(name))?, b"old");
        }
    }
    drop(seed);
    assert!(!boot()?);
    assert!(!busy.exists());
    assert_eq!(fs::read(unknown.join("user.txt"))?, b"mine");
    assert_eq!(fs::read(unrelated.join("ice3tier.exe"))?, b"mine");
    Ok(())
}

#[cfg(windows)]
#[test]
fn orphaned_gui_keeps_its_whole_package_until_exit() -> Result<()> {
    let store = tempfile::tempdir()?;
    let stage = tempfile::Builder::new().prefix(TRIAL_PREFIX).tempdir_in(store.path())?;
    let executable = stage.path().join(FILES[0]);
    fs::copy(std::env::current_exe()?, &executable)?;
    for &name in &FILES[1..] {
        fs::write(stage.path().join(name), b"seed")?;
    }
    let mut cmd = Command::new(&executable);
    cmd.args(["--exact", "update::install::tests::trial_child"])
        .env("I3T_TEST_TRIAL_DIR", stage.path())
        .env("I3T_TEST_TRIAL_RESULT", "1.0.1")
        .stdout(std::process::Stdio::null());
    let mut gui = trial(cmd, stage.path(), &Version::new(1, 0, 1), Duration::from_secs(8), || Ok(()))?;
    fs::remove_file(stage.path().join("ready"))?;
    prune_trials(store.path());
    let intact = FILES.iter().all(|name| stage.path().join(name).is_file());
    gui.kill()?;
    gui.wait()?;
    assert!(intact);
    prune_trials(store.path());
    assert!(!stage.path().exists());
    Ok(())
}
