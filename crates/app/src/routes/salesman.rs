//! 业务员小程序端路由：本人提成查询（只读、仅本人）。
//!
//! 不提供 `salesperson_id` 入参：员工/管理员查他人走既有 `/admin/commission/*`
//! 授权与数据范围，本入口不扩权。

use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 我的提成查询（`GET /api/v1/salesman/commission?month=YYYY-MM`）。
#[derive(Debug, Deserialize)]
pub struct CommissionQuery {
    pub month: Option<String>,
}

/// `GET /api/v1/salesman/commission?month=YYYY-MM`
pub async fn commission(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<CommissionQuery>,
) -> Result<Json<Value>, ApiError> {
    let month = query.month.unwrap_or_default();
    let body = state
        .salesman_commission_workflow()
        .execute(Some(&view), &month)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}
