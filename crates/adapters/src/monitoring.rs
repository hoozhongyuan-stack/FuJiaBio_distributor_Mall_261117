//! G5-5 最小监控快照：从现有业务表与审计表只读聚合 Prometheus 指标原始值。
//!
//! 只做 `SELECT`，不新建表、不写业务数据；所有阈值参数由调用方传入，
//! 本模块不读取环境变量、不输出任何连接串或业务明细。

use std::collections::BTreeMap;
use std::time::Duration;

use sqlx::Row;
use sqlx::postgres::PgPool;

/// 与 worker 环境变量对齐的监控策略参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitoringPolicy {
    pub export_stale_seconds: i64,
    pub export_max_attempts: i32,
    pub archive_stale_seconds: i64,
}

impl Default for MonitoringPolicy {
    fn default() -> Self {
        Self {
            export_stale_seconds: 600,
            export_max_attempts: 3,
            archive_stale_seconds: 600,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MonitoringSnapshot {
    pub schema_version: Option<i64>,
    pub outbox: OutboxMetrics,
    pub notifications: NotificationMetrics,
    pub exports: ExportMetrics,
    pub archives: ArchiveMetrics,
    pub reports: ReportMetrics,
    pub access_denied: AccessDeniedMetrics,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutboxMetrics {
    pub rows: Vec<OutboxStatusRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutboxStatusRow {
    pub event_class: String,
    pub status: String,
    pub count: i64,
    pub oldest_pending_age_seconds: f64,
    pub lease_expired: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotificationMetrics {
    pub attempts: Vec<NotificationAttemptRow>,
    pub untouched: Vec<NotificationUntouchedRow>,
    pub settings: Option<NotificationSettingsRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotificationAttemptRow {
    pub status: String,
    pub gateway: String,
    pub current: i64,
    pub w5m: i64,
    pub w1h: i64,
    pub w24h: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotificationUntouchedRow {
    pub reason: String,
    pub w5m: i64,
    pub w1h: i64,
    pub w24h: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotificationSettingsRow {
    pub inapp_enabled: bool,
    pub subscribe_enabled: bool,
    pub gateway_mode: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportMetrics {
    pub by_status: BTreeMap<String, i64>,
    pub failed_w5m: i64,
    pub failed_w1h: i64,
    pub failed_w24h: i64,
    pub retry_exhausted: i64,
    pub retry_exhausted_w5m: i64,
    pub retry_exhausted_w1h: i64,
    pub retry_exhausted_w24h: i64,
    pub stale_running: i64,
    pub oldest_running_age_seconds: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArchiveMetrics {
    pub by_status: BTreeMap<String, i64>,
    pub failed_w5m: i64,
    pub failed_w1h: i64,
    pub failed_w24h: i64,
    pub reclaimed_w5m: i64,
    pub reclaimed_w1h: i64,
    pub reclaimed_w24h: i64,
    pub stale_running: i64,
    pub oldest_running_age_seconds: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReportMetrics {
    pub daily_orders_rows: i64,
    pub daily_orders_latest_rebuilt_epoch: i64,
    pub daily_orders_latest_rebuilt_age_seconds: f64,
    pub daily_stock_rows: i64,
    pub daily_stock_latest_rebuilt_epoch: i64,
    pub daily_stock_latest_rebuilt_age_seconds: f64,
    pub rebuild_success_w5m: i64,
    pub rebuild_success_w1h: i64,
    pub rebuild_success_w24h: i64,
    pub snapshot_confirmed_w5m: i64,
    pub snapshot_confirmed_w1h: i64,
    pub snapshot_confirmed_w24h: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccessDeniedMetrics {
    pub w5m: i64,
    pub w1h: i64,
    pub w24h: i64,
}

/// 采集一次监控快照；任一查询失败或超时均返回错误，由调用方把
/// `b2b_metrics_scrape_success` / `b2b_health_ready` 置 0，不输出半截假数据。
pub async fn fetch_snapshot(
    pool: &PgPool,
    policy: &MonitoringPolicy,
    notification_events: &[&str],
) -> Result<MonitoringSnapshot, sqlx::Error> {
    let schema_version = fetch_schema_version(pool).await?;
    let outbox = fetch_outbox(pool, notification_events).await?;
    let notifications = fetch_notifications(pool).await?;
    let exports = fetch_exports(pool, policy).await?;
    let archives = fetch_archives(pool, policy).await?;
    let reports = fetch_reports(pool).await?;
    let access_denied = fetch_access_denied(pool).await?;

    Ok(MonitoringSnapshot {
        schema_version,
        outbox,
        notifications,
        exports,
        archives,
        reports,
        access_denied,
    })
}

/// 带总超时的采集入口（`/metrics` 使用 2s 上限）。
pub async fn fetch_snapshot_with_timeout(
    pool: &PgPool,
    timeout: Duration,
    policy: &MonitoringPolicy,
    notification_events: &[&str],
) -> Result<MonitoringSnapshot, sqlx::Error> {
    tokio::time::timeout(timeout, fetch_snapshot(pool, policy, notification_events))
        .await
        .unwrap_or_else(|_| Err(sqlx::Error::PoolTimedOut))
}

async fn fetch_schema_version(pool: &PgPool) -> Result<Option<i64>, sqlx::Error> {
    let has_table: bool =
        sqlx::query_scalar("SELECT to_regclass('public.schema_migrations') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !has_table {
        return Ok(None);
    }
    let version: Option<i64> = sqlx::query_scalar("SELECT max(version) FROM schema_migrations")
        .fetch_one(pool)
        .await?;
    Ok(version)
}

async fn fetch_outbox(
    pool: &PgPool,
    notification_events: &[&str],
) -> Result<OutboxMetrics, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT
            event_type,
            status,
            count(*)::bigint AS event_count,
            COALESCE(
                MAX(EXTRACT(EPOCH FROM (now() - available_at)))
                    FILTER (WHERE status = 'pending' AND available_at <= now()),
                0
            )::double precision AS oldest_age,
            COUNT(*) FILTER (
                WHERE status = 'processing' AND lease_until IS NOT NULL AND lease_until < now()
            )::bigint AS lease_expired
        FROM outbox_events
        WHERE status IN ('pending', 'processing', 'failed')
        GROUP BY event_type, status
        "#,
    )
    .fetch_all(pool)
    .await?;

    #[derive(Default)]
    struct Acc {
        count: i64,
        oldest_age: f64,
        lease_expired: i64,
    }
    let mut acc: BTreeMap<(String, String), Acc> = BTreeMap::new();
    for class in ["notification", "other"] {
        for status in ["pending", "processing", "failed"] {
            acc.insert((class.to_owned(), status.to_owned()), Acc::default());
        }
    }

    for row in rows {
        let event_type: String = row.try_get("event_type")?;
        let status: String = row.try_get("status")?;
        let count: i64 = row.try_get("event_count")?;
        let oldest_age: f64 = row.try_get("oldest_age")?;
        let lease_expired: i64 = row.try_get("lease_expired")?;
        let class = if notification_events.contains(&event_type.as_str()) {
            "notification"
        } else {
            "other"
        };
        let entry = acc.entry((class.to_owned(), status)).or_default();
        entry.count += count;
        if oldest_age.is_finite() {
            entry.oldest_age = entry.oldest_age.max(oldest_age);
        }
        entry.lease_expired += lease_expired;
    }

    let rows = acc
        .into_iter()
        .map(|((event_class, status), value)| OutboxStatusRow {
            event_class,
            status,
            count: value.count,
            oldest_pending_age_seconds: value.oldest_age.max(0.0),
            lease_expired: value.lease_expired,
        })
        .collect();
    Ok(OutboxMetrics { rows })
}

async fn fetch_notifications(pool: &PgPool) -> Result<NotificationMetrics, sqlx::Error> {
    let attempt_rows = sqlx::query(
        r#"
        SELECT
            status,
            gateway,
            count(*)::bigint AS current,
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM notification_send_attempts
        GROUP BY status, gateway
        ORDER BY gateway, status
        "#,
    )
    .fetch_all(pool)
    .await?;
    let mut attempts = Vec::with_capacity(attempt_rows.len());
    for row in attempt_rows {
        attempts.push(NotificationAttemptRow {
            status: row.try_get("status")?,
            gateway: row.try_get("gateway")?,
            current: row.try_get("current")?,
            w5m: row.try_get("w5m")?,
            w1h: row.try_get("w1h")?,
            w24h: row.try_get("w24h")?,
        });
    }

    let untouched_rows = sqlx::query(
        r#"
        SELECT
            CASE
                WHEN reason IN (
                    'not_authorized', 'no_subscription', 'subscribe_disabled',
                    'gateway_disabled', 'send_failed'
                ) THEN reason
                ELSE 'other'
            END AS reason,
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM notification_untouched
        GROUP BY 1
        ORDER BY 1
        "#,
    )
    .fetch_all(pool)
    .await?;
    let mut untouched = Vec::with_capacity(untouched_rows.len());
    for row in untouched_rows {
        untouched.push(NotificationUntouchedRow {
            reason: row.try_get("reason")?,
            w5m: row.try_get("w5m")?,
            w1h: row.try_get("w1h")?,
            w24h: row.try_get("w24h")?,
        });
    }

    let settings = sqlx::query(
        "SELECT inapp_enabled, subscribe_enabled, gateway_mode FROM notification_settings WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?
    .map(|row| -> Result<NotificationSettingsRow, sqlx::Error> {
        Ok(NotificationSettingsRow {
            inapp_enabled: row.try_get("inapp_enabled")?,
            subscribe_enabled: row.try_get("subscribe_enabled")?,
            gateway_mode: row.try_get("gateway_mode")?,
        })
    })
    .transpose()?;

    Ok(NotificationMetrics {
        attempts,
        untouched,
        settings,
    })
}

async fn fetch_exports(
    pool: &PgPool,
    policy: &MonitoringPolicy,
) -> Result<ExportMetrics, sqlx::Error> {
    let status_rows = sqlx::query(
        "SELECT status, count(*)::bigint AS event_count FROM export_jobs GROUP BY status",
    )
    .fetch_all(pool)
    .await?;
    let mut by_status = BTreeMap::new();
    for row in status_rows {
        let status: String = row.try_get("status")?;
        let count: i64 = row.try_get("event_count")?;
        by_status.insert(status, count);
    }

    let row = sqlx::query(
        r#"
        SELECT
            count(*) FILTER (
                WHERE status = 'failed' AND finished_at >= now() - interval '5 minutes'
            )::bigint AS failed_w5m,
            count(*) FILTER (
                WHERE status = 'failed' AND finished_at >= now() - interval '1 hour'
            )::bigint AS failed_w1h,
            count(*) FILTER (
                WHERE status = 'failed' AND finished_at >= now() - interval '24 hours'
            )::bigint AS failed_w24h,
            count(*) FILTER (
                WHERE status = 'failed' AND attempts >= $1
            )::bigint AS retry_exhausted,
            count(*) FILTER (
                WHERE status = 'failed' AND attempts >= $1
                  AND finished_at >= now() - interval '5 minutes'
            )::bigint AS retry_exhausted_w5m,
            count(*) FILTER (
                WHERE status = 'failed' AND attempts >= $1
                  AND finished_at >= now() - interval '1 hour'
            )::bigint AS retry_exhausted_w1h,
            count(*) FILTER (
                WHERE status = 'failed' AND attempts >= $1
                  AND finished_at >= now() - interval '24 hours'
            )::bigint AS retry_exhausted_w24h,
            count(*) FILTER (
                WHERE status = 'running'
                  AND COALESCE(processing_at, updated_at)
                      < now() - make_interval(secs => $2::double precision)
            )::bigint AS stale_running,
            COALESCE(
                MAX(EXTRACT(EPOCH FROM (now() - COALESCE(processing_at, updated_at))))
                    FILTER (WHERE status = 'running'),
                0
            )::double precision AS oldest_running_age
        FROM export_jobs
        "#,
    )
    .bind(policy.export_max_attempts)
    .bind(policy.export_stale_seconds as f64)
    .fetch_one(pool)
    .await?;

    Ok(ExportMetrics {
        by_status,
        failed_w5m: row.try_get("failed_w5m")?,
        failed_w1h: row.try_get("failed_w1h")?,
        failed_w24h: row.try_get("failed_w24h")?,
        retry_exhausted: row.try_get("retry_exhausted")?,
        retry_exhausted_w5m: row.try_get("retry_exhausted_w5m")?,
        retry_exhausted_w1h: row.try_get("retry_exhausted_w1h")?,
        retry_exhausted_w24h: row.try_get("retry_exhausted_w24h")?,
        stale_running: row.try_get("stale_running")?,
        oldest_running_age_seconds: row.try_get::<f64, _>("oldest_running_age")?.max(0.0),
    })
}

async fn fetch_archives(
    pool: &PgPool,
    policy: &MonitoringPolicy,
) -> Result<ArchiveMetrics, sqlx::Error> {
    let status_rows = sqlx::query(
        "SELECT status, count(*)::bigint AS event_count FROM archive_batches GROUP BY status",
    )
    .fetch_all(pool)
    .await?;
    let mut by_status = BTreeMap::new();
    for row in status_rows {
        let status: String = row.try_get("status")?;
        let count: i64 = row.try_get("event_count")?;
        by_status.insert(status, count);
    }

    let row = sqlx::query(
        r#"
        SELECT
            count(*) FILTER (
                WHERE status = 'failed' AND finished_at >= now() - interval '5 minutes'
            )::bigint AS failed_w5m,
            count(*) FILTER (
                WHERE status = 'failed' AND finished_at >= now() - interval '1 hour'
            )::bigint AS failed_w1h,
            count(*) FILTER (
                WHERE status = 'failed' AND finished_at >= now() - interval '24 hours'
            )::bigint AS failed_w24h,
            count(*) FILTER (
                WHERE status = 'running'
                  AND processing_at < now() - make_interval(secs => $1::double precision)
            )::bigint AS stale_running,
            COALESCE(
                MAX(EXTRACT(EPOCH FROM (now() - processing_at)))
                    FILTER (WHERE status = 'running'),
                0
            )::double precision AS oldest_running_age
        FROM archive_batches
        "#,
    )
    .bind(policy.archive_stale_seconds as f64)
    .fetch_one(pool)
    .await?;

    let reclaimed = sqlx::query(
        r#"
        SELECT
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM audit_logs
        WHERE action = 'archive.reclaimed'
        "#,
    )
    .fetch_one(pool)
    .await?;

    Ok(ArchiveMetrics {
        by_status,
        failed_w5m: row.try_get("failed_w5m")?,
        failed_w1h: row.try_get("failed_w1h")?,
        failed_w24h: row.try_get("failed_w24h")?,
        reclaimed_w5m: reclaimed.try_get("w5m")?,
        reclaimed_w1h: reclaimed.try_get("w1h")?,
        reclaimed_w24h: reclaimed.try_get("w24h")?,
        stale_running: row.try_get("stale_running")?,
        oldest_running_age_seconds: row.try_get::<f64, _>("oldest_running_age")?.max(0.0),
    })
}

async fn fetch_reports(pool: &PgPool) -> Result<ReportMetrics, sqlx::Error> {
    let orders = sqlx::query(
        r#"
        SELECT
            count(*)::bigint AS row_count,
            COALESCE(EXTRACT(EPOCH FROM MAX(rebuilt_at)), 0)::bigint AS latest_rebuilt,
            COALESCE(MAX(EXTRACT(EPOCH FROM (now() - rebuilt_at))), 0)::double precision AS latest_age
        FROM report_daily_orders
        "#,
    )
    .fetch_one(pool)
    .await?;
    let stock = sqlx::query(
        r#"
        SELECT
            count(*)::bigint AS row_count,
            COALESCE(EXTRACT(EPOCH FROM MAX(rebuilt_at)), 0)::bigint AS latest_rebuilt,
            COALESCE(MAX(EXTRACT(EPOCH FROM (now() - rebuilt_at))), 0)::double precision AS latest_age
        FROM report_daily_stock
        "#,
    )
    .fetch_one(pool)
    .await?;

    let rebuild = sqlx::query(
        r#"
        SELECT
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM audit_logs
        WHERE action = 'report.rebuilt'
        "#,
    )
    .fetch_one(pool)
    .await?;
    let snapshot = sqlx::query(
        r#"
        SELECT
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM audit_logs
        WHERE action = 'report.snapshot_confirmed'
        "#,
    )
    .fetch_one(pool)
    .await?;

    Ok(ReportMetrics {
        daily_orders_rows: orders.try_get("row_count")?,
        daily_orders_latest_rebuilt_epoch: orders.try_get("latest_rebuilt")?,
        daily_orders_latest_rebuilt_age_seconds: orders.try_get::<f64, _>("latest_age")?.max(0.0),
        daily_stock_rows: stock.try_get("row_count")?,
        daily_stock_latest_rebuilt_epoch: stock.try_get("latest_rebuilt")?,
        daily_stock_latest_rebuilt_age_seconds: stock.try_get::<f64, _>("latest_age")?.max(0.0),
        rebuild_success_w5m: rebuild.try_get("w5m")?,
        rebuild_success_w1h: rebuild.try_get("w1h")?,
        rebuild_success_w24h: rebuild.try_get("w24h")?,
        snapshot_confirmed_w5m: snapshot.try_get("w5m")?,
        snapshot_confirmed_w1h: snapshot.try_get("w1h")?,
        snapshot_confirmed_w24h: snapshot.try_get("w24h")?,
    })
}

async fn fetch_access_denied(pool: &PgPool) -> Result<AccessDeniedMetrics, sqlx::Error> {
    let row = sqlx::query(
        r#"
        SELECT
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM audit_logs
        WHERE action = 'access.denied'
        "#,
    )
    .fetch_one(pool)
    .await?;
    Ok(AccessDeniedMetrics {
        w5m: row.try_get("w5m")?,
        w1h: row.try_get("w1h")?,
        w24h: row.try_get("w24h")?,
    })
}
