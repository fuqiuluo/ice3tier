//! 操作记录里的操作名（[`LogEntry::action`](super::LogEntry::action)）：controller 记的时候写它，`i3tctl` 照它把记录写成一句话。
//!
//! 名字已经写进了数据库，也是管理 API 的一部分（`GET /log` 的 `action` 可以按它的前缀筛），不能改。
//! 早期版本记录过、现已不再写入的操作名也保留在此，以便兼容解析历史记录。

/// 生成了新的管理令牌。
pub const ADMIN_TOKEN: &str = "admin.token";

/// 签发了一个 MCP 令牌。
pub const MCP_TOKEN_CREATE: &str = "mcp.token.create";
/// 撤销了一个 MCP 令牌。
pub const MCP_TOKEN_REVOKE: &str = "mcp.token.revoke";
/// controller 换了签 MCP 令牌的密钥，原来签的全部作废。
pub const MCP_KEY_ROTATE: &str = "mcp.key.rotate";

pub const NETWORK_CREATE: &str = "network.create";
pub const NETWORK_UPDATE: &str = "network.update";
pub const NETWORK_DELETE: &str = "network.delete";
/// 有节点确认过的公司出口授权不在 controller 的签发记录里（数据库多半恢复到了旧的备份），这个网络的出口授权停发。
pub const NETWORK_EXIT_HOLD: &str = "network.exit.hold";
/// 管理员核对之后确认，出口授权照当前的配置重新下发。
pub const NETWORK_EXIT_CONFIRM: &str = "network.exit.confirm";
pub const NETWORK_SPLIT_ROUTES_UPDATE: &str = "network.split_routes.update";

pub const NODE_ENROLL: &str = "node.enroll";
pub const NODE_UPDATE: &str = "node.update";
pub const NODE_DELETE: &str = "node.delete";
/// 一个节点接替了另一个（换机器、重装）。
pub const NODE_SUCCEED: &str = "node.succeed";
pub const NODE_RELAY_ENABLE: &str = "node.relay.enable";
pub const NODE_RELAY_DISABLE: &str = "node.relay.disable";
/// 节点不再声明自己能当中继，controller 随之把它关掉。
pub const NODE_RELAY_WITHDRAWN: &str = "node.relay.withdrawn";
pub const NODE_EXIT_ENABLE: &str = "node.exit.enable";
pub const NODE_EXIT_DISABLE: &str = "node.exit.disable";
/// 节点不再声明自己能当出口，controller 随之把它关掉。
pub const NODE_EXIT_WITHDRAWN: &str = "node.exit.withdrawn";

pub const TOKEN_CREATE: &str = "token.create";
pub const TOKEN_DELETE: &str = "token.delete";

/// 浏览器授权入网：有人在浏览器里批准了一台设备加入网络。
pub const LOGIN_APPROVE: &str = "login.approve";
/// 浏览器授权入网：有人在浏览器里拒绝了一台设备。
pub const LOGIN_DENY: &str = "login.deny";
/// 浏览器授权入网：管理员取消了一个申请。
pub const LOGIN_CANCEL: &str = "login.cancel";
/// 浏览器授权入网：批准之后、设备来领令牌时，批准的人已经没有这个网络的权限了，申请作废。
pub const LOGIN_WITHDRAWN: &str = "login.withdrawn";

pub const RULE_CREATE: &str = "rule.create";
pub const RULE_UPDATE: &str = "rule.update";
pub const RULE_DELETE: &str = "rule.delete";

pub const GROUP_CREATE: &str = "group.create";
pub const GROUP_RENAME: &str = "group.rename";
pub const GROUP_DELETE: &str = "group.delete";
/// 分组里加了、去掉了节点。
pub const GROUP_MEMBERS: &str = "group.members";

pub const PROXY_CREATE: &str = "proxy.create";
pub const PROXY_UPDATE: &str = "proxy.update";
pub const PROXY_DELETE: &str = "proxy.delete";

pub const FORWARD_CREATE: &str = "forward.create";
pub const FORWARD_UPDATE: &str = "forward.update";
pub const FORWARD_DELETE: &str = "forward.delete";

pub const PAIR_SET: &str = "pair.set";
pub const PAIR_DELETE: &str = "pair.delete";

pub const UPDATE_SETTINGS: &str = "update.settings";
/// 发布源上有了新版本。
pub const UPDATE_RELEASE: &str = "update.release";
/// 节点更新到某个版本失败，这个版本的自动更新停了下来。
pub const UPDATE_PAUSE: &str = "update.pause";
/// 节点报告某个版本不能用。
pub const UPDATE_FAILURE: &str = "update.failure";
pub const UPDATE_RESUME: &str = "update.resume";
pub const UPDATE_FORCE: &str = "update.force";
pub const UPDATE_FORCE_ALL: &str = "update.force_all";

/// 下载并装上了城市级地址库。
pub const GEO_INSTALL: &str = "geo.install";
/// 删掉了城市级地址库。
pub const GEO_REMOVE: &str = "geo.remove";

pub const TEST_START: &str = "test.start";
pub const TEST_CANCEL: &str = "test.cancel";
pub const TEST_MATRIX: &str = "test.matrix";
pub const TEST_MATRIX_CANCEL: &str = "test.matrix.cancel";

/// 以前的版本记过的：节点不再声明能做端口转发的目标，它的端口转发随之停用。
pub const NODE_FORWARD_WITHDRAWN: &str = "node.forward.withdrawn";
/// 以前的版本记过的：代理的登录凭据（0.1.15 起代理自己带密码）。
pub const CREDENTIAL_CREATE: &str = "credential.create";
pub const CREDENTIAL_UPDATE: &str = "credential.update";
pub const CREDENTIAL_REVOKE: &str = "credential.revoke";
pub const CREDENTIAL_DELETE: &str = "credential.delete";
pub const CREDENTIAL_EXHAUSTED: &str = "credential.exhausted";
/// 以前的版本记过的：监听（0.1.15 起是代理）。
pub const LISTENER_CREATE: &str = "listener.create";
pub const LISTENER_UPDATE: &str = "listener.update";
pub const LISTENER_DELETE: &str = "listener.delete";
