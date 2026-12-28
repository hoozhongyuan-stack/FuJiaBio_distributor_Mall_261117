//! 业务员本人提成查询（小程序「我的提成」）。
//!
//! 只读：按当前会话业务员身份过滤，禁止查他人；员工/管理员查他人仍走既有
//! `/admin/commission/*` 权限与数据范围，本用例不扩权。
//! 口径：计提按已签收订单（`delivery_tasks.status='completed'`）的签收时间归入店铺时区自然月；
//! 退货冲减按售后生效时间归入其生效月（与结算单「冲减计入后续结算期」一致，历史签收月不因
//! 后续退货变化）；归属人取订单快照 `orders.salesperson_id`；空数据返回空数组与合计 0。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::{IdentityKind, SessionView, SettlementFacade, TradeFacade};
use chrono::{Datelike, Days, Months, NaiveDate};
use serde_json::{Value, json};

/// 业务员本人提成与业绩用例。
#[derive(Clone)]
pub struct SalesmanCommissionWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    settlements: Arc<SettlementFacade>,
    trade: Arc<TradeFacade>,
}

impl SalesmanCommissionWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        settlements: Arc<SettlementFacade>,
        trade: Arc<TradeFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            settlements,
            trade,
        }
    }

    /// 业务员本人业绩汇总（工作台头部 + 销售业绩页）。
    ///
    /// 口径：归属人取订单快照 `orders.salesperson_id`；排除已取消/已关闭订单；
    /// 销售额 = Σ `orders.payable_cent`；今日/本月按店铺时区自然日/自然月（`SHOP_TZ_OFFSET_MINUTES`）；
    /// 新增客户 = 归属该业务员且 `customers.created_at` 落在区间的客户数。
    pub async fn performance(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if session.session.identity_kind != IdentityKind::Salesperson {
            return Err(AppError::Forbidden);
        }
        let now = self.clock.now();
        // B4（LEO 已定）：本人业绩按权限组仓库范围与月份上限裁剪；空仓库范围 fail-closed 403。
        let warehouse_ids = salesman_warehouse_scope(session)?;
        let months_after = salesman_months_after(session, now);
        let today = self.shop_tz.business_date(now);
        let today_from_date = today;
        let today_to_date = today
            .checked_add_days(Days::new(1))
            .ok_or_else(|| AppError::Internal("业务日上溢".to_owned()))?;
        let month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)
            .ok_or_else(|| AppError::Internal("月份起始日非法".to_owned()))?;
        let (next_year, next_month) = if today.month() == 12 {
            (today.year() + 1, 1)
        } else {
            (today.year(), today.month() + 1)
        };
        let next_month_start = NaiveDate::from_ymd_opt(next_year, next_month, 1)
            .ok_or_else(|| AppError::Internal("月份结束日非法".to_owned()))?;
        let to_utc = |date| {
            self.shop_tz
                .business_day_start_utc(date)
                .ok_or_else(|| AppError::Internal("业务日无法换算为 UTC".to_owned()))
        };
        let today_from = clamp_from(to_utc(today_from_date)?, months_after);
        let today_to = to_utc(today_to_date)?;
        let month_from = clamp_from(to_utc(month_start)?, months_after);
        let month_to = to_utc(next_month_start)?;

        let mut tx = self.uow.begin().await?;
        let result = self
            .trade
            .salesperson_performance(
                &mut *tx,
                session.session.identity_id,
                today_from,
                today_to,
                month_from,
                month_to,
                warehouse_ids.as_deref(),
            )
            .await;
        match result {
            Ok(view) => {
                tx.commit().await?;
                Ok(json!({
                    "as_of": now,
                    "month": format!("{:04}-{:02}", today.year(), today.month()),
                    "today_sales_cent": view.today_sales_cent,
                    "today_order_count": view.today_order_count,
                    "today_new_customer_count": view.today_new_customer_count,
                    "month_sales_cent": view.month_sales_cent,
                    "month_order_count": view.month_order_count,
                    "month_new_customer_count": view.month_new_customer_count,
                }))
            }
            Err(err) => {
                tx.rollback().await.ok();
                Err(err)
            }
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
        // B4（LEO 已定）：本人提成按权限组仓库范围与月份上限裁剪；空仓库范围 fail-closed 403。
        let warehouse_ids = salesman_warehouse_scope(session)?;
        let now = self.clock.now();
        let months_after = salesman_months_after(session, now);
        let (start_date, end_date) = parse_month_range(month)?;
        let from = clamp_from(
            self.shop_tz
                .business_day_start_utc(start_date)
                .ok_or_else(|| AppError::Internal("月份起始日非法".to_owned()))?,
            months_after,
        );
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
                    warehouse_ids.as_deref(),
                )
                .await?;
            let reversals = self
                .settlements
                .list_salesperson_commission_reversals(
                    &mut *tx,
                    session.session.identity_id.get(),
                    from,
                    to,
                    warehouse_ids.as_deref(),
                )
                .await?;
            let accrual_cent: i64 = items.iter().map(|item| item.commission_cent).sum();
            let reversal_cent: i64 = reversals.iter().map(|item| item.reversal_cent).sum();
            let total_cent = accrual_cent - reversal_cent;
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
                        "settled": item.settled,
                    }))
                    .collect::<Vec<_>>(),
                "reversals": reversals
                    .iter()
                    .map(|item| json!({
                        "after_sale_item_id": item.after_sale_item_id,
                        "after_sale_no": item.after_sale_no,
                        "order_item_id": item.order_item_id,
                        "order_no": item.order_no,
                        "product_name": item.product_name,
                        "spec_text": item.spec_text,
                        "unit_name": item.unit_name,
                        "qty": item.qty,
                        "reversal_at": item.reversal_at,
                        "reversal_cent": item.reversal_cent,
                        "accrual_settled": item.accrual_settled,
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

/// 权限组仓库范围：`all_warehouses=true` 返回 `None`（不限）；受限但仓库集合为空 fail-closed 403。
fn salesman_warehouse_scope(session: &SessionView) -> Result<Option<Vec<i64>>, AppError> {
    match session.group.data.visible_warehouses() {
        Some([]) => Err(AppError::Forbidden),
        Some(ids) => Ok(Some(ids.to_vec())),
        None => Ok(None),
    }
}

/// 权限组 `months_limit` 换算出的时间下限（None = 不限）。
fn salesman_months_after(
    session: &SessionView,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let months = session.group.data.months_limit?;
    let limit = u32::try_from(months).unwrap_or(u32::MAX);
    now.checked_sub_months(Months::new(limit))
}

/// 将区间起点裁剪到月份下限（不早于 `months_after`）。
fn clamp_from(
    from: chrono::DateTime<chrono::Utc>,
    months_after: Option<chrono::DateTime<chrono::Utc>>,
) -> chrono::DateTime<chrono::Utc> {
    match months_after {
        Some(after) if after > from => after,
        _ => from,
    }
}

/// 解析 `YYYY-MM` 为店铺时区自然月的 `[start, next_start)` 日期区间。
///
/// 严格等价于 `^\d{4}-(0[1-9]|1[0-2])$`：拒绝 `-123-01`、`+2026-01`、`2026-1` 等写法。
fn parse_month_range(month: &str) -> Result<(NaiveDate, NaiveDate), AppError> {
    let invalid =
        || AppError::Validation(vec![FieldError::new("month", "month 必须是 YYYY-MM 格式")]);
    let bytes = month.as_bytes();
    if bytes.len() != 7
        || bytes[4] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..].iter().all(u8::is_ascii_digit)
    {
        return Err(invalid());
    }
    let year: i32 = month[..4].parse().map_err(|_| invalid())?;
    let mon: u32 = month[5..].parse().map_err(|_| invalid())?;
    if year < 1 || !(1..=12).contains(&mon) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_parser_is_strict_yyyy_mm() {
        for bad in [
            "",
            "-123-01",
            "+2026-01",
            "2026-1",
            "2026-00",
            "2026-13",
            "0000-01",
            "2026-01-01",
            "2026/01",
            "abcd-01",
        ] {
            assert!(parse_month_range(bad).is_err(), "非法月份必须拒绝：{bad}");
        }
        let (start, end) = parse_month_range("2026-12").expect("合法月份");
        assert_eq!(start, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(end, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        let (start, end) = parse_month_range("2026-01").expect("合法月份");
        assert_eq!(start, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert_eq!(end, NaiveDate::from_ymd_opt(2026, 2, 1).unwrap());
    }
}
