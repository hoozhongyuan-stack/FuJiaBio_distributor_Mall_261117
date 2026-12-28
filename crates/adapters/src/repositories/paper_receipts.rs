//! 纸质回单仓库（PostgreSQL，M3-10）。
//!
//! - 打印确认时按 active 版本页数幂等生成财务联/回单联应交行（客户联不计应交，
//!   `UNIQUE (note_id, copy_kind, page_no)` 兜底）；
//! - 逐页登记交回：仅 `pending → received`，不覆盖已收到的 `received_at`；
//! - 聚合列表按送货单一行：应交页数只看当前 `active` 版本，缺联清单按两联逐页计算；
//! - 本层不取号、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::{
    MissingReceiptPage, PaperReceiptDetail, PaperReceiptFilter, PaperReceiptList,
    PaperReceiptPageRecord, PaperReceiptRepository, PaperReceiptSummaryRecord,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 纸质回单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgPaperReceipts;

impl PaperReceiptRepository for PgPaperReceipts {
    fn generate<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_version_id: i64,
        page_total: i32,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                INSERT INTO paper_receipts (note_id, note_version_id, copy_kind, page_no, status)
                SELECT v.note_id, v.id, k.copy_kind, g.page_no, 'pending'
                  FROM delivery_note_versions v
                 CROSS JOIN (VALUES ('finance'), ('returned')) AS k(copy_kind)
                 CROSS JOIN LATERAL generate_series(1, $2::int) AS g(page_no)
                 WHERE v.id = $1 AND v.status = 'active'
                ON CONFLICT (note_id, copy_kind, page_no) DO UPDATE
                  SET note_version_id = EXCLUDED.note_version_id,
                      status = 'pending',
                      received_by = NULL,
                      received_at = NULL,
                      archived_location = NULL,
                      remark = NULL
                WHERE paper_receipts.note_version_id IS DISTINCT FROM EXCLUDED.note_version_id
                  AND paper_receipts.status <> 'received'
                "#,
            )
            .bind(note_version_id)
            .bind(page_total)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn find_receipt<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_id: i64,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptPageRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT r.id, n.note_no, r.note_version_id, r.copy_kind, r.page_no,
                       r.status, r.received_at, r.archived_location, r.remark
                  FROM paper_receipts r
                  JOIN delivery_notes n ON n.id = r.note_id
                 WHERE r.id = $1
                "#,
            )
            .bind(receipt_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| page_record(&row)).transpose()
        })
    }

    fn receive<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_id: i64,
        received_by: i64,
        received_at: DateTime<Utc>,
        archived_location: Option<&'a str>,
        remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE paper_receipts
                   SET status = 'received',
                       received_by = $2,
                       received_at = $3,
                       archived_location = $4,
                       remark = $5
                 WHERE id = $1 AND status = 'pending'
                "#,
            )
            .bind(receipt_id)
            .bind(received_by)
            .bind(received_at)
            .bind(archived_location)
            .bind(remark)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn list_summaries<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PaperReceiptFilter,
    ) -> BoxFuture<'a, Result<PaperReceiptList, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let status = filter.status.as_deref();
            let courier_id = filter.courier_id;
            let note_no = filter.note_no.as_deref();
            let scope_warehouse_ids = filter.scope_warehouse_ids.clone();
            let scope_owner_salesperson = filter.scope_owner_salesperson;
            let scope_placed_after = filter.scope_placed_after;
            let page = filter.page.max(1);
            let page_size = filter.page_size.max(1);
            let offset = b2b_core::pagination::page_offset(page, page_size);

            let total: i64 = sqlx::query_scalar(&format!(
                "{SUMMARY_CTE}
                 SELECT count(*) FROM enriched e
                  WHERE ($1::text IS NULL OR e.status = $1)
                    AND ($2::bigint IS NULL OR e.courier_id = $2)
                    AND ($3::text IS NULL OR e.note_no = $3)
                    AND ($4::bigint[] IS NULL OR e.warehouse_id = ANY($4))
                    AND ($5::bigint IS NULL OR e.customer_salesperson_id = $5)
                    AND ($6::timestamptz IS NULL OR e.placed_at >= $6)"
            ))
            .bind(status)
            .bind(courier_id)
            .bind(note_no)
            .bind(scope_warehouse_ids.clone())
            .bind(scope_owner_salesperson)
            .bind(scope_placed_after)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "{SUMMARY_CTE}
                 SELECT e.note_no, e.order_no, e.courier_name, e.signed_at,
                        e.expected_pages, e.finance_received_pages, e.returned_received_pages,
                        e.missing, e.receivable_cent, e.confirmed_cent, e.status,
                        e.receipt_ids,
                        e.warehouse_id, e.customer_salesperson_id,
                        e.order_salesperson_id, e.placed_at
                   FROM enriched e
                  WHERE ($1::text IS NULL OR e.status = $1)
                    AND ($2::bigint IS NULL OR e.courier_id = $2)
                    AND ($3::text IS NULL OR e.note_no = $3)
                    AND ($4::bigint[] IS NULL OR e.warehouse_id = ANY($4))
                    AND ($5::bigint IS NULL OR e.customer_salesperson_id = $5)
                    AND ($6::timestamptz IS NULL OR e.placed_at >= $6)
                  ORDER BY e.signed_at DESC NULLS LAST, e.note_no DESC
                  LIMIT $7 OFFSET $8"
            ))
            .bind(status)
            .bind(courier_id)
            .bind(note_no)
            .bind(scope_warehouse_ids)
            .bind(scope_owner_salesperson)
            .bind(scope_placed_after)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let items = rows
                .iter()
                .map(summary_record)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn find_summary_by_note_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptSummaryRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{SUMMARY_CTE}
                 SELECT e.note_no, e.order_no, e.courier_name, e.signed_at,
                        e.expected_pages, e.finance_received_pages, e.returned_received_pages,
                        e.missing, e.receivable_cent, e.confirmed_cent, e.status,
                        e.receipt_ids,
                        e.warehouse_id, e.customer_salesperson_id,
                        e.order_salesperson_id, e.placed_at
                   FROM enriched e
                  WHERE e.note_no = $1
                  LIMIT 1"
            ))
            .bind(note_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| summary_record(&row)).transpose()
        })
    }

    fn find_detail<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptDetail>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let summary_row = sqlx::query(&format!(
                "{SUMMARY_CTE}
                 SELECT e.note_no, e.order_no, e.courier_name, e.signed_at,
                        e.expected_pages, e.finance_received_pages, e.returned_received_pages,
                        e.missing, e.receivable_cent, e.confirmed_cent, e.status,
                        e.receipt_ids,
                        e.warehouse_id, e.customer_salesperson_id,
                        e.order_salesperson_id, e.placed_at
                   FROM enriched e
                  WHERE e.note_no = $1
                  LIMIT 1"
            ))
            .bind(note_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(summary_row) = summary_row else {
                return Ok(None);
            };
            let summary = summary_record(&summary_row)?;

            let rows = sqlx::query(
                r#"
                SELECT r.id, n.note_no, r.note_version_id, r.copy_kind, r.page_no,
                       r.status, r.received_at, r.archived_location, r.remark
                  FROM paper_receipts r
                  JOIN delivery_notes n ON n.id = r.note_id
                 WHERE n.note_no = $1
                 ORDER BY r.note_version_id NULLS FIRST, r.copy_kind, r.page_no, r.id
                "#,
            )
            .bind(note_no)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let pages = rows
                .iter()
                .map(page_record)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok(Some((summary, pages)))
        })
    }
}

