//! 加入网络：`i3t join` 做的事。

use anyhow::ensure;
use i3t_model::Netmap;
use i3t_model::control::{Declared, EnrollToken, Hello, InternetTip, PROTOCOL_REVISION, ToController};
use i3t_proto::PublicKey;
use ring::digest;
use serde::{Deserialize, Serialize};

use crate::config::{Capability, Change, Config};
use crate::control;
use crate::program::Program;
use crate::state::{ControllerInfo, StateDir};

/// 加入没有成的原因里，重试也没有用的两种：别的（连不上 controller、它暂时有故障）过一会儿可能就好了。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JoinRefusal {
    /// 给的那段文字不是注册令牌。
    #[error("{0}")]
    NotAToken(String),
    /// controller 拒绝了这个令牌（用过了、过期了、不认识）。
    #[error("{0}")]
    Rejected(String),
}

/// 加入时在命令行上给出的本地声明。没有给的保持配置文件里原来的值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct JoinOptions {
    pub can_exit: bool,
    pub can_relay: bool,
}

/// 只记录核实已发注册所需的信息。它不能发起注册，也不能用来轮询或批准申请。
#[derive(Serialize, Deserialize)]
pub(crate) struct PendingEnrollment {
    controller: ControllerInfo,
    device: PublicKey,
    operation: [u8; 32],
    options: JoinOptions,
}

impl PendingEnrollment {
    /// 只有原来的设备向原来的 controller 核对结果。没有原令牌时绝不重发 Enroll。
    pub(crate) async fn resolve(&self, state: &StateDir, program: &Program) -> anyhow::Result<Netmap> {
        let Some(key) = state.key()?.filter(|key| key.public() == self.device) else {
            state.discard_enrollment(&self.controller, self.operation)?;
            return Err(JoinRefusal::Rejected(crate::texts::texts().enroll_wrong_device.to_owned()).into());
        };
        let config = join_config(state, self.options)?;
        let request = ToController::ResolveEnrollment { operation: self.operation, hello: first_hello(&config, program) };
        let outcome = control::enrollment_exchange(&self.controller, &key, request, || Ok(())).await;
        self.finish(state, &config, outcome)
    }

    fn finish(&self, state: &StateDir, config: &Config, outcome: anyhow::Result<Netmap>) -> anyhow::Result<Netmap> {
        match outcome {
            Ok(mut netmap) => {
                persist(state, config, self.options, &self.controller, self.device, &mut netmap, Some(self.operation))?;
                state.clear_enrollment()?;
                Ok(netmap)
            }
            Err(error) => {
                // 只有明确拒绝才能结束。超时、断线、TryLater 甚至可能发生在数据库已提交之后。
                if error.is::<JoinRefusal>() {
                    state.discard_enrollment(&self.controller, self.operation)?;
                }
                Err(error)
            }
        }
    }
}

/// 用注册令牌加入网络，把结果存进状态目录，返回 controller 给的第一份 netmap。
///
/// 顺序是先写本地的东西（密钥、配置文件、声明），再去找 controller。注册成功之后才记下 controller 是谁，
/// 所以失败了可以原样重来；controller 认得同一公钥、同一令牌的重试。
///
/// # Errors
///
/// 令牌无效、状态目录不可写、无法连接 controller，或 controller 拒绝注册。令牌无效和被拒绝是 [`JoinRefusal`]。
pub async fn join(state: &StateDir, token: &str, options: JoinOptions, program: &Program) -> anyhow::Result<Netmap> {
    // 令牌解析的细节（模型里的原话）对使用者没有用：说清楚它不是令牌、令牌从哪里来就够了。
    let token: EnrollToken = token.trim().parse().map_err(|_| JoinRefusal::NotAToken(crate::texts::texts().not_a_token.to_owned()))?;
    enroll(state, token, options, program).await
}

