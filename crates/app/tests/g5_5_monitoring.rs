//! G5-5 监控与告警（真实数据库）：制造 outbox 积压/失败、通知发送失败、
//! 导出失败/超时、归档失败/回收、403 峰值等场景，验证 `/metrics` 输出可被规则消费。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test g5_5_monitoring -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_app::{AppState, build_router};
use b2b_core::ShopTimeZone;
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

fn short_tag(tag: &str) -> &str {
    &tag[tag.len().saturating_sub(8)..]
}

fn metric_value(body: &str, prefix: &str) -> f64 {
    body.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .unwrap_or_else(|| panic!("缺少指标 {prefix}，响应片段：\n{body}"))
        .trim()
        .parse::<f64>()
        .unwrap_or_else(|_| panic!("指标 {prefix} 值无法解析"))
}

#[tokio::test]
async fn metrics_without_database_reports_scrape_failure() {
    let response = build_router(AppState::without_database())
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("metrics 请求");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("读取 metrics 响应")
        .to_bytes();
    let body = String::from_utf8(body.to_vec()).expect("metrics 应为 UTF-8");
    assert_eq!(metric_value(&body, "b2b_metrics_scrape_success "), 0.0);
    assert_eq!(metric_value(&body, "b2b_db_up "), 0.0);
    assert_eq!(metric_value(&body, "b2b_health_ready "), 0.0);
    assert_eq!(metric_value(&body, "b2b_schema_version "), 0.0);
    assert_eq!(metric_value(&body, "b2b_schema_ok "), 0.0);
    assert!(body.contains("b2b_access_denied_total "));
    assert!(body.contains("b2b_report_rebuild_failures_total "));
}

