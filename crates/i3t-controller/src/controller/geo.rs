//! 城市级地址库的管理：看现状、下载、删掉。库本身见 [`crate::geo::city`]。

use std::sync::Arc;

use i3t_model::admin::action;
use i3t_model::admin::geo::GeoStatus;
use serde_json::json;

use super::Controller;
use crate::error::Error;
use crate::geo::city::{CityBase, Ticket};

impl Controller {
    pub(super) fn set_geo(&mut self, geo: CityBase) {
        let geo = Arc::new(geo);
        self.geo = Arc::clone(&geo);
        self.inner_mut().geo = geo;
    }

    /// 城市级地址库的现状：装着哪一份、下载到哪了、上次为什么失败。
    #[must_use]
    pub fn geo_status(&self) -> GeoStatus {
        self.geo.status()
    }

    /// 占住下载的位子，之后用 [`Controller::run_geo_download`] 去做。
    ///
    /// # Errors
    ///
    /// 已经有一个下载在进行，或者这个 controller 没有数据目录。
    pub(crate) fn begin_geo_download(&self) -> Result<Ticket, Error> {
        self.geo.begin().ok_or_else(|| {
            if self.geo.can_install() {
                Error::Busy("城市级地址库正在下载".to_owned())
            } else {
                Error::Invalid { what: "data_dir", message: "controller 没有数据目录，不能安装城市级地址库".to_owned() }
            }
        })
    }

    /// 下载城市级地址库并装上，阻塞到做完（几分钟），期间不拿 controller 的锁。失败的原因在 [`Controller::geo_status`] 里。
    pub(crate) fn run_geo_download(&self, ticket: Ticket) {
        match ticket.run(self.clock.now()) {
            Ok(installed) => {
                tracing::info!(kind = %installed.kind, built_at = installed.built_at, "城市级地址库已安装");
                let params = json!({ "kind": installed.kind, "built_at": installed.built_at, "size": installed.size });
                self.log_geo(action::GEO_INSTALL, &format!("安装城市级地址库 {}", installed.kind), params);
            }
            Err(failure) => tracing::warn!(code = ?failure.code, detail = %failure.detail, "下载城市级地址库失败"),
        }
    }

    /// 删掉下载来的城市级地址库。手工放的不动，有的话接着用它；没有的话节点的位置退回到国家或地区。没有下载过时什么都不做。
    ///
    /// # Errors
    ///
    /// 正在下载，或者删不掉文件。
    pub fn remove_geo(&self) -> Result<(), Error> {
        // 占着下载的位子去删，免得和刚下完要装上的那一份撞上。
        let _ticket = self.begin_geo_download()?;
        if let Some(removed) = self.geo.remove()? {
            tracing::info!(kind = %removed.kind, "城市级地址库已删除");
            self.log_geo(action::GEO_REMOVE, &format!("删除城市级地址库 {}", removed.kind), json!({ "kind": removed.kind }));
        }
        Ok(())
    }

    /// 文件已经装上、删掉了：操作记录写不进去不改变结果，只进日志。
    fn log_geo(&self, action: &str, detail: &str, params: serde_json::Value) {
        let inner = self.lock();
        let now = inner.clock.now();
        if let Err(error) = inner.store.log(now, None, action, detail, params) {
            tracing::warn!(%error, action, "写入操作记录失败");
        }
    }
}
