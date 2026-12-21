use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::*;

/// 测试用的入网入口收到的一个请求。
#[derive(Debug, Clone)]
struct Seen {
    addr: SocketAddr,
    path: String,
    authorization: Option<String>,
    body: Value,
}

/// 回环地址上的一个假的入网入口：每个请求交给 `reply`，按它说的状态码和应答体回答。
struct Fake {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    fn serve(reply: impl Fn(&Seen, usize) -> (u16, String) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
                let (mut length, mut authorization) = (0, None);
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let header = header.trim_end();
                    if header.is_empty() {
                        break;
                    }
                    let (name, value) = header.split_once(':').unwrap();
                    match name.to_ascii_lowercase().as_str() {
                        "content-length" => length = value.trim().parse().unwrap(),
                        "authorization" => authorization = Some(value.trim().to_owned()),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request = Seen { addr, path, authorization, body: serde_json::from_slice(&body).unwrap_or(Value::Null) };
                let index = {
                    let mut seen = log.lock().unwrap();
                    seen.push(request.clone());
                    seen.len() - 1
                };
                let (status, body) = reply(&request, index);
                let answer = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Self { addr, seen }
    }

    fn url(&self) -> JoinUrl {
        JoinUrl::parse(&format!("http://{}/prefix/", self.addr)).unwrap()
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn device() -> Device {
    Device {
        name: "mac-mini".to_owned(),
        platform: "macos-aarch64".to_owned(),
        public_key: PublicKey::from_bytes([3; 32]),
        client: "i3t/test".to_owned(),
    }
}

fn started(addr: SocketAddr) -> String {
    json!({
        "poll_secret": "poll-secret-1",
        "user_code": "BCDF-GHJK",
        "verification_uri": format!("http://{addr}/prefix/login"),
        "verification_uri_complete": format!("http://{addr}/prefix/login?code=BCDF-GHJK"),
        "expires_in": 600,
        "interval": 1,
    })
    .to_string()
}

/// 申请之后依次回答 `polls`，最后一个一直重复。取消总是成功。
fn fake(polls: Vec<(u16, Value)>) -> Fake {
    let asked = Mutex::new(0);
    Fake::serve(move |request, _| {
        if request.path.ends_with(login::START) {
            return (200, started(request.addr));
        }
        if request.path.ends_with(login::CANCEL) {
            return (200, json!({ "state": "cancelled" }).to_string());
        }
        let mut asked = asked.lock().unwrap();
        let (status, body) = &polls[(*asked).min(polls.len() - 1)];
        *asked += 1;
        (*status, body.to_string())
    })
}

#[test]
fn join_addresses_are_read_as_people_write_them() {
    assert_eq!(JoinUrl::parse("join.example.com").unwrap().to_string(), "https://join.example.com");
    assert_eq!(JoinUrl::parse(" https://join.example.com/ ").unwrap().to_string(), "https://join.example.com");
    assert_eq!(JoinUrl::parse("https://example.com/ice3tier/").unwrap().to_string(), "https://example.com/ice3tier");
    assert_eq!(JoinUrl::parse("https://example.com:8443").unwrap().endpoint(login::START), "https://example.com:8443/login/v1/start");
    assert_eq!(JoinUrl::parse("http://127.0.0.1:8080").unwrap().to_string(), "http://127.0.0.1:8080");
    assert_eq!(JoinUrl::parse("http://localhost").unwrap().to_string(), "http://localhost");
    assert_eq!(JoinUrl::parse("http://[::1]:80").unwrap().to_string(), "http://[::1]");
    for (text, problem) in [
        ("", AddressError::Empty),
        ("   ", AddressError::Empty),
        ("http://join.example.com", AddressError::NotHttps),
        ("http://10.0.0.1", AddressError::NotHttps),
        ("ftp://join.example.com", AddressError::NotHttps),
        ("https://user:pass@join.example.com", AddressError::Credentials),
        ("https://join.example.com/?a=1", AddressError::Query),
        ("https://join.example.com/#x", AddressError::Query),
        ("https://", AddressError::Invalid),
        ("https://exa mple.com", AddressError::Invalid),
    ] {
        assert_eq!(JoinUrl::parse(text), Err(problem), "{text:?}");
    }
}

#[test]
fn a_long_host_name_is_cut_on_a_character_boundary() {
    let name = "名".repeat(40);
    let clipped = clip(&name);
    assert!(clipped.len() <= MAX_LABEL_LEN && name.starts_with(&clipped) && !clipped.is_empty());
    assert_eq!(clip("mac-mini"), "mac-mini");
}

#[tokio::test(start_paused = true)]
async fn an_approved_request_hands_over_the_token_and_the_secret_never_goes_in_the_url() {
    let fake = fake(vec![
        (200, json!({ "status": "pending" })),
        (200, json!({ "status": "slow_down", "interval": 3 })),
        (200, json!({ "status": "approved", "token": "i3t-token", "network": "office" })),
    ]);
    let request = Request::start(&fake.url(), &device()).unwrap();
    assert_eq!(request.user_code, "BCDF-GHJK");
    assert!(request.verification_uri_complete.ends_with("/prefix/login?code=BCDF-GHJK"));
    let shown = format!("{request:?}");
    assert!(!shown.contains("poll-secret"), "{shown}");

    let outcome = request.wait().await.unwrap();
    assert_eq!(outcome, Outcome::Approved(Approved { token: "i3t-token".to_owned(), network: "office".to_owned() }));
    assert!(!format!("{outcome:?}").contains("i3t-token"));

    let seen = fake.seen();
    assert_eq!(seen[0].path, "/prefix/login/v1/start");
    assert_eq!(seen[0].authorization, None);
    assert_eq!(
        seen[0].body,
        json!({ "device": "mac-mini", "platform": "macos-aarch64", "public_key": PublicKey::from_bytes([3; 32]).to_string(), "client": "i3t/test" })
    );
    assert_eq!(seen.len(), 4, "一次申请、三次轮询：{seen:?}");
    for poll in &seen[1..] {
        assert_eq!(poll.path, "/prefix/login/v1/poll", "秘密不在网址里");
        assert_eq!(poll.authorization.as_deref(), Some("Bearer poll-secret-1"));
    }
}

#[tokio::test(start_paused = true)]
async fn slow_down_stretches_the_interval() {
    let fake = fake(vec![
        (200, json!({ "status": "slow_down", "interval": 2 })),
        (200, json!({ "status": "pending" })),
        (200, json!({ "status": "denied" })),
    ]);
    let request = Request::start(&fake.url(), &device()).unwrap();
    let started = tokio::time::Instant::now();
    assert_eq!(request.wait().await.unwrap(), Outcome::Denied);
    // 第一次隔 1 秒；叫慢一点之后至少加 5 秒，后面两次各 6 秒。
    assert!(started.elapsed() >= Duration::from_secs(13), "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn every_ending_is_reported_and_a_vanished_request_counts_as_expired() {
    for (answer, expected) in [
        ((200, json!({ "status": "denied" })), Outcome::Denied),
        ((200, json!({ "status": "expired" })), Outcome::Expired),
        ((200, json!({ "status": "cancelled" })), Outcome::Cancelled),
        ((404, json!({ "code": "not_found", "message": "no such request" })), Outcome::Expired),
    ] {
        let fake = fake(vec![(200, json!({ "status": "something_newer" })), answer]);
        let request = Request::start(&fake.url(), &device()).unwrap();
        assert_eq!(request.wait().await.unwrap(), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn a_controller_that_falters_for_a_moment_is_asked_again() {
    let fake = fake(vec![
        (503, json!({ "code": "internal", "message": "database" })),
        (502, json!("<html>bad gateway</html>")),
        (429, json!({ "code": "too_many", "message": "later" })),
        (200, json!({ "status": "approved", "token": "i3t-token", "network": "office" })),
    ]);
    let request = Request::start(&fake.url(), &device()).unwrap();
    assert!(matches!(request.wait().await.unwrap(), Outcome::Approved(_)));
}

#[tokio::test(start_paused = true)]
async fn a_controller_that_keeps_failing_is_given_up_on() {
    let fake = fake(vec![(500, json!({ "code": "internal", "message": "database" }))]);
    let request = Request::start(&fake.url(), &device()).unwrap();
    let error = request.wait().await.unwrap_err();
    assert!(matches!(&error, Error::Refused { status: 500, .. }), "{error:?}");
}

#[test]
fn an_address_without_browser_login_says_so() {
    // 反向代理后面是别的网站：首页的 HTML，或者 404 的网页。
    let html = Fake::serve(|_, _| (200, "<!doctype html><html></html>".to_owned()));
    assert_eq!(Request::start(&html.url(), &device()).unwrap_err(), Error::NotEnabled);
    let missing = Fake::serve(|_, _| (404, "<html>404</html>".to_owned()));
    assert_eq!(Request::start(&missing.url(), &device()).unwrap_err(), Error::NotEnabled);
    let refused = Fake::serve(|_, _| (429, json!({ "code": "too_many", "message": "slow" }).to_string()));
    let error = Request::start(&refused.url(), &device()).unwrap_err();
    assert!(matches!(&error, Error::Refused { status: 429, problem } if problem.code == ProblemCode::TooMany), "{error:?}");
    assert!(error.is_transient());
}

#[test]
fn verification_pages_must_stay_on_the_selected_origin() {
    let join = JoinUrl::parse("https://join.example.com/prefix").unwrap();
    assert_eq!(
        join.verification_page("https://JOIN.example.com:443/prefix/login?code=BCDF-GHJK").unwrap(),
        "https://join.example.com/prefix/login?code=BCDF-GHJK"
    );
    for address in [
        "http://join.example.com/login",
        "http://localhost/login",
        "http://127.0.0.1:20332/login",
        "http://[::1]/login",
        "https://other.example.com/login",
        "https://join.example.com:8443/login",
        "https://user:pass@join.example.com/login",
        "blob:https://join.example.com/login",
        "/login",
    ] {
        assert!(matches!(join.verification_page(address), Err(Error::BadAnswer(_))), "{address}");
    }
    let local = JoinUrl::parse("http://localhost:20332").unwrap();
    assert!(local.verification_page("http://localhost:20332/login").is_ok());
    assert!(local.verification_page("http://localhost:20333/login").is_err());
}

#[test]
fn start_checks_both_the_manual_and_automatic_browser_links() {
    for field in ["verification_uri", "verification_uri_complete"] {
        let fake = Fake::serve(move |request, _| {
            let mut body: Value = serde_json::from_str(&started(request.addr)).unwrap();
            body[field] = json!("https://other.example.com/login");
            (200, body.to_string())
        });
        assert!(matches!(Request::start(&fake.url(), &device()), Err(Error::BadAnswer(_))), "{field}");
    }
}

#[test]
fn nobody_listening_is_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let url = JoinUrl::parse(&format!("http://{addr}")).unwrap();
    let error = Request::start(&url, &device()).unwrap_err();
    assert!(matches!(error, Error::Unreachable(_)), "{error:?}");
    assert!(error.is_transient());
}

#[test]
fn cancelling_sends_the_secret_in_the_header() {
    let fake = fake(vec![(200, json!({ "status": "pending" }))]);
    let request = Request::start(&fake.url(), &device()).unwrap();
    assert_eq!(request.cancel().unwrap(), CancelOutcome::Cancelled);
    let seen = fake.seen();
    let cancel = seen.last().unwrap();
    assert_eq!(cancel.path, "/prefix/login/v1/cancel");
    assert_eq!(cancel.authorization.as_deref(), Some("Bearer poll-secret-1"));
}

#[tokio::test]
async fn cancellation_reports_only_the_state_the_controller_confirmed() {
    for (status, body, expected) in [
        (200, json!({"state":"cancelled"}), CancelOutcome::Cancelled),
        (200, json!({"state":"joined"}), CancelOutcome::Joined),
        (200, json!({"state":"expired"}), CancelOutcome::Expired),
        (200, json!({"state":"withdrawn"}), CancelOutcome::Withdrawn),
        (200, json!({"state":"denied"}), CancelOutcome::Denied),
        (200, json!({"state":"issued"}), CancelOutcome::Unknown),
        (200, json!({}), CancelOutcome::Unknown),
        (500, json!({"code":"internal", "message":"outage"}), CancelOutcome::Unknown),
    ] {
        let server = Fake::serve(move |request, n| {
            if n == 0 {
                return (200, started(request.addr));
            }
            (status, body.to_string())
        });
        let request = Request::start(&server.url(), &device()).unwrap();
        assert_eq!(request.cancel_bounded().await, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn cancellation_during_start_can_still_withdraw_the_request() {
    let server = fake(Vec::new());
    let starting = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        Request::start(&server.url(), &device()).ok()
    };
    assert_eq!(Request::cancel_pending(starting).await, CancelOutcome::Cancelled);
    assert_eq!(Request::cancel_pending(std::future::pending()).await, CancelOutcome::Unknown);
    assert_eq!(server.seen().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn cancellation_does_not_wait_indefinitely_for_a_reply() {
    let (sent, received) = tokio::sync::oneshot::channel();
    let sent = Mutex::new(Some(sent));
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let server = Fake::serve(move |request, n| {
        if n == 0 {
            return (200, started(request.addr));
        }
        sent.lock().unwrap().take().unwrap().send(()).unwrap();
        let _ = hold.recv_timeout(Duration::from_secs(2));
        (200, json!({"state":"cancelled"}).to_string())
    });
    let request = Request::start(&server.url(), &device()).unwrap();
    let cancel = tokio::spawn(async move { request.cancel_bounded().await });
    received.await.unwrap();
    tokio::time::advance(CANCEL_WAIT).await;
    assert_eq!(cancel.await.unwrap(), CancelOutcome::Unknown);
    drop(release);
}

#[tokio::test(start_paused = true)]
async fn last_second_approval_is_still_collected_and_local_wait_is_bounded() {
    let late = fake(vec![(200, json!({"status":"approved","token":"test","network":"office"}))]);
    let mut request = Request::start(&late.url(), &device()).unwrap();
    request.expires_at = Instant::now();
    request.interval = Duration::from_secs(40);
    assert!(matches!(request.wait().await, Ok(Outcome::Approved(_))));

    let pending = fake(vec![(200, json!({"status":"pending"}))]);
    let mut request = Request::start(&pending.url(), &device()).unwrap();
    request.expires_at = Instant::now();
    request.interval = Duration::from_secs(55);
    assert_eq!(request.wait().await, Err(Error::WaitTimeout));
    assert_eq!(request.expires_at.elapsed(), GRANT_WINDOW);
    assert_eq!(pending.seen().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_long_slow_down_cannot_extend_the_wait_or_trigger_an_early_poll() {
    let slow = fake(vec![(200, json!({"status":"slow_down","interval":u64::MAX}))]);
    let mut request = Request::start(&slow.url(), &device()).unwrap();
    request.expires_at = Instant::now();
    assert_eq!(request.wait().await, Err(Error::WaitTimeout));
    assert_eq!(request.expires_at.elapsed(), GRANT_WINDOW);
    assert_eq!(slow.seen().len(), 2);
}

#[test]
fn an_unrepresentable_deadline_is_rejected() {
    let fake = Fake::serve(|request, _| {
        let mut body: Value = serde_json::from_str(&started(request.addr)).unwrap();
        body["expires_in"] = json!(u64::MAX);
        (200, body.to_string())
    });
    assert!(matches!(Request::start(&fake.url(), &device()), Err(Error::BadAnswer(_))));
}
