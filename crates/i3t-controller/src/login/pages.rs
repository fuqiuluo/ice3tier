//! 浏览器里看到的几页：输入短码、核对并批准、结果、出错。没有脚本，样式写在页面里，外面什么都不引用。
//!
//! 按浏览器的 `Accept-Language` 用中文或者英文。设备给的名字、平台等等是别人填的，一律转义之后再放进页面。

use std::fmt::Write as _;

use i3t_model::admin::LoginState;
use i3t_model::login::{display_user_code, fingerprint};

use crate::controller::Choice;
use crate::store::{LoginIdentity, LoginRecord};

/// 页面的语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// 按 `Accept-Language` 挑：列在前面的、是中文或英文的那一种；都不是时用英文。
    #[must_use]
    pub fn from_header(header: Option<&str>) -> Self {
        let Some(header) = header else { return Self::En };
        for tag in header.split(',').map(|item| item.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()) {
            if tag == "zh" || tag.starts_with("zh-") {
                return Self::Zh;
            }
            if tag == "en" || tag.starts_with("en-") {
                return Self::En;
            }
        }
        Self::En
    }
}

struct Texts {
    lang: &'static str,
    title: &'static str,
    enter_code: &'static str,
    code: &'static str,
    next: &'static str,
    wrong_code: &'static str,
    too_many: &'static str,
    review: &'static str,
    review_hint: &'static str,
    device: &'static str,
    platform: &'static str,
    key: &'static str,
    client: &'static str,
    from: &'static str,
    you: &'static str,
    network: &'static str,
    /// 加进哪些分组：分组的名字（已经用逗号连好）。
    groups: fn(&str) -> String,
    approve: &'static str,
    deny: &'static str,
    approved: fn(&str, &str) -> String,
    denied: &'static str,
    back: &'static str,
    failed: &'static str,
    expired_session: &'static str,
    provider_down: &'static str,
    provider_refused: &'static str,
    not_finished: fn(&str) -> String,
    no_networks: fn(&str) -> String,
    forbidden: &'static str,
    missing_group: fn(&str) -> String,
    already_approved: &'static str,
    already_node: &'static str,
    settled: fn(LoginState) -> &'static str,
    internal: &'static str,
}

const ZH: Texts = Texts {
    lang: "zh-CN",
    title: "加入网络",
    enter_code: "输入设备上显示的短码。",
    code: "短码",
    next: "继续",
    wrong_code: "没有这个短码，或者它已经过期了。看一下设备上显示的短码，或者在设备上重新开始。",
    too_many: "试得太多了，过一会儿再试。",
    review: "批准这台设备加入网络？",
    review_hint: "只批准你自己正在添加的设备：确认短码和公钥指纹和设备上显示的一样。别人发来的链接不要批准。",
    device: "设备",
    platform: "平台",
    key: "公钥指纹",
    client: "程序",
    from: "申请来自",
    you: "你登录的是",
    network: "加入网络",
    groups: |groups| format!("分组：{groups}"),
    approve: "批准",
    deny: "拒绝",
    approved: |device, network| format!("已批准 {device} 加入网络 {network}。回到设备上，它会自己完成加入。"),
    denied: "已拒绝。这台设备不会加入网络。",
    back: "可以关掉这个页面了。",
    failed: "没有做成",
    expired_session: "这次登录已经失效了。回到设备上重新开始。",
    provider_down: "身份源暂时连不上，过一会儿再试。",
    provider_refused: "登录没有成功：身份源的回答验不过。回到设备上重新开始；一直这样的话请联系管理员。",
    not_finished: |error| format!("在身份源那边没有完成登录（{error}）。回到设备上重新开始。"),
    no_networks: |who| format!("{who} 没有往任何网络添加设备的权限。请联系网络管理员。"),
    forbidden: "你没有往这个网络添加设备的权限。",
    missing_group: |group| format!("规则里的分组 {group} 在这个网络里不存在，请联系网络管理员。"),
    already_approved: "这台设备已有一份有效的批准。请先完成或取消原来的申请。",
    already_node: "这台设备的公钥已在此控制器注册。离开网络只清除本机的入网信息。要在此控制器重新入网，请先让管理员删除原节点，再申请。",
    settled: |state| match state {
        LoginState::Joined => "这台设备已经加入网络。",
        LoginState::Withdrawn => "这个申请的授权已收回。",
        LoginState::Approved | LoginState::Issued => "这个申请已经批准了。",
        LoginState::Denied => "这个申请已经拒绝了。",
        LoginState::Cancelled => "这个申请已经取消了。",
        LoginState::Expired => "这个申请已经过期了。回到设备上重新开始。",
        LoginState::Pending | LoginState::Unknown => "这个申请已经不能处理了。",
    },
    internal: "controller 出了错，过一会儿再试。",
};

