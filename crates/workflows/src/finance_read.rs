//! 财务三个只读列表用例（B2/S11/S12）：差异核对登记、销售收款、回收记录。
//!
//! 全部只读、无 POST/PUT；授权项复用 `finance.reconcile`，数据范围沿用财务四维
//! （仓库 / 客户归属 / 近 N 月；空仓库集合 fail-closed 返回空页）。
//! 差异登记响应固定带 `read_only: true` 与「差异线下处理，本页不产生凭证」说明；
//! 差异金额按 `cost_visible()` 双条件输出，缺一为 null。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::{
    FinanceReadFacade, RecoveryRecordFilter, SalesReceiptFilter, SessionView,
    VarianceRegisterFilter,
};
use chrono::NaiveDate;
use serde_json::{Value, json};

use crate::collection::{ensure_finance_permission, finance_scope_of, normalize_page, parse_date};

/// 业务日期间换算出的 UTC 半开区间。
type PeriodRange = (
    Option<chrono::DateTime<chrono::Utc>>,
    Option<chrono::DateTime<chrono::Utc>>,
);

/// 差异核对登记请求（`GET /admin/finance/variance-register`）。
#[derive(Debug, Clone, Default)]
pub struct VarianceRegisterRequest {
    pub from: Option<String>,
    pub to: Option<String>,
    pub warehouse_id: Option<i64>,
    pub kind: Option<String>,
    pub transfer_no: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 销售收款请求（`GET /admin/finance/sales-receipts`）。
#[derive(Debug, Clone, Default)]
pub struct SalesReceiptRequest {
    pub from: Option<String>,
    pub to: Option<String>,
    pub customer_id: Option<i64>,
    pub order_id: Option<i64>,
    pub method: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 回收记录请求（`GET /admin/finance/recovery-records`）。
#[derive(Debug, Clone, Default)]
pub struct RecoveryRecordRequest {
    pub from: Option<String>,
    pub to: Option<String>,
    pub customer_id: Option<i64>,
    pub order_id: Option<i64>,
    pub recovery_product_id: Option<i64>,
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 财务只读列表用例。
#[derive(Clone)]
pub struct FinanceReadWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    finance_read: Arc<FinanceReadFacade>,
}

impl FinanceReadWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        finance_read: Arc<FinanceReadFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            finance_read,
        }
    }

    /// 差异核对登记（只读）。
    pub async fn variance_register(
        &self,
        session: Option<&SessionView>,
        request: &VarianceRegisterRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "finance.reconcile")?;
        if let Some(kind) = request.kind.as_deref() {
            if !matches!(kind, "loss" | "return") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "kind",
                    "差异类型只能是 loss / return",
                )]));
            }
        }
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (from, to) = self.period_range(
            parse_date(request.from.as_deref(), "from")?,
            parse_date(request.to.as_deref(), "to")?,
        )?;
        let scope = finance_scope_of(session, self.clock.now())?;
        let meta = json!({ "page": page, "page_size": page_size, "total": 0 });
        if scope.empty_warehouses {
            return Ok(json!({
                "read_only": true,
                "note": "差异线下处理，本页不产生凭证",
                "items": [],
                "meta": meta,
            }));
        }
        let filter = VarianceRegisterFilter {
            warehouse_id: request.warehouse_id,
            kind: request.kind.clone(),
            transfer_no: request
                .transfer_no
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            from,
            to,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_after: scope.months_after,
            page,
            page_size,
        };
        let cost_visible = session.group.cost_visible();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .finance_read
                .list_variance_register(&mut *tx, &filter)
                .await?;
            Ok(json!({
                "read_only": true,
                "note": "差异线下处理，本页不产生凭证",
                "items": items.iter().map(|row| json!({
                    "variance_id": row.variance_id,
                    "transfer_id": row.transfer_id,
                    "transfer_no": row.transfer_no,
                    "transfer_item_id": row.transfer_item_id,
                    "kind": row.kind,
                    "qty": row.qty,
                    "amount": if cost_visible { Some(row.amount.to_string()) } else { None },
                    "reason": row.reason,
                    "reverse_transfer_id": row.reverse_transfer_id,
                    "reverse_transfer_no": row.reverse_transfer_no,
                    "outbound_id": row.outbound_id,
                    "outbound_no": row.outbound_no,
                    "from_warehouse_id": row.from_warehouse_id,
                    "to_warehouse_id": row.to_warehouse_id,
                    "sku_id": row.sku_id,
                    "sku_code": row.sku_code,
                    "product_name": row.product_name,
                    "created_by": row.created_by,
                    "created_at": row.created_at,
                })).collect::<Vec<_>>(),
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 销售收款（逐笔收款流水，只读；与客户对账同源）。
    pub async fn sales_receipts(
        &self,
        session: Option<&SessionView>,
        request: &SalesReceiptRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "finance.reconcile")?;
        if let Some(method) = request.method.as_deref() {
            if !matches!(method, "online" | "cod" | "refund") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "method",
                    "收款方式只能是 online / cod / refund",
                )]));
            }
        }
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (from, to) = self.period_range(
            parse_date(request.from.as_deref(), "from")?,
            parse_date(request.to.as_deref(), "to")?,
        )?;
        let scope = finance_scope_of(session, self.clock.now())?;
        if scope.empty_warehouses {
            return Ok(json!({
                "items": [],
                "summary": {
                    "receipt_total_cent": 0,
                    "refund_total_cent": 0,
                    "net_total_cent": 0,
                },
                "meta": { "page": page, "page_size": page_size, "total": 0 },
            }));
        }
        let filter = SalesReceiptFilter {
            customer_id: request.customer_id,
            order_id: request.order_id,
            method: request.method.clone(),
            from,
            to,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_after: scope.months_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total, summary) = self
                .finance_read
                .list_sales_receipts(&mut *tx, &filter)
                .await?;
            Ok(json!({
                "items": items.iter().map(|row| json!({
                    "entry_id": row.entry_id,
                    "kind": row.kind,
                    "method": row.method,
                    "direction": row.direction,
                    "amount_cent": row.amount_cent,
                    "occurred_at": row.occurred_at,
                    "order_id": row.order_id,
                    "order_no": row.order_no,
                    "customer_id": row.customer_id,
                    "customer_name": row.customer_name,
                    "task_no": row.task_no,
                    "source_type": row.source_type,
                    "source_no": row.source_no,
                    "note": row.note,
                })).collect::<Vec<_>>(),
                "summary": {
                    "receipt_total_cent": summary.receipt_total_cent,
                    "refund_total_cent": summary.refund_total_cent,
                    "net_total_cent": summary.net_total_cent,
                },
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 回收记录（逐笔回收抵扣，只读）。
    pub async fn recovery_records(
        &self,
        session: Option<&SessionView>,
        request: &RecoveryRecordRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "finance.reconcile")?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (from, to) = self.period_range(
            parse_date(request.from.as_deref(), "from")?,
            parse_date(request.to.as_deref(), "to")?,
        )?;
        let scope = finance_scope_of(session, self.clock.now())?;
        if scope.empty_warehouses {
            return Ok(json!({
                "items": [],
                "meta": { "page": page, "page_size": page_size, "total": 0 },
            }));
        }
        let filter = RecoveryRecordFilter {
            customer_id: request.customer_id,
            order_id: request.order_id,
            recovery_product_id: request.recovery_product_id,
            status: request
                .status
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            from,
            to,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_after: scope.months_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .finance_read
                .list_recovery_records(&mut *tx, &filter)
                .await?;
            Ok(json!({
                "items": items.iter().map(|row| json!({
                    "recovery_item_id": row.recovery_item_id,
                    "sign_id": row.sign_id,
                    "order_id": row.order_id,
                    "order_no": row.order_no,
                    "order_status": row.order_status,
                    "task_no": row.task_no,
                    "customer_id": row.customer_id,
                    "customer_name": row.customer_name,
                    "recovery_product_id": row.recovery_product_id,
                    "product_name": row.product_name,
                    "unit_name": row.unit_name,
                    "unit_price_cent": row.unit_price_cent,
                    "qty": row.qty,
                    "amount_cent": row.amount_cent,
                    "signed_at": row.signed_at,
                    "warehouse_id": row.warehouse_id,
                })).collect::<Vec<_>>(),
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    fn period_range(
        &self,
        start: Option<NaiveDate>,
        end: Option<NaiveDate>,
    ) -> Result<PeriodRange, AppError> {
        if let (Some(start), Some(end)) = (start, end) {
            if start > end {
                return Err(AppError::Validation(vec![FieldError::new(
                    "to",
                    "结束日期不能早于开始日期",
                )]));
            }
        }
        let from = match start {
            Some(date) => Some(self.shop_tz.business_day_start_utc(date).ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("from", "日期无法换算为业务日")])
            })?),
            None => None,
        };
        let to = match end {
            Some(date) => {
                let next = date
                    .succ_opt()
                    .ok_or_else(|| AppError::Validation(vec![FieldError::new("to", "日期非法")]))?;
                Some(self.shop_tz.business_day_start_utc(next).ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("to", "日期无法换算为业务日")])
                })?)
            }
            None => None,
        };
        Ok((from, to))
    }
}

async fn finish<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "财务只读用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
