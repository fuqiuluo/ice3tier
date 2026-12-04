//! 放私钥的文件：只有可信的账户能读。
//!
//! Unix 上是 0600。Windows 上新建的文件默认继承所在目录的访问控制，而 `C:\ProgramData`、解压出来的目录这类地方本机
//! 所有用户都能读，所以不靠继承：建文件的同时设上受保护（不继承上级）的访问控制列表，只给 SYSTEM、Administrators
//! 和运行这个进程的账户（#81）。节点的状态目录另有更完整的检查（`i3t-agent` 的 `state::windows`）。

use std::fs::File;
use std::io;
use std::path::Path;

/// 新建一个只有可信的账户能读写的文件，已经有了就失败，不覆盖。
///
/// # Errors
///
/// 文件已经存在，或者建不出来。
pub fn create_private_file(path: &Path) -> io::Result<File> {
    imp::create(path)
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    pub(super) fn create(path: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::{GENERIC_WRITE, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// LocalSystem。
    const SYSTEM: &str = "S-1-5-18";

    pub(super) fn create(path: &Path) -> io::Result<File> {
        let descriptor = Local::descriptor(&sddl(&current_user()?))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).expect("SECURITY_ATTRIBUTES 只有几十个字节"),
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let path = wide(path.as_os_str())?;
        // SAFETY: `path` 以 0 结尾；`attributes` 和它指向的描述符在调用期间都有效；不用模板文件。
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &raw const attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 刚打开的有效句柄，交给 `File` 关闭。
        Ok(File::from(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    /// 受保护、不继承的访问控制列表：SYSTEM、Administrators，和当前账户（它是 SYSTEM 时不重复）。
    pub(super) fn sddl(user: &str) -> String {
        let user = (user != SYSTEM).then_some(user);
        let aces: String = ["SY", "BA"].into_iter().chain(user).map(|sid| format!("(A;;FA;;;{sid})")).collect();
        format!("D:P{aces}")
    }

    /// 运行这个进程的账户的 SID，写成 `S-1-5-…`。
    fn current_user() -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: GetCurrentProcess 返回的伪句柄不用关闭；成功时系统把打开的令牌句柄写进局部变量 `token`。
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `token` 是刚打开的有效句柄，交给 `OwnedHandle` 关闭。
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut needed = 0u32;
        // SAFETY: 只问要多大的缓冲区：不给缓冲区，系统只往 `needed` 里写。
        unsafe {
            GetTokenInformation(std::os::windows::io::AsRawHandle::as_raw_handle(&token), TokenUser, ptr::null_mut(), 0, &raw mut needed)
        };
        // 按 8 字节对齐，TOKEN_USER 放得进去。
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let size = u32::try_from(buffer.len() * 8).map_err(|_| io::Error::other("令牌信息太大"))?;
        // SAFETY: 缓冲区有 `size` 字节、按 8 字节对齐；系统往里写一个 TOKEN_USER 和它指向的 SID。
        if unsafe {
            GetTokenInformation(
                std::os::windows::io::AsRawHandle::as_raw_handle(&token),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &raw mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 系统在缓冲区开头写了一个 TOKEN_USER，其中的 SID 指向同一个缓冲区里面，缓冲区这时还在。
        let sid = unsafe { buffer.as_ptr().cast::<TOKEN_USER>().read() }.User.Sid;
        let mut text: *mut u16 = ptr::null_mut();
        // SAFETY: `sid` 指向缓冲区里的 SID；成功时系统分配一段以 0 结尾的字符串，地址写进 `text`。
        if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _free = Local(text.cast());
        let mut len = 0;
        // SAFETY: `text` 以 0 结尾，0 之前的每个字符都能读。
        while unsafe { text.add(len).read() } != 0 {
            len += 1;
        }
        // SAFETY: 同上，前 `len` 个字符都能读，`_free` 到函数结束才释放。
        Ok(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) }))
    }

    fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
        let wide: Vec<u16> = text.encode_wide().chain(Some(0)).collect();
        if wide[..wide.len() - 1].contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "路径里有 NUL 字符"));
        }
        Ok(wide)
    }

    /// 系统分配、要用 LocalFree 释放的内存。
    struct Local(PSECURITY_DESCRIPTOR);

    impl Local {
        /// 按 SDDL 的写法建一个安全描述符。
        fn descriptor(sddl: &str) -> io::Result<Self> {
            let sddl = wide(OsStr::new(sddl))?;
            let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
            // SAFETY: `sddl` 以 0 结尾；成功时系统分配描述符，地址写进 `descriptor`；不要它的长度。
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &raw mut descriptor, ptr::null_mut())
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(descriptor))
        }
    }

    impl Drop for Local {
        fn drop(&mut self) {
            // SAFETY: 指针是系统分配、要用 LocalFree 释放的，只释放这一次。
            unsafe { LocalFree(self.0 as HLOCAL) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::create_private_file;

    #[test]
    fn a_private_file_is_new_and_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        std::io::Write::write_all(&mut create_private_file(&path).unwrap(), b"secret").unwrap();
        assert!(create_private_file(&path).is_err(), "已经有了就失败");
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_access_list_is_protected_and_names_only_trusted_accounts() {
        assert_eq!(super::imp::sddl("S-1-5-21-1-2-3-1001"), "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;S-1-5-21-1-2-3-1001)");
        assert_eq!(super::imp::sddl("S-1-5-18"), "D:P(A;;FA;;;SY)(A;;FA;;;BA)");
    }
}
