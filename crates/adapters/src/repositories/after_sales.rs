//! 售后仓库（PostgreSQL，M4-02）。
//!
//! 写入主权：`after_sales` / `after_sale_items` / `after_sale_status_logs` 以及售后举证
//! 文件归属回填只由本层写入。本层不取号、不开事务，锁序由用例层保证：
//! 审核 = 订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）→ 占用聚合读 → 条件更新。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, FieldError, IdentityId, SkuId, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};

use b2b_modules::{
    AfterSaleAdminFilter, AfterSaleCustomerFilter, AfterSaleItemRecord, AfterSaleReceiveUpdate,
    AfterSaleRecord, AfterSaleRepository, NewAfterSale, OccupiedAfterSale,
};

use crate::pg::{downcast_tx, map_sqlx_error};

const AFTER_SALE_SELECT: &str = r#"
    SELECT a.id, a.after_sale_no, a.order_id, o.order_no, a.customer_id, c.company_name,
           a.kind, a.status, a.initiated_by, a.initiator_id, a.initiated_channel,
           a.is_complaint, a.description, a.reason, a.reject_reason, a.reviewed_by,
           a.reviewed_at, a.warehouse_id, a.received_by, a.received_at, a.received_mismatch,
           a.received_remark, a.invoice_check_required, a.created_at, a.cancelled_at,
           a.closed_at, a.version, o.warehouse_id AS scope_warehouse_id,
           c.salesperson_id AS customer_salesperson_id,
           o.salesperson_id AS order_salesperson_id, o.placed_at AS order_placed_at
      FROM after_sales a
      JOIN orders o ON o.id = a.order_id
      JOIN customers c ON c.id = a.customer_id
"#;

/// 售后仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgAfterSales;

