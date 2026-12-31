//! 后台设置与配置中心路由（B3/S6、S7 + 配置中心 M1）。
//!
//! - E0-1/E0-2（`PUT /admin/settings/miniprogram`、`PUT /admin/settings/map`）与 F1/F2 写栅栏：
//!   统一由 [`settings_gate_guard`] 在最前置处理，先于 `AuthedSession`、权限检查与 body 解析。
//! - E0-3（`PUT /admin/settings/shop`）：`Json` 解析成功后先执行三项 410 裁决；
//!   纯 `shop`/`trade` 非密写入保留基线 `SettingsAdminWorkflow` 路径。
//! - 草稿/发布端点权限与强认证在各 `SettingsConfigWorkflow` 用例内统一 `authorize` + 密码确认，
//!   避免 handler 与用例重复鉴权导致同一拒绝写两条 `access.denied`。

use axum::Json;
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{HeaderMap, header::AUTHORIZATION};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use b2b_core::settings_config::fence_blocks;
use b2b_core::{AppError, FieldError};
use b2b_modules::settings_audit::{GroupKey, LegacyDenyReasonCode};
use b2b_modules::{AccessEntry, AccessTarget, IdentityKind, SessionView};
use b2b_workflows::UpdateShopSettingsRequest;
use b2b_workflows::settings_config::increment_legacy_denied_metric;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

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

/// 店铺/交易设置写入请求（契约 `PUT /admin/settings/shop` 保留段）。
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