#[tokio::test]
#[ignore = "需要真实 PostgreSQL；CI sqlx job 用 --include-ignored 运行"]
async fn metrics_endpoint_exposes_actionable_signals() {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("g5_5_monitoring 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let tag = format!("g55{}", run_suffix());
    let tiny = short_tag(&tag).to_owned();

    // 最小客户夹具（通知发送尝试/未触达外键依赖 customers）。
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("G5-5等级{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种客户等级");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("g5_5_user_{tiny}"))
            .bind(format!("1365{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("G5KH5{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status, group_name,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '监控联系人', $4, 'approved', $5, true, true, now())
         RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("G5-5客户{tiny}"))
    .bind(format!("1365{tiny}"))
    .bind(format!("G5-5分组{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    // 场景 1：outbox 积压/失败（含通知事件）。
    sqlx::query(
        "INSERT INTO outbox_events
           (event_type, aggregate_type, aggregate_id, payload, dedupe_key, status,
            attempts, available_at, created_at)
         VALUES ('order.submitted', 'order', 1, '{}'::jsonb, $1, 'pending', 0,
                 now() - interval '2 minutes', now() - interval '3 minutes')",
    )
    .bind(format!("g5_5_outbox_pending_{tag}"))
    .execute(&pool)
    .await
    .expect("种 outbox pending 通知事件");
    sqlx::query(
        "INSERT INTO outbox_events
           (event_type, aggregate_type, aggregate_id, payload, dedupe_key, status,
            attempts, available_at, created_at)
         VALUES ('coupon.arrived', 'coupon', 1, '{}'::jsonb, $1, 'failed', 5,
                 now() - interval '10 minutes', now() - interval '11 minutes')",
    )
    .bind(format!("g5_5_outbox_failed_{tag}"))
    .execute(&pool)
    .await
    .expect("种 outbox failed 通知事件");

    // 场景 2：通知发送失败 + 未触达 + 本地订阅网关错误率。
    for (status, reason, key) in [
        ("sent", "", "sent"),
        ("failed", "send_failed", "failed"),
        ("untouched", "not_authorized", "untouched"),
    ] {
        sqlx::query(
            "INSERT INTO notification_send_attempts
               (customer_id, node, channel, gateway, status, reason, dedupe_key)
             VALUES ($1, 'order_submitted', 'subscribe', 'local', $2, $3, $4)",
        )
        .bind(customer_id)
        .bind(status)
        .bind(reason)
        .bind(format!("g5_5_attempt_{key}_{tag}"))
        .execute(&pool)
        .await
        .expect("种通知发送尝试");
    }
    sqlx::query(
        "INSERT INTO notification_untouched (customer_id, node, reason)
         VALUES ($1, 'order_submitted', 'send_failed')",
    )
    .bind(customer_id)
    .execute(&pool)
    .await
    .expect("种通知未触达");

    // 场景 3：导出任务失败/重试耗尽 + running 超时。
    sqlx::query(
        "INSERT INTO export_jobs
           (job_no, export_type, filters, status, error, attempts, started_at,
            processing_at, finished_at, updated_at)
         VALUES ($1, 'daily_orders', '{}'::jsonb, 'failed', 'g5-5 导出失败', 3,
                 now() - interval '2 minutes', now() - interval '2 minutes', now(), now())",
    )
    .bind(format!("G55EXPFAIL{tag}"))
    .execute(&pool)
    .await
    .expect("种导出失败任务");
    sqlx::query(
        "INSERT INTO export_jobs
           (job_no, export_type, filters, status, attempts, started_at,
            processing_at, updated_at)
         VALUES ($1, 'daily_stock', '{}'::jsonb, 'running', 1,
                 now() - interval '2 hours', now() - interval '2 hours', now() - interval '2 hours')",
    )
    .bind(format!("G55EXPSTALE{tag}"))
    .execute(&pool)
    .await
    .expect("种导出超时任务");

    // 场景 4：归档批次失败 + running 超时 + 回收审计。
    sqlx::query(
        "INSERT INTO archive_batches
           (batch_no, archive_type, retention_months, cutoff_at, status, error,
            started_at, finished_at, updated_at)
         VALUES ($1, 'orders', 24, now() - interval '2 years', 'failed', 'g5-5 归档失败',
                 now() - interval '1 minute', now(), now())",
    )
    .bind(format!("G55ARCFAIL{tag}"))
    .execute(&pool)
    .await
    .expect("种归档失败批次");
    let stale_inserted = sqlx::query(
        "INSERT INTO archive_batches
           (batch_no, archive_type, retention_months, cutoff_at, status,
            started_at, processing_at, updated_at)
         VALUES ($1, 'stock', 24, now() - interval '2 years', 'running',
                 now() - interval '2 hours', now() - interval '2 hours', now() - interval '2 hours')
         ON CONFLICT (archive_type) WHERE status IN ('pending', 'running') DO NOTHING",
    )
    .bind(format!("G55ARCSTALE{tag}"))
    .execute(&pool)
    .await
    .expect("种归档超时批次")
    .rows_affected();
    sqlx::query(
        "INSERT INTO audit_logs (action, object_type, object_id, result, after_data)
         VALUES ('archive.reclaimed', 'archive_batch', 1, 'ok', '{}'::jsonb)",
    )
    .execute(&pool)
    .await
    .expect("种归档回收审计");

    // 场景 5：报表快照行 + 重算/确认审计。
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'G5-5监控仓', false) RETURNING id",
    )
    .bind(format!("G55WH{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    sqlx::query(
        "INSERT INTO report_daily_orders
           (business_date, warehouse_id, order_count, gross_amount_cent, discount_cent,
            net_received_cent, sale_cost, gross_profit, rebuilt_at)
         VALUES (CURRENT_DATE, $1, 0, 0, 0, 0, 0, 0, now())",
    )
    .bind(warehouse_id)
    .execute(&pool)
    .await
    .expect("种日订单报表");
    sqlx::query(
        "INSERT INTO report_daily_stock
           (business_date, warehouse_id, in_qty, out_qty, net_qty, closing_qty,
            closing_cost_value, rebuilt_at)
         VALUES (CURRENT_DATE, $1, 0, 0, 0, 0, 0, now())",
    )
    .bind(warehouse_id)
    .execute(&pool)
    .await
    .expect("种日库存报表");
    sqlx::query(
        "INSERT INTO audit_logs (action, object_type, result, after_data)
         VALUES ('report.rebuilt', 'report', 'ok', '{\"report_type\":\"daily_orders\"}'::jsonb),
                ('report.snapshot_confirmed', 'report_snapshot', 'ok', '{}'::jsonb)",
    )
    .execute(&pool)
    .await
    .expect("种报表审计");

    // 场景 6：access.denied 403 峰值（审计表为数据来源）。
    sqlx::query(
        "INSERT INTO audit_logs (action, object_type, result, request_id)
         VALUES ('access.denied', 'permission', 'failed', $1),
                ('access.denied', 'permission', 'failed', $2),
                ('access.denied', 'permission', 'failed', $3)",
    )
    .bind(format!("g5-5-403-a-{tiny}"))
    .bind(format!("g5-5-403-b-{tiny}"))
    .bind(format!("g5-5-403-c-{tiny}"))
    .execute(&pool)
    .await
    .expect("种 access.denied 审计");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    let health = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("readiness 请求");
    assert_eq!(health.status(), StatusCode::OK, "readiness 应返回 200");

    let response = router
        .oneshot(
            Request::builder()
                .uri("/metrics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("metrics 请求");
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.starts_with("text/plain"),
        "content-type 应为 Prometheus 文本：{content_type}"
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("读取 metrics 响应")
        .to_bytes();
    let body = String::from_utf8(body.to_vec()).expect("metrics 应为 UTF-8");

    assert_eq!(metric_value(&body, "b2b_metrics_scrape_success "), 1.0);
    assert_eq!(metric_value(&body, "b2b_health_ready "), 1.0);
    assert_eq!(metric_value(&body, "b2b_schema_ok "), 1.0);
    assert_eq!(
        metric_value(&body, "b2b_schema_version "),
        b2b_adapters::migrate::EXPECTED_SCHEMA_VERSION as f64
    );

    assert!(
        metric_value(
            &body,
            "b2b_outbox_events{event_class=\"notification\",status=\"pending\"} "
        ) >= 1.0
    );
    assert!(
        metric_value(
            &body,
            "b2b_outbox_oldest_pending_age_seconds{event_class=\"notification\"} "
        ) >= 60.0
    );
    assert!(
        metric_value(
            &body,
            "b2b_outbox_events{event_class=\"notification\",status=\"failed\"} "
        ) >= 1.0
    );

    assert!(
        metric_value(
            &body,
            "b2b_notification_send_attempts_window{status=\"failed\",gateway=\"local\",window=\"5m\"} "
        ) >= 1.0
    );
    assert!(
        metric_value(
            &body,
            "b2b_notification_untouched_window{reason=\"not_authorized\",window=\"5m\"} "
        ) >= 1.0
    );
    assert!(
        metric_value(
            &body,
            "b2b_subscribe_gateway_error_ratio{gateway=\"local\",window=\"5m\"} "
        ) > 0.0
    );

    assert!(metric_value(&body, "b2b_export_jobs_failed_window{window=\"5m\"} ") >= 1.0);
    assert!(metric_value(&body, "b2b_export_jobs_retry_exhausted ") >= 1.0);
    assert!(metric_value(&body, "b2b_export_jobs_stale_running ") >= 1.0);
    assert!(metric_value(&body, "b2b_export_jobs_oldest_running_age_seconds ") >= 600.0);

    assert!(metric_value(&body, "b2b_archive_batches_failed_window{window=\"5m\"} ") >= 1.0);
    assert!(
        metric_value(
            &body,
            "b2b_archive_batches_reclaimed_window{window=\"5m\"} "
        ) >= 1.0
    );
    if stale_inserted > 0 {
        assert!(metric_value(&body, "b2b_archive_batches_stale_running ") >= 1.0);
    }

    assert!(metric_value(&body, "b2b_report_daily_orders_rows ") >= 1.0);
    assert!(metric_value(&body, "b2b_report_daily_stock_rows ") >= 1.0);
    assert!(
        metric_value(
            &body,
            "b2b_report_daily_orders_latest_rebuilt_timestamp_seconds "
        ) > 0.0
    );
    assert!(metric_value(&body, "b2b_report_rebuild_success_window{window=\"5m\"} ") >= 1.0);
    assert!(
        metric_value(
            &body,
            "b2b_report_snapshot_confirmed_window{window=\"5m\"} "
        ) >= 1.0
    );

    assert!(metric_value(&body, "b2b_access_denied_window{window=\"5m\"} ") >= 3.0);

    // 清理允许删除的夹具行（audit_logs / archive_batches 只追加，保留供追溯）。
    sqlx::query("DELETE FROM export_jobs WHERE job_no LIKE $1")
        .bind(format!("G55EXP%{tag}"))
        .execute(&pool)
        .await
        .expect("清理导出任务");
    sqlx::query("DELETE FROM outbox_events WHERE dedupe_key LIKE $1")
        .bind(format!("g5_5_outbox_%{tag}"))
        .execute(&pool)
        .await
        .expect("清理 outbox");
    sqlx::query("DELETE FROM notification_send_attempts WHERE dedupe_key LIKE $1")
        .bind(format!("g5_5_attempt_%{tag}"))
        .execute(&pool)
        .await
        .expect("清理通知发送尝试");
    sqlx::query("DELETE FROM report_daily_orders WHERE warehouse_id = $1")
        .bind(warehouse_id)
        .execute(&pool)
        .await
        .expect("清理日订单报表");
    sqlx::query("DELETE FROM report_daily_stock WHERE warehouse_id = $1")
        .bind(warehouse_id)
        .execute(&pool)
        .await
        .expect("清理日库存报表");
}
