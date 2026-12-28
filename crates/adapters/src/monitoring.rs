//! G5-5 最小监控快照：从现有业务表与审计表只读聚合 Prometheus 指标原始值。
//!
//! 只做 `SELECT`，不新建表、不写业务数据；所有阈值参数由调用方传入，
//! 本模块不读取环境变量、不输出任何连接串或业务明细。
//!
//! 性能约束（G5-5 复评 P2-7/P2-9）：
//! - 快照收敛为 8 条只读 SQL（审计表仅 1 次窗口聚合），彼此独立分组并发执行；
//! - 调用方经 `PgAdapter::monitoring_snapshot` 做短 TTL 缓存 + 互斥单飞，避免匿名抓取放大查询；
//! - readiness（数据库连通 + schema 版本）与快照聚合分离，聚合失败不伪装成 readiness 不可用。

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

/// readiness 信号：只看数据库连通与 schema 版本，不依赖监控聚合查询是否成功。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MonitoringReadiness {
    pub db_up: bool,
    pub schema_version: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MonitoringSnapshot {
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

#[derive(Debug, Clone, Default)]
struct AuditWindows {
    archive_reclaimed_w5m: i64,
    archive_reclaimed_w1h: i64,
    archive_reclaimed_w24h: i64,
    report_rebuilt_w5m: i64,
    report_rebuilt_w1h: i64,
    report_rebuilt_w24h: i64,
    snapshot_confirmed_w5m: i64,
    snapshot_confirmed_w1h: i64,
    snapshot_confirmed_w24h: i64,
    access_denied: AccessDeniedMetrics,
}

/// 采集一次监控快照；任一查询失败或超时均返回错误，由调用方把
/// `b2b_metrics_scrape_success` 置 0，不输出半截假数据（readiness 独立探测）。
pub async fn fetch_snapshot(
    pool: &PgPool,
    policy: &MonitoringPolicy,
    notification_events: &[&str],
) -> Result<MonitoringSnapshot, sqlx::Error> {
    let (outbox, notifications, exports, archives, reports, audit) = tokio::try_join!(
        fetch_outbox(pool, notification_events),
        fetch_notifications(pool),
        fetch_exports(pool, policy),
        fetch_archives(pool, policy),
        fetch_reports(pool),
        fetch_audit_windows(pool),
    )?;

    Ok(MonitoringSnapshot {
        outbox,
        notifications,
        exports,
        archives: ArchiveMetrics {
            reclaimed_w5m: audit.archive_reclaimed_w5m,
            reclaimed_w1h: audit.archive_reclaimed_w1h,
            reclaimed_w24h: audit.archive_reclaimed_w24h,
            ..archives
        },
        reports: ReportMetrics {
            rebuild_success_w5m: audit.report_rebuilt_w5m,
            rebuild_success_w1h: audit.report_rebuilt_w1h,
            rebuild_success_w24h: audit.report_rebuilt_w24h,
            snapshot_confirmed_w5m: audit.snapshot_confirmed_w5m,
            snapshot_confirmed_w1h: audit.snapshot_confirmed_w1h,
            snapshot_confirmed_w24h: audit.snapshot_confirmed_w24h,
            ..reports
        },
        access_denied: audit.access_denied,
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

/// 轻量 readiness 探测：不依赖 8 条监控聚合 SQL；任一失败按对应信号置位。
pub async fn fetch_readiness(pool: &PgPool, timeout: Duration) -> MonitoringReadiness {
    let probe = async {
        let has_table: bool =
            match sqlx::query_scalar("SELECT to_regclass('public.schema_migrations') IS NOT NULL")
                .fetch_one(pool)
                .await
            {
                Ok(value) => value,
                Err(_) => return MonitoringReadiness::default(),
            };
        let schema_version = if has_table {
            sqlx::query_scalar::<_, Option<i64>>("SELECT max(version) FROM schema_migrations")
                .fetch_one(pool)
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        MonitoringReadiness {
            db_up: true,
            schema_version,
        }
    };
    tokio::time::timeout(timeout, probe)
        .await
        .unwrap_or_default()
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
            CASE WHEN gateway IN ('local', 'wechat') THEN gateway ELSE 'other' END AS gateway,
            count(*)::bigint AS current,
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM notification_send_attempts
        GROUP BY 1, 2
        ORDER BY 2, 1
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
    let rows = sqlx::query(
        r#"
        SELECT
            status,
            count(*)::bigint AS status_count,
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
        GROUP BY status
        "#,
    )
    .bind(policy.export_max_attempts)
    .bind(policy.export_stale_seconds as f64)
    .fetch_all(pool)
    .await?;

    let mut metrics = ExportMetrics::default();
    for row in rows {
        let status: String = row.try_get("status")?;
        let count: i64 = row.try_get("status_count")?;
        metrics.by_status.insert(status, count);
        metrics.failed_w5m += row.try_get::<i64, _>("failed_w5m")?;
        metrics.failed_w1h += row.try_get::<i64, _>("failed_w1h")?;
        metrics.failed_w24h += row.try_get::<i64, _>("failed_w24h")?;
        metrics.retry_exhausted += row.try_get::<i64, _>("retry_exhausted")?;
        metrics.retry_exhausted_w5m += row.try_get::<i64, _>("retry_exhausted_w5m")?;
        metrics.retry_exhausted_w1h += row.try_get::<i64, _>("retry_exhausted_w1h")?;
        metrics.retry_exhausted_w24h += row.try_get::<i64, _>("retry_exhausted_w24h")?;
        metrics.stale_running += row.try_get::<i64, _>("stale_running")?;
        let oldest: f64 = row.try_get("oldest_running_age")?;
        if oldest.is_finite() {
            metrics.oldest_running_age_seconds = metrics.oldest_running_age_seconds.max(oldest);
        }
    }
    Ok(metrics)
}

async fn fetch_archives(
    pool: &PgPool,
    policy: &MonitoringPolicy,
) -> Result<ArchiveMetrics, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT
            status,
            count(*)::bigint AS status_count,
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
        GROUP BY status
        "#,
    )
    .bind(policy.archive_stale_seconds as f64)
    .fetch_all(pool)
    .await?;

    let mut metrics = ArchiveMetrics::default();
    for row in rows {
        let status: String = row.try_get("status")?;
        let count: i64 = row.try_get("status_count")?;
        metrics.by_status.insert(status, count);
        metrics.failed_w5m += row.try_get::<i64, _>("failed_w5m")?;
        metrics.failed_w1h += row.try_get::<i64, _>("failed_w1h")?;
        metrics.failed_w24h += row.try_get::<i64, _>("failed_w24h")?;
        metrics.stale_running += row.try_get::<i64, _>("stale_running")?;
        let oldest: f64 = row.try_get("oldest_running_age")?;
        if oldest.is_finite() {
            metrics.oldest_running_age_seconds = metrics.oldest_running_age_seconds.max(oldest);
        }
    }
    Ok(metrics)
}

async fn fetch_reports(pool: &PgPool) -> Result<ReportMetrics, sqlx::Error> {
    // 最新一次重算距今 = now() - MAX(rebuilt_at)，不是 MAX(now() - rebuilt_at)（最旧行年龄）。
    let rows = sqlx::query(
        r#"
        SELECT
            'daily_orders' AS kind,
            count(*)::bigint AS row_count,
            COALESCE(EXTRACT(EPOCH FROM MAX(rebuilt_at)), 0)::bigint AS latest_rebuilt,
            COALESCE(EXTRACT(EPOCH FROM (now() - MAX(rebuilt_at))), 0)::double precision AS latest_age
        FROM report_daily_orders
        UNION ALL
        SELECT
            'daily_stock' AS kind,
            count(*)::bigint AS row_count,
            COALESCE(EXTRACT(EPOCH FROM MAX(rebuilt_at)), 0)::bigint AS latest_rebuilt,
            COALESCE(EXTRACT(EPOCH FROM (now() - MAX(rebuilt_at))), 0)::double precision AS latest_age
        FROM report_daily_stock
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut metrics = ReportMetrics::default();
    for row in rows {
        let kind: String = row.try_get("kind")?;
        let row_count: i64 = row.try_get("row_count")?;
        let latest_rebuilt: i64 = row.try_get("latest_rebuilt")?;
        let latest_age: f64 = row.try_get::<f64, _>("latest_age")?.max(0.0);
        match kind.as_str() {
            "daily_orders" => {
                metrics.daily_orders_rows = row_count;
                metrics.daily_orders_latest_rebuilt_epoch = latest_rebuilt;
                metrics.daily_orders_latest_rebuilt_age_seconds = latest_age;
            }
            "daily_stock" => {
                metrics.daily_stock_rows = row_count;
                metrics.daily_stock_latest_rebuilt_epoch = latest_rebuilt;
                metrics.daily_stock_latest_rebuilt_age_seconds = latest_age;
            }
            _ => {}
        }
    }
    Ok(metrics)
}

/// 单次扫描 `audit_logs` 同时得到归档回收、报表重算/确认、access.denied 的 5m/1h/24h 窗口。
async fn fetch_audit_windows(pool: &PgPool) -> Result<AuditWindows, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT
            action,
            count(*) FILTER (WHERE created_at >= now() - interval '5 minutes')::bigint AS w5m,
            count(*) FILTER (WHERE created_at >= now() - interval '1 hour')::bigint AS w1h,
            count(*) FILTER (WHERE created_at >= now() - interval '24 hours')::bigint AS w24h
        FROM audit_logs
        WHERE action IN (
                'archive.reclaimed', 'report.rebuilt', 'report.snapshot_confirmed', 'access.denied'
            )
          AND created_at >= now() - interval '24 hours'
        GROUP BY action
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut audit = AuditWindows::default();
    for row in rows {
        let action: String = row.try_get("action")?;
        let w5m: i64 = row.try_get("w5m")?;
        let w1h: i64 = row.try_get("w1h")?;
        let w24h: i64 = row.try_get("w24h")?;
        match action.as_str() {
            "archive.reclaimed" => {
                audit.archive_reclaimed_w5m = w5m;
                audit.archive_reclaimed_w1h = w1h;
                audit.archive_reclaimed_w24h = w24h;
            }
            "report.rebuilt" => {
                audit.report_rebuilt_w5m = w5m;
                audit.report_rebuilt_w1h = w1h;
                audit.report_rebuilt_w24h = w24h;
            }
            "report.snapshot_confirmed" => {
                audit.snapshot_confirmed_w5m = w5m;
                audit.snapshot_confirmed_w1h = w1h;
                audit.snapshot_confirmed_w24h = w24h;
            }
            "access.denied" => {
                audit.access_denied = AccessDeniedMetrics { w5m, w1h, w24h };
            }
            _ => {}
        }
    }
    Ok(audit)
}
