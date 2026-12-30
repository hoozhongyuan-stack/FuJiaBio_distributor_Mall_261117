//! 业务员小程序端路由：本人提成查询（只读、仅本人）。
//!
//! 不提供 `salesperson_id` 入参：员工/管理员查他人走既有 `/admin/commission/*`
//! 授权与数据范围，本入口不扩权。

use axum::Json;
use axum::extract::{Query, State};
use b2b_core::AppError;
use b2b_modules::{AccessEntry, IdentityKind};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{actor_of, require_permission_with_entry, salesperson_target};
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 我的提成查询（`GET /api/v1/salesman/commission?month=YYYY-MM`）。
#[derive(Debug, Deserialize)]
pub struct CommissionQuery {
    pub month: Option<String>,
}

/// `GET /api/v1/salesman/performance`（本人业绩汇总，仅业务员身份 + `sales.edit`）
pub async fn performance(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    if view.session.identity_kind != IdentityKind::Salesperson {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(&view),
                "/api/v1/salesman/performance",
                "sales.edit",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    require_permission_with_entry(
        &state,
        &view,
        "sales.edit",
        &salesperson_target(&view),
        AccessEntry::List,
    )
    .await?;
    let body = state
        .salesman_commission_workflow()
        .performance(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/salesman/commission?month=YYYY-MM`（仅业务员身份 + `sales.edit`）
///
/// 与 `performance` 同口径：非业务员身份或缺少 `sales.edit` 返回 403，并写
/// `access.denied` 审计（`after_data = { permission_code: "sales.edit", endpoint_template: "/api/v1/salesman/commission", ... }`，
/// `actor_identity` 为 `{identity_kind}:{identity_code}`，附带当前 `request_id`）。
pub async fn commission(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<CommissionQuery>,
) -> Result<Json<Value>, ApiError> {
    if view.session.identity_kind != IdentityKind::Salesperson {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(&view),
                "/api/v1/salesman/commission",
                "sales.edit",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    require_permission_with_entry(
        &state,
        &view,
        "sales.edit",
        &salesperson_target(&view),
        AccessEntry::List,
    )
    .await?;
    let month = query.month.unwrap_or_default();
    let body = state
        .salesman_commission_workflow()
        .execute(Some(&view), &month)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}
