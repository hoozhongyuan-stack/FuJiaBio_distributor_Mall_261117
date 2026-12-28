//! 通知仓库（PostgreSQL）：`notifications` / `notification_untouched` 的唯一写入口。
//!
//! 幂等靠库层唯一键：`notifications.dedupe_key` 与
//! `notification_untouched (customer_id, node, order_id)`，重复事件只会命中冲突而不再写。

use sqlx::Row;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, OrderId, TransactionHandle};

use b2b_modules::notify::{
    NewSendAttempt, NotificationCenterItem, NotificationCenterPage, NotificationDraft,
    NotificationRecord, NotificationRepository, NotificationSettingsView, NotificationTemplateView,
    NotificationView, SubscriptionPreferenceView,
};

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
            // 唯一键含 order_id，但 NULL 不参与冲突判定：订单无关（或 NULL）也按
            // (customer_id, node, order_id IS NOT DISTINCT FROM) 幂等，重复事件不新增留痕。
            sqlx::query(
                r#"
                INSERT INTO notification_untouched (customer_id, node, order_id, reason)
                SELECT $1, $2, $3, $4
                 WHERE NOT EXISTS (
                   SELECT 1 FROM notification_untouched
                    WHERE customer_id = $1 AND node = $2
                      AND order_id IS NOT DISTINCT FROM $3
                 )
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

    fn settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<NotificationSettingsView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT inapp_enabled, subscribe_enabled, gateway_mode, updated_by, updated_at
                   FROM notification_settings WHERE id = 1",
            )
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(NotificationSettingsView {
                    inapp_enabled: true,
                    subscribe_enabled: true,
                    gateway_mode: "success".to_owned(),
                    updated_by: None,
                    updated_at: chrono::DateTime::<chrono::Utc>::from_timestamp(0, 0)
                        .unwrap_or_default(),
                });
            };
            Ok(NotificationSettingsView {
                inapp_enabled: row.try_get("inapp_enabled").map_err(map_sqlx_error)?,
                subscribe_enabled: row.try_get("subscribe_enabled").map_err(map_sqlx_error)?,
                gateway_mode: row.try_get("gateway_mode").map_err(map_sqlx_error)?,
                updated_by: row.try_get("updated_by").map_err(map_sqlx_error)?,
                updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
            })
        })
    }

    fn update_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inapp_enabled: bool,
        subscribe_enabled: bool,
        gateway_mode: &'a str,
        updated_by: Option<i64>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<NotificationSettingsView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "INSERT INTO notification_settings
                   (id, inapp_enabled, subscribe_enabled, gateway_mode, updated_by, updated_at)
                 VALUES (1, $1, $2, $3, $4, $5)
                 ON CONFLICT (id) DO UPDATE SET
                   inapp_enabled = EXCLUDED.inapp_enabled,
                   subscribe_enabled = EXCLUDED.subscribe_enabled,
                   gateway_mode = EXCLUDED.gateway_mode,
                   updated_by = EXCLUDED.updated_by,
                   updated_at = EXCLUDED.updated_at
                 RETURNING inapp_enabled, subscribe_enabled, gateway_mode, updated_by, updated_at",
            )
            .bind(inapp_enabled)
            .bind(subscribe_enabled)
            .bind(gateway_mode)
            .bind(updated_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(NotificationSettingsView {
                inapp_enabled: row.try_get("inapp_enabled").map_err(map_sqlx_error)?,
                subscribe_enabled: row.try_get("subscribe_enabled").map_err(map_sqlx_error)?,
                gateway_mode: row.try_get("gateway_mode").map_err(map_sqlx_error)?,
                updated_by: row.try_get("updated_by").map_err(map_sqlx_error)?,
                updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
            })
        })
    }

    fn find_template<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        node: &'a str,
    ) -> BoxFuture<'a, Result<Option<NotificationTemplateView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT node, title, body_template, updated_by, updated_at
                   FROM notification_templates WHERE node = $1",
            )
            .bind(node)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(template_view).transpose()
        })
    }

    fn list_templates<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<NotificationTemplateView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT node, title, body_template, updated_by, updated_at
                   FROM notification_templates ORDER BY node",
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(template_view).collect()
        })
    }

    fn upsert_template<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        node: &'a str,
        title: &'a str,
        body_template: &'a str,
        updated_by: Option<i64>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<NotificationTemplateView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "INSERT INTO notification_templates
                   (node, title, body_template, updated_by, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $5)
                 ON CONFLICT (node) DO UPDATE SET
                   title = EXCLUDED.title,
                   body_template = EXCLUDED.body_template,
                   updated_by = EXCLUDED.updated_by,
                   updated_at = EXCLUDED.updated_at
                 RETURNING node, title, body_template, updated_by, updated_at",
            )
            .bind(node)
            .bind(title)
            .bind(body_template)
            .bind(updated_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            template_view(&row)
        })
    }

    fn find_preference<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &'a str,
    ) -> BoxFuture<'a, Result<Option<SubscriptionPreferenceView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT node, subscribed, authorized_at, updated_at
                   FROM customer_subscription_preferences
                  WHERE customer_id = $1 AND node = $2",
            )
            .bind(customer_id.get())
            .bind(node)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(preference_view).transpose()
        })
    }

    fn list_preferences<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<SubscriptionPreferenceView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT node, subscribed, authorized_at, updated_at
                   FROM customer_subscription_preferences
                  WHERE customer_id = $1 ORDER BY node",
            )
            .bind(customer_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(preference_view).collect()
        })
    }

    fn upsert_preference<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &'a str,
        subscribed: bool,
        now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<SubscriptionPreferenceView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "INSERT INTO customer_subscription_preferences
                   (customer_id, node, subscribed, authorized_at, updated_at)
                 VALUES ($1, $2, $3, CASE WHEN $3 THEN $4 ELSE NULL END, $4)
                 ON CONFLICT (customer_id, node) DO UPDATE SET
                   subscribed = EXCLUDED.subscribed,
                   authorized_at = CASE WHEN EXCLUDED.subscribed
                     THEN $4 ELSE customer_subscription_preferences.authorized_at END,
                   updated_at = $4
                 RETURNING node, subscribed, authorized_at, updated_at",
            )
            .bind(customer_id.get())
            .bind(node)
            .bind(subscribed)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            preference_view(&row)
        })
    }

    fn reserve_send_attempt<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        attempt: &'a NewSendAttempt<'a>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "INSERT INTO notification_send_attempts
                   (notification_id, customer_id, node, order_id, channel, gateway,
                    status, reason, dedupe_key, created_at)
                 VALUES ($1, $2, $3, $4, 'subscribe', $5, 'pending', '', $6, now())
                 ON CONFLICT (dedupe_key) DO NOTHING",
            )
            .bind(attempt.notification_id)
            .bind(attempt.customer_id.get())
            .bind(attempt.node)
            .bind(attempt.order_id.map(OrderId::get))
            .bind(attempt.gateway)
            .bind(attempt.dedupe_key)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn finish_send_attempt<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        dedupe_key: &'a str,
        status: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: i64 = sqlx::query_scalar(
                "UPDATE notification_send_attempts
                    SET status = $2, reason = $3
                  WHERE dedupe_key = $1
                 RETURNING id",
            )
            .bind(dedupe_key)
            .bind(status)
            .bind(reason)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(id)
        })
    }

    fn find_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        notification_id: i64,
    ) -> BoxFuture<'a, Result<Option<NotificationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT id, customer_id, user_id, node, order_id, channel, title, body,
                        status, read_at, created_at, dedupe_key
                   FROM notifications WHERE id = $1",
            )
            .bind(notification_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(notification_record).transpose()
        })
    }

    fn find_by_dedupe<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        dedupe_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<NotificationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT id, customer_id, user_id, node, order_id, channel, title, body,
                        status, read_at, created_at, dedupe_key
                   FROM notifications WHERE dedupe_key = $1",
            )
            .bind(dedupe_key)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(notification_record).transpose()
        })
    }

    fn list_center<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<NotificationCenterPage, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let (total, unread): (i64, i64) = sqlx::query_as(
                "SELECT count(*)::bigint,
                        count(*) FILTER (WHERE read_at IS NULL)::bigint
                   FROM notifications
                  WHERE customer_id = $1 AND user_id IS NULL",
            )
            .bind(customer_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                "SELECT id, node, title, body, status, order_id, read_at, created_at
                   FROM notifications
                  WHERE customer_id = $1 AND user_id IS NULL
                  ORDER BY created_at DESC, id DESC
                  LIMIT $2 OFFSET $3",
            )
            .bind(customer_id.get())
            .bind(page_size)
            .bind((page - 1).max(0) * page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(center_item)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total, unread))
        })
    }

    fn mark_read<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        notification_id: i64,
        customer_id: CustomerId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Option<NotificationCenterItem>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "UPDATE notifications
                    SET read_at = COALESCE(read_at, $3)
                  WHERE id = $1 AND customer_id = $2 AND user_id IS NULL
                 RETURNING id, node, title, body, status, order_id, read_at, created_at",
            )
            .bind(notification_id)
            .bind(customer_id.get())
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(center_item).transpose()
        })
    }
}

