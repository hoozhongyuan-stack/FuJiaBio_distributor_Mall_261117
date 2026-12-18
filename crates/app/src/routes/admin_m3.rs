//! 后台打印路由（M3-04）：打印队列。
//!
//! 授权与数据范围：`print.execute` + 会话注入的仓库/归属/时间范围（AGENTS.md R12）。
//! 权限在用例层先判（未授权不查库），前端传的 `warehouse_id` 只作筛选、不放宽范围。

use axum::Json;
use axum::extract::{Query, State};
use b2b_workflows::ListPrintJobsRequest;
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 打印队列查询（契约 `GET /admin/print-jobs`）。
#[derive(Debug, Deserialize)]
pub struct AdminPrintJobsQuery {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub is_reprint: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// `GET /api/v1/admin/print-jobs`
pub async fn list_print_jobs(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminPrintJobsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListPrintJobsRequest {
        status: query.status,
        warehouse_id: query.warehouse_id,
        is_reprint: query.is_reprint,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .print_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}
