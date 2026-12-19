//! 退款仓库（PostgreSQL，M3-09 只落 `pending` 退款待办，执行归 M4）。
//!
//! 只做一件事：把端口参数转成 SQL。退款单号与 `out_refund_no` 由用例层取号后传入，
//! 本层不取号、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};

use b2b_modules::{NewPendingRefund, RefundRepository};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 退款仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgRefunds;

impl RefundRepository for PgRefunds {
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPendingRefund,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let refund_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO refunds
                  (refund_no, order_id, amount_cent, channel, status, out_refund_no)
                VALUES ($1, $2, $3, $4, 'pending', $5)
                RETURNING id
                "#,
            )
            .bind(&input.refund_no)
            .bind(input.order_id.get())
            .bind(input.amount_cent)
            .bind(&input.channel)
            .bind(&input.out_refund_no)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(refund_id)
        })
    }
}
