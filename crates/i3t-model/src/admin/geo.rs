//! 节点的地理位置，和 controller 上可选的城市级地址库（`/geo`）。
//!
//! 程序自带的地址库只到国家或地区。管理员可以让 controller 另外下载一份城市级的（DB-IP 的 IP to City Lite，
//! 压缩后约 60 MB），装上之后节点才有 [`Location`]。没有装时界面把节点画在国家或地区的中心。

use serde::{Deserialize, Serialize};

use super::Timestamp;

/// 出口地址所在的大致位置，城市级。来自地址库，不是节点报的：可能偏几十公里，也可能是运营商登记的地方。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    /// 纬度，北纬为正，−90 到 90。
    pub lat: f64,
    /// 经度，东经为正，−180 到 180。
    pub lon: f64,
    /// 城市的英文名字；库里没有时是 `null`。
    #[serde(default)]
    pub city: Option<String>,
}

// 坐标都是有限的数：controller 只给出范围之内的，JSON 也写不出 NaN。
impl Eq for Location {}

/// 城市级地址库的现状（`GET /geo`）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GeoStatus {
    /// 在用的库；没有装时是 `null`。
    #[serde(default)]
    pub database: Option<GeoDatabase>,
    /// 下载来的库，更新换的、删除删的都是它；没有下载过时是 `null`。一般就是在用的那一份，手工放的比它新时不是。
    #[serde(default)]
    pub downloaded: Option<GeoDatabase>,
    /// 正在进行的下载；没有时是 `null`。
    #[serde(default)]
    pub download: Option<GeoDownload>,
    /// 最近一次下载失败的原因。重新开始下载时清掉，controller 重启后也没有了。
    #[serde(default)]
    pub failure: Option<GeoFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoDatabase {
    /// 库自己写的种类，例如 `DBIP-City-Lite`。
    pub kind: String,
    /// 库是什么时候生成的。
    pub built_at: Timestamp,
    /// 在磁盘上占多少字节。
    pub size: u64,
    /// 手工放进数据目录的，不是下载来的。controller 不动它，只能到服务器上删。
    #[serde(default)]
    pub manual: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoDownload {
    /// 已经收到多少字节（压缩着的）。
    pub received: u64,
    /// 一共多少字节；还没有连上、或者对方没有说时是 `null`。
    #[serde(default)]
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoFailure {
    pub code: GeoFailureCode,
    /// 原话，例如网络库报的错。
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeoFailureCode {
    /// 下载不下来：连不上、中途断开、对方回了错误。
    Fetch,
    /// 下载下来的不是一份能用的城市级地址库。
    Invalid,
    /// 写不进数据目录（没有权限、磁盘满了）。
    Storage,
    /// 更新的 controller 才有的取值。
    #[serde(other)]
    Unknown,
}
