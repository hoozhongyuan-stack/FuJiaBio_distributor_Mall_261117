//! 业务员本人提成查询（小程序「我的提成」）。
//!
//! 只读：按当前会话业务员身份过滤，禁止查他人；员工/管理员查他人仍走既有
//! `/admin/commission/*` 权限与数据范围，本用例不扩权。
//! 口径：已签收订单（`delivery_tasks.status='completed'`）按签收时间归入店铺时区自然月，
//! 计提 `order_items.commission_cent` 扣除生效售后冲减 `after_sale_items.commission_reversal_cent`；
//! 空数据返回空数组与合计 0。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, FieldError, ShopTimeZone};
use b2b_modules::{IdentityKind, SessionView, SettlementFacade};
use chrono::NaiveDate;
use serde_json::{Value, json};

/// 业务员本人提成用例。
#[derive(Clone)]
pub struct SalesmanCommissionWorkflow {
    uow: Arc<dyn UnitOfWork>,
    shop_tz: ShopTimeZone,
    settlements: Arc<SettlementFacade>,
}

impl SalesmanCommissionWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        shop_tz: ShopTimeZone,
        settlements: Arc<SettlementFacade>,
    ) -> Self {
        Self {
            uow,
            shop_tz,
            settlements,
        }
    }

    pub async fn execute(
        &self,
        session: Option<&SessionView>,
        month: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if session.session.identity_kind != IdentityKind::Salesperson {
            return Err(AppError::Forbidden);
        }
        let (start_date, end_date) = parse_month_range(month)?;
        let from = self
            .shop_tz
            .business_day_start_utc(start_date)
            .ok_or_else(|| AppError::Internal("月份起始日非法".to_owned()))?;
        let to = self
            .shop_tz
            .business_day_start_utc(end_date)
            .ok_or_else(|| AppError::Internal("月份结束日非法".to_owned()))?;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let items = self
                .settlements
                .list_salesperson_commission_items(
                    &mut *tx,
                    session.session.identity_id.get(),
                    from,
                    to,
                )
                .await?;
            let accrual_cent: i64 = items.iter().map(|item| item.commission_cent).sum();
            let reversal_cent: i64 = items.iter().map(|item| item.reversal_cent).sum();
            let total_cent: i64 = items.iter().map(|item| item.net_cent).sum();
            Ok(json!({
                "month": month,
                "total_cent": total_cent,
                "accrual_cent": accrual_cent,
                "reversal_cent": reversal_cent,
                "items": items
                    .iter()
                    .map(|item| json!({
                        "order_item_id": item.order_item_id,
                        "order_no": item.order_no,
                        "product_name": item.product_name,
                        "spec_text": item.spec_text,
                        "unit_name": item.unit_name,
                        "qty": item.qty,
                        "commission_kind": item.commission_kind,
                        "signed_at": item.signed_at,
                        "commission_cent": item.commission_cent,
                        "reversal_cent": item.reversal_cent,
                        "net_cent": item.net_cent,
                        "settled": item.settled,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        .await;

        match result {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(err) => {
                tx.rollback().await.ok();
                Err(err)
            }
        }
    }
}

/// 解析 `YYYY-MM` 为店铺时区自然月的 `[start, next_start)` 日期区间。
fn parse_month_range(month: &str) -> Result<(NaiveDate, NaiveDate), AppError> {
    let invalid =
        || AppError::Validation(vec![FieldError::new("month", "month 必须是 YYYY-MM 格式")]);
    let mut parts = month.split('-');
    let year = parts.next().ok_or_else(invalid)?;
    let mon = parts.next().ok_or_else(invalid)?;
    if parts.next().is_some() || year.len() != 4 || mon.len() != 2 {
        return Err(invalid());
    }
    let year: i32 = year.parse().map_err(|_| invalid())?;
    let mon: u32 = mon.parse().map_err(|_| invalid())?;
    if !(1..=12).contains(&mon) {
        return Err(invalid());
    }
    let start = NaiveDate::from_ymd_opt(year, mon, 1).ok_or_else(invalid)?;
    let (end_year, end_mon) = if mon == 12 {
        (year + 1, 1)
    } else {
        (year, mon + 1)
    };
    let end = NaiveDate::from_ymd_opt(end_year, end_mon, 1).ok_or_else(invalid)?;
    Ok((start, end))
}
