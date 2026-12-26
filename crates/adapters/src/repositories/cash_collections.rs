//! 代收交款仓库（PostgreSQL，M3-10）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `cash_collections` 的创建（签收时 `pending`）与交款累加（`pending → partial → cleared`）
//!   只由本层写入；交款更新是条件更新（`confirmed_cent + amount <= receivable_cent`）；
//! - 锁序（AGENTS.md R3）：代收行（`FOR UPDATE`）→ 配送任务（读，随 join）→ 审计（用例层）；
//! - 本层不取号、不开事务；资金事务由用例层经 `begin_funds()` 传入 `FundsTx`。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::{
    CashCollectionFilter, CashCollectionList, CashCollectionRecord, CashCollectionRepository,
    FinanceFile, FinanceTaskScope,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 代收交款仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCashCollections;

impl CashCollectionRepository for PgCashCollections {
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        receivable_cent: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                r#"
                INSERT INTO cash_collections (task_id, receivable_cent, status)
                VALUES ($1, $2, 'pending')
                RETURNING id
                "#,
            )
            .bind(task_id)
            .bind(receivable_cent)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn find_by_task_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CashCollectionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{COLLECTION_SELECT} WHERE t.task_no = $1"))
                .bind(task_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| collection_record(&row)).transpose()
        })
    }

    fn lock_by_task_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CashCollectionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3）：代收行（FOR UPDATE）→ 任务（读）。
            // 先只锁代收行，再读 join 投影，避免把可锁定行挂到聚合上。
            let locked: Option<i32> = sqlx::query_scalar(
                r#"
                SELECT 1
                  FROM cash_collections c
                  JOIN delivery_tasks t ON t.id = c.task_id
                 WHERE t.task_no = $1
                   FOR UPDATE OF c
                "#,
            )
            .bind(task_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{COLLECTION_SELECT} WHERE t.task_no = $1"))
                .bind(task_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(collection_record(&row)?))
        })
    }

    fn list_by_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<CashCollectionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "{COLLECTION_SELECT}
                  WHERE t.courier_id = $1
                  ORDER BY t.signed_at DESC NULLS LAST, c.id DESC"
            ))
            .bind(courier_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(collection_record).collect()
        })
    }

    fn find_task_scope<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<FinanceTaskScope>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT t.status, t.warehouse_id,
                       cu.salesperson_id AS customer_salesperson_id,
                       o.salesperson_id AS order_salesperson_id, o.placed_at
                  FROM delivery_tasks t
                  JOIN orders o ON o.id = t.order_id
                  JOIN customers cu ON cu.id = o.customer_id
                 WHERE t.task_no = $1
                "#,
            )
            .bind(task_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok::<_, AppError>(FinanceTaskScope {
                    status: row.try_get("status").map_err(map_sqlx_error)?,
                    warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                    customer_salesperson_id: row
                        .try_get::<Option<i64>, _>("customer_salesperson_id")
                        .map_err(map_sqlx_error)?
                        .map(IdentityId::new),
                    order_salesperson_id: row
                        .try_get::<Option<i64>, _>("order_salesperson_id")
                        .map_err(map_sqlx_error)?
                        .map(IdentityId::new),
                    placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }

    fn confirm<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        collection_id: i64,
        amount_cent: i64,
        confirmed_by: i64,
        confirmed_at: DateTime<Utc>,
        from_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE cash_collections
                   SET confirmed_cent = confirmed_cent + $2,
                       status = CASE
                                  WHEN confirmed_cent + $2 = receivable_cent THEN 'cleared'
                                  ELSE 'partial'
                                END,
                       confirmed_by = $3,
                       confirmed_at = $4
                 WHERE id = $1
                   AND status = $5
                   AND confirmed_cent + $2 <= receivable_cent
                "#,
            )
            .bind(collection_id)
            .bind(amount_cent)
            .bind(confirmed_by)
            .bind(confirmed_at)
            .bind(from_status)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn list<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a CashCollectionFilter,
    ) -> BoxFuture<'a, Result<CashCollectionList, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let status = filter.status.as_deref();
            let courier_id = filter.courier_id;
            let signed_from = filter.signed_from;
            let signed_to_exclusive = filter.signed_to_exclusive;
            let scope_warehouse_ids = filter.scope_warehouse_ids.clone();
            let scope_owner_salesperson = filter.scope_owner_salesperson;
            let scope_signed_after = filter.scope_signed_after;
            let page = filter.page.max(1);
            let page_size = filter.page_size.max(1);
            let offset = b2b_core::pagination::page_offset(page, page_size);

            let (total, outstanding_total): (i64, i64) = sqlx::query_as(
                r#"
                SELECT count(*),
                       COALESCE(SUM(c.receivable_cent - c.confirmed_cent), 0)::bigint
                  FROM cash_collections c
                  JOIN delivery_tasks t ON t.id = c.task_id
                  JOIN orders o ON o.id = t.order_id
                  JOIN customers cu ON cu.id = o.customer_id
                 WHERE ($1::text IS NULL OR c.status = $1)
                   AND ($2::bigint IS NULL OR t.courier_id = $2)
                   AND ($3::timestamptz IS NULL OR t.signed_at >= $3)
                   AND ($4::timestamptz IS NULL OR t.signed_at < $4)
                   AND ($5::bigint[] IS NULL OR t.warehouse_id = ANY($5))
                   AND ($6::bigint IS NULL OR cu.salesperson_id = $6)
                   AND ($7::timestamptz IS NULL OR t.signed_at >= $7)
                "#,
            )
            .bind(status)
            .bind(courier_id)
            .bind(signed_from)
            .bind(signed_to_exclusive)
            .bind(scope_warehouse_ids.clone())
            .bind(scope_owner_salesperson)
            .bind(scope_signed_after)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "{COLLECTION_SELECT}
                 WHERE ($1::text IS NULL OR c.status = $1)
                   AND ($2::bigint IS NULL OR t.courier_id = $2)
                   AND ($3::timestamptz IS NULL OR t.signed_at >= $3)
                   AND ($4::timestamptz IS NULL OR t.signed_at < $4)
                   AND ($5::bigint[] IS NULL OR t.warehouse_id = ANY($5))
                   AND ($6::bigint IS NULL OR cu.salesperson_id = $6)
                   AND ($7::timestamptz IS NULL OR t.signed_at >= $7)
                 ORDER BY t.signed_at DESC NULLS LAST, c.id DESC
                 LIMIT $8 OFFSET $9"
            ))
            .bind(status)
            .bind(courier_id)
            .bind(signed_from)
            .bind(signed_to_exclusive)
            .bind(scope_warehouse_ids)
            .bind(scope_owner_salesperson)
            .bind(scope_signed_after)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let items = rows
                .iter()
                .map(collection_record)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total, outstanding_total))
        })
    }

    fn find_voucher_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FinanceFile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query("SELECT id, created_by FROM files WHERE id = $1")
                .bind(file_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok::<_, AppError>(FinanceFile {
                    file_id: row.try_get("id").map_err(map_sqlx_error)?,
                    created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }
}

/// 代收交款投影（含任务/订单/配送员展示字段）。
const COLLECTION_SELECT: &str = r#"
SELECT c.id AS collection_id, t.id AS task_id, t.task_no, o.id AS order_id, o.order_no,
       o.customer_id, t.courier_id, co.name AS courier_name,
       t.signed_at, c.receivable_cent, c.confirmed_cent, c.status,
       t.warehouse_id, cu.salesperson_id AS customer_salesperson_id,
       o.salesperson_id AS order_salesperson_id
  FROM cash_collections c
  JOIN delivery_tasks t ON t.id = c.task_id
  JOIN orders o ON o.id = t.order_id
  JOIN customers cu ON cu.id = o.customer_id
  LEFT JOIN couriers co ON co.id = t.courier_id
"#;

fn collection_record(row: &sqlx::postgres::PgRow) -> Result<CashCollectionRecord, AppError> {
    Ok(CashCollectionRecord {
        collection_id: row.try_get("collection_id").map_err(map_sqlx_error)?,
        task_id: row.try_get("task_id").map_err(map_sqlx_error)?,
        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_id: row.try_get("customer_id").map_err(map_sqlx_error)?,
        courier_id: row
            .try_get::<Option<i64>, _>("courier_id")
            .map_err(map_sqlx_error)?,
        courier_name: row.try_get("courier_name").map_err(map_sqlx_error)?,
        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
        receivable_cent: row.try_get("receivable_cent").map_err(map_sqlx_error)?,
        confirmed_cent: row.try_get("confirmed_cent").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
    })
}
