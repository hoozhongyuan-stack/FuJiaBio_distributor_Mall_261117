//! 订单仓库（PostgreSQL）。
//!
//! 职责：
//! - 预分配订单 id（库存预留要先拿到 order_id）；
//! - 落单（orders / order_items / order_coupons / order_status_logs）；
//! - M2-07 读模型（客户侧 5 态列表、后台四维范围列表、详情）；
//! - 状态迁移（取消 / 超时关单 / 支付入账），全部是**条件更新**（AGENTS.md R6），
//!   受影响行数为 0 表示已被别的路径推进，由用例层决定 409 还是跳过。
//!
//! 锁序（AGENTS.md R3）：订单（`FOR UPDATE`）→ 券实例 → 预留行 → 库存行；
//! 入账是支付单 → 订单。本文件只负责订单这一把锁。

use chrono::{DateTime, Utc};
use sqlx::postgres::Postgres;
use sqlx::{QueryBuilder, Row};

use b2b_core::ports::BoxFuture;
use b2b_core::{
    AppError, CustomerId, DocumentNo, IdentityId, OrderId, TransactionHandle, UserId, WarehouseId,
};

use b2b_modules::{
    AdminOrderFilter, FrequentProductView, OrderCouponView, OrderDetailView, OrderLineView,
    OrderListFilter, OrderReceiverView, OrderRepository, OrderSnapshot, OrderSummaryItemView,
    OrderSummaryView, OrderTimelineEntry, RefundLineSettlement, SalespersonPerformanceView,
    SubmitOrderInput, customer_status_of,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 订单一行的公共列（列表用）。`cod_overdue` 由用例层按业务日阈值在 [`map_summary`] 计算。
const SUMMARY_COLUMNS: &str = "o.id, o.order_no, o.status, o.channel, o.customer_id, \
     c.company_name, o.salesperson_id, o.warehouse_id, w.name AS warehouse_name, \
     o.payment_method, o.goods_amount_cent, o.discount_cent, o.payable_cent, o.paid_cent, \
     o.pay_deadline_at, o.placed_at, \
     (SELECT count(*) FROM order_items oi WHERE oi.order_id = o.id)::bigint AS item_kind_count, \
     COALESCE((SELECT sum(oi.qty) FROM order_items oi WHERE oi.order_id = o.id), 0)::bigint AS total_qty, \
     (SELECT n.note_no FROM delivery_notes n WHERE n.order_id = o.id) AS note_no, \
     (SELECT v.version_no FROM delivery_note_versions v JOIN delivery_notes n ON n.id = v.note_id \
       WHERE n.order_id = o.id AND v.status = 'active') AS version_no, \
     COALESCE((SELECT count(*) FROM print_jobs pj \
       JOIN delivery_note_versions v ON v.id = pj.note_version_id \
       JOIN delivery_notes n ON n.id = v.note_id \
       WHERE n.order_id = o.id AND v.status = 'active' AND pj.status = 'printed'), 0)::bigint AS print_count, \
     (SELECT max(pj.printed_at) FROM print_jobs pj \
       JOIN delivery_note_versions v ON v.id = pj.note_version_id \
       JOIN delivery_notes n ON n.id = v.note_id \
       WHERE n.order_id = o.id AND v.status = 'active' AND pj.status = 'printed') AS last_printed_at, \
     EXISTS (SELECT 1 FROM print_jobs pj \
       JOIN delivery_note_versions v ON v.id = pj.note_version_id \
       JOIN delivery_notes n ON n.id = v.note_id \
       WHERE n.order_id = o.id AND v.status = 'active' AND pj.status = 'failed') AS has_failed_print";

/// 订单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgOrders;

impl OrderRepository for PgOrders {
    fn allocate_order_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<OrderId, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let record = sqlx::query!(
                r#"SELECT nextval(pg_get_serial_sequence('orders', 'id')) AS "order_id!""#
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(OrderId::new(record.order_id))
        })
    }

    fn submit_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        order_no: &'a DocumentNo,
        input: &'a SubmitOrderInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            if input.lines.is_empty() {
                return Err(AppError::Internal("订单缺少商品行".to_owned()));
            }
            let tx = downcast_tx(tx)?;

            // id 是 GENERATED ALWAYS：必须 OVERRIDING SYSTEM VALUE 才能写入预分配值。
            sqlx::query(
                r#"
                INSERT INTO orders
                  (id, order_no, quote_id, customer_id, placed_by_user_id, channel,
                   salesperson_id, warehouse_id, payment_method, status,
                   goods_amount_cent, discount_cent, payable_cent, remark, expected_slot,
                   receiver, receiver_phone, receiver_address, delivery_area_id, pay_deadline_at)
                OVERRIDING SYSTEM VALUE
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
                        $16, $17, $18, $19, $20)
                "#,
            )
            .bind(order_id.get())
            .bind(order_no.as_str())
            .bind(input.quote_id.get())
            .bind(input.customer_id.get())
            .bind(input.placed_by_user_id.get())
            .bind(&input.channel)
            .bind(input.salesperson_id.map(IdentityId::get))
            .bind(input.warehouse_id.get())
            .bind(&input.payment_method)
            .bind(&input.status)
            .bind(input.goods_amount.cent())
            .bind(input.discount.cent())
            .bind(input.payable.cent())
            .bind(&input.remark)
            .bind(input.expected_slot.as_deref())
            .bind(&input.receiver.name)
            .bind(&input.receiver.phone)
            .bind(&input.receiver.address)
            .bind(input.receiver.area_id)
            .bind(input.pay_deadline_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for line in &input.lines {
                sqlx::query(
                    r#"
                    INSERT INTO order_items
                      (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                       factor_to_base, qty, base_qty, unit_price_cent, price_source,
                       line_amount_cent, discount_share_cent, net_amount_cent,
                       commission_kind, commission_amount_cent, commission_ratio_bps,
                       commission_cent, delivery_fee_cent)
                    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14,
                            $15, $16, $17, $18, $19)
                    "#,
                )
                .bind(order_id.get())
                .bind(line.sku_id.get())
                .bind(line.sku_unit_id.get())
                .bind(&line.product_name)
                .bind(&line.spec_text)
                .bind(&line.unit_name)
                .bind(
                    i32::try_from(line.factor_to_base)
                        .map_err(|_| AppError::Internal("销售单位换算倍数超出范围".to_owned()))?,
                )
                .bind(line.qty)
                .bind(line.base_qty)
                .bind(line.unit_price_cent)
                .bind(&line.price_source)
                .bind(line.line_amount_cent)
                .bind(line.discount_share_cent)
                .bind(line.net_amount_cent)
                .bind(&line.commission_kind)
                .bind(line.commission_amount_cent)
                .bind(line.commission_ratio_bps)
                .bind(line.commission_cent)
                .bind(line.delivery_fee_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            for coupon in &input.coupons {
                sqlx::query(
                    r#"
                    INSERT INTO order_coupons
                      (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
                    VALUES ($1, $2, $3, $4, $5, $6)
                    "#,
                )
                .bind(order_id.get())
                .bind(coupon.coupon_instance_id)
                .bind(coupon.coupon_id)
                .bind(coupon.face_cent)
                .bind(coupon.discount_cent)
                .bind(coupon.sort_no)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            // 状态流水只追加：首条无 from_status。
            sqlx::query(
                r#"
                INSERT INTO order_status_logs (order_id, from_status, to_status, event, operator_id)
                VALUES ($1, NULL, $2, 'submitted', $3)
                "#,
            )
            .bind(order_id.get())
            .bind(&input.status)
            .bind(input.placed_by_user_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(())
        })
    }

    fn list_customer_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        filter: &'a OrderListFilter,
    ) -> BoxFuture<'a, Result<(Vec<OrderSummaryView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let statuses = statuses_for_customer_status(filter.customer_status.as_deref())?;

            let mut count: QueryBuilder<Postgres> = QueryBuilder::new(
                "SELECT count(*) FROM orders o JOIN customers c ON c.id = o.customer_id \
                  WHERE o.customer_id = ",
            );
            count.push_bind(customer_id.get());
            push_customer_order_filters(&mut count, filter, statuses.as_ref());
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> = QueryBuilder::new(format!(
                "SELECT {SUMMARY_COLUMNS}
                   FROM orders o
                   JOIN customers c ON c.id = o.customer_id
                   JOIN warehouses w ON w.id = o.warehouse_id
                  WHERE o.customer_id = "
            ));
            query.push_bind(customer_id.get());
            push_customer_order_filters(&mut query, filter, statuses.as_ref());
            query
                .push(" ORDER BY o.placed_at DESC, o.id DESC LIMIT ")
                .push_bind(page_size(filter.page_size))
                .push(" OFFSET ")
                .push_bind(offset(filter.page, filter.page_size));

            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(|row| map_summary(row, filter.cod_overdue_before))
                .collect::<Result<Vec<_>, AppError>>()?;
            attach_summary_items(tx, &mut items).await?;
            Ok((items, total))
        })
    }

    fn list_frequent_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        since: DateTime<Utc>,
        page: i64,
        requested_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<FrequentProductView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 口径（V2-B-05）：
            // - 仅客户本人（customer_id 由用例层从会话解析）；
            // - 时间窗：`placed_at >= since`（近 365 天，since 由用例层按 Clock 计算）；
            // - 有效订单状态：已确认/履约中/已完成（排除 pending_payment 未支付、cancelled、closed）；
            // - 去重：按 sku_unit_id 聚合（同一销售单位一行；不同规格/单位分行）；
            // - 最近成交价：最近一笔有效订单的 unit_price_cent（同时间按 order_id 倒序稳定取值）；
            // - 可售过滤：仅 products.status='on' 且 skus.status='on' 且
            //   sku_units.status='on' 且 sellable=true；下架/草稿/停售/停用单位/已删除（无当前商品行）
            //   一律不计入列表与 total；
            // - 排序：复购订单数降序 → 累计件数降序 → 最近下单时间降序 → sku_id/sku_unit_id 升序。
            const VALID_ITEMS_CTE: &str = "
                WITH valid_items AS (
                    SELECT o.id AS order_id, o.placed_at, oi.sku_id, oi.sku_unit_id,
                           oi.qty, oi.unit_price_cent
                      FROM orders o
                      JOIN order_items oi ON oi.order_id = o.id
                     WHERE o.customer_id = $1
                       AND o.placed_at >= $2
                       AND o.status IN ('pending_print', 'pending_outbound', 'pending_assign',
                                        'pending_grab', 'pending_delivery', 'delivering',
                                        'completed')
                ),
                agg AS (
                    SELECT sku_id, sku_unit_id,
                           COUNT(DISTINCT order_id)::bigint AS order_count,
                           SUM(qty)::bigint AS total_qty,
                           MAX(placed_at) AS last_ordered_at
                      FROM valid_items
                     GROUP BY sku_id, sku_unit_id
                )
            ";
            let count_sql = format!(
                "{VALID_ITEMS_CTE}
                SELECT count(*)
                  FROM agg a
                  JOIN sku_units su ON su.id = a.sku_unit_id
                  JOIN skus s ON s.id = a.sku_id
                  JOIN products p ON p.id = s.product_id
                 WHERE su.status = 'on'
                   AND su.sellable = true
                   AND s.status = 'on'
                   AND p.status = 'on'"
            );
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(customer_id.get())
                .bind(since)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let list_sql = format!(
                "{VALID_ITEMS_CTE},
                latest AS (
                    SELECT DISTINCT ON (sku_id, sku_unit_id)
                           sku_id, sku_unit_id, unit_price_cent AS last_unit_price_cent
                      FROM valid_items
                     ORDER BY sku_id, sku_unit_id, placed_at DESC, order_id DESC
                )
                SELECT a.sku_id, a.sku_unit_id, s.product_id,
                       p.name AS product_name, s.spec_text, su.unit_name,
                       p.image_keys[1] AS cover_key, su.min_order_qty::bigint AS min_order_qty,
                       a.order_count, a.total_qty, l.last_unit_price_cent, a.last_ordered_at
                  FROM agg a
                  JOIN latest l ON l.sku_id = a.sku_id AND l.sku_unit_id = a.sku_unit_id
                  JOIN sku_units su ON su.id = a.sku_unit_id
                  JOIN skus s ON s.id = a.sku_id
                  JOIN products p ON p.id = s.product_id
                 WHERE su.status = 'on'
                   AND su.sellable = true
                   AND s.status = 'on'
                   AND p.status = 'on'
                 ORDER BY a.order_count DESC, a.total_qty DESC, a.last_ordered_at DESC,
                          a.sku_id ASC, a.sku_unit_id ASC
                 LIMIT $3 OFFSET $4"
            );
            let rows = sqlx::query(&list_sql)
                .bind(customer_id.get())
                .bind(since)
                .bind(page_size(requested_size))
                .bind(offset(page, requested_size))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    Ok(FrequentProductView {
                        product_id: row.try_get("product_id").map_err(map_sqlx_error)?,
                        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                        sku_unit_id: row.try_get("sku_unit_id").map_err(map_sqlx_error)?,
                        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                        spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                        cover_key: row.try_get("cover_key").map_err(map_sqlx_error)?,
                        min_order_qty: row.try_get("min_order_qty").map_err(map_sqlx_error)?,
                        order_count: row.try_get("order_count").map_err(map_sqlx_error)?,
                        total_qty: row.try_get("total_qty").map_err(map_sqlx_error)?,
                        last_unit_price_cent: row
                            .try_get("last_unit_price_cent")
                            .map_err(map_sqlx_error)?,
                        last_ordered_at: row.try_get("last_ordered_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn salesperson_performance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: IdentityId,
        today_from: DateTime<Utc>,
        today_to: DateTime<Utc>,
        month_from: DateTime<Utc>,
        month_to: DateTime<Utc>,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<SalespersonPerformanceView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 口径：归属人取订单快照 orders.salesperson_id；排除已取消/已关闭订单；
            // 销售额 = Σ orders.payable_cent；新增客户按 customers.salesperson_id + created_at 归入区间；
            // 仓库范围受限（warehouse_ids=Some）时订单与新增客户均按授权仓库裁剪。
            let row = sqlx::query(
                r#"
                SELECT
                  COALESCE(SUM(o.payable_cent) FILTER (
                    WHERE o.placed_at >= $2 AND o.placed_at < $3), 0)::bigint AS today_sales_cent,
                  COALESCE(SUM(o.payable_cent) FILTER (
                    WHERE o.placed_at >= $4 AND o.placed_at < $5), 0)::bigint AS month_sales_cent,
                  (count(*) FILTER (
                    WHERE o.placed_at >= $2 AND o.placed_at < $3))::bigint AS today_order_count,
                  (count(*) FILTER (
                    WHERE o.placed_at >= $4 AND o.placed_at < $5))::bigint AS month_order_count
                  FROM orders o
                 WHERE o.salesperson_id = $1
                   AND o.status NOT IN ('cancelled', 'closed')
                   AND o.placed_at >= $4 AND o.placed_at < $5
                   AND ($6::bigint[] IS NULL OR o.warehouse_id = ANY($6))
                "#,
            )
            .bind(salesperson_id.get())
            .bind(today_from)
            .bind(today_to)
            .bind(month_from)
            .bind(month_to)
            .bind(warehouse_ids.map(|ids| ids.to_vec()))
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let customers = sqlx::query(
                r#"
                SELECT
                  (count(*) FILTER (
                    WHERE created_at >= $2 AND created_at < $3))::bigint AS today_new_customer_count,
                  (count(*) FILTER (
                    WHERE created_at >= $4 AND created_at < $5))::bigint AS month_new_customer_count
                  FROM customers
                 WHERE salesperson_id = $1
                   AND created_at >= $4 AND created_at < $5
                   AND ($6::bigint[] IS NULL OR EXISTS (
                         SELECT 1 FROM orders o2
                          WHERE o2.customer_id = customers.id
                            AND o2.warehouse_id = ANY($6)))
                "#,
            )
            .bind(salesperson_id.get())
            .bind(today_from)
            .bind(today_to)
            .bind(month_from)
            .bind(month_to)
            .bind(warehouse_ids.map(|ids| ids.to_vec()))
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(SalespersonPerformanceView {
                today_sales_cent: row.try_get("today_sales_cent").map_err(map_sqlx_error)?,
                month_sales_cent: row.try_get("month_sales_cent").map_err(map_sqlx_error)?,
                today_order_count: row.try_get("today_order_count").map_err(map_sqlx_error)?,
                month_order_count: row.try_get("month_order_count").map_err(map_sqlx_error)?,
                today_new_customer_count: customers
                    .try_get("today_new_customer_count")
                    .map_err(map_sqlx_error)?,
                month_new_customer_count: customers
                    .try_get("month_new_customer_count")
                    .map_err(map_sqlx_error)?,
            })
        })
    }

    fn list_admin_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AdminOrderFilter,
    ) -> BoxFuture<'a, Result<(Vec<OrderSummaryView>, i64), AppError>> {
        Box::pin(async move {
            // 受限但仓库集合为空：fail-closed，不返回任何行（不是「全部仓库」）。
            if matches!(&filter.scope.warehouse_ids, Some(ids) if ids.is_empty()) {
                return Err(AppError::Forbidden);
            }
            let tx = downcast_tx(tx)?;

            let mut count: QueryBuilder<Postgres> = QueryBuilder::new(
                "SELECT count(*) FROM orders o JOIN customers c ON c.id = o.customer_id \
                  WHERE 1 = 1",
            );
            push_admin_filters(&mut count, filter);
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> = QueryBuilder::new(format!(
                "SELECT {SUMMARY_COLUMNS}
                   FROM orders o
                   JOIN customers c ON c.id = o.customer_id
                   JOIN warehouses w ON w.id = o.warehouse_id
                  WHERE 1 = 1"
            ));
            push_admin_filters(&mut query, filter);
            query
                .push(" ORDER BY o.placed_at DESC, o.id DESC LIMIT ")
                .push_bind(page_size(filter.page_size))
                .push(" OFFSET ")
                .push_bind(offset(filter.page, filter.page_size));

            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(|row| map_summary(row, filter.cod_overdue_before))
                .collect::<Result<Vec<_>, AppError>>()?;
            attach_summary_items(tx, &mut items).await?;
            Ok((items, total))
        })
    }

    fn find_order_detail<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<OrderDetailView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let Some(row) = sqlx::query(
                r#"
                SELECT o.id, o.order_no, o.status, o.channel, o.customer_id, c.company_name,
                       o.salesperson_id, c.salesperson_id AS customer_salesperson_id,
                       o.warehouse_id, o.payment_method, o.goods_amount_cent, o.discount_cent,
                       o.payable_cent, o.paid_cent, o.refunded_cent, o.recovery_cent,
                       o.remark, o.expected_slot, o.pay_deadline_at, o.placed_at,
                       o.closed_reason, o.version, o.receiver, o.receiver_phone,
                       o.receiver_address, da.name AS delivery_area
                  FROM orders o
                  JOIN customers c ON c.id = o.customer_id
                  LEFT JOIN delivery_areas da ON da.id = o.delivery_area_id
                 WHERE o.order_no = $1
                "#,
            )
            .bind(order_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            else {
                return Ok(None);
            };

            let order_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
            let items = load_items(tx, order_id).await?;
            let coupons = load_coupons(tx, order_id).await?;
            let timeline = load_timeline(tx, order_id).await?;

            let status: String = row.try_get("status").map_err(map_sqlx_error)?;
            Ok(Some(OrderDetailView {
                order_id: OrderId::new(order_id),
                order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
                customer_status: customer_status_of(&status).to_owned(),
                status,
                channel: row.try_get("channel").map_err(map_sqlx_error)?,
                customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
                company_name: row.try_get("company_name").map_err(map_sqlx_error)?,
                salesperson_id: row
                    .try_get::<Option<i64>, _>("salesperson_id")
                    .map_err(map_sqlx_error)?
                    .map(IdentityId::new),
                customer_salesperson_id: row
                    .try_get::<Option<i64>, _>("customer_salesperson_id")
                    .map_err(map_sqlx_error)?
                    .map(IdentityId::new),
                warehouse_id: WarehouseId::new(
                    row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                ),
                payment_method: row.try_get("payment_method").map_err(map_sqlx_error)?,
                goods_amount_cent: row.try_get("goods_amount_cent").map_err(map_sqlx_error)?,
                discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
                payable_cent: row.try_get("payable_cent").map_err(map_sqlx_error)?,
                paid_cent: row.try_get("paid_cent").map_err(map_sqlx_error)?,
                refunded_cent: row.try_get("refunded_cent").map_err(map_sqlx_error)?,
                recovery_cent: row.try_get("recovery_cent").map_err(map_sqlx_error)?,
                remark: row.try_get("remark").map_err(map_sqlx_error)?,
                expected_slot: row.try_get("expected_slot").map_err(map_sqlx_error)?,
                pay_deadline_at: row.try_get("pay_deadline_at").map_err(map_sqlx_error)?,
                placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
                closed_reason: row.try_get("closed_reason").map_err(map_sqlx_error)?,
                version: row.try_get("version").map_err(map_sqlx_error)?,
                receiver: OrderReceiverView {
                    name: row.try_get("receiver").map_err(map_sqlx_error)?,
                    phone: row.try_get("receiver_phone").map_err(map_sqlx_error)?,
                    address: row.try_get("receiver_address").map_err(map_sqlx_error)?,
                    delivery_area: row.try_get("delivery_area").map_err(map_sqlx_error)?,
                },
                items,
                coupons,
                timeline,
            }))
        })
    }

    fn find_delivery_history<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<OrderTimelineEntry>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT l.created_at, l.event, l.to_status,
                       COALESCE(
                         (SELECT CASE
                                   WHEN position(':' in a.actor_identity) > 0
                                   THEN substring(a.actor_identity from position(':' in a.actor_identity) + 1)
                                   ELSE a.actor_identity
                                 END
                            FROM audit_logs a
                           WHERE a.request_id = l.request_id
                             AND a.request_id IS NOT NULL
                             AND a.actor_identity IS NOT NULL
                             AND a.actor_user_id = l.operator_id
                             AND a.result = 'ok'
                           ORDER BY a.id
                           LIMIT 1),
                         (SELECT CASE WHEN count(*) = 1 THEN min(i.code) END
                            FROM identities i
                           WHERE i.user_id = l.operator_id)
                       ) AS operator
                  FROM order_status_logs l
                 WHERE l.order_id = $1
                   AND l.event IN ('grab_published', 'grab_withdrawn', 'delivery_assigned',
                                   'delivery_started', 'signed', 'rejected')
                 ORDER BY l.created_at DESC, l.id DESC
                "#,
            )
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(OrderTimelineEntry {
                        at: row.try_get("created_at").map_err(map_sqlx_error)?,
                        event: row.try_get("event").map_err(map_sqlx_error)?,
                        operator: row.try_get("operator").map_err(map_sqlx_error)?,
                        result: row.try_get("to_status").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn lock_order_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<OrderSnapshot>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT o.id, o.order_no, o.status, o.customer_id, o.salesperson_id,
                       c.salesperson_id AS customer_salesperson_id, o.warehouse_id,
                       o.payment_method, o.payable_cent, o.paid_cent, o.refunded_cent,
                       o.collected_cent, o.placed_at, o.pay_deadline_at
                  FROM orders o
                  JOIN customers c ON c.id = o.customer_id
                 WHERE o.order_no = $1
                   FOR UPDATE OF o
                "#,
            )
            .bind(order_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_snapshot).transpose()
        })
    }

    fn lock_order_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<OrderSnapshot>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT o.id, o.order_no, o.status, o.customer_id, o.salesperson_id,
                       c.salesperson_id AS customer_salesperson_id, o.warehouse_id,
                       o.payment_method, o.payable_cent, o.paid_cent, o.refunded_cent,
                       o.collected_cent, o.placed_at, o.pay_deadline_at
                  FROM orders o
                  JOIN customers c ON c.id = o.customer_id
                 WHERE o.id = $1
                   FOR UPDATE OF o
                "#,
            )
            .bind(order_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_snapshot).transpose()
        })
    }

    fn set_order_warehouse<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_warehouse_id: WarehouseId,
        to_warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE orders SET warehouse_id = $3
                 WHERE id = $1 AND warehouse_id = $2
                "#,
            )
            .bind(order_id.get())
            .bind(from_warehouse_id.get())
            .bind(to_warehouse_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn cancel_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        reason: &'a str,
        operator_user_id: UserId,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'cancelled',
                       closed_reason = $3,
                       version = version + 1
                 WHERE id = $1
                   AND status = $2
                   AND status IN ('pending_payment', 'pending_print', 'pending_outbound')
                   AND paid_cent = 0
                "#,
            )
            .bind(order_id.get())
            .bind(from_status)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some(from_status),
                    "cancelled",
                    "cancelled",
                    Some(operator_user_id.get()),
                    Some(reason),
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    fn close_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        reason: &'a str,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'closed',
                       closed_reason = $2,
                       version = version + 1
                 WHERE id = $1 AND status = 'pending_payment' AND paid_cent = 0
                "#,
            )
            .bind(order_id.get())
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some("pending_payment"),
                    "closed",
                    "closed",
                    None,
                    Some(reason),
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    fn mark_paid<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        paid_cent: i64,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'pending_print',
                       paid_cent = $2,
                       version = version + 1
                 WHERE id = $1 AND status = 'pending_payment'
                "#,
            )
            .bind(order_id.get())
            .bind(paid_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some("pending_payment"),
                    "pending_print",
                    "paid",
                    operator_user_id.map(UserId::get),
                    None,
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    fn mark_printed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'pending_outbound',
                       version = version + 1
                 WHERE id = $1 AND status = 'pending_print'
                "#,
            )
            .bind(order_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some("pending_print"),
                    "pending_outbound",
                    "printed",
                    operator_user_id.map(UserId::get),
                    None,
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    fn mark_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'pending_assign',
                       version = version + 1
                 WHERE id = $1 AND status = 'pending_outbound'
                "#,
            )
            .bind(order_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some("pending_outbound"),
                    "pending_assign",
                    "outbound_confirmed",
                    operator_user_id.map(UserId::get),
                    None,
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_delivery_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        to_status: &'a str,
        event: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = $3,
                       version = version + 1
                 WHERE id = $1 AND status = $2
                "#,
            )
            .bind(order_id.get())
            .bind(from_status)
            .bind(to_status)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some(from_status),
                    to_status,
                    event,
                    operator_user_id.map(UserId::get),
                    None,
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_signed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        collected_cent: i64,
        recovery_cent: i64,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'completed',
                       collected_cent = collected_cent + $2,
                       recovery_cent = recovery_cent + $3,
                       version = version + 1
                 WHERE id = $1 AND status = 'delivering'
                "#,
            )
            .bind(order_id.get())
            .bind(collected_cent)
            .bind(recovery_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some("delivering"),
                    "completed",
                    "signed",
                    operator_user_id.map(UserId::get),
                    None,
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    fn close_after_rejection<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        reason: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'closed',
                       closed_reason = $2,
                       version = version + 1
                 WHERE id = $1 AND status = 'delivering'
                "#,
            )
            .bind(order_id.get())
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some("delivering"),
                    "closed",
                    "rejected",
                    operator_user_id.map(UserId::get),
                    Some(reason),
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn close_refunded_before_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        reason: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'closed',
                       closed_reason = $3,
                       version = version + 1
                 WHERE id = $1
                   AND status = $2
                   AND status IN ('pending_payment', 'pending_print', 'pending_outbound')
                "#,
            )
            .bind(order_id.get())
            .bind(from_status)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some(from_status),
                    "closed",
                    "refunded_before_outbound",
                    operator_user_id.map(UserId::get),
                    Some(reason),
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn close_after_cancellation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        reason: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET status = 'closed',
                       closed_reason = $3,
                       version = version + 1
                 WHERE id = $1
                   AND status = $2
                   AND status IN ('pending_assign', 'pending_grab', 'pending_delivery', 'delivering')
                "#,
            )
            .bind(order_id.get())
            .bind(from_status)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 1 {
                append_log(
                    tx,
                    order_id,
                    Some(from_status),
                    "closed",
                    "cancelled_after_outbound",
                    operator_user_id.map(UserId::get),
                    Some(reason),
                    request_id,
                )
                .await?;
            }
            Ok(affected)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_refund_success<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        refund_cent: i64,
        lines: &'a [RefundLineSettlement],
        operator_user_id: Option<UserId>,
        _now: DateTime<Utc>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let order_status: String =
                sqlx::query_scalar("SELECT status FROM orders WHERE id = $1 FOR UPDATE")
                    .bind(order_id.get())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

            let affected = sqlx::query(
                r#"
                UPDATE orders
                   SET refunded_cent = refunded_cent + $2,
                       version = version + 1
                 WHERE id = $1
                   AND (CASE WHEN payment_method = 'cod' THEN collected_cent ELSE paid_cent END)
                       - refunded_cent >= $2
                "#,
            )
            .bind(order_id.get())
            .bind(refund_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected != 1 {
                return Ok(0);
            }
            for line in lines {
                let updated = sqlx::query(
                    r#"
                    UPDATE order_items
                       SET returned_qty = returned_qty + $2,
                           refunded_cent = refunded_cent + $3
                     WHERE id = $1
                       AND order_id = $4
                       AND returned_qty + $2 <= qty
                       AND refunded_cent + $3 <= net_amount_cent
                    "#,
                )
                .bind(line.order_item_id)
                .bind(line.returned_qty)
                .bind(line.refund_cent)
                .bind(order_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
                if updated != 1 {
                    return Err(AppError::Internal(format!(
                        "退款订单行更新失败（超可退量/可退额或行不存在）：order_item={}",
                        line.order_item_id
                    )));
                }
            }
            append_log(
                tx,
                order_id,
                Some(order_status.as_str()),
                order_status.as_str(),
                "refunded",
                operator_user_id.map(UserId::get),
                None,
                request_id,
            )
            .await?;
            Ok(affected)
        })
    }

    fn due_payment_order_ids<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        now: DateTime<Utc>,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<OrderId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids: Vec<i64> = sqlx::query_scalar(
                r#"
                SELECT id FROM orders
                 WHERE status = 'pending_payment'
                   AND pay_deadline_at IS NOT NULL
                   AND pay_deadline_at <= $1
                 ORDER BY pay_deadline_at, id
                 LIMIT $2
                "#,
            )
            .bind(now)
            .bind(limit.clamp(1, 500))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(ids.into_iter().map(OrderId::new).collect())
        })
    }

    fn historical_order_counts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<(i64, i64)>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids = warehouse_ids.map(<[i64]>::to_vec);
            let rows = sqlx::query(
                r#"
                SELECT o.warehouse_id, count(DISTINCT o.id) AS order_count
                  FROM orders o
                  JOIN order_items oi ON oi.order_id = o.id
                  JOIN skus s ON s.id = oi.sku_id
                 WHERE s.code = $1
                   AND ($2::bigint[] IS NULL OR o.warehouse_id = ANY($2))
                 GROUP BY o.warehouse_id
                 ORDER BY o.warehouse_id
                "#,
            )
            .bind(sku_code)
            .bind(ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok((
                        row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                        row.try_get("order_count").map_err(map_sqlx_error)?,
                    ))
                })
                .collect()
        })
    }
}

