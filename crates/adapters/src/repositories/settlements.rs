//! 结算仓库（PostgreSQL）：提成结算（JS）、配送费结算（JZ）与对账口径。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FundsTx, IdentityId, TransactionHandle};
use b2b_modules::{
    CommissionItemView, CommissionSettlementRecord, CourierReconciliationRow,
    CustomerReconciliationRow, DeliveryFeeItemView, DeliveryFeeSettlementRecord, NewSettlement,
    NewSettlementItem, NewSettlementPayment, PendingAmountTriple, PendingCommissionAccrual,
    PendingCommissionReversal, ReconciliationFilter, SalespersonCommissionItemView,
    SalespersonCommissionReversalView, SettlementItemFilter, SettlementItemRecord,
    SettlementListFilter, SettlementPaymentRecord, SettlementRepository,
};
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::Row;

use crate::pg::{downcast_tx, map_sqlx_error};

/// 结算仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSettlements;

const COMMISSION_SETTLEMENT_SELECT: &str = r#"
SELECT id AS settlement_id, settlement_no, salesperson_id, period_start, period_end, status,
       accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent
  FROM commission_settlements
"#;

const DELIVERY_FEE_SETTLEMENT_SELECT: &str = r#"
SELECT id AS settlement_id, settlement_no, courier_id, period_start, period_end, status,
       accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent
  FROM delivery_fee_settlements
"#;

/// 售后已成立（冲减生效）的状态闭集。
const REVERSAL_EFFECTIVE_STATUSES: &str =
    "('approved','awaiting_goods','refund_pending','refunding','refunded','closed')";

/// 判定「已结算」的结算单状态闭集：草稿不算已结算（评审 P2-1 / P2-2）。
const SETTLED_STATUSES: &str = "('confirmed','paid')";

async fn load_commission_items(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    settlement_id: i64,
    warehouse_ids: Option<&[i64]>,
) -> Result<Vec<SettlementItemRecord>, AppError> {
    // 仓库范围受限（warehouse_ids=Some）时只保留订单所属仓库命中的明细行；
    // 无交集时返回空集，由调用方按 404 / 空结果处理。
    let rows = sqlx::query(
        "SELECT csi.kind, csi.amount_cent, csi.source_type, csi.source_id, csi.note,
                csi.order_item_id
           FROM commission_settlement_items csi
           JOIN order_items oi ON oi.id = csi.order_item_id
           JOIN orders o ON o.id = oi.order_id
          WHERE csi.settlement_id = $1
            AND ($2::bigint[] IS NULL OR o.warehouse_id = ANY($2))
          ORDER BY csi.id",
    )
    .bind(settlement_id)
    .bind(warehouse_ids.map(|ids| ids.to_vec()))
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(SettlementItemRecord {
                kind: row.try_get("kind").map_err(map_sqlx_error)?,
                amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                source_type: row.try_get("source_type").map_err(map_sqlx_error)?,
                source_id: row.try_get("source_id").map_err(map_sqlx_error)?,
                note: row.try_get("note").map_err(map_sqlx_error)?,
                order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                task_id: None,
                qty_received_base: None,
            })
        })
        .collect()
}

