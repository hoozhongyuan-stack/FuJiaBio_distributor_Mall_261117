//! 取消单仓库（PostgreSQL，M3-09 出库后取消）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `cancellations` 的创建、完成与撤销只由本层写入；状态迁移全部是条件更新（R6）；
//! - 应退明细不另存表，直接取随单退货入库单的 `return_inbound_items.qty_expected`
//!   （`ux_return_inbounds_cancel` 保证一张取消单最多一张有效入库单）；
//! - 本层不取号、不开事务，锁序由用例层保证（创建：订单 → 取消单 → 入库单；
//!   撤销：入库单 → 取消单；验收：入库单 → 订单 → … → 取消单）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, OrderId, TransactionHandle, UserId, WarehouseId};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::{
    CancellationItemRecord, CancellationRecord, CancellationRepository, NewCancellation,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 取消单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCancellations;

impl CancellationRepository for PgCancellations {
    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCancellation,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let cancellation_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO cancellations
                  (cancel_no, order_id, status, reason, collected_handling, initiated_by)
                VALUES ($1, $2, 'awaiting_return', $3, $4, $5)
                RETURNING id
                "#,
            )
            .bind(&input.cancel_no)
            .bind(input.order_id.get())
            .bind(&input.reason)
            .bind(input.collected_handling.as_deref())
            .bind(input.initiated_by.map(UserId::get))
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(cancellation_id)
        })
    }

    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancel_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{CANCELLATION_SELECT} WHERE c.cancel_no = $1"))
                .bind(cancel_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            match row {
                Some(row) => {
                    let mut record = cancellation_record(&row)?;
                    record.items = load_items(tx, record.cancellation_id).await?;
                    Ok(Some(record))
                }
                None => Ok(None),
            }
        })
    }

    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancel_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3）：撤销 = 退货入库单（FOR UPDATE）→ 取消单（FOR UPDATE）。
            // 先只锁取消单行，再读聚合视图，避免把 join 挂在 `FOR UPDATE` 上。
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM cancellations WHERE cancel_no = $1 FOR UPDATE")
                    .bind(cancel_no)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{CANCELLATION_SELECT} WHERE c.cancel_no = $1"))
                .bind(cancel_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut record = cancellation_record(&row)?;
            record.items = load_items(tx, record.cancellation_id).await?;
            Ok(Some(record))
        })
    }

    fn find_active_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{CANCELLATION_SELECT} WHERE c.order_id = $1 AND c.status <> 'cancelled' LIMIT 1"
            ))
            .bind(order_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            match row {
                Some(row) => {
                    let mut record = cancellation_record(&row)?;
                    record.items = load_items(tx, record.cancellation_id).await?;
                    Ok(Some(record))
                }
                None => Ok(None),
            }
        })
    }

    fn complete<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancellation_id: i64,
        completed_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE cancellations
                   SET status = 'completed',
                       completed_at = $2,
                       version = version + 1
                 WHERE id = $1 AND status = 'awaiting_return'
                "#,
            )
            .bind(cancellation_id)
            .bind(completed_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn cancel<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancellation_id: i64,
        withdrawn_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE cancellations
                   SET status = 'cancelled',
                       withdrawn_at = $2,
                       version = version + 1
                 WHERE id = $1 AND status = 'awaiting_return'
                "#,
            )
            .bind(cancellation_id)
            .bind(withdrawn_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }
}

/// 取消单投影（含订单归属与随单退货入库单号）。
const CANCELLATION_SELECT: &str = r#"
SELECT c.id AS cancellation_id, c.cancel_no, c.order_id, o.order_no, c.status, c.reason,
       c.collected_handling, c.initiated_by, c.created_at, c.completed_at, c.withdrawn_at,
       o.status AS order_status, o.warehouse_id AS order_warehouse_id,
       cu.salesperson_id AS order_customer_salesperson_id,
       o.salesperson_id AS order_salesperson_id, o.placed_at AS order_placed_at,
       r.inbound_no AS return_inbound_no
  FROM cancellations c
  JOIN orders o ON o.id = c.order_id
  JOIN customers cu ON cu.id = o.customer_id
  LEFT JOIN return_inbounds r
         ON r.cancellation_id = c.id AND r.source = 'cancel_after_outbound'
"#;

async fn load_items(
    tx: &mut sqlx::PgConnection,
    cancellation_id: i64,
) -> Result<Vec<CancellationItemRecord>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT rii.order_item_id, rii.qty_expected AS qty
          FROM return_inbounds r
          JOIN return_inbound_items rii ON rii.inbound_id = r.id
         WHERE r.cancellation_id = $1 AND r.source = 'cancel_after_outbound'
         ORDER BY rii.id
        "#,
    )
    .bind(cancellation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;

    rows.iter()
        .map(|row| {
            Ok(CancellationItemRecord {
                order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

fn cancellation_record(row: &sqlx::postgres::PgRow) -> Result<CancellationRecord, AppError> {
    Ok(CancellationRecord {
        cancellation_id: row.try_get("cancellation_id").map_err(map_sqlx_error)?,
        cancel_no: row.try_get("cancel_no").map_err(map_sqlx_error)?,
        order_id: OrderId::new(row.try_get("order_id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        reason: row.try_get("reason").map_err(map_sqlx_error)?,
        items: Vec::new(),
        collected_handling: row.try_get("collected_handling").map_err(map_sqlx_error)?,
        initiated_by: row
            .try_get::<Option<i64>, _>("initiated_by")
            .map_err(map_sqlx_error)?
            .map(UserId::new),
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        completed_at: row.try_get("completed_at").map_err(map_sqlx_error)?,
        withdrawn_at: row.try_get("withdrawn_at").map_err(map_sqlx_error)?,
        order_status: row.try_get("order_status").map_err(map_sqlx_error)?,
        order_warehouse_id: WarehouseId::new(
            row.try_get("order_warehouse_id").map_err(map_sqlx_error)?,
        ),
        order_customer_salesperson_id: row
            .try_get::<Option<i64>, _>("order_customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("order_placed_at").map_err(map_sqlx_error)?,
        return_inbound_no: row.try_get("return_inbound_no").map_err(map_sqlx_error)?,
    })
}
