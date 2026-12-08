//! 桌面程序自己的设置，记在用户的配置目录里（[`path`]）。现在只有选的语言。
//!
//! - macOS：`~/Library/Application Support/ice3tier/desktop.json`
//! - Windows：`%APPDATA%\ice3tier\desktop.json`
//! - Linux：`$XDG_CONFIG_HOME/ice3tier/desktop.json`，没设时在 `~/.config` 下
//!
//! 文件是一个 JSON 对象。没有、读不了、写得不对时当作什么也没选；改的时候留着不认识的键（以后的版本写的）。

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// 选的语言（BCP 47 标记）。没有这一项是跟随系统。
const LANGUAGE: &str = "language";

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
    let mut settings = read(path).unwrap_or_default();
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

/// 先写进旁边的临时文件再改名：写到一半断了电，也不会留下半个文件。
fn write(path: &Path, settings: &Map<String, Value>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = serde_json::to_vec_pretty(settings)?;
    text.push(b'\n');
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path)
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
