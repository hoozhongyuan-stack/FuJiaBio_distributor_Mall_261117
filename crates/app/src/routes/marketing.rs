//! 营销路由（M2-12/13 前端所需）：我的券、自领、后台券配置。
//!
//! 四类入口分别判定（AGENTS.md R12）：客户侧只看本人券；后台列表/新建/改状态各自校验
//! `marketing.view` / `marketing.edit`，未授权返回 403，不依赖前端隐藏按钮。
//! 领券是产生单据的 POST，契约要求 `Idempotency-Key`（同键同参返回首次券实例）。

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use b2b_core::{AppError, FieldError};
use b2b_modules::{
    AccessEntry, DecorationComponentInput, DecorationPageInput, DecorationSlotInput,
    DecorationSlotKind, IdentityKind, MaterialGroupChange, NewCouponConfig,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{
    actor_of, customer_target, require_permission, require_permission_with_entry,
};
use crate::routes::customer::require_customer_profile;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 我的券查询（契约 `GET /customers/me/coupons`）。
#[derive(Debug, Deserialize)]
pub struct MyCouponsQuery {
    pub status: Option<String>,
}

/// 后台券配置查询（契约 `GET /admin/coupons`）。
#[derive(Debug, Deserialize)]
pub struct AdminCouponQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 新建券配置请求（契约 `POST /admin/coupons`）。
#[derive(Debug, Deserialize)]
pub struct CreateCouponBody {
    pub name: String,
    pub kind: String,
    pub face_cent: i64,
    #[serde(default)]
    pub threshold_cent: i64,
    pub total_qty: i32,
    pub per_user_limit: Option<i32>,
    pub claim_start_at: Option<DateTime<Utc>>,
    pub claim_end_at: Option<DateTime<Utc>>,
    pub valid_from: DateTime<Utc>,
    pub valid_to: DateTime<Utc>,
    #[serde(default)]
    pub level_ids: Vec<i64>,
    #[serde(default)]
    pub category_ids: Vec<i64>,
    #[serde(default)]
    pub sku_ids: Vec<i64>,
}

/// 改券配置状态请求（契约 `PUT /admin/coupons/{coupon_id}/status`）。
#[derive(Debug, Deserialize)]
pub struct CouponStatusBody {
    pub status: String,
}

/// `GET /api/v1/customers/me/coupons`
pub async fn my_coupons(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<MyCouponsQuery>,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let body = state
        .marketing_workflow()
        .my_coupons(customer_id, query.status.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/coupons`（可领券列表，客户会话）
pub async fn claimable_coupons(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let body = state
        .marketing_workflow()
        .claimable_coupons(customer_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/coupons/{coupon_id}/claim`
pub async fn claim(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(coupon_id): Path<i64>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "领券必须携带 Idempotency-Key",
        )]))
    })?;
    let (body, _replayed) = state
        .marketing_workflow()
        .claim(
            customer_id,
            view.session.identity_id,
            coupon_id,
            &idempotency_key,
        )
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::OK, Json(body)))
}

