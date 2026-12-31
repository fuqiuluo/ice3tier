//! 按需拉取 bgp.tools 的公共前缀表。固定 URL，与正在通信的对端无关。
//! 下载和建索引均在阻塞池完成，节点停止后未完成的下载不能提交到缓存或路由层。

use std::io::{BufReader, Read};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, ensure};
use flate2::bufread::GzDecoder;
use i3t_conn::{Endpoint, Origins};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::Instant;

use crate::state::StateDir;

// https://bgp.tools/kb/api 要求两次下载至少间隔 30 分钟。失败时也按状态目录跨重启限频。
const URL: &str = "https://bgp.tools/table.txt";
const RETRY: Duration = Duration::from_secs(3600);
const REFRESH: Duration = Duration::from_secs(24 * 3600);
const EXPIRY: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_COMPRESSED: u64 = 16 * 1024 * 1024;
const MAX_TEXT: u64 = 64 * 1024 * 1024;

pub(crate) fn start(state: &StateDir, endpoint: &Arc<Endpoint>) -> Option<JoinHandle<()>> {
    if std::env::var_os("I3T_BGP_ROUTES").is_some_and(|value| !value.is_empty())
        || std::env::var_os("I3T_BGP_AUTO").is_some_and(|value| value == "0")
    {
        return None;
    }
    Some(tokio::spawn(run(state.clone(), Arc::clone(endpoint))))
}

// 只接受固定站点的完整 HTTPS 响应。连接遵循操作系统的网络与 DNS 策略，不使用底层绕行通道。
fn download() -> anyhow::Result<Vec<u8>> {
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(concat!("ice3tier/", env!("CARGO_PKG_VERSION"), " (+", env!("CARGO_PKG_REPOSITORY"), ")"))
        .build()
        .new_agent();
    read_response(agent.get(URL).header("Accept-Encoding", "gzip").call()?)
}

fn read_response(mut response: ureq::http::Response<ureq::Body>) -> anyhow::Result<Vec<u8>> {
    ensure!(response.status() == 200, "BGP 下载返回 {}", response.status());
    let encoding = response.headers().get("Content-Encoding").and_then(|value| value.to_str().ok());
    ensure!(encoding.is_some_and(|v| v.eq_ignore_ascii_case("gzip")), "BGP 下载不是 gzip 格式");
    Ok(response.body_mut().with_config().limit(MAX_COMPRESSED).read_to_vec()?)
}

fn decode(data: &[u8]) -> anyhow::Result<Arc<Origins>> {
    // 让解析器一直读到流末尾，校验 gzip 的长度和 CRC。多读一个字节，区分刚好达限和被截断。
    let mut limited = GzDecoder::new(data).take(MAX_TEXT + 1);
    let table = Origins::parse_global(BufReader::new(&mut limited)).context("校验 BGP 前缀表")?;
    ensure!(limited.limit() > 0, "BGP 解压长度超限");
    ensure!(limited.into_inner().into_inner().is_empty(), "BGP 压缩流尾部有多余数据");
    Ok(Arc::new(table))
}

async fn cached(state: StateDir) -> anyhow::Result<Option<(Duration, Arc<Origins>)>> {
    spawn_blocking(move || {
        let Some((age, data)) = state.cached_bgp(EXPIRY, MAX_COMPRESSED)? else { return Ok(None) };
        Ok(Some((age, decode(&data)?)))
    })
    .await?
}

async fn refresh(
    state: StateDir,
    fetch: impl FnOnce() -> anyhow::Result<Vec<u8>> + Send + 'static,
) -> anyhow::Result<Option<Arc<Origins>>> {
    let dir = state.clone();
    let result = spawn_blocking(move || -> anyhow::Result<_> {
        if !dir.reserve_bgp_download(RETRY)? {
            return Ok(None);
        }
        let data = fetch()?;
        let table = decode(&data)?;
        Ok(Some((data, table)))
    })
    .await??;
    let Some((data, table)) = result else { return Ok(None) };
    // 重新回到节点任务后才提交，取消下载不会留下半份缓存。先落盘，随后一次替换路由层索引。
    spawn_blocking(move || state.save_bgp(&data)).await??;
    Ok(Some(table))
}

#[derive(Default)]
struct Schedule {
    expires: Option<Instant>,
    next: Option<Instant>,
}

impl Schedule {
    fn installed(&mut self, now: Instant, age: Duration) {
        self.expires = Some(now + EXPIRY.saturating_sub(age));
        let jitter = Duration::from_secs(rand::random::<u64>() % 3600);
        self.next = Some(now + (REFRESH + jitter).saturating_sub(age));
    }

    fn expired(&mut self, now: Instant) -> bool {
        if self.expires.is_some_and(|at| now >= at) {
            self.expires = None;
            return true;
        }
        false
    }

    fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|at| now >= at)
    }
}

