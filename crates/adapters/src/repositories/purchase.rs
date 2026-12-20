//! 采购仓库（PostgreSQL）：供应商档案、采购单 / 入库 / 退货、供应商付款与往来台账、期间对账。
//!
//! 表名与 SQL 只允许出现在本层（AGENTS.md R1/R2）；库存过账仍由 `PgReservations` 承担，
//! 本仓库不触碰 `stock_balances` / `stock_movements`。
//!
//! 锁序（AGENTS.md R3 / M4-07）：入库确认 = 入库单 → 采购单 → 采购明细（id 升序）→
//! 库存行（sku 升序）→ 往来；退货确认 = 退货单 → 入库明细（id 升序）→ 库存行 → 往来；
//! 建单 = 供应商（`FOR SHARE`）→ 单据 INSERT；对账单生成 = 供应商（`FOR UPDATE`）→ 对账单。

use std::collections::HashMap;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FieldError, FundsTx, TransactionHandle};
use b2b_modules::{
    NewDocStatusLog, NewLedgerEntry, NewPurchaseOrder, NewPurchaseOrderItem, NewPurchaseReceipt,
    NewPurchaseReceiptItem, NewPurchaseReturn, NewPurchaseReturnItem, NewSupplier,
    NewSupplierPayment, NewSupplierSettlement, PurchaseDocFilter, PurchaseOrderItemRecord,
    PurchaseOrderRecord, PurchaseReceiptItemRecord, PurchaseReceiptRecord, PurchaseReceiptSummary,
    PurchaseRepository, PurchaseReturnItemRecord, PurchaseReturnRecord, SupplierLedgerEntryRecord,
    SupplierLedgerFilter, SupplierListFilter, SupplierPaymentFilter, SupplierPaymentRecord,
    SupplierPeriodTotals, SupplierReconciliationFilter, SupplierReconciliationRow, SupplierRecord,
    SupplierSettlementFilter, SupplierSettlementRecord, SupplierUpdate,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use sqlx::Row;

use crate::pg::{downcast_tx, map_sqlx_error};

type PgTx = sqlx::Transaction<'static, sqlx::Postgres>;

/// 采购仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgPurchases;

const SUPPLIER_COLUMNS: &str = "id, code, name, contact_name, phone, address, status, note";

const PO_COLUMNS: &str = r#"
p.id, p.po_no, p.supplier_id, p.warehouse_id, p.business_date, p.operator_id,
p.status, p.total_amount_cent, p.remark, p.close_reason
"#;

const RECEIPT_COLUMNS: &str = r#"
r.id, r.receipt_no, r.po_id, p.po_no, r.supplier_id, r.warehouse_id, r.business_date,
r.status, r.total_qty_base, r.total_amount_cent, r.confirmed_by, r.confirmed_at, r.remark
"#;

const RETURN_COLUMNS: &str = r#"
t.id, t.return_no, t.receipt_id, r.receipt_no, t.supplier_id, t.warehouse_id, t.business_date,
t.status, t.total_qty_base, t.total_amount_cent, t.total_cost_value, t.price_diff_cent,
t.reason, t.evidence_file_id, t.confirmed_by, t.confirmed_at
"#;

const PAYMENT_COLUMNS: &str = r#"
id, payment_no, supplier_id, kind, amount_cent, business_date, method, voucher_file_id,
status, confirmed_by, confirmed_at, note
"#;

const SETTLEMENT_COLUMNS: &str = r#"
id, supplier_id, period_start, period_end, status, opening_balance_cent, receipt_cent,
return_cent, payment_cent, supplier_refund_cent, adjustment_cent, closing_balance_cent,
confirmed_by, confirmed_at
"#;

/// 采购单列表过滤（`$1`–`$8`，列表再接 `LIMIT $9 OFFSET $10`）。
const PO_WHERE: &str = r#"
 WHERE ($1::bigint IS NULL OR p.supplier_id = $1)
   AND ($2::bigint IS NULL OR p.warehouse_id = $2)
   AND ($3::text IS NULL OR p.status = $3)
   AND ($4::bigint IS NULL OR p.id = $4)
   AND ($5::date IS NULL OR p.business_date >= $5)
   AND ($6::date IS NULL OR p.business_date <= $6)
   AND ($7::bigint[] IS NULL OR p.warehouse_id = ANY($7))
   AND ($8::date IS NULL OR p.business_date >= $8)
"#;

/// 入库单列表过滤（`$4` 为 `po_id`）。
const RECEIPT_WHERE: &str = r#"
 WHERE ($1::bigint IS NULL OR r.supplier_id = $1)
   AND ($2::bigint IS NULL OR r.warehouse_id = $2)
   AND ($3::text IS NULL OR r.status = $3)
   AND ($4::bigint IS NULL OR r.po_id = $4)
   AND ($5::date IS NULL OR r.business_date >= $5)
   AND ($6::date IS NULL OR r.business_date <= $6)
   AND ($7::bigint[] IS NULL OR r.warehouse_id = ANY($7))
   AND ($8::date IS NULL OR r.business_date >= $8)
"#;

/// 退货单列表过滤（`$4` 为 `receipt_id`）。
const RETURN_WHERE: &str = r#"
 WHERE ($1::bigint IS NULL OR t.supplier_id = $1)
   AND ($2::bigint IS NULL OR t.warehouse_id = $2)
   AND ($3::text IS NULL OR t.status = $3)
   AND ($4::bigint IS NULL OR t.receipt_id = $4)
   AND ($5::date IS NULL OR t.business_date >= $5)
   AND ($6::date IS NULL OR t.business_date <= $6)
   AND ($7::bigint[] IS NULL OR t.warehouse_id = ANY($7))
   AND ($8::date IS NULL OR t.business_date >= $8)
"#;

fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23505"))
}

