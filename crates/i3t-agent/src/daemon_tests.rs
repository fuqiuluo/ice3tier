use i3t_local::{CallError, Client, Greeting};
use i3t_model::control::{EnrollToken, ToController, ToNode};
use i3t_model::local::{PingOutcome, parse_timestamp};
use serde::de::DeserializeOwned;
use tokio::task::JoinHandle;

use super::*;
use crate::control::testing::{FakeController, expect, netmap};
use crate::control::{read_message, write_message};
use crate::state::ControllerInfo;
use i3t_crypto::NodeKey;

const WAIT: Duration = Duration::from_secs(20);

fn program() -> Program {
    Program { version: crate::Version::new(0, 9, 9), path: "/opt/i3t/i3t".into(), blocker: None }
}

fn node_runtime(_threads: usize) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()
}

/// 一个这时没有人用的 UDP 端口。
fn free_port() -> u16 {
    std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port()
}

/// 不要虚拟网卡、不碰防火墙、不开指标接口的配置，节点绑 `port`。
///
/// 防火墙也要关：只关虚拟网卡时节点每次起来都在后台拆残留的防火墙规则，停下时等它拆完。Windows 上拆一次要起
/// PowerShell，CI 的机器忙的时候要十几秒，几个测试一起跑时就超过 [`WAIT`]。
fn config(port: u16) -> String {
    format!("port = {port}\n\n[network]\nenabled = false\nfirewall = false\n\n[metrics]\nlisten = \"off\"\n")
}

/// 一个在测试里运行的 Core。
struct Running {
    dir: tempfile::TempDir,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<anyhow::Result<Outcome>>,
}

impl Running {
    fn start(dir: tempfile::TempDir, source: Source, join_token: Option<&str>) -> Self {
        let (stop, stopped) = oneshot::channel::<()>();
        let setup = Setup {
            state: StateDir::open(dir.path()).unwrap(),
            source,
            program: program(),
            supervisor: None,
            join_token: join_token.map(str::to_owned),
            runtime: node_runtime,
            on_config: Box::new(|_| {}),
            logs: None,
        };
        let task = tokio::spawn(run(setup, async {
            let _ = stopped.await;
        }));
        Self { dir, stop: Some(stop), task }
    }

    /// 静态模式：netmap 来自文件，没有 controller。
    fn fixed(port: u16) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), config(port)).unwrap();
        let file = dir.path().join("static.json");
        std::fs::write(&file, serde_json::to_vec(&netmap(1)).unwrap()).unwrap();
        Self::start(dir, Source::Static(file), None)
    }

    /// 由 controller 管的节点，还没有加入。
    fn managed(join_token: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), config(free_port())).unwrap();
        Self::start(dir, Source::Controller, join_token)
    }

    fn state(&self) -> StateDir {
        StateDir::open(self.dir.path()).unwrap()
    }

    /// 连上它的本机 RPC。Core 的任务可能还没有跑到开端点的那一步：等一下。
    async fn client(&self) -> Client {
        let endpoint = Endpoint::of(self.dir.path());
        let greeting = Greeting { client: "test/0".into(), lang: Some("en".into()) };
        let deadline = Instant::now() + WAIT;
        loop {
            match Client::open(&endpoint, &greeting).await {
                Ok(client) => return client,
                Err(error) if Instant::now() < deadline => {
                    let _ = error;
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("连不上 Core：{error}"),
            }
        }
    }

    async fn shut_down(mut self) -> Outcome {
        self.stop.take().unwrap().send(()).unwrap();
        let outcome = tokio::time::timeout(WAIT, &mut self.task).await.expect("Core 应该停下").unwrap().unwrap();
        assert!(!Endpoint::of(self.dir.path()).path().exists() || cfg!(windows), "套接字文件随 Core 一起没了");
        outcome
    }
}

async fn call<T: DeserializeOwned>(client: &mut Client, method: &str, params: Value) -> Result<T, CallError> {
    client.call(method, params, WAIT).await
}

async fn ok(client: &mut Client, method: &str, params: Value) -> Value {
    call(client, method, params).await.unwrap_or_else(|error| panic!("{method}: {error}"))
}

/// 出错的代码和当时的阶段。
async fn refused(client: &mut Client, method: &str, params: Value) -> (ErrorCode, Option<CoreState>) {
    match call::<Value>(client, method, params).await {
        Err(CallError::Failed(failure)) => (failure.code, failure.state),
        other => panic!("{method} 应该被拒绝：{other:?}"),
    }
}