fn page_size(value: i64) -> i64 {
    if value <= 0 { 20 } else { value.min(50) }
}

fn offset(page: i64, requested_size: i64) -> i64 {
    (page.max(1) - 1).saturating_mul(page_size(requested_size))
}

/// 客户侧 5 态 → 主状态集合；未知取值按 422 拒绝，不静默当日志。
fn statuses_for_customer_status(raw: Option<&str>) -> Result<Option<Vec<String>>, AppError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let statuses: &[&str] = match raw {
        "pending_payment" => &["pending_payment"],
        "pending_shipment" => &["pending_print", "pending_outbound"],
        "shipping" => &[
            "pending_assign",
            "pending_grab",
            "pending_delivery",
            "delivering",
        ],
        "completed" => &["completed"],
        "cancelled" => &["cancelled", "closed"],
        other => {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "customer_status",
                format!("未知的客户侧状态：{other}"),
            )]));
        }
    };
    Ok(Some(
        statuses.iter().map(|value| (*value).to_owned()).collect(),
    ))
}

/// 客户侧筛选（状态 / 下单日期区间 / 关键词）。
///
/// 所有条件都叠加在 `o.customer_id = $1` 之后：日期区间与排序命中既有
/// `ix_orders_customer_time (customer_id, placed_at DESC)`，关键词只在该客户的行内过滤，
/// 不会退化成全表扫描。
fn push_customer_order_filters(
    builder: &mut QueryBuilder<'_, Postgres>,
    filter: &OrderListFilter,
    statuses: Option<&Vec<String>>,
) {
    if let Some(statuses) = statuses {
        builder
            .push(" AND o.status = ANY(")
            .push_bind(statuses.clone())
            .push(")");
    }
    if let Some(from) = filter.placed_from {
        builder.push(" AND o.placed_at >= ").push_bind(from);
    }
    if let Some(to) = filter.placed_to_exclusive {
        builder.push(" AND o.placed_at < ").push_bind(to);
    }
    if let Some(warehouse_ids) = filter.scope_warehouse_ids.as_ref() {
        if warehouse_ids.is_empty() {
            builder.push(" AND FALSE");
        } else {
            builder
                .push(" AND o.warehouse_id = ANY(")
                .push_bind(warehouse_ids.clone())
                .push("::bigint[])");
        }
    }
    if let Some(owner) = filter.scope_owner_salesperson {
        builder.push(" AND c.salesperson_id = ").push_bind(owner);
    }
    if let Some(order_owner) = filter.scope_order_salesperson {
        builder
            .push(" AND o.salesperson_id = ")
            .push_bind(order_owner);
    }
    if let Some(placed_after) = filter.scope_placed_after {
        builder.push(" AND o.placed_at >= ").push_bind(placed_after);
    }
    if let Some(keyword) = filter
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        // 按字面量匹配：转义 LIKE 通配符（% / _ / 转义符本身），避免输入被当成通配模式。
        let pattern = format!("%{}%", escape_like_pattern(keyword));
        builder
            .push(" AND (o.order_no ILIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '!' OR o.receiver ILIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '!' OR o.receiver_phone ILIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '!')");
    }
}

