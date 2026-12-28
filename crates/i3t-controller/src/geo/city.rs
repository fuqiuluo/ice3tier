//! 可选的城市级地址库：管理员要时从 DB-IP 下载，装上之后节点才有城市级的位置。
//!
//! 最多有两份，各管各的：
//!
//! - 下载来的，固定是数据目录里的 `geo/downloaded/city.mmdb`。下载、更新、删除只动这一个文件：先写到旁边的临时文件，
//!   看过能用再改名换掉，从不就地改。
//! - 手工放的，`geo/` 里的 `.mmdb`（下载不了的地方用），controller 启动时装上生成得最晚的那一份，从不改动它们。
//!
//! 两份都有时用生成得晚的，一样晚时用下载来的。一份读不了只是没有这一份，另一份照常用：位置只是给人看的，
//! 不能让 controller 起不来。能不能用看里面有没有坐标，不看它自称是什么（`database_type` 各家写法不一样）。
//!
//! 不随程序发布：压缩后约 60 MB，自带的国家库只有 4 MB。用内存映射读，不占常驻内存。
//! 下载和文件操作都是阻塞的，要在阻塞线程上调用，并且不能拿着 controller 的锁。

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use flate2::read::GzDecoder;
use i3t_model::admin::Timestamp;
use i3t_model::admin::geo::{GeoDatabase, GeoDownload, GeoFailure, GeoFailureCode, GeoStatus, Location};
use maxminddb::{LookupResult, Mmap, PathElement, Reader, WithinOptions};

use super::{ISO_CODE, iso_code};
use crate::error::Error;

/// 数据目录里放城市级地址库的子目录。手工放的直接在它里面。
pub(crate) const DIR: &str = "geo";
/// 它里面归 controller 管的子目录，和下载来的那一份在里面叫什么。
const DOWNLOADED_DIR: &str = "downloaded";
const DOWNLOADED_FILE: &str = "city.mmdb";
const PARTIAL_FILE: &str = "city.mmdb.part";
const EXTENSION: &str = "mmdb";

/// 下载地址的前缀，后面是 `dbip-city-lite-<年>-<月>.mmdb.gz`。
pub(crate) const DEFAULT_SOURCE: &str = "https://download.db-ip.com/free";

/// 看一份库里有没有坐标时最多看多少条记录。只到国家的、ASN 的一条也没有；城市级的头几条里就有。
const SAMPLE: usize = 1000;

/// 压缩着的最多收这么多，解开之后最多写这么多：一个乱来的下载地址写不满磁盘。现在的库分别约 60 MB 和 120 MB。
const MAX_PACKED: u64 = 512 * 1024 * 1024;
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 整个下载最多用多久：几十 KB/s 的线路上也要能下完。
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// 这么久一个字节都没有收到就算断了：连接悄悄没了的时候，不能占着下载的位子等满一小时。
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

