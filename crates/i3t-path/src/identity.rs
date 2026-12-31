//! 测量结果测的是哪条路。
//!
//! 每份证据都存在它的 [`Key`] 名下，读取时用现在的身份去找，对不上就当作没有。所以会话重建、直连重新验证、
//! 换网之后都不需要去清理旧证据，迟到的应答也只会写进没有人再读的记录。
//!
//! 还在等应答的探测也有身份：它是在哪个上联网络里发的，在发出时确定，一直带到应答或者超时被用掉（[`Sent`]）。
//! 换网之后才到的应答说的是以前的网络，超时也一样，都不算现在的测量。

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

/// 证据的身份：哪条路、经哪一次建立的连接、在哪个上联网络里测的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) path: PathId,
    pub(crate) link: LinkId,
    pub(crate) uplink: Uplink,
}