/// 将用户输入中的 `!`、`%`、`_` 按 `ESCAPE '!'` 规则转义为字面量。
fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '!' | '%' | '_') {
            out.push('!');
        }
        out.push(ch);
    }
    out
}

fn push_admin_filters(builder: &mut QueryBuilder<'_, Postgres>, filter: &AdminOrderFilter) {
    if let Some(order_no) = filter.order_no.as_deref().filter(|v| !v.trim().is_empty()) {
        builder
            .push(" AND o.order_no = ")
            .push_bind(order_no.trim().to_owned());
    }
    if let Some(from) = filter.placed_from {
        builder.push(" AND o.placed_at >= ").push_bind(from);
    }
    if let Some(to) = filter.placed_to {
        builder.push(" AND o.placed_at <= ").push_bind(to);
    }
    if let Some(company) = filter.company.as_deref().filter(|v| !v.trim().is_empty()) {
        builder
            .push(" AND c.company_name ILIKE ")
            .push_bind(format!("%{}%", company.trim()));
    }
    if let Some(phone) = filter.phone.as_deref().filter(|v| !v.trim().is_empty()) {
        builder
            .push(" AND (c.phone ILIKE ")
            .push_bind(format!("%{}%", phone.trim()))
            .push(" OR o.receiver_phone ILIKE ")
            .push_bind(format!("%{}%", phone.trim()))
            .push(")");
    }
    if let Some(salesperson_id) = filter.salesperson_id {
        builder
            .push(" AND o.salesperson_id = ")
            .push_bind(salesperson_id.get());
    }
    if let Some(warehouse_id) = filter.warehouse_id {
        builder
            .push(" AND o.warehouse_id = ")
            .push_bind(warehouse_id.get());
    }
    if let Some(payment_method) = filter.payment_method.as_deref() {
        builder
            .push(" AND o.payment_method = ")
            .push_bind(payment_method.to_owned());
    }
    if let Some(status) = filter.status.as_deref() {
        builder
            .push(" AND o.status = ")
            .push_bind(status.to_owned());
    }
    match (
        filter.order_ids.as_deref().filter(|ids| !ids.is_empty()),
        filter.order_nos.as_deref().filter(|nos| !nos.is_empty()),
    ) {
        (None, None) => {
            if filter.order_ids.is_some() || filter.order_nos.is_some() {
                builder.push(" AND FALSE");
            }
        }
        (Some(ids), None) => {
            builder
                .push(" AND o.id = ANY(")
                .push_bind(ids.to_vec())
                .push("::bigint[])");
        }
        (None, Some(nos)) => {
            builder
                .push(" AND o.order_no = ANY(")
                .push_bind(nos.to_vec())
                .push("::text[])");
        }
        (Some(ids), Some(nos)) => {
            builder
                .push(" AND (o.id = ANY(")
                .push_bind(ids.to_vec())
                .push("::bigint[]) OR o.order_no = ANY(")
                .push_bind(nos.to_vec())
                .push("::text[]))");
        }
    }
    if let Some(print_status) = filter.print_status.as_deref() {
        match print_status {
            "pending" => {
                builder.push(
                    " AND EXISTS (SELECT 1 FROM delivery_notes n \
                        JOIN delivery_note_versions v ON v.note_id = n.id AND v.status = 'active' \
                       WHERE n.order_id = o.id) \
                      AND NOT EXISTS (SELECT 1 FROM print_jobs pj \
                        JOIN delivery_note_versions v ON v.id = pj.note_version_id \
                        JOIN delivery_notes n ON n.id = v.note_id \
                       WHERE n.order_id = o.id AND v.status = 'active' \
                         AND pj.status IN ('printed','failed'))",
                );
            }
            "printed" => {
                builder.push(
                    " AND EXISTS (SELECT 1 FROM print_jobs pj \
                        JOIN delivery_note_versions v ON v.id = pj.note_version_id \
                        JOIN delivery_notes n ON n.id = v.note_id \
                       WHERE n.order_id = o.id AND v.status = 'active' AND pj.status = 'printed')",
                );
            }
            "failed" => {
                builder.push(
                    " AND EXISTS (SELECT 1 FROM print_jobs pj \
                        JOIN delivery_note_versions v ON v.id = pj.note_version_id \
                        JOIN delivery_notes n ON n.id = v.note_id \
                       WHERE n.order_id = o.id AND v.status = 'active' AND pj.status = 'failed') \
                      AND NOT EXISTS (SELECT 1 FROM print_jobs pj \
                        JOIN delivery_note_versions v ON v.id = pj.note_version_id \
                        JOIN delivery_notes n ON n.id = v.note_id \
                       WHERE n.order_id = o.id AND v.status = 'active' AND pj.status = 'printed')",
                );
            }
            "reprint" => {
                builder.push(
                    " AND EXISTS (SELECT 1 FROM print_jobs pj \
                        JOIN delivery_note_versions v ON v.id = pj.note_version_id \
                        JOIN delivery_notes n ON n.id = v.note_id \
                       WHERE n.order_id = o.id AND pj.is_reprint)",
                );
            }
            "void" => {
                builder.push(
                    " AND EXISTS (SELECT 1 FROM delivery_notes n WHERE n.order_id = o.id) \
                      AND NOT EXISTS (SELECT 1 FROM delivery_note_versions v \
                        JOIN delivery_notes n ON n.id = v.note_id \
                       WHERE n.order_id = o.id AND v.status = 'active')",
                );
            }
            _ => {}
        }
    }
    if filter.cod_overdue {
        builder
            .push(
                " AND o.payment_method = 'cod' \
                  AND o.status NOT IN ('pending_payment','completed','cancelled','closed') \
                  AND o.placed_at < ",
            )
            .push_bind(filter.cod_overdue_before);
    }
    // 四维范围：仓库集合与客户归属由后端注入（AGENTS.md R12）。
    if let Some(warehouse_ids) = &filter.scope.warehouse_ids {
        builder
            .push(" AND o.warehouse_id = ANY(")
            .push_bind(warehouse_ids.clone())
            .push(")");
    }
    if let Some(owner) = filter.scope.owner_salesperson {
        builder
            .push(" AND c.salesperson_id = ")
            .push_bind(owner.get());
    }
    if let Some(order_owner) = filter.scope.order_salesperson {
        builder
            .push(" AND o.salesperson_id = ")
            .push_bind(order_owner.get());
    }
    if let Some(months) = filter.scope.months_limit {
        builder
            .push(" AND o.placed_at >= now() - make_interval(months => ")
            .push_bind(months)
            .push(")");
    }
}

