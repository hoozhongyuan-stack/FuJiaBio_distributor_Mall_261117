//! G5-5 最小监控指标渲染：把数据库快照 + 进程计数器渲染为 Prometheus 文本格式。
//!
//! 约束：
//! - 只输出聚合计数/时长/比率与固定枚举标签，不输出客户、订单、文件路径、IP、密钥；
//! - 标签值只来自固定枚举或受控状态字段，动态值统一做转义；
//! - 指标名与 `monitoring/prometheus/rules/g5-5.yml` 保持一致，改动需同步规则与文档。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Duration;

use b2b_adapters::monitoring::{MonitoringPolicy, MonitoringReadiness, MonitoringSnapshot};
use b2b_core::observability::ProcessCounters;

const OUTBOX_CLASSES: [&str; 2] = ["notification", "other"];
const EXPORT_STATUSES: [&str; 4] = ["pending", "running", "succeeded", "failed"];
const ARCHIVE_STATUSES: [&str; 4] = ["pending", "running", "completed", "failed"];
const GATEWAY_MODES: [&str; 3] = ["success", "failure", "disabled"];
const DEFAULT_METRICS_CACHE_TTL_SECONDS: u64 = 10;

/// 抓取缓存 TTL：`METRICS_CACHE_TTL_SECONDS`（默认 10s；0 表示每次重新聚合）。
#[must_use]
pub fn cache_ttl_from_env() -> Duration {
    cache_ttl_from_lookup(|key| std::env::var(key).ok())
}

fn cache_ttl_from_lookup<F>(lookup: F) -> Duration
where
    F: Fn(&str) -> Option<String>,
{
    let seconds = lookup("METRICS_CACHE_TTL_SECONDS")
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_METRICS_CACHE_TTL_SECONDS);
    Duration::from_secs(seconds)
}

/// `gateway` 标签白名单归一：只允许固定枚举，未知值一律归为 `other`，避免高基数/注入。
fn normalize_gateway(raw: &str) -> &'static str {
    match raw {
        "local" => "local",
        "wechat" => "wechat",
        _ => "other",
    }
}

/// 从环境变量读取与 worker 一致的策略参数（`/metrics` 输出阈值辅助指标）。
#[must_use]
pub fn policy_from_env() -> MonitoringPolicy {
    policy_from_lookup(|key| std::env::var(key).ok())
}

