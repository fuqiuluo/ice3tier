//! ice3tier 控制面的数据。
//!
//! 这里定义了共享的数据结构和不依赖运行环境的判断。controller 产生它们，节点消费它们，WebUI 和命令行通过管理 API 读写它们，
//! 所以这是几方共同遵守的约定。
//!
//! | 模块 | 内容 |
//! |---|---|
//! | [`netmap`] | 一个节点运行所需要的全部配置 |
//! | [`split`] | 分流表、组网目标识别和选路决策 |
//! | [`control`] | 节点和 controller 之间的消息 |
//! | [`admin`] | 管理 API 的数据结构 |
//! | [`local`] | 节点本机 RPC：正在运行的节点和本机的命令行、GUI 之间的消息 |
//! | [`login`] | 浏览器授权入网：设备和 controller 入网地址之间的消息 |
//! | [`update`] | 发布清单 |
//!
//! 兼容性约定：新增字段均带 `#[serde(default)]`，接收方忽略未知字段。
//! 这样节点和 controller 的版本可以不一样（节点更新是分批的）。

pub mod admin;
pub mod control;
pub mod internet;
pub mod local;
pub mod login;
pub mod netmap;
pub mod split;
pub mod update;

pub use netmap::Netmap;