async fn run(state: StateDir, endpoint: Arc<Endpoint>) {
    let mut timer = tokio::time::interval(Duration::from_secs(10));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut schedule = Schedule::default();
    let mut checked = false;
    loop {
        timer.tick().await;
        let now = Instant::now();
        if schedule.expired(now) {
            endpoint.replace_origins(None);
            tracing::warn!("缓存的 BGP 表已超过七天，停止使用旧的 AS 信息");
        }
        if !schedule.due(now) || !endpoint.needs_origins() {
            continue;
        }
        if !checked {
            checked = true;
            match cached(state.clone()).await {
                Ok(Some((age, table))) => {
                    endpoint.replace_origins(Some(table));
                    schedule.installed(Instant::now(), age);
                    if !schedule.due(Instant::now()) {
                        continue;
                    }
                }
                Ok(None) => {}
                Err(error) => tracing::warn!("无法使用本地 BGP 缓存：{error:#}"),
            }
        }
        match refresh(state.clone(), download).await {
            Ok(Some(table)) => {
                endpoint.replace_origins(Some(table));
                schedule.installed(Instant::now(), Duration::ZERO);
                tracing::info!("已自动更新 bgp.tools IPv4 与 IPv6 前缀表");
            }
            result => {
                if let Err(error) = result {
                    tracing::warn!("无法更新 bgp.tools 前缀表，将保留有效缓存并稍后重试：{error:#}");
                }
                schedule.next = Some(Instant::now() + RETRY + Duration::from_secs(rand::random::<u64>() % 600));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufWriter, Write};
    use std::net::{Ipv4Addr, Ipv6Addr};

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    fn response(status: u16, encoding: &str, body: ureq::Body) -> anyhow::Result<Vec<u8>> {
        read_response(ureq::http::Response::builder().status(status).header("Content-Encoding", encoding).body(body)?)
    }

    #[test]
    fn only_a_bounded_complete_gzip_response_is_accepted() {
        let body = || ureq::Body::builder().data(b"abc");
        assert!(response(206, "gzip", body()).is_err());
        assert!(response(200, "identity", body()).is_err());
        let oversized = ureq::Body::builder().reader(std::io::repeat(0).take(MAX_COMPRESSED + 1));
        assert!(response(200, "gzip", oversized).is_err());
        assert_eq!(response(200, "GZip", body()).unwrap(), b"abc");
    }

    #[test]
    fn a_restart_preserves_the_original_refresh_and_expiry_deadlines() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        assert!(schedule.due(now));
        schedule.installed(now, REFRESH);
        assert!(schedule.due(now + Duration::from_secs(3600)));
        assert!(!schedule.expired(now + EXPIRY - REFRESH - Duration::from_secs(1)));
        assert!(schedule.expired(now + EXPIRY - REFRESH));
        assert!(!schedule.expired(now + EXPIRY));
        schedule.installed(now, Duration::ZERO);
        assert!(!schedule.due(now + REFRESH - Duration::from_secs(1)));
        assert!(schedule.due(now + REFRESH + Duration::from_secs(3600)));
    }

    #[tokio::test]
    async fn a_verified_snapshot_is_saved_and_reloaded_offline() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        assert!(cached(state.clone()).await.unwrap().is_none());
        let installed = refresh(state, || {
            let mut table = BufWriter::new(GzEncoder::new(Vec::new(), Compression::fast()));
            for n in 0..500_000 {
                writeln!(table, "{}/32 64512", Ipv4Addr::from((11u32 << 24) + n))?;
            }
            for n in 0..100_000 {
                writeln!(table, "{}/128 64513", Ipv6Addr::from((0x2606u128 << 112) + n))?;
            }
            response(200, "gzip", ureq::Body::builder().data(table.into_inner()?.finish()?))
        })
        .await
        .unwrap();
        assert!(installed.is_some());
        let reopened = StateDir::open(dir.path()).unwrap();
        assert!(cached(reopened).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_bad_download_preserves_the_previous_file_and_rate_limits_restarts() {
        for failure in ["network", "corrupt", "partial"] {
            let dir = tempfile::tempdir().unwrap();
            let state = StateDir::open(dir.path()).unwrap();
            state.save_bgp(b"previous").unwrap();
            let result = refresh(state, move || {
                if failure == "network" {
                    anyhow::bail!("offline");
                }
                let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(b"8.8.8.0/24 15169\n")?;
                let mut data = encoder.finish()?;
                if failure == "corrupt" {
                    data.pop();
                }
                Ok(data)
            })
            .await;
            assert!(result.is_err(), "{failure}");
            let state = StateDir::open(dir.path()).unwrap();
            assert_eq!(state.cached_bgp(EXPIRY, MAX_COMPRESSED).unwrap().unwrap().1, b"previous");
            assert!(refresh(state, || panic!("unexpected request")).await.unwrap().is_none());
        }
    }
}