impl AfterSaleRepository for PgAfterSales {
    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<AfterSaleRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{AFTER_SALE_SELECT} WHERE a.after_sale_no = $1"))
                .bind(after_sale_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            match row {
                Some(row) => {
                    let mut record = map_record(&row)?;
                    record.items = load_items(&mut *tx, record.after_sale_id).await?;
                    Ok(Some(record))
                }
                None => Ok(None),
            }
        })
    }

    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<AfterSaleRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3/M4-02）：订单（调用方已锁）→ 售后单（FOR UPDATE）。
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM after_sales WHERE after_sale_no = $1 FOR UPDATE")
                    .bind(after_sale_no)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{AFTER_SALE_SELECT} WHERE a.after_sale_no = $1"))
                .bind(after_sale_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut record = map_record(&row)?;
            record.items = load_items(&mut *tx, record.after_sale_id).await?;
            Ok(Some(record))
        })
    }

    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewAfterSale,
        actor_user_id: i64,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<AfterSaleRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let after_sale_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO after_sales
                  (after_sale_no, order_id, customer_id, kind, status, initiated_by,
                   initiator_id, initiated_channel, is_complaint, reason, description)
                VALUES ($1, $2, $3, $4, 'pending_review', $5, $6, $7, $8, $9, $10)
                RETURNING id
                "#,
            )
            .bind(&input.after_sale_no)
            .bind(input.order_id)
            .bind(input.customer_id.get())
            .bind(&input.kind)
            .bind(&input.initiated_by)
            .bind(input.initiator_id)
            .bind(&input.initiated_channel)
            .bind(input.is_complaint)
            .bind(&input.reason)
            .bind(&input.description)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for item in &input.items {
                sqlx::query(
                    r#"
                    INSERT INTO after_sale_items (after_sale_id, order_item_id, qty, refund_cent)
                    VALUES ($1, $2, $3, $4)
                    "#,
                )
                .bind(after_sale_id)
                .bind(item.order_item_id)
                .bind(item.qty)
                .bind(item.refund_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            append_status_log(
                &mut *tx,
                after_sale_id,
                None,
                "pending_review",
                "submitted",
                Some(actor_user_id),
                Some(input.reason.as_str()),
                request_id,
            )
            .await?;

            let row = sqlx::query(&format!("{AFTER_SALE_SELECT} WHERE a.id = $1"))
                .bind(after_sale_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut record = map_record(&row)?;
            record.items = load_items(&mut *tx, after_sale_id).await?;
            Ok(record)
        })
    }

    fn list_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AfterSaleCustomerFilter,
    ) -> BoxFuture<'a, Result<(Vec<AfterSaleRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let mut count: QueryBuilder<Postgres> = QueryBuilder::new(
                "SELECT count(*) FROM after_sales a JOIN orders o ON o.id = a.order_id \
                 JOIN customers c ON c.id = a.customer_id WHERE a.customer_id = ",
            );
            count.push_bind(filter.customer_id.get());
            if let Some(status) = &filter.status {
                count.push(" AND a.status = ").push_bind(status.clone());
            }
            if let Some(order_no) = &filter.order_no {
                count.push(" AND o.order_no = ").push_bind(order_no.clone());
            }
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> =
                QueryBuilder::new(format!("{AFTER_SALE_SELECT} WHERE a.customer_id = "));
            query.push_bind(filter.customer_id.get());
            if let Some(status) = &filter.status {
                query.push(" AND a.status = ").push_bind(status.clone());
            }
            if let Some(order_no) = &filter.order_no {
                query.push(" AND o.order_no = ").push_bind(order_no.clone());
            }
            let size = page_size(filter.page_size);
            query
                .push(" ORDER BY a.created_at DESC, a.id DESC LIMIT ")
                .push_bind(size)
                .push(" OFFSET ")
                .push_bind(offset(filter.page, size));
            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut records = rows.iter().map(map_record).collect::<Result<Vec<_>, _>>()?;
            for record in &mut records {
                record.items = load_items(&mut *tx, record.after_sale_id).await?;
            }
            Ok((records, total))
        })
    }

    fn list_admin<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AfterSaleAdminFilter,
    ) -> BoxFuture<'a, Result<(Vec<AfterSaleRecord>, i64), AppError>> {
        Box::pin(async move {
            if matches!(&filter.scope_warehouse_ids, Some(ids) if ids.is_empty()) {
                return Ok((Vec::new(), 0));
            }
            let tx = downcast_tx(tx)?;

            let mut count: QueryBuilder<Postgres> = QueryBuilder::new(
                "SELECT count(*) FROM after_sales a JOIN orders o ON o.id = a.order_id \
                 JOIN customers c ON c.id = a.customer_id WHERE 1 = 1",
            );
            push_admin_filters(&mut count, filter);
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> =
                QueryBuilder::new(format!("{AFTER_SALE_SELECT} WHERE 1 = 1"));
            push_admin_filters(&mut query, filter);
            let size = page_size(filter.page_size);
            query
                .push(" ORDER BY a.created_at DESC, a.id DESC LIMIT ")
                .push_bind(size)
                .push(" OFFSET ")
                .push_bind(offset(filter.page, size));
            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut records = rows.iter().map(map_record).collect::<Result<Vec<_>, _>>()?;
            for record in &mut records {
                record.items = load_items(&mut *tx, record.after_sale_id).await?;
            }
            Ok((records, total))
        })
    }

    fn occupied_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
    ) -> BoxFuture<'a, Result<Vec<OccupiedAfterSale>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT asi.order_item_id,
                       COALESCE(sum(asi.qty), 0)::bigint AS qty,
                       COALESCE(sum(asi.refund_cent), 0)::bigint AS refund_cent
                  FROM after_sales a
                  JOIN after_sale_items asi ON asi.after_sale_id = a.id
                 WHERE a.order_id = $1
                   AND a.status IN ('approved', 'awaiting_goods', 'refund_pending', 'refunding')
                 GROUP BY asi.order_item_id
                "#,
            )
            .bind(order_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(OccupiedAfterSale {
                        order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        refund_cent: row.try_get("refund_cent").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn apply_commission_reversal<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 口径（M4-06 B1 / U156，复评 B3/P2 修订）：
            // - 退货退款（return_refund）：固定提成 = 单箱提成 × 退回数量；
            //   比例提成 = round(行提成 × 退款额 ÷ 行净额)；
            // - 仅退款不退货（refund_only）：没有「退回数量」，固定与比例提成一律按
            //   退款额占行净额比例冲减（按 qty 冲会冲掉未退回货物的提成）；
            // - 行净额 ≤ 0（零净额/异常行）：明确写 0，不依赖 NULL 传播；
            // - 同一订单行累计不超过原提成（先扣本行以外已写冲减），金额全程整数分、无浮点；
            // - 按行覆盖为确定性值：重复回调/重试重算同值，不重复冲减。
            sqlx::query(
                r#"
                UPDATE after_sale_items asi
                   SET commission_reversal_cent = LEAST(
                         CASE
                           WHEN s.kind = 'refund_only' THEN
                             CASE WHEN oi.net_amount_cent > 0
                                  THEN round(
                                    (oi.commission_cent::numeric * asi.refund_cent::numeric)
                                      / oi.net_amount_cent::numeric, 0)::bigint
                                  ELSE 0 END
                           WHEN oi.commission_kind = 'fixed' THEN COALESCE(oi.commission_amount_cent, 0) * asi.qty
                           WHEN oi.commission_kind = 'ratio' THEN
                             CASE WHEN oi.net_amount_cent > 0
                                  THEN round(
                                    (oi.commission_cent::numeric * asi.refund_cent::numeric)
                                      / oi.net_amount_cent::numeric, 0)::bigint
                                  ELSE 0 END
                           ELSE 0
                         END,
                         GREATEST(oi.commission_cent - COALESCE((
                           SELECT SUM(other.commission_reversal_cent)
                             FROM after_sale_items other
                            WHERE other.order_item_id = asi.order_item_id
                              AND other.id <> asi.id
                         ), 0), 0)::bigint)
                  FROM order_items oi, after_sales s
                 WHERE asi.after_sale_id = $1
                   AND s.id = asi.after_sale_id
                   AND oi.id = asi.order_item_id
                "#,
            )
            .bind(after_sale_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT COALESCE(SUM(commission_reversal_cent), 0)::bigint
                   FROM after_sale_items WHERE after_sale_id = $1",
            )
            .bind(after_sale_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(total)
        })
    }

    fn mark_invoice_check_required<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected =
                sqlx::query("UPDATE after_sales SET invoice_check_required = true WHERE id = $1")
                    .bind(after_sale_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?
                    .rows_affected();
            Ok(affected == 1)
        })
    }

    fn transition<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
        from_status: &'a str,
        to_status: &'a str,
        event: &'a str,
        reject_reason: Option<&'a str>,
        operator_user_id: Option<i64>,
        now: DateTime<Utc>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                UPDATE after_sales
                   SET status = $3,
                       version = version + 1,
                       reject_reason = CASE WHEN $3 = 'rejected' THEN $4 ELSE reject_reason END,
                       reviewed_by = CASE WHEN $3 IN ('approved', 'awaiting_goods', 'rejected')
                                          THEN $5 ELSE reviewed_by END,
                       reviewed_at = CASE WHEN $3 IN ('approved', 'awaiting_goods', 'rejected')
                                          THEN $6 ELSE reviewed_at END,
                       cancelled_at = CASE WHEN $3 = 'cancelled' THEN $6 ELSE cancelled_at END,
                       closed_at = CASE WHEN $3 = 'closed' THEN $6 ELSE closed_at END
                 WHERE id = $1 AND status = $2
                "#,
            )
            .bind(after_sale_id)
            .bind(from_status)
            .bind(to_status)
            .bind(reject_reason)
            .bind(operator_user_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if rows == 0 {
                return Ok(false);
            }
            append_status_log(
                &mut *tx,
                after_sale_id,
                Some(from_status),
                to_status,
                event,
                operator_user_id,
                reject_reason,
                request_id,
            )
            .await?;
            Ok(true)
        })
    }

    fn receive<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        update: &'a AfterSaleReceiveUpdate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 条件迁移（R6）：只有 awaiting_goods 可收货；并发收货后到者 0 行。
            let rows = sqlx::query(
                r#"
                UPDATE after_sales
                   SET status = 'refund_pending',
                       warehouse_id = $2,
                       received_by = $3,
                       received_at = $4,
                       received_remark = $5,
                       received_mismatch = $6,
                       version = version + 1
                 WHERE id = $1 AND status = 'awaiting_goods'
                "#,
            )
            .bind(update.after_sale_id)
            .bind(update.warehouse_id)
            .bind(update.received_by)
            .bind(update.now)
            .bind(&update.received_remark)
            .bind(update.received_mismatch)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if rows == 0 {
                return Ok(false);
            }
            for item in &update.items {
                let changed = sqlx::query(
                    r#"
                    UPDATE after_sale_items
                       SET received_qty = $2,
                           restock_qty = $3,
                           damage_qty = $4,
                           restock_unit_cost = $5,
                           restock_value = $6
                     WHERE id = $1 AND after_sale_id = $7 AND order_item_id = $8
                    "#,
                )
                .bind(item.after_sale_item_id)
                .bind(item.received_qty)
                .bind(item.restock_qty)
                .bind(item.damage_qty)
                .bind(item.restock_unit_cost)
                .bind(item.restock_value)
                .bind(update.after_sale_id)
                .bind(item.order_item_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
                if changed != 1 {
                    return Err(AppError::Internal(format!(
                        "售后收货明细缺失：after_sale={} order_item={}",
                        update.after_sale_id, item.order_item_id
                    )));
                }
            }
            let reason = if update.received_remark.trim().is_empty() {
                None
            } else {
                Some(update.received_remark.trim())
            };
            append_status_log(
                &mut *tx,
                update.after_sale_id,
                Some("awaiting_goods"),
                "refund_pending",
                "received",
                Some(update.operator_user_id),
                reason,
                update.request_id.as_deref(),
            )
            .await?;
            Ok(true)
        })
    }

    fn bind_proof_files<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
        file_ids: &'a [i64],
        allowed_owner_user_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            if file_ids.is_empty() {
                return Ok(());
            }
            let tx = downcast_tx(tx)?;
            // M4-10 P1-3：原子认领——与发票/采购侧同口径的**条件更新**：
            // 只认领私有、上传人属于允许集合（本人 / acting customer / 当前会话 user，
            // 见复评 B1）、尚未被任何单据占用（或已归属本售后单）的文件。
            // 并发下两个售后单抢同一文件时，后写者 `rows_affected` 少 1 行即整体回滚（422），
            // 不会覆盖他人/其他单据已占用的附件。
            let affected = sqlx::query(
                r#"
                UPDATE files
                   SET owner_type = 'after_sale_proof', owner_id = $2
                 WHERE id = ANY($1)
                   AND visibility = 'private'
                   AND (created_by IS NULL OR created_by = ANY($3))
                   AND (owner_id IS NULL OR (owner_type = 'after_sale_proof' AND owner_id = $2))
                "#,
            )
            .bind(file_ids.to_vec())
            .bind(after_sale_id)
            .bind(allowed_owner_user_ids.to_vec())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected != file_ids.len() as u64 {
                return Err(AppError::Validation(vec![FieldError::new(
                    "proof_file_ids",
                    "售后举证文件不存在、非私有、非本人上传或已归属其他单据",
                )]));
            }
            Ok(())
        })
    }
}

