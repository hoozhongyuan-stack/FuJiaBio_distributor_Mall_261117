//! `GET /metrics`：Prometheus 文本格式最小指标端点（G5-5）。
//!
//! 部署约束：只挂载在独立 metrics 监听（默认 `127.0.0.1:9090`，见 `server.rs`），
//! 不在主业务路由与 Nginx 公网入口暴露；只输出聚合计数与固定枚举标签，
//! 不包含客户、订单、文件路径、IP、连接串或密钥。
//!
//! 故障语义：readiness（`b2b_db_up`/`b2b_health_ready`/`b2b_schema_*`）独立探测，
//! 不依赖监控聚合；聚合失败只置 `b2b_metrics_scrape_success 0`，不伪装成 readiness 不可用。

use std::time::Duration;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use b2b_adapters::migrate::EXPECTED_SCHEMA_VERSION;
use b2b_adapters::monitoring::MonitoringReadiness;
use b2b_core::observability::process_counters;

use crate::monitoring::{cache_ttl_from_env, policy_from_env, render_prometheus};
use crate::state::AppState;

const METRICS_TIMEOUT: Duration = Duration::from_secs(2);

pub async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    let policy = policy_from_env();
    let cache_ttl = state.metrics_cache_ttl.unwrap_or_else(cache_ttl_from_env);
    let readiness = match state.database() {
        Some(pg) => pg.monitoring_readiness(METRICS_TIMEOUT).await,
        None => MonitoringReadiness::default(),
    };
    let snapshot = match state.database() {
        Some(pg) => {
            match pg
                .monitoring_snapshot(
                    METRICS_TIMEOUT,
                    &policy,
                    &crate::worker::NOTIFICATION_EVENTS,
                    cache_ttl,
                )
                .await
            {
                Ok(snapshot) => Some(snapshot),
                Err(_) => {
                    tracing::warn!(signal = "metrics.scrape.failed", "监控指标数据库采集失败");
                    None
                }
            }
        }
        None => None,
    };
    let scrape_ok = snapshot.is_some();
    // 同步刷新 secrets 缺失计数指标（只比 key_version 是否覆盖，不解密、不阻塞 503 聚合）。
    if state.database().is_some() && state.secret_key_versions().is_some() {
        let _ = state.secrets_keyring_check(METRICS_TIMEOUT, false).await;
    }
    let snap = state.settings_snapshot_holder().current();
    let mut body = render_prometheus(
        snapshot.as_ref(),
        readiness,
        process_counters(),
        scrape_ok,
        EXPECTED_SCHEMA_VERSION,
        env!("CARGO_PKG_VERSION"),
        &policy,
    );
    body.push_str(&crate::monitoring::render_config_center_metrics(
        state.write_fence_mode.as_str(),
        snap.config_version,
        snap.built_at,
        snap.gateway_disabled,
        state.secrets_missing_count(),
        state.secret_active_key_version(),
        chrono::Utc::now(),
    ));
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
}