const LATITUDE: [PathElement<'static>; 2] = [PathElement::Key("location"), PathElement::Key("latitude")];
const LONGITUDE: [PathElement<'static>; 2] = [PathElement::Key("location"), PathElement::Key("longitude")];
const CITY_NAME: [PathElement<'static>; 3] = [PathElement::Key("city"), PathElement::Key("names"), PathElement::Key("en")];

/// 一个地址在城市级地址库里查到的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) country: Option<String>,
    pub(crate) location: Location,
}

struct Installed {
    reader: Reader<Mmap>,
    info: GeoDatabase,
}

#[derive(Default)]
struct Loaded {
    manual: Option<Installed>,
    downloaded: Option<Installed>,
}

impl Loaded {
    /// 在用的那一份：生成得晚的，一样晚时是下载来的。
    fn used(&self) -> Option<&Installed> {
        // 一样大时 `max_by_key` 取后面的。
        [&self.manual, &self.downloaded].into_iter().flatten().max_by_key(|installed| installed.info.built_at)
    }
}

/// 一个文件为什么不能当城市级地址库用。
#[derive(Debug, thiserror::Error)]
enum Unusable {
    #[error(transparent)]
    Read(#[from] maxminddb::MaxMindDbError),
    #[error("database_type = {0}：记录里没有坐标（location.latitude、location.longitude）")]
    NoCoordinates(String),
}

#[derive(Default)]
struct Job {
    download: Option<GeoDownload>,
    failure: Option<GeoFailure>,
}

/// 城市级地址库：装着的那一份，和正在进行的下载。
pub(crate) struct CityBase {
    /// 没有数据目录的 controller（测试）是 `None`：装不了。
    dir: Option<PathBuf>,
    source: String,
    /// 多久收不到东西算断了（[`STALL_TIMEOUT`]）。
    stall: Duration,
    loaded: RwLock<Loaded>,
    job: Mutex<Job>,
}

impl CityBase {
    /// 没有数据目录：什么都查不到，也下载不了。
    pub(crate) fn none() -> Self {
        Self { dir: None, source: DEFAULT_SOURCE.to_owned(), stall: STALL_TIMEOUT, loaded: RwLock::default(), job: Mutex::default() }
    }

    /// 装上 `dir` 里已有的。读不了的跳过、记一条日志。
    pub(crate) fn open(dir: PathBuf, source: String) -> Self {
        // 上次下载到一半就停了的 controller 留下的。
        let _absent = fs::remove_file(partial_file(&dir));
        let loaded = Loaded { manual: open_manual(&dir), downloaded: open_downloaded(&dir) };
        if let Some(used) = loaded.used() {
            tracing::info!(kind = %used.info.kind, built_at = used.info.built_at, manual = used.info.manual, "已加载城市级地址库");
        }
        Self { dir: Some(dir), loaded: RwLock::new(loaded), source, ..Self::none() }
    }

    fn job(&self) -> MutexGuard<'_, Job> {
        self.job.lock().expect("geo job mutex poisoned")
    }

    pub(crate) fn status(&self) -> GeoStatus {
        let (database, downloaded) = {
            let loaded = self.loaded.read().expect("geo lock poisoned");
            let info = |installed: &Installed| installed.info.clone();
            (loaded.used().map(info), loaded.downloaded.as_ref().map(info))
        };
        let job = self.job();
        GeoStatus { database, downloaded, download: job.download, failure: job.failure.clone() }
    }

    /// 查一个地址。没有装库、库里没有它、或者它没有坐标时是 `None`。
    pub(crate) fn find(&self, ip: IpAddr) -> Option<Found> {
        let loaded = self.loaded.read().expect("geo lock poisoned");
        let found = loaded.used()?.reader.lookup(ip.to_canonical()).ok()?;
        let (lat, lon) = coordinates(&found)?;
        let city: Option<&str> = found.decode_path(&CITY_NAME).ok().flatten();
        let country: Option<&str> = found.decode_path(&ISO_CODE).ok().flatten();
        Some(Found {
            country: country.and_then(iso_code),
            location: Location { lat, lon, city: city.filter(|name| !name.is_empty()).map(str::to_owned) },
        })
    }

    /// 占住下载的位子。同一时刻只有一个下载；已经有一个、或者没有数据目录时是 `None`。
    pub(crate) fn begin(self: &Arc<Self>) -> Option<Ticket> {
        let dir = self.dir.clone()?;
        let mut job = self.job();
        if job.download.is_some() {
            return None;
        }
        *job = Job { download: Some(GeoDownload { received: 0, total: None }), failure: None };
        drop(job);
        Some(Ticket { base: Arc::clone(self), dir })
    }

    /// 有没有地方放。没有数据目录的 controller 装不了。
    pub(crate) fn can_install(&self) -> bool {
        self.dir.is_some()
    }

    /// 删掉下载来的那一份。手工放的不动，有的话接着用它。返回删掉的；没有下载过时是 `None`。删不掉时照旧在用。
    pub(crate) fn remove(&self) -> Result<Option<GeoDatabase>, Error> {
        let Some(dir) = &self.dir else { return Ok(None) };
        let path = downloaded_file(dir);
        let mut loaded = self.loaded.write().expect("geo lock poisoned");
        // 先放开映射：Windows 上还映射着的文件删不掉。
        let old = loaded.downloaded.take().map(|installed| installed.info);
        match fs::remove_file(&path) {
            Ok(()) => Ok(old),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(old),
            Err(source) => {
                loaded.downloaded = open_downloaded(dir);
                Err(Error::Io { path, source })
            }
        }
    }
}

/// 一次下载。扔掉它（做完了、出错了、panic）就让出位子。
pub(crate) struct Ticket {
    base: Arc<CityBase>,
    /// 放地址库的目录（[`DIR`]）。
    dir: PathBuf,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.base.job().download = None;
    }
}

impl Ticket {
    /// 下载 `now` 所在的月份的库并装上，阻塞到做完。月初新的一份还没有放出来时用上个月的。返回下载来的那一份；
    /// 手工放的比它新时在用的还是手工放的。失败时原来装着的照旧，原因记在 [`CityBase::status`] 里。
    pub(crate) fn run(self, now: Timestamp) -> Result<GeoDatabase, GeoFailure> {
        let outcome = self.download(now);
        if outcome.is_err() {
            let _absent = fs::remove_file(partial_file(&self.dir));
        }
        if let Err(failure) = &outcome {
            self.base.job().failure = Some(failure.clone());
        }
        outcome
    }

    fn download(&self, now: Timestamp) -> Result<GeoDatabase, GeoFailure> {
        let dir = self.dir.join(DOWNLOADED_DIR);
        fs::create_dir_all(&dir).map_err(storage(&dir))?;
        let partial = partial_file(&self.dir);
        let this_month = month_of(now);
        if !self.fetch(this_month, &partial)? {
            let previous = previous_month(this_month);
            if !self.fetch(previous, &partial)? {
                return Err(failure(GeoFailureCode::Fetch, format!("{}: 404", self.url(previous))));
            }
        }
        // 先看它能不能用，再换掉原来的。看完就放开：Windows 上映射着的文件改不了名。
        drop(open(&partial, false).map_err(|error| failure(GeoFailureCode::Invalid, error.to_string()))?);
        self.install(&partial)
    }

    fn url(&self, month: (i64, i64)) -> String {
        format!("{}/dbip-city-lite-{}.mmdb.gz", self.base.source, stamp(month))
    }

    /// 取一个月份的库，解开写到 `to`。那个月的还没有（404）时返回 `false`。
    fn fetch(&self, month: (i64, i64), to: &Path) -> Result<bool, GeoFailure> {
        let url = self.url(month);
        let unreachable = |error: &dyn std::fmt::Display| failure(GeoFailureCode::Fetch, format!("{url}: {error}"));
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_per_read(Some(self.base.stall))
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .build()
            .new_agent();
        let response = match agent.get(&url).call() {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(404)) => return Ok(false),
            Err(error) => return Err(unreachable(&error)),
        };
        let total = response.body().content_length();
        self.base.job().download = Some(GeoDownload { received: 0, total });
        let body = Counted { inner: response.into_body().into_reader().take(MAX_PACKED), base: &self.base };
        let mut unpacked = GzDecoder::new(body).take(MAX_UNPACKED);
        let mut out = File::create(to).map_err(storage(to))?;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            // 读和写分开报：读不出来是网络或者内容的事，写不进去是磁盘的事。
            let read = match unpacked.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData) => {
                    return Err(failure(GeoFailureCode::Invalid, format!("{url}: {error}")));
                }
                Err(error) => return Err(unreachable(&error)),
            };
            out.write_all(buffer.get(..read).unwrap_or_default()).map_err(storage(to))?;
        }
        out.sync_all().map_err(storage(to))?;
        Ok(true)
    }

    /// 拿下载好的换掉原来那一份。换不掉时原来的照旧在用。
    fn install(&self, partial: &Path) -> Result<GeoDatabase, GeoFailure> {
        let target = downloaded_file(&self.dir);
        let mut loaded = self.base.loaded.write().expect("geo lock poisoned");
        // 先放开映射：Windows 上换不掉还映射着的文件。
        loaded.downloaded = None;
        let renamed = fs::rename(partial, &target).map_err(storage(&target));
        loaded.downloaded = open_downloaded(&self.dir);
        renamed?;
        let installed = loaded.downloaded.as_ref().map(|installed| installed.info.clone());
        installed.ok_or_else(|| failure(GeoFailureCode::Storage, format!("{}: 装上之后读不出来", target.display())))
    }
}