/// `GET /api/v1/shop-info`（公开店铺信息/客服配置，匿名只读，B-12）
pub async fn public_shop_info(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let body = state
        .settings_admin_workflow()
        .public_shop_info()
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/settings/shop?group=shop|trade|payment`（基线只读掩码视图，权限不变）
pub async fn get_shop_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    axum::extract::Query(query): axum::extract::Query<ShopSettingsQuery>,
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

/// `PUT /api/v1/admin/settings/shop`：E0-3 收口判据在 `Json` 成功后、业务校验/写库前执行。
pub async fn update_shop_settings(
    State(state): State<AppState>,
    session: Result<AuthedSession, ApiError>,
    raw_query: RawQuery,
    headers: HeaderMap,
    Json(body): Json<UpdateShopSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    let query_groups: Vec<String> = raw_query
        .0
        .as_deref()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .filter(|(k, _)| k == "group")
                .map(|(_, v)| v.into_owned())
                .collect()
        })
        .unwrap_or_default();
    // 旧 E0 收口先于认证与 body 权限校验：匿名/非 Staff 命中特征同样 410 且不写审计（R3.6.1/R3.6.2）。
    if let Some(denial) =
        detect_legacy_shop_denial(&body.group, &query_groups, &body.values, &body.clear)
    {
        let session_view = session.as_ref().ok().map(|s| &s.0);
        let rid = request_id::current();
        match state.settings_config_workflow() {
            Ok(workflow) => {
                workflow
                    .record_legacy_denied(
                        session_view,
                        "/api/v1/admin/settings/shop",
                        denial.group,
                        denial.rejected_fields,
                        Some(denial.primary_reason),
                        rid.as_deref(),
                    )
                    .await;
            }
            Err(_) => {
                increment_legacy_denied_metric(
                    "/api/v1/admin/settings/shop",
                    denial.primary_reason.as_str(),
                );
            }
        }
        return Err(ApiError(AppError::SettingsLegacyWriteRemoved {
            details: denial.details,
        }));
    }

    // N2：首尾空白非精确 group（如 " payment "、"shop "）另立独立 410 分支，
    // 不并入 detect_legacy_shop_denial，避免抢占 AC-LEGACY-09 secret_clear_name 主码；
    // 未命中 410 的其他非精确 group 交由用例层 SettingsGroup::parse（内部 parse_exact）精确校验（422，零 active 写入）。
    if body.group != body.group.trim() {
        let session_view = session.as_ref().ok().map(|s| &s.0);
        let rid = request_id::current();
        match state.settings_config_workflow() {
            Ok(workflow) => {
                workflow
                    .record_legacy_denied(
                        session_view,
                        "/api/v1/admin/settings/shop",
                        None,
                        vec!["group".to_owned()],
                        Some(LegacyDenyReasonCode::GroupMismatch),
                        rid.as_deref(),
                    )
                    .await;
            }
            Err(_) => {
                increment_legacy_denied_metric(
                    "/api/v1/admin/settings/shop",
                    LegacyDenyReasonCode::GroupMismatch.as_str(),
                );
            }
        }
        return Err(ApiError(AppError::SettingsLegacyWriteRemoved {
            details: vec![FieldError::new("group", LEGACY_DETAIL_REASON)],
        }));
    }

    let AuthedSession(view) = session?;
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

/// `GET /api/v1/admin/settings/miniprogram`（保留只读掩码视图）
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

/// `GET /api/v1/admin/settings/map`（保留只读掩码视图）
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

/// E0-1/E0-2 兜底 handler（正常由 `settings_gate_guard` 提前截断；此处仍返回固定 410，绝不写库）。
pub async fn e0_removed_put_placeholder() -> Result<Json<Value>, ApiError> {
    Err(ApiError(AppError::SettingsLegacyWriteRemoved {
        details: vec![FieldError::new("*", "moved_to_draft_publish_flow")],
    }))
}

fn legacy_removed_error() -> ApiError {
    ApiError(AppError::SettingsLegacyWriteRemoved {
        details: vec![FieldError::new("*", "moved_to_draft_publish_flow")],
    })
}

/// F1/F2 写栅栏 + E0-1/E0-2 收口最前置中间件：
/// 1. 写栅栏优先（栅栏 on 时连旧路由也先 503，不查库；响应带 `Retry-After: 30`）。
/// 2. 栅栏 off 时 E0-1/E0-2 PUT 直接 410（不解析 body、不要求认证；匿名只计指标不写审计，Staff 写审计）。
pub async fn settings_gate_guard(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().as_str();
    let full_path = request.uri().path();
    if fence_blocks(state.write_fence_mode, method, full_path) {
        return ApiError(AppError::SettingsWriteFenceActive).into_response();
    }

    let relative = full_path.strip_prefix("/api/v1").unwrap_or(full_path);
    if method == "PUT"
        && matches!(
            relative,
            "/admin/settings/miniprogram" | "/admin/settings/map"
        )
    {
        let (route_template, group) = if relative == "/admin/settings/miniprogram" {
            ("/api/v1/admin/settings/miniprogram", GroupKey::Miniprogram)
        } else {
            ("/api/v1/admin/settings/map", GroupKey::Map)
        };
        // 仅当客户端自带 Bearer 时尽力还原会话（绝不因坏令牌改判 401，保持未认证也 410）。
        let token = request
            .headers()
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let session: Option<SessionView> = match token {
            Some(token) => state.session_authenticator().authenticate(token).await.ok(),
            None => None,
        };
        let rid = request_id::current();
        match state.settings_config_workflow() {
            Ok(workflow) => {
                workflow
                    .record_legacy_denied(
                        session.as_ref(),
                        route_template,
                        Some(group),
                        vec!["*".to_owned()],
                        None,
                        rid.as_deref(),
                    )
                    .await;
            }
            Err(_) => increment_legacy_denied_metric(route_template, "legacy_removed"),
        }
        return legacy_removed_error().into_response();
    }

    next.run(request).await
}

const LEGACY_DETAIL_REASON: &str = "payment_fields_require_draft_publish_flow";

fn is_payment_value_key(key: &str) -> bool {
    matches!(
        key,
        "online_pay_enabled"
            | "wechat_mch_id"
            | "wechat_pay_app_id"
            | "wechat_mch_serial_no"
            | "wechat_pay_app_secret"
            | "notify_url"
            | "refund_notify_url"
            | "wechatpay_api_v3_key"
            | "wechatpay_mch_private_key_pem"
            | "platform_keys"
    ) || key.starts_with("wechatpay_")
}

fn is_secret_clear_name(name: &str) -> bool {
    matches!(
        name,
        "wechatpay_api_v3_key"
            | "api_v3_key"
            | "mch_private_key"
            | "app_secret"
            | "amap_key"
            | "amap_security_code"
            | "wechatpay_mch_private_key"
            | "miniprogram_app_secret"
    ) || name.starts_with("wechatpay_")
}

struct LegacyShopDenial {
    primary_reason: LegacyDenyReasonCode,
    details: Vec<FieldError>,
    rejected_fields: Vec<String>,
    group: Option<GroupKey>,
}

fn detect_legacy_shop_denial(
    group: &str,
    query_groups: &[String],
    values: &Value,
    clear: &[String],
) -> Option<LegacyShopDenial> {
    // N2：回归 R1.4 原定义，group_mismatch 仅指 query.group 与 body.group 不一致。
    let body_group_payment = group == "payment";
    let query_group_present = query_groups.iter().any(|q| q == "payment");
    let group_mismatch = query_groups.iter().any(|q| q != group);

    let payment_keys: BTreeSet<String> = values
        .as_object()
        .map(|obj| {
            obj.keys()
                .filter(|k| is_payment_value_key(k))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let secret_clear_rows: Vec<usize> = clear
        .iter()
        .enumerate()
        .filter(|(_, name)| is_secret_clear_name(name))
        .map(|(i, _)| i)
        .collect();

    if !(body_group_payment
        || query_group_present
        || group_mismatch
        || !payment_keys.is_empty()
        || !secret_clear_rows.is_empty())
    {
        return None;
    }

    // R3.6.2 主码优先级：group_mismatch > query_group_present > body_group_payment > nested_payment_key > secret_clear_name。
    let primary_reason = if group_mismatch {
        LegacyDenyReasonCode::GroupMismatch
    } else if query_group_present {
        LegacyDenyReasonCode::QueryGroupPresent
    } else if body_group_payment {
        LegacyDenyReasonCode::BodyGroupPayment
    } else if !payment_keys.is_empty() {
        LegacyDenyReasonCode::NestedPaymentKey
    } else {
        LegacyDenyReasonCode::SecretClearName
    };

    let mut details = Vec::new();
    let mut rejected_fields = Vec::new();
    if body_group_payment {
        details.push(FieldError::new("group", LEGACY_DETAIL_REASON));
        rejected_fields.push("group".to_owned());
    }
    if query_group_present || group_mismatch {
        details.push(FieldError::new("query.group", LEGACY_DETAIL_REASON));
        rejected_fields.push("query.group".to_owned());
    }
    for key in payment_keys {
        let field = format!("values.{key}");
        details.push(FieldError::new(field.clone(), LEGACY_DETAIL_REASON));
        rejected_fields.push(field);
    }
    for index in secret_clear_rows {
        details.push(FieldError::at(index, "clear", LEGACY_DETAIL_REASON));
        rejected_fields.push(format!("clear[{index}]"));
    }

    Some(LegacyShopDenial {
        primary_reason,
        details,
        rejected_fields,
        group: GroupKey::from_name(group),
    })
}

// ---------------------------------------------------------------------------
// 配置中心新增只读与草稿/发布端点
// ---------------------------------------------------------------------------

fn idem_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("Idempotency-Key")
        .and_then(|value| value.to_str().ok())
}

/// `GET /api/v1/admin/settings/state`（E1）
pub async fn get_state(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let body = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .state_view(&view, rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/settings/capabilities`（E7）
pub async fn get_capabilities(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let body = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .capabilities_view(&view, rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/settings/drafts/{group}`：按组草稿读取（刷新恢复与差异计算）。
pub async fn get_draft(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let body = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .draft_read_view(&view, &group, rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/settings/drafts/{group}/revisions` 查询参数。
#[derive(Debug, Deserialize)]
pub struct GroupRevisionsQuery {
    pub limit: Option<i64>,
}

/// `GET /api/v1/admin/settings/drafts/{group}/revisions`：按组历史修订列表（供 E2-R 选择目标）。
pub async fn list_group_revisions(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group): Path<String>,
    axum::extract::Query(query): axum::extract::Query<GroupRevisionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let body = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .group_revisions_view(&view, &group, query.limit, rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/settings/drafts/{group}`（E2-D）
pub async fn save_draft(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let result = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .save_draft(&view, &group, &body, idem_header(&headers), rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(result))
}

/// `POST /api/v1/admin/settings/drafts/{group}/discard`（E2-X）
pub async fn discard_draft(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let result = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .discard_draft(&view, &group, &body, idem_header(&headers), rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(result))
}

/// `POST /api/v1/admin/settings/drafts/{group}/rollback`（E2-R）
pub async fn rollback_draft(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let result = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .rollback_draft(&view, &group, &body, idem_header(&headers), rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(result))
}

/// `POST /api/v1/admin/settings/publish`（E2-P）
pub async fn publish(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let result = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .publish(&view, &body, idem_header(&headers), rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(result))
}

/// `POST /api/v1/admin/settings/shop/revert-env`（E2-V）
pub async fn revert_env(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let result = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .revert_env(&view, &body, idem_header(&headers), rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(result))
}

/// `POST /api/v1/admin/settings/reload`（E6）
pub async fn reload_snapshot(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, ApiError> {
    let rid = request_id::current();
    let value = body
        .map(|Json(v)| v)
        .unwrap_or_else(|| serde_json::json!({}));
    let result = state
        .settings_config_workflow()
        .map_err(ApiError)?
        .reload_snapshot(&view, Some(&value), idem_header(&headers), rid.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(result))
}

async fn require_settings_manage(
    state: &AppState,
    view: &SessionView,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    // R1.1：旧 GET 允许 settings.manage 或 settings.credentials.manage（任一），但仍仅限 Staff。
    if view.session.identity_kind != IdentityKind::Staff {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                &request_id::current_route_template()
                    .unwrap_or_else(|| "/api/v1/admin/settings/shop".to_owned()),
                "settings.credentials.manage",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    if view.group.has_permission("settings.manage")
        || view.group.has_permission("settings.credentials.manage")
    {
        return Ok(());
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn e0_3_detection_matches_ac_legacy_cases() {
        // 纯 shop / trade 非密写入保留
        assert!(
            detect_legacy_shop_denial(
                "shop",
                &[],
                &json!({"shop_name":"新名称","address":"a","logo_key":"l"}),
                &[]
            )
            .is_none()
        );
        assert!(
            detect_legacy_shop_denial("trade", &[], &json!({"auto_confirm_days":7}), &[]).is_none()
        );
        // cod_enabled 不属于 410 闭集
        assert!(
            detect_legacy_shop_denial(
                "shop",
                &[],
                &json!({"cod_enabled": true}),
                &[
                    "platform_keys".to_owned(),
                    "wechat_pay_app_secret".to_owned()
                ]
            )
            .is_none()
        );

        // AC-LEGACY-03：query 与 body group 不一致 -> group_mismatch 优先，details 无 index:null、无审计码
        let d = detect_legacy_shop_denial(
            "shop",
            &["payment".to_owned()],
            &json!({"shop_name":"x"}),
            &[],
        )
        .expect("query 攻击特征命中");
        assert_eq!(d.primary_reason, LegacyDenyReasonCode::GroupMismatch);
        assert_eq!(
            serde_json::to_value(&d.details).unwrap(),
            json!([{"field":"query.group","reason":LEGACY_DETAIL_REASON}])
        );
        assert_eq!(d.rejected_fields, vec!["query.group"]);

        // AC-LEGACY-07：body.group=payment 定位条目为 group 两键（无 index）
        let d = detect_legacy_shop_denial("payment", &[], &json!({}), &[]).unwrap();
        assert_eq!(d.primary_reason, LegacyDenyReasonCode::BodyGroupPayment);
        assert_eq!(
            serde_json::to_value(&d.details).unwrap(),
            json!([{"field":"group","reason":LEGACY_DETAIL_REASON}])
        );

        // AC-LEGACY-04：values 下钻，含未知 wechatpay_ 前缀键（键级条目无 index）
        let d = detect_legacy_shop_denial(
            "shop",
            &[],
            &json!({"shop_name":"x","wechatpay_api_v3_key":"v","wechatpay_foo":"y"}),
            &[],
        )
        .unwrap();
        assert_eq!(d.primary_reason, LegacyDenyReasonCode::NestedPaymentKey);
        assert_eq!(
            serde_json::to_value(&d.details).unwrap(),
            json!([
                {"field":"values.wechatpay_api_v3_key","reason":LEGACY_DETAIL_REASON},
                {"field":"values.wechatpay_foo","reason":LEGACY_DETAIL_REASON},
            ])
        );
        assert!(
            d.rejected_fields
                .contains(&"values.wechatpay_api_v3_key".to_owned())
        );
        assert!(
            d.rejected_fields
                .contains(&"values.wechatpay_foo".to_owned())
        );

        // AC-LEGACY-09：clear 秘密名命中，HTTP details 行级输出 field=clear + index（审计 rejected_fields 用 clear[i]）
        let d = detect_legacy_shop_denial(
            "shop",
            &[],
            &json!({"shop_name":"x"}),
            &["app_secret".to_owned(), "wechatpay_api_v3_key".to_owned()],
        )
        .unwrap();
        assert_eq!(d.primary_reason, LegacyDenyReasonCode::SecretClearName);
        assert_eq!(d.details[0].index, Some(0));
        assert_eq!(d.details[1].index, Some(1));
        assert_eq!(
            serde_json::to_value(&d.details).unwrap(),
            json!([
                {"field":"clear","index":0,"reason":LEGACY_DETAIL_REASON},
                {"field":"clear","index":1,"reason":LEGACY_DETAIL_REASON},
            ])
        );
        assert_eq!(d.rejected_fields, vec!["clear[0]", "clear[1]"]);

        // 多触发源：group_mismatch 主码最高；clear index 保留原数组下标且跳过非秘密行
        let d = detect_legacy_shop_denial(
            "payment",
            &["shop".to_owned()],
            &json!({"notify_url":"https://example.invalid/cb"}),
            &["not_secret".to_owned(), "amap_key".to_owned()],
        )
        .unwrap();
        assert_eq!(d.primary_reason, LegacyDenyReasonCode::GroupMismatch);
        assert_eq!(
            serde_json::to_value(&d.details).unwrap(),
            json!([
                {"field":"group","reason":LEGACY_DETAIL_REASON},
                {"field":"query.group","reason":LEGACY_DETAIL_REASON},
                {"field":"values.notify_url","reason":LEGACY_DETAIL_REASON},
                {"field":"clear","index":1,"reason":LEGACY_DETAIL_REASON},
            ])
        );

        // N2 / AC-LEGACY-09 原入参：group="miniprogram" 的支付秘密 clear 正例，
        // 主码仍为 secret_clear_name，不被 group_mismatch 抢占，details 为 field=clear + 整数 index。
        let d = detect_legacy_shop_denial(
            "miniprogram",
            &[],
            &json!({"miniprogram_app_id":"wx123"}),
            &["app_secret".to_owned(), "wechatpay_api_v3_key".to_owned()],
        )
        .expect("AC-LEGACY-09 秘密 clear 必须命中 410");
        assert_eq!(d.primary_reason, LegacyDenyReasonCode::SecretClearName);
        assert_eq!(
            serde_json::to_value(&d.details).unwrap(),
            json!([
                {"field":"clear","index":0,"reason":LEGACY_DETAIL_REASON},
                {"field":"clear","index":1,"reason":LEGACY_DETAIL_REASON},
            ])
        );
        assert_eq!(d.rejected_fields, vec!["clear[0]", "clear[1]"]);

        // N2：非精确 group 单独出现时不再被 detect_legacy_shop_denial 标为 group_mismatch；
        // 首尾空白变体由 handler 独立 410 分支收口（见集成测试），无空白非精确 group 交由用例层 422。
        for non_exact in [
            " payment ",
            "shop ",
            "payment\n",
            " shop",
            "Shop",
            "miniprogram",
            "",
        ] {
            assert!(
                detect_legacy_shop_denial(
                    non_exact,
                    &[],
                    &json!({"miniprogram_app_id":"wx123","cod_enabled":true}),
                    &["not_a_secret_field".to_owned()],
                )
                .is_none(),
                "非精确 group {non_exact:?} 不抢占 group_mismatch"
            );
        }
        for ws_group in [" payment ", "shop ", "payment\n", " shop"] {
            assert_ne!(ws_group, ws_group.trim(), "{ws_group:?} 首尾含空白");
        }
    }
}
