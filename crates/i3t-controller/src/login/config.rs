//! 浏览器授权入网的配置文件（`--login-config`，TOML）。写法见 `site/` 里的文档，例子在测试里。
//!
//! 启动时读一次，写得不对就不启动：入网的入口宁可不开，也不按一份看错了的规则放人进来。改了要重启 controller。

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use url::{Host, Url};

use super::policy::{Policy, Rule};

/// 读配置出的错。
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("读不了 {path}：{source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{path} 写得不对：{message}")]
    Parse { path: PathBuf, message: String },
    #[error("{0}")]
    Invalid(String),
}

/// 读好、核对过的配置。
#[derive(Clone)]
pub struct LoginConfig {
    /// 入网入口的监听地址。它是明文 HTTP，应该放在 HTTPS 的反向代理后面。
    pub listen: SocketAddr,
    /// 设备上填的入网地址，也是浏览器打开的地址（没有末尾的 `/`）。身份源的回调地址是它后面接 `/login/callback`。
    pub public_url: String,
    /// 反向代理对外的登录路径，设置和删除流程 Cookie 时必须相同。
    pub(super) cookie_path: String,
    /// 这些地址连进来的请求按 `X-Forwarded-For` 里最后一个地址算来源（反向代理）。
    pub trusted_proxies: Vec<IpAddr>,
    pub oidc: OidcConfig,
    pub policy: Policy,
}

impl fmt::Debug for LoginConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginConfig")
            .field("listen", &self.listen)
            .field("public_url", &self.public_url)
            .field("oidc", &self.oidc)
            .field("rules", &self.policy.rules.len())
            .finish_non_exhaustive()
    }
}

/// 身份源（OIDC 提供方）。
#[derive(Clone)]
pub struct OidcConfig {
    /// 固定的 issuer：发现文档、ID Token 里的 `iss` 都要和它一字不差。
    pub issuer: String,
    pub client_id: String,
    /// 没有时是公开客户端，只靠 PKCE。
    pub client_secret: Option<String>,
    /// 要的 scope，总有 `openid`。
    pub scopes: Vec<String>,
    /// 身份源用自己的 CA 时，只信这些证书（PEM）。
    pub ca_pem: Option<Vec<u8>>,
    /// 登录页上给人看的身份源名字。
    pub name: String,
}