/// 数着读了多少字节，写进下载的进度。
struct Counted<'a, R> {
    inner: R,
    base: &'a CityBase,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        if let Some(download) = &mut self.base.job().download {
            download.received += read as u64;
        }
        Ok(read)
    }
}

fn failure(code: GeoFailureCode, detail: String) -> GeoFailure {
    GeoFailure { code, detail }
}

fn storage(path: &Path) -> impl Fn(io::Error) -> GeoFailure {
    let path = path.display().to_string();
    move |error| failure(GeoFailureCode::Storage, format!("{path}: {error}"))
}

fn downloaded_file(dir: &Path) -> PathBuf {
    dir.join(DOWNLOADED_DIR).join(DOWNLOADED_FILE)
}

fn partial_file(dir: &Path) -> PathBuf {
    dir.join(DOWNLOADED_DIR).join(PARTIAL_FILE)
}

/// 手工放在 `dir` 里（不进子目录）的 `.mmdb` 里能用的、生成得最晚的一份。
fn open_manual(dir: &Path) -> Option<Installed> {
    let entries = match fs::read_dir(dir).and_then(Iterator::collect::<io::Result<Vec<_>>>) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %dir.display(), %error, "无法列出手工放的城市级地址库，已跳过");
            return None;
        }
    };
    let paths = entries.into_iter().map(|entry| entry.path());
    let databases = paths.filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION)));
    databases
        .filter_map(|path| open(&path, true).map_err(|error| skipped(&path, &error)).ok())
        .max_by_key(|installed| installed.info.built_at)
}

