//! 财务只读视图仓库（S11/S12）：差异核对登记、销售收款流水、回收记录。
//!
//! 三个查询全部只读、不加行锁，不写任何表；金额口径与既有对账视图保持一致：
//! - 差异登记聚合 `transfer_variances` 与对应报损单；
//! - 销售收款按 `cash_ledger_entries` 的 `payment` / `remitted` / `refund_offset`
//!   逐笔列示，汇总口径与 `list_customer_reconciliation` 的 `paid_cent` /
//!   `refunded_cent` / `net_paid_cent` 同源；
//! - 回收记录按 `recovery_items` 签收快照逐笔列示。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use sqlx::Row;

use b2b_modules::{
    FinanceReadRepository, RecoveryRecordFilter, RecoveryRecordRow, SalesReceiptFilter,
    SalesReceiptList, SalesReceiptRow, SalesReceiptSummary, VarianceRegisterFilter,
    VarianceRegisterRow,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 财务只读视图仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgFinanceRead;

impl FinanceReadRepository for PgFinanceRead {
    fn list_variance_register<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a VarianceRegisterFilter,
    ) -> BoxFuture<'a, Result<(Vec<VarianceRegisterRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const FROM_CLAUSE: &str = r#"
                FROM transfer_variances v
                JOIN transfers t ON t.id = v.transfer_id
                JOIN transfer_items ti ON ti.id = v.transfer_item_id
                JOIN skus s ON s.id = ti.sku_id
                LEFT JOIN products p ON p.id = s.product_id
                LEFT JOIN outbounds o
                       ON o.source_type = 'transfer_variance' AND o.source_id = v.id
                LEFT JOIN transfers rt ON rt.id = v.reverse_transfer_id
            "#;
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::bigint IS NULL OR t.from_warehouse_id = $1 OR t.to_warehouse_id = $1)
                  AND ($2::text IS NULL OR v.kind = $2)
                  AND ($3::text IS NULL OR t.transfer_no = $3)
                  AND ($4::timestamptz IS NULL OR v.created_at >= $4)
                  AND ($5::timestamptz IS NULL OR v.created_at < $5)
                  AND ($6::bigint[] IS NULL
                       OR t.from_warehouse_id = ANY($6)
                       OR t.to_warehouse_id = ANY($6))
                  AND ($7::timestamptz IS NULL OR v.created_at >= $7)
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) {FROM_CLAUSE} {WHERE_CLAUSE}"))
                    .bind(filter.warehouse_id)
                    .bind(filter.kind.as_deref())
                    .bind(filter.transfer_no.as_deref())
                    .bind(filter.from)
                    .bind(filter.to)
                    .bind(filter.scope_warehouse_ids.clone())
                    .bind(filter.scope_after)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "SELECT v.id AS variance_id, t.id AS transfer_id, t.transfer_no,
                        v.transfer_item_id, v.kind, v.qty, v.amount, v.reason,
                        v.reverse_transfer_id, rt.transfer_no AS reverse_transfer_no,
                        o.id AS outbound_id, o.outbound_no,
                        t.from_warehouse_id, t.to_warehouse_id,
                        ti.sku_id, s.code AS sku_code,
                        COALESCE(p.name, '') AS product_name,
                        v.created_by, v.created_at
                 {FROM_CLAUSE} {WHERE_CLAUSE}
                 ORDER BY v.created_at DESC, v.id DESC
                 LIMIT $8 OFFSET $9"
            ))
            .bind(filter.warehouse_id)
            .bind(filter.kind.as_deref())
            .bind(filter.transfer_no.as_deref())
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_after)
            .bind(filter.page_size)
            .bind(b2b_core::pagination::page_offset(
                filter.page,
                filter.page_size,
            ))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    Ok(VarianceRegisterRow {
                        variance_id: row.try_get("variance_id").map_err(map_sqlx_error)?,
                        transfer_id: row.try_get("transfer_id").map_err(map_sqlx_error)?,
                        transfer_no: row.try_get("transfer_no").map_err(map_sqlx_error)?,
                        transfer_item_id: row
                            .try_get("transfer_item_id")
                            .map_err(map_sqlx_error)?,
                        kind: row.try_get("kind").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        amount: row.try_get("amount").map_err(map_sqlx_error)?,
                        reason: row.try_get("reason").map_err(map_sqlx_error)?,
                        reverse_transfer_id: row
                            .try_get("reverse_transfer_id")
                            .map_err(map_sqlx_error)?,
                        reverse_transfer_no: row
                            .try_get("reverse_transfer_no")
                            .map_err(map_sqlx_error)?,
                        outbound_id: row.try_get("outbound_id").map_err(map_sqlx_error)?,
                        outbound_no: row.try_get("outbound_no").map_err(map_sqlx_error)?,
                        from_warehouse_id: row
                            .try_get("from_warehouse_id")
                            .map_err(map_sqlx_error)?,
                        to_warehouse_id: row.try_get("to_warehouse_id").map_err(map_sqlx_error)?,
                        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                        sku_code: row.try_get("sku_code").map_err(map_sqlx_error)?,
                        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
                        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn list_sales_receipts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SalesReceiptFilter,
    ) -> BoxFuture<'a, Result<SalesReceiptList, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const FROM_CLAUSE: &str = r#"
                FROM cash_ledger_entries e
                LEFT JOIN orders o ON o.id = e.order_id
                LEFT JOIN customers cu ON cu.id = e.customer_id
                LEFT JOIN delivery_tasks dt ON dt.id = e.task_id
            "#;
            const WHERE_CLAUSE: &str = r#"
                WHERE e.kind IN ('payment','remitted','refund_offset')
                  AND ($1::bigint IS NULL OR e.customer_id = $1)
                  AND ($2::bigint IS NULL OR e.order_id = $2)
                  AND ($3::text IS NULL
                       OR ($3 = 'online' AND e.kind = 'payment')
                       OR ($3 = 'cod'    AND e.kind = 'remitted')
                       OR ($3 = 'refund' AND e.kind = 'refund_offset'))
                  AND ($4::timestamptz IS NULL OR e.occurred_at >= $4)
                  AND ($5::timestamptz IS NULL OR e.occurred_at < $5)
                  AND ($6::bigint[] IS NULL OR e.warehouse_id = ANY($6))
                  AND ($7::bigint IS NULL OR cu.salesperson_id = $7)
                  AND ($8::timestamptz IS NULL OR e.occurred_at >= $8)
            "#;
            let (total, receipt_total, refund_total): (i64, i64, i64) = sqlx::query_as(&format!(
                "SELECT count(*),
                        COALESCE(SUM(CASE
                          WHEN e.kind = 'payment' THEN e.amount_cent
                          WHEN e.kind = 'remitted' THEN -e.amount_cent
                          ELSE 0 END), 0)::bigint,
                        COALESCE(SUM(CASE
                          WHEN e.kind = 'refund_offset' THEN -e.amount_cent
                          ELSE 0 END), 0)::bigint
                 {FROM_CLAUSE} {WHERE_CLAUSE}"
            ))
            .bind(filter.customer_id)
            .bind(filter.order_id)
            .bind(filter.method.as_deref())
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_after)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "SELECT e.id AS entry_id, e.kind, e.direction, e.amount_cent,
                        e.occurred_at, o.id AS order_id, o.order_no,
                        e.customer_id, cu.company_name AS customer_name,
                        dt.task_no, e.source_type, e.source_no, e.note
                 {FROM_CLAUSE} {WHERE_CLAUSE}
                 ORDER BY e.occurred_at DESC, e.id DESC
                 LIMIT $9 OFFSET $10"
            ))
            .bind(filter.customer_id)
            .bind(filter.order_id)
            .bind(filter.method.as_deref())
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_after)
            .bind(filter.page_size)
            .bind(b2b_core::pagination::page_offset(
                filter.page,
                filter.page_size,
            ))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    let kind: String = row.try_get("kind").map_err(map_sqlx_error)?;
                    let method = match kind.as_str() {
                        "payment" => "online",
                        "remitted" => "cod",
                        "refund_offset" => "refund",
                        _ => "other",
                    };
                    Ok(SalesReceiptRow {
                        entry_id: row.try_get("entry_id").map_err(map_sqlx_error)?,
                        kind,
                        method: method.to_owned(),
                        direction: row.try_get("direction").map_err(map_sqlx_error)?,
                        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                        occurred_at: row.try_get("occurred_at").map_err(map_sqlx_error)?,
                        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        customer_id: row.try_get("customer_id").map_err(map_sqlx_error)?,
                        customer_name: row.try_get("customer_name").map_err(map_sqlx_error)?,
                        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
                        source_type: row.try_get("source_type").map_err(map_sqlx_error)?,
                        source_no: row.try_get("source_no").map_err(map_sqlx_error)?,
                        note: row.try_get("note").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((
                items,
                total,
                SalesReceiptSummary {
                    receipt_total_cent: receipt_total,
                    refund_total_cent: refund_total,
                    net_total_cent: receipt_total - refund_total,
                },
            ))
        })
    }

    fn list_recovery_records<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a RecoveryRecordFilter,
    ) -> BoxFuture<'a, Result<(Vec<RecoveryRecordRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const FROM_CLAUSE: &str = r#"
                FROM recovery_items ri
                JOIN sign_records sr ON sr.id = ri.sign_id
                JOIN delivery_tasks dt ON dt.id = sr.task_id
                JOIN orders o ON o.id = dt.order_id
                JOIN customers cu ON cu.id = o.customer_id
                JOIN recovery_products rp ON rp.id = ri.recovery_product_id
            "#;
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::bigint IS NULL OR o.customer_id = $1)
                  AND ($2::bigint IS NULL OR o.id = $2)
                  AND ($3::bigint IS NULL OR ri.recovery_product_id = $3)
                  AND ($4::text IS NULL OR o.status = $4)
                  AND ($5::timestamptz IS NULL OR sr.signed_at >= $5)
                  AND ($6::timestamptz IS NULL OR sr.signed_at < $6)
                  AND ($7::bigint[] IS NULL OR dt.warehouse_id = ANY($7))
                  AND ($8::bigint IS NULL OR cu.salesperson_id = $8)
                  AND ($9::timestamptz IS NULL OR sr.signed_at >= $9)
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) {FROM_CLAUSE} {WHERE_CLAUSE}"))
                    .bind(filter.customer_id)
                    .bind(filter.order_id)
                    .bind(filter.recovery_product_id)
                    .bind(filter.status.as_deref())
                    .bind(filter.from)
                    .bind(filter.to)
                    .bind(filter.scope_warehouse_ids.clone())
                    .bind(filter.scope_owner_salesperson)
                    .bind(filter.scope_after)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "SELECT ri.id AS recovery_item_id, ri.sign_id, o.id AS order_id, o.order_no,
                        o.status AS order_status, dt.task_no, o.customer_id,
                        cu.company_name AS customer_name,
                        ri.recovery_product_id, ri.product_name, rp.unit_name,
                        ri.unit_price_cent, ri.qty, ri.amount_cent, sr.signed_at,
                        dt.warehouse_id
                 {FROM_CLAUSE} {WHERE_CLAUSE}
                 ORDER BY sr.signed_at DESC NULLS LAST, ri.id DESC
                 LIMIT $10 OFFSET $11"
            ))
            .bind(filter.customer_id)
            .bind(filter.order_id)
            .bind(filter.recovery_product_id)
            .bind(filter.status.as_deref())
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_after)
            .bind(filter.page_size)
            .bind(b2b_core::pagination::page_offset(
                filter.page,
                filter.page_size,
            ))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    Ok(RecoveryRecordRow {
                        recovery_item_id: row
                            .try_get("recovery_item_id")
                            .map_err(map_sqlx_error)?,
                        sign_id: row.try_get("sign_id").map_err(map_sqlx_error)?,
                        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        order_status: row.try_get("order_status").map_err(map_sqlx_error)?,
                        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
                        customer_id: row.try_get("customer_id").map_err(map_sqlx_error)?,
                        customer_name: row.try_get("customer_name").map_err(map_sqlx_error)?,
                        recovery_product_id: row
                            .try_get("recovery_product_id")
                            .map_err(map_sqlx_error)?,
                        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                        unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
                        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }
}
