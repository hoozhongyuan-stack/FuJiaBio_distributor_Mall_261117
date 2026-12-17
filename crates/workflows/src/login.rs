//! 「登录」用例（② 会话）：限频 → 校验口令 → 签发不透明令牌 → 快照授权版本。
//!
//! 关键语义（PRD §14.2、ADR-003 D1/D6）：
//! - 字符层面不区分「账号不存在」与「口令错误」，统一 401 `INVALID_CREDENTIALS`；
//! - 停用身份不得签发会话（403 `IDENTITY_DISABLED`）；
//! - 会话只保存令牌摘要与登录时的 `auth_version` 快照，明文令牌只在本次响应里出现；
//! - 登录尝试走 PG 固定窗口计数（ADR-002 D2/D3），限流判定单独提交，超限 429。

use std::sync::Arc;

use b2b_core::auth::{generate_session_token, session_token_hash, verify_password};
use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, IdentityId, SessionId, UserId};
use b2b_modules::{IdentityFacade, PlatformFacade, SessionChannel};
use chrono::{DateTime, Duration, Utc};

/// 登录请求。
#[derive(Debug, Clone)]
pub struct LoginRequest {
    pub login_name: String,
    pub password: String,
    /// 来源 IP（用于按来源限频；缺省时只按登录名计数）。
    pub source_ip: Option<String>,
}

/// 登录结果。`token` 只在这里出现一次。
#[derive(Debug, Clone)]
pub struct LoginResult {
    pub token: String,
    pub session_id: SessionId,
    pub expires_at: DateTime<Utc>,
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub identity_code: String,
}

/// 登录失败/尝试的固定窗口：60 秒，单登录名 10 次、单来源 IP 30 次（ADR-002 D2）。
pub const LOGIN_WINDOW_SECONDS: u64 = 60;
pub const LOGIN_ACCOUNT_LIMIT: i32 = 10;
pub const LOGIN_IP_LIMIT: i32 = 30;

/// 会话默认有效期。
const SESSION_TTL_HOURS: i64 = 12;

/// 登录用例。
#[derive(Clone)]
pub struct LoginWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
    platform: Arc<PlatformFacade>,
    clock: Arc<dyn Clock>,
}

impl LoginWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        identity: Arc<IdentityFacade>,
        platform: Arc<PlatformFacade>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            uow,
            identity,
            platform,
            clock,
        }
    }

    /// 执行登录。
    pub async fn execute(&self, request: LoginRequest) -> Result<LoginResult, AppError> {
        // 1) 限频判定单独提交，先于任何业务事务（ADR-002 D3）。
        let account = self
            .platform
            .hit_rate_limit(
                &format!("login:{}", request.login_name),
                "auth.login",
                LOGIN_WINDOW_SECONDS,
                LOGIN_ACCOUNT_LIMIT,
            )
            .await?;
        if !account.allowed {
            return Err(AppError::RateLimited {
                retry_after_seconds: account.retry_after_seconds,
            });
        }
        if let Some(ip) = request.source_ip.as_deref() {
            let by_ip = self
                .platform
                .hit_rate_limit(
                    &format!("ip:{ip}"),
                    "auth.login",
                    LOGIN_WINDOW_SECONDS,
                    LOGIN_IP_LIMIT,
                )
                .await?;
            if !by_ip.allowed {
                return Err(AppError::RateLimited {
                    retry_after_seconds: by_ip.retry_after_seconds,
                });
            }
        }

        // 2) 校验凭据并签发会话：同一事务。
        let mut tx = self.uow.begin().await?;
        let issued = self.issue(&mut *tx, &request).await;

        match issued {
            Ok(result) => {
                tx.commit().await?;
                Ok(result)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "登录失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn issue(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        request: &LoginRequest,
    ) -> Result<LoginResult, AppError> {
        let login = self
            .identity
            .find_staff_login(tx, &request.login_name)
            .await?;

        let Some(login) = login else {
            // 账号不存在也走同样的错误，避免枚举登录名。
            return Err(AppError::InvalidCredentials);
        };
        if !login.identity_status.is_active() {
            return Err(AppError::IdentityDisabled);
        }
        if !verify_password(&request.password, &login.password_hash) {
            return Err(AppError::InvalidCredentials);
        }

        let auth_version = self.identity.auth_version(tx, login.identity_id).await?;
        let token = generate_session_token()?;
        let expires_at = self.clock.now() + Duration::hours(SESSION_TTL_HOURS);
        let session_id = self
            .identity
            .create_session(
                tx,
                b2b_modules::NewSession {
                    user_id: login.user_id,
                    identity_id: login.identity_id,
                    channel: SessionChannel::Pc,
                    token_hash: &session_token_hash(&token),
                    auth_version,
                    expires_at,
                },
            )
            .await?;

        Ok(LoginResult {
            token,
            session_id,
            expires_at,
            user_id: login.user_id,
            identity_id: login.identity_id,
            identity_code: login.identity_code,
        })
    }
}