const EN: Texts = Texts {
    lang: "en",
    title: "Join a network",
    enter_code: "Enter the code shown on the device.",
    code: "Code",
    next: "Continue",
    wrong_code: "There is no such code, or it has expired. Check the code on the device, or start again there.",
    too_many: "Too many attempts. Try again later.",
    review: "Approve this device joining the network?",
    review_hint: "Only approve a device you are adding yourself: check that the code and key fingerprint match the ones on the device. Do not approve links someone sent you.",
    device: "Device",
    platform: "Platform",
    key: "Key fingerprint",
    client: "Program",
    from: "Request from",
    you: "Signed in as",
    network: "Network",
    groups: |groups| format!("groups: {groups}"),
    approve: "Approve",
    deny: "Deny",
    approved: |device, network| {
        format!("Approved {device} to join network {network}. Go back to the device; it finishes joining by itself.")
    },
    denied: "Denied. This device will not join the network.",
    back: "You can close this page now.",
    failed: "Not done",
    expired_session: "This sign-in has expired. Start again on the device.",
    provider_down: "The identity provider cannot be reached right now. Try again later.",
    provider_refused: "Sign-in failed: the identity provider's answer did not verify. Start again on the device; if it keeps happening, contact your administrator.",
    not_finished: |error| format!("Sign-in was not completed at the identity provider ({error}). Start again on the device."),
    no_networks: |who| format!("{who} may not add devices to any network. Contact your network administrator."),
    forbidden: "You may not add devices to this network.",
    missing_group: |group| {
        format!("The group {group} named in the rules does not exist in this network. Contact your network administrator.")
    },
    already_approved: "This device has an active approval. Complete or cancel the previous request first.",
    already_node: "This device’s public key is already registered on this controller. Leaving only clears local enrollment data. To rejoin through this controller, ask the administrator to remove the old node first.",
    settled: |state| match state {
        LoginState::Joined => "This device has joined the network.",
        LoginState::Withdrawn => "This approval has been withdrawn.",
        LoginState::Approved | LoginState::Issued => "This request has already been approved.",
        LoginState::Denied => "This request has already been denied.",
        LoginState::Cancelled => "This request has been cancelled.",
        LoginState::Expired => "This request has expired. Start again on the device.",
        LoginState::Pending | LoginState::Unknown => "This request can no longer be handled.",
    },
    internal: "The controller ran into an error. Try again later.",
};

const fn texts(lang: Lang) -> &'static Texts {
    match lang {
        Lang::Zh => &ZH,
        Lang::En => &EN,
    }
}

/// 放进 HTML 的文字：转义 `& < > " '`。
#[must_use]
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

const STYLE: &str = "body{font-family:system-ui,-apple-system,'Segoe UI',sans-serif;background:#f4f5f7;color:#1f2328;margin:0;padding:24px}\
main{max-width:460px;margin:48px auto;background:#fff;border:1px solid #d8dee4;border-radius:12px;padding:28px}\
h1{font-size:20px;margin:0 0 16px}p{line-height:1.5}.muted{color:#59636e;font-size:14px}\
.code{font-size:32px;font-weight:700;letter-spacing:2px;margin:8px 0 16px;font-family:ui-monospace,Menlo,monospace}\
dl{display:grid;grid-template-columns:auto 1fr;gap:6px 16px;font-size:14px;margin:0 0 16px}dt{color:#59636e}dd{margin:0;word-break:break-all}\
.warn{background:#fff8c5;border:1px solid #d4a72c;border-radius:8px;padding:10px 12px;font-size:14px}\
.error{background:#ffebe9;border:1px solid #ff8182;border-radius:8px;padding:10px 12px}\
label.net{display:block;border:1px solid #d8dee4;border-radius:8px;padding:10px 12px;margin:8px 0}\
input[type=text]{font-size:20px;padding:8px;width:100%;box-sizing:border-box;text-transform:uppercase;font-family:ui-monospace,Menlo,monospace}\
.buttons{display:flex;gap:12px;justify-content:flex-end;margin-top:20px}\
button{font-size:15px;padding:8px 18px;border-radius:8px;border:1px solid #d8dee4;background:#f6f8fa;cursor:pointer}\
button.primary{background:#1f883d;border-color:#1f883d;color:#fff}";