fn push_admin_filters(builder: &mut QueryBuilder<'_, Postgres>, filter: &AfterSaleAdminFilter) {
    if let Some(status) = &filter.status {
        builder.push(" AND a.status = ").push_bind(status.clone());
    }
    if let Some(order_no) = &filter.order_no {
        builder
            .push(" AND o.order_no = ")
            .push_bind(order_no.clone());
    }
    if let Some(ids) = &filter.scope_warehouse_ids {
        builder
            .push(" AND o.warehouse_id = ANY(")
            .push_bind(ids.clone())
            .push(")");
    }
    if let Some(owner) = filter.owner_salesperson {
        builder.push(" AND c.salesperson_id = ").push_bind(owner);
    }
    if let Some(order_owner) = filter.order_salesperson {
        builder
            .push(" AND o.salesperson_id = ")
            .push_bind(order_owner);
    }
    if let Some(after) = filter.placed_after {
        builder.push(" AND o.placed_at >= ").push_bind(after);
    }
}

fn page_size(value: i64) -> i64 {
    if value <= 0 { 20 } else { value.min(100) }
}

fn offset(page: i64, size: i64) -> i64 {
    b2b_core::pagination::page_offset(page, size)
}

fn map_record(row: &sqlx::postgres::PgRow) -> Result<AfterSaleRecord, AppError> {
    Ok(AfterSaleRecord {
        after_sale_id: row.try_get("id").map_err(map_sqlx_error)?,
        after_sale_no: row.try_get("after_sale_no").map_err(map_sqlx_error)?,
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        company_name: row.try_get("company_name").map_err(map_sqlx_error)?,
        kind: row.try_get("kind").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        initiated_by: row.try_get("initiated_by").map_err(map_sqlx_error)?,
        initiator_id: row.try_get("initiator_id").map_err(map_sqlx_error)?,
        initiated_channel: row.try_get("initiated_channel").map_err(map_sqlx_error)?,
        is_complaint: row.try_get("is_complaint").map_err(map_sqlx_error)?,
        description: row.try_get("description").map_err(map_sqlx_error)?,
        reason: row.try_get("reason").map_err(map_sqlx_error)?,
        reject_reason: row.try_get("reject_reason").map_err(map_sqlx_error)?,
        reviewed_by: row.try_get("reviewed_by").map_err(map_sqlx_error)?,
        reviewed_at: row.try_get("reviewed_at").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        received_by: row.try_get("received_by").map_err(map_sqlx_error)?,
        received_at: row.try_get("received_at").map_err(map_sqlx_error)?,
        received_mismatch: row.try_get("received_mismatch").map_err(map_sqlx_error)?,
        received_remark: row.try_get("received_remark").map_err(map_sqlx_error)?,
        invoice_check_required: row
            .try_get("invoice_check_required")
            .map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        cancelled_at: row.try_get("cancelled_at").map_err(map_sqlx_error)?,
        closed_at: row.try_get("closed_at").map_err(map_sqlx_error)?,
        version: row.try_get("version").map_err(map_sqlx_error)?,
        items: Vec::new(),
        proof_file_ids: Vec::new(),
        scope_warehouse_id: row.try_get("scope_warehouse_id").map_err(map_sqlx_error)?,
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("order_placed_at").map_err(map_sqlx_error)?,
    })
}

