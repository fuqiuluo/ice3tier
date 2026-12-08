//! 桌面程序自己的设置，记在用户的配置目录里（[`path`]）。现在只有选的语言。
//!
//! - macOS：`~/Library/Application Support/ice3tier/desktop.json`
//! - Windows：`%APPDATA%\ice3tier\desktop.json`
//! - Linux：`$XDG_CONFIG_HOME/ice3tier/desktop.json`，没设时在 `~/.config` 下
//!
//! 文件是一个 JSON 对象。没有、读不了、写得不对时当作什么也没选；改的时候留着不认识的键（以后的版本写的）。

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

/// 选的语言（BCP 47 标记）。没有这一项是跟随系统。
const LANGUAGE: &str = "language";

/// [`patiently`] 最多等到第几次：5 ms 起每次翻倍，加起来一秒多。
const LONGEST_WAIT: Duration = Duration::from_millis(640);

/// 设置文件在哪里。不知道用户的配置目录时没有，那就不记。
pub fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("ice3tier").join("desktop.json"))
}

/// 记着的语言。
pub fn language(path: &Path) -> Option<String> {
    read(path).ok()?.get(LANGUAGE)?.as_str().map(str::to_owned)
}

/// 记下选的语言，`None` 是跟随系统。
pub fn set_language(path: &Path, code: Option<&str>) -> io::Result<()> {
    // 读不了的、写得不对的文件换掉：里面没有能留的。
    let mut settings = patiently(|| read(path)).unwrap_or_default();
    match code {
        Some(code) => settings.insert(LANGUAGE.to_owned(), Value::from(code)),
        None => settings.remove(LANGUAGE),
    };
    write(path, &settings)
}

fn read(path: &Path) -> io::Result<Map<String, Value>> {
    match serde_json::from_slice(&std::fs::read(path)?)? {
        Value::Object(settings) => Ok(settings),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "不是 JSON 对象")),
    }
}

/// 先写进同一个目录里的临时文件、落了盘，再原子地换上去：写到一半断了电，也不会留下半个文件。
///
/// 临时文件每次另建一个（独占创建，名字随机）：同时开着的几个桌面程序（不同的 `--state-dir`）一起存时，
/// 各写各的，不会截断别人正在写的、也不会把别人的抢先换上去。最后换上去的那一份赢。
fn write(path: &Path, settings: &Map<String, Value>) -> io::Result<()> {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(dir)?;
    let mut text = serde_json::to_vec_pretty(settings)?;
    text.push(b'\n');
    let mut temporary = tempfile::Builder::new().prefix(".desktop.").suffix(".json.tmp").tempfile_in(dir)?;
    temporary.write_all(&text)?;
    temporary.as_file().sync_all()?;
    // 关掉写的那个句柄再换；没换上去时临时文件随 `temporary` 一起删掉。
    let temporary = temporary.into_temp_path();
    patiently(|| std::fs::rename(&temporary, path))?;
    // 已经换上去了：不要再去删它原来的名字。
    let _ = temporary.keep();
    Ok(())
}

/// Windows 上文件正被别人打开或者替换（另一个桌面程序在读、在存，杀毒软件、索引在扫）时，打开它、换掉它会暂时被
/// 拒绝（`ERROR_ACCESS_DENIED`，正被换掉的旧文件在别人放手之前也打不开）：稍等再试。别的系统上不会这样，不等。
fn patiently<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut wait = Duration::from_millis(5);
    loop {
        match attempt() {
            Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied && wait <= LONGEST_WAIT => {
                std::thread::sleep(wait);
                wait *= 2;
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("i3t-desktop-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("ice3tier").join("desktop.json")
    }

    #[test]
    fn the_language_is_remembered_and_forgotten() {
        let path = scratch("remember");
        assert_eq!(language(&path), None, "没有文件时什么也没选");
        set_language(&path, Some("ja")).unwrap();
        assert_eq!(language(&path).as_deref(), Some("ja"));
        set_language(&path, None).unwrap();
        assert_eq!(language(&path), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }

    /// 几个桌面程序（不同的 `--state-dir`）同时存：每一次都完整地换上去，不会读到半个文件，也不留下临时文件。
    #[test]
    fn programs_saving_at_the_same_time_never_leave_a_broken_file() {
        let path = scratch("together");
        let codes = ["zh-CN", "en", "ja", "ko"];
        std::thread::scope(|scope| {
            for code in codes {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..50 {
                        set_language(path, Some(code)).unwrap();
                        let written: Value = serde_json::from_str(&patiently(|| std::fs::read_to_string(path)).unwrap()).unwrap();
                        assert!(codes.contains(&written[LANGUAGE].as_str().unwrap()));
                    }
                });
            }
        });
        let dir = path.parent().unwrap();
        let left: Vec<_> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["desktop.json"], "临时文件都换上去了，没有留下");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn keys_from_a_later_version_are_kept_and_a_broken_file_is_replaced() {
        let path = scratch("keep");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"theme": "dark", "language": "en"}"#).unwrap();
        set_language(&path, Some("zh-CN")).unwrap();
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written, serde_json::json!({"theme": "dark", "language": "zh-CN"}));

        std::fs::write(&path, "not json").unwrap();
        assert_eq!(language(&path), None);
        set_language(&path, Some("ja")).unwrap();
        assert_eq!(language(&path).as_deref(), Some("ja"));
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
}
