//! 工作台（M5-05，D-M5-16）：只读聚合，按会话四维范围过滤、按订单去重、成本双条件。
//!
//! - 卡片数字 = 去重后的订单数（`COUNT(DISTINCT order_id)`），与源表同范围/同时间口径一致；
//! - 仅返回待办计数与今日聚合指标，不返回业务明细；无模块权限的卡片不返回、`metrics` 为 `null`；
//! - 成本/毛利字段按 `cost.view` + `can_view_cost` 双条件返回，缺一为 `null`。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

/// 工作台聚合过滤（四维范围 + 店铺时区今日半开区间）。
#[derive(Debug, Clone)]
pub struct DashboardFilter {
    /// `None` = 全仓；`Some(ids)` = 受限仓库集合（空集合 fail-closed 全部为 0）。
    pub warehouse_ids: Option<Vec<i64>>,
    /// 客户归属收敛（`customer_scope=own` 时为客户归属业务员 identity id）。
    pub owner_salesperson: Option<i64>,
    /// 近 N 月下限（`None` = 不限）。
    pub months_after: Option<DateTime<Utc>>,
    /// 店铺时区「今日」起止（UTC 半开区间 `[today_start, today_before)`）。
    pub today_start: DateTime<Utc>,
    pub today_before: DateTime<Utc>,
}

/// 工作台聚合结果（原始计数与金额成本；权限裁剪在用例层完成）。
#[derive(Debug, Clone, Default)]
pub struct DashboardSummary {
    pub pending_print: i64,
    pub pending_outbound: i64,
    pub pending_delivery: i64,
    pub after_sale_pending_review: i64,
    pub refund_pending: i64,
    pub today_order_count: i64,
    pub today_net_received_cent: i64,
    pub today_sale_cost: Decimal,
    pub today_gross_profit: Decimal,
}

/// 工作台仓库端口（只读）。
pub trait DashboardRepository: Send + Sync + std::fmt::Debug {
    fn dashboard_summary<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a DashboardFilter,
    ) -> BoxFuture<'a, Result<DashboardSummary, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("dashboard::summary")) })
    }
}

/// 工作台门面。
#[derive(Debug, Clone)]
pub struct DashboardFacade {
    repo: Arc<dyn DashboardRepository>,
}

impl DashboardFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn DashboardRepository>) -> Self {
        Self { repo }
    }

    pub async fn summary(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &DashboardFilter,
    ) -> Result<DashboardSummary, AppError> {
        self.repo.dashboard_summary(tx, filter).await
    }
}