/// `GET /api/v1/admin/coupons`
pub async fn admin_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminCouponQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.view", &customer_target(&view)).await?;
    let body = state
        .marketing_workflow()
        .admin_list(
            query.status.as_deref(),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/coupons`
pub async fn admin_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateCouponBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(&state, &view, "marketing.edit", &customer_target(&view)).await?;

    let config = NewCouponConfig {
        name: body.name,
        kind: body.kind,
        face_cent: body.face_cent,
        threshold_cent: body.threshold_cent,
        total_qty: body.total_qty,
        per_user_limit: body.per_user_limit.unwrap_or(1),
        claim_start_at: body.claim_start_at,
        claim_end_at: body.claim_end_at,
        valid_from: body.valid_from,
        valid_to: body.valid_to,
        level_ids: body.level_ids,
        category_ids: body.category_ids,
        sku_ids: body.sku_ids,
    };
    let created = state
        .marketing_workflow()
        .create(&config)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PUT /api/v1/admin/coupons/{coupon_id}/status`
pub async fn admin_change_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(coupon_id): Path<i64>,
    Json(body): Json<CouponStatusBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.edit", &customer_target(&view)).await?;
    let updated = state
        .marketing_workflow()
        .change_status(coupon_id, &body.status)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// 定向发放批次查询（契约 `GET /admin/coupon-batches`）。
#[derive(Debug, Deserialize)]
pub struct AdminCouponBatchQuery {
    pub coupon_id: Option<i64>,
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 创建定向发放批次请求（契约 `POST /admin/coupon-batches`）。
#[derive(Debug, Deserialize)]
pub struct CreateCouponBatchBody {
    pub coupon_id: i64,
    pub target_type: String,
    #[serde(default)]
    pub target_ref: Option<String>,
    #[serde(default)]
    pub customer_ids: Option<Vec<i64>>,
}

/// 撤回定向发放批次请求（契约 `POST /coupon-batches/{batch_no}/withdraw`）。
#[derive(Debug, Deserialize)]
pub struct WithdrawCouponBatchBody {
    pub reason: String,
}

/// `GET /api/v1/admin/coupon-batches`
pub async fn admin_batch_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminCouponBatchQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.view", &customer_target(&view)).await?;
    let body = state
        .marketing_workflow()
        .list_batches(
            query.coupon_id,
            query.status.as_deref(),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/coupon-batches/preview`（只读预览；权限/范围校验同发放）。
pub async fn admin_batch_preview(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateCouponBatchBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.edit", &customer_target(&view)).await?;
    let request = b2b_workflows::IssueCouponBatchRequest {
        coupon_id: body.coupon_id,
        target_type: body.target_type,
        target_ref: body.target_ref,
        customer_ids: body.customer_ids,
    };
    let preview = state
        .marketing_workflow()
        .preview_batch(&request)
        .await
        .map_err(ApiError)?;
    Ok(Json(preview))
}

/// `POST /api/v1/admin/coupon-batches`
pub async fn admin_batch_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateCouponBatchBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(&state, &view, "marketing.edit", &customer_target(&view)).await?;
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "发放批次必须携带 Idempotency-Key",
        )]))
    })?;
    let request = b2b_workflows::IssueCouponBatchRequest {
        coupon_id: body.coupon_id,
        target_type: body.target_type,
        target_ref: body.target_ref,
        customer_ids: body.customer_ids,
    };
    let (payload, replayed) = state
        .marketing_workflow()
        .issue_batch(Some(&view), &request, &idempotency_key)
        .await
        .map_err(ApiError)?;
    let status = if replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(payload)))
}

/// `GET /api/v1/admin/coupon-batches/{batch_no}`
pub async fn admin_batch_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(batch_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.view", &customer_target(&view)).await?;
    let body = state
        .marketing_workflow()
        .batch_detail(&batch_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/coupon-batches/{batch_no}/withdraw`
pub async fn admin_batch_withdraw(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(batch_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<WithdrawCouponBatchBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.edit", &customer_target(&view)).await?;
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "撤回批次必须携带 Idempotency-Key",
        )]))
    })?;
    let request = b2b_workflows::WithdrawCouponBatchRequest {
        batch_no,
        reason: body.reason,
    };
    let (payload, _replayed) = state
        .marketing_workflow()
        .withdraw_batch(Some(&view), &request, &idempotency_key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

// ---------------------------------------------------------------------------
// M5-01 营销装修：微页面 / Banner / 导航 / 弹窗（marketing.decorate，R12 全店）
// ---------------------------------------------------------------------------

/// 微页面列表查询（契约 `GET /admin/pages`）。
#[derive(Debug, Deserialize)]
pub struct AdminPageQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 页面组件入参（契约 `DecorationComponentInput`）。
#[derive(Debug, Deserialize)]
pub struct DecorationComponentBody {
    pub component_type: String,
    pub sort_no: i32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "default_object")]
    pub config: Value,
    #[serde(default)]
    pub ref_ids: Vec<i64>,
}