fn template_view(row: &sqlx::postgres::PgRow) -> Result<NotificationTemplateView, AppError> {
    Ok(NotificationTemplateView {
        node: row.try_get("node").map_err(map_sqlx_error)?,
        title: row.try_get("title").map_err(map_sqlx_error)?,
        body_template: row.try_get("body_template").map_err(map_sqlx_error)?,
        updated_by: row.try_get("updated_by").map_err(map_sqlx_error)?,
        updated_at: Some(row.try_get("updated_at").map_err(map_sqlx_error)?),
        custom: true,
    })
}

fn preference_view(row: &sqlx::postgres::PgRow) -> Result<SubscriptionPreferenceView, AppError> {
    Ok(SubscriptionPreferenceView {
        node: row.try_get("node").map_err(map_sqlx_error)?,
        subscribed: row.try_get("subscribed").map_err(map_sqlx_error)?,
        authorized_at: row.try_get("authorized_at").map_err(map_sqlx_error)?,
        updated_at: Some(row.try_get("updated_at").map_err(map_sqlx_error)?),
    })
}

fn notification_record(row: &sqlx::postgres::PgRow) -> Result<NotificationRecord, AppError> {
    Ok(NotificationRecord {
        notification_id: row.try_get("id").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        user_id: row.try_get("user_id").map_err(map_sqlx_error)?,
        node: row.try_get("node").map_err(map_sqlx_error)?,
        order_id: row
            .try_get::<Option<i64>, _>("order_id")
            .map_err(map_sqlx_error)?
            .map(OrderId::new),
        channel: row.try_get("channel").map_err(map_sqlx_error)?,
        title: row.try_get("title").map_err(map_sqlx_error)?,
        body: row.try_get("body").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        read_at: row.try_get("read_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        dedupe_key: row.try_get("dedupe_key").map_err(map_sqlx_error)?,
    })
}

fn center_item(row: &sqlx::postgres::PgRow) -> Result<NotificationCenterItem, AppError> {
    let read_at: Option<chrono::DateTime<chrono::Utc>> =
        row.try_get("read_at").map_err(map_sqlx_error)?;
    Ok(NotificationCenterItem {
        notification_id: row.try_get("id").map_err(map_sqlx_error)?,
        node: row.try_get("node").map_err(map_sqlx_error)?,
        title: row.try_get("title").map_err(map_sqlx_error)?,
        body: row.try_get("body").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        order_id: row
            .try_get::<Option<i64>, _>("order_id")
            .map_err(map_sqlx_error)?
            .map(OrderId::new),
        is_read: read_at.is_some(),
        read_at,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}