fn map_supplier(row: &sqlx::postgres::PgRow) -> Result<SupplierRecord, AppError> {
    Ok(SupplierRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        code: row.try_get("code").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        contact_name: row.try_get("contact_name").map_err(map_sqlx_error)?,
        phone: row.try_get("phone").map_err(map_sqlx_error)?,
        address: row.try_get("address").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        note: row.try_get("note").map_err(map_sqlx_error)?,
    })
}

fn map_po_item(row: &sqlx::postgres::PgRow) -> Result<PurchaseOrderItemRecord, AppError> {
    Ok(PurchaseOrderItemRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        line_no: row.try_get("line_no").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        sku_unit_id: row.try_get("sku_unit_id").map_err(map_sqlx_error)?,
        qty_ordered: row.try_get("qty_ordered").map_err(map_sqlx_error)?,
        factor_snapshot: row.try_get("factor_snapshot").map_err(map_sqlx_error)?,
        qty_base_ordered: row.try_get("qty_base_ordered").map_err(map_sqlx_error)?,
        unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        qty_received_base: row.try_get("qty_received_base").map_err(map_sqlx_error)?,
        qty_closed_base: row.try_get("qty_closed_base").map_err(map_sqlx_error)?,
    })
}

fn map_po_header(row: &sqlx::postgres::PgRow) -> Result<PurchaseOrderRecord, AppError> {
    Ok(PurchaseOrderRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        po_no: row.try_get("po_no").map_err(map_sqlx_error)?,
        supplier_id: row.try_get("supplier_id").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        operator_id: row.try_get("operator_id").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        total_amount_cent: row.try_get("total_amount_cent").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        close_reason: row.try_get("close_reason").map_err(map_sqlx_error)?,
        items: Vec::new(),
        receipts: Vec::new(),
    })
}

fn map_receipt_item(row: &sqlx::postgres::PgRow) -> Result<PurchaseReceiptItemRecord, AppError> {
    Ok(PurchaseReceiptItemRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        po_item_id: row.try_get("po_item_id").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        qty_base: row.try_get("qty_base").map_err(map_sqlx_error)?,
        unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        qty_returned_base: row.try_get("qty_returned_base").map_err(map_sqlx_error)?,
    })
}

fn map_receipt_header(row: &sqlx::postgres::PgRow) -> Result<PurchaseReceiptRecord, AppError> {
    Ok(PurchaseReceiptRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        receipt_no: row.try_get("receipt_no").map_err(map_sqlx_error)?,
        po_id: row.try_get("po_id").map_err(map_sqlx_error)?,
        po_no: row.try_get("po_no").map_err(map_sqlx_error)?,
        supplier_id: row.try_get("supplier_id").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        total_qty_base: row.try_get("total_qty_base").map_err(map_sqlx_error)?,
        total_amount_cent: row.try_get("total_amount_cent").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}

fn map_return_item(row: &sqlx::postgres::PgRow) -> Result<PurchaseReturnItemRecord, AppError> {
    Ok(PurchaseReturnItemRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        receipt_item_id: row.try_get("receipt_item_id").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        qty_base: row.try_get("qty_base").map_err(map_sqlx_error)?,
        unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        cost_value: row.try_get("cost_value").map_err(map_sqlx_error)?,
    })
}

fn map_return_header(row: &sqlx::postgres::PgRow) -> Result<PurchaseReturnRecord, AppError> {
    Ok(PurchaseReturnRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        return_no: row.try_get("return_no").map_err(map_sqlx_error)?,
        receipt_id: row.try_get("receipt_id").map_err(map_sqlx_error)?,
        receipt_no: row.try_get("receipt_no").map_err(map_sqlx_error)?,
        supplier_id: row.try_get("supplier_id").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        total_qty_base: row.try_get("total_qty_base").map_err(map_sqlx_error)?,
        total_amount_cent: row.try_get("total_amount_cent").map_err(map_sqlx_error)?,
        total_cost_value: row.try_get("total_cost_value").map_err(map_sqlx_error)?,
        price_diff_cent: row.try_get("price_diff_cent").map_err(map_sqlx_error)?,
        reason: row.try_get("reason").map_err(map_sqlx_error)?,
        evidence_file_id: row.try_get("evidence_file_id").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}

fn map_payment(row: &sqlx::postgres::PgRow) -> Result<SupplierPaymentRecord, AppError> {
    Ok(SupplierPaymentRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        payment_no: row.try_get("payment_no").map_err(map_sqlx_error)?,
        supplier_id: row.try_get("supplier_id").map_err(map_sqlx_error)?,
        kind: row.try_get("kind").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        method: row.try_get("method").map_err(map_sqlx_error)?,
        voucher_file_id: row.try_get("voucher_file_id").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        note: row.try_get("note").map_err(map_sqlx_error)?,
    })
}

fn map_settlement(row: &sqlx::postgres::PgRow) -> Result<SupplierSettlementRecord, AppError> {
    Ok(SupplierSettlementRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        supplier_id: row.try_get("supplier_id").map_err(map_sqlx_error)?,
        period_start: row.try_get("period_start").map_err(map_sqlx_error)?,
        period_end: row.try_get("period_end").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        opening_balance_cent: row
            .try_get("opening_balance_cent")
            .map_err(map_sqlx_error)?,
        receipt_cent: row.try_get("receipt_cent").map_err(map_sqlx_error)?,
        return_cent: row.try_get("return_cent").map_err(map_sqlx_error)?,
        payment_cent: row.try_get("payment_cent").map_err(map_sqlx_error)?,
        supplier_refund_cent: row
            .try_get("supplier_refund_cent")
            .map_err(map_sqlx_error)?,
        adjustment_cent: row.try_get("adjustment_cent").map_err(map_sqlx_error)?,
        closing_balance_cent: row
            .try_get("closing_balance_cent")
            .map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
    })
}