/// 新建微页面请求（契约 `POST /admin/pages`）。
#[derive(Debug, Deserialize)]
pub struct CreatePageBody {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub remark: Option<String>,
    pub components: Vec<DecorationComponentBody>,
}

/// 保存草稿请求（契约 `PUT /admin/pages/{page_id}`）。
#[derive(Debug, Deserialize)]
pub struct SavePageDraftBody {
    pub title: String,
    #[serde(default)]
    pub remark: Option<String>,
    pub components: Vec<DecorationComponentBody>,
}

/// 回滚请求（契约 `POST /admin/pages/{page_id}/rollback`）。
#[derive(Debug, Deserialize)]
pub struct RollbackPageBody {
    pub version_id: i64,
}

/// Banner / 导航 / 弹窗编辑请求（契约 `DecorationSlotInput`）。
#[derive(Debug, Deserialize)]
pub struct DecorationSlotBody {
    pub title: String,
    #[serde(default)]
    pub image_file_id: Option<i64>,
    #[serde(default = "default_link_type")]
    pub link_type: String,
    #[serde(default)]
    pub link_ref: Option<String>,
    #[serde(default)]
    pub sort_no: i32,
    #[serde(default = "default_disabled")]
    pub status: String,
    #[serde(default)]
    pub start_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub end_at: Option<DateTime<Utc>>,
}

/// 上下线请求（契约 `POST /admin/{banners|nav-items|popup-ads}/{id}/status`）。
#[derive(Debug, Deserialize)]
pub struct SlotStatusBody {
    pub status: String,
}

/// Banner / 导航 / 弹窗查询（契约列表查询参数）。
#[derive(Debug, Deserialize)]
pub struct AdminSlotQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

fn default_object() -> Value {
    serde_json::json!({})
}

fn default_link_type() -> String {
    "none".to_owned()
}

fn default_disabled() -> String {
    "disabled".to_owned()
}

fn to_components(items: &[DecorationComponentBody]) -> Vec<DecorationComponentInput> {
    items
        .iter()
        .map(|item| DecorationComponentInput {
            component_type: item.component_type.clone(),
            sort_no: item.sort_no,
            title: item.title.clone().unwrap_or_default(),
            config: item.config.clone(),
            ref_ids: item.ref_ids.clone(),
        })
        .collect()
}

fn to_slot_input(body: &DecorationSlotBody) -> DecorationSlotInput {
    DecorationSlotInput {
        title: body.title.clone(),
        image_file_id: body.image_file_id,
        link_type: body.link_type.clone(),
        link_ref: body.link_ref.clone().unwrap_or_default(),
        sort_no: body.sort_no,
        status: body.status.clone(),
        start_at: body.start_at,
        end_at: body.end_at,
    }
}

/// `GET /api/v1/admin/pages`
pub async fn admin_pages_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminPageQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let body = state
        .marketing_workflow()
        .list_pages(query.page.unwrap_or(1), query.page_size.unwrap_or(20))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/pages`
pub async fn admin_pages_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreatePageBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let input = DecorationPageInput {
        slug: body.slug,
        title: body.title,
        remark: body.remark.unwrap_or_default(),
        components: to_components(&body.components),
    };
    let created = state
        .marketing_workflow()
        .create_page(Some(&view), &input)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `GET /api/v1/admin/pages/{page_id}`
pub async fn admin_pages_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(page_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let body = state
        .marketing_workflow()
        .page_detail(page_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/pages/{page_id}`
