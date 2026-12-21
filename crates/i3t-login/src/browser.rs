//! 用系统的默认浏览器打开登录页。打不开（没有图形界面、没有浏览器）时调用方把网址和短码给人看。

use std::io;

use url::Url;

/// 在默认浏览器里打开 `address`。只开 `http`、`https` 的网址：网址是 controller 给的，不能借它打开本机的文件或者别的程序。
///
/// # Errors
///
/// 网址不是 `http`、`https`，这台机器上没有图形界面，或者系统打不开它。
pub fn open(address: &str) -> io::Result<()> {
    let url = Url::parse(address).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("不打开这种网址：{}", url.scheme())));
    }
    platform::open(url.as_str())
}

#[cfg(target_os = "macos")]
mod platform {
    use std::io;
    use std::process::{Command, Stdio};

    pub(super) fn open(address: &str) -> io::Result<()> {
        let status =
            Command::new("/usr/bin/open").arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
        if status.success() { Ok(()) } else { Err(io::Error::other(format!("open {status}"))) }
    }
}

#[cfg(windows)]
mod platform {
    use std::io;

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    pub(super) fn open(address: &str) -> io::Result<()> {
        let operation = wide("open");
        let file = wide(address);
        // SAFETY: 两个字符串都以 0 结尾，调用期间一直活着；其余指针按文档可以为空。
        let result = unsafe {
            ShellExecuteW(std::ptr::null_mut(), operation.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
        };
        // 返回值大于 32 是成功；否则是错误码（文档上的约定，它不是真的句柄）。
        if result as isize > 32 { Ok(()) } else { Err(io::Error::other(format!("ShellExecuteW: {}", result as isize))) }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::io;
    use std::process::{Command, Stdio};

    pub(super) fn open(address: &str) -> io::Result<()> {
        // 经 SSH 登录的服务器上一般没有图形界面：xdg-open 这时可能在终端里开一个文字浏览器，把终端占住。
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "没有图形界面"));
        }
        let mut child = Command::new("xdg-open").arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        // 不等它：有的桌面环境里 xdg-open 要等浏览器关掉才退出。在别的线程上收尸，免得留下僵尸进程。
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened() {
        for address in ["file:///etc/passwd", "javascript:alert(1)", "ms-settings:", "not a url"] {
            let error = open(address).expect_err(address);
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{address}");
        }
    }
}