async fn load_po_items(
    tx: &mut PgTx,
    po_ids: &[i64],
) -> Result<HashMap<i64, Vec<PurchaseOrderItemRecord>>, AppError> {
    let mut grouped: HashMap<i64, Vec<PurchaseOrderItemRecord>> = HashMap::new();
    if po_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        r#"
        SELECT po_id, id, line_no, sku_id, sku_unit_id, qty_ordered, factor_snapshot,
               qty_base_ordered, unit_price_cent, amount_cent, qty_received_base, qty_closed_base
          FROM purchase_order_items
         WHERE po_id = ANY($1)
         ORDER BY po_id, id
        "#,
    )
    .bind(po_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let po_id: i64 = row.try_get("po_id").map_err(map_sqlx_error)?;
        grouped.entry(po_id).or_default().push(map_po_item(row)?);
    }
    Ok(grouped)
}

async fn load_receipt_items(
    tx: &mut PgTx,
    receipt_ids: &[i64],
) -> Result<HashMap<i64, Vec<PurchaseReceiptItemRecord>>, AppError> {
    let mut grouped: HashMap<i64, Vec<PurchaseReceiptItemRecord>> = HashMap::new();
    if receipt_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        r#"
        SELECT receipt_id, id, po_item_id, sku_id, qty_base, unit_price_cent, amount_cent,
               qty_returned_base
          FROM purchase_receipt_items
         WHERE receipt_id = ANY($1)
         ORDER BY receipt_id, id
        "#,
    )
    .bind(receipt_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let receipt_id: i64 = row.try_get("receipt_id").map_err(map_sqlx_error)?;
        grouped
            .entry(receipt_id)
            .or_default()
            .push(map_receipt_item(row)?);
    }
    Ok(grouped)
}

async fn load_return_items(
    tx: &mut PgTx,
    return_ids: &[i64],
) -> Result<HashMap<i64, Vec<PurchaseReturnItemRecord>>, AppError> {
    let mut grouped: HashMap<i64, Vec<PurchaseReturnItemRecord>> = HashMap::new();
    if return_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        r#"
        SELECT return_id, id, receipt_item_id, sku_id, qty_base, unit_price_cent, amount_cent,
               cost_value
          FROM purchase_return_items
         WHERE return_id = ANY($1)
         ORDER BY return_id, id
        "#,
    )
    .bind(return_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let return_id: i64 = row.try_get("return_id").map_err(map_sqlx_error)?;
        grouped
            .entry(return_id)
            .or_default()
            .push(map_return_item(row)?);
    }
    Ok(grouped)
}

