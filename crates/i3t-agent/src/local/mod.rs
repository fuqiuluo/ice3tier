//! 节点在本机开的接口：
//!
//! - **本机 RPC**：命令行 `i3t` 和桌面程序经它和节点进程（Core）说话：问状态、量往返，请它加入网络、改设置、重启。
//!   Core 一启动就开着它（[`Rpc`]），节点有没有在运行都一样。Unix 上是 Unix 域套接字，Windows 上是命名管道（端点见
//!   [`Endpoint`]），消息见 [`i3t_model::local`]，客户端一侧在 `i3t-local` 里。谁能用由 Core 按操作系统报告的对端身份
//!   决定：root、节点自己的账户（Windows 上还有 SYSTEM 和提权的管理员）总是可以，别的账户要在 `config.toml` 的
//!   `[local]` 里列出（`i3t local allow`），所以普通用户不提权也能用。
//! - **指标**：`http://<配置里的地址>/metrics`，Prometheus 的文本格式，不带认证。里面只有计数和对端的名字，
//!   没有密钥、令牌和目标地址。地址在 `config.toml` 的 `[metrics]` 里，写 `"off"` 就不开。
//! - **老的本机状态接口**：回环地址上一个系统挑的端口，每个请求带每次启动生成的令牌（`/status`、`/ping`），
//!   端口和令牌写在状态目录的 `local.json` 里，所以只有能读状态目录的账户问得了。本机 RPC 之前的命令行只认它，
//!   所以再保留两个小版本：换了节点程序、还在用老的 `i3t` 命令（比如安装脚本放的那一份）时照样看得到状态。
//!
//! 后两个是运行着的节点开的（[`LocalServers`]），不是节点运行所必需的：启动失败只记日志，节点照常运行。

mod access;
mod log;
mod server;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

pub(crate) use access::Access;
pub use access::{Account, Role, resolve};
use anyhow::Context;
pub use i3t_local::{Endpoint, system_state_dir};
pub use i3t_model::local::{CoreState, PingParams, RestartReason, Supervisor};
pub use log::LogHub;
pub(crate) use server::{Asked, Backend, Refusal};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;
#[cfg(windows)]
pub use windows::try_lock_core;

use self::server::Server;
use crate::http::{self, Request, Response};
use crate::metrics;
use crate::ping;
use crate::runtime::Runtime;
use crate::state::{LocalEndpoint, StateDir};
use crate::status::live_status;

const STATUS_PATH: &str = "/status";
const PING_PATH: &str = "/ping";
const METRICS_PATH: &str = "/metrics";
/// Prometheus 的文本格式。
const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// 同一个端点上已经有另一个 Core 在听：同一个状态目录只能运行一个节点。
#[derive(Debug, thiserror::Error)]
#[error("{0} 上已经有另一个节点在听：同一个状态目录只能运行一个节点")]
pub(crate) struct AlreadyServed(pub(crate) String);

/// 开着的本机 RPC。进程活多久它开多久，节点有没有在运行都一样。没有 [`Rpc::stop`] 就丢弃时（出错提前返回）
/// 也关掉监听。
pub(crate) struct Rpc<B> {
    server: Arc<Server<B>>,
    task: Option<JoinHandle<()>>,
}

impl<B> Drop for Rpc<B> {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

impl<B: Backend> Rpc<B> {
    /// 在 `endpoint` 上开本机 RPC，问题交给 `backend` 答。一开始只有 root 和 Core 自己的账户（Windows 上还有提权的
    /// 管理员）进得来，读到配置之后用 [`Rpc::set_access`] 换成 `[local]` 里写的。
    ///
    /// # Errors
    ///
    /// 端点建不出来。已经有另一个 Core 在听时是 [`AlreadyServed`]。
    pub(crate) fn start(
        endpoint: &Endpoint,
        backend: B,
        version: String,
        supervisor: Option<Supervisor>,
        state: watch::Receiver<CoreState>,
        logs: Option<Arc<LogHub>>,
    ) -> anyhow::Result<Self> {
        let listener = platform::Listener::bind(endpoint)?;
        let server = Arc::new(Server::new(backend, Access::default(), version, supervisor, state).with_logs(logs));
        tracing::info!(%endpoint, ?supervisor, "本机接口已启动");
        let task = tokio::spawn(platform::accept(listener, Arc::clone(&server)));
        Ok(Self { server, task: Some(task) })
    }

    /// 换一份访问规则。之后握手的连接按它来，已经连着的保持握手时定下的角色。
    pub(crate) fn set_access(&self, access: Access) {
        self.server.set_access(access);
    }

