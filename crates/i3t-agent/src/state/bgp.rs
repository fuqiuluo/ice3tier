//! 只持久化整份公共前缀表。不会把所查询的下一跳地址、对端编号或匹配结果写入缓存。

use std::fs;
use std::io::{self, Read};
use std::time::{Duration, SystemTime};

use anyhow::{Context, ensure};

use super::{StateDir, ensure_not_reparse_or_symlink};

const CACHE: &str = "bgp-table.txt.gz";
const ATTEMPT: &str = "bgp-attempt";

impl StateDir {
    fn bgp_modified(&self, name: &str) -> anyhow::Result<Option<SystemTime>> {
        let path = self.path().join(name);
        ensure_not_reparse_or_symlink(&path)?;
        let metadata = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(metadata.is_file(), "BGP 缓存应是普通文件");
        Ok(Some(metadata.modified()?))
    }

    pub(crate) fn cached_bgp(&self, ttl: Duration, limit: u64) -> anyhow::Result<Option<(Duration, Vec<u8>)>> {
        let Some(modified) = self.bgp_modified(CACHE)? else { return Ok(None) };
        let Ok(age) = modified.elapsed() else { return Ok(None) };
        if age >= ttl {
            return Ok(None);
        }
        let mut data = Vec::new();
        fs::File::open(self.path().join(CACHE))?.take(limit + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= limit, "BGP 缓存超过大小上限");
        Ok(Some((age, data)))
    }

    pub(crate) fn save_bgp(&self, data: &[u8]) -> anyhow::Result<()> {
        self.write(CACHE, data)
    }

    /// 请求前先落盘。即使断网、数据损坏、进程频繁重启，也不能反复请求上游。
    pub(crate) fn reserve_bgp_download(&self, minimum: Duration) -> anyhow::Result<bool> {
        if let Some(last) = self.bgp_modified(ATTEMPT)? {
            match last.elapsed() {
                Ok(age) if age < minimum => return Ok(false),
                // 时钟回拨。从现在起重新等待一个间隔，既不连发，也不被未来的时间戳永久阻塞。
                Err(_) => {
                    self.write(ATTEMPT, &[])?;
                    return Ok(false);
                }
                Ok(_) => {}
            }
        }
        self.write(ATTEMPT, &[]).context("记录 BGP 表下载时间")?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_oversized_and_future_caches_are_unusable() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let hour = Duration::from_secs(3600);
        state.save_bgp(b"data").unwrap();
        assert!(state.cached_bgp(hour, 3).is_err());
        let cache = fs::File::options().write(true).open(dir.path().join(CACHE)).unwrap();
        cache.set_modified(SystemTime::now() - hour).unwrap();
        assert!(state.cached_bgp(hour, 4).unwrap().is_none());
        cache.set_modified(SystemTime::now() + hour).unwrap();
        assert!(state.cached_bgp(hour, 4).unwrap().is_none());
    }

    #[test]
    fn clock_rollback_waits_an_interval_then_permits_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let hour = Duration::from_secs(3600);
        let mark = || fs::File::options().write(true).open(dir.path().join(ATTEMPT)).unwrap();
        assert!(state.reserve_bgp_download(hour).unwrap());
        mark().set_modified(SystemTime::now() + hour).unwrap();
        assert!(!state.reserve_bgp_download(hour).unwrap());
        assert!(mark().metadata().unwrap().modified().unwrap() <= SystemTime::now());
        mark().set_modified(SystemTime::now() - hour).unwrap();
        assert!(state.reserve_bgp_download(hour).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn cache_and_download_marker_reject_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let file = dir.path().join("other");
        fs::write(&file, b"untouched").unwrap();
        for name in [CACHE, ATTEMPT] {
            std::os::unix::fs::symlink(&file, dir.path().join(name)).unwrap();
        }
        assert!(state.cached_bgp(Duration::from_secs(3600), 64).is_err());
        assert!(state.save_bgp(b"new").is_err());
        assert!(state.reserve_bgp_download(Duration::ZERO).is_err());
        assert_eq!(fs::read(file).unwrap(), b"untouched");
    }
}