async fn load_delivery_fee_items(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    settlement_id: i64,
    warehouse_ids: Option<&[i64]>,
    owner_salesperson: Option<i64>,
) -> Result<Vec<SettlementItemRecord>, AppError> {
    // 配送费归属维度统一取客户当前归属 `customers.salesperson_id`（与列表 EXISTS / 详情判定同谓词）。
    let rows = sqlx::query(
        "SELECT dsi.kind, dsi.amount_cent, dsi.note, dsi.task_id, dsi.qty_received_base
           FROM delivery_fee_settlement_items dsi
           JOIN delivery_tasks dt ON dt.id = dsi.task_id
           JOIN orders o ON o.id = dt.order_id
           JOIN customers cu ON cu.id = o.customer_id
          WHERE dsi.settlement_id = $1
            AND ($2::bigint[] IS NULL OR dt.warehouse_id = ANY($2))
            AND ($3::bigint IS NULL OR cu.salesperson_id = $3)
          ORDER BY dsi.id",
    )
    .bind(settlement_id)
    .bind(warehouse_ids.map(|ids| ids.to_vec()))
    .bind(owner_salesperson)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(SettlementItemRecord {
                kind: row.try_get("kind").map_err(map_sqlx_error)?,
                amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                source_type: "delivery_task".to_owned(),
                source_id: row.try_get("task_id").map_err(map_sqlx_error)?,
                note: row.try_get("note").map_err(map_sqlx_error)?,
                order_item_id: None,
                task_id: row.try_get("task_id").map_err(map_sqlx_error)?,
                qty_received_base: row.try_get("qty_received_base").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

async fn load_settlement_payments(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    object_type: &str,
    settlement_id: i64,
) -> Result<Vec<SettlementPaymentRecord>, AppError> {
    let rows = sqlx::query(
        "SELECT payment_no, amount_cent, method, account, voucher_file_id, paid_at, paid_by, note
           FROM settlement_payments
          WHERE object_type = $1 AND settlement_id = $2
          ORDER BY paid_at, id",
    )
    .bind(object_type)
    .bind(settlement_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(SettlementPaymentRecord {
                payment_no: row.try_get("payment_no").map_err(map_sqlx_error)?,
                amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                method: row.try_get("method").map_err(map_sqlx_error)?,
                account: row.try_get("account").map_err(map_sqlx_error)?,
                voucher_file_id: row.try_get("voucher_file_id").map_err(map_sqlx_error)?,
                paid_at: row.try_get("paid_at").map_err(map_sqlx_error)?,
                paid_by: row.try_get("paid_by").map_err(map_sqlx_error)?,
                note: row.try_get("note").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

fn map_commission_settlement(
    row: &sqlx::postgres::PgRow,
    items: Vec<SettlementItemRecord>,
    payments: Vec<SettlementPaymentRecord>,
    restricted: bool,
) -> Result<CommissionSettlementRecord, AppError> {
    let paid_cent: i64 = row.try_get("paid_cent").map_err(map_sqlx_error)?;
    let closing_unpaid_cent: i64 = row.try_get("closing_unpaid_cent").map_err(map_sqlx_error)?;
    Ok(CommissionSettlementRecord {
        settlement_id: row.try_get("settlement_id").map_err(map_sqlx_error)?,
        settlement_no: row.try_get("settlement_no").map_err(map_sqlx_error)?,
        salesperson_id: IdentityId::new(row.try_get("salesperson_id").map_err(map_sqlx_error)?),
        period_start: row.try_get("period_start").map_err(map_sqlx_error)?,
        period_end: row.try_get("period_end").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        accrual_cent: row.try_get("accrual_cent").map_err(map_sqlx_error)?,
        reversal_cent: row.try_get("reversal_cent").map_err(map_sqlx_error)?,
        adjustment_cent: row.try_get("adjustment_cent").map_err(map_sqlx_error)?,
        paid_cent: (!restricted).then_some(paid_cent),
        closing_unpaid_cent: (!restricted).then_some(closing_unpaid_cent),
        items,
        payments: (!restricted).then_some(payments),
    })
}

fn map_delivery_fee_settlement(
    row: &sqlx::postgres::PgRow,
    items: Vec<SettlementItemRecord>,
    payments: Vec<SettlementPaymentRecord>,
    restricted: bool,
) -> Result<DeliveryFeeSettlementRecord, AppError> {
    let paid_cent: i64 = row.try_get("paid_cent").map_err(map_sqlx_error)?;
    let closing_unpaid_cent: i64 = row.try_get("closing_unpaid_cent").map_err(map_sqlx_error)?;
    Ok(DeliveryFeeSettlementRecord {
        settlement_id: row.try_get("settlement_id").map_err(map_sqlx_error)?,
        settlement_no: row.try_get("settlement_no").map_err(map_sqlx_error)?,
        courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
        period_start: row.try_get("period_start").map_err(map_sqlx_error)?,
        period_end: row.try_get("period_end").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        accrual_cent: row.try_get("accrual_cent").map_err(map_sqlx_error)?,
        reversal_cent: row.try_get("reversal_cent").map_err(map_sqlx_error)?,
        adjustment_cent: row.try_get("adjustment_cent").map_err(map_sqlx_error)?,
        paid_cent: (!restricted).then_some(paid_cent),
        closing_unpaid_cent: (!restricted).then_some(closing_unpaid_cent),
        items,
        payments: (!restricted).then_some(payments),
    })
}

/// 仓库范围裁剪后的金额合计重算：计提/冲减/调整按保留明细求和。
/// 受限/裁剪视图不返回 `paid_cent`/`closing_unpaid_cent`/`payments`（`None`），彻底断开反推通道。
fn recompute_commission_totals(record: &mut CommissionSettlementRecord) {
    let accrual_cent: i64 = record
        .items
        .iter()
        .filter(|item| item.kind == "accrual")
        .map(|item| item.amount_cent)
        .sum();
    let reversal_cent: i64 = record
        .items
        .iter()
        .filter(|item| item.kind == "refund_reversal")
        .map(|item| -item.amount_cent)
        .sum();
    let adjustment_cent: i64 = record
        .items
        .iter()
        .filter(|item| item.kind == "manual_adjustment")
        .map(|item| item.amount_cent)
        .sum();
    record.accrual_cent = accrual_cent;
    record.reversal_cent = reversal_cent;
    record.adjustment_cent = adjustment_cent;
}

fn recompute_delivery_fee_totals(record: &mut DeliveryFeeSettlementRecord) {
    let accrual_cent: i64 = record
        .items
        .iter()
        .filter(|item| item.kind == "accrual")
        .map(|item| item.amount_cent)
        .sum();
    let reversal_cent: i64 = record
        .items
        .iter()
        .filter(|item| item.kind == "shortage_reversal")
        .map(|item| -item.amount_cent)
        .sum();
    let adjustment_cent: i64 = record
        .items
        .iter()
        .filter(|item| item.kind == "manual_adjustment")
        .map(|item| item.amount_cent)
        .sum();
    record.accrual_cent = accrual_cent;
    record.reversal_cent = reversal_cent;
    record.adjustment_cent = adjustment_cent;
}

impl SettlementRepository for PgSettlements {
    fn list_commission_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SettlementItemFilter,
    ) -> BoxFuture<'a, Result<(Vec<CommissionItemView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const FROM_CLAUSE: &str = r#"
                FROM order_items oi
                JOIN orders o ON o.id = oi.order_id
                JOIN delivery_tasks dt ON dt.order_id = o.id AND dt.status = 'completed'
            "#;
            // 提成归属人取订单快照 o.salesperson_id（客户转移不改历史提成归属）；
            // 已结算判定只看 confirmed/paid：草稿不算已结算（评审 P2-1 / P2-2）。
            let where_clause = format!(
                r#"
                WHERE o.salesperson_id IS NOT NULL
                  AND ($1::bigint IS NULL OR o.salesperson_id = $1)
                  AND ($2::timestamptz IS NULL OR dt.signed_at >= $2)
                  AND ($3::timestamptz IS NULL OR dt.signed_at < $3)
                  AND (NOT $4 OR NOT EXISTS (
                        SELECT 1 FROM commission_settlement_items csi
                          JOIN commission_settlements cs ON cs.id = csi.settlement_id
                         WHERE csi.order_item_id = oi.id AND csi.kind = 'accrual'
                           AND cs.status IN {SETTLED_STATUSES}))
                  AND ($5::bigint[] IS NULL OR o.warehouse_id = ANY($5))
                  AND ($6::bigint IS NULL OR o.salesperson_id = $6)
                  AND ($7::timestamptz IS NULL OR dt.signed_at >= $7)
            "#
            );
            let count_sql = format!("SELECT count(*) {FROM_CLAUSE} {where_clause}");
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.subject_id)
                .bind(filter.signed_from)
                .bind(filter.signed_to)
                .bind(filter.only_unsettled)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_after)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "SELECT oi.id AS order_item_id, o.id AS order_id, o.order_no,
                        o.salesperson_id, oi.commission_kind, oi.commission_cent, dt.signed_at,
                        EXISTS (
                          SELECT 1 FROM commission_settlement_items csi
                            JOIN commission_settlements cs ON cs.id = csi.settlement_id
                           WHERE csi.order_item_id = oi.id AND csi.kind = 'accrual'
                             AND cs.status IN {SETTLED_STATUSES}
                        ) AS settled
                 {FROM_CLAUSE} {where_clause}
                 ORDER BY dt.signed_at DESC, oi.id DESC LIMIT $8 OFFSET $9"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.subject_id)
                .bind(filter.signed_from)
                .bind(filter.signed_to)
                .bind(filter.only_unsettled)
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
                    Ok(CommissionItemView {
                        order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        salesperson_id: IdentityId::new(
                            row.try_get("salesperson_id").map_err(map_sqlx_error)?,
                        ),
                        commission_kind: row.try_get("commission_kind").map_err(map_sqlx_error)?,
                        commission_cent: row.try_get("commission_cent").map_err(map_sqlx_error)?,
                        settled: row.try_get("settled").map_err(map_sqlx_error)?,
                        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn list_salesperson_commission_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        signed_from: DateTime<Utc>,
        signed_to: DateTime<Utc>,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<SalespersonCommissionItemView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 口径：已签收（delivery_tasks.status='completed'）的订单行，按签收时间归入
            // 店铺时区自然月；归属人取订单快照 orders.salesperson_id（客户转移不改历史提成）。
            // 退货冲减不在此处扣减，由 list_salesperson_commission_reversals 按生效月单列。
            // 仓库范围受限（warehouse_ids=Some）时仅保留允许仓库订单。
            let sql = format!(
                r#"
                SELECT oi.id AS order_item_id,
                       o.order_no,
                       oi.product_name,
                       oi.spec_text,
                       oi.unit_name,
                       oi.qty,
                       oi.commission_kind,
                       oi.commission_cent,
                       dt.signed_at,
                       EXISTS (
                         SELECT 1 FROM commission_settlement_items csi
                           JOIN commission_settlements cs ON cs.id = csi.settlement_id
                          WHERE csi.order_item_id = oi.id AND csi.kind = 'accrual'
                            AND cs.status IN {SETTLED_STATUSES}
                       ) AS settled
                  FROM order_items oi
                  JOIN orders o ON o.id = oi.order_id
                  JOIN delivery_tasks dt ON dt.order_id = o.id AND dt.status = 'completed'
                 WHERE o.salesperson_id = $1
                   AND dt.signed_at IS NOT NULL
                   AND dt.signed_at >= $2 AND dt.signed_at < $3
                   AND oi.commission_cent > 0
                   AND ($4::bigint[] IS NULL OR o.warehouse_id = ANY($4))
                 ORDER BY dt.signed_at DESC, oi.id DESC
                "#
            );
            let rows = sqlx::query(&sql)
                .bind(salesperson_id)
                .bind(signed_from)
                .bind(signed_to)
                .bind(warehouse_ids.map(|ids| ids.to_vec()))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(SalespersonCommissionItemView {
                        order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                        spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        commission_kind: row.try_get("commission_kind").map_err(map_sqlx_error)?,
                        commission_cent: row.try_get("commission_cent").map_err(map_sqlx_error)?,
                        settled: row.try_get("settled").map_err(map_sqlx_error)?,
                        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn list_salesperson_commission_reversals<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        reversal_from: DateTime<Utc>,
        reversal_to: DateTime<Utc>,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<SalespersonCommissionReversalView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 冲减按退款成功时间优先归属（无成功退款时再退回售后关闭/收货/审核/创建时间），
            // 结案晚于退款不会把冲减挪到下月；与结算单「冲减计入后续结算期」口径一致；
            // 归属人同样取订单快照 salesperson_id。
            let sql = format!(
                r#"
                SELECT asi.id AS after_sale_item_id,
                       s.after_sale_no,
                       oi.id AS order_item_id,
                       o.order_no,
                       oi.product_name,
                       oi.spec_text,
                       oi.unit_name,
                       asi.qty,
                       asi.commission_reversal_cent,
                       COALESCE(
                         (SELECT MAX(r.finished_at)
                            FROM refunds r
                           WHERE r.after_sale_id = s.id AND r.status = 'succeeded'),
                         s.closed_at,
                         s.received_at,
                         s.reviewed_at,
                         s.created_at
                       ) AS reversal_at,
                       EXISTS (
                         SELECT 1 FROM commission_settlement_items csi
                           JOIN commission_settlements cs ON cs.id = csi.settlement_id
                          WHERE csi.order_item_id = oi.id AND csi.kind = 'accrual'
                            AND cs.status IN {SETTLED_STATUSES}
                       ) AS accrual_settled
                  FROM after_sale_items asi
                  JOIN after_sales s ON s.id = asi.after_sale_id
                  JOIN orders o ON o.id = s.order_id
                  JOIN order_items oi ON oi.id = asi.order_item_id
                 WHERE o.salesperson_id = $1
                   AND asi.commission_reversal_cent > 0
                   AND s.status IN {REVERSAL_EFFECTIVE_STATUSES}
                   AND ($4::bigint[] IS NULL OR o.warehouse_id = ANY($4))
                   AND COALESCE(
                         (SELECT MAX(r.finished_at)
                            FROM refunds r
                           WHERE r.after_sale_id = s.id AND r.status = 'succeeded'),
                         s.closed_at,
                         s.received_at,
                         s.reviewed_at,
                         s.created_at
                       ) >= $2
                   AND COALESCE(
                         (SELECT MAX(r.finished_at)
                            FROM refunds r
                           WHERE r.after_sale_id = s.id AND r.status = 'succeeded'),
                         s.closed_at,
                         s.received_at,
                         s.reviewed_at,
                         s.created_at
                       ) < $3
                 ORDER BY reversal_at DESC, asi.id DESC
                "#
            );
            let rows = sqlx::query(&sql)
                .bind(salesperson_id)
                .bind(reversal_from)
                .bind(reversal_to)
                .bind(warehouse_ids.map(|ids| ids.to_vec()))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(SalespersonCommissionReversalView {
                        after_sale_item_id: row
                            .try_get("after_sale_item_id")
                            .map_err(map_sqlx_error)?,
                        after_sale_no: row.try_get("after_sale_no").map_err(map_sqlx_error)?,
                        order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                        spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        reversal_cent: row
                            .try_get("commission_reversal_cent")
                            .map_err(map_sqlx_error)?,
                        reversal_at: row.try_get("reversal_at").map_err(map_sqlx_error)?,
                        accrual_settled: row.try_get("accrual_settled").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn list_delivery_fee_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SettlementItemFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryFeeItemView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const FROM_CLAUSE: &str = r#"
                FROM delivery_tasks dt
                JOIN orders o ON o.id = dt.order_id
                JOIN customers cu ON cu.id = o.customer_id
            "#;
            let where_clause = format!(
                r#"
                WHERE dt.status = 'completed' AND dt.courier_id IS NOT NULL
                  AND ($1::bigint IS NULL OR dt.courier_id = $1)
                  AND ($2::timestamptz IS NULL OR dt.signed_at >= $2)
                  AND ($3::timestamptz IS NULL OR dt.signed_at < $3)
                  AND (NOT $4 OR NOT EXISTS (
                        SELECT 1 FROM delivery_fee_settlement_items dsi
                          JOIN delivery_fee_settlements ds ON ds.id = dsi.settlement_id
                         WHERE dsi.task_id = dt.id AND dsi.kind = 'accrual'
                           AND ds.status IN {SETTLED_STATUSES}))
                  AND ($5::bigint[] IS NULL OR dt.warehouse_id = ANY($5))
                  AND ($6::timestamptz IS NULL OR dt.signed_at >= $6)
                  AND ($7::bigint IS NULL OR cu.salesperson_id = $7)
            "#
            );
            let count_sql = format!("SELECT count(*) {FROM_CLAUSE} {where_clause}");
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.subject_id)
                .bind(filter.signed_from)
                .bind(filter.signed_to)
                .bind(filter.only_unsettled)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_after)
                .bind(filter.scope_owner_salesperson)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "SELECT dt.id AS task_id, dt.task_no, o.order_no, dt.courier_id,
                        dt.courier_fee_cent, dt.signed_at,
                        COALESCE((SELECT SUM(si.qty_received)
                                    FROM sign_items si
                                    JOIN sign_records sr ON sr.id = si.sign_id
                                   WHERE sr.task_id = dt.id), 0)::bigint AS qty_received_base,
                        EXISTS (
                          SELECT 1 FROM delivery_fee_settlement_items dsi
                            JOIN delivery_fee_settlements ds ON ds.id = dsi.settlement_id
                           WHERE dsi.task_id = dt.id AND dsi.kind = 'accrual'
                             AND ds.status IN {SETTLED_STATUSES}
                        ) AS settled
                 {FROM_CLAUSE} {where_clause}
                 ORDER BY dt.signed_at DESC, dt.id DESC LIMIT $8 OFFSET $9"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.subject_id)
                .bind(filter.signed_from)
                .bind(filter.signed_to)
                .bind(filter.only_unsettled)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_after)
                .bind(filter.scope_owner_salesperson)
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
                    Ok(DeliveryFeeItemView {
                        task_id: row.try_get("task_id").map_err(map_sqlx_error)?,
                        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
                        courier_fee_cent: row
                            .try_get("courier_fee_cent")
                            .map_err(map_sqlx_error)?,
                        qty_received_base: row
                            .try_get("qty_received_base")
                            .map_err(map_sqlx_error)?,
                        settled: row.try_get("settled").map_err(map_sqlx_error)?,
                        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn lock_commission_subject<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row: Option<i64> =
                sqlx::query_scalar("SELECT id FROM identities WHERE id = $1 FOR UPDATE")
                    .bind(salesperson_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(row.is_some())
        })
    }

    fn lock_delivery_fee_subject<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row: Option<i64> =
                sqlx::query_scalar("SELECT id FROM couriers WHERE id = $1 FOR UPDATE")
                    .bind(courier_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(row.is_some())
        })
    }

    fn has_overlapping_commission<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM commission_settlements
                     WHERE salesperson_id = $1 AND period_start <= $3 AND period_end >= $2)",
            )
            .bind(salesperson_id)
            .bind(period_start)
            .bind(period_end)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn has_overlapping_delivery_fee<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM delivery_fee_settlements
                     WHERE courier_id = $1 AND period_start <= $3 AND period_end >= $2)",
            )
            .bind(courier_id)
            .bind(period_start)
            .bind(period_end)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn pending_commission_accruals<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        signed_from: DateTime<Utc>,
        signed_to: DateTime<Utc>,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<PendingCommissionAccrual>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 未结算重算：计提额扣除该行尚未入账的售后冲减；「已结算」只看 confirmed/paid。
            // 冲减「已捕获」守卫不看结算单状态（复评 B3）：任何未作废结算单（含草稿）捕获过
            // 的冲减都不得被后续期间再次捕获；作废是物理删除，明细随外键 CASCADE 释放。
            let sql = format!(
                "SELECT oi.id AS order_item_id,
                        (oi.commission_cent - COALESCE((
                          SELECT SUM(asi.commission_reversal_cent)
                            FROM after_sale_items asi
                            JOIN after_sales s ON s.id = asi.after_sale_id
                           WHERE asi.order_item_id = oi.id
                             AND s.status IN {REVERSAL_EFFECTIVE_STATUSES}
                             AND NOT EXISTS (
                                   SELECT 1 FROM commission_settlement_items csi
                                    WHERE csi.kind = 'refund_reversal'
                                      AND csi.source_type = 'after_sale'
                                      AND csi.source_id = asi.id)
                        ), 0))::bigint AS net_cent,
                        o.order_no
                   FROM order_items oi
                   JOIN orders o ON o.id = oi.order_id
                   JOIN delivery_tasks dt ON dt.order_id = o.id AND dt.status = 'completed'
                  WHERE o.salesperson_id = $1
                    AND dt.signed_at >= $2 AND dt.signed_at < $3
                    AND oi.commission_cent > 0
                    AND ($4::bigint[] IS NULL OR o.warehouse_id = ANY($4))
                    AND NOT EXISTS (
                          SELECT 1 FROM commission_settlement_items csi
                            JOIN commission_settlements cs ON cs.id = csi.settlement_id
                           WHERE csi.order_item_id = oi.id AND csi.kind = 'accrual'
                             AND cs.status IN {SETTLED_STATUSES})
                  ORDER BY oi.id"
            );
            let rows = sqlx::query(&sql)
                .bind(salesperson_id)
                .bind(signed_from)
                .bind(signed_to)
                .bind(warehouse_ids.map(|ids| ids.to_vec()))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok((
                        row.try_get::<i64, _>("order_item_id")
                            .map_err(map_sqlx_error)?,
                        row.try_get::<i64, _>("net_cent").map_err(map_sqlx_error)?,
                        row.try_get::<String, _>("order_no")
                            .map_err(map_sqlx_error)?,
                    ))
                })
                .collect()
        })
    }

    fn pending_commission_reversals<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<PendingCommissionReversal>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 已结算（所属结算单仅 confirmed/paid）的行：追加负向明细，不覆盖已付记录；
            // 同时带出原结算单号，便于事后追溯冲减来源（评审 P2-1）。
            // 「已捕获」守卫不看结算单状态（复评 B3）：草稿里已捕获的冲减同样不得被后续
            // 期间再次捕获，否则两张草稿确认后会把同一笔冲减扣两次；作废即物理删除，自然释放。
            let sql = format!(
                "SELECT asi.id AS after_sale_item_id, asi.order_item_id, asi.commission_reversal_cent,
                        COALESCE((
                          SELECT MIN(cs.settlement_no)
                            FROM commission_settlement_items csi
                            JOIN commission_settlements cs ON cs.id = csi.settlement_id
                           WHERE csi.order_item_id = asi.order_item_id AND csi.kind = 'accrual'
                             AND cs.status IN {SETTLED_STATUSES}
                        ), '') AS origin_settlement_no
                   FROM after_sale_items asi
                   JOIN after_sales s ON s.id = asi.after_sale_id
                   JOIN orders o ON o.id = s.order_id
                  WHERE o.salesperson_id = $1
                    AND asi.commission_reversal_cent > 0
                    AND s.status IN {REVERSAL_EFFECTIVE_STATUSES}
                    AND ($2::bigint[] IS NULL OR o.warehouse_id = ANY($2))
                    AND EXISTS (
                          SELECT 1 FROM commission_settlement_items csi
                            JOIN commission_settlements cs ON cs.id = csi.settlement_id
                           WHERE csi.order_item_id = asi.order_item_id AND csi.kind = 'accrual'
                             AND cs.status IN {SETTLED_STATUSES})
                    AND NOT EXISTS (
                          SELECT 1 FROM commission_settlement_items csi
                           WHERE csi.kind = 'refund_reversal'
                             AND csi.source_type = 'after_sale'
                             AND csi.source_id = asi.id)
                  ORDER BY asi.id"
            );
            let rows = sqlx::query(&sql)
                .bind(salesperson_id)
                .bind(warehouse_ids.map(|ids| ids.to_vec()))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok((
                        row.try_get::<i64, _>("after_sale_item_id")
                            .map_err(map_sqlx_error)?,
                        row.try_get::<i64, _>("order_item_id")
                            .map_err(map_sqlx_error)?,
                        row.try_get::<i64, _>("commission_reversal_cent")
                            .map_err(map_sqlx_error)?,
                        row.try_get::<String, _>("origin_settlement_no")
                            .map_err(map_sqlx_error)?,
                    ))
                })
                .collect()
        })
    }

    fn pending_delivery_fee_accruals<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
        signed_from: DateTime<Utc>,
        signed_to: DateTime<Utc>,
        warehouse_ids: Option<&'a [i64]>,
        owner_salesperson: Option<i64>,
    ) -> BoxFuture<'a, Result<Vec<PendingAmountTriple>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT dt.id AS task_id, dt.courier_fee_cent,
                        COALESCE((SELECT SUM(si.qty_received)
                                    FROM sign_items si
                                    JOIN sign_records sr ON sr.id = si.sign_id
                                   WHERE sr.task_id = dt.id), 0)::bigint AS qty_received_base
                   FROM delivery_tasks dt
                   JOIN orders o ON o.id = dt.order_id
                   JOIN customers cu ON cu.id = o.customer_id
                  WHERE dt.courier_id = $1
                    AND dt.status = 'completed'
                    AND dt.signed_at >= $2 AND dt.signed_at < $3
                    AND dt.courier_fee_cent IS NOT NULL
                    AND dt.courier_fee_cent > 0
                    AND ($4::bigint[] IS NULL OR dt.warehouse_id = ANY($4))
                    AND ($5::bigint IS NULL OR cu.salesperson_id = $5)
                    AND NOT EXISTS (
                          SELECT 1 FROM delivery_fee_settlement_items dsi
                            JOIN delivery_fee_settlements ds ON ds.id = dsi.settlement_id
                           WHERE dsi.task_id = dt.id AND dsi.kind = 'accrual'
                             AND ds.status IN ('confirmed','paid'))
                  ORDER BY dt.id",
            )
            .bind(courier_id)
            .bind(signed_from)
            .bind(signed_to)
            .bind(warehouse_ids.map(|ids| ids.to_vec()))
            .bind(owner_salesperson)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok((
                        row.try_get::<i64, _>("task_id").map_err(map_sqlx_error)?,
                        row.try_get::<Option<i64>, _>("courier_fee_cent")
                            .map_err(map_sqlx_error)?
                            .ok_or_else(|| AppError::Internal("配送员收益快照为空".to_owned()))?,
                        row.try_get::<i64, _>("qty_received_base")
                            .map_err(map_sqlx_error)?,
                    ))
                })
                .collect()
        })
    }

    fn lock_commission_item_customers<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "SELECT cu.id
                   FROM customers cu
                  WHERE cu.id IN (
                        SELECT o.customer_id
                          FROM commission_settlement_items csi
                          JOIN commission_settlements cs ON cs.id = csi.settlement_id
                          JOIN order_items oi ON oi.id = csi.order_item_id
                          JOIN orders o ON o.id = oi.order_id
                         WHERE cs.settlement_no = $1)
                  ORDER BY cu.id
                    FOR UPDATE",
            )
            .bind(settlement_no)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn lock_delivery_fee_item_customers<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "SELECT cu.id
                   FROM customers cu
                  WHERE cu.id IN (
                        SELECT o.customer_id
                          FROM delivery_fee_settlement_items dsi
                          JOIN delivery_fee_settlements ds ON ds.id = dsi.settlement_id
                          JOIN delivery_tasks dt ON dt.id = dsi.task_id
                          JOIN orders o ON o.id = dt.order_id
                         WHERE ds.settlement_no = $1)
                  ORDER BY cu.id
                    FOR UPDATE",
            )
            .bind(settlement_no)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn insert_commission_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSettlement<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO commission_settlements
                   (settlement_no, salesperson_id, period_start, period_end, status,
                    accrual_cent, reversal_cent, adjustment_cent, paid_cent,
                    closing_unpaid_cent, created_by)
                 VALUES ($1, $2, $3, $4, 'draft', $5, $6, 0, 0, $5 - $6, $7)
                 RETURNING id",
            )
            .bind(input.settlement_no)
            .bind(input.subject_id)
            .bind(input.period_start)
            .bind(input.period_end)
            .bind(input.accrual_cent)
            .bind(input.reversal_cent)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn insert_delivery_fee_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSettlement<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO delivery_fee_settlements
                   (settlement_no, courier_id, period_start, period_end, status,
                    accrual_cent, reversal_cent, adjustment_cent, paid_cent,
                    closing_unpaid_cent, created_by)
                 VALUES ($1, $2, $3, $4, 'draft', $5, $6, 0, 0, $5 - $6, $7)
                 RETURNING id",
            )
            .bind(input.settlement_no)
            .bind(input.subject_id)
            .bind(input.period_start)
            .bind(input.period_end)
            .bind(input.accrual_cent)
            .bind(input.reversal_cent)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn insert_commission_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
        item: &'a NewSettlementItem<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO commission_settlement_items
                   (settlement_id, order_item_id, kind, amount_cent, source_type, source_id, note)
                 VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
            )
            .bind(settlement_id)
            .bind(item.order_item_id)
            .bind(item.kind)
            .bind(item.amount_cent)
            .bind(item.source_type)
            .bind(item.source_id)
            .bind(item.note)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn insert_delivery_fee_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
        item: &'a NewSettlementItem<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO delivery_fee_settlement_items
                   (settlement_id, task_id, kind, amount_cent, qty_received_base, note)
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
            )
            .bind(settlement_id)
            .bind(item.task_id)
            .bind(item.kind)
            .bind(item.amount_cent)
            .bind(item.qty_received_base)
            .bind(item.note)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn find_commission_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CommissionSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{COMMISSION_SETTLEMENT_SELECT} WHERE settlement_no = $1");
            let row = sqlx::query(&sql)
                .bind(settlement_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
            let items = load_commission_items(tx, settlement_id, None).await?;
            let payments =
                load_settlement_payments(tx, "commission_settlement", settlement_id).await?;
            Ok(Some(map_commission_settlement(
                &row, items, payments, false,
            )?))
        })
    }

    fn lock_commission_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CommissionSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{COMMISSION_SETTLEMENT_SELECT} WHERE settlement_no = $1 FOR UPDATE");
            let row = sqlx::query(&sql)
                .bind(settlement_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
            let items = load_commission_items(tx, settlement_id, None).await?;
            let payments =
                load_settlement_payments(tx, "commission_settlement", settlement_id).await?;
            Ok(Some(map_commission_settlement(
                &row, items, payments, false,
            )?))
        })
    }

    fn find_delivery_fee_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryFeeSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{DELIVERY_FEE_SETTLEMENT_SELECT} WHERE settlement_no = $1");
            let row = sqlx::query(&sql)
                .bind(settlement_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
            let items = load_delivery_fee_items(tx, settlement_id, None, None).await?;
            let payments =
                load_settlement_payments(tx, "delivery_fee_settlement", settlement_id).await?;
            Ok(Some(map_delivery_fee_settlement(
                &row, items, payments, false,
            )?))
        })
    }

    fn lock_delivery_fee_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryFeeSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql =
                format!("{DELIVERY_FEE_SETTLEMENT_SELECT} WHERE settlement_no = $1 FOR UPDATE");
            let row = sqlx::query(&sql)
                .bind(settlement_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
            let items = load_delivery_fee_items(tx, settlement_id, None, None).await?;
            let payments =
                load_settlement_payments(tx, "delivery_fee_settlement", settlement_id).await?;
            Ok(Some(map_delivery_fee_settlement(
                &row, items, payments, false,
            )?))
        })
    }

    fn find_commission_by_no_scoped<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Option<CommissionSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{COMMISSION_SETTLEMENT_SELECT} WHERE settlement_no = $1");
            let row = sqlx::query(&sql)
                .bind(settlement_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
            let restricted = warehouse_ids.is_some();
            let items = load_commission_items(tx, settlement_id, warehouse_ids).await?;
            // 仓库范围受限且与结算单明细无交集：按不存在处理（404，不泄露跨仓单据存在性）。
            if restricted && items.is_empty() {
                return Ok(None);
            }
            let payments = if restricted {
                Vec::new()
            } else {
                load_settlement_payments(tx, "commission_settlement", settlement_id).await?
            };
            let mut record = map_commission_settlement(&row, items, payments, restricted)?;
            if restricted {
                recompute_commission_totals(&mut record);
            }
            Ok(Some(record))
        })
    }

    fn find_delivery_fee_by_no_scoped<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_no: &'a str,
        warehouse_ids: Option<&'a [i64]>,
        owner_salesperson: Option<i64>,
    ) -> BoxFuture<'a, Result<Option<DeliveryFeeSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{DELIVERY_FEE_SETTLEMENT_SELECT} WHERE settlement_no = $1");
            let row = sqlx::query(&sql)
                .bind(settlement_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
            let restricted = warehouse_ids.is_some() || owner_salesperson.is_some();
            let items =
                load_delivery_fee_items(tx, settlement_id, warehouse_ids, owner_salesperson)
                    .await?;
            if restricted && items.is_empty() {
                return Ok(None);
            }
            let payments = if restricted {
                Vec::new()
            } else {
                load_settlement_payments(tx, "delivery_fee_settlement", settlement_id).await?
            };
            let mut record = map_delivery_fee_settlement(&row, items, payments, restricted)?;
            if restricted {
                recompute_delivery_fee_totals(&mut record);
            }
            Ok(Some(record))
        })
    }

    fn list_commission_settlements<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SettlementListFilter,
    ) -> BoxFuture<'a, Result<(Vec<CommissionSettlementRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 四维数据范围（评审 B2）：客户归属 + 近 N 月 + 仓库集合（明细关联订单仓库）。
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::bigint IS NULL OR salesperson_id = $1)
                  AND ($2::text IS NULL OR status = $2)
                  AND ($5::bigint IS NULL OR salesperson_id = $5)
                  AND ($6::date IS NULL OR period_end >= $6)
                  AND ($7::bigint[] IS NULL OR EXISTS (
                        SELECT 1 FROM commission_settlement_items csi
                          JOIN order_items oi ON oi.id = csi.order_item_id
                          JOIN orders o ON o.id = oi.order_id
                         WHERE csi.settlement_id = commission_settlements.id
                           AND o.warehouse_id = ANY($7)))
            "#;
            let count_sql = format!("SELECT count(*) FROM commission_settlements {WHERE_CLAUSE}");
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.subject_id)
                .bind(filter.status.as_deref())
                .bind(filter.page_size)
                .bind(b2b_core::pagination::page_offset(
                    filter.page,
                    filter.page_size,
                ))
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_after_date)
                .bind(filter.scope_warehouse_ids.clone())
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "{COMMISSION_SETTLEMENT_SELECT} {WHERE_CLAUSE} ORDER BY id DESC LIMIT $3 OFFSET $4"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.subject_id)
                .bind(filter.status.as_deref())
                .bind(filter.page_size)
                .bind(b2b_core::pagination::page_offset(
                    filter.page,
                    filter.page_size,
                ))
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_after_date)
                .bind(filter.scope_warehouse_ids.clone())
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let restricted = filter.scope_warehouse_ids.is_some();
            let mut items = Vec::with_capacity(rows.len());
            for row in &rows {
                let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
                let detail =
                    load_commission_items(tx, settlement_id, filter.scope_warehouse_ids.as_deref())
                        .await?;
                let payments = if restricted {
                    Vec::new()
                } else {
                    load_settlement_payments(tx, "commission_settlement", settlement_id).await?
                };
                let mut record = map_commission_settlement(row, detail, payments, restricted)?;
                if restricted {
                    recompute_commission_totals(&mut record);
                }
                items.push(record);
            }
            Ok((items, total))
        })
    }

    fn list_delivery_fee_settlements<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SettlementListFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryFeeSettlementRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 四维数据范围（评审 B2）：近 N 月 + 仓库集合 + 客户归属（经明细关联任务/订单）。
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::bigint IS NULL OR courier_id = $1)
                  AND ($2::text IS NULL OR status = $2)
                  AND ($5::date IS NULL OR period_end >= $5)
                  AND (($6::bigint[] IS NULL AND $7::bigint IS NULL) OR EXISTS (
                        SELECT 1 FROM delivery_fee_settlement_items dsi
                          JOIN delivery_tasks dt ON dt.id = dsi.task_id
                          JOIN orders o ON o.id = dt.order_id
                          JOIN customers cu ON cu.id = o.customer_id
                         WHERE dsi.settlement_id = delivery_fee_settlements.id
                           AND ($6::bigint[] IS NULL OR dt.warehouse_id = ANY($6))
                           AND ($7::bigint IS NULL OR cu.salesperson_id = $7)))
            "#;
            let count_sql = format!("SELECT count(*) FROM delivery_fee_settlements {WHERE_CLAUSE}");
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.subject_id)
                .bind(filter.status.as_deref())
                .bind(filter.page_size)
                .bind(b2b_core::pagination::page_offset(
                    filter.page,
                    filter.page_size,
                ))
                .bind(filter.scope_after_date)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "{DELIVERY_FEE_SETTLEMENT_SELECT} {WHERE_CLAUSE} ORDER BY id DESC LIMIT $3 OFFSET $4"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.subject_id)
                .bind(filter.status.as_deref())
                .bind(filter.page_size)
                .bind(b2b_core::pagination::page_offset(
                    filter.page,
                    filter.page_size,
                ))
                .bind(filter.scope_after_date)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let restricted =
                filter.scope_warehouse_ids.is_some() || filter.scope_owner_salesperson.is_some();
            let mut items = Vec::with_capacity(rows.len());
            for row in &rows {
                let settlement_id: i64 = row.try_get("settlement_id").map_err(map_sqlx_error)?;
                let detail = load_delivery_fee_items(
                    tx,
                    settlement_id,
                    filter.scope_warehouse_ids.as_deref(),
                    filter.scope_owner_salesperson,
                )
                .await?;
                let payments = if restricted {
                    Vec::new()
                } else {
                    load_settlement_payments(tx, "delivery_fee_settlement", settlement_id).await?
                };
                let mut record = map_delivery_fee_settlement(row, detail, payments, restricted)?;
                if restricted {
                    recompute_delivery_fee_totals(&mut record);
                }
                items.push(record);
            }
            Ok((items, total))
        })
    }

    fn mark_commission_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE commission_settlements
                    SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                        version = version + 1
                  WHERE id = $1 AND status = 'draft'",
            )
            .bind(settlement_id)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn mark_commission_paid_in_funds<'a>(
        &'a self,
        tx: &'a mut FundsTx,
        settlement_id: i64,
        amount_cent: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx.handle())?;
            // 恒等式：closing = accrual − reversal + adjustment − paid；结清后转 paid。
            // 负向/零待付允许以 0 元结清（不得永久挂死），金额必须显式为 0。
            let affected = sqlx::query(
                "UPDATE commission_settlements
                    SET paid_cent = paid_cent + $2,
                        closing_unpaid_cent = accrual_cent - reversal_cent + adjustment_cent
                                              - (paid_cent + $2),
                        status = CASE
                          WHEN accrual_cent - reversal_cent + adjustment_cent - (paid_cent + $2) <= 0
                          THEN 'paid' ELSE status END,
                        paid_at = CASE
                          WHEN accrual_cent - reversal_cent + adjustment_cent - (paid_cent + $2) <= 0
                          THEN $3 ELSE paid_at END,
                        version = version + 1
                  WHERE id = $1 AND status = 'confirmed' AND $2 >= 0
                    AND (($2 > 0 AND paid_cent + $2 <= accrual_cent - reversal_cent + adjustment_cent)
                         OR ($2 = 0
                             AND accrual_cent - reversal_cent + adjustment_cent - paid_cent <= 0))",
            )
            .bind(settlement_id)
            .bind(amount_cent)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn mark_delivery_fee_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE delivery_fee_settlements
                    SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                        version = version + 1
                  WHERE id = $1 AND status = 'draft'",
            )
            .bind(settlement_id)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn mark_delivery_fee_paid_in_funds<'a>(
        &'a self,
        tx: &'a mut FundsTx,
        settlement_id: i64,
        amount_cent: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx.handle())?;
            let affected = sqlx::query(
                "UPDATE delivery_fee_settlements
                    SET paid_cent = paid_cent + $2,
                        closing_unpaid_cent = accrual_cent - reversal_cent + adjustment_cent
                                              - (paid_cent + $2),
                        status = CASE
                          WHEN accrual_cent - reversal_cent + adjustment_cent - (paid_cent + $2) <= 0
                          THEN 'paid' ELSE status END,
                        paid_at = CASE
                          WHEN accrual_cent - reversal_cent + adjustment_cent - (paid_cent + $2) <= 0
                          THEN $3 ELSE paid_at END,
                        version = version + 1
                  WHERE id = $1 AND status = 'confirmed' AND $2 >= 0
                    AND (($2 > 0 AND paid_cent + $2 <= accrual_cent - reversal_cent + adjustment_cent)
                         OR ($2 = 0
                             AND accrual_cent - reversal_cent + adjustment_cent - paid_cent <= 0))",
            )
            .bind(settlement_id)
            .bind(amount_cent)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn insert_settlement_payment_in_funds<'a>(
        &'a self,
        tx: &'a mut FundsTx,
        input: &'a NewSettlementPayment<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx.handle())?;
            sqlx::query_scalar(
                "INSERT INTO settlement_payments
                   (payment_no, object_type, settlement_id, settlement_no, amount_cent,
                    method, account, voucher_file_id, paid_at, paid_by, idempotency_key, note,
                    commission_settlement_id, delivery_fee_settlement_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                         CASE WHEN $2 = 'commission_settlement' THEN $3 END,
                         CASE WHEN $2 = 'delivery_fee_settlement' THEN $3 END)
                 RETURNING id",
            )
            .bind(input.payment_no)
            .bind(input.object_type)
            .bind(input.settlement_id)
            .bind(input.settlement_no)
            .bind(input.amount_cent)
            .bind(input.method)
            .bind(input.account)
            .bind(input.voucher_file_id)
            .bind(input.paid_at)
            .bind(input.paid_by)
            .bind(input.idempotency_key)
            .bind(input.note)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn list_settlement_payments<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        object_type: &'a str,
        settlement_id: i64,
    ) -> BoxFuture<'a, Result<Vec<SettlementPaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_settlement_payments(tx, object_type, settlement_id).await
        })
    }

    fn has_duplicate_settlement_payment<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        object_type: &'a str,
        settlement_id: i64,
        method: &'a str,
        amount_cent: i64,
        paid_from: DateTime<Utc>,
        paid_to: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM settlement_payments
                     WHERE object_type = $1 AND settlement_id = $2 AND method = $3
                       AND amount_cent = $4 AND paid_at >= $5 AND paid_at < $6)",
            )
            .bind(object_type)
            .bind(settlement_id)
            .bind(method)
            .bind(amount_cent)
            .bind(paid_from)
            .bind(paid_to)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn void_commission_draft<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 仅草稿可作废：条件删除结算单，明细随外键 CASCADE 一并释放该期间。
            let affected = sqlx::query(
                "DELETE FROM commission_settlements WHERE id = $1 AND status = 'draft'",
            )
            .bind(settlement_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn void_delivery_fee_draft<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "DELETE FROM delivery_fee_settlements WHERE id = $1 AND status = 'draft'",
            )
            .bind(settlement_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn list_customer_reconciliation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ReconciliationFilter,
    ) -> BoxFuture<'a, Result<(Vec<CustomerReconciliationRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // G1（M4-09）：客户对账改读资金台账——按 `occurred_at` 期间汇总，
            // 历史期间重跑结果稳定（不再依赖会变的 `cash_collections.confirmed_cent`）。
            // 口径：已付 = 在线收款（payment）+ COD 已上交（remitted，负数取反），
            //       已退 = 退款（refund_offset），净付 = 三者带符号合计。
            // 数据范围：仓库按台账 `warehouse_id`，客户归属按 `customers.salesperson_id`，
            // 近 N 月按台账事件时刻（`occurred_at`）。
            const WHERE_CLAUSE: &str = r#"
                WHERE e.customer_id IS NOT NULL
                  AND e.kind IN ('payment','remitted','refund_offset')
                  AND ($1::bigint IS NULL OR e.customer_id = $1)
                  AND ($2::timestamptz IS NULL OR e.occurred_at >= $2)
                  AND ($3::timestamptz IS NULL OR e.occurred_at < $3)
                  AND ($4::bigint[] IS NULL OR e.warehouse_id = ANY($4))
                  AND ($5::bigint IS NULL OR cu.salesperson_id = $5)
                  AND ($6::timestamptz IS NULL OR e.occurred_at >= $6)
            "#;
            const FROM_CLAUSE: &str = r#"
                FROM cash_ledger_entries e
                JOIN orders o ON o.id = e.order_id
                JOIN customers cu ON cu.id = e.customer_id
            "#;
            let count_sql = format!(
                "SELECT count(*) FROM (SELECT 1 {FROM_CLAUSE} {WHERE_CLAUSE} GROUP BY o.id, e.customer_id) t"
            );
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.subject_id)
                .bind(filter.from)
                .bind(filter.to)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_after)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "SELECT o.id AS order_id, o.order_no, e.customer_id,
                        (COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'payment'), 0)
                         - COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'remitted'), 0))::bigint AS paid_cent,
                        (-COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'refund_offset'), 0))::bigint AS refunded_cent,
                        (COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'payment'), 0)
                         - COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'remitted'), 0)
                         + COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'refund_offset'), 0))::bigint AS net_paid_cent
                 {FROM_CLAUSE} {WHERE_CLAUSE}
                 GROUP BY o.id, o.order_no, e.customer_id
                 ORDER BY o.id DESC LIMIT $7 OFFSET $8"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.subject_id)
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
                    Ok(CustomerReconciliationRow {
                        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        customer_id: row.try_get("customer_id").map_err(map_sqlx_error)?,
                        paid_cent: row.try_get("paid_cent").map_err(map_sqlx_error)?,
                        refunded_cent: row.try_get("refunded_cent").map_err(map_sqlx_error)?,
                        net_paid_cent: row.try_get("net_paid_cent").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn list_courier_reconciliation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ReconciliationFilter,
    ) -> BoxFuture<'a, Result<(Vec<CourierReconciliationRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // G1/G3（M4-09）：配送员对账改读资金台账——按 `occurred_at` 期间汇总，
            // 历史期间重跑结果稳定；`refund_offset` 有了真实数据源（退款成功同事务追加）。
            // 待上交 = 代收 − 已交 − 退款抵扣 + 期初/调整；结算付款方向相反，单列不抵减待上交。
            // total 与行同源：只有范围内有台账行的配送员才可见，跨仓不泄漏姓名。
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::bigint IS NULL OR c.id = $1)
                  AND ($2::timestamptz IS NULL OR e.occurred_at >= $2)
                  AND ($3::timestamptz IS NULL OR e.occurred_at < $3)
                  AND ($4::bigint[] IS NULL OR e.warehouse_id = ANY($4))
                  AND ($5::timestamptz IS NULL OR e.occurred_at >= $5)
            "#;
            const FROM_CLAUSE: &str = r#"
                FROM couriers c
                JOIN cash_ledger_entries e ON e.courier_id = c.id
            "#;
            let count_sql = format!("SELECT count(DISTINCT c.id) {FROM_CLAUSE} {WHERE_CLAUSE}");
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.subject_id)
                .bind(filter.from)
                .bind(filter.to)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_after)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "SELECT c.id AS courier_id, c.name,
                        COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'collected'), 0)::bigint AS collected_cent,
                        (-COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'remitted'), 0))::bigint AS remitted_cent,
                        (-COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'refund_offset'), 0))::bigint AS refund_offset_cent,
                        (-COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'settlement_paid'), 0))::bigint AS settlement_paid_cent,
                        COALESCE(SUM(e.amount_cent) FILTER (
                          WHERE e.kind IN ('collected','remitted','refund_offset','opening','adjustment')), 0)::bigint AS outstanding_cent
                 {FROM_CLAUSE} {WHERE_CLAUSE}
                 GROUP BY c.id, c.name
                 ORDER BY c.id
                 LIMIT $6 OFFSET $7"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.subject_id)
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
                    Ok(CourierReconciliationRow {
                        courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
                        name: row.try_get("name").map_err(map_sqlx_error)?,
                        collected_cent: row.try_get("collected_cent").map_err(map_sqlx_error)?,
                        remitted_cent: row.try_get("remitted_cent").map_err(map_sqlx_error)?,
                        refund_offset_cent: row
                            .try_get("refund_offset_cent")
                            .map_err(map_sqlx_error)?,
                        settlement_paid_cent: row
                            .try_get("settlement_paid_cent")
                            .map_err(map_sqlx_error)?,
                        outstanding_cent: row
                            .try_get("outstanding_cent")
                            .map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }
}
