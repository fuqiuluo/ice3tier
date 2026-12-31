//! 测量结果测的是哪条路。
//!
//! 每份证据都存在它的 [`Key`] 名下，读取时用现在的身份去找，对不上就当作没有。所以会话重建、直连重新验证、
//! 换网之后都不需要去清理旧证据，迟到的应答也只会写进没有人再读的记录。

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

/// 证据的身份：哪条路、经哪一次建立的连接、在哪个上联网络里测的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) path: PathId,
    pub(crate) link: LinkId,
    pub(crate) uplink: Uplink,
}
