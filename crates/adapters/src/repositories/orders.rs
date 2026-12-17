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
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _order_no: &'a DocumentNo,
        _input: &'a SubmitOrderInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("trade::submit_order")) })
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
