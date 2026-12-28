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

/// readiness：数据库连通性与 schema 迁移版本。
///
/// 生产环境（`APP_ENV=production`）不回显数据库错误细节，只回「不可用」，细节进日志。
pub async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    let expose_detail = !state.environment.is_production();
    let (database_check, schema_check) = match state.database() {
        Some(pg) => (
            pg.health_check(state.db_health_timeout, expose_detail)
                .await,
            pg.schema_check(state.db_health_timeout, expose_detail)
                .await,
        ),
        None => (
            Check::down(
                "database",
                if expose_detail {
                    "未注入数据库适配器"
                } else {
                    "不可用"
                },
            ),
            Check::down(
                "schema",
                if expose_detail {
                    "未注入数据库适配器"
                } else {
                    "不可用"
                },
            ),
        ),
    };

    // R3.9-2：检查项固定恰 4 项（database/schema/secrets/fence）。secrets 只比版本号集合、
    // 不解密；fence 恒 up 且 detail 仅回显 mode，绝不参与 503 聚合。
    let secrets_check = state
        .secrets_keyring_check(state.db_health_timeout, expose_detail)
        .await;
    let fence_check =
        Check::up("fence").with_detail(format!("mode={}", state.write_fence_mode.as_str()));

    let readiness = Readiness::from_checks(vec![
        database_check,
        schema_check,
        secrets_check,
        fence_check,
    ]);
    let status = if readiness.is_ready() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (status, Json(readiness))
}
