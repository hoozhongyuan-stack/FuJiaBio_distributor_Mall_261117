//! 退货入库单仓库（PostgreSQL，M3-08 拒收退回 / M3-09 出库后取消与少货）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `return_inbounds` / `return_inbound_items` 的创建、验收与作废只由本层写入；
//! - 三类来源共用一张单据：`cancel_after_outbound` / `delivery_shortage` /
//!   `delivery_rejected`（少货单由签收用例经 `SignRepository` 创建，本层只读与验收）；
//! - 明细附带原销售出库单位成本（`outbound_items.unit_cost`），验收回补按原成本定价（C05）；
//! - 本层不取号、不开事务，锁序由用例层保证（退货入库单 → 订单 → 库存行）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, SkuId, TransactionHandle, UserId, WarehouseId};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::{
    AcceptedReturnItem, NewCancellationInbound, NewRejectedInbound, ReturnInboundItemRecord,
    ReturnInboundRecord, ReturnInboundRepository,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 退货入库单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgReturnInbounds;

impl ReturnInboundRepository for PgReturnInbounds {
    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReturnInboundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{RETURN_SELECT} WHERE r.inbound_no = $1"))
                .bind(inbound_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            match row {
                Some(row) => {
                    let mut record = return_record(&row)?;
                    record.items = load_items(tx, record.inbound_id).await?;
                    Ok(Some(record))
                }
                None => Ok(None),
            }
        })
    }

    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReturnInboundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3）：退货入库单 → 订单 → 库存行。
            // 先只锁入库单行，再读聚合视图，避免把 join 挂在 `FOR UPDATE` 上。
            let locked: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM return_inbounds WHERE inbound_no = $1 FOR UPDATE",
            )
            .bind(inbound_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{RETURN_SELECT} WHERE r.inbound_no = $1"))
                .bind(inbound_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut record = return_record(&row)?;
            record.items = load_items(tx, record.inbound_id).await?;
            Ok(Some(record))
        })
    }

    fn create_rejected<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewRejectedInbound,
    ) -> BoxFuture<'a, Result<ReturnInboundRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inbound_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO return_inbounds
                  (inbound_no, source, delivery_task_id, order_id, warehouse_id, status)
                VALUES ($1, 'delivery_rejected', $2, $3, $4, 'pending')
                RETURNING id
                "#,
            )
            .bind(&input.inbound_no)
            .bind(input.task_id)
            .bind(input.order_id)
            .bind(input.warehouse_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for item in &input.items {
                sqlx::query(
                    r#"
                    INSERT INTO return_inbound_items (inbound_id, order_item_id, qty_expected)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind(inbound_id)
                .bind(item.order_item_id)
                .bind(item.qty_expected)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            let row = sqlx::query(&format!("{RETURN_SELECT} WHERE r.id = $1"))
                .bind(inbound_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut record = return_record(&row)?;
            record.items = load_items(tx, inbound_id).await?;
            Ok(record)
        })
    }

    fn create_cancellation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCancellationInbound,
    ) -> BoxFuture<'a, Result<ReturnInboundRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inbound_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO return_inbounds
                  (inbound_no, source, cancellation_id, order_id, warehouse_id, status)
                VALUES ($1, 'cancel_after_outbound', $2, $3, $4, 'pending')
                RETURNING id
                "#,
            )
            .bind(&input.inbound_no)
            .bind(input.cancellation_id)
            .bind(input.order_id)
            .bind(input.warehouse_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for item in &input.items {
                sqlx::query(
                    r#"
                    INSERT INTO return_inbound_items (inbound_id, order_item_id, qty_expected)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind(inbound_id)
                .bind(item.order_item_id)
                .bind(item.qty_expected)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            let row = sqlx::query(&format!("{RETURN_SELECT} WHERE r.id = $1"))
                .bind(inbound_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut record = return_record(&row)?;
            record.items = load_items(tx, inbound_id).await?;
            Ok(record)
        })
    }

    fn accept<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_id: i64,
        accepted_by: UserId,
        accepted_at: DateTime<Utc>,
        items: &'a [AcceptedReturnItem],
        remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE return_inbounds
                   SET status = 'accepted',
                       accepted_by = $2,
                       accepted_at = $3,
                       remark = $4,
                       version = version + 1
                 WHERE id = $1 AND status = 'pending'
                "#,
            )
            .bind(inbound_id)
            .bind(accepted_by.get())
            .bind(accepted_at)
            .bind(remark)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected != 1 {
                return Ok(false);
            }

            for item in items {
                let updated = sqlx::query(
                    r#"
                    UPDATE return_inbound_items
                       SET qty_received = $3,
                           qty_restock = $4,
                           qty_damaged = $5
                     WHERE inbound_id = $1 AND order_item_id = $2
                    "#,
                )
                .bind(inbound_id)
                .bind(item.order_item_id)
                .bind(item.qty_received)
                .bind(item.qty_restock)
                .bind(item.qty_damaged)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
                if updated != 1 {
                    return Err(AppError::Internal(format!(
                        "退货验收明细不存在：inbound={inbound_id} order_item={}",
                        item.order_item_id
                    )));
                }
            }

            Ok(true)
        })
    }

    fn mark_cancelled<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE return_inbounds
                   SET status = 'cancelled',
                       version = version + 1
                 WHERE id = $1 AND status = 'pending'
                "#,
            )
            .bind(inbound_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn has_pending_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                r#"
                SELECT EXISTS(
                  SELECT 1 FROM return_inbounds
                   WHERE order_id = $1 AND status = 'pending'
                )
                "#,
            )
            .bind(order_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }
}

