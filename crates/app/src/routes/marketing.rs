//! 营销路由（M2-12/13 前端所需）：我的券、自领、后台券配置。
//!
//! 四类入口分别判定（AGENTS.md R12）：客户侧只看本人券；后台列表/新建/改状态各自校验
//! `marketing.view` / `marketing.edit`，未授权返回 403，不依赖前端隐藏按钮。
//! 领券是产生单据的 POST，契约要求 `Idempotency-Key`（同键同参返回首次券实例）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use b2b_core::{AppError, FieldError};
use b2b_modules::NewCouponConfig;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::admin::{customer_target, require_permission};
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