/// 下载来的那一份；没有下载过是平常事，不作声。
fn open_downloaded(dir: &Path) -> Option<Installed> {
    let path = downloaded_file(dir);
    match open(&path, false) {
        Ok(installed) => Some(installed),
        Err(Unusable::Read(maxminddb::MaxMindDbError::Io(error))) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            skipped(&path, &error);
            None
        }
    }
}

fn skipped(path: &Path, error: &Unusable) {
    tracing::warn!(path = %path.display(), %error, "无法加载城市级地址库，已跳过");
}

/// 打开一份城市级地址库。启动时装的、刚下载来的都经过这里：只到国家的、ASN 的也打得开，但里面没有坐标。
fn open(path: &Path, manual: bool) -> Result<Installed, Unusable> {
    // SAFETY: 下载来的归 controller 管，它只整个换掉、删掉，从不就地改或截短；换掉、删掉之前先放开映射。
    // 手工放的 controller 只读；放进来、换掉时要求先停下 controller（见部署文档）。
    let reader = unsafe { Reader::open_mmap(path)? };
    let kind = reader.metadata().database_type.clone();
    if !has_coordinates(&reader)? {
        return Err(Unusable::NoCoordinates(kind));
    }
    let size = fs::metadata(path).map(|metadata| metadata.len()).unwrap_or_default();
    let info = GeoDatabase { kind, built_at: reader.metadata().build_epoch, size, manual };
    Ok(Installed { reader, info })
}