/// 入库单投影（含订单归属、取消单号与原出库成本所需的关联）。
const RETURN_SELECT: &str = r#"
SELECT r.id AS inbound_id, r.inbound_no, r.source, r.cancellation_id,
       cn.cancel_no AS cancellation_no, r.order_id, o.order_no,
       o.status AS order_status,
       c.salesperson_id AS order_customer_salesperson_id,
       o.salesperson_id AS order_salesperson_id,
       o.placed_at, r.warehouse_id, r.delivery_task_id, t.task_no AS delivery_task_no,
       r.status, r.accepted_by, r.accepted_at, r.remark
  FROM return_inbounds r
  JOIN orders o ON o.id = r.order_id
  JOIN customers c ON c.id = o.customer_id
  LEFT JOIN cancellations cn ON cn.id = r.cancellation_id
  LEFT JOIN delivery_tasks t ON t.id = r.delivery_task_id
"#;

async fn load_items(
    tx: &mut sqlx::PgConnection,
    inbound_id: i64,
) -> Result<Vec<ReturnInboundItemRecord>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT rii.order_item_id, oi.sku_id, rii.qty_expected, rii.qty_received,
               rii.qty_restock, rii.qty_damaged, oi.factor_to_base::bigint AS factor_to_base,
               obi.unit_cost
          FROM return_inbound_items rii
          JOIN order_items oi ON oi.id = rii.order_item_id
          LEFT JOIN outbounds ob
                 ON ob.order_id = (SELECT order_id FROM return_inbounds WHERE id = $1)
                AND ob.kind = 'sale'
          LEFT JOIN outbound_items obi
                 ON obi.outbound_id = ob.id AND obi.sku_id = oi.sku_id
         WHERE rii.inbound_id = $1
         ORDER BY rii.id
        "#,
    )
    .bind(inbound_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;

    rows.iter()
        .map(|row| {
            Ok(ReturnInboundItemRecord {
                order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                qty_expected: row.try_get("qty_expected").map_err(map_sqlx_error)?,
                qty_received: row.try_get("qty_received").map_err(map_sqlx_error)?,
                qty_restock: row.try_get("qty_restock").map_err(map_sqlx_error)?,
                qty_damaged: row.try_get("qty_damaged").map_err(map_sqlx_error)?,
                factor_to_base: row.try_get("factor_to_base").map_err(map_sqlx_error)?,
                unit_cost: row.try_get("unit_cost").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

fn return_record(row: &sqlx::postgres::PgRow) -> Result<ReturnInboundRecord, AppError> {
    Ok(ReturnInboundRecord {
        inbound_id: row.try_get("inbound_id").map_err(map_sqlx_error)?,
        inbound_no: row.try_get("inbound_no").map_err(map_sqlx_error)?,
        source: row.try_get("source").map_err(map_sqlx_error)?,
        cancellation_id: row.try_get("cancellation_id").map_err(map_sqlx_error)?,
        cancellation_no: row.try_get("cancellation_no").map_err(map_sqlx_error)?,
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        order_status: row.try_get("order_status").map_err(map_sqlx_error)?,
        order_customer_salesperson_id: row
            .try_get::<Option<i64>, _>("order_customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        delivery_task_id: row.try_get("delivery_task_id").map_err(map_sqlx_error)?,
        delivery_task_no: row.try_get("delivery_task_no").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        accepted_by: row.try_get("accepted_by").map_err(map_sqlx_error)?,
        accepted_at: row.try_get("accepted_at").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}