pub(crate) async fn enroll(state: &StateDir, token: EnrollToken, options: JoinOptions, program: &Program) -> anyhow::Result<Netmap> {
    ensure!(state.pending_enrollment()?.is_none(), crate::texts::texts().enroll_pending);
    let key = state.key_or_generate()?;
    let controller = ControllerInfo { address: token.controller, key: token.key };
    let config = join_config(state, options)?;
    let hello = first_hello(&config, program);
    if let Some(device) = token.expected_key {
        if key.public() != device {
            return Err(JoinRefusal::Rejected(crate::texts::texts().enroll_wrong_device.to_owned()).into());
        }
        let operation = digest::digest(&digest::SHA256, token.secret.as_bytes()).as_ref().try_into().expect("SHA-256 固定 32 字节");
        let pending = PendingEnrollment { controller, device, operation, options };
        let request = ToController::Enroll { token: token.secret, hello };
        let outcome = control::enrollment_exchange(&pending.controller, &key, request, || state.save_enrollment(&pending)).await;
        return pending.finish(state, &config, outcome);
    }
    let mut netmap = control::enroll(&controller, &key, &token.secret, hello).await?;
    persist(state, &config, options, &controller, key.public(), &mut netmap, None)?;
    Ok(netmap)
}

fn join_config(state: &StateDir, options: JoinOptions) -> anyhow::Result<Config> {
    let config_path = state.config_path();
    Config::write_template_if_missing(&config_path)?;
    // 声明的能力先只放进这次的自我介绍里：controller 不收、连不上时配置文件不变。
    let mut config = Config::load(&config_path)?;
    config.declare.exit |= options.can_exit;
    config.declare.relay |= options.can_relay;

    Ok(config)
}

fn persist(
    state: &StateDir,
    config: &Config,
    options: JoinOptions,
    controller: &ControllerInfo,
    device: PublicKey,
    netmap: &mut Netmap,
    operation: Option<[u8; 32]>,
) -> anyhow::Result<()> {
    let config_path = state.config_path();
    let declared = [(Capability::Exit, options.can_exit), (Capability::Relay, options.can_relay)];
    for (capability, _) in declared.into_iter().filter(|&(_, on)| on) {
        Config::set_declared(&config_path, capability, true)?;
    }
    // 同一网络关闭后保留的解析器和访问偏好不能带入新网络，节点编号也仅在原 controller 内有效。
    // 让 controller 选出口的许可是给原来那个网络的管理员的。
    let defaults = crate::config::Network::default();
    if config.network.exit_node.is_some()
        || config.network.exit_dns.is_some()
        || config.network.exit_mode != defaults.exit_mode
        || config.network.exit_allow_lan != defaults.exit_allow_lan
        || config.network.exit_control
    {
        Config::apply(
            &config_path,
            &[
                Change::ExitNode(None),
                Change::ExitDns(None),
                Change::ExitMode(defaults.exit_mode),
                Change::ExitAllowLan(defaults.exit_allow_lan),
                Change::ExitControl(false),
            ],
        )?;
    }
    state.save_snapshot(controller, device, netmap, operation)
}

/// 注册时的自我介绍。配置里还留着的选出口的许可是给上一个网络的（注册成功后由 [`persist`] 去掉），不能报给这一个。
fn first_hello(config: &Config, program: &Program) -> Hello {
    let mut hello = hello(config, program);
    hello.declared.exit_control = false;
    hello
}

/// 这个节点现在的自我介绍。
#[must_use]
pub fn hello(config: &Config, program: &Program) -> Hello {
    Hello {
        version: program.version.to_string(),
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        declared: Declared {
            internet_gateway: config.gateway.is_some(),
            internet_managed: cfg!(target_os = "linux")
                && config.declare.exit
                && config.network.exit_node.is_none()
                && config.network.enabled
                && config.network.firewall,
            exit_control: config.network.exit_control,
            ..config.declare.into()
        },
        port: config.port,
        hostname: hostname(),
        protocol: PROTOCOL_REVISION,
        self_update: Some(program.self_update()),
        throughput_tests: config.tests.throughput,
        // 连接每次发之前从状态目录里现读（`control::Worker::hello`）。注册时的节点还没有确认过任何授权。
        internet: InternetTip::default(),
    }
}