pub async fn admin_pages_save_draft(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(page_id): Path<i64>,
    Json(body): Json<SavePageDraftBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let components = to_components(&body.components);
    let updated = state
        .marketing_workflow()
        .save_page_draft(
            Some(&view),
            page_id,
            &body.title,
            body.remark.as_deref().unwrap_or_default(),
            &components,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `POST /api/v1/admin/pages/{page_id}/publish`
pub async fn admin_pages_publish(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(page_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "发布微页面必须携带 Idempotency-Key",
        )]))
    })?;
    let (payload, _replayed) = state
        .marketing_workflow()
        .publish_page(Some(&view), page_id, &idempotency_key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `POST /api/v1/admin/pages/{page_id}/rollback`
pub async fn admin_pages_rollback(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(page_id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<RollbackPageBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "回滚微页面必须携带 Idempotency-Key",
        )]))
    })?;
    let (payload, _replayed) = state
        .marketing_workflow()
        .rollback_page(Some(&view), page_id, body.version_id, &idempotency_key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `POST /api/v1/admin/pages/{page_id}/offline`
pub async fn admin_pages_offline(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(page_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "marketing.decorate", &customer_target(&view)).await?;
    let payload = state
        .marketing_workflow()
        .offline_page(Some(&view), page_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

async fn slot_list_inner(
    state: &AppState,
    view: &b2b_modules::SessionView,
    kind: DecorationSlotKind,
    query: AdminSlotQuery,
) -> Result<Json<Value>, ApiError> {
    require_permission(state, view, "marketing.decorate", &customer_target(view)).await?;
    let body = state
        .marketing_workflow()
        .list_slots(
            kind,
            query.status.as_deref(),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

async fn slot_detail_inner(
    state: &AppState,
    view: &b2b_modules::SessionView,
    kind: DecorationSlotKind,
    slot_id: i64,
) -> Result<Json<Value>, ApiError> {
    require_permission(state, view, "marketing.decorate", &customer_target(view)).await?;
    let body = state
        .marketing_workflow()
        .slot_detail(kind, slot_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

async fn slot_create_inner(
    state: &AppState,
    view: &b2b_modules::SessionView,
    kind: DecorationSlotKind,
    body: DecorationSlotBody,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(state, view, "marketing.decorate", &customer_target(view)).await?;
    let input = to_slot_input(&body);
    let created = state
        .marketing_workflow()
        .create_slot(Some(view), kind, &input)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn slot_update_inner(
    state: &AppState,
    view: &b2b_modules::SessionView,
    kind: DecorationSlotKind,
    slot_id: i64,
    body: DecorationSlotBody,
) -> Result<Json<Value>, ApiError> {
    require_permission(state, view, "marketing.decorate", &customer_target(view)).await?;
    let input = to_slot_input(&body);
    let updated = state
        .marketing_workflow()
        .update_slot(Some(view), kind, slot_id, &input)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

async fn slot_status_inner(
    state: &AppState,
    view: &b2b_modules::SessionView,
    kind: DecorationSlotKind,
    slot_id: i64,
    body: SlotStatusBody,
) -> Result<Json<Value>, ApiError> {
    require_permission(state, view, "marketing.decorate", &customer_target(view)).await?;
    let updated = state
        .marketing_workflow()
        .change_slot_status(Some(view), kind, slot_id, &body.status)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `GET /api/v1/admin/banners`
pub async fn admin_banners_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminSlotQuery>,
) -> Result<Json<Value>, ApiError> {
    slot_list_inner(&state, &view, DecorationSlotKind::Banner, query).await
}

/// `POST /api/v1/admin/banners`
pub async fn admin_banners_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<DecorationSlotBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    slot_create_inner(&state, &view, DecorationSlotKind::Banner, body).await
}

/// `GET /api/v1/admin/banners/{slot_id}`
pub async fn admin_banners_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    slot_detail_inner(&state, &view, DecorationSlotKind::Banner, slot_id).await
}

/// `PUT /api/v1/admin/banners/{slot_id}`
pub async fn admin_banners_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<DecorationSlotBody>,
) -> Result<Json<Value>, ApiError> {
    slot_update_inner(&state, &view, DecorationSlotKind::Banner, slot_id, body).await
}

/// `POST /api/v1/admin/banners/{slot_id}/status`
pub async fn admin_banners_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<SlotStatusBody>,
) -> Result<Json<Value>, ApiError> {
    slot_status_inner(&state, &view, DecorationSlotKind::Banner, slot_id, body).await
}

/// `GET /api/v1/admin/nav-items`
pub async fn admin_nav_items_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminSlotQuery>,
) -> Result<Json<Value>, ApiError> {
    slot_list_inner(&state, &view, DecorationSlotKind::NavItem, query).await
}

/// `POST /api/v1/admin/nav-items`
pub async fn admin_nav_items_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<DecorationSlotBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    slot_create_inner(&state, &view, DecorationSlotKind::NavItem, body).await
}

/// `GET /api/v1/admin/nav-items/{slot_id}`
pub async fn admin_nav_items_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    slot_detail_inner(&state, &view, DecorationSlotKind::NavItem, slot_id).await
}

/// `PUT /api/v1/admin/nav-items/{slot_id}`
pub async fn admin_nav_items_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<DecorationSlotBody>,
) -> Result<Json<Value>, ApiError> {
    slot_update_inner(&state, &view, DecorationSlotKind::NavItem, slot_id, body).await
}

/// `POST /api/v1/admin/nav-items/{slot_id}/status`
pub async fn admin_nav_items_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<SlotStatusBody>,
) -> Result<Json<Value>, ApiError> {
    slot_status_inner(&state, &view, DecorationSlotKind::NavItem, slot_id, body).await
}

