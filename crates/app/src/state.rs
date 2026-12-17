//! 应用状态：适配器与模块门面的组装结果，由 axum `State` 注入处理函数。

use std::sync::Arc;
use std::time::Duration;

use b2b_adapters::pg::PgAdapter;
use b2b_modules::{IdentityFacade, InventoryFacade, PlatformFacade, TradeFacade};
use b2b_workflows::SubmitOrderWorkflow;

/// 全局共享状态。
#[derive(Clone)]
pub struct AppState {
    /// 数据库适配器；`None` 表示未配置数据库，readiness 会如实报 down。
    pub pg: Option<Arc<PgAdapter>>,
    pub db_health_timeout: Duration,
    pub identity: Arc<IdentityFacade>,
    pub platform: Arc<PlatformFacade>,
    pub inventory: Arc<InventoryFacade>,
    pub trade: Arc<TradeFacade>,
}

impl AppState {
    #[must_use]
    pub fn new(pg: Option<Arc<PgAdapter>>, db_health_timeout: Duration) -> Self {
        Self {
            pg,
            db_health_timeout,
            identity: Arc::new(IdentityFacade::new()),
            platform: Arc::new(PlatformFacade::new()),
            inventory: Arc::new(InventoryFacade::new()),
            trade: Arc::new(TradeFacade::new()),
        }
    }

    /// 无数据库形态，用于本地起壳与单元测试。
    #[must_use]
    pub fn without_database() -> Self {
        Self::new(None, Duration::from_millis(500))
    }

    /// 组装「提交订单」用例：workflow 只持有门面，不持有连接池。
    #[must_use]
    pub fn submit_order_workflow(&self) -> SubmitOrderWorkflow {
        SubmitOrderWorkflow::new(
            Arc::clone(&self.platform),
            Arc::clone(&self.inventory),
            Arc::clone(&self.trade),
        )
    }
}