fn has_coordinates(reader: &Reader<Mmap>) -> Result<bool, maxminddb::MaxMindDbError> {
    for record in reader.networks(WithinOptions::default())?.take(SAMPLE) {
        if coordinates(&record?).is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 一条记录里的纬度和经度。没有写、超出范围时是 `None`；有的库拿 (0, 0) 表示不知道，那里是几内亚湾，没有节点。
fn coordinates(record: &LookupResult<'_, Mmap>) -> Option<(f64, f64)> {
    let lat: f64 = record.decode_path(&LATITUDE).ok()??;
    let lon: f64 = record.decode_path(&LONGITUDE).ok()??;
    let known = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && (lat != 0.0 || lon != 0.0);
    known.then_some((lat, lon))
}

/// 一个时刻（UTC）在哪一年哪一月。Howard Hinnant 的 `civil_from_days`，只取年和月。
fn month_of(at: Timestamp) -> (i64, i64) {
    let days = i64::try_from(at / 86_400).unwrap_or_default() + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // 这个算法里一年从三月开始。
    let shifted = (5 * day_of_year + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month)
}

const fn previous_month((year, month): (i64, i64)) -> (i64, i64) {
    if month == 1 { (year - 1, 12) } else { (year, month - 1) }
}

fn stamp((year, month): (i64, i64)) -> String {
    format!("{year:04}-{month:02}")
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Mirror, city_database};
    use super::*;

    /// 2026-12-27。
    const NOW: Timestamp = 1_798_329_600;
    const DECEMBER: &str = "/dbip-city-lite-2026-12.mmdb.gz";
    const NOVEMBER: &str = "/dbip-city-lite-2026-11.mmdb.gz";

    fn base(mirror: &Mirror, dir: &Path) -> Arc<CityBase> {
        Arc::new(CityBase::open(dir.to_owned(), mirror.url()))
    }

    /// `built_at` 时生成的一份，203.0.113.0/24 在 `city`。
    fn database(built_at: u64, city: &str) -> Vec<u8> {
        city_database("DBIP-City-Lite", built_at, &[("203.0.113.0/24", "CN", Some((city, 30.25, 120.125)))])
    }

    /// 之前下载来的那一份：100 时生成的，在杭州。
    fn put_downloaded(dir: &Path) {
        fs::create_dir_all(dir.join(DOWNLOADED_DIR)).unwrap();
        fs::write(downloaded_file(dir), database(100, "Hangzhou")).unwrap();
    }

    /// 现在 203.0.113.9 在哪个城市。
    fn city_of(base: &CityBase) -> Option<String> {
        base.find("203.0.113.9".parse().unwrap())?.location.city
    }

    /// 目录里（不进子目录）有哪些文件，按名字排。
    fn names(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir).unwrap().map(Result::unwrap).filter(|entry| entry.path().is_file());
        let mut names: Vec<_> = entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn months_follow_the_calendar() {
        assert_eq!(month_of(0), (1970, 1));
        assert_eq!(month_of(NOW), (2026, 12));
        // 2024-02-29 23:59:59 和下一秒。
        assert_eq!(month_of(1_709_251_199), (2024, 2));
        assert_eq!(month_of(1_709_251_200), (2024, 3));
        assert_eq!(stamp(previous_month((2027, 1))), "2026-12");
    }

    #[test]
    fn a_downloaded_database_is_installed_and_survives_a_restart() {
        let mirror = Mirror::serve([(DECEMBER, Mirror::gzip(&database(100, "Hangzhou")))]);
        let dir = tempfile::tempdir().unwrap();
        let city = base(&mirror, dir.path());
        assert_eq!(city.find("203.0.113.9".parse().unwrap()), None, "还没有装");

        let installed = city.begin().unwrap().run(NOW).unwrap();
        assert_eq!((installed.kind.as_str(), installed.built_at, installed.manual), ("DBIP-City-Lite", 100, false));
        let expected = GeoStatus { database: Some(installed.clone()), downloaded: Some(installed), ..GeoStatus::default() };
        assert_eq!(city.status(), expected);
        let found = city.find("203.0.113.9".parse().unwrap()).unwrap();
        assert_eq!(found.country.as_deref(), Some("CN"));
        assert_eq!(found.location, Location { lat: 30.25, lon: 120.125, city: Some("Hangzhou".to_owned()) });
        assert_eq!(city.find("::ffff:203.0.113.9".parse().unwrap()), Some(found), "映射的 IPv6 地址按 IPv4 查");
        assert_eq!(city.find("198.51.100.1".parse().unwrap()), None, "库里没有的地址");

        drop(city);
        assert_eq!(city_of(&base(&mirror, dir.path())).as_deref(), Some("Hangzhou"), "重新打开之后还在");
    }

    #[test]
    fn last_month_is_used_until_this_month_is_published() {
        let mirror = Mirror::serve([(NOVEMBER, Mirror::gzip(&database(100, "Hangzhou")))]);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(base(&mirror, dir.path()).begin().unwrap().run(NOW).unwrap().built_at, 100);
    }

    #[test]
    fn a_new_download_replaces_the_old_one_and_can_be_removed() {
        let mirror = Mirror::serve([(DECEMBER, Mirror::gzip(&database(200, "Shanghai")))]);
        let dir = tempfile::tempdir().unwrap();
        put_downloaded(dir.path());
        let city = base(&mirror, dir.path());
        assert_eq!(city_of(&city).as_deref(), Some("Hangzhou"));

        city.begin().unwrap().run(NOW).unwrap();
        assert_eq!(city_of(&city).as_deref(), Some("Shanghai"));
        let downloaded = dir.path().join(DOWNLOADED_DIR);
        assert_eq!(names(&downloaded), [DOWNLOADED_FILE], "只有一份，下载中的也没有留下");

        assert_eq!(city.remove().unwrap().unwrap().built_at, 200);
        assert_eq!(names(&downloaded), Vec::<String>::new());
        assert_eq!(city.status(), GeoStatus::default());
        assert_eq!(city.remove().unwrap(), None, "已经没有了");
    }

    /// 手工放的和下载来的各是什么时候生成的（`None` 是没有），用的是哪一份。
    #[test]
    fn the_later_build_is_used_and_a_tie_goes_to_the_download() {
        let table = [
            (None, None, None),
            (Some(100), None, Some("manual")),
            (None, Some(100), Some("downloaded")),
            (Some(200), Some(100), Some("manual")),
            (Some(100), Some(200), Some("downloaded")),
            (Some(100), Some(100), Some("downloaded")),
        ];
        let mirror = Mirror::serve([]);
        for (manual, downloaded, used) in table {
            let dir = tempfile::tempdir().unwrap();
            if let Some(built_at) = manual {
                // 和下载来的同名也一样：看的是放在哪里，不是叫什么。
                fs::write(dir.path().join(DOWNLOADED_FILE), database(built_at, "manual")).unwrap();
                fs::write(dir.path().join("older.MMDB"), database(built_at - 50, "older")).unwrap();
            }
            put_downloaded(dir.path());
            match downloaded {
                Some(built_at) => fs::write(downloaded_file(dir.path()), database(built_at, "downloaded")).unwrap(),
                None => fs::remove_file(downloaded_file(dir.path())).unwrap(),
            }
            let city = base(&mirror, dir.path());
            assert_eq!(city_of(&city).as_deref(), used, "手工放的 {manual:?}，下载来的 {downloaded:?}");
            let status = city.status();
            assert_eq!(status.database.map(|database| database.manual), used.map(|used| used == "manual"));
            assert_eq!(status.downloaded.map(|database| database.built_at), downloaded);
        }
    }

    #[test]
    fn updating_and_removing_never_touch_what_was_put_there_by_hand() {
        let mirror = Mirror::serve([(DECEMBER, Mirror::gzip(&database(100, "Hangzhou")))]);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("dbip-city-lite-2026-11.mmdb"), database(200, "Shanghai")).unwrap();
        let city = base(&mirror, dir.path());
        assert_eq!(city.remove().unwrap(), None, "没有下载过，没有东西可删");

        let downloaded = city.begin().unwrap().run(NOW).unwrap();
        assert_eq!(city.status().downloaded, Some(downloaded.clone()));
        assert_eq!(city_of(&city).as_deref(), Some("Shanghai"), "下载来的更旧，还用手工放的那一份");
        assert_eq!(city.remove().unwrap(), Some(downloaded));
        assert_eq!(city_of(&city).as_deref(), Some("Shanghai"));
        assert_eq!(names(dir.path()), ["dbip-city-lite-2026-11.mmdb"]);
    }

    /// 能不能用看有没有坐标，不看 `database_type`：`DBIP-ISP (compat=Enterprise)` 这样的名字里有 Enterprise，也没有坐标。
    #[test]
    fn a_database_counts_only_if_it_has_coordinates() {
        let without = [("203.0.113.0/24", "CN", None)];
        let nowhere = [("203.0.113.0/24", "CN", Some(("", 0.0, 0.0)))];
        let second = [("192.0.2.0/24", "CN", None), ("203.0.113.0/24", "CN", Some(("Hangzhou", 30.25, 120.125)))];
        let cases = [
            (city_database("DBIP-ISP (compat=Enterprise)", 300, &without), false),
            (city_database("GeoLite2-City", 300, &nowhere), false),
            (city_database("GeoLite2-City", 300, &[]), false),
            (city_database("My-Own-Places", 300, &second), true),
        ];
        for (index, (content, usable)) in cases.into_iter().enumerate() {
            let mirror = Mirror::serve([(DECEMBER, Mirror::gzip(&content))]);
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("by-hand.mmdb"), content).unwrap();
            let city = base(&mirror, dir.path());
            assert_eq!(city.status().database.is_some(), usable, "启动时，第 {index} 种");
            let outcome = city.begin().unwrap().run(NOW).map_err(|failure| failure.code);
            assert_eq!(outcome.err(), (!usable).then_some(GeoFailureCode::Invalid), "下载时，第 {index} 种");
        }
    }

    #[test]
    fn a_failed_download_keeps_the_old_database_and_says_why() {
        let whole = Mirror::gzip(&database(200, "Shanghai"));
        let cases = [
            (Vec::new(), GeoFailureCode::Fetch),
            (vec![(DECEMBER, b"not gzip at all".to_vec())], GeoFailureCode::Invalid),
            (vec![(DECEMBER, Mirror::gzip(b"not a database"))], GeoFailureCode::Invalid),
            (vec![(DECEMBER, whole[..whole.len() / 2].to_vec())], GeoFailureCode::Fetch),
        ];
        for (files, code) in cases {
            let mirror = Mirror::serve(files);
            let dir = tempfile::tempdir().unwrap();
            put_downloaded(dir.path());
            let city = base(&mirror, dir.path());
            let failure = city.begin().unwrap().run(NOW).unwrap_err();
            assert_eq!(failure.code, code, "{failure:?}");
            let status = city.status();
            assert_eq!((status.failure, status.download), (Some(failure), None));
            assert_eq!(city_of(&city).as_deref(), Some("Hangzhou"), "原来那一份还在用");
            assert_eq!(names(&dir.path().join(DOWNLOADED_DIR)), [DOWNLOADED_FILE], "没下完的不留着");
        }
    }

    #[test]
    fn a_download_that_stops_arriving_is_given_up() {
        let mirror = Mirror::stall(Mirror::gzip(&database(200, "Shanghai")));
        let dir = tempfile::tempdir().unwrap();
        let stall = Duration::from_millis(200);
        let city = Arc::new(CityBase { stall, ..CityBase::open(dir.path().to_owned(), mirror.url()) });
        let failure = city.begin().unwrap().run(NOW).unwrap_err();
        assert_eq!(failure.code, GeoFailureCode::Fetch, "{failure:?}");
        assert!(city.begin().is_some(), "位子让出来了");
    }

    /// 换不掉、删不掉时说得出是哪个文件，原来那一份照旧在用；列不出手工放的有哪些时，下载来的照样能用。
    #[cfg(unix)]
    #[test]
    fn without_permission_the_database_stays_in_use_and_the_error_names_the_file() {
        use std::os::unix::fs::PermissionsExt as _;

        let allow = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        let mirror = Mirror::serve([(DECEMBER, Mirror::gzip(&database(200, "Shanghai")))]);
        let dir = tempfile::tempdir().unwrap();
        put_downloaded(dir.path());
        allow(dir.path(), 0o300);
        // root 不受权限限制，这个测试在它下面没有意义。
        if fs::read_dir(dir.path()).is_ok() {
            allow(dir.path(), 0o700);
            return;
        }
        let city = base(&mirror, dir.path());
        assert_eq!(city_of(&city).as_deref(), Some("Hangzhou"), "列不出 geo/ 里有什么，不耽误下载来的");

        let downloaded = dir.path().join(DOWNLOADED_DIR);
        allow(&downloaded, 0o500);
        let removed = city.remove();
        let updated = city.begin().unwrap().run(NOW);
        allow(&downloaded, 0o700);
        allow(dir.path(), 0o700);
        match removed {
            Err(Error::Io { path, source }) => {
                assert_eq!((path, source.kind()), (downloaded_file(dir.path()), io::ErrorKind::PermissionDenied));
            }
            other => panic!("应当删不掉：{other:?}"),
        }
        assert_eq!(updated.unwrap_err().code, GeoFailureCode::Storage);
        assert_eq!(city_of(&city).as_deref(), Some("Hangzhou"), "照旧在用");
        assert!(city.remove().unwrap().is_some(), "权限恢复之后删得掉");
        assert_eq!(city_of(&city), None);
    }

    #[test]
    fn only_one_download_runs_at_a_time() {
        let mirror = Mirror::serve([]);
        let dir = tempfile::tempdir().unwrap();
        let city = base(&mirror, dir.path());
        let ticket = city.begin().unwrap();
        assert!(city.begin().is_none());
        assert!(city.status().download.is_some());
        drop(ticket);
        assert!(city.begin().is_some(), "让出位子之后可以再来");
        assert!(Arc::new(CityBase::none()).begin().is_none(), "没有数据目录的下载不了");
    }
}