fn map_summary(
    row: &sqlx::postgres::PgRow,
    cod_overdue_before: DateTime<Utc>,
) -> Result<OrderSummaryView, AppError> {
    let status: String = row.try_get("status").map_err(map_sqlx_error)?;
    let payment_method: String = row.try_get("payment_method").map_err(map_sqlx_error)?;
    let placed_at: DateTime<Utc> = row.try_get("placed_at").map_err(map_sqlx_error)?;
    let cod_overdue = payment_method == "cod"
        && !matches!(
            status.as_str(),
            "pending_payment" | "completed" | "cancelled" | "closed"
        )
        && placed_at < cod_overdue_before;
    let note_no: Option<String> = row.try_get("note_no").map_err(map_sqlx_error)?;
    let version_no: Option<i32> = row.try_get("version_no").map_err(map_sqlx_error)?;
    let print_count: i64 = row.try_get("print_count").map_err(map_sqlx_error)?;
    let has_failed_print: bool = row.try_get("has_failed_print").map_err(map_sqlx_error)?;
    let print_status = if note_no.is_none() {
        None
    } else if version_no.is_none() {
        Some("void".to_owned())
    } else if print_count > 0 {
        Some("printed".to_owned())
    } else if has_failed_print {
        Some("failed".to_owned())
    } else {
        Some("pending".to_owned())
    };
    Ok(OrderSummaryView {
        order_id: OrderId::new(row.try_get("id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_status: customer_status_of(&status).to_owned(),
        status,
        channel: row.try_get("channel").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        company_name: row.try_get("company_name").map_err(map_sqlx_error)?,
        salesperson_id: row
            .try_get::<Option<i64>, _>("salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
        payment_method,
        goods_amount_cent: row.try_get("goods_amount_cent").map_err(map_sqlx_error)?,
        discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
        payable_cent: row.try_get("payable_cent").map_err(map_sqlx_error)?,
        paid_cent: row.try_get("paid_cent").map_err(map_sqlx_error)?,
        cod_overdue,
        pay_deadline_at: row.try_get("pay_deadline_at").map_err(map_sqlx_error)?,
        placed_at,
        item_kind_count: row.try_get("item_kind_count").map_err(map_sqlx_error)?,
        total_qty: row.try_get("total_qty").map_err(map_sqlx_error)?,
        print_status,
        note_no,
        version_no,
        print_count,
        last_printed_at: row.try_get("last_printed_at").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}

/// 批量补齐列表行的商品明细（B-04），避免逐单 N+1。
async fn attach_summary_items(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    items: &mut [OrderSummaryView],
) -> Result<(), AppError> {
    if items.is_empty() {
        return Ok(());
    }
    let order_ids: Vec<i64> = items.iter().map(|item| item.order_id.get()).collect();
    let rows = sqlx::query(
        r#"
        SELECT order_id, id AS order_item_id, product_name, spec_text, unit_name, qty,
               unit_price_cent, line_amount_cent
          FROM order_items
         WHERE order_id = ANY($1)
         ORDER BY order_id, id
        "#,
    )
    .bind(&order_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    let mut grouped: std::collections::HashMap<i64, Vec<OrderSummaryItemView>> =
        std::collections::HashMap::new();
    for row in &rows {
        let order_id: i64 = row.try_get("order_id").map_err(map_sqlx_error)?;
        grouped
            .entry(order_id)
            .or_default()
            .push(OrderSummaryItemView {
                order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
                unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
                line_amount_cent: row.try_get("line_amount_cent").map_err(map_sqlx_error)?,
            });
    }
    for item in items.iter_mut() {
        if let Some(list) = grouped.remove(&item.order_id.get()) {
            item.items = list;
        }
    }
    Ok(())
}

fn map_snapshot(row: &sqlx::postgres::PgRow) -> Result<OrderSnapshot, AppError> {
    Ok(OrderSnapshot {
        order_id: OrderId::new(row.try_get("id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        salesperson_id: row
            .try_get::<Option<i64>, _>("salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        payment_method: row.try_get("payment_method").map_err(map_sqlx_error)?,
        payable_cent: row.try_get("payable_cent").map_err(map_sqlx_error)?,
        paid_cent: row.try_get("paid_cent").map_err(map_sqlx_error)?,
        refunded_cent: row.try_get("refunded_cent").map_err(map_sqlx_error)?,
        collected_cent: row.try_get("collected_cent").map_err(map_sqlx_error)?,
        placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
        pay_deadline_at: row.try_get("pay_deadline_at").map_err(map_sqlx_error)?,
    })
}

async fn load_items(
    tx: &mut sqlx::PgConnection,
    order_id: i64,
) -> Result<Vec<OrderLineView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT oi.id, oi.product_name, oi.spec_text, oi.unit_name, oi.factor_to_base, oi.qty,
               oi.unit_price_cent, oi.price_source, oi.line_amount_cent, oi.discount_share_cent,
               oi.net_amount_cent, oi.delivery_fee_cent, oi.returned_qty, oi.refunded_cent,
               sk.base_unit, p.image_keys[1] AS image_key
          FROM order_items oi
          JOIN skus sk ON sk.id = oi.sku_id
          JOIN products p ON p.id = sk.product_id
         WHERE oi.order_id = $1
         ORDER BY oi.id
        "#,
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(OrderLineView {
                order_item_id: row.try_get("id").map_err(map_sqlx_error)?,
                product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                base_unit: row.try_get("base_unit").map_err(map_sqlx_error)?,
                factor_to_base: i64::from(
                    row.try_get::<i32, _>("factor_to_base")
                        .map_err(map_sqlx_error)?,
                ),
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
                unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
                price_source: row.try_get("price_source").map_err(map_sqlx_error)?,
                line_amount_cent: row.try_get("line_amount_cent").map_err(map_sqlx_error)?,
                discount_share_cent: row.try_get("discount_share_cent").map_err(map_sqlx_error)?,
                net_amount_cent: row.try_get("net_amount_cent").map_err(map_sqlx_error)?,
                delivery_fee_cent: row.try_get("delivery_fee_cent").map_err(map_sqlx_error)?,
                returned_qty: row.try_get("returned_qty").map_err(map_sqlx_error)?,
                refunded_cent: row.try_get("refunded_cent").map_err(map_sqlx_error)?,
                image_key: row.try_get("image_key").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

async fn load_coupons(
    tx: &mut sqlx::PgConnection,
    order_id: i64,
) -> Result<Vec<OrderCouponView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT oc.coupon_instance_id, oc.coupon_id, cp.name, oc.face_cent, oc.discount_cent,
               oc.sort_no
          FROM order_coupons oc
          JOIN coupons cp ON cp.id = oc.coupon_id
         WHERE oc.order_id = $1
         ORDER BY oc.sort_no
        "#,
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(OrderCouponView {
                coupon_instance_id: row.try_get("coupon_instance_id").map_err(map_sqlx_error)?,
                coupon_id: row.try_get("coupon_id").map_err(map_sqlx_error)?,
                name: row.try_get("name").map_err(map_sqlx_error)?,
                face_cent: row.try_get("face_cent").map_err(map_sqlx_error)?,
                discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
                sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

async fn load_timeline(
    tx: &mut sqlx::PgConnection,
    order_id: i64,
) -> Result<Vec<OrderTimelineEntry>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT l.created_at, l.event, l.to_status, l.operator_id, i.code AS operator_code
          FROM order_status_logs l
          LEFT JOIN LATERAL (
                SELECT code FROM identities WHERE user_id = l.operator_id ORDER BY id LIMIT 1
          ) i ON true
         WHERE l.order_id = $1
         ORDER BY l.created_at DESC, l.id DESC
        "#,
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(OrderTimelineEntry {
                at: row.try_get("created_at").map_err(map_sqlx_error)?,
                event: row.try_get("event").map_err(map_sqlx_error)?,
                operator: row.try_get("operator_code").map_err(map_sqlx_error)?,
                result: row.try_get("to_status").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn append_log(
    tx: &mut sqlx::PgConnection,
    order_id: OrderId,
    from_status: Option<&str>,
    to_status: &str,
    event: &str,
    operator_id: Option<i64>,
    reason: Option<&str>,
    request_id: Option<&str>,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        INSERT INTO order_status_logs
          (order_id, from_status, to_status, event, operator_id, reason, request_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(order_id.get())
    .bind(from_status)
    .bind(to_status)
    .bind(event)
    .bind(operator_id)
    .bind(reason)
    .bind(request_id)
    .execute(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customer_status_filter_maps_to_primary_statuses() {
        assert_eq!(
            statuses_for_customer_status(Some("pending_shipment")).unwrap(),
            Some(vec![
                "pending_print".to_owned(),
                "pending_outbound".to_owned()
            ])
        );
        assert_eq!(
            statuses_for_customer_status(Some("cancelled")).unwrap(),
            Some(vec!["cancelled".to_owned(), "closed".to_owned()])
        );
        assert!(statuses_for_customer_status(None).unwrap().is_none());
        assert_eq!(
            statuses_for_customer_status(Some("bogus"))
                .unwrap_err()
                .code(),
            "VALIDATION_FAILED"
        );
    }

    #[test]
    fn keyword_like_wildcards_are_escaped() {
        assert_eq!(escape_like_pattern("100%_off!"), "100!%!_off!!");
        assert_eq!(escape_like_pattern("张三"), "张三");
    }

    #[test]
    fn pagination_is_clamped() {
        assert_eq!(page_size(0), 20);
        assert_eq!(page_size(500), 50);
        assert_eq!(offset(3, 20), 40);
        assert_eq!(offset(0, 20), 0);
        assert_eq!(
            offset(i64::MAX, 100),
            i64::MAX,
            "极大 page 饱和不得回绕为负"
        );
    }
}
