//! 浏览器授权入网（#133）：controller 另开的一个精简入口。设备在上面申请加入，人在浏览器里经配置的身份源（OIDC）登录、
//! 核对、批准；设备领到一张只认它公钥的注册令牌，照常加入。默认不开：配置了 `--login-config`（[`LoginConfig`]）才监听。
//!
//! 入口上只有这些路径（都接在入网地址后面），没有管理 API、MCP 和 WebUI：
//!
//! - 设备：`POST /login/v1/start`、`/login/v1/poll`、`/login/v1/cancel`，JSON，见 [`i3t_model::login`]；
//! - 浏览器：`GET /login`（输入短码；`?code=` 时直接去身份源登录）、`GET /login/callback`（身份源回调）、
//!   `GET`/`POST /login/review`（核对、批准或拒绝）。
//!
//! 它是明文 HTTP，放在 HTTPS 反向代理后面；监听地址默认应该是回环或者内网。几处要紧的：
//!
//! - 登录：授权码流程加 PKCE（S256），`state` 一次有效，并且要回到发起登录的那个浏览器（Cookie 绑定）；ID Token 验签名、
//!   issuer、audience、有效期和 `nonce`（[`oidc`]）。以 `(iss, sub)` 认人。登录不给 controller 的任何管理权限。
//! - 授权：默认谁都不行，配置的规则（[`Policy`]）说谁能往哪个网络加设备、进哪些分组。批准、领取、注册都核对规则和确认范围。
//!   分组由规则定，设备改不了；批准页只列这个人有权加的网络，批准的表单带着一次性的令牌，只能从这里的页面提交。
//! - 配对：短码给人核对，设备凭只有它知道的轮询秘密拿结果（只在请求头里）。领到的令牌只认申请里的公钥，换了公钥用不了，
//!   也用不掉它。申请有有效期，申请数和输错短码的次数限速。
//! - 记录：批准、拒绝、取消、权限收回、发出令牌、节点加入都记在操作记录里，有设备、网络和批准的人；没有秘密。

pub mod config;
mod http;
pub mod oidc;
mod pages;
mod policy;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use config::{ConfigError, LoginConfig, OidcConfig};
pub(crate) use http::{Entry, router};
pub use policy::{Grant, Policy, Rule};

/// 身份源的回调。在身份源那里登记的回调地址是入网地址后面接它（[`LoginConfig::callback_url`]）。
pub const CALLBACK: &str = "/login/callback";
/// 登录之后核对、批准的那一页。
pub const REVIEW: &str = "/login/review";