async fn load_items(
    tx: &mut PgConnection,
    after_sale_id: i64,
) -> Result<Vec<AfterSaleItemRecord>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT asi.id, asi.order_item_id, oi.sku_id, oi.product_name, oi.spec_text, oi.unit_name,
               oi.factor_to_base, asi.qty, asi.refund_cent, asi.received_qty,
               asi.restock_qty, asi.damage_qty, asi.commission_reversal_cent,
               asi.restock_unit_cost::text AS restock_unit_cost,
               asi.restock_value::text AS restock_value
          FROM after_sale_items asi
          JOIN order_items oi ON oi.id = asi.order_item_id
         WHERE asi.after_sale_id = $1
         ORDER BY asi.id
        "#,
    )
    .bind(after_sale_id)
    .fetch_all(tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(AfterSaleItemRecord {
                after_sale_item_id: row.try_get("id").map_err(map_sqlx_error)?,
                order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                factor_to_base: i64::from(
                    row.try_get::<i32, _>("factor_to_base")
                        .map_err(map_sqlx_error)?,
                ),
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
                refund_cent: row.try_get("refund_cent").map_err(map_sqlx_error)?,
                received_qty: row.try_get("received_qty").map_err(map_sqlx_error)?,
                restock_qty: row.try_get("restock_qty").map_err(map_sqlx_error)?,
                damage_qty: row.try_get("damage_qty").map_err(map_sqlx_error)?,
                commission_reversal_cent: row
                    .try_get("commission_reversal_cent")
                    .map_err(map_sqlx_error)?,
                restock_unit_cost: row.try_get("restock_unit_cost").map_err(map_sqlx_error)?,
                restock_value: row.try_get("restock_value").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn append_status_log(
    tx: &mut PgConnection,
    after_sale_id: i64,
    from_status: Option<&str>,
    to_status: &str,
    event: &str,
    operator_id: Option<i64>,
    reason: Option<&str>,
    request_id: Option<&str>,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        INSERT INTO after_sale_status_logs
          (after_sale_id, from_status, to_status, event, operator_id, reason, request_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(after_sale_id)
    .bind(from_status)
    .bind(to_status)
    .bind(event)
    .bind(operator_id)
    .bind(reason)
    .bind(request_id)
    .execute(tx)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}
