//! 浏览器授权入网，经真的 HTTP 走一遍：设备一侧用真的客户端（`i3t-login`），浏览器是这里的一个小客户端（跟着重定向、
//! 带着 Cookie），身份源是 `i3t_controller::login::testing::FakeIdp`，最后节点拿着领到的令牌经真的 TLS 注册。

// clippy.toml 里的 allow-unwrap-in-tests 只认 `#[test]` 函数本身，认不出这里的辅助函数。
#![allow(clippy::unwrap_used, reason = "整个文件都是测试代码，出错就该直接失败")]

mod common;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use common::{Node, Running, fast_timing};
use i3t_controller::Controller;
use i3t_controller::login::LoginConfig;
use i3t_controller::login::testing::{FakeIdp, FakeUser, Tamper};
use i3t_controller::store::Store;
use i3t_controller::webui::WebUi;
use i3t_crypto::NodeKey;
use i3t_login::{CancelOutcome, Device, JoinUrl, Outcome, Request};
use i3t_model::admin::{LoginState, NetworkId};
use i3t_model::control::EnrollToken;
use i3t_model::login::{CANCEL, POLL, Polled, Start, fingerprint};

const ALLOW: &str = "[[allow]]\nnetwork = \"office\"\ngroups = [\"laptops\"]\nemails = [\"alice@example.com\"]\n";

struct Setup {
    running: Running,
    idp: FakeIdp,
    url: JoinUrl,
    office: NetworkId,
}

/// 一个开着入网入口的 controller，有 office 网络和 laptops 分组；身份源里登录的是 alice。`extra` 接在配置文件的最前面。
async fn setup_with(extra: &str) -> Setup {
    let idp = FakeIdp::start();
    idp.sign_in_as(Some(FakeUser::verified("alice-1", "alice@example.com")));
    let listen = free_addr();
    let text = format!("{extra}{}", idp.config_text(listen, ALLOW));
    let config = LoginConfig::parse(&text, Path::new(".")).unwrap();
    let controller =
        Controller::new(Store::temporary(), NodeKey::generate().unwrap(), "ctl.example.com:20331".to_owned(), fast_timing()).unwrap();
    let running = Running::serve_with(controller, WebUi::NotIncluded, Some(config)).await;
    assert_eq!(running.login_addr, Some(listen));
    let office = running.network("office").id;
    running.group(office, "laptops");
    let url = JoinUrl::parse(&format!("http://{listen}")).unwrap();
    Setup { running, idp, url, office }
}

async fn setup() -> Setup {
    setup_with("").await
}

fn free_addr() -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap()
}

/// 在阻塞线程上做（ureq 是同步的）。
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}

fn device(node: &Node) -> Device {
    Device {
        name: "mac-mini".to_owned(),
        platform: "macos-aarch64".to_owned(),
        public_key: node.key.public(),
        client: "i3t/test".to_owned(),
    }
}

async fn start(setup: &Setup, node: &Node) -> Request {
    let (url, device) = (setup.url.clone(), device(node));
    blocking(move || Request::start(&url, &device)).await.unwrap()
}

/// 浏览器打开一页之后看到的。
#[derive(Debug)]
struct Page {
    status: u16,
    location: Option<String>,
    headers: Vec<(String, String)>,
    body: String,
}

impl Page {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    /// 表单里 `name` 那一项的值（第一个）。
    fn field(&self, name: &str) -> Option<String> {
        let marker = format!("name=\"{name}\" value=\"");
        let start = self.body.find(&marker)? + marker.len();
        Some(self.body[start..].split('"').next()?.to_owned())
    }
}

/// 一个很小的浏览器：不自动跟随重定向，入网地址的 Cookie 只发给入网地址。
#[derive(Clone)]
struct Browser {
    agent: ureq::Agent,
    base: String,
    cookies: BTreeMap<String, String>,
}

impl Browser {
    fn new(base: &JoinUrl) -> Self {
        let agent = ureq::Agent::config_builder().max_redirects(0).http_status_as_error(false).build().new_agent();
        Self { agent, base: base.to_string(), cookies: BTreeMap::new() }
    }

    fn cookies(&self) -> String {
        self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("; ")
    }