/// `GET /api/v1/admin/popup-ads`
pub async fn admin_popup_ads_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminSlotQuery>,
) -> Result<Json<Value>, ApiError> {
    slot_list_inner(&state, &view, DecorationSlotKind::PopupAd, query).await
}

/// `POST /api/v1/admin/popup-ads`
pub async fn admin_popup_ads_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<DecorationSlotBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    slot_create_inner(&state, &view, DecorationSlotKind::PopupAd, body).await
}

/// `GET /api/v1/admin/popup-ads/{slot_id}`
pub async fn admin_popup_ads_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    slot_detail_inner(&state, &view, DecorationSlotKind::PopupAd, slot_id).await
}

/// `PUT /api/v1/admin/popup-ads/{slot_id}`
pub async fn admin_popup_ads_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<DecorationSlotBody>,
) -> Result<Json<Value>, ApiError> {
    slot_update_inner(&state, &view, DecorationSlotKind::PopupAd, slot_id, body).await
}

/// `POST /api/v1/admin/popup-ads/{slot_id}/status`
pub async fn admin_popup_ads_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<SlotStatusBody>,
) -> Result<Json<Value>, ApiError> {
    slot_status_inner(&state, &view, DecorationSlotKind::PopupAd, slot_id, body).await
}

/// `GET /api/v1/admin/notices`
pub async fn admin_notices_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminSlotQuery>,
) -> Result<Json<Value>, ApiError> {
    slot_list_inner(&state, &view, DecorationSlotKind::Notice, query).await
}

/// `POST /api/v1/admin/notices`
pub async fn admin_notices_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<DecorationSlotBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    slot_create_inner(&state, &view, DecorationSlotKind::Notice, body).await
}

/// `GET /api/v1/admin/notices/{slot_id}`
pub async fn admin_notices_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    slot_detail_inner(&state, &view, DecorationSlotKind::Notice, slot_id).await
}

/// `PUT /api/v1/admin/notices/{slot_id}`
pub async fn admin_notices_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<DecorationSlotBody>,
) -> Result<Json<Value>, ApiError> {
    slot_update_inner(&state, &view, DecorationSlotKind::Notice, slot_id, body).await
}

