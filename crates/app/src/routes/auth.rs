//! 鉴权路由：登录、当前会话、退出登录。
//!
//! M0 落地最小可验证链路：PC 后台「登录名 + 口令」换取不透明 Bearer 令牌，
//! 每个请求校验会话与授权版本；停用身份后旧会话下一次请求即失效（U03、§13.1）。
//! Cookie + CSRF 双提交随 PC 前端接入补齐，接口形状不变。

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use b2b_modules::SessionView;
use b2b_workflows::{AuditActor, LoginRequest};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 登录请求体（`POST /api/v1/auth/staff/login`）。
///
/// L9：`password` 是明文口令，不得经 `Debug` 外泄，因此**不 derive `Debug`**。
#[derive(Deserialize)]
pub struct StaffLoginBody {
    pub login_name: String,
    pub password: String,
}

impl std::fmt::Debug for StaffLoginBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaffLoginBody")
            .field("login_name", &self.login_name)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// 登录响应：令牌明文只出现这一次。
///
/// L9：`token` 是凭据，不得经 `Debug` 外泄，因此**不 derive `Debug`**。
#[derive(Serialize)]
pub struct StaffLoginResponse {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub user_id: i64,
    pub identity_id: i64,
    pub identity_code: String,
}

impl std::fmt::Debug for StaffLoginResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaffLoginResponse")
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("user_id", &self.user_id)
            .field("identity_id", &self.identity_id)
            .field("identity_code", &self.identity_code)
            .finish()
    }
}

/// PC 后台登录。
pub async fn staff_login(
    State(state): State<AppState>,
    Json(body): Json<StaffLoginBody>,
) -> Result<Json<StaffLoginResponse>, ApiError> {
    let request_id = request_id::current();
    let result = state
        .login_workflow()
        .execute(
            LoginRequest {
                login_name: body.login_name,
                password: body.password,
            },
            request_id.as_deref(),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(StaffLoginResponse {
        token: result.token,
        expires_at: result.expires_at,
        user_id: result.user_id.get(),
        identity_id: result.identity_id.get(),
        identity_code: result.identity_code,
    }))
}

/// 当前会话的权限快照（不返回成本金额，只告诉前端「成本字段是否可见」）。
#[derive(Debug, Serialize)]
pub struct MeResponse {
    pub user_id: i64,
    pub identity_id: i64,
    pub identity_code: String,
    pub identity_kind: &'static str,
    pub group_name: String,
    pub permissions: Vec<String>,
    pub data_scope: DataScopeBody,
    pub can_view_cost: bool,
}

#[derive(Debug, Serialize)]
pub struct DataScopeBody {
    pub warehouse_ids: Vec<i64>,
    pub all_warehouses: bool,
    pub salesperson_scope: &'static str,
    pub customer_scope: &'static str,
    pub months_limit: Option<i32>,
}

/// 当前账号与激活身份。
pub async fn me(AuthedSession(view): AuthedSession) -> Json<MeResponse> {
    Json(me_response(&view))
}

fn me_response(view: &SessionView) -> MeResponse {
    MeResponse {
        user_id: view.session.user_id.get(),
        identity_id: view.session.identity_id.get(),
        identity_code: view.session.identity_code.clone(),
        identity_kind: view.session.identity_kind.as_str(),
        group_name: view.group.name.clone(),
        permissions: view.group.permissions.clone(),
        data_scope: DataScopeBody {
            warehouse_ids: view.group.data.warehouse_ids.clone(),
            all_warehouses: view.group.data.all_warehouses,
            salesperson_scope: view.group.data.salesperson_scope.as_str(),
            customer_scope: view.group.data.customer_scope.as_str(),
            months_limit: view.group.data.months_limit,
        },
        can_view_cost: view.group.cost_visible(),
    }
}

/// 退出登录：撤销当前会话。重复退出返回 204（幂等）。
pub async fn logout(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<StatusCode, ApiError> {
    let request_id = request_id::current();
    let actor = AuditActor {
        user_id: Some(view.session.user_id),
        identity: Some(format!(
            "{}:{}",
            view.session.identity_kind.as_str(),
            view.session.identity_code
        )),
    };
    state
        .logout_workflow()
        .execute(view.session.session_id, &actor, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_body_debug_never_prints_the_password() {
        let body = StaffLoginBody {
            login_name: "admin".to_owned(),
            password: "S3cret-Passw0rd!".to_owned(),
        };

        let rendered = format!("{body:?}");
        assert!(rendered.contains("admin"), "登录名可留：{rendered}");
        assert!(
            !rendered.contains("S3cret-Passw0rd!"),
            "明文口令不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }

    #[test]
    fn login_response_debug_never_prints_the_token() {
        let response = StaffLoginResponse {
            token: "opaque-session-token-value".to_owned(),
            expires_at: Utc::now(),
            user_id: 7,
            identity_id: 3,
            identity_code: "ST-0001".to_owned(),
        };

        let rendered = format!("{response:?}");
        assert!(rendered.contains("ST-0001"), "身份编码可留：{rendered}");
        assert!(
            !rendered.contains("opaque-session-token-value"),
            "明文令牌不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }
}
