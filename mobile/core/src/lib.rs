//! Android 客户端的 JNI 接口。
#![cfg(target_os = "android")]

use std::os::fd::BorrowedFd;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, ensure};
use i3t_agent::android::{self, Node};
use i3t_agent::state::StateDir;
use i3t_login::{AddressError, Device, Error as LoginError, JoinUrl, Outcome, Request};
use i3t_model::local::{Link, PingReport};
use i3t_model::login::ProblemCode;
use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JObject, JString};
use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

struct Pairing {
    request: Request,
    fingerprint: String,
    name: String,
    cancel: oneshot::Sender<()>,
    result: JoinHandle<anyhow::Result<()>>,
}

struct Probe {
    id: u64,
    task: JoinHandle<PingReport>,
}

struct Client {
    state: StateDir,
    runtime: Runtime,
    pairing: Option<Pairing>,
    node: Option<Node>,
    probe: Option<Probe>,
    next_probe: u64,
}

impl Client {
    fn open(path: &str) -> anyhow::Result<Self> {
        let state = StateDir::open(path)?;
        let runtime = Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        Ok(Self { state, runtime, pairing: None, node: None, probe: None, next_probe: 0 })
    }

    fn enroll(&self, token: &str) -> anyhow::Result<()> {
        self.runtime.block_on(i3t_agent::join::join(&self.state, token, Default::default(), &android::program()))?;
        Ok(())
    }

    fn begin_pairing(&mut self, address: &str, model: &str) -> anyhow::Result<()> {
        let url = JoinUrl::parse(address)?;
        let key = self.state.key_or_generate()?;
        let mut device = Device::this_machine(key.public(), concat!("ice3tier-android/", env!("CARGO_PKG_VERSION")));
        device.name = model.chars().take(16).collect();
        let request = Request::start(&url, &device)?;
        let poll = request.clone();
        let state = self.state.clone();
        let (cancel, mut cancelled) = oneshot::channel();
        // 浏览器在前台时就要用掉短期授权。提交开始后不再中断入网写入，
        // 回执丢失由 Core 的 pending_enrollment 记录恢复。
        let result = self.runtime.spawn(async move {
            let outcome = tokio::select! {
                biased;
                _ = &mut cancelled => {
                    poll.cancel_bounded().await;
                    return Ok(());
                }
                outcome = poll.wait() => outcome?,
            };
            drop(cancelled);
            match outcome {
                Outcome::Approved(grant) => {
                    i3t_agent::join::join(&state, &grant.token, Default::default(), &android::program()).await?;
                    Ok(())
                }
                Outcome::Denied => anyhow::bail!("login.denied"),
                Outcome::Expired => anyhow::bail!("login.expired"),
                Outcome::Cancelled => anyhow::bail!("login.cancelled"),
            }
        });
        self.pairing =
            Some(Pairing { request, name: device.name, fingerprint: i3t_model::login::fingerprint(&device.public_key), cancel, result });
        Ok(())
    }

    fn collect_pairing(&mut self) -> anyhow::Result<()> {
        if self.pairing.as_ref().is_some_and(|p| p.result.is_finished()) {
            let pairing = self.pairing.take().context("login.expired")?;
            self.runtime.block_on(pairing.result)??;
        }
        Ok(())
    }

    fn cancel_probe(&mut self) {
        if let Some(probe) = self.probe.take() {
            probe.task.abort();
            // 等到 Core 释放本次探测的名额，再允许下一次测试。
            let _ = self.runtime.block_on(probe.task);
        }
    }

    fn stop(&mut self) -> anyhow::Result<()> {
        self.cancel_probe();
        if let Some(node) = self.node.take() {
            self.runtime.block_on(node.stop())?;
        }
        Ok(())
    }

    fn status(&self) -> anyhow::Result<Value> {
        if let Some(pair) = &self.pairing {
            return Ok(json!({"pairing": {
                "code": pair.request.user_code, "url": pair.request.verification_uri_complete,
                "fingerprint": pair.fingerprint, "device": pair.name, "submitting":pair.cancel.is_closed(),
            }}));
        }
        if android::pending(&self.state)? {
            return Ok(json!({"pending":true}));
        }
        let (map, live) = if let Some(node) = &self.node {
            let (map, status) = node.status()?;
            (map, Some(status))
        } else {
            if self.state.controller()?.is_none() {
                return Ok(json!({}));
            }
            let map = self.state.netmap()?.context("node.incomplete")?;
            (std::sync::Arc::new(map), None)
        };
        let routes: std::collections::HashMap<_, _> = live.iter().flat_map(|s| &s.routes).map(|r| (r.peer, r)).collect();
        let peers: Vec<_> = map
            .peers
            .iter()
            .map(|p| {
                let route = routes.get(&p.id.get());
                json!({"id":p.id.get().to_string(), "name":p.name, "ip":p.virtual_ip, "outbound":p.outbound,
                   "vnet":!map.no_vnet.contains(&p.id), "route":route.map(|r| &r.route), "rtt":route.and_then(|r| r.rtt_ms)})
            })
            .collect();
        let traffic = live.as_ref().and_then(|l| l.vnet.as_ref());
        Ok(json!({
            "network":map.network.name, "ip":map.me.virtual_ip, "device":map.me.name, "peers":peers,
            "cidr":map.network.cidr.network(), "prefix":map.network.cidr.prefix_len(),
            "mtu":map.network.adapter_mtu(i3t_model::netmap::DEFAULT_VNET_MTU),
            "running":live.is_some(), "online":live.as_ref().is_some_and(|s| s.link==Link::Online),
            "up":traffic.map(|v| v.sent_bytes), "down":traffic.map(|v| v.received_bytes)
        }))
    }

