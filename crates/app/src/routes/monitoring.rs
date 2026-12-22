//! `GET /metrics`：Prometheus 文本格式最小指标端点（G5-5）。
//!
//! 仅部署在应用内网端口，不经 Nginx 对外暴露；只输出聚合计数与固定标签，
//! 不包含客户、订单、文件路径、IP、连接串或密钥。数据库不可用时仍返回 200
//! 与 `b2b_metrics_scrape_success 0` / `b2b_health_ready 0`，便于告警规则区分
//! 「进程存活但依赖异常」；真实就绪探针仍以 `/health/ready` 为准。

use std::time::Duration;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use b2b_adapters::migrate::EXPECTED_SCHEMA_VERSION;
use b2b_core::observability::process_counters;

use crate::monitoring::{policy_from_env, render_prometheus};
use crate::state::AppState;

const METRICS_TIMEOUT: Duration = Duration::from_secs(2);

pub async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    let policy = policy_from_env();
    let snapshot = match state.database() {
        Some(pg) => {
            match pg
                .monitoring_snapshot(
                    METRICS_TIMEOUT,
                    &policy,
                    &crate::worker::NOTIFICATION_EVENTS,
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
    let body = render_prometheus(
        snapshot.as_ref(),
        process_counters(),
        scrape_ok,
        EXPECTED_SCHEMA_VERSION,
        env!("CARGO_PKG_VERSION"),
        &policy,
    );
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
}
