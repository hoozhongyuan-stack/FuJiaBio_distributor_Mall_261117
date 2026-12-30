//! 支付仓库（PostgreSQL）：`payments` / `payment_notifications` 的唯一读写口。
//!
//! 锁序（AGENTS.md R3）：支付单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 券实例。
//! 回调先插 `payment_notifications` 唯一键再处理，避免重复通知并发写同一结论。

use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, OrderId, PaymentId, TransactionHandle};

use b2b_modules::payment::{
    NewNotification, NewPayment, NotificationResult, PaymentRecord, PaymentRepository,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 支付单列（含订单单号与客户，便于越权判定）。
const PAYMENT_COLUMNS: &str = "p.id, p.payment_no, p.order_id, o.order_no, o.customer_id, \
     p.channel, p.amount_cent, p.status, p.out_trade_no, p.transaction_id, p.paid_at, \
     p.created_at";

/// 支付仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgPayments;

impl PaymentRepository for PgPayments {
    fn find_inflight<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS}
                   FROM payments p
                   JOIN orders o ON o.id = p.order_id
                  WHERE p.order_id = $1 AND p.status IN ('created','pending','unknown')
                  ORDER BY p.id DESC
                  LIMIT 1"
            ))
            .bind(order_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_payment).transpose()
        })
    }

    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPayment,
    ) -> BoxFuture<'a, Result<PaymentRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no, config_version)
                VALUES ($1, $2, $3, $4, 'created', $5, $6)
                RETURNING id, created_at
                "#,
            )
            .bind(&input.payment_no)
            .bind(input.order_id.get())
            .bind(&input.channel)
            .bind(input.amount_cent)
            .bind(&input.out_trade_no)
            .bind(input.config_version)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(PaymentRecord {
                payment_id: PaymentId::new(row.try_get("id").map_err(map_sqlx_error)?),
                payment_no: input.payment_no.clone(),
                order_id: input.order_id,
                order_no: input.order_no.clone(),
                customer_id: input.customer_id,
                channel: input.channel.clone(),
                amount_cent: input.amount_cent,
                status: "created".to_owned(),
                out_trade_no: input.out_trade_no.clone(),
                transaction_id: None,
                paid_at: None,
                created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
            })
        })
    }

    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS}
                   FROM payments p
                   JOIN orders o ON o.id = p.order_id
                  WHERE p.payment_no = $1"
            ))
            .bind(payment_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_payment).transpose()
        })
    }

    fn lock_by_out_trade_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS}
                   FROM payments p
                   JOIN orders o ON o.id = p.order_id
                  WHERE p.out_trade_no = $1
                    FOR UPDATE OF p"
            ))
            .bind(out_trade_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_payment).transpose()
        })
    }

    fn transition<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_id: PaymentId,
        from: &'a [&'a str],
        to: &'a str,
        transaction_id: Option<&'a str>,
        paid_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let from: Vec<String> = from.iter().map(|value| (*value).to_owned()).collect();
            let affected = sqlx::query(
                r#"
                UPDATE payments
                   SET status = $3,
                       transaction_id = COALESCE($4, transaction_id),
                       paid_at = COALESCE($5, paid_at),
                       updated_at = now()
                 WHERE id = $1 AND status = ANY($2)
                "#,
            )
            .bind(payment_id.get())
            .bind(&from)
            .bind(to)
            .bind(transaction_id)
            .bind(paid_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn insert_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewNotification,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                INSERT INTO payment_notifications
                  (notification_key, payment_id, out_trade_no, verified, payload_sha256)
                VALUES ($1, $2, $3, $4, $5)
                ON CONFLICT (notification_key) DO NOTHING
                "#,
            )
            .bind(&input.notification_key)
            .bind(input.payment_id.map(PaymentId::get))
            .bind(&input.out_trade_no)
            .bind(input.verified)
            .bind(&input.payload_sha256)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn finish_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        notification_key: &'a str,
        payment_id: Option<PaymentId>,
        result: NotificationResult,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                UPDATE payment_notifications
                   SET result = $2,
                       payment_id = COALESCE($3, payment_id),
                       processed_at = now()
                 WHERE notification_key = $1
                "#,
            )
            .bind(notification_key)
            .bind(result.as_str())
            .bind(payment_id.map(PaymentId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn list_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<PaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS}
                   FROM payments p
                   JOIN orders o ON o.id = p.order_id
                  WHERE p.order_id = $1
                  ORDER BY p.id"
            ))
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_payment).collect()
        })
    }

    fn has_succeeded<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM payments WHERE order_id = $1 AND status = 'succeeded')",
            )
            .bind(order_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn find_succeeded_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {PAYMENT_COLUMNS}
                   FROM payments p
                   JOIN orders o ON o.id = p.order_id
                  WHERE p.order_id = $1 AND p.status = 'succeeded'
                  ORDER BY p.id DESC
                  LIMIT 1"
            ))
            .bind(order_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_payment).transpose()
        })
    }
}

fn map_payment(row: &sqlx::postgres::PgRow) -> Result<PaymentRecord, AppError> {
    Ok(PaymentRecord {
        payment_id: PaymentId::new(row.try_get("id").map_err(map_sqlx_error)?),
        payment_no: row.try_get("payment_no").map_err(map_sqlx_error)?,
        order_id: OrderId::new(row.try_get("order_id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        channel: row.try_get("channel").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        out_trade_no: row.try_get("out_trade_no").map_err(map_sqlx_error)?,
        transaction_id: row.try_get("transaction_id").map_err(map_sqlx_error)?,
        paid_at: row.try_get("paid_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}
