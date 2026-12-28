//! 退款仓库（PostgreSQL，M3-09 只落 `pending` 退款待办；M4-04 补齐退款执行）。
//!
//! 只做一件事：把端口参数转成 SQL。退款单号与 `out_refund_no` 由用例层取号后传入，
//! 本层不取号、不开事务；锁序由用例层保证（退款单 → 订单 → 售后单 → 券实例）。

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::postgres::Postgres;
use sqlx::{QueryBuilder, Row};

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, IdentityId, OrderId, TransactionHandle};

use b2b_modules::payment::NotificationResult;
use b2b_modules::{
    NewPendingRefund, NewRefundNotification, NewRefundRecord, RefundExecutionRepository,
    RefundListFilter, RefundNotificationRecord, RefundRecord, RefundRepository,
};

use crate::pg::{downcast_tx, map_sqlx_error};

const REFUND_SELECT: &str = r#"
    SELECT r.id, r.refund_no, r.order_id, o.order_no, o.customer_id, r.after_sale_id,
           a.after_sale_no, r.amount_cent, r.channel, r.status, r.out_refund_no,
           r.refund_id AS channel_refund_id, r.fail_reason, r.attempt_no,
           r.previous_refund_id, r.initiated_by, r.refund_person, r.payee,
           r.voucher_file_id, r.offline_paid_date, r.remark, r.confirmed_by,
           r.confirmed_at, r.created_at, r.finished_at, r.updated_at,
           o.warehouse_id AS scope_warehouse_id,
           c.salesperson_id AS customer_salesperson_id,
           o.salesperson_id AS order_salesperson_id,
           o.placed_at AS order_placed_at
      FROM refunds r
      JOIN orders o ON o.id = r.order_id
      JOIN customers c ON c.id = o.customer_id
      LEFT JOIN after_sales a ON a.id = r.after_sale_id
"#;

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