/// 聚合公共 CTE：应交页数只按当前 active 版本；旧版/客户联不计应交。
///
/// 缺联清单口径（评审 LEO 定稿）：只有「行状态 `missing` 或应交页无对应行」才计入
/// `missing[]`；`pending` 行属于待交回，不计入缺联（与明细页同口径，避免
/// 「聚合说缺联、明细说待收」）。版本作废时旧未收行随新版本重建为 `pending`。
const SUMMARY_CTE: &str = r#"
WITH active AS (
  SELECT v.id AS version_id, v.note_id, v.page_total
    FROM delivery_note_versions v
   WHERE v.status = 'active'
),
base AS (
  SELECT n.id AS note_id, n.note_no, o.order_no, cu.company_name,
         co.name AS courier_name, t.signed_at, t.courier_id,
         o.warehouse_id, cu.salesperson_id AS customer_salesperson_id,
         o.salesperson_id AS order_salesperson_id, o.placed_at,
         COALESCE(a.version_id, 0) AS version_id,
         COALESCE(a.page_total, 0) AS expected_pages,
         COALESCE((
           SELECT count(*) FROM paper_receipts r
            WHERE r.note_id = n.id AND r.note_version_id = a.version_id
              AND r.copy_kind = 'finance' AND r.status = 'received'
         ), 0)::bigint AS finance_received_pages,
         COALESCE((
           SELECT count(*) FROM paper_receipts r
            WHERE r.note_id = n.id AND r.note_version_id = a.version_id
              AND r.copy_kind = 'returned' AND r.status = 'received'
         ), 0)::bigint AS returned_received_pages,
         COALESCE(cc.receivable_cent, 0)::bigint AS receivable_cent,
         COALESCE(cc.confirmed_cent, 0)::bigint AS confirmed_cent
    FROM delivery_notes n
    JOIN orders o ON o.id = n.order_id
    JOIN customers cu ON cu.id = o.customer_id
    LEFT JOIN delivery_tasks t ON t.order_id = o.id
    LEFT JOIN couriers co ON co.id = t.courier_id
    LEFT JOIN cash_collections cc ON cc.task_id = t.id
    LEFT JOIN active a ON a.note_id = n.id
),
flagged AS (
  SELECT b.*,
         COALESCE((
           SELECT jsonb_agg(
                    jsonb_build_object('copy_kind', k.copy_kind, 'page_no', g.page_no)
                    ORDER BY k.copy_kind, g.page_no
                  )
             FROM (VALUES ('finance'), ('returned')) AS k(copy_kind)
             CROSS JOIN LATERAL generate_series(1, b.expected_pages) AS g(page_no)
            WHERE NOT EXISTS (
              SELECT 1 FROM paper_receipts r
               WHERE r.note_id = b.note_id
                 AND r.note_version_id = b.version_id
                 AND r.copy_kind = k.copy_kind
                 AND r.page_no = g.page_no
                 AND r.status = 'received'
            )
            AND NOT EXISTS (
              SELECT 1 FROM paper_receipts r
               WHERE r.note_id = b.note_id
                 AND r.note_version_id = b.version_id
                 AND r.copy_kind = k.copy_kind
                 AND r.page_no = g.page_no
                 AND r.status = 'pending'
            )
         ), '[]'::jsonb) AS missing,
         -- P1-1：当前 active 版本里待收（status='pending'）的回单行 id 列表。
         -- 已交回（received）/缺联（missing）不重复计入；仅当存在 active 版本（version_id > 0）。
         COALESCE((
           SELECT jsonb_agg(r.id ORDER BY r.copy_kind, r.page_no)
             FROM paper_receipts r
            WHERE r.note_id = b.note_id
              AND r.note_version_id = b.version_id
              AND r.status = 'pending'
         ), '[]'::jsonb) AS receipt_ids
    FROM base b
),
enriched AS (
  SELECT f.*,
         CASE
           WHEN f.expected_pages = 0 THEN 'pending'
           WHEN f.finance_received_pages = f.expected_pages
            AND f.returned_received_pages = f.expected_pages THEN 'received'
           WHEN f.finance_received_pages + f.returned_received_pages > 0 THEN 'partial'
           WHEN jsonb_array_length(f.missing) > 0 THEN 'missing'
           ELSE 'pending'
         END AS status
    FROM flagged f
)
"#;