fn policy_from_lookup<F>(lookup: F) -> MonitoringPolicy
where
    F: Fn(&str) -> Option<String>,
{
    let export_stale_seconds = lookup("EXPORT_JOB_STALE_SECONDS")
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(b2b_workflows::EXPORT_STALE_SECONDS_DEFAULT);
    let export_max_attempts = lookup("EXPORT_JOB_MAX_ATTEMPTS")
        .and_then(|raw| raw.trim().parse::<i32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(b2b_workflows::EXPORT_MAX_ATTEMPTS_DEFAULT);
    let archive_stale_seconds = lookup("ARCHIVE_JOB_STALE_SECONDS")
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(b2b_workflows::ARCHIVE_STALE_SECONDS_DEFAULT);

    MonitoringPolicy {
        export_stale_seconds,
        export_max_attempts,
        archive_stale_seconds,
    }
}

/// 渲染 Prometheus 文本格式（`text/plain; version=0.0.4`）。
#[must_use]
pub fn render_prometheus(
    snapshot: Option<&MonitoringSnapshot>,
    readiness: MonitoringReadiness,
    counters: ProcessCounters,
    scrape_ok: bool,
    expected_schema: i64,
    version: &str,
    policy: &MonitoringPolicy,
) -> String {
    let mut out = String::with_capacity(4096);
    let schema_version = readiness.schema_version.unwrap_or(0);
    let db_up = readiness.db_up;
    let schema_ok = db_up && schema_version >= expected_schema;
    // readiness 只看数据库连通 + schema 达标，不依赖 8 条监控聚合 SQL 是否全部成功。
    let health_ready = db_up && schema_ok;

    push_metric(
        &mut out,
        "b2b_build_info",
        "应用构建信息（固定 1，标签为版本号）",
        "gauge",
        &[format!(
            "b2b_build_info{{version=\"{}\"}} 1",
            escape_label(version)
        )],
    );
    push_scalar(
        &mut out,
        "b2b_metrics_scrape_success",
        "监控聚合是否成功（1=成功，0=聚合查询失败/超时；不影响 readiness）",
        "gauge",
        u8::from(scrape_ok),
    );
    push_scalar(
        &mut out,
        "b2b_db_up",
        "数据库连通探测（独立于监控聚合；1=可用，0=不可用）",
        "gauge",
        u8::from(db_up),
    );
    push_scalar(
        &mut out,
        "b2b_health_ready",
        "readiness 等价信号：数据库可用且 schema 达标",
        "gauge",
        u8::from(health_ready),
    );
    push_scalar(
        &mut out,
        "b2b_schema_version",
        "schema_migrations 当前最高版本（读不到为 0）",
        "gauge",
        schema_version,
    );
    push_scalar(
        &mut out,
        "b2b_schema_expected_version",
        "应用期望的 schema 版本",
        "gauge",
        expected_schema,
    );
    push_scalar(
        &mut out,
        "b2b_schema_ok",
        "schema 版本是否达到期望（1=达标，0=未达标）",
        "gauge",
        u8::from(schema_ok),
    );

    push_scalar(
        &mut out,
        "b2b_access_denied_total",
        "进程启动以来 access.denied 计数（即时增量，重启归零）",
        "counter",
        counters.access_denied_total,
    );
    push_scalar(
        &mut out,
        "b2b_report_rebuild_failures_total",
        "进程启动以来报表重算失败计数（重启归零）",
        "counter",
        counters.report_rebuild_failures_total,
    );
    push_metric(
        &mut out,
        "b2b_subscribe_gateway_requests_total",
        "进程启动以来 LocalSubscribeGateway 调用次数",
        "counter",
        &[format!(
            "b2b_subscribe_gateway_requests_total{{gateway=\"local\"}} {}",
            counters.subscribe_gateway_requests_total
        )],
    );
    push_metric(
        &mut out,
        "b2b_subscribe_gateway_errors_total",
        "进程启动以来 LocalSubscribeGateway 调用失败次数",
        "counter",
        &[format!(
            "b2b_subscribe_gateway_errors_total{{gateway=\"local\"}} {}",
            counters.subscribe_gateway_errors_total
        )],
    );

    if let Some(snapshot) = snapshot {
        render_outbox(&mut out, snapshot);
        render_notifications(&mut out, snapshot);
        render_exports(&mut out, snapshot, policy);
        render_archives(&mut out, snapshot, policy);
        render_reports(&mut out, snapshot);
        render_access_denied(&mut out, snapshot);
    }

    out
}

fn render_outbox(out: &mut String, snapshot: &MonitoringSnapshot) {
    let mut samples = Vec::new();
    let mut oldest: BTreeMap<String, f64> = BTreeMap::new();
    let mut lease_expired: BTreeMap<String, i64> = BTreeMap::new();
    for class in OUTBOX_CLASSES {
        oldest.insert(class.to_owned(), 0.0);
        lease_expired.insert(class.to_owned(), 0);
    }
    for row in &snapshot.outbox.rows {
        samples.push(format!(
            "b2b_outbox_events{{event_class=\"{}\",status=\"{}\"}} {}",
            escape_label(&row.event_class),
            escape_label(&row.status),
            row.count
        ));
        if row.status == "pending" {
            let entry = oldest.entry(row.event_class.clone()).or_insert(0.0);
            *entry = entry.max(row.oldest_pending_age_seconds);
        }
        if row.status == "processing" {
            *lease_expired.entry(row.event_class.clone()).or_insert(0) += row.lease_expired;
        }
    }
    push_metric(
        out,
        "b2b_outbox_events",
        "outbox 事件数（按通知/其他与状态聚合）",
        "gauge",
        &samples,
    );
    let age_samples: Vec<String> = oldest
        .into_iter()
        .map(|(class, age)| {
            format!(
                "b2b_outbox_oldest_pending_age_seconds{{event_class=\"{}\"}} {}",
                escape_label(&class),
                fmt_number(age)
            )
        })
        .collect();
    push_metric(
        out,
        "b2b_outbox_oldest_pending_age_seconds",
        "已到 available_at 的 pending outbox 事件最大积压秒数",
        "gauge",
        &age_samples,
    );
    let lease_samples: Vec<String> = lease_expired
        .into_iter()
        .map(|(class, count)| {
            format!(
                "b2b_outbox_lease_expired_events{{event_class=\"{}\"}} {count}",
                escape_label(&class)
            )
        })
        .collect();
    push_metric(
        out,
        "b2b_outbox_lease_expired_events",
        "processing 且租约已过期的 outbox 事件数",
        "gauge",
        &lease_samples,
    );
}

fn render_notifications(out: &mut String, snapshot: &MonitoringSnapshot) {
    let mut current = Vec::new();
    let mut windowed = Vec::new();
    let mut gateways: BTreeSet<String> = BTreeSet::new();
    for row in &snapshot.notifications.attempts {
        let gateway = normalize_gateway(&row.gateway);
        gateways.insert(gateway.to_owned());
        let status = escape_label(&row.status);
        current.push(format!(
            "b2b_notification_send_attempts{{status=\"{status}\",gateway=\"{gateway}\"}} {}",
            row.current
        ));
        for (window, value) in [("5m", row.w5m), ("1h", row.w1h), ("24h", row.w24h)] {
            windowed.push(format!(
                "b2b_notification_send_attempts_window{{status=\"{status}\",gateway=\"{gateway}\",window=\"{window}\"}} {value}"
            ));
        }
    }
    push_metric(
        out,
        "b2b_notification_send_attempts",
        "通知订阅发送尝试累计数（按状态/网关）",
        "gauge",
        &current,
    );
    push_metric(
        out,
        "b2b_notification_send_attempts_window",
        "通知订阅发送尝试窗口数（5m/1h/24h）",
        "gauge",
        &windowed,
    );

    let mut untouched_samples = Vec::new();
    for row in &snapshot.notifications.untouched {
        let reason = escape_label(&row.reason);
        for (window, value) in [("5m", row.w5m), ("1h", row.w1h), ("24h", row.w24h)] {
            untouched_samples.push(format!(
                "b2b_notification_untouched_window{{reason=\"{reason}\",window=\"{window}\"}} {value}"
            ));
        }
    }
    push_metric(
        out,
        "b2b_notification_untouched_window",
        "通知未触达留痕窗口数（按原因）",
        "gauge",
        &untouched_samples,
    );

    let mut untouched_ratio = Vec::new();
    for (window, idx) in [("5m", 0usize), ("1h", 1), ("24h", 2)] {
        let mut untouched = 0i64;
        let mut finalized = 0i64;
        for row in &snapshot.notifications.attempts {
            let value = match idx {
                0 => row.w5m,
                1 => row.w1h,
                _ => row.w24h,
            };
            match row.status.as_str() {
                "untouched" => {
                    untouched += value;
                    finalized += value;
                }
                "sent" | "failed" => finalized += value,
                _ => {}
            }
        }
        let ratio = if finalized > 0 {
            untouched as f64 / finalized as f64
        } else {
            0.0
        };
        untouched_ratio.push(format!(
            "b2b_notification_untouched_ratio{{window=\"{window}\"}} {}",
            fmt_number(ratio)
        ));
    }
    push_metric(
        out,
        "b2b_notification_untouched_ratio",
        "通知未触达占已终结发送尝试的比例（窗口）",
        "gauge",
        &untouched_ratio,
    );

    let mut gateway_ratio = Vec::new();
    for gateway in gateways {
        for (window, idx) in [("5m", 0usize), ("1h", 1), ("24h", 2)] {
            let mut sent = 0i64;
            let mut failed = 0i64;
            for row in &snapshot.notifications.attempts {
                if normalize_gateway(&row.gateway) != gateway.as_str() {
                    continue;
                }
                let value = match idx {
                    0 => row.w5m,
                    1 => row.w1h,
                    _ => row.w24h,
                };
                match row.status.as_str() {
                    "sent" => sent += value,
                    "failed" => failed += value,
                    _ => {}
                }
            }
            let denom = sent + failed;
            let ratio = if denom > 0 {
                failed as f64 / denom as f64
            } else {
                0.0
            };
            gateway_ratio.push(format!(
                "b2b_subscribe_gateway_error_ratio{{gateway=\"{gateway}\",window=\"{window}\"}} {}",
                fmt_number(ratio)
            ));
        }
    }
    push_metric(
        out,
        "b2b_subscribe_gateway_error_ratio",
        "订阅网关错误率 = failed / (sent + failed)（窗口）",
        "gauge",
        &gateway_ratio,
    );

    let (inapp, subscribe, mode) =
        snapshot
            .notifications
            .settings
            .as_ref()
            .map_or((0, 0, ""), |settings| {
                (
                    u8::from(settings.inapp_enabled),
                    u8::from(settings.subscribe_enabled),
                    settings.gateway_mode.as_str(),
                )
            });
    push_scalar(
        out,
        "b2b_notification_settings_inapp_enabled",
        "站内通知开关（1=开，0=关；无配置行按 0）",
        "gauge",
        inapp,
    );
    push_scalar(
        out,
        "b2b_notification_settings_subscribe_enabled",
        "订阅通知开关（1=开，0=关；无配置行按 0）",
        "gauge",
        subscribe,
    );
    let mode_samples: Vec<String> = GATEWAY_MODES
        .iter()
        .map(|candidate| {
            format!(
                "b2b_notification_gateway_mode{{mode=\"{candidate}\"}} {}",
                u8::from(mode == *candidate)
            )
        })
        .collect();
    push_metric(
        out,
        "b2b_notification_gateway_mode",
        "当前通知订阅网关模式（success/failure/disabled）",
        "gauge",
        &mode_samples,
    );
}

fn render_exports(out: &mut String, snapshot: &MonitoringSnapshot, policy: &MonitoringPolicy) {
    let status_samples: Vec<String> = EXPORT_STATUSES
        .iter()
        .map(|status| {
            format!(
                "b2b_export_jobs{{status=\"{status}\"}} {}",
                snapshot
                    .exports
                    .by_status
                    .get(*status)
                    .copied()
                    .unwrap_or(0)
            )
        })
        .collect();
    push_metric(
        out,
        "b2b_export_jobs",
        "导出任务数（按状态）",
        "gauge",
        &status_samples,
    );
    let window_samples = vec![
        format!(
            "b2b_export_jobs_failed_window{{window=\"5m\"}} {}",
            snapshot.exports.failed_w5m
        ),
        format!(
            "b2b_export_jobs_failed_window{{window=\"1h\"}} {}",
            snapshot.exports.failed_w1h
        ),
        format!(
            "b2b_export_jobs_failed_window{{window=\"24h\"}} {}",
            snapshot.exports.failed_w24h
        ),
    ];
    push_metric(
        out,
        "b2b_export_jobs_failed_window",
        "导出任务失败窗口数（按 finished_at）",
        "gauge",
        &window_samples,
    );
    push_scalar(
        out,
        "b2b_export_jobs_retry_exhausted",
        "导出任务失败且 attempts 达到最大尝试次数（累计）",
        "gauge",
        snapshot.exports.retry_exhausted,
    );
    let retry_window = vec![
        format!(
            "b2b_export_jobs_retry_exhausted_window{{window=\"5m\"}} {}",
            snapshot.exports.retry_exhausted_w5m
        ),
        format!(
            "b2b_export_jobs_retry_exhausted_window{{window=\"1h\"}} {}",
            snapshot.exports.retry_exhausted_w1h
        ),
        format!(
            "b2b_export_jobs_retry_exhausted_window{{window=\"24h\"}} {}",
            snapshot.exports.retry_exhausted_w24h
        ),
    ];
    push_metric(
        out,
        "b2b_export_jobs_retry_exhausted_window",
        "导出任务重试耗尽窗口数（failed 且 attempts 达到最大尝试次数，按 finished_at）",
        "gauge",
        &retry_window,
    );
    push_scalar(
        out,
        "b2b_export_jobs_stale_running",
        "导出任务 running 超过回收阈值（当前）",
        "gauge",
        snapshot.exports.stale_running,
    );
    push_scalar(
        out,
        "b2b_export_jobs_oldest_running_age_seconds",
        "导出任务 running 最长已持续秒数",
        "gauge",
        fmt_number(snapshot.exports.oldest_running_age_seconds),
    );
    push_scalar(
        out,
        "b2b_export_jobs_stale_seconds",
        "导出任务超时回收阈值（EXPORT_JOB_STALE_SECONDS）",
        "gauge",
        policy.export_stale_seconds,
    );
    push_scalar(
        out,
        "b2b_export_jobs_max_attempts",
        "导出任务最大尝试次数（EXPORT_JOB_MAX_ATTEMPTS）",
        "gauge",
        i64::from(policy.export_max_attempts),
    );
}

fn render_archives(out: &mut String, snapshot: &MonitoringSnapshot, policy: &MonitoringPolicy) {
    let status_samples: Vec<String> = ARCHIVE_STATUSES
        .iter()
        .map(|status| {
            format!(
                "b2b_archive_batches{{status=\"{status}\"}} {}",
                snapshot
                    .archives
                    .by_status
                    .get(*status)
                    .copied()
                    .unwrap_or(0)
            )
        })
        .collect();
    push_metric(
        out,
        "b2b_archive_batches",
        "归档批次数（按状态）",
        "gauge",
        &status_samples,
    );
    let failed = vec![
        format!(
            "b2b_archive_batches_failed_window{{window=\"5m\"}} {}",
            snapshot.archives.failed_w5m
        ),
        format!(
            "b2b_archive_batches_failed_window{{window=\"1h\"}} {}",
            snapshot.archives.failed_w1h
        ),
        format!(
            "b2b_archive_batches_failed_window{{window=\"24h\"}} {}",
            snapshot.archives.failed_w24h
        ),
    ];
    push_metric(
        out,
        "b2b_archive_batches_failed_window",
        "归档批次失败窗口数（按 finished_at）",
        "gauge",
        &failed,
    );
    let reclaimed = vec![
        format!(
            "b2b_archive_batches_reclaimed_window{{window=\"5m\"}} {}",
            snapshot.archives.reclaimed_w5m
        ),
        format!(
            "b2b_archive_batches_reclaimed_window{{window=\"1h\"}} {}",
            snapshot.archives.reclaimed_w1h
        ),
        format!(
            "b2b_archive_batches_reclaimed_window{{window=\"24h\"}} {}",
            snapshot.archives.reclaimed_w24h
        ),
    ];
    push_metric(
        out,
        "b2b_archive_batches_reclaimed_window",
        "归档批次超时回收窗口数（审计 action=archive.reclaimed）",
        "gauge",
        &reclaimed,
    );
    push_scalar(
        out,
        "b2b_archive_batches_stale_running",
        "归档批次 running 超过回收阈值（当前）",
        "gauge",
        snapshot.archives.stale_running,
    );
    push_scalar(
        out,
        "b2b_archive_batches_oldest_running_age_seconds",
        "归档批次 running 最长已持续秒数",
        "gauge",
        fmt_number(snapshot.archives.oldest_running_age_seconds),
    );
    push_scalar(
        out,
        "b2b_archive_batches_stale_seconds",
        "归档批次超时回收阈值（ARCHIVE_JOB_STALE_SECONDS）",
        "gauge",
        policy.archive_stale_seconds,
    );
}

fn render_reports(out: &mut String, snapshot: &MonitoringSnapshot) {
    push_scalar(
        out,
        "b2b_report_daily_orders_rows",
        "日订单报表快照行数",
        "gauge",
        snapshot.reports.daily_orders_rows,
    );
    push_scalar(
        out,
        "b2b_report_daily_stock_rows",
        "日库存报表快照行数",
        "gauge",
        snapshot.reports.daily_stock_rows,
    );
    push_scalar(
        out,
        "b2b_report_daily_orders_latest_rebuilt_timestamp_seconds",
        "日订单报表最近重算时间（Unix 秒，无数据为 0）",
        "gauge",
        snapshot.reports.daily_orders_latest_rebuilt_epoch,
    );
    push_scalar(
        out,
        "b2b_report_daily_stock_latest_rebuilt_timestamp_seconds",
        "日库存报表最近重算时间（Unix 秒，无数据为 0）",
        "gauge",
        snapshot.reports.daily_stock_latest_rebuilt_epoch,
    );
    push_scalar(
        out,
        "b2b_report_daily_orders_latest_rebuilt_age_seconds",
        "日订单报表最近重算距今秒数（无数据为 0，另见 rows）",
        "gauge",
        fmt_number(snapshot.reports.daily_orders_latest_rebuilt_age_seconds),
    );
    push_scalar(
        out,
        "b2b_report_daily_stock_latest_rebuilt_age_seconds",
        "日库存报表最近重算距今秒数（无数据为 0，另见 rows）",
        "gauge",
        fmt_number(snapshot.reports.daily_stock_latest_rebuilt_age_seconds),
    );
    let rebuild = vec![
        format!(
            "b2b_report_rebuild_success_window{{window=\"5m\"}} {}",
            snapshot.reports.rebuild_success_w5m
        ),
        format!(
            "b2b_report_rebuild_success_window{{window=\"1h\"}} {}",
            snapshot.reports.rebuild_success_w1h
        ),
        format!(
            "b2b_report_rebuild_success_window{{window=\"24h\"}} {}",
            snapshot.reports.rebuild_success_w24h
        ),
    ];
    push_metric(
        out,
        "b2b_report_rebuild_success_window",
        "报表重算成功窗口数（审计 action=report.rebuilt）",
        "gauge",
        &rebuild,
    );
    let snapshot_confirmed = vec![
        format!(
            "b2b_report_snapshot_confirmed_window{{window=\"5m\"}} {}",
            snapshot.reports.snapshot_confirmed_w5m
        ),
        format!(
            "b2b_report_snapshot_confirmed_window{{window=\"1h\"}} {}",
            snapshot.reports.snapshot_confirmed_w1h
        ),
        format!(
            "b2b_report_snapshot_confirmed_window{{window=\"24h\"}} {}",
            snapshot.reports.snapshot_confirmed_w24h
        ),
    ];
    push_metric(
        out,
        "b2b_report_snapshot_confirmed_window",
        "报表快照确认窗口数（审计 action=report.snapshot_confirmed）",
        "gauge",
        &snapshot_confirmed,
    );
}

fn render_access_denied(out: &mut String, snapshot: &MonitoringSnapshot) {
    let samples = vec![
        format!(
            "b2b_access_denied_window{{window=\"5m\"}} {}",
            snapshot.access_denied.w5m
        ),
        format!(
            "b2b_access_denied_window{{window=\"1h\"}} {}",
            snapshot.access_denied.w1h
        ),
        format!(
            "b2b_access_denied_window{{window=\"24h\"}} {}",
            snapshot.access_denied.w24h
        ),
    ];
    push_metric(
        out,
        "b2b_access_denied_window",
        "access.denied 审计事件窗口数（403 越权拒绝）",
        "gauge",
        &samples,
    );
}

fn push_scalar(
    out: &mut String,
    name: &str,
    help: &str,
    metric_type: &str,
    value: impl std::fmt::Display,
) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {metric_type}");
    let _ = writeln!(out, "{name} {value}");
}

