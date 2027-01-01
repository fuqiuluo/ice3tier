//! 测量结果说的是哪条路、哪一段没有中断过的时间。
//!
//! 一份测量只在两件事都没变时才说明现在的情况：还是那条路（[`Key`]），而且那条路从开始测到现在没有中断过（[`Generation`]）。
//! 两样合起来是证据的身份（[`Basis`]）：开始测的时候定下来，一直带到结果被用掉；写进账本、从账本里读，都要和现在的身份完全一样。
//! 所以会话重建、直连重新验证、换网、骨干断过又恢复，都不需要谁去清理旧证据，迟到的结果也写不进新的身份名下。
//!
//! 限制（退避、暂停）不是证据，只按 [`Key`] 记。证据作废多少次，该等的照样等完。
//!
//! 还在等应答的探测也有身份：它是在哪个上联网络里发的，在发出时确定，一直带到应答或者超时被用掉（[`Sent`]）。
//! 换网之后才到的应答说的是以前的网络，超时也一样，都不算现在的测量。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::RelaySessionId;
use crate::routing::PathId;

/// 首跳连接的编号。每次握手成功、直连验证通过、本机会话重建都是新的编号，不会重复使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LinkId {
    /// 第几次验证通过的直连。
    Direct(u64),
    /// 对端在本节点自己的 relay 上的会话。
    Local(RelaySessionId),
    /// 到首个 relay 的 UDP 会话或 TCP 连接，两种共用一套编号。
    Remote(u64),
}

/// 本机上联网络的编号。只有 [`uplink`](crate::control) 判断什么时候换，别处只拿来比较。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct Uplink(pub(crate) u64);

/// 发出去的一个探测：什么时候、在哪个上联网络里发的。由 [`Estimate::stamp`](crate::estimate::Estimate::stamp) 或者
/// 自己记着上联网络的一方在发出时填好，之后不改。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sent {
    pub(crate) at: Instant,
    pub(crate) uplink: Uplink,
}

impl Sent {
    /// 发出多久了。
    pub(crate) fn waited(self, now: Instant) -> Duration {
        now.saturating_duration_since(self.at)
    }
}

/// 哪条路、经哪一次建立的连接、在哪个上联网络里。首跳之后发生的事它看不出来，见 [`Generation`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) path: PathId,
    pub(crate) link: LinkId,
    pub(crate) uplink: Uplink,
}

/// 第几次中断。每知道一次中断就取一个新的，越晚的越大；一次也没有中断过的是零。
///
/// 一条路可能在好几个地方中断（几段骨干、几个 relay、对端的挂靠），各处各记各的，这条路的就是其中最大的那个。
/// 编号全进程共用，所以不同地方记下来的可以直接比先后。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) struct Generation(u64);

impl Generation {
    /// 刚知道一次中断。
    pub(crate) fn next() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// 一条路没有中断过的一段时间：首跳连接没有换，后面的每一段骨干、每个 relay、对端的挂靠从 `since` 起也没有断过。
///
/// 只看这条路本身的事，不看测量的结果：一次采样没有应答，证据要作废，连续观察不必从头来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Line {
    pub(crate) key: Key,
    pub(crate) since: Generation,
}

/// 证据的身份：哪条路，和证据从第几代起重新算。这条路中断过，或者以前的证据被作废过，都是新的一代。
///
/// 只由账本（`Ledger::basis`）给出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Basis {
    pub(crate) key: Key,
    pub(crate) generation: Generation,
}