impl RefundExecutionRepository for PgRefunds {
    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewRefundRecord,
    ) -> BoxFuture<'a, Result<RefundRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO refunds
                  (refund_no, order_id, after_sale_id, amount_cent, channel, status,
                   out_refund_no, attempt_no, previous_refund_id, initiated_by,
                   refund_person, payee, voucher_file_id, offline_paid_date, remark)
                VALUES ($1, $2, $3, $4, $5, 'pending', $6, $7, $8, $9, $10, $11, $12, $13, $14)
                RETURNING id
                "#,
            )
            .bind(&input.refund_no)
            .bind(input.order_id.get())
            .bind(input.after_sale_id)
            .bind(input.amount_cent)
            .bind(&input.channel)
            .bind(&input.out_refund_no)
            .bind(input.attempt_no)
            .bind(input.previous_refund_id)
            .bind(input.initiated_by)
            .bind(&input.refund_person)
            .bind(&input.payee)
            .bind(input.voucher_file_id)
            .bind(input.offline_paid_date)
            .bind(&input.remark)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let row = sqlx::query(&format!("{REFUND_SELECT} WHERE r.id = $1"))
                .bind(id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            map_record(&row)
        })
    }

    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{REFUND_SELECT} WHERE r.refund_no = $1"))
                .bind(refund_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let mut record = map_record(&row)?;
            record.notifications = load_notifications(&mut *tx, record.refund_id).await?;
            Ok(Some(record))
        })
    }

    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM refunds WHERE refund_no = $1 FOR UPDATE")
                    .bind(refund_no)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{REFUND_SELECT} WHERE r.refund_no = $1"))
                .bind(refund_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            map_record(&row).map(Some)
        })
    }

    fn lock_by_out_refund_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM refunds WHERE out_refund_no = $1 FOR UPDATE")
                    .bind(out_refund_no)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{REFUND_SELECT} WHERE r.out_refund_no = $1"))
                .bind(out_refund_no)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            map_record(&row).map(Some)
        })
    }

    fn latest_for_after_sale<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{REFUND_SELECT} WHERE r.after_sale_id = $1 ORDER BY r.attempt_no DESC, r.id DESC LIMIT 1"
            ))
            .bind(after_sale_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_record).transpose()
        })
    }

    fn list<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a RefundListFilter,
    ) -> BoxFuture<'a, Result<(Vec<RefundRecord>, i64), AppError>> {
        Box::pin(async move {
            if matches!(&filter.scope_warehouse_ids, Some(ids) if ids.is_empty()) {
                return Ok((Vec::new(), 0));
            }
            let tx = downcast_tx(tx)?;
            let mut count: QueryBuilder<Postgres> = QueryBuilder::new(
                "SELECT count(*) FROM refunds r JOIN orders o ON o.id = r.order_id \
                 JOIN customers c ON c.id = o.customer_id \
                 LEFT JOIN after_sales a ON a.id = r.after_sale_id WHERE 1 = 1",
            );
            push_filters(&mut count, filter);
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> =
                QueryBuilder::new(format!("{REFUND_SELECT} WHERE 1 = 1"));
            push_filters(&mut query, filter);
            let size = page_size(filter.page_size);
            query
                .push(" ORDER BY r.created_at DESC, r.id DESC LIMIT ")
                .push_bind(size)
                .push(" OFFSET ")
                .push_bind(offset(filter.page, size));
            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let records = rows.iter().map(map_record).collect::<Result<Vec<_>, _>>()?;
            Ok((records, total))
        })
    }

    fn mark_channel_result<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_id: i64,
        from_statuses: &'a [&'a str],
        to_status: &'a str,
        channel_refund_id: Option<&'a str>,
        fail_reason: Option<&'a str>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let from: Vec<String> = from_statuses.iter().map(|s| (*s).to_owned()).collect();
            let affected = sqlx::query(
                r#"
                UPDATE refunds
                   SET status = $3,
                       refund_id = COALESCE($4, refund_id),
                       fail_reason = COALESCE($5, fail_reason),
                       finished_at = CASE WHEN $3 = 'failed' THEN COALESCE(finished_at, $6)
                                          ELSE finished_at END,
                       updated_at = $6
                 WHERE id = $1 AND status = ANY($2)
                "#,
            )
            .bind(refund_id)
            .bind(&from)
            .bind(to_status)
            .bind(channel_refund_id)
            .bind(fail_reason)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn mark_succeeded<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_id: i64,
        channel_refund_id: Option<&'a str>,
        confirmed_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE refunds
                   SET status = 'succeeded',
                       refund_id = COALESCE($2, refund_id),
                       fail_reason = NULL,
                       confirmed_by = COALESCE($3, confirmed_by),
                       confirmed_at = CASE WHEN $3 IS NOT NULL THEN $4 ELSE confirmed_at END,
                       finished_at = $4,
                       updated_at = $4
                 WHERE id = $1 AND status IN ('pending', 'processing', 'unknown')
                "#,
            )
            .bind(refund_id)
            .bind(channel_refund_id)
            .bind(confirmed_by)
            .bind(now)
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
        input: &'a NewRefundNotification,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                INSERT INTO refund_notifications
                  (notification_key, refund_id, out_refund_no, verified, payload_sha256)
                VALUES ($1, $2, $3, $4, $5)
                ON CONFLICT (notification_key) DO NOTHING
                "#,
            )
            .bind(&input.notification_key)
            .bind(input.refund_id)
            .bind(&input.out_refund_no)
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
        refund_id: Option<i64>,
        result: NotificationResult,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                UPDATE refund_notifications
                   SET result = $2,
                       refund_id = COALESCE($3, refund_id),
                       processed_at = now()
                 WHERE notification_key = $1
                "#,
            )
            .bind(notification_key)
            .bind(result.as_str())
            .bind(refund_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn notifications_for_refund<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_id: i64,
    ) -> BoxFuture<'a, Result<Vec<RefundNotificationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_notifications(&mut *tx, refund_id).await
        })
    }
}

