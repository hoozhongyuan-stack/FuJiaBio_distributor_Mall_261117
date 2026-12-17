//! 健康检查。
//!
//! - `GET /health/live`：liveness，只要进程能响应就 200，不查任何外部依赖；
//! - `GET /health/ready`：readiness，数据库连通 + schema 已迁移，任一 down 即 503。
//!
//! 两者分离，避免数据库抖动导致编排系统反复重启进程。

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use b2b_core::health::{Check, Readiness};
use serde::Serialize;

use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct Liveness {
    pub status: &'static str,
    pub service: &'static str,
    pub version: &'static str,
}

/// liveness：不访问数据库。
pub async fn live() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(Liveness {
            status: "up",
            service: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
        }),
    )
}

/// readiness：数据库连通性与 schema 版本。
pub async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    let checks = match state.pg.as_ref() {
        Some(pg) => vec![
            pg.health_check(state.db_health_timeout).await,
            pg.schema_check(state.db_health_timeout).await,
        ],
        None => vec![Check::down("database", "未注入数据库适配器")],
    };

    let readiness = Readiness::from_checks(checks);
    let status = if readiness.is_ready() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (status, Json(readiness))
}
