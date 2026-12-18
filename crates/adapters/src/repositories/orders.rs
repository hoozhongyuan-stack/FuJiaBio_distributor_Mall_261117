//! 订单仓库（PostgreSQL）。
//!
//! M0 只实现「预分配订单 id」：库存预留要先拿到 order_id 才能写预留行，
//! 因此 id 必须在落单之前分配（序列值不回滚，允许跳号，不允许重复）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, DocumentNo, OrderId, TransactionHandle};

use b2b_modules::{OrderRepository, SubmitOrderInput};

use crate::pg::{downcast_tx, map_sqlx_error};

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
            .bind(input.salesperson_id.map(b2b_core::IdentityId::get))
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

    fn cancel_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a DocumentNo,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("trade::cancel_order")) })
    }

    fn count_historical_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let count: i64 = sqlx::query_scalar(
                r#"
                SELECT count(DISTINCT o.id)
                  FROM orders o
                  JOIN order_items oi ON oi.order_id = o.id
                  JOIN skus s ON s.id = oi.sku_id
                 WHERE s.code = $1
                "#,
            )
            .bind(sku_code)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(count)
        })
    }
}