/// 客户端密钥不能进日志。
impl fmt::Debug for OidcConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcConfig")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("scopes", &self.scopes)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    listen: SocketAddr,
    public_url: String,
    #[serde(default)]
    trusted_proxies: Vec<IpAddr>,
    oidc: OidcFile,
    #[serde(default)]
    allow: Vec<AllowFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OidcFile {
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    client_secret_file: Option<PathBuf>,
    scopes: Option<Vec<String>>,
    ca_file: Option<PathBuf>,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowFile {
    network: String,
    #[serde(default)]
    groups: Vec<String>,
    #[serde(default)]
    subjects: Vec<String>,
    #[serde(default)]
    emails: Vec<String>,
    #[serde(default)]
    email_domains: Vec<String>,
    #[serde(default)]
    claim_groups: Vec<String>,
}

/// 不写 `scopes` 时要的：邮箱和名字，用来比对规则、给人看。
const DEFAULT_SCOPES: [&str; 2] = ["email", "profile"];

impl LoginConfig {
    /// 读配置文件。里面的相对路径（`client_secret_file`、`ca_file`）相对这个文件所在的目录。
    ///
    /// # Errors
    ///
    /// 读不了、不是合法的 TOML，或者写得不对（见 [`LoginConfig::parse`]）。
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read { path: path.to_owned(), source })?;
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        Self::parse(&text, base).map_err(|error| match error {
            ConfigError::Parse { message, .. } => ConfigError::Parse { path: path.to_owned(), message },
            other => other,
        })
    }

    /// 读配置的文字。相对路径相对 `base`。
    ///
    /// # Errors
    ///
    /// 不是合法的 TOML、有不认识的项，入网地址、issuer 不是 HTTPS（回环地址上的 HTTP 除外），客户端密钥写了两份、
    /// 读不了，CA 文件里没有证书，没有规则，或者有规则没说网络、没说哪些人。
    pub fn parse(text: &str, base: &Path) -> Result<Self, ConfigError> {
        let file: File = toml::from_str(text).map_err(|error| parse_error(text, &error))?;
        let public_url = web_address(&file.public_url, "public_url")?;
        if public_url.path().contains(';') {
            return Err(invalid("public_url 路径里的分号请编码为 %3B，避免拆分 Cookie 属性"));
        }
        let cookie_path = format!("{}{}", public_url.path().trim_end_matches('/'), i3t_model::login::BROWSER);
        let public_url = public_url.as_str().trim_end_matches('/').to_owned();
        let issuer = file.oidc.issuer.trim().to_owned();
        web_address(&issuer, "oidc.issuer")?;
        if file.oidc.client_id.trim().is_empty() {
            return Err(invalid("oidc.client_id 不能是空的"));
        }
        let client_secret = match (file.oidc.client_secret, file.oidc.client_secret_file) {
            (Some(_), Some(_)) => return Err(invalid("oidc.client_secret 和 oidc.client_secret_file 只能写一个")),
            (Some(secret), None) => {
                let secret = secret.trim().to_owned();
                if secret.is_empty() {
                    return Err(invalid("oidc.client_secret 不能是空的"));
                }
                Some(secret)
            }
            (None, Some(file)) => {
                let path = base.join(file);
                let secret = std::fs::read_to_string(&path).map_err(|source| ConfigError::Read { path: path.clone(), source })?;
                let secret = secret.trim().to_owned();
                if secret.is_empty() {
                    return Err(invalid(format!("oidc.client_secret_file（{}）是空的", path.display())));
                }
                Some(secret)
            }
            (None, None) => None,
        };
        let mut scopes = vec!["openid".to_owned()];
        let wanted = file.oidc.scopes.unwrap_or_else(|| DEFAULT_SCOPES.iter().map(|scope| (*scope).to_owned()).collect());
        for scope in wanted {
            let scope = scope.trim().to_owned();
            if scope.is_empty() || scope.contains(char::is_whitespace) {
                return Err(invalid(format!("oidc.scopes 里的 {scope:?} 不是一个 scope")));
            }
            if !scopes.contains(&scope) {
                scopes.push(scope);
            }
        }
        let ca_pem = match file.oidc.ca_file {
            Some(file) => {
                let path = base.join(file);
                let pem = std::fs::read(&path).map_err(|source| ConfigError::Read { path: path.clone(), source })?;
                let certificates = ureq::tls::parse_pem(&pem).filter(|item| matches!(item, Ok(ureq::tls::PemItem::Certificate(_)))).count();
                if certificates == 0 {
                    return Err(invalid(format!("oidc.ca_file（{}）里没有证书", path.display())));
                }
                Some(pem)
            }
            None => None,
        };
        let name = file.oidc.name.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| host_of(&issuer));
        let oidc =
            OidcConfig { issuer: issuer.clone(), client_id: file.oidc.client_id.trim().to_owned(), client_secret, scopes, ca_pem, name };

        if file.allow.is_empty() {
            return Err(invalid("没有 [[allow]] 规则：谁都加不了设备。至少写一条"));
        }
        let mut rules = Vec::new();
        for (index, allow) in file.allow.into_iter().enumerate() {
            let rule = Rule {
                network: allow.network.trim().to_owned(),
                groups: allow.groups.iter().map(|group| group.trim().to_owned()).collect::<BTreeSet<_>>().into_iter().collect(),
                subjects: allow.subjects.into_iter().collect(),
                emails: allow.emails.iter().map(|email| email.trim().to_ascii_lowercase()).collect(),
                email_domains: allow
                    .email_domains
                    .iter()
                    .map(|domain| domain.trim().trim_start_matches('@').to_ascii_lowercase())
                    .collect(),
                claim_groups: allow.claim_groups.into_iter().collect(),
            };
            if rule.network.is_empty() {
                return Err(invalid(format!("第 {} 条 [[allow]] 没有写 network", index + 1)));
            }
            if !rule.names_someone() {
                return Err(invalid(format!(
                    "第 {} 条 [[allow]]（网络 {}）没有说哪些人可以：subjects、emails、email_domains、claim_groups 至少写一项",
                    index + 1,
                    rule.network
                )));
            }
            if rule.groups.iter().chain(&rule.emails).chain(&rule.email_domains).any(String::is_empty)
                || rule.subjects.iter().chain(&rule.claim_groups).any(|name| name.trim().is_empty())
            {
                return Err(invalid(format!("第 {} 条 [[allow]] 里有空的名字", index + 1)));
            }
            rules.push(rule);
        }
        Ok(Self {
            listen: file.listen,
            public_url,
            cookie_path,
            trusted_proxies: file.trusted_proxies,
            oidc,
            policy: Policy { issuer, rules },
        })
    }

    /// 身份源的回调地址：入网地址后面接 `/login/callback`。要在身份源那里登记它。
    #[must_use]
    pub fn callback_url(&self) -> String {
        format!("{}{}", self.public_url, super::CALLBACK)
    }

    /// 入网地址是 HTTPS：浏览器的 Cookie 要带 `Secure`。
    #[must_use]
    pub fn secure(&self) -> bool {
        self.public_url.starts_with("https://")
    }
}