/// 等 Core 到 `wanted` 说的阶段。
async fn wait_for(client: &mut Client, wanted: impl Fn(&CoreState) -> bool) -> CoreState {
    let deadline = Instant::now() + WAIT;
    loop {
        let state: CoreState = call(client, method::STATE, Value::Null).await.unwrap();
        if wanted(&state) {
            return state;
        }
        assert!(Instant::now() < deadline, "等不到要的阶段，现在是 {state:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn running(client: &mut Client) {
    wait_for(client, |state| *state == CoreState::Running).await;
}

fn set(setting: &str, value: &str) -> Value {
    json!({"changes": [{"setting": setting, "value": value}]})
}

#[test]
fn every_method_is_allowed_exactly_where_the_table_says() {
    use CoreState::{Down, Joining, Rejected, Revoked, Running, Starting, Stopping, Unjoined};
    use Gate::{AlreadyJoined, Go, Nothing, WrongState};
    let restarting = CoreState::Restarting { reason: RestartReason::Settings };
    let broken = CoreState::ConfigError { message: String::new(), path: String::new() };
    let backoff = CoreState::Backoff { message: String::new(), retry_at: String::new() };
    // 每一行：方法，然后依次是 running、down、unjoined、revoked、rejected、config_error、backoff 时的结论。
    let table = [
        (method::STATE, [Go, Go, Go, Go, Go, Go, Go]),
        (method::IDENTITY, [Go, Go, Go, Go, Go, Go, Go]),
        (method::HOSTS, [Go, Go, Go, Go, Go, Go, Go]),
        (method::SETTINGS, [Go, Go, Go, Go, Go, WrongState, Go]),
        (method::SET, [Go, Go, Go, Go, Go, Go, Go]),
        (method::RESTART, [Go, Go, Go, Go, Go, Go, Go]),
        (method::DOWN, [Go, Nothing, Go, Go, Go, Go, Go]),
        (method::UP, [Nothing, Go, Nothing, Nothing, Nothing, Nothing, Nothing]),
        (method::JOIN, [AlreadyJoined, AlreadyJoined, Go, Go, Go, WrongState, AlreadyJoined]),
        (method::LEAVE, [Go, Go, Nothing, Go, Go, WrongState, Go]),
        (method::LOCAL_LIST, [Go, Go, Go, Go, Go, WrongState, Go]),
        (method::LOCAL_ALLOW, [Go, Go, Go, Go, Go, WrongState, Go]),
        (method::LOCAL_DENY, [Go, Go, Go, Go, Go, WrongState, Go]),
    ];
    let states = [Running, Down, Unjoined, Revoked, Rejected, broken, backoff];
    for (method, verdicts) in table {
        for (state, verdict) in states.iter().zip(verdicts) {
            assert_eq!(gate(method, state, false), verdict, "{method} 在 {}", state.spelling());
        }
        // 节点正在变的时候：只读的和 `local.*` 照常，别的等它变完。
        let changes = matches!(method, method::SET | method::RESTART | method::DOWN | method::UP | method::JOIN | method::LEAVE);
        for moving in [Starting, restarting.clone(), Joining, Stopping] {
            let expected = if changes { WrongState } else { Go };
            assert_eq!(gate(method, &moving, false), expected, "{method} 在 {}", moving.spelling());
        }
    }
    // 静态模式没有 controller：谈不上加入和离开。
    for state in &states {
        assert_eq!(gate(method::JOIN, state, true), WrongState);
        assert_eq!(gate(method::LEAVE, state, true), WrongState);
    }
}

#[tokio::test]
async fn a_node_runs_restarts_inside_the_process_and_stays_down_when_told() {
    let core = Running::fixed(free_port());
    let mut client = core.client().await;
    running(&mut client).await;

    let status: LiveStatus = call(&mut client, method::STATUS, Value::Null).await.unwrap();
    assert_eq!((status.version.as_str(), status.name.as_str()), ("0.9.9", "laptop"));
    let report: PingReport = call(&mut client, method::PING, json!({"peer": "nobody", "count": 1})).await.unwrap();
    assert_eq!(report.outcome, PingOutcome::UnknownNode);
    let identity: Identity = call(&mut client, method::IDENTITY, Value::Null).await.unwrap();
    assert_eq!((identity.node.as_deref(), identity.fqdn.as_deref()), (Some("laptop"), Some("laptop.home.i3t")));
    assert_eq!((identity.controller, identity.virtual_ip), (None, Some("10.66.0.1".parse().unwrap())));
    assert_eq!(identity.public_key, core.state().key().unwrap().unwrap().public().to_string());
    let hosts: Hosts = call(&mut client, method::HOSTS, Value::Null).await.unwrap();
    assert!(hosts.block.contains("10.66.0.1") && hosts.block.contains("laptop.home.i3t"), "{}", hosts.block);

    // 改设置：写进配置文件，节点在进程内重启，这条连接一直在。
    let settings: Settings = call(&mut client, method::SETTINGS, Value::Null).await.unwrap();
    assert_eq!((settings.mtu, settings.network, settings.down, settings.can_exit), (i3t_vnet::DEFAULT_MTU, false, false, false));
    let changes = json!({"changes": [{"setting": "mtu", "value": "1300"}, {"setting": "can-exit", "value": "on"}]});
    assert_eq!(ok(&mut client, method::SET, changes).await, json!({"restarted": true}));
    running(&mut client).await;
    let settings: Settings = call(&mut client, method::SETTINGS, Value::Null).await.unwrap();
    assert_eq!((settings.mtu, settings.can_exit), (1300, true));
    assert_eq!(ok(&mut client, method::SET, set("can-forward", "on")).await, json!({"restarted": false}), "照收，什么也不改");
    assert_eq!(refused(&mut client, method::SET, set("mtu", "9")).await.0, ErrorCode::BadRequest);
    assert_eq!(refused(&mut client, method::SET, set("warp", "on")).await.0, ErrorCode::BadRequest);
    assert_eq!(refused(&mut client, method::SET, json!({"changes": []})).await.0, ErrorCode::BadRequest);

    // 停下：Core 留着，问得到它在哪个阶段，节点的状态问不到。
    assert_eq!(ok(&mut client, method::DOWN, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Down).await, CoreState::Down);
    assert_eq!(refused(&mut client, method::STATUS, Value::Null).await, (ErrorCode::WrongState, Some(CoreState::Down)));
    assert_eq!(ok(&mut client, method::DOWN, Value::Null).await, json!({}), "已经停着了");
    assert!(call::<Settings>(&mut client, method::SETTINGS, Value::Null).await.unwrap().down);
    assert_eq!(ok(&mut client, method::SET, set("mtu", "1280")).await, json!({"restarted": false}), "停着时不用重启");
    assert_eq!(ok(&mut client, method::RESTART, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Down).await, CoreState::Down, "重启之后还是停着");
    assert_eq!(ok(&mut client, method::UP, Value::Null).await, json!({}));
    running(&mut client).await;
    assert_eq!(ok(&mut client, method::UP, Value::Null).await, json!({}), "已经在运行了");
    assert!(!core.state().is_down().unwrap());

    assert_eq!(ok(&mut client, method::RESTART, Value::Null).await, json!({}));
    running(&mut client).await;
    assert!(call::<LiveStatus>(&mut client, method::STATUS, Value::Null).await.is_ok());
    // 静态模式谈不上加入和离开。
    assert_eq!(refused(&mut client, method::JOIN, json!({"token": "x"})).await.0, ErrorCode::WrongState);
    assert_eq!(refused(&mut client, method::LEAVE, Value::Null).await.0, ErrorCode::WrongState);

    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn the_down_switch_survives_a_new_process() {
    let core = Running::fixed(free_port());
    core.state().set_down(true).unwrap();
    let mut client = core.client().await;
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Down).await, CoreState::Down);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_core_that_has_not_joined_waits_and_joins_when_asked() {
    let core = Running::managed(None);
    let mut client = core.client().await;
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);
    assert_eq!(client.welcome().role, Role::Admin, "Core 自己的账户");
    let identity: Identity = call(&mut client, method::IDENTITY, Value::Null).await.unwrap();
    assert!(!identity.public_key.is_empty(), "密钥在 Core 启动时就有了");
    assert_eq!((identity.network, identity.node, identity.controller), (None, None, None));
    assert_eq!(refused(&mut client, method::STATUS, Value::Null).await, (ErrorCode::WrongState, Some(CoreState::Unjoined)));
    assert_eq!(ok(&mut client, method::HOSTS, Value::Null).await, json!({"block": ""}));
    assert_eq!(ok(&mut client, method::SET, set("can-relay", "on")).await, json!({"restarted": false}));
    assert_eq!(ok(&mut client, method::LEAVE, Value::Null).await, json!({}), "本来就没有加入");
    assert_eq!(ok(&mut client, method::UP, Value::Null).await, json!({}));

    // 不是令牌的文字：说它不是令牌，Core 回到原来的阶段；说明里没有那段文字。
    match call::<Value>(&mut client, method::JOIN, json!({"token": "hunter2-not-a-token"})).await {
        Err(CallError::Failed(failure)) => {
            assert_eq!(failure.code, ErrorCode::InvalidToken);
            assert!(!failure.message.contains("hunter2"), "{}", failure.message);
            // 握手时要的是英文：不管 Core 自己说哪种语言。
            assert_eq!(failure.message, crate::texts::texts_in(i3t_lang::Lang::English).not_a_token);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);

    // controller 不收这个令牌。
    let controller = FakeController::start().await;
    let token = |secret: &str| {
        EnrollToken { expected_key: None, controller: controller.info.address.clone(), key: controller.info.key, secret: secret.to_owned() }
            .to_string()
    };
    let (used, good) = (token("used"), token("good"));
    let serving = tokio::spawn(async move {
        let (mut stream, _) = controller.accept().await;
        let _: ToController = expect(&mut stream).await;
        write_message(&mut stream, &ToNode::Rejected { reason: "令牌已经用过".into(), cause: None }).await.unwrap();
        let (mut stream, _) = controller.accept().await;
        let ToController::Enroll { token, hello } = expect(&mut stream).await else { panic!("第一条消息不是 enroll") };
        write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(3)))).await.unwrap();
        let _: ToController = expect(&mut stream).await;
        // 留着监听：节点之后连它的长连接没有人接，按手上的 netmap 运行。
        (token, hello.declared.relay, controller)
    });
    assert_eq!(refused(&mut client, method::JOIN, json!({"token": used})).await.0, ErrorCode::EnrollFailed);

    let joined: Identity = call(&mut client, method::JOIN, json!({"token": good, "can_exit": true})).await.unwrap();
    let (secret, declared_relay, controller) = serving.await.unwrap();
    assert_eq!((secret.as_str(), declared_relay), ("good", true), "先前 set 的声明带上了");
    assert_eq!((joined.network.as_deref(), joined.node.as_deref()), (Some("home"), Some("laptop")));
    assert_eq!(joined.controller.as_deref(), Some(controller.info.address.as_str()));
    assert_eq!(joined.netmap.map(|netmap| netmap.version), Some(3));
    running(&mut client).await;
    let status: LiveStatus = call(&mut client, method::STATUS, Value::Null).await.unwrap();
    assert_eq!(status.network, "home");
    assert!(call::<Settings>(&mut client, method::SETTINGS, Value::Null).await.unwrap().can_exit);
    assert_eq!(refused(&mut client, method::JOIN, json!({"token": good})).await.0, ErrorCode::AlreadyJoined);

    // 离开：密钥留着，回到没有加入。
    assert_eq!(ok(&mut client, method::LEAVE, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);
    let after: Identity = call(&mut client, method::IDENTITY, Value::Null).await.unwrap();
    assert_eq!((after.public_key, after.network), (identity.public_key, None));
    assert_eq!(core.state().controller().unwrap(), None);

    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn browser_enrollment_distinguishes_aborted_from_unconfirmed_and_protects_recovery() {
    let core = Running::managed(None);
    let mut client = core.client().await;
    wait_for(&mut client, |state| *state == CoreState::Unjoined).await;
    let state = core.state();
    let device = state.key().unwrap().unwrap().public();
    let controller = FakeController::start().await;
    let mut token =
        EnrollToken { controller: "127.0.0.1:0".into(), key: controller.info.key, secret: "browser".into(), expected_key: Some(device) };
    let code = refused(&mut client, method::JOIN, json!({"token": token.to_string()})).await.0;
    assert_eq!(code, ErrorCode::EnrollAborted);
    assert!(state.pending_enrollment().unwrap().is_none());

    token.controller.clone_from(&controller.info.address);
    let serving = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut stream, _) = controller.accept().await;
            assert!(matches!(expect(&mut stream).await, ToController::Enroll { .. }));
        }
        // 一直无法核实结果。
        loop {
            let (mut stream, _) = controller.accept().await;
            assert!(matches!(expect(&mut stream).await, ToController::ResolveEnrollment { .. }));
            write_message(&mut stream, &ToNode::TryLater { reason: "暂时不可用".into() }).await.unwrap();
        }
    });
    let params = json!({"token": token.to_string()});
    assert_eq!(refused(&mut client, method::JOIN, params.clone()).await.0, ErrorCode::EnrollPending);
    wait_for(&mut client, |state| matches!(state, CoreState::Backoff { .. })).await;
    assert_eq!(refused(&mut client, method::JOIN, params).await.0, ErrorCode::EnrollPending);
    assert_eq!(refused(&mut client, method::LEAVE, Value::Null).await.0, ErrorCode::EnrollPending);
    assert!(state.pending_enrollment().unwrap().is_some());
    let identity: Identity = call(&mut client, method::IDENTITY, Value::Null).await.unwrap();
    assert!(identity.controller.is_none() && identity.network.is_none());
    assert_eq!(ok(&mut client, method::HOSTS, Value::Null).await, json!({"block": ""}));
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
    serving.abort();
}

