//! 配送任务仓库（PostgreSQL，M3-05）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - 任务行由出库事务创建（M3-02），本层只做**条件更新**；
//! - 发布/撤销/派单/抢单/开始全部是 `UPDATE ... WHERE task_no = $1 AND status = $2`，
//!   0 行由用例层翻译成 409 并带顶层 `current_status`/`allowed_actions`（R6）；
//! - 派单与撤销发布同事务处理 `transfer_requests` 的 pending 行（M3-06 申请在本切片
//!   不会出现，这里提前把「派单使申请失效」的语义落在同一语句里）；
//! - 大厅与后台列表共用一条投影：收件资料按 C17 全量展示，成本/提成不进入投影，
//!   预估配送费由用例层按 `cost.view` 双条件裁剪；
//! - 本层不取号、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle, UserId, WarehouseId};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_modules::{
    CourierFeeRecord, CourierPendingFeeRecord, DeliveryTaskFilter, DeliveryTaskHeader,
    DeliveryTaskRecord, DeliveryTaskRepository,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 配送任务仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgDeliveryTasks;

impl DeliveryTaskRepository for PgDeliveryTasks {
    fn find_task_header<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskHeader>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT o.order_no, t.status, t.courier_id
                  FROM delivery_tasks t
                  JOIN orders o ON o.id = t.order_id
                 WHERE t.task_no = $1
                "#,
            )
            .bind(task_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok::<_, AppError>(DeliveryTaskHeader {
                    order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                    status: row.try_get("status").map_err(map_sqlx_error)?,
                    courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }

    fn find_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{TASK_SELECT} WHERE t.task_no = $1"))
                .bind(task_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| task_record(&row)).transpose()
        })
    }

    fn find_task_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{TASK_SELECT} WHERE o.order_no = $1 LIMIT 1"))
                .bind(order_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| task_record(&row)).transpose()
        })
    }

    fn lock_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序：订单（调用方已锁）→ 任务。先只锁任务行，再读视图，
            // 避免把聚合子查询挂在 `FOR UPDATE` 上（PostgreSQL 对可锁定行要求更严）。
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM delivery_tasks WHERE task_no = $1 FOR UPDATE")
                    .bind(task_no)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{TASK_SELECT} WHERE t.task_no = $1"))
                .bind(task_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(task_record(&row)?))
        })
    }

    fn publish<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated: i64 = sqlx::query_scalar(
                r#"
                WITH updated AS (
                  UPDATE delivery_tasks t
                     SET status = 'pending_grab',
                         grab_published_at = $2,
                         version = version + 1
                   WHERE t.task_no = $1
                     AND t.status = 'pending_assign'
                     AND NOT EXISTS (
                       SELECT 1 FROM transfer_requests r
                        WHERE r.task_id = t.id AND r.status = 'pending')
                  RETURNING t.id
                )
                SELECT count(*)::bigint FROM updated
                "#,
            )
            .bind(task_no)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated > 0)
        })
    }

    fn unpublish<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET status = 'pending_assign',
                       grab_published_at = NULL,
                       version = version + 1
                 WHERE task_no = $1 AND status = 'pending_grab'
                "#,
            )
            .bind(task_no)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn assign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated: i64 = sqlx::query_scalar(
                r#"
                WITH updated AS (
                  UPDATE delivery_tasks
                     SET status = 'pending_delivery',
                         courier_id = $2,
                         assigned_by = $3,
                         assigned_at = $4,
                         version = version + 1
                   WHERE task_no = $1 AND status = 'pending_assign'
                  RETURNING id
                ), expired AS (
                  UPDATE transfer_requests
                     SET status = 'expired', decided_at = $4
                   WHERE task_id IN (SELECT id FROM updated) AND status = 'pending'
                )
                SELECT count(*)::bigint FROM updated
                "#,
            )
            .bind(task_no)
            .bind(courier_id)
            .bind(assigned_by.get())
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated > 0)
        })
    }

    fn grab<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET status = 'pending_delivery',
                       courier_id = $2,
                       assigned_by = $3,
                       assigned_at = $4,
                       version = version + 1
                 WHERE task_no = $1 AND status = 'pending_grab'
                "#,
            )
            .bind(task_no)
            .bind(courier_id)
            .bind(assigned_by.get())
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn start<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET status = 'delivering',
                       started_at = $2,
                       version = version + 1
                 WHERE task_no = $1 AND status = 'pending_delivery'
                "#,
            )
            .bind(task_no)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn complete_sign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        signed_at: DateTime<Utc>,
        delivery_fee_cent: i64,
        collected_cent: i64,
        recovery_cent: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // D7：只有配送中可签收；0 行由用例层翻译成 409 或幂等结果。
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET status = 'completed',
                       signed_at = $2,
                       delivery_fee_cent = $3,
                       collected_cent = $4,
                       recovery_cent = $5,
                       version = version + 1
                 WHERE task_no = $1 AND status = 'delivering'
                "#,
            )
            .bind(task_no)
            .bind(signed_at)
            .bind(delivery_fee_cent)
            .bind(collected_cent)
            .bind(recovery_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn retry_delivery<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // D10：配送中 → 待配送，清 `started_at`（货回配送员手上，责任人不变）。
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET status = 'pending_delivery',
                       started_at = NULL,
                       abnormal_reason = $2,
                       version = version + 1
                 WHERE task_no = $1
                   AND status = 'delivering'
                   AND collected_cent = 0
                "#,
            )
            .bind(task_no)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn reject_to_cancelled<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // D8/O14：整单拒收退回，作废任务并清责任人；pending 转单同语句失效。
            let cancelled: i64 = sqlx::query_scalar(
                r#"
                WITH cancelled AS (
                  UPDATE delivery_tasks
                     SET status = 'cancelled',
                         courier_id = NULL,
                         abnormal_reason = $2,
                         version = version + 1
                   WHERE task_no = $1
                     AND status = 'delivering'
                     AND collected_cent = 0
                  RETURNING id
                ), expired AS (
                  UPDATE transfer_requests
                     SET status = 'expired', decided_at = now()
                   WHERE task_id IN (SELECT id FROM cancelled) AND status = 'pending'
                )
                SELECT count(*)::bigint FROM cancelled
                "#,
            )
            .bind(task_no)
            .bind(reason)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(cancelled > 0)
        })
    }

    fn transfer_to<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET courier_id = $3,
                       version = version + 1
                 WHERE task_no = $1
                   AND courier_id = $2
                   AND status IN ('pending_delivery', 'delivering')
                   AND collected_cent = 0
                "#,
            )
            .bind(task_no)
            .bind(from_courier_id)
            .bind(to_courier_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn force_transfer_to<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 强制转单只允许「待配送且未开始」；条件更新兜底并发。
            let affected = sqlx::query(
                r#"
                UPDATE delivery_tasks
                   SET courier_id = $3,
                       version = version + 1
                 WHERE task_no = $1
                   AND courier_id = $2
                   AND status = 'pending_delivery'
                   AND started_at IS NULL
                   AND collected_cent = 0
                "#,
            )
            .bind(task_no)
            .bind(from_courier_id)
            .bind(to_courier_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn cancel_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let cancelled: i64 = sqlx::query_scalar(
                r#"
                WITH cancelled AS (
                  UPDATE delivery_tasks t
                     SET status = 'cancelled',
                         courier_id = NULL,
                         abnormal_reason = $2,
                         version = version + 1
                   WHERE t.order_id = (SELECT id FROM orders WHERE order_no = $1)
                     AND t.status NOT IN ('completed', 'cancelled')
                     AND t.collected_cent = 0
                  RETURNING t.id
                ), expired AS (
                  UPDATE transfer_requests
                     SET status = 'expired', decided_at = now()
                   WHERE task_id IN (SELECT id FROM cancelled) AND status = 'pending'
                )
                SELECT count(*)::bigint FROM cancelled
                "#,
            )
            .bind(order_no)
            .bind(reason)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(u64::try_from(cancelled).unwrap_or(0))
        })
    }

    fn list_tasks<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a DeliveryTaskFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryTaskRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM ({TASK_FROM} WHERE {TASK_FILTER}) tasks"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.courier_id)
            .bind(filter.warehouse_id)
            .bind(filter.delivery_area_id)
            .bind(filter.cod_only)
            .bind(filter.abnormal_only)
            .bind(filter.abnormal_exclude_terminal)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_placed_after)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 超大页码用饱和乘法避免溢出；PostgreSQL OFFSET 超出范围时自然返回空页，
            // 计数查询不受 LIMIT/OFFSET 影响。
            let offset = b2b_core::pagination::page_offset(filter.page, filter.page_size);
            let rows = sqlx::query(&format!(
                "{TASK_SELECT} WHERE {TASK_FILTER}
                 ORDER BY t.id DESC LIMIT $11 OFFSET $12"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.courier_id)
            .bind(filter.warehouse_id)
            .bind(filter.delivery_area_id)
            .bind(filter.cod_only)
            .bind(filter.abnormal_only)
            .bind(filter.abnormal_exclude_terminal)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_placed_after)
            .bind(filter.page_size)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                items.push(task_record(&row)?);
            }
            Ok((items, total))
        })
    }

    fn list_courier_fees<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<CourierFeeRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT t.task_no, o.order_no, t.signed_at, t.courier_fee_cent,
                       c.company_name AS customer_company, w.name AS warehouse_name,
                       EXISTS (
                         SELECT 1 FROM delivery_fee_settlement_items dsi
                           JOIN delivery_fee_settlements ds ON ds.id = dsi.settlement_id
                          WHERE dsi.task_id = t.id AND dsi.kind = 'accrual'
                            AND ds.status IN ('confirmed', 'paid')
                       ) AS settled
                  FROM delivery_tasks t
                  JOIN orders o ON o.id = t.order_id
                  JOIN customers c ON c.id = o.customer_id
                  JOIN warehouses w ON w.id = t.warehouse_id
                 WHERE t.courier_id = $1
                   AND t.status = 'completed'
                   AND t.signed_at >= $2
                   AND t.signed_at < $3
                 ORDER BY t.signed_at DESC, t.id DESC
                "#,
            )
            .bind(courier_id)
            .bind(from)
            .bind(to)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(CourierFeeRecord {
                        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
                        courier_fee_cent: row
                            .try_get("courier_fee_cent")
                            .map_err(map_sqlx_error)?,
                        settled: row.try_get("settled").map_err(map_sqlx_error)?,
                        customer_company: row
                            .try_get("customer_company")
                            .map_err(map_sqlx_error)?,
                        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn list_courier_pending_fees<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<CourierPendingFeeRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT t.task_no, o.order_no, t.status, t.courier_fee_cent,
                       c.company_name AS customer_company, w.name AS warehouse_name
                  FROM delivery_tasks t
                  JOIN orders o ON o.id = t.order_id
                  JOIN customers c ON c.id = o.customer_id
                  JOIN warehouses w ON w.id = t.warehouse_id
                 WHERE t.courier_id = $1
                   AND t.status IN ('pending_delivery', 'delivering')
                 ORDER BY t.id DESC
                "#,
            )
            .bind(courier_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(CourierPendingFeeRecord {
                        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
                        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        courier_fee_cent: row
                            .try_get("courier_fee_cent")
                            .map_err(map_sqlx_error)?,
                        customer_company: row
                            .try_get("customer_company")
                            .map_err(map_sqlx_error)?,
                        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}

/// 任务投影（大厅/我的/后台共用；不含成本与提成）。
const TASK_SELECT: &str = r#"
SELECT t.id AS task_id, t.task_no, t.order_id, o.order_no, t.status, t.warehouse_id,
       w.name AS warehouse_name, c.company_name, c.store_short_name,
       o.receiver, o.receiver_phone, o.receiver_address,
       da.name AS delivery_area, o.expected_slot,
       COALESCE((SELECT sum(oi.qty) FROM order_items oi WHERE oi.order_id = o.id), 0)::bigint
         AS box_count,
       (SELECT CASE WHEN count(*) FILTER (WHERE s.weight_kg IS NULL) > 0 THEN NULL
                    ELSE sum(oi.base_qty * s.weight_kg) END
          FROM order_items oi
          JOIN skus s ON s.id = oi.sku_id
         WHERE oi.order_id = o.id) AS estimated_weight_kg,
       CASE WHEN o.payment_method = 'cod'
            THEN GREATEST(o.payable_cent - o.paid_cent, 0) ELSE 0 END AS receivable_cent,
       COALESCE((SELECT sum(oi.delivery_fee_cent * oi.qty)
                   FROM order_items oi WHERE oi.order_id = o.id), 0)::bigint
         AS estimated_delivery_fee_cent,
       t.delivery_fee_cent, t.courier_fee_cent, t.recovery_cent,
       t.collected_cent,
       t.courier_id, cr.name AS courier_name, cr.phone AS courier_phone,
       t.abnormal_reason, t.version, t.grab_published_at, t.started_at, t.signed_at
  FROM delivery_tasks t
  JOIN orders o ON o.id = t.order_id
  JOIN warehouses w ON w.id = t.warehouse_id
  JOIN customers c ON c.id = o.customer_id
  LEFT JOIN delivery_areas da ON da.id = o.delivery_area_id
  LEFT JOIN couriers cr ON cr.id = t.courier_id
"#;

/// 计数用的 FROM/JOIN（与 [`TASK_SELECT`] 同源）。
const TASK_FROM: &str = r#"
SELECT 1
  FROM delivery_tasks t
  JOIN orders o ON o.id = t.order_id
  JOIN warehouses w ON w.id = t.warehouse_id
  JOIN customers c ON c.id = o.customer_id
  LEFT JOIN delivery_areas da ON da.id = o.delivery_area_id
  LEFT JOIN couriers cr ON cr.id = t.courier_id
"#;

/// 列表与计数的统一筛选（绑定参数顺序固定为 $1..$10）。
const TASK_FILTER: &str = r#"
($1::text IS NULL OR t.status = $1)
AND ($2::bigint IS NULL OR t.courier_id = $2)
AND ($3::bigint IS NULL OR t.warehouse_id = $3)
AND ($4::bigint IS NULL OR o.delivery_area_id = $4)
AND ($5::boolean IS NOT TRUE OR o.payment_method = 'cod')
AND ($6::boolean IS NOT TRUE OR (t.abnormal_reason IS NOT NULL AND ($7::boolean IS NOT TRUE OR t.status NOT IN ('completed', 'cancelled'))))
AND ($8::bigint[] IS NULL OR o.warehouse_id = ANY($8))
AND ($9::bigint IS NULL OR c.salesperson_id = $9)
AND ($10::timestamptz IS NULL OR o.placed_at >= $10)
"#;

fn task_record(row: &sqlx::postgres::PgRow) -> Result<DeliveryTaskRecord, AppError> {
    let weight: Option<Decimal> = row.try_get("estimated_weight_kg").map_err(map_sqlx_error)?;
    Ok(DeliveryTaskRecord {
        task_id: row.try_get("task_id").map_err(map_sqlx_error)?,
        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
        customer_company: row.try_get("company_name").map_err(map_sqlx_error)?,
        store_short_name: row.try_get("store_short_name").map_err(map_sqlx_error)?,
        receiver: row.try_get("receiver").map_err(map_sqlx_error)?,
        receiver_phone: row.try_get("receiver_phone").map_err(map_sqlx_error)?,
        receiver_address: row.try_get("receiver_address").map_err(map_sqlx_error)?,
        delivery_area: row.try_get("delivery_area").map_err(map_sqlx_error)?,
        expected_slot: row.try_get("expected_slot").map_err(map_sqlx_error)?,
        box_count: row.try_get("box_count").map_err(map_sqlx_error)?,
        estimated_weight_kg: weight,
        receivable_cent: row.try_get("receivable_cent").map_err(map_sqlx_error)?,
        estimated_delivery_fee_cent: row
            .try_get("estimated_delivery_fee_cent")
            .map_err(map_sqlx_error)?,
        delivery_fee_cent: row.try_get("delivery_fee_cent").map_err(map_sqlx_error)?,
        courier_fee_cent: row.try_get("courier_fee_cent").map_err(map_sqlx_error)?,
        recovery_cent: row.try_get("recovery_cent").map_err(map_sqlx_error)?,
        collected_cent: row.try_get("collected_cent").map_err(map_sqlx_error)?,
        courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
        courier_name: row.try_get("courier_name").map_err(map_sqlx_error)?,
        courier_phone: row.try_get("courier_phone").map_err(map_sqlx_error)?,
        abnormal_reason: row.try_get("abnormal_reason").map_err(map_sqlx_error)?,
        version: row.try_get("version").map_err(map_sqlx_error)?,
        grab_published_at: row.try_get("grab_published_at").map_err(map_sqlx_error)?,
        started_at: row.try_get("started_at").map_err(map_sqlx_error)?,
        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
    })
}