/// 一整页。`body` 已经转义好。
fn page(lang: Lang, body: &str) -> String {
    let t = texts(lang);
    format!(
        "<!doctype html><html lang=\"{}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{} · ice3tier</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>",
        t.lang,
        escape(t.title)
    )
}

/// 输入短码的一页。`error` 是要显示的一句话。
#[must_use]
pub fn enter_code(lang: Lang, action: &str, error: Option<&str>) -> String {
    let t = texts(lang);
    let mut body = format!("<h1>{}</h1>", escape(t.title));
    if let Some(error) = error {
        let _ = write!(body, "<p class=\"error\">{}</p>", escape(error));
    }
    let _ = write!(
        body,
        "<p>{}</p><form method=\"get\" action=\"{}\"><input type=\"text\" name=\"code\" aria-label=\"{}\" autocomplete=\"off\" \
         autocapitalize=\"characters\" spellcheck=\"false\" maxlength=\"16\" required autofocus>\
         <div class=\"buttons\"><button class=\"primary\" type=\"submit\">{}</button></div></form>",
        escape(t.enter_code),
        escape(action),
        escape(t.code),
        escape(t.next)
    );
    page(lang, &body)
}

/// 出错的一页。
#[must_use]
pub fn failure(lang: Lang, message: &str) -> String {
    let t = texts(lang);
    page(lang, &format!("<h1>{}</h1><p class=\"error\">{}</p>", escape(t.failed), escape(message)))
}

/// 核对、批准的一页。
#[must_use]
pub fn review(
    lang: Lang,
    action: &str,
    record: &LoginRecord,
    identity: &LoginIdentity,
    provider: &str,
    choices: &[Choice],
    csrf: &str,
) -> String {
    let t = texts(lang);
    let mut body = format!(
        "<h1>{}</h1><div class=\"code\">{}</div><dl><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd>",
        escape(t.review),
        escape(&display_user_code(&record.user_code)),
        escape(t.device),
        escape(&record.device),
        escape(t.platform),
        escape(&record.platform),
        escape(t.key),
        escape(&fingerprint(&record.public_key)),
    );
    if !record.client.is_empty() {
        let _ = write!(body, "<dt>{}</dt><dd>{}</dd>", escape(t.client), escape(&record.client));
    }
    if let Some(remote) = &record.remote {
        let _ = write!(body, "<dt>{}</dt><dd>{}</dd>", escape(t.from), escape(remote));
    }
    let _ = write!(
        body,
        "<dt>{}</dt><dd>{} ({})</dd></dl><p class=\"warn\">{}</p><form method=\"post\" action=\"{}\">\
         <input type=\"hidden\" name=\"csrf\" value=\"{}\">",
        escape(t.you),
        escape(identity.display()),
        escape(provider),
        escape(t.review_hint),
        escape(action),
        escape(csrf)
    );
    for (index, choice) in choices.iter().enumerate() {
        let groups = if choice.groups.is_empty() {
            String::new()
        } else {
            format!(" · {}", (t.groups)(&choice.groups.iter().map(|group| group.name.as_str()).collect::<Vec<_>>().join(", ")))
        };
        let _ = write!(
            body,
            "<label class=\"net\"><input type=\"radio\" name=\"network\" value=\"{}\"{}> {} <b>{}</b><span class=\"muted\">{}</span></label>",
            choice.network.0,
            if index == 0 { " checked" } else { "" },
            escape(t.network),
            escape(&choice.name),
            escape(&groups)
        );
    }
    let _ = write!(
        body,
        "<div class=\"buttons\"><button type=\"submit\" name=\"decision\" value=\"deny\">{}</button>\
         <button class=\"primary\" type=\"submit\" name=\"decision\" value=\"approve\">{}</button></div></form>",
        escape(t.deny),
        escape(t.approve)
    );
    page(lang, &body)
}

