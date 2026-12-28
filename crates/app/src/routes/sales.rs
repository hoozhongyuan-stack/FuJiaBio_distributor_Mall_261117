//! 业务员路由：邀请太阳码、拜访打卡、跟进记录。
//!
//! 打卡只接受现场拍照：
//! - 请求体必须带 `source = "camera"`（缺省视为 camera），`album`/`file` 直接 422；
//! - `photo_file_id` 必须是已上传的私密文件；
//! - 定位与照片缺一不可，不能只填备注就打卡（U18）。
//!
//! 文字跟进是独立能力，不受相册/定位权限影响。

use axum::Json;
use axum::extract::{Path, Query, State};
use b2b_core::{AppError, CustomerId, FileId, IdentityId};
use b2b_modules::{AccessTarget, IdentityKind, RecordScope, SalespersonScope};
use b2b_workflows::NewVisit;
use chrono::Months;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::routes::admin::{require_permission, salesperson_target};
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 邀请创建请求。
#[derive(Debug, Deserialize)]
pub struct InviteBody {
    #[serde(default = "default_home")]
    pub share_target: String,
    pub share_ref: Option<String>,
}

fn default_home() -> String {
    "home".to_owned()
}

/// 打卡请求。
#[derive(Debug, Deserialize)]
pub struct VisitBody {
    pub customer_id: i64,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default)]
    pub address_text: String,
    pub photo_file_id: i64,
    /// 现场拍照固定为 camera；相册/文件导入不接受。
    #[serde(default = "default_camera")]
    pub source: String,
}

fn default_camera() -> String {
    "camera".to_owned()
}

/// 跟进请求。
#[derive(Debug, Deserialize)]
pub struct FollowUpBody {
    pub customer_id: i64,
    pub content: String,
}

/// 列表查询。
#[derive(Debug, Deserialize)]
pub struct RecordQuery {
    pub customer_id: Option<i64>,
    pub salesperson_id: Option<i64>,
    pub limit: Option<i64>,
}

/// `POST /api/v1/sales/invites`
pub async fn create_invite(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<InviteBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "sales.edit",
        &AccessTarget::for_salesperson(view.session.identity_id),
    )
    .await?;
    let salesperson_id = require_salesperson(&view)?;
    let invite = state
        .customer_admin_workflow()
        .create_invite(
            salesperson_id,
            &body.share_target,
            body.share_ref.as_deref(),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "invite_id": invite.invite_id,
        "token": invite.token,
        "sun_code_payload": invite.sun_code_payload(),
        "share_target": invite.share_target,
        "share_ref": invite.share_ref,
        "expires_at": invite.expires_at.map(|at| at.to_rfc3339()),
    })))
}

/// `POST /api/v1/invites/{token}/resolve` 的兼容入口（业务员自己扫自己的码也可记录）。
pub async fn resolve_invite(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(token): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let customer_id = state
        .customer_admin_workflow()
        .profile_by_identity(view.session.identity_id)
        .await
        .map_err(ApiError)?
        .map(|profile| profile.customer_id);
    let resolution = state
        .customer_admin_workflow()
        .resolve_invite(&token, Some(view.session.user_id), customer_id)
        .await
        .map_err(ApiError)?;
    // D10：与顾客侧 resolve 同口径返回 attributable 与不可归因原因码（不含敏感信息）。
    Ok(Json(json!({
        "salesperson_id": resolution.salesperson_id.get(),
        "salesperson_name": resolution.salesperson_name,
        "ownership_changed": resolution.ownership_changed,
        "current_owner_id": resolution.current_owner_id.map(|id| id.get()),
        "attributable": resolution.attributable,
        "attribution_blocked_reason": resolution.attribution_blocked_reason,
    })))
}