#[tokio::test]
async fn interrupted_browser_enrollment_is_resolved_after_restart_without_storing_the_token() {
    let controller = FakeController::start().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), config(free_port())).unwrap();
    let state = StateDir::open(dir.path()).unwrap();
    let public = state.key_or_generate().unwrap().public();
    let token = EnrollToken {
        controller: controller.info.address.clone(),
        key: controller.info.key,
        secret: "only-in-memory".into(),
        expected_key: Some(public),
    };
    let serving = tokio::spawn(async move {
        // 两个请求都没有收到应答。Core 此时手上尚无快照。
        for _ in 0..2 {
            let (mut stream, key) = controller.accept().await;
            assert_eq!(key, public);
            let ToController::Enroll { token, .. } = expect(&mut stream).await else { panic!("应该先发 Enroll") };
            assert_eq!(token, "only-in-memory");
        }
        controller
    });
    let options = JoinOptions { can_relay: true, ..Default::default() };
    join::join(&state, &token.to_string(), options, &program()).await.expect_err("两份回包都丢了");
    let controller = serving.await.unwrap();
    let stored = std::fs::read_to_string(dir.path().join("enrollment.pending")).unwrap();
    assert!(!stored.contains(&token.secret) && !stored.contains(&token.to_string()));
    assert!(state.controller().unwrap().is_none());
    assert!(join::join(&state, &token.to_string(), options, &program()).await.is_err(), "待确认时禁止重新加入");
    let serving = tokio::spawn(async move {
        let (mut stream, key) = controller.accept().await;
        assert_eq!(key, public);
        let ToController::ResolveEnrollment { operation, hello } = expect(&mut stream).await else { panic!("重启后只核对原操作") };
        assert_eq!(operation.as_slice(), ring::digest::digest(&ring::digest::SHA256, b"only-in-memory").as_ref());
        assert!(hello.declared.relay);
        write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(4)))).await.unwrap();
        assert_eq!(expect::<ToController>(&mut stream).await, ToController::Ack { version: 4 });
        controller
    });
    let core = Running::start(dir, Source::Controller, None);
    let mut client = core.client().await;
    running(&mut client).await;
    let controller = serving.await.unwrap();
    assert_eq!(state.controller().unwrap(), Some(controller.info.clone()));
    assert_eq!(state.netmap().unwrap().unwrap().version, 4);
    assert!(state.pending_enrollment().unwrap().is_none());
    assert!(Config::load(&state.config_path()).unwrap().declare.relay);
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn the_token_file_joins_a_node_that_never_joined() {
    let controller = FakeController::start().await;
    let token = EnrollToken {
        expected_key: None,
        controller: controller.info.address.clone(),
        key: controller.info.key,
        secret: "from-file".into(),
    };
    let serving = tokio::spawn(async move {
        let (mut stream, _) = controller.accept().await;
        let ToController::Enroll { token, .. } = expect(&mut stream).await else { panic!("第一条消息不是 enroll") };
        write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(1)))).await.unwrap();
        let _: ToController = expect(&mut stream).await;
        (token, controller)
    });
    let core = Running::managed(Some(&token.to_string()));
    let mut client = core.client().await;
    running(&mut client).await;
    let (secret, _controller) = serving.await.unwrap();
    assert_eq!(secret, "from-file");
    assert!(core.state().controller().unwrap().is_some());
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_token_file_that_is_not_a_token_is_given_up_and_the_core_keeps_waiting() {
    let core = Running::managed(Some("not-a-token"));
    let mut client = core.client().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_revoked_node_stays_up_and_can_leave() {
    // 已经加入过的节点：controller 在长连接上说它被吊销了。启动时还带着一个能用的 `--join-token-file` 令牌（同一个
    // controller 的）：加入过的节点不用它，离开之后也不拿它自己加入回来。
    let controller = FakeController::start().await;
    let token = EnrollToken {
        expected_key: None,
        controller: controller.info.address.clone(),
        key: controller.info.key,
        secret: "reusable".into(),
    };
    let core = {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), config(free_port())).unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        state.key_or_generate().unwrap();
        state.save_controller(&controller.info).unwrap();
        state.save_netmap(&netmap(1)).unwrap();
        Running::start(dir, Source::Controller, Some(&token.to_string()))
    };
    let serving = tokio::spawn(async move {
        let (mut stream, _) = controller.accept().await;
        let _: ToController = expect(&mut stream).await;
        write_message(&mut stream, &ToNode::Revoked).await.unwrap();
        // 节点这时可能正好在发上报，把它读掉，直到连接被节点关闭：留着没读的就关，对面收到的是连接被重置，不是这句话。
        while read_message::<_, ToController>(&mut stream).await.is_ok_and(|message| message.is_some()) {}
        controller
    });
    let mut client = core.client().await;
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Revoked).await, CoreState::Revoked);
    let _controller = serving.await.unwrap();
    assert_eq!(refused(&mut client, method::STATUS, Value::Null).await, (ErrorCode::WrongState, Some(CoreState::Revoked)));
    assert!(call::<Identity>(&mut client, method::IDENTITY, Value::Null).await.unwrap().network.is_some(), "记录还在");
    assert_eq!(ok(&mut client, method::UP, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Revoked).await, CoreState::Revoked, "不会自己再去连");
    assert_eq!(ok(&mut client, method::LEAVE, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);
    // 拿令牌去加入的话这时在 `joining`：controller 收下连接却不回答。
    tokio::time::sleep(Duration::from_millis(300)).await;
    let state: CoreState = call(&mut client, method::STATE, Value::Null).await.unwrap();
    assert_eq!(state, CoreState::Unjoined, "被吊销过的节点不拿 --join-token-file 的令牌自己加入回来");
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_node_whose_key_is_gone_waits_to_join_again_instead_of_spinning() {
    // 加入过的节点，controller 不回答（节点照样起来，离线运行）。
    let controller = FakeController::start().await;
    let core = {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), config(free_port())).unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        state.key_or_generate().unwrap();
        state.save_controller(&controller.info).unwrap();
        state.save_netmap(&netmap(1)).unwrap();
        Running::start(dir, Source::Controller, None)
    };
    let mut client = core.client().await;
    running(&mut client).await;
    std::fs::remove_file(core.dir.path().join("node.key")).unwrap();
    assert_eq!(ok(&mut client, method::RESTART, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined, "密钥没了要重新加入");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let state: CoreState = call(&mut client, method::STATE, Value::Null).await.unwrap();
    assert_eq!(state, CoreState::Unjoined, "停在这里等，不反复去起节点");
    let identity: Identity = call(&mut client, method::IDENTITY, Value::Null).await.unwrap();
    assert!(identity.public_key.is_empty() && identity.network.is_some(), "能读的照样给");
    drop((client, controller));
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_broken_netmap_holds_the_node_back_and_status_still_says_who_it_is() {
    let core = {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), config(free_port())).unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        state.key_or_generate().unwrap();
        state.save_controller(&ControllerInfo { address: "127.0.0.1:9".into(), key: NodeKey::generate().unwrap().public() }).unwrap();
        std::fs::write(dir.path().join("netmap.json"), b"{ not json").unwrap();
        Running::start(dir, Source::Controller, None)
    };
    let mut client = core.client().await;
    assert!(matches!(wait_for(&mut client, |state| matches!(state, CoreState::Backoff { .. })).await, CoreState::Backoff { .. }));
    let identity: Identity = call(&mut client, method::IDENTITY, Value::Null).await.unwrap();
    assert!(!identity.public_key.is_empty(), "坏了的 netmap 不挡住公钥");
    assert_eq!(identity.controller.as_deref(), Some("127.0.0.1:9"));
    assert_eq!(identity.network, None);
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_broken_configuration_is_reported_and_repaired_through_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, format!("{}\n[performance]\nthreads = 0\n", config(free_port()).replace("enabled = false", "mtu = 99999")))
        .unwrap();
    let core = Running::start(dir, Source::Controller, None);
    let mut client = core.client().await;
    let state = wait_for(&mut client, |state| matches!(state, CoreState::ConfigError { .. })).await;
    let CoreState::ConfigError { message, path: reported } = state.clone() else { unreachable!() };
    assert_eq!(reported, path.display().to_string());
    assert!(!message.is_empty());
    for method in [method::SETTINGS, method::LOCAL_LIST] {
        assert_eq!(refused(&mut client, method, Value::Null).await, (ErrorCode::WrongState, Some(state.clone())), "{method}");
    }
    assert_eq!(refused(&mut client, method::JOIN, json!({"token": "x"})).await.0, ErrorCode::WrongState);
    assert!(call::<Identity>(&mut client, method::IDENTITY, Value::Null).await.is_ok());

    // 一项一项地修：还有别的错时照样写进去，Core 按新的配置再看一遍（说它重启了），接着停在这个阶段；都修好之后往下走。
    assert_eq!(ok(&mut client, method::SET, set("mtu", "1400")).await, json!({"restarted": true}));
    assert!(matches!(wait_for(&mut client, |state| matches!(state, CoreState::ConfigError { .. })).await, CoreState::ConfigError { .. }));
    assert!(std::fs::read_to_string(&path).unwrap().contains("mtu = 1400"));
    let text = std::fs::read_to_string(&path).unwrap().replace("threads = 0", "threads = 1");
    std::fs::write(&path, text).unwrap();
    assert_eq!(ok(&mut client, method::RESTART, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);
    assert_eq!(call::<Settings>(&mut client, method::SETTINGS, Value::Null).await.unwrap().mtu, 1400);

    // 不是 TOML 的文件 `set` 改不了，只能手工改。
    std::fs::write(&path, "port = = 1\n").unwrap();
    assert_eq!(ok(&mut client, method::RESTART, Value::Null).await, json!({}));
    wait_for(&mut client, |state| matches!(state, CoreState::ConfigError { .. })).await;
    assert_eq!(refused(&mut client, method::SET, set("mtu", "1400")).await.0, ErrorCode::BadRequest);
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

/// 节点没能起来：停在 `backoff`，说得出原因和什么时候再试，本机接口照常能用。
async fn held_back(client: &mut Client) {
    let state = wait_for(client, |state| matches!(state, CoreState::Backoff { .. })).await;
    let CoreState::Backoff { message, retry_at } = state else { unreachable!() };
    assert!(!message.is_empty());
    assert!(parse_timestamp(&retry_at).is_some(), "{retry_at}");
    assert_eq!(refused(client, method::STATUS, Value::Null).await.0, ErrorCode::WrongState);
    assert!(call::<Settings>(client, method::SETTINGS, Value::Null).await.is_ok(), "本机接口一直能用");
}

// Windows 上节点绑得上别的套接字占着的端口，造不出这种失败。
#[cfg(unix)]
#[tokio::test]
async fn a_port_in_use_is_retried_until_it_is_free() {
    // 两个通配地址都占上：节点绑的是双栈的端口（系统允许的话），各个系统上它和哪一个冲突不一样。
    let taken = std::net::UdpSocket::bind("[::]:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let taken = (taken, std::net::UdpSocket::bind(("0.0.0.0", port)).ok());
    let core = Running::fixed(port);
    let mut client = core.client().await;
    held_back(&mut client).await;
    drop(taken);
    running(&mut client).await;
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn a_node_that_cannot_start_is_retried_until_it_can() {
    // 静态模式的 netmap 文件还不在：读不到它不是配置有误，过一会儿再试。
    let core = Running::fixed(free_port());
    let file = core.dir.path().join("static.json");
    let netmap = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let mut client = core.client().await;
    held_back(&mut client).await;
    // 有人要它马上再试，也还是起不来。
    assert_eq!(ok(&mut client, method::RESTART, Value::Null).await, json!({}));
    held_back(&mut client).await;
    std::fs::write(&file, netmap).unwrap();
    running(&mut client).await;
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[cfg(unix)]
#[tokio::test]
async fn the_access_list_is_changed_through_the_core_and_applies_at_once() {
    let core = Running::managed(None);
    let mut client = core.client().await;
    wait_for(&mut client, |state| *state == CoreState::Unjoined).await;
    assert_eq!(ok(&mut client, method::LOCAL_LIST, Value::Null).await, json!([]));
    assert_eq!(
        refused(&mut client, method::LOCAL_ALLOW, json!({"account": "i3t-no-such-user-0xdead", "role": "reader"})).await.0,
        ErrorCode::BadRequest,
        "找不到的账户不写进去"
    );
    assert_eq!(refused(&mut client, method::LOCAL_ALLOW, json!({"account": "root", "role": "admin"})).await.0, ErrorCode::BadRequest);
    assert_eq!(ok(&mut client, method::LOCAL_ALLOW, json!({"account": "root", "role": "operator"})).await, json!({}));
    assert_eq!(ok(&mut client, method::LOCAL_LIST, Value::Null).await, json!([{"account": "root", "role": "operator", "resolved": "u:0"}]));
    assert_eq!(ok(&mut client, method::LOCAL_ALLOW, json!({"account": "root", "role": "reader"})).await, json!({}), "换一个角色");
    let listed: Vec<LocalEntry> = call(&mut client, method::LOCAL_LIST, Value::Null).await.unwrap();
    assert_eq!(listed.iter().map(|entry| entry.role).collect::<Vec<_>>(), [Role::Reader]);
    assert_eq!(Config::load(&core.state().config_path()).unwrap().local.readers, ["root"]);
    assert_eq!(ok(&mut client, method::LOCAL_DENY, json!({"account": "root"})).await, json!({"removed": true}));
    assert_eq!(ok(&mut client, method::LOCAL_DENY, json!({"account": "root"})).await, json!({"removed": false}));
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[cfg(unix)]
#[tokio::test]
async fn a_second_core_on_the_same_state_directory_refuses_to_start() {
    let core = Running::managed(None);
    let mut client = core.client().await;
    wait_for(&mut client, |state| *state == CoreState::Unjoined).await;
    let setup = Setup {
        state: core.state(),
        source: Source::Controller,
        program: program(),
        supervisor: None,
        join_token: None,
        runtime: node_runtime,
        on_config: Box::new(|_| {}),
        logs: None,
    };
    let error = run(setup, std::future::pending()).await.unwrap_err();
    assert!(error.is::<local::AlreadyServed>(), "{error:#}");
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined, "第一个不受影响");
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

#[tokio::test]
async fn changing_settings_while_the_token_file_waits_to_retry_does_not_join_again_at_once() {
    let controller = FakeController::start().await;
    let token = EnrollToken {
        expected_key: None,
        controller: controller.info.address.clone(),
        key: controller.info.key,
        secret: "from-file".into(),
    };
    // 每次加入时 controller 接到连接的时刻。
    let attempts = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let counted = Arc::clone(&attempts);
    // controller 一接上就断开：加入不成，Core 隔一会儿再试。
    let serving = tokio::spawn(async move {
        loop {
            let (tcp, _) = controller.listener.accept().await.unwrap();
            lock(&counted).push(Instant::now());
            drop(tcp);
        }
    });
    let core = Running::managed(Some(&token.to_string()));
    let mut client = core.client().await;
    let deadline = Instant::now() + WAIT;
    while lock(&attempts).is_empty() {
        assert!(Instant::now() < deadline, "Core 没有拿令牌去加入");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_for(&mut client, |state| *state == CoreState::Unjoined).await;
    for mtu in ["1400", "1380", "1360"] {
        ok(&mut client, method::SET, set("mtu", mtu)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    // 不数次数，看间隔：机器慢时，到这里可能已经过了 FIRST_RETRY，到点的重试是该有的。Core 在连接断开之后才定下次的
    // 时间，等的时间从 FIRST_RETRY 起每次翻倍，所以第几次间隔至少就是第几个等待时间，机器慢只会隔得更久。改设置让它
    // 提前去加入（不管是不等了，还是退避从头算），总有一次隔得不够。
    let gaps: Vec<Duration> = lock(&attempts).windows(2).map(|pair| pair[1] - pair[0]).collect();
    let waits: Vec<Duration> =
        std::iter::successors(Some(FIRST_RETRY), |wait| Some((*wait * 2).min(LONGEST_RETRY))).take(gaps.len()).collect();
    assert!(
        gaps.iter().zip(&waits).all(|(gap, wait)| gap >= wait),
        "改设置不该让 Core 提前再去加入：两次加入隔了 {gaps:?}，至少该隔 {waits:?}"
    );
    serving.abort();
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

/// controller 说离线的网关列在候选里，但不能新选：选了本机马上断网。它上线以后才轮到别的检查
/// （这里的配置没开虚拟网卡，被配置检查拦下，不会真的去装阻断）。
#[tokio::test]
async fn an_offline_gateway_cannot_be_chosen() {
    let core = Running::fixed(free_port());
    let mut client = core.client().await;
    running(&mut client).await;
    let file = core.dir.path().join("static.json");
    let gateway = NodeKey::generate().unwrap().public();
    let write = |offline: bool| {
        let mut map = serde_json::to_value(netmap(2)).unwrap();
        map["peers"] =
            json!([{ "id": 2, "key": gateway, "name": "office", "virtual_ip": "10.66.0.2", "inbound": false, "outbound": false }]);
        map["internet"] = json!({ "gateways": [2], "clients": [], "offline": if offline { json!([2]) } else { json!([]) } });
        std::fs::write(&file, serde_json::to_vec(&map).unwrap()).unwrap();
    };
    let message = |result: Result<Value, CallError>| match result {
        Err(CallError::Failed(failure)) => (failure.code, failure.message),
        other => panic!("选出口应该被拒绝：{other:?}"),
    };
    write(true);
    let settings: Settings = call(&mut client, method::SETTINGS, Value::Null).await.unwrap();
    assert_eq!((settings.exit_candidates, settings.exit_offline), (vec![2], vec![2]));
    let (code, said) = message(call(&mut client, method::SET, set("exit-node", "2")).await);
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(said.contains("offline"), "{said}");
    write(false);
    let (_, said) = message(call(&mut client, method::SET, set("exit-node", "2")).await);
    assert!(!said.contains("offline"), "{said}");
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}

/// 公司模式锁着（包括还在清理）时，Core 不关虚拟网卡、不关防火墙管理、不离开网络：解锁要用前两样，离开了也解不开锁。
/// 拒绝发生在停下节点、改配置、删网络记录之前；锁解开之后照常。测试里节点不碰系统：标记在节点起来之后才写，
/// 被拒绝的请求不会让节点重启，解开之后才让它离开。
#[tokio::test]
async fn a_locked_core_keeps_what_unlocking_needs_and_its_network() {
    let controller = FakeController::start().await;
    let core = {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), config(free_port())).unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        state.key_or_generate().unwrap();
        state.save_controller(&controller.info).unwrap();
        state.save_netmap(&netmap(1)).unwrap();
        Running::start(dir, Source::Controller, None)
    };
    let mut client = core.client().await;
    running(&mut client).await;
    let marker = core.dir.path().join("internet.active");
    let config_before = std::fs::read_to_string(core.dir.path().join("config.toml")).unwrap();
    let message = |result: Result<Value, CallError>| match result {
        Err(CallError::Failed(failure)) => (failure.code, failure.message),
        other => panic!("应该被拒绝：{other:?}"),
    };
    for phase in ["client", "releasing"] {
        std::fs::write(&marker, phase).unwrap();
        for (setting, value) in [("network", "off"), ("firewall", "off")] {
            let (code, said) = message(call(&mut client, method::SET, set(setting, value)).await);
            assert_eq!(code, ErrorCode::BadRequest, "{phase} {setting}");
            assert!(said.contains("exit-node off"), "{said}");
        }
        // 关掉的那一项写在后面才算：先关再开不是关。
        let both = json!({"changes": [{"setting": "network", "value": "off"}, {"setting": "firewall", "value": "off"}]});
        assert_eq!(message(call(&mut client, method::SET, both).await).0, ErrorCode::BadRequest);
        let (code, said) = message(call(&mut client, method::LEAVE, Value::Null).await);
        assert_eq!(code, ErrorCode::BadRequest, "{phase} leave");
        assert!(said.contains("exit-node off"), "{said}");
        assert_eq!(wait_for(&mut client, |state| *state == CoreState::Running).await, CoreState::Running, "节点没停");
        assert!(core.state().controller().unwrap().is_some(), "网络的记录还在");
        assert_eq!(std::fs::read_to_string(core.dir.path().join("config.toml")).unwrap(), config_before, "配置没改");
    }
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(ok(&mut client, method::LEAVE, Value::Null).await, json!({}));
    assert_eq!(wait_for(&mut client, |state| *state == CoreState::Unjoined).await, CoreState::Unjoined);
    drop(client);
    assert_eq!(core.shut_down().await, Outcome::Stopped);
}
