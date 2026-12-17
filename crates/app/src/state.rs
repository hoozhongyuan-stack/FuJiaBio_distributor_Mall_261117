//! 应用状态：适配器、工作单元与模块门面的装配结果，由 axum `State` 注入处理函数。
//!
//! 装配顺序：连接池 → 工作单元 + 各模块 repository（适配器实现）→ 模块门面 → workflow。
//! HTTP 层只拿到门面，拿不到连接池与 SQL（见 `AGENTS.md` R1/R2）。

use std::sync::Arc;
use std::time::Duration;

use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::{
    PgAudit, PgDocumentSequence, PgIdempotency, PgOrders, PgOutbox, PgReservations, PgSessions,
};
use b2b_adapters::stub::{NoopUnitOfWork, StubRepositories};
use b2b_core::ports::UnitOfWork;
use b2b_core::{Clock, ShopTimeZone, SystemClock};
use b2b_modules::{IdentityFacade, InventoryFacade, PlatformFacade, TradeFacade};
use b2b_workflows::{
    DisableIdentityWorkflow, IssueDocumentNoWorkflow, LoginWorkflow, LogoutWorkflow,
    OutboxDispatcher, OutboxWorker, SessionAuthenticator, SubmitOrderWorkflow,
    UpdatePermissionsWorkflow,
};

use crate::config::Environment;

/// 全局共享状态。
///
/// 连接池与事务入口都不对外暴露：处理函数只能经门面（`platform` / `inventory` / `trade` /
/// `identity`）访问数据，改库存只能走 `InventoryFacade`（AGENTS.md R1）。
#[derive(Clone)]
pub struct AppState {
    /// 数据库适配器；`None` 表示未配置数据库，readiness 会如实报 down。
    /// 私有字段：只允许本 crate 的健康检查读取，不对外提供连接池。
    pg: Option<Arc<PgAdapter>>,
    /// readiness 探针超时。
    pub db_health_timeout: Duration,
    /// 运行环境：决定探针是否回显细节、是否强制必需配置。
    pub environment: Environment,
    /// 事务入口：只由用例层使用，处理函数不得自行开启事务。
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    pub identity: Arc<IdentityFacade>,
    pub platform: Arc<PlatformFacade>,
    pub inventory: Arc<InventoryFacade>,
    pub trade: Arc<TradeFacade>,
}

impl AppState {
    #[must_use]
    pub fn new(
        pg: Option<Arc<PgAdapter>>,
        db_health_timeout: Duration,
        shop_tz: ShopTimeZone,
        environment: Environment,
    ) -> Self {
        let (uow, identity, platform, inventory, trade) = match pg.as_deref() {
            Some(adapter) => (
                Arc::new(adapter.unit_of_work()) as Arc<dyn UnitOfWork>,
                Arc::new(IdentityFacade::new(Arc::new(PgSessions))),
                Arc::new(PlatformFacade::new(
                    Arc::new(PgDocumentSequence),
                    Arc::new(PgAudit),
                    Arc::new(PgIdempotency),
                    Arc::new(PgOutbox),
                    Arc::new(adapter.rate_limits()),
                )),
                Arc::new(InventoryFacade::new(Arc::new(PgReservations))),
                Arc::new(TradeFacade::new(Arc::new(PgOrders))),
            ),
            None => {
                let stub = StubRepositories::shared();
                (
                    Arc::new(NoopUnitOfWork) as Arc<dyn UnitOfWork>,
                    Arc::new(IdentityFacade::new(stub.clone())),
                    Arc::new(PlatformFacade::new(
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                    )),
                    Arc::new(InventoryFacade::new(stub.clone())),
                    Arc::new(TradeFacade::new(stub)),
                )
            }
        };

        Self {
            pg,
            db_health_timeout,
            environment,
            uow,
            clock: Arc::new(SystemClock),
            shop_tz,
            identity,
            platform,
            inventory,
            trade,
        }
    }

    /// 无数据库形态，用于本地起壳与单元测试。
    #[must_use]
    pub fn without_database() -> Self {
        Self::new(
            None,
            Duration::from_millis(500),
            ShopTimeZone::default_cn(),
            Environment::Development,
        )
    }

    /// 是否装配了数据库（决定是否启动 outbox 消费循环）。
    #[must_use]
    pub fn has_database(&self) -> bool {
        self.pg.is_some()
    }

    /// 仅限本 crate 的健康检查读取数据库适配器（不提供连接池本身）。
    pub(crate) fn database(&self) -> Option<&Arc<PgAdapter>> {
        self.pg.as_ref()
    }

    /// 组装「提交订单」用例：workflow 只持有工作单元与门面，不持有连接池。
    #[must_use]
    pub fn submit_order_workflow(&self) -> SubmitOrderWorkflow {
        SubmitOrderWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.inventory),
            Arc::clone(&self.trade),
        )
    }

    /// 组装「登录」用例。
    #[must_use]
    pub fn login_workflow(&self) -> LoginWorkflow {
        LoginWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
            Arc::clone(&self.clock),
        )
    }

    /// 组装每请求会话校验器。
    #[must_use]
    pub fn session_authenticator(&self) -> SessionAuthenticator {
        SessionAuthenticator::new(Arc::clone(&self.uow), Arc::clone(&self.identity))
    }

    /// 组装退出登录用例。
    #[must_use]
    pub fn logout_workflow(&self) -> LogoutWorkflow {
        LogoutWorkflow::new(Arc::clone(&self.uow), Arc::clone(&self.identity))
    }

    /// 组装停用身份用例。
    #[must_use]
    pub fn disable_identity_workflow(&self) -> DisableIdentityWorkflow {
        DisableIdentityWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
        )
    }

    /// 组装授权变更用例。
    #[must_use]
    pub fn update_permissions_workflow(&self) -> UpdatePermissionsWorkflow {
        UpdatePermissionsWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
        )
    }

    /// 组装取号用例（④ 编号接线 + ⑤ 幂等）。
    #[must_use]
    pub fn issue_document_no_workflow(&self) -> IssueDocumentNoWorkflow {
        IssueDocumentNoWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            Arc::clone(&self.clock),
            self.shop_tz,
        )
    }

    /// 组装 outbox 消费者。
    #[must_use]
    pub fn outbox_worker(&self, dispatcher: Arc<OutboxDispatcher>) -> OutboxWorker {
        OutboxWorker::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            dispatcher,
            format!("b2b-app:{}", std::process::id()),
        )
    }
}
