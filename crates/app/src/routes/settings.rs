//! 后台设置与加密凭据路由（B3/S6、S7）。
//!
//! 授权：读写统一 `settings.manage`（非客户身份 + 授权项；拒绝 403 写 `access.denied`）。
//! 写操作：`Idempotency-Key` 必填、`confirm=true` 显式二次确认；支付设置段另需 `current_password`。
//! 凭据只回掩码/已配置，永不回明文；明文解密只在用例层内部路径可用。

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use b2b_core::{AppError, FieldError};
use b2b_modules::{AccessEntry, AccessTarget, IdentityKind};
use b2b_workflows::{
    UpdateMapSettingsRequest, UpdateMiniprogramSettingsRequest, UpdateShopSettingsRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{actor_of, require_permission_with_entry};
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 店铺/交易/支付设置读取查询（契约 `GET /admin/settings/shop`）。
#[derive(Debug, Deserialize)]
pub struct ShopSettingsQuery {
    pub group: Option<String>,
}

/// 店铺/交易/支付设置写入请求（契约 `PUT /admin/settings/shop`）。
#[derive(Deserialize)]
pub struct UpdateShopSettingsBody {
    pub group: String,
    pub values: Value,
    #[serde(default)]
    pub confirm: bool,
    pub current_password: Option<String>,
    #[serde(default)]
    pub clear: Vec<String>,
}

/// 小程序设置写入请求（契约 `PUT /admin/settings/miniprogram`）。
#[derive(Deserialize)]
pub struct UpdateMiniprogramBody {
    pub app_id: Option<String>,
    pub app_secret: Option<String>,
    #[serde(default)]
    pub clear: Vec<String>,
    #[serde(default)]
    pub confirm: bool,
}

/// 地图凭据写入请求（契约 `PUT /admin/settings/map`）。
#[derive(Deserialize)]
pub struct UpdateMapBody {
    pub amap_key: Option<String>,
    pub amap_security_code: Option<String>,
    #[serde(default)]
    pub clear: Vec<String>,
    #[serde(default)]
    pub confirm: bool,
}

/// `GET /api/v1/shop-info`（公开店铺信息/客服配置，匿名只读，B-12）
pub async fn public_shop_info(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let body = state
        .settings_admin_workflow()
        .public_shop_info()
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/settings/shop?group=shop|trade|payment`
pub async fn get_shop_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ShopSettingsQuery>,
) -> Result<Json<Value>, ApiError> {
    require_settings_manage(&state, &view, AccessEntry::List).await?;
    let group = query.group.as_deref().ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "group",
            "必须指定 group=shop / trade / payment",
        )]))
    })?;
    let body = state
        .settings_admin_workflow()
        .get_shop_settings(Some(&view), group)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/settings/shop`
pub async fn update_shop_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<UpdateShopSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    require_settings_manage(&state, &view, AccessEntry::Detail).await?;
    let key = require_idempotency_key(&headers, "更新后台设置")?;
    let request = UpdateShopSettingsRequest {
        group: body.group,
        values: body.values,
        confirm: body.confirm,
        current_password: body.current_password,
        clear: body.clear,
        idempotency_key: key,
        request_id: request_id::current(),
    };
    let (payload, _replayed) = state
        .settings_admin_workflow()
        .update_shop_settings(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/settings/miniprogram`
pub async fn get_miniprogram_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_settings_manage(&state, &view, AccessEntry::List).await?;
    let body = state
        .settings_admin_workflow()
        .get_miniprogram_settings(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/settings/miniprogram`
pub async fn update_miniprogram_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<UpdateMiniprogramBody>,
) -> Result<Json<Value>, ApiError> {
    require_settings_manage(&state, &view, AccessEntry::Detail).await?;
    let key = require_idempotency_key(&headers, "更新小程序设置")?;
    let request = UpdateMiniprogramSettingsRequest {
        app_id: body.app_id,
        app_secret: body.app_secret,
        clear: body.clear,
        confirm: body.confirm,
        idempotency_key: key,
        request_id: request_id::current(),
    };
    let (payload, _replayed) = state
        .settings_admin_workflow()
        .update_miniprogram_settings(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/settings/map`
pub async fn get_map_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_settings_manage(&state, &view, AccessEntry::List).await?;
    let body = state
        .settings_admin_workflow()
        .get_map_settings(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/settings/map`
pub async fn update_map_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<UpdateMapBody>,
) -> Result<Json<Value>, ApiError> {
    require_settings_manage(&state, &view, AccessEntry::Detail).await?;
    let key = require_idempotency_key(&headers, "更新地图凭据")?;
    let request = UpdateMapSettingsRequest {
        amap_key: body.amap_key,
        amap_security_code: body.amap_security_code,
        clear: body.clear,
        confirm: body.confirm,
        idempotency_key: key,
        request_id: request_id::current(),
    };
    let (payload, _replayed) = state
        .settings_admin_workflow()
        .update_map_settings(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

async fn require_settings_manage(
    state: &AppState,
    view: &b2b_modules::SessionView,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    // 身份边界：设置与凭据只允许 Staff 身份（即使非 Staff 所在组意外持有 settings.manage 也拒绝），
    // 拒绝走独立事务写 access.denied 留痕。
    if view.session.identity_kind != IdentityKind::Staff {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                "settings.manage",
                entry,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    require_permission_with_entry(
        state,
        view,
        "settings.manage",
        &AccessTarget::scoped_rows(),
        entry,
    )
    .await
}

fn require_idempotency_key(headers: &HeaderMap, action: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            format!("{action}必须携带 Idempotency-Key"),
        )]))
    })
}