/// `POST /api/v1/admin/notices/{slot_id}/status`
pub async fn admin_notices_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slot_id): Path<i64>,
    Json(body): Json<SlotStatusBody>,
) -> Result<Json<Value>, ApiError> {
    slot_status_inner(&state, &view, DecorationSlotKind::Notice, slot_id, body).await
}

// ---------------------------------------------------------------------------
// M5-02：营销素材（公开文件上传 / CRUD）与小程序公开展示
// ---------------------------------------------------------------------------

/// 素材上传请求体上限：恰好允许 5 MiB（>5 MiB 由路由层直接 413）。
pub const MATERIAL_UPLOAD_BODY_LIMIT: usize = 5 * 1024 * 1024;

/// 素材列表查询（契约 `GET /admin/materials`）。
#[derive(Debug, Deserialize)]
pub struct AdminMaterialQuery {
    pub kind: Option<String>,
    pub group_id: Option<i64>,
    pub ungrouped: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 素材上传查询参数（契约 `POST /admin/materials`；请求体为文件原始字节）。
#[derive(Debug, Deserialize)]
pub struct CreateMaterialQuery {
    pub name: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub group_id: Option<i64>,
}

/// 素材更新请求（契约 `PUT /admin/materials/{material_id}`）。
#[derive(Debug, Deserialize)]
pub struct UpdateMaterialBody {
    pub name: String,
    pub kind: String,
    /// 缺省保持原分组；显式 `null` 移到未分组；数字移入指定分组。
    #[serde(default, deserialize_with = "deserialize_optional_group")]
    pub group_id: Option<Option<i64>>,
}

fn deserialize_optional_group<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<i64>::deserialize(deserializer).map(Some)
}

/// 素材分组列表查询（契约 `GET /admin/material-groups`）。
#[derive(Debug, Deserialize)]
pub struct AdminMaterialGroupQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 新建素材分组请求（契约 `POST /admin/material-groups`）。
#[derive(Debug, Deserialize)]
pub struct CreateMaterialGroupBody {
    pub name: String,
    #[serde(default)]
    pub sort_no: Option<i32>,
}

/// 修改素材分组请求（契约 `PUT /admin/material-groups/{id}`）。
#[derive(Debug, Deserialize)]
pub struct UpdateMaterialGroupBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub sort_no: Option<i32>,
}

async fn record_material_denied(
    state: &AppState,
    view: &b2b_modules::SessionView,
    _entry: AccessEntry,
) -> ApiError {
    let request_id = request_id::current();
    state
        .access_denied_workflow()
        .record(
            &actor_of(view),
            &request_id::current_route_template()
                .unwrap_or_else(|| "/api/v1/admin/material-groups".to_owned()),
            "material.manage",
            b2b_modules::settings_audit::RequiredStaffTag::Staff,
            request_id.as_deref(),
        )
        .await;
    ApiError(AppError::Forbidden)
}

/// 素材读入口（S9）：仅 Staff 身份 +（`material.manage` 或装修引用侧 `marketing.decorate`）；
/// 非 Staff 即使组内持有权限也 403 并写 `access.denied`（按 `material.manage` 留痕）。
async fn require_material_read(
    state: &AppState,
    view: &b2b_modules::SessionView,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    if view.session.identity_kind != IdentityKind::Staff {
        return Err(record_material_denied(state, view, entry).await);
    }
    if view.group.has_permission("material.manage")
        || view.group.has_permission("marketing.decorate")
    {
        return Ok(());
    }
    Err(record_material_denied(state, view, entry).await)
}

/// 素材/分组写入口（S9）：仅 Staff 身份 + `material.manage`（不再复用 `marketing.decorate`）。
async fn require_material_write(
    state: &AppState,
    view: &b2b_modules::SessionView,
) -> Result<(), ApiError> {
    if view.session.identity_kind != IdentityKind::Staff {
        return Err(record_material_denied(state, view, AccessEntry::Detail).await);
    }
    require_permission_with_entry(
        state,
        view,
        "material.manage",
        &customer_target(view),
        AccessEntry::Detail,
    )
    .await
}

