//! 本进程开出去、接进来的 TCP 都通告一个压低了的最大分段长度（MSS），躲开路径 MTU 黑洞。
//!
//! 部分路径无法传输 1500 字节的数据包且不返回 ICMP 错误（路径 MTU 黑洞），导致发送方无法得知需要缩小分段。实测发现：
//! 某仅支持 TCP 的服务器无法接收 1488 字节的 IP 包，但可接收 1440 字节的包，而其网卡 MTU 仍为 1500。握手与小包可以正常通过，
//! 连接也能建立；但一旦对端发送满 1500 字节的分段，就会不断以相同大小重传（`net.ipv4.tcp_mtu_probing=0`
//! 时内核不会主动探测更小的 MTU），导致连接卡死：控制连接 90 秒无法收完一份 netmap，经 TCP 中继的连接在首条流即阻塞，
//! lane 及出口连接目标亦然。表现为小消息正常、大数据包始终无法送达。
//!
//! MSS 是握手时由收的一方通告给发的一方的：在本端的 socket 上设 `TCP_MAXSEG`，对端发过来的分段就不会超过它，
//! 对端是不是我们的程序都一样（出口连的网站、上游代理）。本端自己发的分段也不超过它。拨号的 socket 在 `connect`
//! 之前设，监听的 socket 在 `listen` 之前设：Linux 上接进来的连接继承监听 socket 的这一项，握手的应答里通告的就是它。
//!
//! 用 [`connect`]、[`listen`] 和 [`accept`] 代替 tokio 的 `TcpStream::connect`、`TcpListener::bind` 和 `accept`；
//! 自己用 socket2 建 socket 的地方在 `connect`、`listen` 之前调用 [`clamp`]，连上、接进来之后调用 [`clamp_connected`]。
//! 本机回环上的连接（本机状态接口）不走这里，它们不过任何路。
//!
//! 平台：
//!
//! - Linux：上面说的都成立，两个方向都压住了。
//! - macOS（BSD TCP 栈）：握手通告的 MSS 仅根据出接口 MTU 计算，无法通过 socket 选项修改（[`ADVERTISED`] 为
//!   `false`）；握手前设置的 `TCP_MAXSEG` 若大于新 socket 初始值（IPv4 为 512）会被拒绝，即使设置成功也会在握手时被
//!   协商值覆盖。只能在连接建立后再设置，以限制本端出站分段大小（[`clamp_connected`]）。因此当两端均为本程序时，
//!   双方各自限制出站方向即可覆盖双向；若对端为其他程序（出口目标站点或外部客户端），则无法限制其入站方向，
//!   该方向遇到黑洞仍会阻塞。此外，当出接口启用 TSO（由网卡执行分段）时，网卡按协商 MSS 切分，本端出站方向同样无法限制。
//!   macOS 的 `TCP_MAXSEG` 只算数据，不像 Linux 那样把选项算在内：设的时候扣掉这条连接商定的时间戳选项（12 字节），
//!   一个分段才和 Linux 上一样大。
//! - Windows 只能读不能设，那里什么都不做，用系统的 MSS。

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};

use socket2::SockRef;
use tokio::net::{TcpListener, TcpSocket, TcpStream};

/// 默认的 MSS：1360。
///
/// 它是一个分段里 TCP 头之后的长度，数据和选项都算在内：带着时间戳选项（12 字节，Linux 和 macOS 默认都开）时数据最多
/// 1348 字节。一个分段的 IP 包最大是 1360 + 20 + 20 = 1400 字节：比实际网络上量到的那个黑洞送得到的最大的包（1440 字节）
/// 小 40 字节，也放得进常见的隧道（WireGuard 1420、GRE 1476、PPPoE 1492、IPsec 多在 1400 以上），IPv6 下是 1420 字节。
/// 代价是包数：1 MB 的数据以前 725 个分段（每个 1448 字节），现在 778 个（每个 1348 字节），多 7%，
/// 额外头部开销不足千分之三。若取 1400（整包 1440 字节），恰好处于实测边界且无法通过 WireGuard 链路；
/// 取 IPv6 的最小 MTU 对应的 1220 要多 20% 的包，换来的只是 1280 到 1400 之间那些很少见的路。
pub const DEFAULT: u16 = 1360;