fn push_filters(builder: &mut QueryBuilder<'_, Postgres>, filter: &RefundListFilter) {
    if let Some(status) = &filter.status {
        builder.push(" AND r.status = ").push_bind(status.clone());
    }
    if let Some(channel) = &filter.channel {
        builder.push(" AND r.channel = ").push_bind(channel.clone());
    }
    if let Some(order_no) = &filter.order_no {
        builder
            .push(" AND o.order_no = ")
            .push_bind(order_no.clone());
    }
    if let Some(after_sale_no) = &filter.after_sale_no {
        builder
            .push(" AND a.after_sale_no = ")
            .push_bind(after_sale_no.clone());
    }
    if let Some(ids) = &filter.scope_warehouse_ids {
        builder
            .push(" AND o.warehouse_id = ANY(")
            .push_bind(ids.clone())
            .push(")");
    }
    if let Some(owner) = filter.owner_salesperson {
        builder.push(" AND c.salesperson_id = ").push_bind(owner);
    }
    if let Some(after) = filter.placed_after {
        builder.push(" AND o.placed_at >= ").push_bind(after);
    }
}

fn page_size(value: i64) -> i64 {
    if value <= 0 { 20 } else { value.min(100) }
}

fn offset(page: i64, size: i64) -> i64 {
    b2b_core::pagination::page_offset(page, size)
}

fn map_record(row: &sqlx::postgres::PgRow) -> Result<RefundRecord, AppError> {
    Ok(RefundRecord {
        refund_id: row.try_get("id").map_err(map_sqlx_error)?,
        refund_no: row.try_get("refund_no").map_err(map_sqlx_error)?,
        order_id: OrderId::new(row.try_get("order_id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        after_sale_id: row.try_get("after_sale_id").map_err(map_sqlx_error)?,
        after_sale_no: row.try_get("after_sale_no").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        channel: row.try_get("channel").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        out_refund_no: row.try_get("out_refund_no").map_err(map_sqlx_error)?,
        channel_refund_id: row.try_get("channel_refund_id").map_err(map_sqlx_error)?,
        fail_reason: row.try_get("fail_reason").map_err(map_sqlx_error)?,
        attempt_no: row.try_get("attempt_no").map_err(map_sqlx_error)?,
        previous_refund_id: row.try_get("previous_refund_id").map_err(map_sqlx_error)?,
        initiated_by: row.try_get("initiated_by").map_err(map_sqlx_error)?,
        refund_person: row.try_get("refund_person").map_err(map_sqlx_error)?,
        payee: row.try_get("payee").map_err(map_sqlx_error)?,
        voucher_file_id: row.try_get("voucher_file_id").map_err(map_sqlx_error)?,
        offline_paid_date: row
            .try_get::<Option<NaiveDate>, _>("offline_paid_date")
            .map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        finished_at: row.try_get("finished_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
        scope_warehouse_id: row.try_get("scope_warehouse_id").map_err(map_sqlx_error)?,
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("order_placed_at").map_err(map_sqlx_error)?,
        notifications: Vec::new(),
    })
}

async fn load_notifications(
    tx: &mut sqlx::PgConnection,
    refund_id: i64,
) -> Result<Vec<RefundNotificationRecord>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT notification_key, refund_id, out_refund_no, verified, result, payload_sha256
          FROM refund_notifications
         WHERE refund_id = $1
         ORDER BY id
        "#,
    )
    .bind(refund_id)
    .fetch_all(tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(RefundNotificationRecord {
                notification_key: row.try_get("notification_key").map_err(map_sqlx_error)?,
                refund_id: row.try_get("refund_id").map_err(map_sqlx_error)?,
                out_refund_no: row.try_get("out_refund_no").map_err(map_sqlx_error)?,
                verified: row.try_get("verified").map_err(map_sqlx_error)?,
                result: row.try_get("result").map_err(map_sqlx_error)?,
                payload_sha256: row.try_get("payload_sha256").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}