/// `GET /api/v1/admin/materials`
pub async fn admin_materials_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminMaterialQuery>,
) -> Result<Json<Value>, ApiError> {
    require_material_read(&state, &view, AccessEntry::List).await?;
    let body = state
        .marketing_workflow()
        .list_materials(
            Some(&view),
            query.kind.as_deref(),
            query.group_id,
            query.ungrouped.unwrap_or(false),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/materials`（原始字节上传公开素材；`visibility='public'`）
pub async fn admin_materials_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<CreateMaterialQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_material_write(&state, &view).await?;
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "上传素材必须携带 Idempotency-Key",
        )]))
    })?;
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let kind = query.kind.as_deref().unwrap_or("image");
    let request_id = request_id::current();
    let (payload, replayed) = state
        .marketing_workflow()
        .create_material(
            Some(&view),
            &query.name,
            kind,
            query.group_id,
            content_type.as_deref(),
            &body,
            &idempotency_key,
            request_id.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    let status = if replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(payload)))
}

/// `GET /api/v1/admin/materials/{material_id}`
pub async fn admin_materials_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(material_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_material_read(&state, &view, AccessEntry::Detail).await?;
    let body = state
        .marketing_workflow()
        .material_detail(Some(&view), material_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/materials/{material_id}`
pub async fn admin_materials_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(material_id): Path<i64>,
    Json(body): Json<UpdateMaterialBody>,
) -> Result<Json<Value>, ApiError> {
    require_material_write(&state, &view).await?;
    let group_change = match body.group_id {
        None => MaterialGroupChange::Keep,
        Some(value) => MaterialGroupChange::Set(value),
    };
    let updated = state
        .marketing_workflow()
        .update_material(
            Some(&view),
            material_id,
            &body.name,
            &body.kind,
            group_change,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `DELETE /api/v1/admin/materials/{material_id}`
pub async fn admin_materials_delete(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(material_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    require_material_write(&state, &view).await?;
    state
        .marketing_workflow()
        .delete_material(Some(&view), material_id)
        .await
        .map_err(ApiError)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/admin/material-groups`
pub async fn admin_material_groups_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminMaterialGroupQuery>,
) -> Result<Json<Value>, ApiError> {
    require_material_read(&state, &view, AccessEntry::List).await?;
    let body = state
        .marketing_workflow()
        .list_material_groups(
            Some(&view),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/material-groups`
pub async fn admin_material_groups_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateMaterialGroupBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_material_write(&state, &view).await?;
    let created = state
        .marketing_workflow()
        .create_material_group(Some(&view), &body.name, body.sort_no)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PUT /api/v1/admin/material-groups/{id}`
pub async fn admin_material_groups_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group_id): Path<i64>,
    Json(body): Json<UpdateMaterialGroupBody>,
) -> Result<Json<Value>, ApiError> {
    require_material_write(&state, &view).await?;
    let updated = state
        .marketing_workflow()
        .update_material_group(Some(&view), group_id, body.name.as_deref(), body.sort_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `DELETE /api/v1/admin/material-groups/{id}`
pub async fn admin_material_groups_delete(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    require_material_write(&state, &view).await?;
    state
        .marketing_workflow()
        .delete_material_group(Some(&view), group_id)
        .await
        .map_err(ApiError)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/home-layout`（客户会话：已启用运营位 + 已发布微页面摘要）
pub async fn public_home_layout(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let _customer_id = require_customer_profile(&state, &view).await?;
    let body = state
        .marketing_workflow()
        .public_home_layout()
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/pages/{slug}`（客户会话：仅已发布版本 + 清洗后的组件；草稿/下线 404）
pub async fn public_page(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(slug): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _customer_id = require_customer_profile(&state, &view).await?;
    let body = state
        .marketing_workflow()
        .public_page(&slug)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}
