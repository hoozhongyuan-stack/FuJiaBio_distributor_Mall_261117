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
use b2b_core::health::{Check, CheckStatus, Readiness};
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
    let checks = match state.database() {
        Some(pg) => vec![
            pg.health_check(state.db_health_timeout, expose_detail)
                .await,
            pg.schema_check(state.db_health_timeout, expose_detail)
                .await,
        ],
        None => vec![Check::down(
            "database",
            if expose_detail {
                "未注入数据库适配器"
            } else {
                "不可用"
            },
        )],
    };

    let mut checks = checks;
    // 凭据主密钥环完备性检查（B3/S7；复评修订）：只查 app_secrets 的 key_version 是否都在
    // 密钥环内，不解密；仅 active 版本缺失判 down，历史版本缺失只告警并保持 up。
    // 数据库/schema 已 up 且注入了主密钥时执行。
    if state.secret_key_versions().is_some()
        && checks.iter().all(|check| check.status == CheckStatus::Up)
    {
        checks.push(
            state
                .secrets_keyring_check(state.db_health_timeout, expose_detail)
                .await,
        );
    }

    let readiness = Readiness::from_checks(checks);
    let status = if readiness.is_ready() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (status, Json(readiness))
}
