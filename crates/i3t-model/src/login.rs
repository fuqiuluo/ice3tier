//! 浏览器授权入网：设备向自托管 controller 的入网地址申请加入，用户在浏览器里经 controller 配置的身份源登录、批准，
//! 设备领到一张绑定它公钥的注册令牌，再照常请 Core 用它加入网络（本机 RPC 的 `join`）。
//!
//! 入网地址是 controller 另开的一个精简入口（通常放在 HTTPS 反向代理后面），上面只有这里列出的路径，没有管理 API。
//! 设备一侧的接口都是 `POST`，请求和应答都是 JSON；路径接在入网地址后面，入网地址可以带路径前缀
//! （`https://example.com/ice3tier` 时申请是 `https://example.com/ice3tier/login/v1/start`）。
//!
//! 1. 设备 `POST` [`START`]，带上 [`Start`]（设备名、平台、Core 的公钥），得到 [`Started`]：给人核对的短码、浏览器要打开的
//!    网址，和只有这台设备知道的轮询秘密。
//! 2. 用户在浏览器里打开 [`Started::verification_uri_complete`]（或者在别的设备上打开 [`Started::verification_uri`]、
//!    手动输入短码），登录，核对短码、设备名、公钥指纹，选择网络，批准或者拒绝。
//! 3. 设备每隔 [`Started::interval`] 秒 `POST` 一次 [`POLL`]，轮询秘密放在 `Authorization: Bearer` 里，得到 [`Polled`]。
//!    批准之后拿到的注册令牌只认这台设备的公钥：换了公钥用不了，也不会把它用掉。回答丢了再问一次，拿到的是同一张令牌。
//! 4. 设备不等了（用户取消、换了地址）时 `POST` 一次 [`CANCEL`]，同样带着轮询秘密。
//!
//! 出错时应答是对应的 HTTP 状态码加上 [`Problem`]。轮询秘密和注册令牌只在请求头和应答体里出现，不进 URL。
//!
//! 兼容性和 crate 里别的约定一样：新增字段带默认值，接收方忽略不认识的字段；不认识的取值归为 `Unknown`。

use std::fmt;

use i3t_proto::PublicKey;
use serde::{Deserialize, Serialize};

/// 申请加入，请求体是 [`Start`]，应答是 [`Started`]。
pub const START: &str = "/login/v1/start";
/// 问申请的结果，应答是 [`Polled`]。
pub const POLL: &str = "/login/v1/poll";
/// 不等了：收回未用的令牌。应答的 state 是事务结束后的实际状态，旧版本只返回空对象。
pub const CANCEL: &str = "/login/v1/cancel";
/// 浏览器打开的页面：`?code=<短码>` 时直接去身份源登录，没有短码时让人输入。
pub const BROWSER: &str = "/login";

/// 设备名、平台、客户端名称最长多少字节。再长的 controller 拒绝。
pub const MAX_LABEL_LEN: usize = 64;

/// 从批准到注册共用的最长期限。身份声明先到期时 controller 提前结束授权。
pub const GRANT_SECS: u64 = 120;

/// 短码用的字母：没有元音（拼不出词）、没有容易看错的字符，大小写不分。见 RFC 8628 第 6.1 节。
pub const USER_CODE_ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
/// 短码有几个字母。写出来时中间加一个 `-`：`BCDF-GHJK`。
pub const USER_CODE_LEN: usize = 8;

/// 申请加入（[`START`] 的请求体）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    /// 设备名，给批准的人看。一般是主机名。
    pub device: String,
    /// 平台，写法和节点报给 controller 的一样：`macos-aarch64`。
    pub platform: String,
    /// Core 的公钥。领到的注册令牌只能由这把公钥用。
    pub public_key: PublicKey,
    /// 发申请的程序和它的版本，例如 `i3t/0.2.6`、`i3t-desktop/0.2.6`。只用来记录。
    #[serde(default)]
    pub client: String,
}

/// [`START`] 的应答。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    /// 只有这台设备知道的秘密：轮询、取消时放在 `Authorization: Bearer` 里。不能进日志、URL 和进程参数。
    pub poll_secret: String,
    /// 给人核对的短码，写法是 `BCDF-GHJK`。
    pub user_code: String,
    /// 浏览器打开它之后手动输入短码：在没有浏览器的设备上把它交给别的设备时用。
    pub verification_uri: String,
    /// 带着短码的网址，打开就去登录。
    pub verification_uri_complete: String,
    /// 申请多少秒之后过期。
    pub expires_in: u64,
    /// 至少隔多少秒轮询一次。
    pub interval: u64,
}

/// 轮询秘密不能进日志。
impl fmt::Debug for Started {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Started")
            .field("user_code", &self.user_code)
            .field("verification_uri_complete", &self.verification_uri_complete)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

/// [`POLL`] 的应答：申请现在怎么样了。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Polled {
    /// 还没有人批准。
    Pending,
    /// 问得太勤了：之后至少隔 `interval` 秒再问。
    SlowDown { interval: u64 },
    /// 批准了。`token` 是绑定这台设备公钥的注册令牌（和管理员生成的写法一样），交给 Core 的 `join`；
    /// `network` 是要加入的网络的名字。
    Approved { token: String, network: String },
    /// 浏览器里拒绝了，或者批准之后身份源里的权限被收回了。
    Denied,
    /// 等待批准或完成注册的期限已到。
    Expired,
    /// 设备自己取消了，或者管理员取消了。
    Cancelled,
    #[serde(other)]
    Unknown,
}

