//! 城市级地址库：经管理 API 下载、看进度、删掉，和节点列表里的位置。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use i3t_model::admin::geo::{GeoFailureCode, GeoStatus, Location};
use i3t_model::admin::{NetworkId, action};
use i3t_model::control::Declared;
use tower::ServiceExt;

use crate::controller::testing::Lab;
use crate::geo::city::CityBase;
use crate::geo::testing::{Mirror, city_database};
use crate::store::LogFilter;
use crate::webui::WebUi;
use crate::{Controller, admin};

struct Api {
    router: Router,
    token: String,
}

impl Api {
    async fn call(&self, method: Method, path: &str) -> (StatusCode, serde_json::Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .body(Body::empty())
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, if body.is_empty() { serde_json::Value::Null } else { serde_json::from_slice(&body).unwrap() })
    }

    /// 等下载做完，返回那时的现状。
    async fn settled(&self) -> GeoStatus {
        let started = Instant::now();
        loop {
            let status: GeoStatus = serde_json::from_value(self.call(Method::GET, "/geo").await.1).unwrap();
            if status.download.is_none() {
                return status;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "下载一直没有做完：{status:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// 一个网络、一个从 198.51.100.7 连上来的节点，和它的管理 API。下载地址是 `mirror`。
fn open(mirror: &Mirror, dir: &Path) -> (Arc<Controller>, Api, NetworkId) {
    let mut lab = Lab::new();
    lab.controller.set_geo(CityBase::open(dir.to_owned(), mirror.url()));
    let network = lab.network("home").id;
    lab.join_offline(network, &[], Declared::default());
    let controller = Arc::new(lab.controller);
    let token = controller.issue_admin_token().unwrap();
    let router = admin::router(Arc::clone(&controller), &WebUi::NotIncluded);
    (controller, Api { router, token }, network)
}

fn actions(controller: &Controller) -> Vec<String> {
    let filter = LogFilter { action: Some("geo".to_owned()), limit: 10, ..LogFilter::default() };
    controller.oplog_filtered(&filter).unwrap().into_iter().map(|entry| entry.action).collect()
}

#[tokio::test]
async fn nodes_get_a_city_once_the_database_is_downloaded_and_lose_it_when_it_is_removed() {
    // 每个月的都放一份：测试跑在哪个月都行。
    let packed = Mirror::gzip(&city_database("DBIP-City-Lite", 100, &[("198.51.100.0/24", "JP", Some(("Tokyo", 35.5, 139.75)))]));
    let mirror = Mirror::serve_any(packed);
    let dir = tempfile::tempdir().unwrap();
    let (controller, api, network) = open(&mirror, dir.path());
    let node = || controller.nodes(network).unwrap().remove(0);
    assert_eq!((node().country, node().location), (None, None), "文档用的地址在自带的库里没有国家");

    let (status, begun) = api.call(Method::POST, "/geo/download").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(begun["download"].is_object(), "马上就答，下载在后面做：{begun}");
    let settled = api.settled().await;
    assert_eq!(settled.database.unwrap().kind, "DBIP-City-Lite");
    assert_eq!(settled.failure, None);
    assert_eq!(node().country.as_deref(), Some("JP"));
    assert_eq!(node().location, Some(Location { lat: 35.5, lon: 139.75, city: Some("Tokyo".to_owned()) }));

    assert_eq!(api.call(Method::DELETE, "/geo").await.0, StatusCode::NO_CONTENT);
    assert_eq!(node().location, None);
    assert_eq!(api.call(Method::DELETE, "/geo").await.0, StatusCode::NO_CONTENT, "本来就没有装");
    assert_eq!(actions(&controller), [action::GEO_REMOVE, action::GEO_INSTALL], "没有东西可删的那一次不记");
}

#[tokio::test]
async fn a_failed_download_is_reported_and_a_running_one_blocks_the_others() {
    let mirror = Mirror::serve([]);
    let dir = tempfile::tempdir().unwrap();
    let (controller, api, _) = open(&mirror, dir.path());
    api.call(Method::POST, "/geo/download").await;
    assert_eq!(api.settled().await.failure.unwrap().code, GeoFailureCode::Fetch);
    assert_eq!(actions(&controller), Vec::<String>::new());

    let ticket = controller.begin_geo_download().unwrap();
    for (method, path) in [(Method::POST, "/geo/download"), (Method::DELETE, "/geo")] {
        let (status, body) = api.call(method, path).await;
        assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::CONFLICT, Some("busy")), "{body}");
    }
    drop(ticket);
}

#[tokio::test]
async fn a_controller_without_a_data_directory_refuses_to_download() {
    let lab = Lab::new();
    let error = lab.controller.begin_geo_download().err().unwrap();
    assert_eq!(error.what().as_deref(), Some("data_dir"));
}