    fn read(&mut self, mut response: ureq::http::Response<ureq::Body>) -> Page {
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| (name.as_str().to_owned(), value.to_str().unwrap_or_default().to_owned()))
            .collect();
        for (name, value) in &headers {
            if name == "set-cookie" {
                assert!(value.contains("; Path=/login;"), "设置和清除流程 Cookie 时都限制到登录入口");
                let (name, value) = value.split(';').next().unwrap().split_once('=').unwrap();
                if value.is_empty() {
                    self.cookies.remove(name);
                } else {
                    self.cookies.insert(name.to_owned(), value.to_owned());
                }
            }
        }
        let location = headers.iter().find(|(name, _)| name == "location").map(|(_, value)| value.clone());
        Page { status: response.status().as_u16(), location, headers, body: response.body_mut().read_to_string().unwrap_or_default() }
    }

    fn get(&mut self, url: &str) -> Page {
        let mut request = self.agent.get(url).header("Accept-Language", "zh-CN,zh;q=0.9");
        if !self.cookies.is_empty() && url.starts_with(&self.base) {
            request = request.header("Cookie", self.cookies());
        }
        let response = request.call().unwrap();
        self.read(response)
    }

    /// 打开 `url`，跟着重定向走到底（登录之后的核对页，或者出错的那一页）。
    fn open(&mut self, url: &str) -> Page {
        let mut page = self.get(url);
        while let Some(next) = page.location.clone().filter(|_| (300..400).contains(&page.status)) {
            page = self.get(&next);
        }
        page
    }

    /// 打开 `url`，停在身份源让浏览器回到回调地址的那一步，返回回调的网址。
    fn until_callback(&mut self, url: &str) -> String {
        let mut page = self.get(url);
        loop {
            let next = page.location.clone().expect("一路都是重定向");
            if next.contains("/login/callback") {
                return next;
            }
            page = self.get(&next);
        }
    }

    fn post(&mut self, url: &str, form: &[(&str, &str)], origin: Option<&str>) -> Page {
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let mut request =
            self.agent.post(url).header("Content-Type", "application/x-www-form-urlencoded").header("Accept-Language", "zh-CN,zh;q=0.9");
        if !self.cookies.is_empty() {
            request = request.header("Cookie", self.cookies());
        }
        if let Some(origin) = origin {
            request = request.header("Origin", origin);
        }
        let response = request.send(body).unwrap();
        self.read(response)
    }

    /// 在核对页上做决定。
    fn decide(&mut self, review: &Page, decision: &str, network: Option<&str>) -> Page {
        let csrf = review.field("csrf").expect("核对页上有表单的令牌");
        let network = network.map(str::to_owned).or_else(|| review.field("network")).unwrap_or_default();
        let base = self.base.clone();
        self.post(&format!("{base}/login/review"), &[("csrf", &csrf), ("decision", decision), ("network", &network)], Some(&base))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_joins_after_its_owner_approves_it_in_the_browser() {
    let setup = setup().await;
    let mut node = Node::new();
    let request = start(&setup, &node).await;
    assert!(request.verification_uri_complete.ends_with(&format!("/login?code={}", request.user_code)));

    let link = request.verification_uri_complete.clone();
    let mut browser = Browser::new(&setup.url);
    let review = blocking(move || {
        let review = browser.open(&link);
        (browser, review)
    })
    .await;
    let (mut browser, review) = review;
    assert_eq!(review.status, 200, "{review:?}");
    for shown in [
        request.user_code.as_str(),
        "mac-mini",
        "macos-aarch64",
        &fingerprint(&node.key.public()),
        "alice@example.com",
        "office",
        "laptops",
    ] {
        assert!(review.body.contains(shown), "核对页上有 {shown}：{}", review.body);
    }
    assert_eq!(review.header("x-frame-options"), Some("DENY"), "批准页不能被放进别人的框架里");
    assert!(review.header("content-security-policy").is_some_and(|csp| csp.contains("frame-ancestors 'none'")));
    assert_eq!(review.header("cache-control"), Some("no-store"));
    // 不能是 no-referrer：那样浏览器提交批准的表单时 Origin 是 null，批准不了（这里的小浏览器自己带 Origin，测不出来）。
    assert_eq!(review.header("referrer-policy"), Some("same-origin"));

    let done = blocking(move || browser.decide(&review, "approve", None)).await;
    assert_eq!(done.status, 200, "{done:?}");
    assert!(done.body.contains("已批准"), "{}", done.body);

    let outcome = request.wait().await.unwrap();
    let Outcome::Approved(approved) = outcome else { panic!("应该批准了：{outcome:?}") };
    assert_eq!(approved.network, "office");
    let token: EnrollToken = approved.token.parse().unwrap();
    assert_eq!(token.key, setup.running.controller.public_key());

    // 别的公钥拿着它注册不了，也用不掉它。
    let mut thief = Node::new();
    assert!(thief.enroll(&setup.running, &token.secret).await.is_err());
    node.enroll(&setup.running, &token.secret).await.expect("申请里的那台设备用得了");
    let laptops = setup.running.controller.groups(setup.office).unwrap().into_iter().find(|group| group.name == "laptops").unwrap();
    assert!(laptops.nodes.iter().any(|member| member.id == node.id()), "进了规则说的分组");

    let logins = setup.running.controller.logins().unwrap();
    assert_eq!((logins[0].state, logins[0].decided_by.as_deref()), (LoginState::Joined, Some("alice@example.com")));
    assert_eq!(setup.idp.exchanges(), 1);
    assert_eq!(blocking(move || request.cancel()).await.unwrap(), CancelOutcome::Joined, "迟到的取消要告诉客户端已经入网");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_tabs_can_finish_their_callbacks_and_decisions_independently() {
    let setup = setup().await;
    let first = start(&setup, &Node::new()).await;
    let second = start(&setup, &Node::new()).await;
    let mut browser = Browser::new(&setup.url);
    blocking(move || {
        let callback_a = browser.until_callback(&first.verification_uri_complete);
        let callback_b = browser.until_callback(&second.verification_uri_complete);
        assert_eq!(browser.cookies.len(), 2);
        let review_a = browser.open(&callback_a);
        let review_b = browser.open(&callback_b);
        assert_eq!((review_a.status, review_b.status), (200, 200));
        assert!(review_a.body.contains(&first.user_code));
        assert!(review_b.body.contains(&second.user_code));
        let mut stale = browser.clone();
        assert_eq!(browser.decide(&review_a, "approve", None).status, 200);
        assert_eq!(browser.cookies.len(), 1, "只清掉已完成那一页的 Cookie");
        assert_eq!(stale.decide(&review_a, "deny", None).status, 403);
        assert_eq!(browser.decide(&review_b, "deny", None).status, 200);
        assert!(browser.cookies.is_empty());
        assert!(matches!(first.poll().unwrap(), Polled::Approved { .. }));
        assert_eq!(second.poll().unwrap(), Polled::Denied);
        assert_eq!(first.cancel().unwrap(), CancelOutcome::Cancelled);
        assert_eq!(first.cancel().unwrap(), CancelOutcome::Cancelled);
        assert_eq!(second.cancel().unwrap(), CancelOutcome::Denied);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_the_same_request_twice_cannot_change_the_first_decision() {
    let setup = setup().await;
    let request = start(&setup, &Node::new()).await;
    let mut browser = Browser::new(&setup.url);
    blocking(move || {
        let first = browser.open(&request.verification_uri_complete);
        let second = browser.open(&request.verification_uri_complete);
        assert_eq!(browser.decide(&first, "deny", None).status, 200);
        assert_eq!(browser.decide(&second, "approve", None).status, 409);
        assert_eq!(request.poll().unwrap(), Polled::Denied);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_join_entrance_serves_nothing_but_the_join_pages() {
    let setup = setup().await;
    let base = setup.url.to_string();
    let token = setup.running.admin_token.clone();
    let pages = blocking(move || {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let mut statuses = Vec::new();
        for path in ["/api/v1/status", "/api/v1/networks", "/api/v1/mcp", "/metrics", "/", "/index.html", "/login/v2/start"] {
            let response = agent.get(&format!("{base}{path}")).header("Authorization", &format!("Bearer {token}")).call().unwrap();
            statuses.push((path, response.status().as_u16()));
        }
        statuses
    })
    .await;
    assert!(pages.iter().all(|(_, status)| *status == 404), "管理 API、指标和 WebUI 都不在这里：{pages:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_request_ends_and_a_wrong_code_finds_nothing() {
    let setup = setup().await;
    let node = Node::new();
    let request = start(&setup, &node).await;
    let base = setup.url.to_string();
    let link = request.verification_uri_complete.clone();
    let (wrong, typed, denied) = blocking(move || {
        let mut browser = Browser::new(&JoinUrl::parse(&base).unwrap());
        let wrong = browser.open(&format!("{base}/login?code=BCDF-BCDF"));
        let typed = browser.open(&format!("{base}/login"));
        let review = browser.open(&link);
        let denied = browser.decide(&review, "deny", None);
        (wrong, typed, denied)
    })
    .await;
    assert_eq!(wrong.status, 404);
    assert!(wrong.body.contains("没有这个短码") && wrong.body.contains("name=\"code\""), "{}", wrong.body);
    assert_eq!(typed.status, 200);
    assert!(typed.body.contains("name=\"code\""));
    assert_eq!(denied.status, 200);
    assert!(denied.body.contains("已拒绝"));
    let (polled, again) = blocking(move || (request.poll(), request.poll())).await;
    assert_eq!(polled.unwrap(), Polled::Denied);
    assert_eq!(again.unwrap(), Polled::SlowDown { interval: 10 }, "问得太勤了");
}

/// 在 `stream` 上 `POST` 一个 `{}`，请求体比请求头晚到。返回应答的头（小写）和体。
fn post_with_a_late_body(stream: &mut TcpStream, path: &str, secret: &str) -> (String, String) {
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: controller\r\nAuthorization: Bearer {secret}\r\n\
         Content-Type: application/json\r\nContent-Length: 2\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    let early = stream.peek(&mut [0; 1]);
    assert!(
        early.as_ref().is_err_and(|error| matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)),
        "{path}：请求体还没到就有了动静（应答或者断开）：{early:?}"
    );
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    stream.write_all(b"{}").unwrap();

    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut head).unwrap(), 0, "{path}：应答没读完连接就断了：{head}");
    }
    let head = head.to_ascii_lowercase();
    let length = head.lines().find_map(|line| line.strip_prefix("content-length: ")).unwrap().parse().unwrap();
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (head, String::from_utf8(body).unwrap())
}

/// 节点先发请求头再发请求体，后者可能晚到。不等它就应答的话 hyper 会关掉连接，迟到的请求体换来一个重置，
/// 应答可能就读不到了（#148）。
#[tokio::test(flavor = "multi_thread")]
async fn a_late_body_does_not_cost_the_device_its_connection() {
    let setup = setup().await;
    let started = {
        let node = Node::new();
        let start = Start {
            device: "mac-mini".to_owned(),
            platform: "macos-aarch64".to_owned(),
            client: String::new(),
            public_key: node.key.public(),
        };
        setup.running.controller.start_login(&start, None).unwrap()
    };
    let address = setup.running.login_addr.unwrap();
    blocking(move || {
        for (path, answers) in [(POLL, ["pending", "slow_down"]), (CANCEL, ["cancelled", "cancelled"])] {
            // 两个请求用同一条连接：第一个答完之后它还能用。
            let mut stream = TcpStream::connect(address).unwrap();
            for answer in answers {
                let (head, body) = post_with_a_late_body(&mut stream, path, &started.poll_secret);
                assert!(head.starts_with("http/1.1 200 "), "{path}：{head}{body}");
                assert!(!head.contains("connection: close"), "{path}：{head}");
                assert!(body.contains(answer), "{path}：应该答 {answer}：{body}");
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_browser_side_refuses_what_it_must() {
    let setup = setup().await;
    let node = Node::new();
    let request = start(&setup, &node).await;
    let base = setup.url.to_string();
    let link = request.verification_uri_complete.clone();

    // 一次登录的回调只能用一次，而且只认发起登录的那个浏览器。
    let (wrong_browser, original, replayed) = {
        let link = link.clone();
        let base = base.clone();
        blocking(move || {
            let mut owner = Browser::new(&JoinUrl::parse(&base).unwrap());
            let callback = owner.until_callback(&link);
            let mut stranger = Browser::new(&JoinUrl::parse(&base).unwrap());
            let wrong_browser = stranger.get(&callback);
            let malformed = owner.get(&format!("{callback}&error=unavailable"));
            assert_eq!(malformed.status, 400, "回调不应同时给出授权码和错误");
            let original = owner.open(&callback);
            let replayed = owner.get(&callback);
            (wrong_browser, original, replayed)
        })
        .await
    };
    assert_eq!(wrong_browser.status, 400, "{wrong_browser:?}");
    assert_eq!(original.status, 200, "别的浏览器不能消耗原来的回调");
    assert_eq!(replayed.status, 400, "原浏览器只能用一次：{replayed:?}");
    assert!(replayed.body.contains("失效"));

    // 表单的令牌、来源不对，选了不让选的网络：都不算。做过决定之后这一页就不能再用。
    let lab_network = setup.running.network("lab").id;
    let (forged, foreign, sneaky, twice) = {
        let link = link.clone();
        let base = base.clone();
        blocking(move || {
            let mut browser = Browser::new(&JoinUrl::parse(&base).unwrap());
            let review = browser.open(&link);
            let network = review.field("network").unwrap();
            let csrf = review.field("csrf").unwrap();
            let forged = browser.post(
                &format!("{base}/login/review"),
                &[("csrf", &format!("{csrf}x")), ("decision", "approve"), ("network", &network)],
                Some(&base),
            );
            let foreign = browser.post(
                &format!("{base}/login/review"),
                &[("csrf", &csrf), ("decision", "approve"), ("network", &network)],
                Some("https://evil.example.com"),
            );
            let sneaky = browser.decide(&review, "approve", Some(&lab_network.0.to_string()));
            let mut copy = browser.clone();
            assert_eq!(browser.decide(&review, "deny", None).status, 200, "前面的无效表单不消耗核对页");
            let twice = copy.decide(&review, "approve", None);
            (forged, foreign, sneaky, twice)
        })
        .await
    };
    assert_eq!(forged.status, 403);
    assert_eq!(foreign.status, 403);
    assert_eq!(sneaky.status, 403, "{sneaky:?}");
    assert_eq!(twice.status, 403, "{twice:?}");
    assert_eq!(blocking(move || request.poll()).await.unwrap(), Polled::Denied, "只有那一次拒绝算数");
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_problems_end_on_a_page_that_says_so() {
    let setup = setup().await;
    let base = setup.url.to_string();
    // 身份源挂了的那一项放在最前面：之后取过的发现文档会缓存一阵，那时身份源挂了也照样能开始登录。
    for (case, expected_status, said) in [
        ("身份源挂了", 502, "身份源暂时连不上"),
        ("没有权限的人", 403, "没有往任何网络添加设备的权限"),
        ("在身份源那里取消", 400, "没有完成登录"),
        ("ID Token 不对", 502, "登录没有成功"),
    ] {
        setup.idp.set_down(false);
        setup.idp.tamper(Tamper::None);
        setup.idp.sign_in_as(Some(FakeUser::verified("alice-1", "alice@example.com")));
        match case {
            "没有权限的人" => setup.idp.sign_in_as(Some(FakeUser::verified("bob-1", "bob@example.com"))),
            "在身份源那里取消" => setup.idp.sign_in_as(None),
            "ID Token 不对" => setup.idp.tamper(Tamper::WrongNonce),
            _ => {}
        }
        let node = Node::new();
        let request = start(&setup, &node).await;
        if case == "身份源挂了" {
            setup.idp.set_down(true);
        }
        let link = request.verification_uri_complete.clone();
        let base = base.clone();
        let page = blocking(move || {
            let mut browser = Browser::new(&JoinUrl::parse(&base).unwrap());
            let page = browser.open(&link);
            assert!(browser.cookies.is_empty(), "{case}：流程结束，清掉对应的 Cookie");
            page
        })
        .await;
        assert_eq!(page.status, expected_status, "{case}：{page:?}");
        assert!(page.body.contains(said), "{case}：{}", page.body);
        assert_eq!(blocking(move || request.poll()).await.unwrap(), Polled::Pending, "{case}：申请还在等");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_to_another_controller_never_joins_the_old_network() {
    let first = setup().await;
    let second = setup().await;
    let node = Node::new();

    // 先申请了第一个，没等批准就换到第二个（取消了第一个）。
    let old = start(&first, &node).await;
    let cancelling = old.clone();
    assert_eq!(blocking(move || cancelling.cancel()).await.unwrap(), CancelOutcome::Cancelled);
    let new = start(&second, &node).await;

    // 第一个的短码这时已经找不到了，批准不了。
    let base = first.url.to_string();
    let link = old.verification_uri_complete.clone();
    let late = blocking(move || Browser::new(&JoinUrl::parse(&base).unwrap()).open(&link)).await;
    assert_eq!(late.status, 404, "{late:?}");
    assert_eq!(blocking(move || old.poll()).await.unwrap(), Polled::Cancelled);

    let base = second.url.to_string();
    let link = new.verification_uri_complete.clone();
    blocking(move || {
        let mut browser = Browser::new(&JoinUrl::parse(&base).unwrap());
        let review = browser.open(&link);
        browser.decide(&review, "approve", None)
    })
    .await;
    let polled = blocking(move || new.poll()).await.unwrap();
    let Polled::Approved { token, .. } = polled else { panic!("第二个批准了：{polled:?}") };
    assert_eq!(token.parse::<EnrollToken>().unwrap().key, second.running.controller.public_key());
    assert!(first.running.controller.tokens(first.office, true).unwrap().is_empty(), "第一个没有发出令牌");
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_are_limited_per_address_and_a_trusted_proxy_names_the_client() {
    let setup = setup_with("trusted_proxies = [\"127.0.0.1\"]\n").await;
    let start_url = format!("{}/login/v1/start", setup.url);
    let key = NodeKey::generate().unwrap().public();
    let statuses = blocking(move || {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let body = serde_json::json!({ "device": "box", "platform": "linux-x86_64", "public_key": key.to_string() }).to_string();
        let send = |client: &str| {
            agent
                .post(&start_url)
                .header("Content-Type", "application/json")
                .header("X-Forwarded-For", "192.0.2.8")
                .header("X-Forwarded-For", client)
                .send(&body)
                .unwrap()
                .status()
                .as_u16()
        };
        let first: Vec<u16> = (0..31).map(|_| send("198.51.100.1, 203.0.113.9")).collect();
        let other = send("203.0.113.10");
        let bad = agent.post(&start_url).header("Content-Type", "application/json").send("{\"device\": 1}").unwrap().status().as_u16();
        (first, other, bad)
    })
    .await;
    let (first, other, bad) = statuses;
    assert!(first[..30].iter().all(|status| *status == 200), "{first:?}");
    assert_eq!(first[30], 429, "同一个来源每分钟最多 30 次");
    assert_eq!(other, 200, "别的来源不受影响");
    assert_eq!(bad, 400);
    let logins = setup.running.controller.logins().unwrap();
    assert!(
        logins.iter().all(|login| matches!(login.remote.as_deref(), Some("203.0.113.9" | "203.0.113.10"))),
        "按代理转述的客户端算：{logins:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn poll_and_cancel_are_limited_per_address() {
    let setup = setup_with("trusted_proxies = [\"127.0.0.1\"]\n").await;
    let poll_url = format!("{}/login/v1/poll", setup.url);
    let cancel_url = format!("{}/login/v1/cancel", setup.url);
    let (poll_first, poll_other, cancel_first, cancel_other) = blocking(move || {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let send = |url: &str, client: &str, index: usize| {
            agent
                .post(url)
                .header("Authorization", &format!("Bearer bogus-{index}"))
                .header("X-Forwarded-For", client)
                .send_empty()
                .unwrap()
                .status()
                .as_u16()
        };
        let poll_first: Vec<u16> = (0..301).map(|index| send(&poll_url, "203.0.113.21", index)).collect();
        let poll_other = send(&poll_url, "203.0.113.22", 0);
        let cancel_first: Vec<u16> = (0..61).map(|index| send(&cancel_url, "203.0.113.31", index)).collect();
        let cancel_other = send(&cancel_url, "203.0.113.32", 0);
        (poll_first, poll_other, cancel_first, cancel_other)
    })
    .await;
    assert!(poll_first[..300].iter().all(|status| *status == 404), "{poll_first:?}");
    assert_eq!(poll_first[300], 429, "同一来源随机轮询秘密超限时按来源限速");
    assert_eq!(poll_other, 404, "别的来源不受影响");
    assert!(cancel_first[..60].iter().all(|status| *status == 404), "{cancel_first:?}");
    assert_eq!(cancel_first[60], 429, "同一来源随机取消秘密超限时按来源限速");
    assert_eq!(cancel_other, 404, "别的来源不受影响");
}

async fn issue_for_recovery(setup: &Setup, node: &Node) -> (EnrollToken, [u8; 32]) {
    let request = start(setup, node).await;
    let mut browser = Browser::new(&setup.url);
    let result = blocking(move || {
        let review = browser.open(&request.verification_uri_complete);
        assert_eq!(browser.decide(&review, "approve", None).status, 200);
        request.poll().unwrap()
    })
    .await;
    let Polled::Approved { token, .. } = result else { panic!("申请未获批") };
    let token: EnrollToken = token.parse().unwrap();
    assert_eq!(token.expected_key, Some(node.key.public()));
    let operation = ring::digest::digest(&ring::digest::SHA256, token.secret.as_bytes()).as_ref().try_into().unwrap();
    (token, operation)
}

async fn resolve(setup: &Setup, node: &Node, operation: [u8; 32]) -> i3t_model::control::ToNode {
    let running = &setup.running;
    let mut link = common::Link::open(running.node_addr, &node.key, running.controller.public_key()).await.unwrap();
    link.send(&i3t_model::control::ToController::ResolveEnrollment { operation, hello: node.hello() }).await;
    link.recv().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn enrollment_resolution_is_bound_to_the_committed_node_and_survives_lost_replies() {
    use i3t_model::control::{ToController, ToNode};
    let setup = setup().await;
    let running = &setup.running;
    let node = Node::new();
    let (token, operation) = issue_for_recovery(&setup, &node).await;
    let mut first = common::Link::open(running.node_addr, &node.key, running.controller.public_key()).await.unwrap();
    first.send(&ToController::Enroll { token: token.secret, hello: node.hello() }).await;
    tokio::time::timeout(common::PATIENCE, async {
        while running.controller.nodes(setup.office).unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    drop(first);
    let id = running.controller.nodes(setup.office).unwrap()[0].id;
    assert!(matches!(resolve(&setup, &node, [0; 32]).await, ToNode::Rejected { .. }));
    assert!(matches!(resolve(&setup, &Node::new(), operation).await, ToNode::Rejected { .. }));
    for _ in 0..2 {
        let ToNode::Snapshot(map) = resolve(&setup, &node, operation).await else { panic!("应恢复原节点") };
        assert_eq!(map.me.id, id);
    }
    assert_eq!(running.controller.nodes(setup.office).unwrap().len(), 1);
    running.controller.delete_node(setup.office, id).unwrap();
    assert!(matches!(resolve(&setup, &node, operation).await, ToNode::Rejected { .. }));
    assert!(running.controller.nodes(setup.office).unwrap().is_empty());
    assert_eq!(running.controller.logins().unwrap()[0].state, LoginState::Joined);
}

#[tokio::test(flavor = "multi_thread")]
async fn resolution_before_commit_ends_only_the_matching_request_and_fences_a_late_enroll() {
    use i3t_model::control::ToNode;
    let setup = setup().await;
    let mut node = Node::new();
    let (token, operation) = issue_for_recovery(&setup, &node).await;
    let manual = setup.running.secret(setup.office, &[]);
    assert!(matches!(resolve(&setup, &Node::new(), operation).await, ToNode::Rejected { .. }));
    assert_eq!(setup.running.controller.logins().unwrap()[0].state, LoginState::Issued);
    assert!(matches!(resolve(&setup, &node, operation).await, ToNode::Rejected { .. }));
    assert_eq!(setup.running.controller.logins().unwrap()[0].state, LoginState::Cancelled);
    assert!(node.enroll(&setup.running, &token.secret).await.is_err());
    assert!(setup.running.controller.nodes(setup.office).unwrap().is_empty());
    let manual_id = ring::digest::digest(&ring::digest::SHA256, manual.as_bytes()).as_ref().try_into().unwrap();
    assert!(matches!(resolve(&setup, &node, manual_id).await, ToNode::Rejected { .. }));
    node.enroll(&setup.running, &manual).await.expect("手工令牌不受影响");
}