fn summary_record(row: &sqlx::postgres::PgRow) -> Result<PaperReceiptSummaryRecord, AppError> {
    let missing_json: serde_json::Value = row.try_get("missing").map_err(map_sqlx_error)?;
    let missing = missing_json
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(MissingReceiptPage {
                        copy_kind: item.get("copy_kind")?.as_str()?.to_owned(),
                        page_no: i32::try_from(item.get("page_no")?.as_i64()?).ok()?,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let receivable_cent: i64 = row.try_get("receivable_cent").map_err(map_sqlx_error)?;
    let confirmed_cent: i64 = row.try_get("confirmed_cent").map_err(map_sqlx_error)?;
    // P1-1：receipt_ids 为 jsonb 数组（pending 行 id）。无 active 版本时为 '[]'。
    let receipt_ids_json: serde_json::Value = row.try_get("receipt_ids").map_err(map_sqlx_error)?;
    let receipt_ids = receipt_ids_json
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_i64())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(PaperReceiptSummaryRecord {
        note_no: row.try_get("note_no").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        courier_name: row.try_get("courier_name").map_err(map_sqlx_error)?,
        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
        expected_pages: row.try_get("expected_pages").map_err(map_sqlx_error)?,
        finance_received_pages: row
            .try_get("finance_received_pages")
            .map_err(map_sqlx_error)?,
        returned_received_pages: row
            .try_get("returned_received_pages")
            .map_err(map_sqlx_error)?,
        missing,
        receivable_cent,
        confirmed_cent,
        diff_cent: receivable_cent - confirmed_cent,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        receipt_ids,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
    })
}

fn page_record(row: &sqlx::postgres::PgRow) -> Result<PaperReceiptPageRecord, AppError> {
    Ok(PaperReceiptPageRecord {
        receipt_id: row.try_get("id").map_err(map_sqlx_error)?,
        note_no: row.try_get("note_no").map_err(map_sqlx_error)?,
        note_version_id: row.try_get("note_version_id").map_err(map_sqlx_error)?,
        copy_kind: row.try_get("copy_kind").map_err(map_sqlx_error)?,
        page_no: row.try_get("page_no").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        received_at: row.try_get("received_at").map_err(map_sqlx_error)?,
        archived_location: row.try_get("archived_location").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
    })
}