fn push_metric(out: &mut String, name: &str, help: &str, metric_type: &str, samples: &[String]) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {metric_type}");
    for sample in samples {
        let _ = writeln!(out, "{sample}");
    }
}

/// 配置中心新增指标（R3.9-7/8）：严格只使用冻结标签白名单（`mode` 或 `route,reason`）。
pub fn render_config_center_metrics(
    write_fence_mode: &str,
    config_version: i64,
    snapshot_built_at: chrono::DateTime<chrono::Utc>,
    breaker_on: bool,
    secrets_missing_count: i64,
    active_key_version: Option<i16>,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let mut out = String::with_capacity(2048);
    let mut fence_samples = Vec::with_capacity(3);
    for mode in ["off", "rolling", "rollback"] {
        let value = u8::from(mode == write_fence_mode);
        fence_samples.push(format!("settings_write_fence{{mode=\"{mode}\"}} {value}"));
    }
    push_metric(
        &mut out,
        "settings_write_fence",
        "配置写栅栏当前模式（对应 mode 为 1，其余为 0）",
        "gauge",
        &fence_samples,
    );

    let mut legacy_rows = b2b_workflows::settings_config::legacy_denied_metrics_snapshot();
    legacy_rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let legacy_samples: Vec<String> = legacy_rows
        .into_iter()
        .map(|(route, reason, count)| {
            format!(
                "settings_legacy_denied_total{{route=\"{}\",reason=\"{}\"}} {count}",
                escape_label(&route),
                escape_label(&reason)
            )
        })
        .collect();
    push_metric(
        &mut out,
        "settings_legacy_denied_total",
        "旧配置直写入口 410 拒绝计数（标签仅路由模板与闭集 reason）",
        "counter",
        &legacy_samples,
    );

    push_scalar(
        &mut out,
        "settings_secrets_missing_key_versions",
        "app_secrets 未被当前密钥环覆盖的版本缺失计数（标签为空，不暴露具体版本）",
        "gauge",
        secrets_missing_count.max(0),
    );
    if let Some(active_version) = active_key_version {
        push_scalar(
            &mut out,
            "settings_secrets_active_key_version",
            "当前凭据主密钥环 active key_version（非秘密）",
            "gauge",
            active_version,
        );
    }
    push_scalar(
        &mut out,
        "config_snapshot_version",
        "当前进程内配置快照版本",
        "gauge",
        config_version,
    );
    let lag_seconds = (now - snapshot_built_at).num_seconds().max(0);
    push_scalar(
        &mut out,
        "config_snapshot_lag_seconds",
        "当前进程内配置快照距本次构建的秒数（副本收敛观测）",
        "gauge",
        lag_seconds,
    );
    push_scalar(
        &mut out,
        "payment_gateway_disabled",
        "支付出站熔断开关（1=on 已熔断，0=off 默认）",
        "gauge",
        u8::from(breaker_on),
    );
    out
}