async fn load_po_receipts(
    tx: &mut PgTx,
    po_id: i64,
) -> Result<Vec<PurchaseReceiptSummary>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT receipt_no, status, business_date, total_qty_base, total_amount_cent
          FROM purchase_receipts
         WHERE po_id = $1
         ORDER BY id
        "#,
    )
    .bind(po_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(PurchaseReceiptSummary {
                receipt_no: row.try_get("receipt_no").map_err(map_sqlx_error)?,
                status: row.try_get("status").map_err(map_sqlx_error)?,
                business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
                total_qty_base: row.try_get("total_qty_base").map_err(map_sqlx_error)?,
                total_amount_cent: row.try_get("total_amount_cent").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

async fn find_po(
    tx: &mut PgTx,
    po_no: &str,
    for_update: bool,
) -> Result<Option<PurchaseOrderRecord>, AppError> {
    let sql = format!(
        "SELECT {PO_COLUMNS} FROM purchase_orders p WHERE p.po_no = $1{}",
        if for_update { " FOR UPDATE" } else { "" }
    );
    let row = sqlx::query(&sql)
        .bind(po_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut record = map_po_header(&row)?;
    let mut items = load_po_items(tx, &[record.id]).await?;
    record.items = items.remove(&record.id).unwrap_or_default();
    Ok(Some(record))
}

async fn find_receipt(
    tx: &mut PgTx,
    receipt_no: &str,
    for_update: bool,
) -> Result<Option<PurchaseReceiptRecord>, AppError> {
    let sql = format!(
        "SELECT {RECEIPT_COLUMNS} FROM purchase_receipts r \
         JOIN purchase_orders p ON p.id = r.po_id WHERE r.receipt_no = $1{}",
        if for_update { " FOR UPDATE OF r" } else { "" }
    );
    let row = sqlx::query(&sql)
        .bind(receipt_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut record = map_receipt_header(&row)?;
    let mut items = load_receipt_items(tx, &[record.id]).await?;
    record.items = items.remove(&record.id).unwrap_or_default();
    Ok(Some(record))
}

async fn find_return(
    tx: &mut PgTx,
    return_no: &str,
    for_update: bool,
) -> Result<Option<PurchaseReturnRecord>, AppError> {
    let sql = format!(
        "SELECT {RETURN_COLUMNS} FROM purchase_returns t \
         JOIN purchase_receipts r ON r.id = t.receipt_id WHERE t.return_no = $1{}",
        if for_update { " FOR UPDATE OF t" } else { "" }
    );
    let row = sqlx::query(&sql)
        .bind(return_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut record = map_return_header(&row)?;
    let mut items = load_return_items(tx, &[record.id]).await?;
    record.items = items.remove(&record.id).unwrap_or_default();
    Ok(Some(record))
}

impl PurchaseRepository for PgPurchases {
    // ------------------------------------------------------------ 供应商
    fn list_suppliers<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SupplierListFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE ($1::text IS NULL OR status = $1)
               AND ($2::text IS NULL OR code ILIKE '%' || $2 || '%' OR name ILIKE '%' || $2 || '%')
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM suppliers{where_sql}"))
                    .bind(filter.status.as_deref())
                    .bind(filter.keyword.as_deref())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {SUPPLIER_COLUMNS} FROM suppliers{where_sql} ORDER BY id LIMIT $3 OFFSET $4"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.keyword.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(map_supplier)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn insert_supplier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSupplier<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inserted = sqlx::query(
                r#"
                INSERT INTO suppliers (code, name, contact_name, phone, address, note)
                VALUES ($1, $2, $3, $4, $5, $6)
                RETURNING id
                "#,
            )
            .bind(input.code)
            .bind(input.name)
            .bind(input.contact_name)
            .bind(input.phone)
            .bind(input.address)
            .bind(input.note)
            .fetch_one(&mut **tx)
            .await;
            match inserted {
                Ok(row) => Ok(row.try_get("id").map_err(map_sqlx_error)?),
                // 编码唯一：不把约束名泄露给前端，按字段级 422 返回。
                Err(err) if is_unique_violation(&err) => {
                    Err(AppError::Validation(vec![FieldError::new(
                        "code",
                        "供应商编码已存在",
                    )]))
                }
                Err(err) => Err(map_sqlx_error(err)),
            }
        })
    }

    fn find_supplier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {SUPPLIER_COLUMNS} FROM suppliers WHERE id = $1"
            ))
            .bind(supplier_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_supplier).transpose()
        })
    }

    fn lock_supplier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {SUPPLIER_COLUMNS} FROM suppliers WHERE id = $1 FOR UPDATE"
            ))
            .bind(supplier_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_supplier).transpose()
        })
    }

    fn lock_supplier_shared<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {SUPPLIER_COLUMNS} FROM suppliers WHERE id = $1 FOR SHARE"
            ))
            .bind(supplier_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_supplier).transpose()
        })
    }

    fn update_supplier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        input: &'a SupplierUpdate<'a>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE suppliers
                   SET name = $2, contact_name = $3, phone = $4, address = $5, note = $6,
                       updated_at = now(), version = version + 1
                 WHERE id = $1
                "#,
            )
            .bind(supplier_id)
            .bind(input.name)
            .bind(input.contact_name)
            .bind(input.phone)
            .bind(input.address)
            .bind(input.note)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn set_supplier_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        from: &'a str,
        to: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE suppliers
                   SET status = $3, updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = $2
                "#,
            )
            .bind(supplier_id)
            .bind(from)
            .bind(to)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn list_supplier_ledger<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SupplierLedgerFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierLedgerEntryRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE supplier_id = $1
               AND ($2::date IS NULL OR entry_date >= $2)
               AND ($3::date IS NULL OR entry_date <= $3)
               AND ($4::date IS NULL OR entry_date >= $4)
            "#;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM supplier_ledger_entries{where_sql}"
            ))
            .bind(filter.supplier_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_after_date)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                r#"
                SELECT id, entry_date, kind, amount_cent, source_type, source_id, source_no, note
                  FROM supplier_ledger_entries{where_sql}
                 ORDER BY entry_date, id
                 LIMIT $5 OFFSET $6
                "#
            ))
            .bind(filter.supplier_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_after_date)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    Ok(SupplierLedgerEntryRecord {
                        id: row.try_get("id").map_err(map_sqlx_error)?,
                        entry_date: row.try_get("entry_date").map_err(map_sqlx_error)?,
                        kind: row.try_get("kind").map_err(map_sqlx_error)?,
                        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                        source_type: row.try_get("source_type").map_err(map_sqlx_error)?,
                        source_id: row.try_get("source_id").map_err(map_sqlx_error)?,
                        source_no: row.try_get("source_no").map_err(map_sqlx_error)?,
                        note: row.try_get("note").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn list_supplier_reconciliation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SupplierReconciliationFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierReconciliationRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = " WHERE ($1::bigint IS NULL OR supplier_id = $1)";
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM v_supplier_balance{where_sql}"
            ))
            .bind(filter.supplier_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                r#"
                SELECT supplier_id, code, name, balance_cent, receipt_cent, return_cent,
                       payment_cent, supplier_refund_cent
                  FROM v_supplier_balance{where_sql}
                 ORDER BY supplier_id
                 LIMIT $2 OFFSET $3
                "#
            ))
            .bind(filter.supplier_id)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    Ok(SupplierReconciliationRow {
                        supplier_id: row.try_get("supplier_id").map_err(map_sqlx_error)?,
                        code: row.try_get("code").map_err(map_sqlx_error)?,
                        name: row.try_get("name").map_err(map_sqlx_error)?,
                        balance_cent: row.try_get("balance_cent").map_err(map_sqlx_error)?,
                        receipt_cent: row.try_get("receipt_cent").map_err(map_sqlx_error)?,
                        return_cent: row.try_get("return_cent").map_err(map_sqlx_error)?,
                        payment_cent: row.try_get("payment_cent").map_err(map_sqlx_error)?,
                        supplier_refund_cent: row
                            .try_get("supplier_refund_cent")
                            .map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn supplier_period_totals<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<SupplierPeriodTotals, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT
                  COALESCE(SUM(amount_cent) FILTER (WHERE entry_date < $2), 0)::bigint
                    AS opening_balance_cent,
                  COALESCE(SUM(amount_cent) FILTER (
                    WHERE entry_date >= $2 AND entry_date <= $3 AND kind = 'receipt'), 0)::bigint
                    AS receipt_cent,
                  COALESCE(-SUM(amount_cent) FILTER (
                    WHERE entry_date >= $2 AND entry_date <= $3 AND kind = 'return'), 0)::bigint
                    AS return_cent,
                  COALESCE(-SUM(amount_cent) FILTER (
                    WHERE entry_date >= $2 AND entry_date <= $3 AND kind = 'payment'), 0)::bigint
                    AS payment_cent,
                  COALESCE(SUM(amount_cent) FILTER (
                    WHERE entry_date >= $2 AND entry_date <= $3 AND kind = 'supplier_refund'), 0)::bigint
                    AS supplier_refund_cent,
                  COALESCE(SUM(amount_cent) FILTER (
                    WHERE entry_date >= $2 AND entry_date <= $3
                      AND kind IN ('opening','adjustment')), 0)::bigint
                    AS adjustment_cent,
                  COALESCE(SUM(amount_cent) FILTER (WHERE entry_date <= $3), 0)::bigint
                    AS ledger_closing_cent
                  FROM supplier_ledger_entries
                 WHERE supplier_id = $1
                "#,
            )
            .bind(supplier_id)
            .bind(period_start)
            .bind(period_end)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let opening_balance_cent: i64 = row
                .try_get("opening_balance_cent")
                .map_err(map_sqlx_error)?;
            let receipt_cent: i64 = row.try_get("receipt_cent").map_err(map_sqlx_error)?;
            let return_cent: i64 = row.try_get("return_cent").map_err(map_sqlx_error)?;
            let payment_cent: i64 = row.try_get("payment_cent").map_err(map_sqlx_error)?;
            let supplier_refund_cent: i64 = row
                .try_get("supplier_refund_cent")
                .map_err(map_sqlx_error)?;
            let adjustment_cent: i64 = row.try_get("adjustment_cent").map_err(map_sqlx_error)?;
            let ledger_closing_cent: i64 =
                row.try_get("ledger_closing_cent").map_err(map_sqlx_error)?;

            Ok(SupplierPeriodTotals {
                opening_balance_cent,
                receipt_cent,
                return_cent,
                payment_cent,
                supplier_refund_cent,
                adjustment_cent,
                closing_balance_cent: opening_balance_cent + receipt_cent
                    - return_cent
                    - payment_cent
                    + supplier_refund_cent
                    + adjustment_cent,
                ledger_closing_cent,
            })
        })
    }

    // ------------------------------------------------------------ 采购单
    fn list_purchase_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PurchaseDocFilter,
    ) -> BoxFuture<'a, Result<(Vec<PurchaseOrderRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM purchase_orders p{PO_WHERE}"))
                    .bind(filter.supplier_id)
                    .bind(filter.warehouse_id)
                    .bind(filter.status.as_deref())
                    .bind(filter.parent_id)
                    .bind(filter.date_from)
                    .bind(filter.date_to)
                    .bind(filter.scope_warehouse_ids.as_deref())
                    .bind(filter.scope_after_date)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {PO_COLUMNS} FROM purchase_orders p{PO_WHERE} \
                 ORDER BY p.business_date DESC, p.id DESC LIMIT $9 OFFSET $10"
            ))
            .bind(filter.supplier_id)
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.parent_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.scope_after_date)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(map_po_header)
                .collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<i64> = items.iter().map(|record| record.id).collect();
            let mut grouped = load_po_items(tx, &ids).await?;
            for record in &mut items {
                record.items = grouped.remove(&record.id).unwrap_or_default();
            }
            Ok((items, total))
        })
    }

    fn insert_purchase_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPurchaseOrder<'a>,
        items: &'a [NewPurchaseOrderItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total_amount_cent: i64 = items.iter().map(|item| item.amount_cent).sum();
            let row = sqlx::query(
                r#"
                INSERT INTO purchase_orders
                  (po_no, supplier_id, warehouse_id, business_date, operator_id, status,
                   total_amount_cent, remark)
                VALUES ($1, $2, $3, $4, $5, 'draft', $6, $7)
                RETURNING id
                "#,
            )
            .bind(input.po_no)
            .bind(input.supplier_id)
            .bind(input.warehouse_id)
            .bind(input.business_date)
            .bind(input.operator_id)
            .bind(total_amount_cent)
            .bind(input.remark)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let po_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;

            for item in items {
                sqlx::query(
                    r#"
                    INSERT INTO purchase_order_items
                      (po_id, line_no, sku_id, sku_unit_id, qty_ordered, factor_snapshot,
                       qty_base_ordered, unit_price_cent, amount_cent)
                    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                    "#,
                )
                .bind(po_id)
                .bind(item.line_no)
                .bind(item.sku_id)
                .bind(item.sku_unit_id)
                .bind(item.qty_ordered)
                .bind(item.factor_snapshot)
                .bind(item.qty_base_ordered)
                .bind(item.unit_price_cent)
                .bind(item.amount_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(po_id)
        })
    }

    fn find_purchase_order_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseOrderRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let Some(mut record) = find_po(tx, po_no, false).await? else {
                return Ok(None);
            };
            record.receipts = load_po_receipts(tx, record.id).await?;
            Ok(Some(record))
        })
    }

    fn lock_purchase_order_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseOrderRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_po(tx, po_no, true).await
        })
    }

    fn lock_purchase_order_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseOrderItemRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT id, line_no, sku_id, sku_unit_id, qty_ordered, factor_snapshot,
                       qty_base_ordered, unit_price_cent, amount_cent, qty_received_base,
                       qty_closed_base
                  FROM purchase_order_items
                 WHERE po_id = $1
                 ORDER BY id
                 FOR UPDATE
                "#,
            )
            .bind(po_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_po_item).collect()
        })
    }

    fn mark_purchase_order_submitted<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_orders
                   SET status = 'submitted', updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(po_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn mark_purchase_order_closed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
        reason: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_orders
                   SET status = 'closed', close_reason = $2, closed_at = $3,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('submitted','partially_received')
                "#,
            )
            .bind(po_id)
            .bind(reason)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn mark_purchase_order_cancelled<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_orders
                   SET status = 'cancelled', cancelled_at = $2,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('draft','submitted')
                "#,
            )
            .bind(po_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn set_purchase_order_receipt_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
        next: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_orders
                   SET status = $2, updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('submitted','partially_received')
                "#,
            )
            .bind(po_id)
            .bind(next)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn receive_purchase_order_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_item_id: i64,
        qty_base: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_order_items
                   SET qty_received_base = qty_received_base + $2
                 WHERE id = $1
                   AND qty_received_base + qty_closed_base + $2 <= qty_base_ordered
                "#,
            )
            .bind(po_item_id)
            .bind(qty_base)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn close_purchase_order_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_order_items
                   SET qty_closed_base = qty_base_ordered - qty_received_base - qty_closed_base
                 WHERE po_id = $1
                   AND qty_base_ordered - qty_received_base - qty_closed_base > 0
                "#,
            )
            .bind(po_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() as i64)
        })
    }

    fn count_purchase_receipts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM purchase_receipts WHERE po_id = $1")
                    .bind(po_id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(count)
        })
    }

    fn purchase_order_receipt_summaries<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        po_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseReceiptSummary>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_po_receipts(tx, po_id).await
        })
    }

    // ------------------------------------------------------------ 入库单
    fn list_purchase_receipts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PurchaseDocFilter,
    ) -> BoxFuture<'a, Result<(Vec<PurchaseReceiptRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM purchase_receipts r{RECEIPT_WHERE}"
            ))
            .bind(filter.supplier_id)
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.parent_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.scope_after_date)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {RECEIPT_COLUMNS} FROM purchase_receipts r \
                 JOIN purchase_orders p ON p.id = r.po_id{RECEIPT_WHERE} \
                 ORDER BY r.business_date DESC, r.id DESC LIMIT $9 OFFSET $10"
            ))
            .bind(filter.supplier_id)
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.parent_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.scope_after_date)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(map_receipt_header)
                .collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<i64> = items.iter().map(|record| record.id).collect();
            let mut grouped = load_receipt_items(tx, &ids).await?;
            for record in &mut items {
                record.items = grouped.remove(&record.id).unwrap_or_default();
            }
            Ok((items, total))
        })
    }

    fn insert_purchase_receipt<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPurchaseReceipt<'a>,
        items: &'a [NewPurchaseReceiptItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO purchase_receipts
                  (receipt_no, po_id, supplier_id, warehouse_id, business_date, status,
                   total_qty_base, total_amount_cent, operator_id, remark)
                VALUES ($1, $2, $3, $4, $5, 'draft', $6, $7, $8, $9)
                RETURNING id
                "#,
            )
            .bind(input.receipt_no)
            .bind(input.po_id)
            .bind(input.supplier_id)
            .bind(input.warehouse_id)
            .bind(input.business_date)
            .bind(input.total_qty_base)
            .bind(input.total_amount_cent)
            .bind(input.operator_id)
            .bind(input.remark)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let receipt_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;

            for item in items {
                sqlx::query(
                    r#"
                    INSERT INTO purchase_receipt_items
                      (receipt_id, po_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
                    VALUES ($1, $2, $3, $4, $5, $6)
                    "#,
                )
                .bind(receipt_id)
                .bind(item.po_item_id)
                .bind(item.sku_id)
                .bind(item.qty_base)
                .bind(item.unit_price_cent)
                .bind(item.amount_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(receipt_id)
        })
    }

    fn find_purchase_receipt_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReceiptRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_receipt(tx, receipt_no, false).await
        })
    }

    fn lock_purchase_receipt_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReceiptRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_receipt(tx, receipt_no, true).await
        })
    }

    fn lock_purchase_receipt_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_item_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<PurchaseReceiptItemRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if receipt_item_ids.is_empty() {
                return Ok(Vec::new());
            }
            let rows = sqlx::query(
                r#"
                SELECT id, po_item_id, sku_id, qty_base, unit_price_cent, amount_cent,
                       qty_returned_base
                  FROM purchase_receipt_items
                 WHERE id = ANY($1)
                 ORDER BY id
                 FOR UPDATE
                "#,
            )
            .bind(receipt_item_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_receipt_item).collect()
        })
    }

    fn mark_purchase_receipt_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_receipts
                   SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(receipt_id)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    // ------------------------------------------------------------ 退货单
    fn list_purchase_returns<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PurchaseDocFilter,
    ) -> BoxFuture<'a, Result<(Vec<PurchaseReturnRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM purchase_returns t{RETURN_WHERE}"
            ))
            .bind(filter.supplier_id)
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.parent_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.scope_after_date)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {RETURN_COLUMNS} FROM purchase_returns t \
                 JOIN purchase_receipts r ON r.id = t.receipt_id{RETURN_WHERE} \
                 ORDER BY t.business_date DESC, t.id DESC LIMIT $9 OFFSET $10"
            ))
            .bind(filter.supplier_id)
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.parent_id)
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.scope_after_date)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(map_return_header)
                .collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<i64> = items.iter().map(|record| record.id).collect();
            let mut grouped = load_return_items(tx, &ids).await?;
            for record in &mut items {
                record.items = grouped.remove(&record.id).unwrap_or_default();
            }
            Ok((items, total))
        })
    }

    fn insert_purchase_return<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPurchaseReturn<'a>,
        items: &'a [NewPurchaseReturnItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO purchase_returns
                  (return_no, receipt_id, supplier_id, warehouse_id, business_date, status,
                   total_qty_base, total_amount_cent, reason, evidence_file_id, operator_id)
                VALUES ($1, $2, $3, $4, $5, 'draft', $6, $7, $8, $9, $10)
                RETURNING id
                "#,
            )
            .bind(input.return_no)
            .bind(input.receipt_id)
            .bind(input.supplier_id)
            .bind(input.warehouse_id)
            .bind(input.business_date)
            .bind(input.total_qty_base)
            .bind(input.total_amount_cent)
            .bind(input.reason)
            .bind(input.evidence_file_id)
            .bind(input.operator_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let return_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;

            for item in items {
                sqlx::query(
                    r#"
                    INSERT INTO purchase_return_items
                      (return_id, receipt_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
                    VALUES ($1, $2, $3, $4, $5, $6)
                    "#,
                )
                .bind(return_id)
                .bind(item.receipt_item_id)
                .bind(item.sku_id)
                .bind(item.qty_base)
                .bind(item.unit_price_cent)
                .bind(item.amount_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(return_id)
        })
    }

    fn find_purchase_return_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        return_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReturnRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_return(tx, return_no, false).await
        })
    }

    fn lock_purchase_return_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        return_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReturnRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_return(tx, return_no, true).await
        })
    }

    fn add_receipt_item_returned<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_item_id: i64,
        qty_base: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_receipt_items
                   SET qty_returned_base = qty_returned_base + $2
                 WHERE id = $1 AND qty_returned_base + $2 <= qty_base
                "#,
            )
            .bind(receipt_item_id)
            .bind(qty_base)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn set_purchase_return_item_cost<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        return_item_id: i64,
        cost_value: Decimal,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated =
                sqlx::query("UPDATE purchase_return_items SET cost_value = $2 WHERE id = $1")
                    .bind(return_item_id)
                    .bind(cost_value)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn mark_purchase_return_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        return_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
        total_cost_value: Decimal,
        price_diff_cent: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE purchase_returns
                   SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                       total_cost_value = $4, price_diff_cent = $5,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(return_id)
            .bind(confirmed_by)
            .bind(now)
            .bind(total_cost_value)
            .bind(price_diff_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    // ------------------------------------------------------------ 付款 / 收回退款
    fn list_supplier_payments<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SupplierPaymentFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierPaymentRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE ($1::bigint IS NULL OR supplier_id = $1)
               AND ($2::text IS NULL OR kind = $2)
               AND ($3::text IS NULL OR status = $3)
               AND ($4::date IS NULL OR business_date >= $4)
               AND ($5::date IS NULL OR business_date <= $5)
               AND ($6::date IS NULL OR business_date >= $6)
            "#;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM supplier_payments{where_sql}"
            ))
            .bind(filter.supplier_id)
            .bind(filter.kind.as_deref())
            .bind(filter.status.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_after_date)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS} FROM supplier_payments{where_sql} \
                 ORDER BY business_date DESC, id DESC LIMIT $7 OFFSET $8"
            ))
            .bind(filter.supplier_id)
            .bind(filter.kind.as_deref())
            .bind(filter.status.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_after_date)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(map_payment)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn insert_supplier_payment<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSupplierPayment<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO supplier_payments
                  (payment_no, supplier_id, kind, amount_cent, business_date, method,
                   voucher_file_id, status, operator_id, note)
                VALUES ($1, $2, $3, $4, $5, $6, $7, 'draft', $8, $9)
                RETURNING id
                "#,
            )
            .bind(input.payment_no)
            .bind(input.supplier_id)
            .bind(input.kind)
            .bind(input.amount_cent)
            .bind(input.business_date)
            .bind(input.method)
            .bind(input.voucher_file_id)
            .bind(input.operator_id)
            .bind(input.note)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }

    fn find_supplier_payment_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<SupplierPaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS} FROM supplier_payments WHERE payment_no = $1"
            ))
            .bind(payment_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_payment).transpose()
        })
    }

    fn lock_supplier_payment_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<SupplierPaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS} FROM supplier_payments WHERE payment_no = $1 FOR UPDATE"
            ))
            .bind(payment_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_payment).transpose()
        })
    }

    fn mark_supplier_payment_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE supplier_payments
                   SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(payment_id)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    // ------------------------------------------------------------ 往来与状态流水
    fn insert_ledger_entry<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewLedgerEntry<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO supplier_ledger_entries
                  (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no,
                   note, created_by)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                RETURNING id
                "#,
            )
            .bind(input.supplier_id)
            .bind(input.entry_date)
            .bind(input.kind)
            .bind(input.amount_cent)
            .bind(input.source_type)
            .bind(input.source_id)
            .bind(input.source_no)
            .bind(input.note)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }

    fn insert_doc_status_log<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewDocStatusLog<'a>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                INSERT INTO doc_status_logs
                  (doc_type, doc_id, from_status, to_status, event, operator_id, reason, request_id)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                "#,
            )
            .bind(input.doc_type)
            .bind(input.doc_id)
            .bind(input.from_status)
            .bind(input.to_status)
            .bind(input.event)
            .bind(input.operator_id)
            .bind(input.reason)
            .bind(input.request_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    // ------------------------------------------------------------ 期间对账单
    fn list_supplier_settlements<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SupplierSettlementFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierSettlementRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE ($1::bigint IS NULL OR supplier_id = $1)
               AND ($2::text IS NULL OR status = $2)
            "#;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM supplier_settlements{where_sql}"
            ))
            .bind(filter.supplier_id)
            .bind(filter.status.as_deref())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {SETTLEMENT_COLUMNS} FROM supplier_settlements{where_sql} \
                 ORDER BY period_end DESC, id DESC LIMIT $3 OFFSET $4"
            ))
            .bind(filter.supplier_id)
            .bind(filter.status.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(map_settlement)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn insert_supplier_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSupplierSettlement,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO supplier_settlements
                  (supplier_id, period_start, period_end, status, opening_balance_cent,
                   receipt_cent, return_cent, payment_cent, supplier_refund_cent,
                   adjustment_cent, closing_balance_cent, created_by)
                VALUES ($1, $2, $3, 'draft', $4, $5, $6, $7, $8, $9, $10, $11)
                RETURNING id
                "#,
            )
            .bind(input.supplier_id)
            .bind(input.period_start)
            .bind(input.period_end)
            .bind(input.opening_balance_cent)
            .bind(input.receipt_cent)
            .bind(input.return_cent)
            .bind(input.payment_cent)
            .bind(input.supplier_refund_cent)
            .bind(input.adjustment_cent)
            .bind(input.closing_balance_cent)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }

    fn find_supplier_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {SETTLEMENT_COLUMNS} FROM supplier_settlements WHERE id = $1"
            ))
            .bind(settlement_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_settlement).transpose()
        })
    }

    fn lock_supplier_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {SETTLEMENT_COLUMNS} FROM supplier_settlements WHERE id = $1 FOR UPDATE"
            ))
            .bind(settlement_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_settlement).transpose()
        })
    }

    fn has_overlapping_supplier_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let overlap: bool = sqlx::query_scalar(
                r#"
                SELECT EXISTS (
                  SELECT 1 FROM supplier_settlements
                   WHERE supplier_id = $1 AND period_start <= $3 AND period_end >= $2
                )
                "#,
            )
            .bind(supplier_id)
            .bind(period_start)
            .bind(period_end)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(overlap)
        })
    }

    fn mark_supplier_settlement_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE supplier_settlements
                   SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3, updated_at = now()
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(settlement_id)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    // ------------------------------------------------------------ 封账 / 作废 / 付款提示
    fn find_frozen_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        entry_date: NaiveDate,
    ) -> BoxFuture<'a, Result<Option<SupplierSettlementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 封账判定只读、不加锁：写往来的事务在单据锁内已串行化，这里只判「该业务日是否已被确认冻结」。
            let row = sqlx::query(&format!(
                "SELECT {SETTLEMENT_COLUMNS} FROM supplier_settlements \
                 WHERE supplier_id = $1 AND status = 'confirmed' \
                   AND period_start <= $2 AND period_end >= $2 \
                 ORDER BY id LIMIT 1"
            ))
            .bind(supplier_id)
            .bind(entry_date)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_settlement).transpose()
        })
    }

    fn delete_supplier_settlement<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        settlement_id: i64,
        expected_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let deleted =
                sqlx::query("DELETE FROM supplier_settlements WHERE id = $1 AND status = $2")
                    .bind(settlement_id)
                    .bind(expected_status)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(deleted.rows_affected() == 1)
        })
    }

    fn count_confirmed_payments_in_period<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM supplier_payments
                  WHERE supplier_id = $1 AND status = 'confirmed'
                    AND business_date >= $2 AND business_date <= $3",
            )
            .bind(supplier_id)
            .bind(period_start)
            .bind(period_end)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(count)
        })
    }

    fn supplier_balance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let balance: i64 = sqlx::query_scalar(
                "SELECT COALESCE(SUM(amount_cent), 0)::bigint FROM supplier_ledger_entries
                  WHERE supplier_id = $1",
            )
            .bind(supplier_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(balance)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn has_duplicate_confirmed_payment<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        supplier_id: i64,
        kind: &'a str,
        amount_cent: i64,
        business_date: NaiveDate,
        method: &'a str,
        exclude_payment_id: Option<i64>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let duplicated: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                   SELECT 1 FROM supplier_payments
                    WHERE supplier_id = $1 AND kind = $2 AND amount_cent = $3
                      AND business_date = $4 AND method = $5 AND status = 'confirmed'
                      AND ($6::bigint IS NULL OR id <> $6)
                 )",
            )
            .bind(supplier_id)
            .bind(kind)
            .bind(amount_cent)
            .bind(business_date)
            .bind(method)
            .bind(exclude_payment_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(duplicated)
        })
    }

    // ------------------------------------------------------------ 资金事务写入（L10）
    fn mark_supplier_payment_confirmed_in_funds<'a>(
        &'a self,
        tx: &'a mut FundsTx,
        payment_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx.handle())?;
            let updated = sqlx::query(
                r#"
                UPDATE supplier_payments
                   SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(payment_id)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn insert_ledger_entry_in_funds<'a>(
        &'a self,
        tx: &'a mut FundsTx,
        input: &'a NewLedgerEntry<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx.handle())?;
            let row = sqlx::query(
                r#"
                INSERT INTO supplier_ledger_entries
                  (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no,
                   note, created_by)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                RETURNING id
                "#,
            )
            .bind(input.supplier_id)
            .bind(input.entry_date)
            .bind(input.kind)
            .bind(input.amount_cent)
            .bind(input.source_type)
            .bind(input.source_id)
            .bind(input.source_no)
            .bind(input.note)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }
}
