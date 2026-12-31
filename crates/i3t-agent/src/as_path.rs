//! 到公网直连对端和已连接的中继首跳的 AS 观测。中继按需提供去程 ASN，不上传跳点地址。

use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::task::JoinHandle;

use crate::runtime::Runtime;

mod frr;
mod trace;

const INTERVAL: Duration = Duration::from_secs(30);

pub(crate) fn start(runtime: &Arc<Runtime>) -> Option<JoinHandle<()>> {
    if std::env::var_os("I3T_BGP_AUTO").is_some_and(|value| value == "0") {
        return None;
    }
    let trace = std::env::var_os("I3T_TRACEROUTE").is_none_or(|value| value != "0");
    let local = cfg!(target_os = "linux") && std::env::var_os("I3T_BGP_ROUTES").is_none_or(|value| value.is_empty());
    if !trace && !local {
        return None;
    }
    Some(tokio::spawn(run(Arc::clone(runtime), trace, local)))
}

/// 暂停自动查询或走公司出口时，同时停用中继段共享，手动表仍供本机诊断。
pub(crate) fn exchange_enabled(runtime: &Runtime) -> bool {
    direct_egress(runtime)
        && std::env::var_os("I3T_BGP_AUTO").is_none_or(|value| value != "0")
        && std::env::var_os("I3T_AS_SHARE").is_none_or(|value| value != "0")
}

pub(crate) fn direct_egress(runtime: &Runtime) -> bool {
    // 选用公司出口时，系统工具与维持组网的底层连接可能走不同接口。不要让探测绕过出站策略。
    let exit = runtime.exit_client.borrow();
    exit.gateway.is_none() && !exit.routed && exit.phase == "off"
}

async fn run(runtime: Arc<Runtime>, trace_enabled: bool, local: bool) {
    let mut last = None;
    // 先等首次建路和后台前缀表加载。串行探测，两次执行之间也要留足间隔。
    tokio::time::sleep(Duration::from_secs(15)).await;
    loop {
        if direct_egress(&runtime) {
            let (table, ips) = runtime.endpoint.origin_snapshot();
            let table = table.filter(|_| trace_enabled);
            if (local || table.is_some())
                && let Some(ip) = runtime.endpoint.as_paths().next_due(&ips, last, table.is_some(), Instant::now())
            {
                last = Some(ip);
                let at = Instant::now();
                let bgp = if local { frr::selected(ip).await } else { None };
                let active = || direct_egress(&runtime) && runtime.endpoint.origin_snapshot().1.contains(&ip);
                let trace = if let Some(origins) = &table {
                    // 探测耗时可能长于换路。目标退出当前路径或切换到公司出口时，取消剩下的探测。
                    tokio::select! {
                        biased;
                        () = async { while active() { tokio::time::sleep(Duration::from_secs(1)).await; } } => None,
                        result = trace::observe(ip, origins) => result,
                    }
                } else {
                    None
                };
                if active() {
                    runtime.endpoint.as_paths().record(ip, at, table.as_ref(), bgp, trace);
                }
            }
        }
        if !direct_egress(&runtime) {
            runtime.endpoint.as_paths().clear();
        }
        tokio::time::sleep(INTERVAL).await;
    }
}

// 直接执行系统工具，限制输出及总时长。超限、超时或节点停止时由 Child 杀掉子进程。
async fn capture(mut cmd: Command, timeout: Duration, limit: usize) -> Option<Vec<u8>> {
    let mut child = cmd.kill_on_drop(true).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    tokio::time::timeout(timeout, async {
        let mut data = Vec::new();
        child.stdout.take()?.take(limit as u64 + 1).read_to_end(&mut data).await.ok()?;
        (data.len() <= limit && child.wait().await.ok()?.success()).then_some(data)
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn helpers_cannot_block_the_worker_or_return_unbounded_output() {
        let mut echo = Command::new("/bin/echo");
        echo.arg("123456");
        assert!(capture(echo, Duration::from_secs(2), 4).await.is_none());
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("3");
        assert!(capture(sleep, Duration::from_millis(100), 1024).await.is_none());
        assert!(capture(Command::new("/bin/false"), Duration::from_secs(1), 64).await.is_none());
    }
}
