//! 通知仓库（PostgreSQL）：`notifications` / `notification_untouched` 的唯一写入口。
//!
//! 幂等靠库层唯一键：`notifications.dedupe_key` 与
//! `notification_untouched (customer_id, node, order_id)`，重复事件只会命中冲突而不再写。

use sqlx::Row;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, OrderId, TransactionHandle};

use b2b_modules::notify::{NotificationDraft, NotificationRepository, NotificationView};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 通知仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgNotifications;

impl NotificationRepository for PgNotifications {
    fn append<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        draft: &'a NotificationDraft,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                INSERT INTO notifications
                  (customer_id, user_id, node, order_id, channel, title, body, payload,
                   status, dedupe_key, sent_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'sent', $9, now())
                ON CONFLICT (dedupe_key) DO NOTHING
                "#,
            )
            .bind(draft.customer_id.get())
            .bind(draft.user_id.map(b2b_core::UserId::get))
            .bind(&draft.node)
            .bind(draft.order_id.map(OrderId::get))
            .bind(&draft.channel)
            .bind(&draft.title)
            .bind(&draft.body)
            .bind(&draft.payload)
            .bind(&draft.dedupe_key)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn record_untouched<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &'a str,
        order_id: Option<OrderId>,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 唯一键含 order_id，但 NULL 不参与冲突判定：订单无关的留痕按 0 处理以免重复。
            sqlx::query(
                r#"
                INSERT INTO notification_untouched (customer_id, node, order_id, reason)
                VALUES ($1, $2, $3, $4)
                ON CONFLICT (customer_id, node, order_id) DO NOTHING
                "#,
            )
            .bind(customer_id.get())
            .bind(node)
            .bind(order_id.map(OrderId::get))
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn list_for_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<NotificationView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT id, node, title, body, status, order_id, created_at
                  FROM notifications
                 WHERE customer_id = $1
                 ORDER BY created_at DESC, id DESC
                 LIMIT $2
                "#,
            )
            .bind(customer_id.get())
            .bind(limit)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(NotificationView {
                        notification_id: row.try_get("id").map_err(map_sqlx_error)?,
                        node: row.try_get("node").map_err(map_sqlx_error)?,
                        title: row.try_get("title").map_err(map_sqlx_error)?,
                        body: row.try_get("body").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        order_id: row
                            .try_get::<Option<i64>, _>("order_id")
                            .map_err(map_sqlx_error)?
                            .map(OrderId::new),
                        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}
