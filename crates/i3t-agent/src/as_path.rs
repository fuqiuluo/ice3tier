//! 到公网直连对端和已连接的中继首跳的 AS 观测。中继按需提供去程 ASN，不上传跳点地址。

use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::task::JoinHandle;

use crate::runtime::Runtime;

mod exchange;
mod frr;
mod trace;

pub(crate) use exchange::Exchange;

const LOCAL_INTERVAL: Duration = Duration::from_secs(1);
const TRACE_INTERVAL: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(5);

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

pub(crate) fn direct_egress(runtime: &Runtime) -> bool {
    // 选用公司出口时，系统工具与维持组网的底层连接可能走不同接口。不要让探测绕过出站策略。
    is_direct(&runtime.exit_client.borrow())
}

pub(crate) fn is_direct(exit: &i3t_model::control::ExitClientReport) -> bool {
    exit.gateway.is_none() && !exit.routed && exit.phase == "off"
}

async fn run(runtime: Arc<Runtime>, trace_enabled: bool, local: bool) {
    tokio::time::sleep(Duration::from_secs(15)).await;
    // 两个来源分别限频。节点停止时一起取消，不留下单独运行的查询任务。
    tokio::join!(query_local(&runtime, local), query_trace(&runtime, trace_enabled, local));
}

async fn query_local(runtime: &Runtime, enabled: bool) {
    if !enabled {
        return;
    }
    let mut last = None;
    let endpoint = &runtime.endpoint;
    loop {
        let at = Instant::now();
        let mut delay = IDLE;
        if direct_egress(runtime)
            && let Some(query) = endpoint.as_paths().next_bgp(&endpoint.origin_snapshot().1, last, at)
        {
            let ip = query.ip();
            last = Some(ip);
            let active = || direct_egress(runtime) && endpoint.as_paths().is_current(&query) && endpoint.origin_snapshot().1.contains(&ip);
            if let Some(route) = while_current(active, frr::selected(ip)).await {
                endpoint.as_paths().record_bgp(query, route);
            }
            delay = LOCAL_INTERVAL;
        }
        tokio::time::sleep(delay).await;
    }
}

async fn query_trace(runtime: &Runtime, enabled: bool, local: bool) {
    if !enabled {
        return;
    }
    let mut last = None;
    let endpoint = &runtime.endpoint;
    loop {
        let at = Instant::now();
        let mut delay = IDLE;
        if direct_egress(runtime)
            && let (Some(table), ips) = endpoint.origin_snapshot()
            && let Some(query) = endpoint.as_paths().next_trace(&ips, last, &table, local, at)
        {
            let ip = query.ip();
            last = Some(ip);
            let active = || {
                if !direct_egress(runtime) || !endpoint.as_paths().is_current(&query) {
                    return false;
                }
                let (current, ips) = endpoint.origin_snapshot();
                current.is_some_and(|t| Arc::ptr_eq(&t, &table)) && ips.contains(&ip)
            };
            if let Some(result) = while_current(active, trace::observe(ip, &table)).await {
                endpoint.as_paths().record_trace(query, &table, result);
            }
            delay = TRACE_INTERVAL;
        }
        tokio::time::sleep(delay).await;
    }
}