/// 注册令牌不能进日志。
impl fmt::Debug for Polled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => f.write_str("Pending"),
            Self::SlowDown { interval } => f.debug_struct("SlowDown").field("interval", interval).finish(),
            Self::Approved { network, .. } => f.debug_struct("Approved").field("network", network).finish_non_exhaustive(),
            Self::Denied => f.write_str("Denied"),
            Self::Expired => f.write_str("Expired"),
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Unknown => f.write_str("Unknown"),
        }
    }
}

/// 出错时的应答体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub code: ProblemCode,
    /// 给人看的说明（英文）。客户端按 `code` 用自己的语言说，这一句只作补充。
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    /// 请求不对：不是 JSON、缺字段、太长。
    BadRequest,
    /// 没有这个申请：轮询秘密不对，或者申请已经清掉了。
    NotFound,
    /// 申请太多了，过一会儿再试。
    TooMany,
    /// controller 自己出了错。
    Internal,
    #[serde(other)]
    Unknown,
}

/// 给人核对的公钥指纹：公钥文本的前 16 个字符，四个一组。批准页和设备上显示的是同一个，`i3t key` 打印的公钥
/// 也以它开头。
#[must_use]
pub fn fingerprint(key: &PublicKey) -> String {
    let text = key.to_string();
    let head: Vec<&str> = (0..4).map(|group| &text[group * 4..group * 4 + 4]).collect();
    head.join(" ")
}

/// 把人输入的短码整理成存储里的写法（8 个大写字母，没有 `-`）。大小写、空格、`-` 都不计较；字母不在
/// [`USER_CODE_ALPHABET`] 里、个数不对时不是短码。
#[must_use]
pub fn normalize_user_code(text: &str) -> Option<String> {
    let code: String = text.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    let valid = code.len() == USER_CODE_LEN && code.bytes().all(|byte| USER_CODE_ALPHABET.contains(&byte));
    valid.then_some(code)
}

/// 短码给人看的写法：中间加一个 `-`。`code` 是 [`normalize_user_code`] 整理过的。
#[must_use]
pub fn display_user_code(code: &str) -> String {
    match code.split_at_checked(USER_CODE_LEN / 2) {
        Some((head, tail)) if !tail.is_empty() => format!("{head}-{tail}"),
        _ => code.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn messages_are_written_as_the_module_says() {
        let key = PublicKey::from_bytes([7; 32]);
        let start =
            Start { device: "mac-mini".to_owned(), platform: "macos-aarch64".to_owned(), public_key: key, client: "i3t/0.2.6".to_owned() };
        assert_eq!(
            serde_json::to_value(&start).unwrap(),
            json!({ "device": "mac-mini", "platform": "macos-aarch64", "public_key": key.to_string(), "client": "i3t/0.2.6" })
        );
        let polled = Polled::Approved { token: "i3t-abc".to_owned(), network: "office".to_owned() };
        assert_eq!(serde_json::to_value(&polled).unwrap(), json!({ "status": "approved", "token": "i3t-abc", "network": "office" }));
        assert_eq!(serde_json::to_value(Polled::SlowDown { interval: 10 }).unwrap(), json!({ "status": "slow_down", "interval": 10 }));
        assert_eq!(serde_json::from_value::<Polled>(json!({ "status": "pending" })).unwrap(), Polled::Pending);
        assert_eq!(serde_json::from_value::<Polled>(json!({ "status": "on_fire", "extra": 1 })).unwrap(), Polled::Unknown);
        let problem: Problem = serde_json::from_value(json!({ "code": "rate_limited_forever" })).unwrap();
        assert_eq!(problem, Problem { code: ProblemCode::Unknown, message: String::new() });
    }

    #[test]
    fn secrets_stay_out_of_debug_output() {
        let started = Started {
            poll_secret: "poll-secret".to_owned(),
            user_code: "BCDF-GHJK".to_owned(),
            verification_uri: "https://join.example.com/login".to_owned(),
            verification_uri_complete: "https://join.example.com/login?code=BCDF-GHJK".to_owned(),
            expires_in: 600,
            interval: 5,
        };
        assert!(!format!("{started:?}").contains("poll-secret"));
        let approved = Polled::Approved { token: "i3t-secret-token".to_owned(), network: "office".to_owned() };
        let shown = format!("{approved:?}");
        assert!(!shown.contains("secret-token") && shown.contains("office"), "{shown}");
    }

    #[test]
    fn a_fingerprint_is_the_start_of_the_key_in_groups_of_four() {
        let key = PublicKey::from_bytes([0xa5; 32]);
        let text = key.to_string();
        let fingerprint = fingerprint(&key);
        assert_eq!(fingerprint.len(), 19);
        assert_eq!(fingerprint.replace(' ', ""), text[..16]);
    }

    #[test]
    fn user_codes_are_read_loosely_and_written_with_a_dash() {
        assert_eq!(normalize_user_code("bcdf-ghjk").as_deref(), Some("BCDFGHJK"));
        assert_eq!(normalize_user_code(" BCDF GHJK ").as_deref(), Some("BCDFGHJK"));
        for bad in ["", "BCDF-GHJ", "BCDF-GHJKL", "ABCD-GHJK", "BCDF-GHJ1", "ＢCDF-GHJK"] {
            assert_eq!(normalize_user_code(bad), None, "{bad}");
        }
        assert_eq!(display_user_code("BCDFGHJK"), "BCDF-GHJK");
    }
}
