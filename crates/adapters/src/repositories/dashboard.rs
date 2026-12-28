//! 工作台仓库（PostgreSQL）：只读聚合（按订单去重 + 四维范围 + 今日聚合/成本），M5-05。

use rust_decimal::Decimal;
use sqlx::Row;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};

use b2b_modules::dashboard::{DashboardFilter, DashboardRepository, DashboardSummary};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 工作台只读仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgDashboard;

const SCOPE_SQL: &str = "($1::bigint[] IS NULL OR o.warehouse_id = ANY($1))
   AND ($2::bigint IS NULL OR o.salesperson_id = $2 OR c.salesperson_id = $2)
   AND ($3::timestamptz IS NULL OR o.placed_at >= $3)";

impl DashboardRepository for PgDashboard {
    fn dashboard_summary<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a DashboardFilter,
    ) -> BoxFuture<'a, Result<DashboardSummary, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 待办卡片：全部按 DISTINCT 订单去重（C04：卡片数字 = 去重后订单数）。
            let cards_sql = format!(
                "SELECT
                   (SELECT count(DISTINCT o.id)::bigint FROM orders o
                      JOIN customers c ON c.id = o.customer_id
                     WHERE o.status = 'pending_print' AND {SCOPE_SQL}) AS pending_print,
                   (SELECT count(DISTINCT o.id)::bigint FROM orders o
                      JOIN customers c ON c.id = o.customer_id
                     WHERE o.status = 'pending_outbound' AND {SCOPE_SQL}) AS pending_outbound,
                   (SELECT count(DISTINCT o.id)::bigint FROM delivery_tasks dt
                      JOIN orders o ON o.id = dt.order_id
                      JOIN customers c ON c.id = o.customer_id
                     WHERE dt.status IN ('pending_assign', 'pending_grab', 'pending_delivery')
                       AND {SCOPE_SQL}) AS pending_delivery,
                   (SELECT count(DISTINCT a.order_id)::bigint FROM after_sales a
                      JOIN orders o ON o.id = a.order_id
                      JOIN customers c ON c.id = o.customer_id
                     WHERE a.status = 'pending_review' AND {SCOPE_SQL}) AS after_sale_pending_review,
                   (SELECT count(DISTINCT r.order_id)::bigint FROM refunds r
                      JOIN orders o ON o.id = r.order_id
                      JOIN customers c ON c.id = o.customer_id
                     WHERE r.status IN ('pending', 'processing', 'unknown')
                       AND {SCOPE_SQL}) AS refund_pending"
            );
            let cards = sqlx::query(&cards_sql)
                .bind(filter.warehouse_ids.clone())
                .bind(filter.owner_salesperson)
                .bind(filter.months_after)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            // 今日订单数与净收款（分）：`net = paid + collected - refunded`，排除 cancelled。
            let today_row = sqlx::query(
                "SELECT
                   count(*) FILTER (WHERE o.status <> 'cancelled')::bigint AS order_count,
                   COALESCE(SUM(o.paid_cent + o.collected_cent - o.refunded_cent)
                            FILTER (WHERE o.status <> 'cancelled'), 0)::bigint AS net_received_cent
                 FROM orders o
                 JOIN customers c ON c.id = o.customer_id
                 WHERE o.placed_at >= $4 AND o.placed_at < $5
                   AND ($1::bigint[] IS NULL OR o.warehouse_id = ANY($1))
                   AND ($2::bigint IS NULL OR o.salesperson_id = $2 OR c.salesperson_id = $2)
                   AND ($3::timestamptz IS NULL OR o.placed_at >= $3)",
            )
            .bind(filter.warehouse_ids.clone())
            .bind(filter.owner_salesperson)
            .bind(filter.months_after)
            .bind(filter.today_start)
            .bind(filter.today_before)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let today_order_count: i64 =
                today_row.try_get("order_count").map_err(map_sqlx_error)?;
            let today_net_received_cent: i64 = today_row
                .try_get("net_received_cent")
                .map_err(map_sqlx_error)?;

            // 今日销售成本：已确认销售出库 total_cost − 售后退款/关闭回库 restock_value（与 M4/M5-04 口径一致）。
            let cost_sql = "WITH scoped AS (
                   SELECT o.id
                     FROM orders o
                     JOIN customers c ON c.id = o.customer_id
                    WHERE o.placed_at >= $4 AND o.placed_at < $5
                      AND ($1::bigint[] IS NULL OR o.warehouse_id = ANY($1))
                      AND ($2::bigint IS NULL OR o.salesperson_id = $2 OR c.salesperson_id = $2)
                      AND ($3::timestamptz IS NULL OR o.placed_at >= $3)
                 )
                 SELECT GREATEST(
                   (SELECT COALESCE(SUM(ob.total_cost), 0)
                      FROM outbounds ob JOIN scoped s ON s.id = ob.order_id
                     WHERE ob.kind = 'sale' AND ob.status = 'confirmed')
                   - (SELECT COALESCE(SUM(asi.restock_value), 0)
                        FROM after_sale_items asi
                        JOIN after_sales a ON a.id = asi.after_sale_id
                        JOIN scoped s ON s.id = a.order_id
                       WHERE a.status IN ('refunded', 'closed') AND asi.restock_qty > 0),
                   0)::numeric(28,8) AS sale_cost";
            let cost_row = sqlx::query(cost_sql)
                .bind(filter.warehouse_ids.clone())
                .bind(filter.owner_salesperson)
                .bind(filter.months_after)
                .bind(filter.today_start)
                .bind(filter.today_before)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let today_sale_cost: Decimal = cost_row.try_get("sale_cost").map_err(map_sqlx_error)?;
            let today_gross_profit =
                Decimal::from(today_net_received_cent) / Decimal::from(100) - today_sale_cost;

            Ok(DashboardSummary {
                pending_print: cards.try_get("pending_print").map_err(map_sqlx_error)?,
                pending_outbound: cards.try_get("pending_outbound").map_err(map_sqlx_error)?,
                pending_delivery: cards.try_get("pending_delivery").map_err(map_sqlx_error)?,
                after_sale_pending_review: cards
                    .try_get("after_sale_pending_review")
                    .map_err(map_sqlx_error)?,
                refund_pending: cards.try_get("refund_pending").map_err(map_sqlx_error)?,
                today_order_count,
                today_net_received_cent,
                today_sale_cost,
                today_gross_profit,
            })
        })
    }
}