// 地址、出口或前缀表变动时终止本次采集。即使取消也要由调用方保留两次采集之间的间隔。
async fn while_current<T>(active: impl Fn() -> bool, query: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        () = async { while active() { tokio::time::sleep(Duration::from_secs(1)).await; } } => None,
        result = query => active().then_some(result),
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
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr};

    use i3t_conn::{AsPaths, Origins};
    use i3t_model::control::{MAX_AS_REQUESTS, MAX_AS_SEGMENTS};
    use i3t_model::local::live::LocalBgp;

    use super::*;

    // 两条备选中继服务同一组对端，每个对端占两个请求名额。中继只在当批收到这些目标。
    const GROUP: usize = MAX_AS_REQUESTS / 2;

    fn targets(groups: u8) -> Vec<IpAddr> {
        (0..groups).flat_map(|g| (1..=GROUP).map(move |n| IpAddr::V4(Ipv4Addr::new(11, 0, g, u8::try_from(n).unwrap())))).collect()
    }

    fn window(ips: &[IpAddr], elapsed: Duration) -> &[IpAddr] {
        let first = usize::try_from(elapsed.as_secs() / 60).unwrap() * GROUP % ips.len();
        &ips[first..first + GROUP]
    }

    #[test]
    fn alternating_windows_do_not_starve_traces_after_frr_misses() {
        let ips = targets(2);
        let paths = AsPaths::default();
        let table = Arc::new(Origins::default());
        let start = Instant::now();
        let mut bgp = None;
        let mut trace = None;
        let mut local_ready = Duration::ZERO;
        let mut trace_ready = Duration::ZERO;
        let mut observed = HashMap::new();
        // Linux 未安装 FRR 时，每秒可以记下一次未命中。主动探测耗时 1 秒，跨窗口时撤销。
        for t in 15..4800 {
            let elapsed = Duration::from_secs(t);
            let now = start + elapsed;
            let batch = window(&ips, elapsed);
            if elapsed >= local_ready {
                local_ready = elapsed
                    + if let Some(query) = paths.next_bgp(batch, bgp, now) {
                        bgp = Some(query.ip());
                        paths.record_bgp(query, None);
                        LOCAL_INTERVAL
                    } else {
                        IDLE
                    };
            }
            if elapsed < trace_ready {
                continue;
            }
            let Some(query) = paths.next_trace(batch, trace, &table, true, now) else {
                trace_ready = elapsed + IDLE;
                continue;
            };
            let ip = query.ip();
            trace = Some(ip);
            let end = elapsed + Duration::from_secs(1);
            if window(&ips, end).contains(&ip) {
                paths.record_trace(query, &table, None);
                *observed.entry(ip).or_insert(0) += 1;
            }
            trace_ready = end + TRACE_INTERVAL;
        }
        assert_eq!(observed.len(), ips.len());
        assert!(observed.values().all(|&count| count >= 2), "观测过期后仍应轮到所有组内的地址");
    }

    #[test]
    fn cancelled_slow_traces_do_not_block_faster_targets_in_alternating_assignments() {
        // 每 10 秒上报，控制器发出满 40 秒的旧批次后，下次上报才给新批次。
        let batches = [1, 2].map(|group| {
            (1..=MAX_AS_SEGMENTS).map(|n| IpAddr::V4(Ipv4Addr::new(11, 0, group, u8::try_from(n).unwrap()))).collect::<Vec<_>>()
        });
        let paths = AsPaths::default();
        let table = Arc::new(Origins::default());
        let start = Instant::now();
        let mut elapsed = Duration::from_secs(15);
        let mut last = None;
        let mut cancelled = Vec::new();
        let mut fast = [false; 2];
        while elapsed < Duration::from_secs(600) {
            let window = elapsed.as_secs() / 50;
            let index = usize::try_from(window % 2).unwrap();
            let batch = &batches[index];
            let now = start + elapsed;
            let query = paths.next_trace(batch, last, &table, false, now).unwrap();
            let ip = query.ip();
            last = Some(ip);
            let slow = batch[..3].contains(&ip);
            let finish = elapsed + Duration::from_secs(if slow { 24 } else { 1 });
            let end = Duration::from_secs((window + 1) * 50);
            if finish < end {
                paths.record_trace(query, &table, None);
                fast[index] |= !slow;
            } else {
                // 本次取消不会提交结果，未试过的目标应先于它获得机会。
                assert!(!cancelled.contains(&ip));
                cancelled.push(ip);
            }
            elapsed = finish.min(end) + TRACE_INTERVAL;
        }
        assert!(!cancelled.is_empty());
        assert_eq!(fast, [true, true]);
    }

    #[test]
    fn repeated_frr_windows_reach_the_tail_even_if_the_first_targets_are_due_again() {
        // 16 个窗口后再次收到相同的 32 个目标，此时上一轮已超过 15 分钟的刷新间隔。
        let ips = targets(16);
        let paths = AsPaths::default();
        let start = Instant::now();
        let mut last = None;
        let mut elapsed = Duration::from_secs(15);
        let mut observed = HashMap::new();
        while elapsed < Duration::from_secs(4800) {
            let now = start + elapsed;
            let Some(query) = paths.next_bgp(window(&ips, elapsed), last, now) else {
                elapsed += IDLE;
                continue;
            };
            let ip = query.ip();
            last = Some(ip);
            elapsed += frr::TIMEOUT;
            if window(&ips, elapsed).contains(&ip) {
                paths.record_bgp(query, None);
                *observed.entry(ip).or_insert(0) += 1;
            }
            elapsed += LOCAL_INTERVAL;
        }
        assert_eq!(observed.len(), ips.len());
        assert!(observed.values().all(|&count| count >= 2));
    }

    #[test]
    fn local_routes_for_all_relay_targets_can_refresh_before_expiry() {
        let ips: Vec<IpAddr> = (1..=MAX_AS_SEGMENTS).map(|v| IpAddr::V4(Ipv4Addr::new(11, 0, 0, u8::try_from(v).unwrap()))).collect();
        let paths = AsPaths::default();
        let start = Instant::now();
        let table = Origins::default();
        let mut last = None;
        let mut now = start;
        // 模拟每次本机查询用满 2 秒，即使主动探测队列没有进展，也要能查完所有地址。
        for &expected in &ips {
            let query = paths.next_bgp(&ips, last, now).unwrap();
            let ip = query.ip();
            assert_eq!(ip, expected);
            let route = LocalBgp { prefix: ipnet::IpNet::from(ip), as_path: vec![123, 456], age_secs: 0 };
            paths.record_bgp(query, Some(route));
            last = Some(ip);
            now += frr::TIMEOUT + LOCAL_INTERVAL;
        }
        assert!(paths.next_bgp(&ips, last, now).is_none());
        assert!(paths.next_trace(&ips, None, &table, true, now).is_none());
        assert!(now - start < Duration::from_secs(15 * 60));
    }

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
