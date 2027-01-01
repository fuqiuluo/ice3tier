//! Windows 上只开一个桌面程序。关掉窗口之后程序还在通知区域里，用户再从开始菜单、快捷方式打开它时，系统会再起一个
//! 进程：多出第二个图标、第二条问 Core 的连接。macOS 上不会，LaunchServices 把"再打开"交给已经在运行的那个
//! （`main.rs` 里的 `on_reopen`）；Linux 上关掉窗口程序就退出了。
//!
//! 先起来的那个是主人：建两个有名字的事件（"叫醒"和"回答"）和一小块有名字的共享内存，在共享内存里写上自己的进程号，
//! 然后等"叫醒"。后起来的发现共享内存已经在了：读出主人的进程号，准许它把窗口放到最前面，触发"叫醒"，等到主人打开
//! 窗口之后的"回答"再退出。
//!
//! - 等不到回答（比如主人刚从菜单退出：已经离开 GPUI 的循环，句柄还没关），过一会儿重来。主人退出之后名字就空出来了，
//!   后起来的这个成为新的主人。一直等不到就照常启动：宁可多开一个，也不能打不开。
//! - 这几个对象只给这个账户，完整性级别标成"中"：先"以管理员身份运行"了一个，再普通地打开，也触发得了它。不标的话，
//!   管理员身份的进程建的对象，普通进程写不了。

use std::ffi::{OsStr, c_void};
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use i3t_local::Endpoint;
use i3t_local::windows::{Local, current_user, wide};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, INFINITE, ResetEvent, SetEvent, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

/// 主人被叫醒之后，多久之内该回答（打开窗口用不了这么久）。
const ANSWER: Duration = Duration::from_secs(2);
/// 等不到回答时隔多久重来，一共试几次。
const AGAIN: Duration = Duration::from_millis(300);
const TRIES: u32 = 3;

/// 名字的开头。`Local\` 下的名字只在这个登录会话里。名字里带着端点：`--state-dir` 问别的节点的（开发时用）是另一个，
/// 可以同时开着。
pub fn name(endpoint: &Endpoint) -> String {
    // `Local\` 之后不能再有反斜杠，命名管道的端点里有。
    format!(r"Local\com.github.fuqiuluo.ice3tier.desktop {}", endpoint.to_string().replace('\\', "/"))
}

/// 主人手里的：程序又被打开时收到通知，打开窗口之后回答。
pub struct Reopens {
    wakes: smol::channel::Receiver<()>,
    answer: Option<Handle>,
    /// 占着名字的共享内存：主人还在，它就在。
    _marker: Option<(Handle, View)>,
}

impl Reopens {
    /// 等下一次"又被打开了"。`false`：不会再有了。
    pub async fn next(&self) -> bool {
        self.wakes.recv().await.is_ok()
    }

    /// 窗口打开了：叫醒我们的那个可以退出了。
    pub fn answer(&self) {
        if let Some(answer) = &self.answer {
            // SAFETY: 句柄开着，跟着 `self` 关。
            unsafe { SetEvent(answer.0) };
        }
    }

    /// 什么通知也收不到的：建不了这些对象，或者一直等不到主人回答。
    fn none() -> Self {
        let (_, wakes) = smol::channel::unbounded();
        Self { wakes, answer: None, _marker: None }
    }
}

/// 已经有 GUI 在运行时只唤醒它，不消费等待下次启动的更新。
pub fn running(name: &str) -> bool {
    Objects::open(name).is_ok_and(|objects| !objects.first)
}

/// 这是第一个（或者叫不醒已经在的那个）：返回 [`Reopens`]。已经有一个在运行，它也回答了：返回 `None`，调用的人该退出了。
pub fn claim(name: &str) -> Option<Reopens> {
    for _ in 0..TRIES {
        match Objects::open(name) {
            Ok(objects) if objects.first => return Some(objects.serve()),
            Ok(objects) => {
                if objects.wake_the_first() {
                    return None;
                }
            }
            Err(error) => {
                eprintln!("没法确认是不是已经开着一个：{error}");
                return Some(Reopens::none());
            }
        }
        std::thread::sleep(AGAIN);
    }
    Some(Reopens::none())
}

/// 一个名字下的三个对象，自己这一份句柄。
struct Objects {
    wake: Handle,
    answer: Handle,
    marker: Handle,
    view: View,
    /// 共享内存是这次新建的：这是主人。
    first: bool,
}