    /// 关掉。调用之前先把 [`CoreState`] 设成要告别的阶段：客户端收到它和 `bye`，最多等 [`server::BYE_TIMEOUT`]。
    pub(crate) async fn stop(mut self) {
        self.server.drained(server::BYE_TIMEOUT).await;
        if let Some(task) = self.task.take() {
            task.abort();
            // 等它真的结束：监听的套接字文件在它结束时删掉。
            let _ = task.await;
        }
    }
}

/// 运行着的节点开的两个 HTTP 接口：老的本机状态接口和指标。丢弃时关掉。
pub(crate) struct LocalServers {
    state: StateDir,
    tasks: Vec<JoinHandle<()>>,
}

impl LocalServers {
    /// 启动老的本机状态接口，以及（若配置未关闭）指标接口。
    pub(crate) async fn start(runtime: &Arc<Runtime>, state: &StateDir, metrics_at: Option<SocketAddr>) -> Self {
        let mut tasks = Vec::new();
        match start_status(runtime, state).await {
            Ok(task) => tasks.push(task),
            Err(error) => tracing::warn!("老的本机状态接口启动失败，旧版本的 i3t status 将无法查询运行状态：{error:#}"),
        }
        if let Some(addr) = metrics_at {
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    tracing::info!(%addr, "指标接口已启动：http://{addr}{METRICS_PATH}");
                    let runtime = Arc::clone(runtime);
                    tasks.push(tokio::spawn(http::serve(listener, move |request| {
                        let response = respond_metrics(&runtime, &request);
                        async move { response }
                    })));
                }
                Err(error) => {
                    tracing::warn!(%addr, %error, "指标接口启动失败（如端口已被占用，可在 config.toml 的 [metrics] 中更换地址或设为 \"off\"）")
                }
            }
        }
        Self { state: state.clone(), tasks }
    }
}

impl Drop for LocalServers {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        if let Err(error) = self.state.remove_local() {
            tracing::debug!("删除本机状态接口记录失败：{error:#}");
        }
    }
}

/// 这个进程是谁拉起来的：systemd 和 launchd 按它们留下的痕迹认（父进程是 1 号进程，带着它们设的环境变量）。
/// Windows 的服务由调用方说（`i3t run --service`）。
#[must_use]
pub fn detect_supervisor() -> Option<Supervisor> {
    #[cfg(unix)]
    {
        // SAFETY: getppid 不会失败，不碰内存。
        let parent = unsafe { libc::getppid() };
        let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty() && value != "0");
        if parent == 1 && cfg!(target_os = "linux") && set("INVOCATION_ID") {
            return Some(Supervisor::Systemd);
        }
        if parent == 1 && cfg!(target_vendor = "apple") && set("XPC_SERVICE_NAME") {
            return Some(Supervisor::Launchd);
        }
    }
    None
}

async fn start_status(runtime: &Arc<Runtime>, state: &StateDir) -> anyhow::Result<JoinHandle<()>> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.context("在回环地址上绑定一个端口")?;
    let addr = listener.local_addr().context("查询绑定到的端口")?;
    let token: String = rand::random::<[u8; 24]>().iter().map(|byte| format!("{byte:02x}")).collect();
    state.save_local(&LocalEndpoint { addr, token: token.clone() })?;
    let runtime = Arc::clone(runtime);
    let token: Arc<str> = token.into();
    Ok(tokio::spawn(http::serve(listener, move |request| {
        let (runtime, token) = (Arc::clone(&runtime), Arc::clone(&token));
        async move { respond_status(&runtime, &token, &request).await }
    })))
}

async fn respond_status(runtime: &Runtime, token: &str, request: &Request) -> Response {
    if !request.bearer.as_deref().is_some_and(|presented| same(presented, token)) {
        tracing::warn!(path = %request.path, "已拒绝本机状态接口请求：缺少令牌或令牌无效");
        return Response::error(401, "需要提供状态目录中 local.json 记录的令牌");
    }
    let body = match request.path.as_str() {
        STATUS_PATH => serde_json::to_string(&live_status(runtime)),
        PING_PATH => {
            let Some((peer, count)) = ping_query(&request.query) else {
                return Response::error(400, "参数错误：需要 peer=<节点>，可选 count=<次数>");
            };
            serde_json::to_string(&ping::ping(runtime, &peer, count).await)
        }
        _ => return Response::error(404, "未找到请求的路径"),
    };
    match body {
        Ok(body) => Response::ok("application/json", body),
        Err(error) => Response::error(500, &format!("响应序列化为 JSON 失败：{error}")),
    }
}

/// `/ping` 的查询串：`peer=<节点>&count=<次数>`。节点只能是名字、全名或者虚拟 IP 用到的字符，不用解码。
fn ping_query(query: &str) -> Option<(String, u32)> {
    let mut peer = None;
    let mut count = ping::DEFAULT_COUNT;
    for pair in query.split('&') {
        match pair.split_once('=')? {
            ("peer", value) if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)) => {
                peer = Some(value.to_owned());
            }
            ("count", value) => count = value.parse().ok()?,
            _ => return None,
        }
    }
    Some((peer?, count))
}

fn respond_metrics(runtime: &Runtime, request: &Request) -> Response {
    match request.path.as_str() {
        METRICS_PATH => Response::ok(METRICS_CONTENT_TYPE, metrics::render(runtime)),
        _ => Response::error(404, "指标在 /metrics"),
    }
}

/// 比较两个令牌，花的时间不随第一个不同的位置变化。
fn same(presented: &str, expected: &str) -> bool {
    presented.len() == expected.len() && presented.bytes().zip(expected.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_must_match_exactly() {
        assert!(same("abc123", "abc123"));
        assert!(!same("abc124", "abc123") && !same("abc12", "abc123") && !same("", "abc123"));
    }
}