fn invalid(message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(message.into())
}

/// TOML 的 Display 和错误链会带上原始行，message 里也可能有值。只保留位置和固定的错误类别。
fn parse_error(text: &str, error: &toml::de::Error) -> ConfigError {
    let kind = ["unknown field", "missing field", "duplicate field", "duplicate key", "invalid type"]
        .into_iter()
        .find(|prefix| error.message().starts_with(prefix))
        .unwrap_or("invalid TOML");
    let message = match error.span().and_then(|span| text.get(..span.start)) {
        Some(before) => {
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
            format!("第 {line} 行第 {column} 列（{kind}）")
        }
        None => kind.to_owned(),
    };
    ConfigError::Parse { path: "登录配置".into(), message }
}

/// 一个 HTTPS 地址（回环地址上的 HTTP 也行，给本机试用和测试），没有用户名密码、查询参数。
fn web_address(text: &str, field: &str) -> Result<Url, ConfigError> {
    let url = Url::parse(text.trim()).map_err(|error| invalid(format!("{field} 不是一个网址：{error}")))?;
    let loopback = match url.host() {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => return Err(invalid(format!("{field} 里没有主机"))),
    };
    if !(url.scheme() == "https" || url.scheme() == "http" && loopback) {
        return Err(invalid(format!("{field} 要用 https://（只有回环地址可以用 http://）")));
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(format!("{field} 里不能有用户名、密码、查询参数和 #")));
    }
    Ok(url)
}