/// 这台机器的主机名。controller 用它给新节点起名字；系统给的不是合法的文字时当作没有。
fn hostname() -> String {
    gethostname::gethostname().into_string().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use i3t_model::control::{SelfUpdate, ToController, ToNode};
    use i3t_model::update::{Platform, SelfUpdateBlocker, Version};

    use super::*;
    use crate::control::testing::{FakeController, expect, netmap};
    use crate::control::write_message;

    fn program() -> Program {
        Program { version: Version::new(0, 4, 2), path: "/opt/i3t/i3t".into(), blocker: None }
    }

    fn token_for(controller: &FakeController) -> String {
        EnrollToken {
            expected_key: None,
            controller: controller.info.address.clone(),
            key: controller.info.key,
            secret: "s3cret".to_owned(),
        }
        .to_string()
    }

    #[tokio::test]
    async fn join_enrolls_declares_and_persists() {
        let controller = FakeController::start().await;
        let token = token_for(&controller);
        let expected_controller = controller.info.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = controller.accept().await;
            let ToController::Enroll { token, hello } = expect(&mut stream).await else { panic!("第一条消息不是 enroll") };
            write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(1)))).await.unwrap();
            let _: ToController = expect(&mut stream).await;
            (token, hello)
        });

        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let options = JoinOptions { can_exit: true, ..JoinOptions::default() };
        let received = join(&state, &token, options, &program()).await.unwrap();
        let (secret, hello) = server.await.unwrap();

        assert_eq!(received.version, 1);
        assert_eq!(secret, "s3cret");
        assert!(hello.declared.exit && !hello.declared.relay);
        assert_eq!(hello.declared.internet_managed, cfg!(target_os = "linux"));
        assert!(!hello.declared.internet_gateway);
        assert_eq!(hello.port, 20330);
        assert_eq!((hello.version.as_str(), hello.protocol, hello.self_update), ("0.4.2", PROTOCOL_REVISION, Some(SelfUpdate::ABLE)));
        assert_eq!(state.controller().unwrap(), Some(expected_controller));
        assert_eq!(state.netmap().unwrap().unwrap().version, 1);
        assert!(Config::load(&state.config_path()).unwrap().declare.exit);
    }

    /// 正常的换网：先 `exit-node off`（它留着本机填的解析器），离开，再加入别的网络。上个公司的解析器不能带过去。
    #[tokio::test]
    async fn joining_another_network_drops_the_old_company_resolver() {
        let controller = FakeController::start().await;
        let token = token_for(&controller);
        let server = tokio::spawn(async move {
            let (mut stream, _) = controller.accept().await;
            let ToController::Enroll { hello, .. } = expect(&mut stream).await else { panic!("第一条消息不是 enroll") };
            assert!(!hello.declared.exit_control, "许可给的是上一个网络");
            write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(1)))).await.unwrap();
            let _: ToController = expect(&mut stream).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        std::fs::write(
            state.config_path(),
            "[network]\nexit_node = 2\nexit_dns = '11.22.33.44'\nexit_mode = 'subnets'\nexit_allow_lan = false\nexit_control = true\n",
        )
        .unwrap();
        Config::apply(&state.config_path(), &[Change::ExitNode(None)]).unwrap();
        let kept = Config::load(&state.config_path()).unwrap();
        assert!(kept.network.exit_dns.is_some(), "exit-node off 留着解析器");
        assert!(super::hello(&kept, &program()).declared.exit_control, "在原来的网络里照常报给 controller");
        state.forget_network().unwrap();
        join(&state, &token, JoinOptions::default(), &program()).await.unwrap();
        server.await.unwrap();
        let network = Config::load(&state.config_path()).unwrap().network;
        assert_eq!(network, crate::config::Network::default());
    }

    #[test]
    fn hello_says_who_the_program_is_and_why_it_cannot_update_itself() {
        let blocked = Program { blocker: Some(SelfUpdateBlocker::ReadOnlyDir), ..program() };
        let hello = hello(&Config::default(), &blocked);
        assert_eq!(hello.self_update, Some(SelfUpdate { able: false, blocker: Some(SelfUpdateBlocker::ReadOnlyDir) }));
        assert_eq!(hello.platform, Platform::current().as_str(), "平台名和发布清单里的写法一致，controller 靠它挑包");
        assert_eq!(hello.hostname, gethostname::gethostname().to_string_lossy());
    }

    #[tokio::test]
    async fn browser_enrollment_retries_an_incomplete_snapshot_but_never_reuses_a_removed_node() {
        for removed in [false, true] {
            let controller = FakeController::start().await;
            let dir = tempfile::tempdir().unwrap();
            let state = StateDir::open(dir.path()).unwrap();
            let device = state.key_or_generate().unwrap().public();
            let token = EnrollToken {
                controller: controller.info.address.clone(),
                key: controller.info.key,
                expected_key: Some(device),
                secret: "browser".to_owned(),
            };
            let serving = tokio::spawn(async move {
                let (mut stream, _) = controller.accept().await;
                assert!(matches!(expect(&mut stream).await, ToController::Enroll { .. }));
                write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(1)))).await.unwrap();
                assert_eq!(expect::<ToController>(&mut stream).await, ToController::Ack { version: 1 });
                let (mut stream, _) = controller.accept().await;
                assert!(matches!(expect(&mut stream).await, ToController::ResolveEnrollment { .. }));
                write_message(&mut stream, &ToNode::TryLater { reason: "暂不可用".into() }).await.unwrap();
                let (mut stream, _) = controller.accept().await;
                assert!(matches!(expect(&mut stream).await, ToController::ResolveEnrollment { .. }));
                if removed {
                    write_message(&mut stream, &ToNode::Rejected { reason: "已删除".into(), cause: None }).await.unwrap();
                } else {
                    write_message(&mut stream, &ToNode::Snapshot(Box::new(netmap(2)))).await.unwrap();
                    assert_eq!(expect::<ToController>(&mut stream).await, ToController::Ack { version: 2 });
                }
            });
            // 让首次保存只写成 controller.json。重启必须先核实结果，不能拿半份记录当作本地已加入。
            let path = dir.path().join("netmap.json");
            std::fs::create_dir(&path).unwrap();
            join(&state, &token.to_string(), JoinOptions::default(), &program()).await.unwrap_err();
            assert!(state.controller().unwrap().is_some());
            std::fs::remove_dir(&path).unwrap();
            let state = StateDir::open(dir.path()).unwrap();
            let pending = state.pending_enrollment().unwrap().unwrap();
            let temporary = pending.resolve(&state, &program()).await.unwrap_err();
            assert!(!temporary.is::<JoinRefusal>());
            let pending = state.pending_enrollment().unwrap().unwrap();
            let result = pending.resolve(&state, &program()).await;
            serving.await.unwrap();
            assert!(state.pending_enrollment().unwrap().is_none());
            if removed {
                assert!(result.unwrap_err().is::<JoinRefusal>());
                assert!(state.controller().unwrap().is_none() && state.netmap().unwrap().is_none());
            } else {
                assert_eq!(result.unwrap().version, 2);
                assert_eq!(state.netmap().unwrap().unwrap().version, 2);
            }
        }
    }

    #[tokio::test]
    async fn browser_enrollment_rejects_a_changed_local_key_before_connecting() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let controller = FakeController::start().await;
        let mut token: EnrollToken = token_for(&controller).parse().unwrap();
        let other = PublicKey::from_bytes([5; 32]);
        token.expected_key = Some(other);
        let options = JoinOptions::default();
        let err = join(&state, &token.to_string(), options, &program()).await.unwrap_err();
        assert!(err.is::<JoinRefusal>());
        assert!(state.pending_enrollment().unwrap().is_none());
        let pending = PendingEnrollment { controller: controller.info.clone(), device: other, operation: [4; 32], options };
        state.save_enrollment(&pending).unwrap();
        assert!(pending.resolve(&state, &program()).await.unwrap_err().is::<JoinRefusal>());
        assert!(state.pending_enrollment().unwrap().is_none());
    }

    #[tokio::test]
    async fn a_refused_join_leaves_no_controller_behind() {
        let controller = FakeController::start().await;
        let token = token_for(&controller);
        tokio::spawn(async move {
            let (mut stream, _) = controller.accept().await;
            let _: ToController = expect(&mut stream).await;
            write_message(&mut stream, &ToNode::Rejected { reason: "令牌过期".into(), cause: None }).await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let error = join(&state, &token, JoinOptions::default(), &program()).await.unwrap_err();
        assert!(format!("{error:#}").contains("令牌过期"));
        assert!(matches!(error.downcast_ref(), Some(JoinRefusal::Rejected(_))), "{error:?}");
        assert_eq!(state.controller().unwrap(), None);
        assert!(state.netmap().unwrap().is_none());
    }

    #[tokio::test]
    async fn text_that_is_not_a_token_is_explained() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let error = join(&state, "hello", JoinOptions::default(), &program()).await.unwrap_err();
        assert!(format!("{error:#}").contains("i3t-"));
        assert!(matches!(error.downcast_ref(), Some(JoinRefusal::NotAToken(_))), "{error:?}");
    }
}