impl Objects {
    fn open(name: &str) -> io::Result<Self> {
        let descriptor = descriptor()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        // 事件先建：谁看到共享内存（主人在），谁就一定也打得开事件。
        let wake = event(&format!("{name} wake"), &attributes)?;
        let answer = event(&format!("{name} answer"), &attributes)?;
        let name = wide(OsStr::new(name))?;
        // SAFETY: 不对应文件（页面文件里的一块），只要 4 个字节，名字以 0 结尾；`attributes` 和它指的描述符在调用期间有效。
        let marker = unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, &raw const attributes, PAGE_READWRITE, 0, 4, name.as_ptr()) };
        if marker.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 紧跟在成功的 CreateFileMappingW 之后读这个线程的错误码：它说名字是不是已经有了。
        let first = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS;
        let marker = Handle(marker);
        let view = View::map(&marker)?;
        Ok(Self { wake, answer, marker, view, first })
    }

    /// 主人：写上进程号，开一个线程等"叫醒"。
    fn serve(self) -> Reopens {
        // SAFETY: 不碰内存。
        self.view.pid().store(unsafe { GetCurrentProcessId() }, Ordering::Release);
        let (woken, wakes) = smol::channel::unbounded();
        let wake = self.wake;
        let waiting = std::thread::Builder::new().name("i3t-reopen".into()).spawn(move || {
            // 整个拿进来：只用 `wake.0` 的话，闭包拿的是一个不能跨线程的裸指针。
            let wake = wake;
            // SAFETY: 句柄在 `wake` 里开着，这个线程只等它。
            while unsafe { WaitForSingleObject(wake.0, INFINITE) } == WAIT_OBJECT_0 {
                if woken.send_blocking(()).is_err() {
                    break;
                }
            }
        });
        match waiting {
            Ok(_) => Reopens { wakes, answer: Some(self.answer), _marker: Some((self.marker, self.view)) },
            // 句柄都随之关掉，名字空出来：以后打开的不会被一个不回答的主人吞掉。
            Err(error) => {
                eprintln!("等不了再次打开：{error}");
                Reopens::none()
            }
        }
    }

    /// 后来的：叫醒主人，等它回答。
    fn wake_the_first(&self) -> bool {
        let pid = self.view.pid().load(Ordering::Acquire);
        // SAFETY: 参数都是整数和自己开着的句柄。
        unsafe {
            // 前台的权限在刚被用户打开的这个进程手里，只让给主人。还没写上进程号（两个几乎同时启动）时不让，窗口照样会开。
            if pid != 0 {
                AllowSetForegroundWindow(pid);
            }
            // 以前没人收的回答不算数。
            ResetEvent(self.answer.0);
            SetEvent(self.wake.0);
            WaitForSingleObject(self.answer.0, u32::try_from(ANSWER.as_millis()).unwrap_or(u32::MAX)) == WAIT_OBJECT_0
        }
    }
}

/// 只给这个账户（和 SYSTEM）；完整性级别是"中"，不管建它的进程是不是以管理员身份运行的。
fn descriptor() -> io::Result<Local> {
    let sddl = wide(OsStr::new(&format!("D:P(A;;GA;;;{})(A;;GA;;;SY)S:(ML;;NW;;;ME)", current_user()?)))?;
    let mut descriptor: *mut c_void = std::ptr::null_mut();
    // SAFETY: 字符串以 0 结尾；成功时系统分配描述符写进 `descriptor`，由 `Local` 释放。不要长度。
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &raw mut descriptor, std::ptr::null_mut())
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Local(descriptor))
}

/// 自动复位、开始时没有信号的事件：没有就建，有了就打开。
fn event(name: &str, attributes: &SECURITY_ATTRIBUTES) -> io::Result<Handle> {
    let name = wide(OsStr::new(name))?;
    // SAFETY: `attributes` 和名字在调用期间有效，名字以 0 结尾。
    let event = unsafe { CreateEventW(attributes, 0, 0, name.as_ptr()) };
    if event.is_null() { Err(io::Error::last_os_error()) } else { Ok(Handle(event)) }
}

/// 内核对象的句柄，放下时关掉。
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 句柄是开着的，只关这一次。
        unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: 内核对象的句柄在哪个线程上用都一样。
unsafe impl Send for Handle {}

/// 共享内存映射进来的那 4 个字节：主人的进程号。
struct View(*mut c_void);

impl View {
    fn map(mapping: &Handle) -> io::Result<Self> {
        // SAFETY: `mapping` 是可读写的共享内存的句柄，映射整块（4 个字节）。
        let view = unsafe { MapViewOfFile(mapping.0, FILE_MAP_ALL_ACCESS, 0, 0, 4) };
        if view.Value.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(view.Value)) }
    }

    fn pid(&self) -> &AtomicU32 {
        // SAFETY: 映射按页对齐、至少 4 个字节，跟着 `self` 一直映射着；别的进程也只经原子操作读写它。
        unsafe { &*self.0.cast::<AtomicU32>() }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: 地址来自 MapViewOfFile，只解除这一次。
        unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.0 }) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_name(what: &str) -> String {
        format!(r"Local\i3t-desktop-test {} {what}", std::process::id())
    }

    #[test]
    fn a_second_start_wakes_the_first_and_steps_aside_once_it_answers() {
        let name = test_name("answered");
        let first = claim(&name).expect("第一个");
        let second = std::thread::spawn({
            let name = name.clone();
            move || claim(&name).is_none()
        });
        let woken = smol::block_on(smol::future::or(first.next(), async {
            smol::Timer::after(Duration::from_secs(10)).await;
            false
        }));
        assert!(woken, "第一个被叫醒了");
        first.answer();
        assert!(second.join().unwrap(), "第一个回答了，第二个让开");
        assert!(claim(&test_name("other")).is_some(), "问别的节点的不受影响");
    }

    #[test]
    fn a_first_that_never_answers_does_not_swallow_the_start() {
        let name = test_name("silent");
        // 第一个不回答，比如它正在退出：第二个试过几次之后照常启动。
        let _first = claim(&name).expect("第一个");
        assert!(claim(&name).is_some());
    }

    #[test]
    fn the_first_says_who_it_is() {
        let name = test_name("pid");
        let _first = claim(&name).expect("第一个");
        let objects = Objects::open(&name).unwrap();
        assert!(!objects.first);
        assert_eq!(objects.view.pid().load(Ordering::Acquire), std::process::id());
    }

    #[test]
    fn the_name_is_one_kernel_object_name() {
        let name = name(&Endpoint::of(std::path::Path::new(r"C:\ProgramData\ice3tier")));
        let (namespace, rest) = name.split_once('\\').expect("有命名空间");
        assert_eq!(namespace, "Local");
        assert!(!rest.contains('\\'), "{name}");
    }
}