/// `POST /api/v1/sales/visits`
pub async fn create_visit(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<VisitBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "sales.edit",
        &AccessTarget::for_salesperson(view.session.identity_id),
    )
    .await?;
    let salesperson_id = require_salesperson(&view)?;

    if body.source != "camera" {
        return Err(ApiError(AppError::Validation(vec![
            b2b_core::FieldError::new(
                "source",
                "打卡只接受现场拍照；相册选图与文件导入不可作为打卡来源",
            ),
        ])));
    }
    if body.photo_file_id <= 0 {
        return Err(ApiError(AppError::Validation(vec![
            b2b_core::FieldError::new("photo_file_id", "打卡必须现场拍照"),
        ])));
    }

    let visit = state
        .visit_workflow()
        .check_in(&NewVisit {
            customer_id: CustomerId::new(body.customer_id),
            salesperson_id,
            user_id: view.session.user_id,
            latitude: body.latitude,
            longitude: body.longitude,
            address_text: body.address_text,
            photo_file_id: FileId::new(body.photo_file_id),
        })
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "visit_id": visit.visit_id,
        "customer_id": visit.customer_id.get(),
        "checked_in_at": visit.checked_in_at.to_rfc3339(),
        "photo_file_id": visit.photo_file_id.get(),
    })))
}

/// `GET /api/v1/sales/visits`
pub async fn list_visits(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<RecordQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "sales.edit", &salesperson_target(&view)).await?;
    let scope = record_scope(&state, &view, &query);
    let visits = state
        .visit_workflow()
        .visits(scope)
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": visits.iter().map(|visit| json!({
            "visit_id": visit.visit_id,
            "customer_id": visit.customer_id.get(),
            "salesperson_id": visit.salesperson_id.get(),
            "latitude": visit.latitude,
            "longitude": visit.longitude,
            "address_text": visit.address_text,
            "photo_file_id": visit.photo_file_id.get(),
            "checked_in_at": visit.checked_in_at.to_rfc3339(),
        })).collect::<Vec<_>>()
    })))
}

/// `POST /api/v1/sales/follow-ups`
pub async fn create_follow_up(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<FollowUpBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "sales.edit",
        &AccessTarget::for_salesperson(view.session.identity_id),
    )
    .await?;
    let salesperson_id = require_salesperson(&view)?;
    let record = state
        .visit_workflow()
        .follow_up(
            CustomerId::new(body.customer_id),
            salesperson_id,
            &body.content,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "follow_up_id": record.follow_up_id,
        "customer_id": record.customer_id.get(),
        "content": record.content,
        "created_at": record.created_at.to_rfc3339(),
    })))
}

/// `GET /api/v1/sales/follow-ups`
pub async fn list_follow_ups(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<RecordQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "sales.edit", &salesperson_target(&view)).await?;
    let scope = record_scope(&state, &view, &query);
    let records = state
        .visit_workflow()
        .follow_ups(scope)
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": records.iter().map(|record| json!({
            "follow_up_id": record.follow_up_id,
            "customer_id": record.customer_id.get(),
            "salesperson_id": record.salesperson_id.get(),
            "content": record.content,
            "created_at": record.created_at.to_rfc3339(),
        })).collect::<Vec<_>>()
    })))
}

fn require_salesperson(view: &b2b_modules::SessionView) -> Result<IdentityId, ApiError> {
    if view.session.identity_kind == IdentityKind::Salesperson {
        Ok(view.session.identity_id)
    } else {
        Err(ApiError(AppError::Forbidden))
    }
}

/// 拜访/跟进查询范围：权限门禁与数据过滤统一按 `salesperson_scope`。
///
/// - `self` / `assigned`：记录业务员与客户当前归属都必须仍是本人；
/// - `all`：按可选 `salesperson_id` 过滤，不限制客户当前归属；
/// - 时间窗口：`months_limit` 为近 N 月，`None` 表示不限。
fn record_scope(
    state: &AppState,
    view: &b2b_modules::SessionView,
    query: &RecordQuery,
) -> RecordScope {
    let since = view
        .group
        .data
        .months_limit
        .filter(|months| *months > 0)
        .and_then(|months| state.now().checked_sub_months(Months::new(months as u32)));
    let (salesperson_id, customer_owner_id) = match view.group.data.salesperson_scope {
        SalespersonScope::SelfOnly | SalespersonScope::Assigned => (
            Some(view.session.identity_id),
            Some(view.session.identity_id),
        ),
        SalespersonScope::All => (query.salesperson_id.map(IdentityId::new), None),
    };
    RecordScope {
        customer_id: query.customer_id.map(CustomerId::new),
        salesperson_id,
        customer_owner_id,
        since,
        limit: query.limit.unwrap_or(50),
    }
}