/// 设置里允许的范围（0 另算，是不设）。下限是 IPv4 要求每台主机都收得下的 576 字节的包；上限是巨帧。
pub const RANGE: std::ops::RangeInclusive<u16> = 536..=8960;

/// 本进程之后开的 TCP 用的 MSS；0 是不设、用系统的。
static MSS: AtomicU16 = AtomicU16::new(DEFAULT);

/// 换掉本进程之后开的 TCP 用的 MSS。0 是不设，用系统的（按网卡的 MTU 算，路径上的黑洞它不知道）。已经建好的连接不变。
pub fn set(mss: u16) {
    MSS.store(mss, Ordering::Relaxed);
}

/// 现在用的 MSS；不设时是 `None`。
#[must_use]
pub fn get() -> Option<u16> {
    std::num::NonZeroU16::new(MSS.load(Ordering::Relaxed)).map(std::num::NonZeroU16::get)
}

/// 这个系统上设的 MSS 会不会在握手里通告给对端，让对端发过来的分段也不超过它。只有 Linux 会，见模块文档的"平台"。
pub const ADVERTISED: bool = cfg!(any(target_os = "linux", target_os = "android"));

/// 为尚未连接或监听的 TCP socket 设置 MSS。设置失败不视为错误：沿用系统默认 MSS，并记录一条 debug 日志。
///
/// 只在 Linux 上有用：别的 Unix 在握手时把它盖掉（见模块文档），那里在连接建好之后由 [`clamp_connected`] 设。
pub fn clamp<'s, S>(socket: &'s S)
where
    SockRef<'s>: From<&'s S>,
{
    let Some(mss) = get() else { return };
    let socket = SockRef::from(socket);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Err(error) = socket.set_tcp_mss(u32::from(mss)) {
        tracing::debug!(%error, mss, "设置 TCP_MAXSEG 失败，将使用系统默认 MSS");
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = (socket, mss);
}

/// 给一条刚建好的连接（拨出去连上的、接进来的）压住本端发出去的分段。
///
/// macOS 和别的 BSD 系的 Unix 上只能这样做（见模块文档）。Linux 上什么都不做：连接之前、监听之前设的已经管住了两个方向。
/// 设置失败不视为错误，仅记录一条 debug 日志。
pub fn clamp_connected(stream: &TcpStream) {
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    lower_after_handshake(stream);
    #[cfg(any(not(unix), target_os = "linux", target_os = "android"))]
    let _ = stream;
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn lower_after_handshake(stream: &TcpStream) {
    let Some(mss) = get() else { return };
    let socket = SockRef::from(stream);
    // MSS 管的是一个分段里数据加选项的长度，Linux 的 TCP_MAXSEG 就是这样算的。macOS 的只算数据，选项另加（见 [`xnu`]）：
    // 带时间戳选项的连接要扣掉它，不然每个分段比设计的大 12 字节。
    let data = u32::from(mss) - options_len(stream);
    // 只能往小里改：对端通告得更小、商定的已经不超过它时不用动。
    match socket.tcp_mss() {
        Ok(current) if current > data => {
            if let Err(error) = socket.set_tcp_mss(data) {
                tracing::debug!(%error, data, current, "无法设置 TCP_MAXSEG，出站分段继续使用握手协商的 MSS");
            }
        }
        Ok(_) => {}
        Err(error) => tracing::debug!(%error, "读取 TCP_MAXSEG 失败，出站分段继续使用握手协商的 MSS"),
    }
}

/// 这条连接的每个分段都带着的选项有多少字节，只在 macOS 上算：商定了时间戳选项时是 [`xnu::TIMESTAMP_OPTION`]，
/// 读不出来时也按带着算，分段宁可小 12 字节。别的 BSD 系的 Unix 上照旧是 0。
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn options_len(stream: &TcpStream) -> u32 {
    #[cfg(target_os = "macos")]
    match xnu::timestamps(stream) {
        Ok(false) => 0,
        Ok(true) => xnu::TIMESTAMP_OPTION,
        Err(error) => {
            tracing::debug!(%error, "读取 TCP_CONNECTION_INFO 失败，按带着时间戳选项算");
            xnu::TIMESTAMP_OPTION
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = stream;
        0
    }
}

/// macOS（XNU）的 TCP。一条连接上的 `t_maxseg`（`TCP_MAXSEG` 读写的就是它）是一个分段里数据的上限：握手时由商定的 MSS
/// 减去时间戳选项得出。数据加选项的上限另存一份（`t_maxopd`），设 `TCP_MAXSEG` 时它不变，发送时两个上限都要满足。
#[cfg(target_os = "macos")]
mod xnu {
    use std::io;
    use std::os::fd::AsRawFd;

    use tokio::net::TcpStream;

    /// 时间戳选项在每个分段里占的字节数：10 字节的选项，前面两个 NOP 补齐到 4 字节的倍数。
    pub(super) const TIMESTAMP_OPTION: u32 = 12;

    /// `netinet/tcp.h` 里的 `TCPCI_OPT_TIMESTAMPS`。libc 还没有收这个常量。
    const TCPCI_OPT_TIMESTAMPS: u32 = 0x1;

    /// 这条连接的两头是不是商定了用时间戳选项（`TCP_CONNECTION_INFO`）。
    pub(super) fn timestamps(stream: &TcpStream) -> io::Result<bool> {
        let mut info = std::mem::MaybeUninit::<libc::tcp_connection_info>::zeroed();
        let mut len = libc::socklen_t::try_from(size_of::<libc::tcp_connection_info>()).expect("结构体的长度装得进 socklen_t");
        // SAFETY: `stream` 持有有效的文件描述符；指针指向栈上已清零的 `info`，长度就是它的字节长度，内核最多写这么多，
        // 调用结束后不再使用这个指针。
        let result = unsafe {
            libc::getsockopt(stream.as_raw_fd(), libc::IPPROTO_TCP, libc::TCP_CONNECTION_INFO, info.as_mut_ptr().cast(), &raw mut len)
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 结构体里全是整数，清零的就是合法的值；内核写了其中的前 `len` 个字节。
        let info = unsafe { info.assume_init() };
        Ok(info.tcpi_options & TCPCI_OPT_TIMESTAMPS != 0)
    }
}

/// 连 `addr`，握手里通告设好的 MSS（见模块文档的"平台"）。代替 `TcpStream::connect`。
///
/// # Errors
///
/// 创建 socket 或建立连接失败时，原样返回操作系统错误。
pub async fn connect(addr: SocketAddr) -> io::Result<TcpStream> {
    dial(addr, false).await
}

/// 只供到 controller 和中继的连接使用。
pub async fn connect_underlay(addr: SocketAddr) -> io::Result<TcpStream> {
    dial(addr, true).await
}

async fn dial(addr: SocketAddr, underlay: bool) -> io::Result<TcpStream> {
    let socket = new_socket(addr)?;
    if underlay {
        #[cfg(target_os = "linux")]
        crate::mark_underlay(&socket)?;
        #[cfg(any(target_os = "macos", windows))]
        if crate::desktop::active() && !addr.ip().is_loopback() {
            crate::desktop::prepare_tcp(&socket, addr).await?;
        }
    }
    clamp(&socket);
    let stream = socket.connect(addr).await?;
    clamp_connected(&stream);
    Ok(stream)
}

/// 从 [`listen`]（或者调过 [`clamp`] 的监听）接一条连接，代替 `TcpListener::accept`：接进来的连接也压住本端发出去的分段
/// （[`clamp_connected`]）。和 `TcpListener::accept` 一样可以放进 `select!` 里取消。
///
/// # Errors
///
/// 原样返回 `TcpListener::accept` 的错误。
pub async fn accept(listener: &TcpListener) -> io::Result<(TcpStream, SocketAddr)> {
    let (stream, from) = listener.accept().await?;
    clamp_connected(&stream);
    Ok((stream, from))
}

/// 连接 `host`（`主机:端口`，支持域名），并在握手时通告配置的 MSS。用于替代字符串参数的 `TcpStream::connect`，行为一致：
/// 按解析顺序依次尝试每个地址，返回首个成功的连接；若全部失败则返回最后一个错误。
///
/// # Errors
///
/// 地址解析失败，或所有解析出的地址均连接失败。
pub async fn connect_host(host: &str) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::InvalidInput, "主机名未解析出任何地址");
    for addr in tokio::net::lookup_host(host).await? {
        match connect_underlay(addr).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// 在 `addr` 上监听，接进来的连接通告设好的 MSS（见模块文档的"平台"）。代替 `TcpListener::bind`，做法和它一样：
/// Unix 上设 `SO_REUSEADDR`（进程重启之后不用等旧连接的 TIME_WAIT 过去），排队的连接最多 1024 条。要在 tokio 运行时里调用。
/// 连接用 [`accept`] 接。
///
/// # Errors
///
/// 创建 socket 或绑定失败（如端口已被占用或地址不属于本机）时，原样返回操作系统错误。
pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = new_socket(addr)?;
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    clamp(&socket);
    socket.bind(addr)?;
    socket.listen(1024)
}

fn new_socket(addr: SocketAddr) -> io::Result<TcpSocket> {
    match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4(),
        SocketAddr::V6(_) => TcpSocket::new_v6(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn mss_of(stream: &TcpStream) -> u32 {
        SockRef::from(stream).tcp_mss().expect("应能读取 TCP MSS")
    }

    #[tokio::test]
    async fn dialled_and_accepted_connections_both_use_the_clamped_segment_size() {
        // 回环的 MTU 很大（Linux 65536，macOS 16384）：不压的话两头的 MSS 都是一万多到六万多。
        // 这里读到的是本端发出去的分段的上限；两头都是这里建的，所以两个方向在每个 Unix 上都压住了。
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = listener.local_addr().unwrap();
        let (dialled, accepted) = tokio::join!(connect(addr), accept(&listener));
        let (mut dialled, (mut accepted, _)) = (dialled.unwrap(), accepted.unwrap());
        // 发送大块数据，验证连接可正常传输且读取到的为建连后实际生效的 MSS。
        let block = vec![7u8; 256 * 1024];
        let (written, read) = tokio::join!(dialled.write_all(&block), async {
            let mut received = vec![0u8; block.len()];
            accepted.read_exact(&mut received).await.map(|_| received)
        });
        written.unwrap();
        assert_eq!(read.unwrap(), block);
        for (side, stream) in [("拨出的", &dialled), ("接进来的", &accepted)] {
            let mss = mss_of(stream);
            assert!(mss <= u32::from(DEFAULT) && mss >= u32::from(DEFAULT) - 40, "{side}连接的 MSS 是 {mss}，应该压在 {DEFAULT} 以内");
        }
    }

    #[tokio::test]
    async fn a_peer_that_sets_nothing_is_told_the_clamped_size_only_where_the_system_advertises_it() {
        // 连上来的一方什么都不设（像别的程序那样），它发过来的分段的上限就是本端通告的 MSS。
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let (dialled, accepted) = tokio::join!(TcpStream::connect(listener.local_addr().unwrap()), accept(&listener));
        let (dialled, (accepted, _)) = (dialled.unwrap(), accepted.unwrap());
        assert!(mss_of(&accepted) <= u32::from(DEFAULT), "本端发出去的分段在每个 Unix 上都压住了");
        let told = mss_of(&dialled);
        if ADVERTISED {
            assert!(told <= u32::from(DEFAULT), "对端的 MSS 是 {told}，应该按本端通告的压在 {DEFAULT} 以内");
        } else {
            // macOS：通告的 MSS 压不低，别的程序连上来照样按网卡的 MTU 发（见模块文档的"平台"）。这里确认 [`ADVERTISED`]
            // 说的是实话：哪天系统能通告了，这一句会失败，提醒去改。
            assert!(told > u32::from(DEFAULT), "对端的 MSS 是 {told}：这个系统其实通告了压低的 MSS，ADVERTISED 该改成 true");
        }
    }

    #[tokio::test]
    async fn a_listener_bound_by_the_system_default_does_not_clamp() {
        // 对照：不经这里建的 socket 在回环上的 MSS 远大于默认值，上面那个测试量到的确实是设上去的。
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (dialled, accepted) = tokio::join!(TcpStream::connect(listener.local_addr().unwrap()), listener.accept());
        let (dialled, (accepted, _)) = (dialled.unwrap(), accepted.unwrap());
        assert!(mss_of(&dialled) > 10_000 && mss_of(&accepted) > 10_000);
    }

    /// 这条连接的两头商定了用时间戳选项没有。
    #[cfg(target_os = "macos")]
    fn timestamps_of(stream: &TcpStream) -> bool {
        xnu::timestamps(stream).expect("应能读取 TCP_CONNECTION_INFO")
    }

    /// 同上，Linux 上读 `TCP_INFO`。
    #[cfg(target_os = "linux")]
    fn timestamps_of(stream: &TcpStream) -> bool {
        use std::os::fd::AsRawFd;

        /// `linux/tcp.h` 里的 `TCPI_OPT_TIMESTAMPS`。
        const TCPI_OPT_TIMESTAMPS: u8 = 1;
        let mut info = std::mem::MaybeUninit::<libc::tcp_info>::zeroed();
        let mut len = libc::socklen_t::try_from(size_of::<libc::tcp_info>()).expect("结构体的长度装得进 socklen_t");
        // SAFETY: 测试里读 `TCP_INFO`，指针和长度都指向栈上已清零的 `info`，内核最多写这么多。
        let result =
            unsafe { libc::getsockopt(stream.as_raw_fd(), libc::IPPROTO_TCP, libc::TCP_INFO, info.as_mut_ptr().cast(), &raw mut len) };
        assert_eq!(result, 0, "读 TCP_INFO 失败：{}", io::Error::last_os_error());
        // SAFETY: 结构体里全是整数，清零的就是合法的值；内核写了其中的前 `len` 个字节。
        unsafe { info.assume_init() }.tcpi_options & TCPI_OPT_TIMESTAMPS != 0
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_full_segment_with_its_options_is_exactly_the_clamped_size() {
        // 两个系统的 TCP_MAXSEG 在连上之后读出来的都是一个分段里数据的上限，每个分段还带着时间戳选项（12 字节）。
        // 数据加选项要正好是 DEFAULT，IP 包才是文档里说的 1400 字节（IPv6 1420）。macOS 上直接设成 DEFAULT 时
        // 整个分段大 12 字节：IPv6 下 1432 字节的包过不了 MTU 1420 的 WireGuard，压 MSS 就白压了。
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let (dialled, accepted) = tokio::join!(connect(listener.local_addr().unwrap()), accept(&listener));
        let (dialled, (accepted, _)) = (dialled.unwrap(), accepted.unwrap());
        for (side, stream) in [("拨出的", &dialled), ("接进来的", &accepted)] {
            let timestamps = timestamps_of(stream);
            // macOS 发布的内核总是提出用时间戳选项，两头都是它时一定商定了。这一句也确认读得出来：读成没有的话，
            // 下一句看不出设大了 12 字节。
            if cfg!(target_os = "macos") {
                assert!(timestamps, "{side}连接没有商定时间戳选项");
            }
            let options = if timestamps { 12 } else { 0 };
            assert_eq!(mss_of(stream) + options, u32::from(DEFAULT), "{side}连接一个满的分段里数据加选项的长度");
        }
    }
}
