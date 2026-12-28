//! 工作台用例（M5-05，D-M5-16 / U209）：只读聚合，按会话四维范围与模块权限裁剪。
//!
//! - 仅登录员工可访问（客户 403）；卡片按模块权限裁剪（无权限模块不返回卡片）；
//! - `metrics` 需要 `order.view`，无权限为 `null`；
//! - 成本/毛利字段按 `cost.view` + `can_view_cost` 双条件返回，缺一为 `null`；
//! - 四维范围：仓库集合（空集合 fail-closed 全 0）、客户归属（`customer_scope=own` 收敛本人）、
//!   近 N 月（`months_limit`）；只读、不写业务表、不返回业务明细。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, ShopTimeZone, TransactionHandle};
use b2b_modules::dashboard::{DashboardFacade, DashboardFilter};
use b2b_modules::{IdentityKind, SessionView};
use chrono::{Duration as ChronoDuration, Months};
use serde_json::{Value, json};

/// 工作台用例。
#[derive(Clone)]
pub struct DashboardWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    dashboard: Arc<DashboardFacade>,
}

impl DashboardWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        dashboard: Arc<DashboardFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            dashboard,
        }
    }

    /// 工作台摘要（只读）。
    pub async fn summary(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if session.session.identity_kind == IdentityKind::Customer
            || session.group.group_id.is_none()
        {
            return Err(AppError::Forbidden);
        }
        let now = self.clock.now();
        let data = &session.group.data;
        let warehouse_ids = data.visible_warehouses().map(|ids| ids.to_vec());
        let owner_salesperson = data
            .customer_owner_filter(session.session.identity_id)
            .map(|identity| identity.get());
        let months_after = data.months_limit.and_then(|months| {
            now.checked_sub_months(Months::new(u32::try_from(months).unwrap_or(u32::MAX)))
        });
        let today = self.shop_tz.business_date(now);
        let today_start = self
            .shop_tz
            .business_day_start_utc(today)
            .ok_or_else(|| AppError::Internal("无法计算今日起点".to_owned()))?;
        let today_before = self
            .shop_tz
            .business_day_start_utc(today + ChronoDuration::days(1))
            .ok_or_else(|| AppError::Internal("无法计算今日终点".to_owned()))?;
        let filter = DashboardFilter {
            warehouse_ids: warehouse_ids.clone(),
            owner_salesperson,
            months_after,
            today_start,
            today_before,
        };
        let mut tx = self.uow.begin().await?;
        let result = self.dashboard.summary(&mut *tx, &filter).await;
        finish(tx, Ok(())).await?;
        let summary = result?;
        let cost_visible = session.group.cost_visible();

        let mut cards = Vec::new();
        if session.group.has_permission("order.view") {
            cards.push(json!({"key": "pending_print", "label": "待打印订单", "count": summary.pending_print}));
            cards.push(json!({"key": "pending_outbound", "label": "待出库订单", "count": summary.pending_outbound}));
        }
        if session.group.has_permission("delivery.manage") {
            cards.push(json!({"key": "pending_delivery", "label": "待配送订单", "count": summary.pending_delivery}));
        }
        if session.group.has_permission("after_sale.view")
            || session.group.has_permission("after_sale.manage")
        {
            cards.push(json!({
                "key": "after_sale_pending_review",
                "label": "待审核售后",
                "count": summary.after_sale_pending_review,
            }));
        }
        if session.group.has_permission("refund.execute") {
            cards.push(json!({"key": "refund_pending", "label": "待处理退款", "count": summary.refund_pending}));
        }
        let metrics = if session.group.has_permission("order.view") {
            json!({
                "today_order_count": summary.today_order_count,
                "today_net_received_cent": summary.today_net_received_cent,
                "today_sale_cost": if cost_visible { Some(summary.today_sale_cost.to_string()) } else { None },
                "today_gross_profit": if cost_visible { Some(summary.today_gross_profit.to_string()) } else { None },
            })
        } else {
            Value::Null
        };
        Ok(json!({
            "as_of": today.to_string(),
            "scope": {
                "warehouse_ids": warehouse_ids,
                "owner_salesperson": owner_salesperson,
                "months_limit": data.months_limit,
            },
            "cost_visible": cost_visible,
            "cards": cards,
            "metrics": metrics,
        }))
    }
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}