fn escape_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn fmt_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    let value = value.max(0.0);
    if (value.fract()).abs() < 1e-9 {
        format!("{value:.0}")
    } else {
        let rendered = format!("{value:.6}");
        rendered
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_adapters::monitoring::{
        AccessDeniedMetrics, ArchiveMetrics, ExportMetrics, NotificationAttemptRow,
        NotificationMetrics, NotificationSettingsRow, NotificationUntouchedRow, OutboxMetrics,
        OutboxStatusRow, ReportMetrics,
    };

    fn ready() -> MonitoringReadiness {
        MonitoringReadiness {
            db_up: true,
            schema_version: Some(21),
        }
    }

    fn sample_snapshot() -> MonitoringSnapshot {
        MonitoringSnapshot {
            outbox: OutboxMetrics {
                rows: vec![
                    OutboxStatusRow {
                        event_class: "notification".to_owned(),
                        status: "pending".to_owned(),
                        count: 120,
                        oldest_pending_age_seconds: 95.0,
                        lease_expired: 0,
                    },
                    OutboxStatusRow {
                        event_class: "notification".to_owned(),
                        status: "processing".to_owned(),
                        count: 1,
                        oldest_pending_age_seconds: 0.0,
                        lease_expired: 1,
                    },
                    OutboxStatusRow {
                        event_class: "notification".to_owned(),
                        status: "failed".to_owned(),
                        count: 2,
                        oldest_pending_age_seconds: 0.0,
                        lease_expired: 0,
                    },
                    OutboxStatusRow {
                        event_class: "other".to_owned(),
                        status: "pending".to_owned(),
                        count: 0,
                        oldest_pending_age_seconds: 0.0,
                        lease_expired: 0,
                    },
                ],
            },
            notifications: NotificationMetrics {
                attempts: vec![
                    NotificationAttemptRow {
                        status: "sent".to_owned(),
                        gateway: "local".to_owned(),
                        current: 4,
                        w5m: 4,
                        w1h: 4,
                        w24h: 4,
                    },
                    NotificationAttemptRow {
                        status: "failed".to_owned(),
                        gateway: "local".to_owned(),
                        current: 1,
                        w5m: 1,
                        w1h: 1,
                        w24h: 1,
                    },
                    NotificationAttemptRow {
                        status: "untouched".to_owned(),
                        gateway: "local".to_owned(),
                        current: 1,
                        w5m: 1,
                        w1h: 1,
                        w24h: 1,
                    },
                ],
                untouched: vec![NotificationUntouchedRow {
                    reason: "send_failed".to_owned(),
                    w5m: 1,
                    w1h: 1,
                    w24h: 1,
                }],
                settings: Some(NotificationSettingsRow {
                    inapp_enabled: true,
                    subscribe_enabled: true,
                    gateway_mode: "success".to_owned(),
                }),
            },
            exports: ExportMetrics {
                by_status: BTreeMap::from([("failed".to_owned(), 1), ("running".to_owned(), 1)]),
                failed_w5m: 1,
                failed_w1h: 1,
                failed_w24h: 1,
                retry_exhausted: 1,
                retry_exhausted_w5m: 1,
                retry_exhausted_w1h: 1,
                retry_exhausted_w24h: 1,
                stale_running: 1,
                oldest_running_age_seconds: 900.0,
            },
            archives: ArchiveMetrics {
                by_status: BTreeMap::from([("failed".to_owned(), 1)]),
                failed_w5m: 1,
                failed_w1h: 1,
                failed_w24h: 1,
                reclaimed_w5m: 1,
                reclaimed_w1h: 1,
                reclaimed_w24h: 1,
                stale_running: 1,
                oldest_running_age_seconds: 720.0,
            },
            reports: ReportMetrics {
                daily_orders_rows: 10,
                daily_orders_latest_rebuilt_epoch: 1_700_000_000,
                daily_orders_latest_rebuilt_age_seconds: 120.0,
                daily_stock_rows: 10,
                daily_stock_latest_rebuilt_epoch: 1_700_000_000,
                daily_stock_latest_rebuilt_age_seconds: 120.0,
                rebuild_success_w5m: 1,
                rebuild_success_w1h: 2,
                rebuild_success_w24h: 3,
                snapshot_confirmed_w5m: 1,
                snapshot_confirmed_w1h: 1,
                snapshot_confirmed_w24h: 1,
            },
            access_denied: AccessDeniedMetrics {
                w5m: 30,
                w1h: 30,
                w24h: 30,
            },
        }
    }

    fn policy() -> MonitoringPolicy {
        MonitoringPolicy {
            export_stale_seconds: 600,
            export_max_attempts: 3,
            archive_stale_seconds: 600,
        }
    }

    #[test]
    fn renders_required_metrics_and_ratios() {
        let snapshot = sample_snapshot();
        let counters = ProcessCounters {
            access_denied_total: 7,
            report_rebuild_failures_total: 2,
            subscribe_gateway_requests_total: 5,
            subscribe_gateway_errors_total: 1,
        };
        let body = render_prometheus(
            Some(&snapshot),
            ready(),
            counters,
            true,
            21,
            "0.1.0",
            &policy(),
        );

        for expected in [
            "b2b_build_info{version=\"0.1.0\"} 1",
            "b2b_metrics_scrape_success 1",
            "b2b_db_up 1",
            "b2b_health_ready 1",
            "b2b_schema_version 21",
            "b2b_schema_expected_version 21",
            "b2b_schema_ok 1",
            "b2b_outbox_events{event_class=\"notification\",status=\"pending\"} 120",
            "b2b_outbox_oldest_pending_age_seconds{event_class=\"notification\"} 95",
            "b2b_outbox_lease_expired_events{event_class=\"notification\"} 1",
            "b2b_notification_send_attempts{status=\"failed\",gateway=\"local\"} 1",
            "b2b_notification_untouched_window{reason=\"send_failed\",window=\"5m\"} 1",
            "b2b_notification_untouched_ratio{window=\"5m\"} 0.166667",
            "b2b_subscribe_gateway_error_ratio{gateway=\"local\",window=\"5m\"} 0.2",
            "b2b_notification_gateway_mode{mode=\"success\"} 1",
            "b2b_export_jobs{status=\"failed\"} 1",
            "b2b_export_jobs_failed_window{window=\"5m\"} 1",
            "b2b_export_jobs_retry_exhausted 1",
            "b2b_export_jobs_retry_exhausted_window{window=\"5m\"} 1",
            "b2b_export_jobs_stale_running 1",
            "b2b_export_jobs_oldest_running_age_seconds 900",
            "b2b_export_jobs_stale_seconds 600",
            "b2b_export_jobs_max_attempts 3",
            "b2b_archive_batches_failed_window{window=\"5m\"} 1",
            "b2b_archive_batches_reclaimed_window{window=\"5m\"} 1",
            "b2b_archive_batches_stale_running 1",
            "b2b_archive_batches_stale_seconds 600",
            "b2b_report_daily_orders_latest_rebuilt_age_seconds 120",
            "b2b_report_daily_stock_latest_rebuilt_age_seconds 120",
            "b2b_report_rebuild_success_window{window=\"5m\"} 1",
            "b2b_report_snapshot_confirmed_window{window=\"5m\"} 1",
            "b2b_report_rebuild_failures_total 2",
            "b2b_access_denied_window{window=\"5m\"} 30",
            "b2b_access_denied_total 7",
            "b2b_subscribe_gateway_requests_total{gateway=\"local\"} 5",
            "b2b_subscribe_gateway_errors_total{gateway=\"local\"} 1",
        ] {
            assert!(
                body.contains(expected),
                "missing metric line: {expected}\n{body}"
            );
        }
    }

    #[test]
    fn scrape_failure_does_not_mark_readiness_down() {
        let counters = ProcessCounters {
            access_denied_total: 3,
            report_rebuild_failures_total: 1,
            subscribe_gateway_requests_total: 2,
            subscribe_gateway_errors_total: 1,
        };
        // 数据库连通与 schema 正常，仅监控聚合失败：readiness 仍为 1，聚合失败单独出指标。
        let body = render_prometheus(None, ready(), counters, false, 21, "0.1.0", &policy());
        assert!(body.contains("b2b_metrics_scrape_success 0"));
        assert!(body.contains("b2b_db_up 1"));
        assert!(body.contains("b2b_health_ready 1"));
        assert!(body.contains("b2b_schema_version 21"));
        assert!(body.contains("b2b_schema_ok 1"));
        assert!(body.contains("b2b_access_denied_total 3"));
        assert!(!body.contains("b2b_outbox_events{"));
    }

    #[test]
    fn database_down_marks_not_ready_but_keeps_process_counters() {
        let counters = ProcessCounters {
            access_denied_total: 3,
            ..ProcessCounters::default()
        };
        let body = render_prometheus(
            None,
            MonitoringReadiness::default(),
            counters,
            false,
            21,
            "0.1.0",
            &policy(),
        );
        assert!(body.contains("b2b_metrics_scrape_success 0"));
        assert!(body.contains("b2b_db_up 0"));
        assert!(body.contains("b2b_health_ready 0"));
        assert!(body.contains("b2b_schema_version 0"));
        assert!(body.contains("b2b_schema_ok 0"));
        assert!(body.contains("b2b_access_denied_total 3"));
    }

    #[test]
    fn outdated_schema_marks_not_ready() {
        let snapshot = sample_snapshot();
        let readiness = MonitoringReadiness {
            db_up: true,
            schema_version: Some(20),
        };
        let body = render_prometheus(
            Some(&snapshot),
            readiness,
            ProcessCounters::default(),
            true,
            21,
            "0.1.0",
            &policy(),
        );
        assert!(body.contains("b2b_schema_version 20"));
        assert!(body.contains("b2b_schema_expected_version 21"));
        assert!(body.contains("b2b_schema_ok 0"));
        assert!(body.contains("b2b_health_ready 0"));
        assert!(body.contains("b2b_metrics_scrape_success 1"));
    }

    #[test]
    fn unknown_gateway_is_normalized_to_other() {
        let mut snapshot = sample_snapshot();
        snapshot
            .notifications
            .attempts
            .push(NotificationAttemptRow {
                status: "sent".to_owned(),
                gateway: "evil\"gateway".to_owned(),
                current: 1,
                w5m: 1,
                w1h: 1,
                w24h: 1,
            });
        let body = render_prometheus(
            Some(&snapshot),
            ready(),
            ProcessCounters::default(),
            true,
            21,
            "0.1.0",
            &policy(),
        );
        assert!(
            body.contains("b2b_notification_send_attempts{status=\"sent\",gateway=\"other\"} 1")
        );
        assert!(
            body.contains("b2b_subscribe_gateway_error_ratio{gateway=\"other\",window=\"5m\"} 0")
        );
        assert!(!body.contains("evil"));
    }

    #[test]
    fn cache_ttl_parses_env_with_zero_disable_and_default() {
        assert_eq!(
            cache_ttl_from_lookup(|_| None),
            Duration::from_secs(DEFAULT_METRICS_CACHE_TTL_SECONDS)
        );
        assert_eq!(
            cache_ttl_from_lookup(
                |key| (key == "METRICS_CACHE_TTL_SECONDS").then(|| "0".to_owned())
            ),
            Duration::ZERO
        );
        assert_eq!(
            cache_ttl_from_lookup(
                |key| (key == "METRICS_CACHE_TTL_SECONDS").then(|| "abc".to_owned())
            ),
            Duration::from_secs(DEFAULT_METRICS_CACHE_TTL_SECONDS)
        );
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(escape_label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }

    #[test]
    fn policy_parses_env_overrides_with_defaults() {
        let defaults = policy_from_lookup(|_| None);
        assert_eq!(defaults, MonitoringPolicy::default());

        let custom = policy_from_lookup(|key| match key {
            "EXPORT_JOB_STALE_SECONDS" => Some("120".to_owned()),
            "EXPORT_JOB_MAX_ATTEMPTS" => Some("5".to_owned()),
            "ARCHIVE_JOB_STALE_SECONDS" => Some("300".to_owned()),
            _ => None,
        });
        assert_eq!(
            custom,
            MonitoringPolicy {
                export_stale_seconds: 120,
                export_max_attempts: 5,
                archive_stale_seconds: 300,
            }
        );

        let invalid = policy_from_lookup(|key| match key {
            "EXPORT_JOB_STALE_SECONDS" => Some("0".to_owned()),
            "EXPORT_JOB_MAX_ATTEMPTS" => Some("abc".to_owned()),
            "ARCHIVE_JOB_STALE_SECONDS" => Some("-1".to_owned()),
            _ => None,
        });
        assert_eq!(invalid, MonitoringPolicy::default());
    }
}
