//! M5-05 工作台路由（登录员工；按模块权限裁剪与四维范围）。

use axum::Json;
use axum::extract::State;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// `GET /api/v1/admin/dashboard`
pub async fn summary(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let payload = state
        .dashboard_workflow()
        .summary(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}