    fn call(&mut self, command: &str, value: &str, model: &str, fd: i32) -> anyhow::Result<Value> {
        match command {
            "status" => {
                if self.node.as_ref().is_some_and(Node::finished) {
                    self.stop()?;
                }
                self.collect_pairing()?;
            }
            "login" | "join" => {
                ensure!(
                    self.node.is_none() && self.pairing.is_none() && self.state.controller()?.is_none() && !android::pending(&self.state)?,
                    "login.busy"
                );
                if command == "login" {
                    self.begin_pairing(value, model)?;
                } else {
                    self.enroll(value)?;
                }
            }
            "cancel" => {
                if let Some(pairing) = self.pairing.take() {
                    let _ = pairing.cancel.send(());
                    self.runtime.block_on(pairing.result)??;
                }
            }
            "recover" => self.runtime.block_on(android::recover(&self.state))?,
            "leave" => {
                ensure!(self.node.is_none() && self.pairing.is_none() && !android::pending(&self.state)?, "node.disconnect");
                self.state.forget_network()?;
            }
            "start" => {
                ensure!(self.node.is_none() && fd >= 0 && !android::pending(&self.state)?, "node.vpn_state");
                // SAFETY: VpnService 在此次同步调用返回之前持有原始 ParcelFileDescriptor，只将副本交给节点。
                let copy = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
                self.node = Some(self.runtime.block_on(Node::start(self.state.clone(), copy))?);
            }
            "stop" => self.stop()?,
            "ping" => {
                self.cancel_probe();
                let node = self.node.as_ref().context("node.offline")?;
                let task = node.start_ping(value.parse()?, self.runtime.handle())?;
                self.next_probe = self.next_probe.wrapping_add(1);
                self.probe = Some(Probe { id: self.next_probe, task });
                return Ok(json!({"id":self.next_probe}));
            }
            "ping_result" | "ping_cancel" => {
                let id = value.parse::<u64>()?;
                let Some(probe) = self.probe.as_ref().filter(|probe| probe.id == id) else {
                    return Ok(json!({"cancelled":true}));
                };
                if command == "ping_cancel" {
                    self.cancel_probe();
                    return Ok(json!({}));
                }
                if !probe.task.is_finished() {
                    return Ok(json!({"waiting":true}));
                }
                let task = self.probe.take().context("node.probe_done")?.task;
                let result = self.runtime.block_on(task)?;
                return Ok(json!({"rttUs":result.rtts_us.first(), "outcome":result.outcome, "route":result.route_end}));
            }
            _ => anyhow::bail!("node.unknown"),
        }
        self.status()
    }
}

// RN 按用户当前语言显示入网错误。不要将服务端响应或底层 TLS 诊断当作本地化提示。
fn error_message(error: &anyhow::Error) -> String {
    if let Some(address) = error.downcast_ref::<AddressError>() {
        return match address {
            AddressError::Empty | AddressError::Invalid => "login.address",
            AddressError::NotHttps => "login.https",
            AddressError::Credentials => "login.credentials",
            AddressError::Query => "login.query",
        }
        .to_owned();
    }
    if let Some(login) = error.downcast_ref::<LoginError>() {
        return match login {
            LoginError::Unreachable(_) => "login.unreachable",
            LoginError::Certificate(_) => "login.certificate",
            LoginError::NotEnabled => "login.disabled",
            LoginError::WaitTimeout => "login.timeout",
            LoginError::BadAnswer(_) => "login.response",
            LoginError::Refused { problem, .. } => match problem.code {
                ProblemCode::TooMany => "login.too_many",
                ProblemCode::NotFound => "login.expired",
                ProblemCode::BadRequest => "login.rejected",
                ProblemCode::Internal | ProblemCode::Unknown => "login.server",
            },
        }
        .to_owned();
    }
    error.to_string()
}

// 所有更改状态的操作串行执行，Activity 重建时继续使用原来的申请和运行时。
static CLIENT: OnceLock<Mutex<Option<Client>>> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn Java_net_ice3tier_mobile_Native_call<'local>(
    mut env: EnvUnowned<'local>,
    _this: JObject<'local>,
    context: JObject<'local>,
    root: JString<'local>,
    command: JString<'local>,
    value: JString<'local>,
    model: JString<'local>,
    locale: JString<'local>,
    fd: i32,
) -> JString<'local> {
    env.with_env(|env| -> jni::errors::Result<_> {
        rustls_platform_verifier::android::init_with_env(env, context)?;
        let result = (|| -> anyhow::Result<Value> {
            let mut client = CLIENT.get_or_init(Mutex::default).lock().map_err(|_| anyhow::anyhow!("node.restart"))?;
            if client.is_none() {
                i3t_lang::set(i3t_lang::Lang::from_tag(&locale.to_string()));
                *client = Some(Client::open(&root.to_string())?);
            }
            client.as_mut().context("node.restart")?.call(&command.to_string(), &value.to_string(), &model.to_string(), fd)
        })();
        let response = result.unwrap_or_else(|error| json!({"error":error_message(&error)}));
        JString::from_str(env, response.to_string())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