/// 批准了的一页。
#[must_use]
pub fn approved(lang: Lang, device: &str, network: &str) -> String {
    let t = texts(lang);
    page(
        lang,
        &format!("<h1>{}</h1><p>{}</p><p class=\"muted\">{}</p>", escape(t.title), escape(&(t.approved)(device, network)), escape(t.back)),
    )
}

/// 拒绝了的一页。
#[must_use]
pub fn denied(lang: Lang) -> String {
    let t = texts(lang);
    page(lang, &format!("<h1>{}</h1><p>{}</p><p class=\"muted\">{}</p>", escape(t.title), escape(t.denied), escape(t.back)))
}

/// 出错时的说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    WrongCode,
    TooMany,
    ExpiredSession,
    ProviderDown,
    ProviderRefused,
    NotFinished(String),
    NoNetworks(String),
    Forbidden,
    MissingGroup(String),
    AlreadyApproved,
    AlreadyNode,
    Settled(LoginState),
    Internal,
}

impl Said {
    #[must_use]
    pub fn text(&self, lang: Lang) -> String {
        let t = texts(lang);
        match self {
            Self::WrongCode => t.wrong_code.to_owned(),
            Self::TooMany => t.too_many.to_owned(),
            Self::ExpiredSession => t.expired_session.to_owned(),
            Self::ProviderDown => t.provider_down.to_owned(),
            Self::ProviderRefused => t.provider_refused.to_owned(),
            Self::NotFinished(error) => (t.not_finished)(error),
            Self::NoNetworks(who) => (t.no_networks)(who),
            Self::Forbidden => t.forbidden.to_owned(),
            Self::MissingGroup(group) => (t.missing_group)(group),
            Self::AlreadyApproved => t.already_approved.to_owned(),
            Self::AlreadyNode => t.already_node.to_owned(),
            Self::Settled(state) => (t.settled)(*state).to_owned(),
            Self::Internal => t.internal.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use i3t_model::admin::NetworkId;
    use i3t_proto::PublicKey;

    use super::*;

    #[test]
    fn the_language_follows_the_browser() {
        assert_eq!(Lang::from_header(Some("zh-CN,zh;q=0.9,en;q=0.8")), Lang::Zh);
        assert_eq!(Lang::from_header(Some("en-US,en;q=0.9,zh-CN;q=0.8")), Lang::En);
        assert_eq!(Lang::from_header(Some("ja,zh-TW;q=0.8")), Lang::Zh);
        assert_eq!(Lang::from_header(Some("fr")), Lang::En);
        assert_eq!(Lang::from_header(None), Lang::En);
    }

    #[test]
    fn what_the_device_says_about_itself_is_escaped() {
        let record = LoginRecord {
            id: 1,
            user_code: "BCDFGHJK".into(),
            device: "<script>alert(1)</script>".into(),
            platform: "\"onmouseover=x".into(),
            client: "'x'".into(),
            public_key: PublicKey::from_bytes([1; 32]),
            remote: Some("192.0.2.1".into()),
            created_at: 0,
            expires_at: 600,
            state: LoginState::Pending,
            decided_at: None,
            identity: None,
            network: None,
            network_name: None,
            token: None,
            target: None,
            issued_at: None,
            joined_at: None,
            ended_at: None,
        };
        let identity = LoginIdentity { subject: "<who>".into(), ..LoginIdentity::default() };
        let choices = [Choice {
            network: NetworkId(3),
            name: "<i>office</i>".into(),
            groups: vec![i3t_model::admin::GroupRef { id: i3t_model::admin::GroupId(1), name: "<u>".into(), builtin: false }],
        }];
        let html = review(Lang::Zh, "/login/review", &record, &identity, "<idp>", &choices, "tok\"en");
        for raw in ["<script>", "\"onmouseover", "'x'", "<who>", "<i>", "<u>", "<idp>", "tok\"en"] {
            assert!(!html.contains(raw), "{raw} 没转义：{html}");
        }
        assert!(html.contains("BCDF-GHJK") && html.contains("value=\"3\""));
        assert!(!approved(Lang::En, "<x>", "<y>").contains("<x>"));
    }
}