/// 网址里的主机，给人看身份源是哪一个。
fn host_of(address: &str) -> String {
    Url::parse(address).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_else(|| address.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
listen = "127.0.0.1:20333"
public_url = "https://join.example.com/"
trusted_proxies = ["127.0.0.1"]

[oidc]
issuer = "https://accounts.example.com"
client_id = "ice3tier"
client_secret = " s3cret "
scopes = ["email", "groups"]

[[allow]]
network = "office"
groups = ["laptops", "laptops"]
email_domains = ["@Example.com"]

[[allow]]
network = "lab"
emails = ["Alice@Example.com"]
"#;

    #[test]
    fn the_documented_example_reads() {
        let config = LoginConfig::parse(EXAMPLE, Path::new(".")).unwrap();
        assert_eq!(config.listen, "127.0.0.1:20333".parse().unwrap());
        assert_eq!(config.public_url, "https://join.example.com");
        assert_eq!(config.cookie_path, "/login");
        assert_eq!(config.callback_url(), "https://join.example.com/login/callback");
        assert!(config.secure());
        assert_eq!(config.oidc.client_secret.as_deref(), Some("s3cret"));
        assert_eq!(config.oidc.scopes, ["openid", "email", "groups"]);
        assert_eq!(config.oidc.name, "accounts.example.com");
        assert_eq!(config.policy.issuer, "https://accounts.example.com");
        assert_eq!(config.policy.rules[0].groups, ["laptops"]);
        assert!(config.policy.rules[0].email_domains.contains("example.com"));
        assert!(config.policy.rules[1].emails.contains("alice@example.com"));
        assert!(!format!("{config:?}").contains("s3cret"), "客户端密钥不进日志");
    }

    #[test]
    fn a_secret_file_is_read_next_to_the_config() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("secret"), "from-file\n").unwrap();
        let text = EXAMPLE.replace(r#"client_secret = " s3cret ""#, r#"client_secret_file = "secret""#);
        let path = dir.path().join("login.toml");
        std::fs::write(&path, text).unwrap();
        let config = LoginConfig::load(&path).unwrap();
        assert_eq!(config.oidc.client_secret.as_deref(), Some("from-file"));
    }

    #[test]
    fn parse_errors_keep_the_location_but_no_source_text_or_field_values() {
        for bad in ["client_secret = \"s3cret", "client_secret = [\"s3cret\"]", "s3cret = 1"] {
            let text = EXAMPLE.replace(r#"client_secret = " s3cret ""#, bad);
            let error = LoginConfig::parse(&text, Path::new(".")).unwrap_err();
            assert!(error.to_string().contains("第 9 行"), "{error}");
            assert!(!format!("{error} {error:?}").contains("s3cret"));
            assert!(std::error::Error::source(&error).is_none());
        }
    }

    #[test]
    fn cookie_path_follows_the_external_login_prefix() {
        let text = EXAMPLE.replace("https://join.example.com/", "https://join.example.com/team/ice3tier/");
        let config = LoginConfig::parse(&text, Path::new(".")).unwrap();
        assert_eq!(config.cookie_path, "/team/ice3tier/login");
        assert_eq!(config.callback_url(), "https://join.example.com/team/ice3tier/login/callback");
    }

    #[test]
    fn mistakes_stop_the_controller_from_starting() {
        let cases = [
            (EXAMPLE.replace("https://join.example.com/", "http://join.example.com"), "public_url"),
            (EXAMPLE.replace("https://join.example.com/", "https://join.example.com/?x=1"), "public_url"),
            (EXAMPLE.replace("https://join.example.com/", "https://join.example.com/path;extra"), "public_url"),
            (EXAMPLE.replace("https://accounts.example.com", "http://accounts.example.com"), "oidc.issuer"),
            (EXAMPLE.replace(r#"client_id = "ice3tier""#, r#"client_id = " ""#), "client_id"),
            (EXAMPLE.replace(r#"client_secret = " s3cret ""#, "client_secret = \"a\"\nclient_secret_file = \"b\""), "只能写一个"),
            (EXAMPLE.replace(r#"client_secret = " s3cret ""#, r#"client_secret = """#), "oidc.client_secret"),
            (EXAMPLE.replace(r#"client_secret = " s3cret ""#, r#"client_secret = "   ""#), "oidc.client_secret"),
            (EXAMPLE.replace(r#"emails = ["Alice@Example.com"]"#, ""), "没有说哪些人可以"),
            (EXAMPLE.replace(r#"emails = ["Alice@Example.com"]"#, r#"subjects = [""]"#), "有空的名字"),
            (EXAMPLE.replace(r#"emails = ["Alice@Example.com"]"#, r#"subjects = ["   "]"#), "有空的名字"),
            (EXAMPLE.replace(r#"emails = ["Alice@Example.com"]"#, r#"claim_groups = [""]"#), "有空的名字"),
            (EXAMPLE.replace(r#"emails = ["Alice@Example.com"]"#, r#"claim_groups = [" \t "]"#), "有空的名字"),
            (EXAMPLE.replace(r#"network = "lab""#, r#"network = """#), "没有写 network"),
            (EXAMPLE.replace(r#"scopes = ["email", "groups"]"#, r#"scopes = ["email groups"]"#), "scope"),
            (EXAMPLE.replace("[[allow]]", "[[allows]]"), "unknown field"),
            (EXAMPLE.split("[[allow]]").next().unwrap().to_owned(), "没有 [[allow]]"),
        ];
        for (text, expected) in cases {
            let error = LoginConfig::parse(&text, Path::new(".")).unwrap_err().to_string();
            assert!(error.contains(expected), "{expected}：{error}");
        }
    }

    #[test]
    fn a_blank_secret_file_is_rejected_and_omitting_both_makes_a_public_client() {
        let dir = tempfile::tempdir().unwrap();
        for blank in ["", "  \n\t "] {
            std::fs::write(dir.path().join("empty"), blank).unwrap();
            let text = EXAMPLE.replace(r#"client_secret = " s3cret ""#, r#"client_secret_file = "empty""#);
            let error = LoginConfig::parse(&text, dir.path()).unwrap_err().to_string();
            assert!(error.contains("oidc.client_secret_file"), "{error}");
        }
        let public = EXAMPLE.replace("client_secret = \" s3cret \"\n", "");
        let config = LoginConfig::parse(&public, Path::new(".")).unwrap();
        assert_eq!(config.oidc.client_secret, None);
    }

    #[test]
    fn loopback_http_is_allowed_for_trying_it_out() {
        let text = EXAMPLE
            .replace("https://join.example.com/", "http://127.0.0.1:20333")
            .replace("https://accounts.example.com", "http://localhost:8080/realms/test");
        let config = LoginConfig::parse(&text, Path::new(".")).unwrap();
        assert!(!config.secure());
        assert_eq!(config.oidc.issuer, "http://localhost:8080/realms/test");
    }
}
