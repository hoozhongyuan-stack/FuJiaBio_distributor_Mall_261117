//! 「登录」用例（② 会话）：失败计数 → 校验口令 → 签发不透明令牌 → 快照授权版本。
//!
//! 关键语义（PRD §14.2、ADR-003 D1/D6，安全复核 H2/M2）：
//! - 字符层面不区分「账号不存在」与「口令错误」，统一 401 `INVALID_CREDENTIALS`；
//!   账号不存在时也跑一次 dummy Argon2，避免用耗时差枚举登录名（M2）；
//! - **只统计失败**：成功登录不计数，并在成功后清零该登录名的失败计数（H2）；
//! - 达到阈值后先判锁再验口令，锁定期内口令正确也返回 429，并按失败次数渐进退避（H2）；
//! - 登录名/口令长度上限，避免超长输入放大哈希成本（H2）；
//! - 停用身份不得签发会话（403 `IDENTITY_DISABLED`）；
//! - 会话只保存令牌摘要与登录时的 `auth_version` 快照，明文令牌只在本次响应里出现；
//! - 成功/失败/限频命中都落审计并带 `request_id`，成功登录回填 `last_login_at`（M4）。

use std::sync::{Arc, OnceLock};

use b2b_core::auth::{generate_session_token, hash_password, session_token_hash, verify_password};
use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, IdentityId, SessionId, UserId};
use b2b_modules::{AuditEntry, AuditResult, IdentityFacade, PlatformFacade, SessionChannel};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

/// 登录请求。
///
/// L9：`password` 是明文口令，不得经 `Debug` 外泄，因此**不 derive `Debug`**，
/// 手写实现只打印登录名。
#[derive(Clone)]
pub struct LoginRequest {
    pub login_name: String,
    pub password: String,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("login_name", &self.login_name)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// 登录结果。`token` 只在这里出现一次。
///
/// L9：明文令牌是凭据，不得经 `Debug` 外泄，因此**不 derive `Debug`**，
/// 手写实现把它替换成 `<redacted>`。
#[derive(Clone)]
pub struct LoginResult {
    pub token: String,
    pub session_id: SessionId,
    pub expires_at: DateTime<Utc>,
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub identity_code: String,
}

impl std::fmt::Debug for LoginResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginResult")
            .field("token", &"<redacted>")
            .field("session_id", &self.session_id)
            .field("expires_at", &self.expires_at)
            .field("user_id", &self.user_id)
            .field("identity_id", &self.identity_id)
            .field("identity_code", &self.identity_code)
            .finish()
    }
}

/// 登录失败计数的固定窗口：60 秒，单登录名最多 10 次失败（ADR-002 D2）。
///
/// M0 只落账号维度：来源 IP 需要网关注入可信 `X-Forwarded-For` 才能用，
/// 当前没有可信注入点，故不保留不可达的 IP 分支（README「已知偏差」有登记）。
pub const LOGIN_WINDOW_SECONDS: u64 = 60;
pub const LOGIN_FAILURE_LIMIT: i32 = 10;
/// 锁定时长上限：渐进退避不超过 10 分钟。
pub const LOGIN_MAX_LOCK_SECONDS: u64 = 600;
/// 登录名长度上限（字符数）。
pub const LOGIN_NAME_MAX_CHARS: usize = 64;
/// 口令长度上限（字节数）：只限制上限，不提高下限以免误伤本地账号。
pub const PASSWORD_MAX_BYTES: usize = 128;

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

    /// 执行登录。`request_id` 用于把审计与网关日志对上（L1 由 HTTP 层解析）。
    pub async fn execute(
        &self,
        request: LoginRequest,
        request_id: Option<&str>,
    ) -> Result<LoginResult, AppError> {
        let login_name = request.login_name.trim();
        validate_credentials_input(login_name, &request.password)?;
        let subject = format!("login:{}", login_name.to_lowercase());

        // 1) 先判锁：锁定期内不验口令，直接 429（避免锁定期仍消耗哈希与被用于探测）。
        if let Some(state) = self
            .platform
            .peek_rate_limit(&subject, "auth.login", LOGIN_WINDOW_SECONDS)
            .await?
        {
            if is_locked_out(state.hits) {
                let retry_after_seconds = lock_seconds(state.hits, state.retry_after_seconds);
                self.audit_failure(
                    login_name,
                    "RATE_LIMITED",
                    Some(json!({ "retry_after_seconds": retry_after_seconds })),
                    request_id,
                )
                .await;
                return Err(AppError::RateLimited {
                    retry_after_seconds,
                });
            }
        }

        // 2) 校验凭据并签发会话：同一事务。
        let mut tx = self.uow.begin().await?;
        let issued = self.issue(&mut *tx, &request).await;

        match issued {
            Ok(result) => {
                tx.commit().await?;
                // 成功登录清零失败计数：正常用户不会因为「登录太多次」被锁（H2）。
                if let Err(err) = self.platform.clear_rate_limit(&subject, "auth.login").await {
                    tracing::warn!(error = %err, "登录成功后清零失败计数失败");
                }
                self.audit_success(&result, request_id).await;
                Ok(result)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "登录失败后回滚也失败");
                }

                // 只对「凭据错误」计数；停用身份/参数错误不消耗失败额度。
                if matches!(err, AppError::InvalidCredentials) {
                    let outcome = self
                        .platform
                        .hit_rate_limit(
                            &subject,
                            "auth.login",
                            LOGIN_WINDOW_SECONDS,
                            LOGIN_FAILURE_LIMIT,
                        )
                        .await?;
                    if is_locked_out(outcome.hits) {
                        let retry_after_seconds =
                            lock_seconds(outcome.hits, outcome.retry_after_seconds);
                        self.audit_failure(
                            login_name,
                            "RATE_LIMITED",
                            Some(json!({ "retry_after_seconds": retry_after_seconds })),
                            request_id,
                        )
                        .await;
                        return Err(AppError::RateLimited {
                            retry_after_seconds,
                        });
                    }
                }
                self.audit_failure(login_name, err.code(), None, request_id)
                    .await;
                Err(err)
            }
        }
    }

    /// 登录成功审计：`auth.login`，对象是本次会话（M4）。
    async fn audit_success(&self, result: &LoginResult, request_id: Option<&str>) {
        let mut audit = AuditEntry::ok("auth.login", "session", Some(result.session_id.get()));
        audit.actor_user_id = Some(result.user_id);
        audit.actor_identity = Some(format!("staff:{}", result.identity_code));
        audit.after_data = Some(json!({
            "channel": "pc",
            "identity_id": result.identity_id.get(),
            "expires_at": result.expires_at,
        }));
        audit.request_id = request_id.map(str::to_owned);
        self.append_best_effort(&audit).await;
    }

    /// 登录失败/限频命中审计：`auth.login` 或 `auth.login.rate_limited`，不记录口令（M4）。
    async fn audit_failure(
        &self,
        login_name: &str,
        reason: &str,
        extra: Option<serde_json::Value>,
        request_id: Option<&str>,
    ) {
        let action = if reason == "RATE_LIMITED" {
            "auth.login.rate_limited"
        } else {
            "auth.login"
        };
        let mut audit = AuditEntry::ok(action, "staff_login", None);
        audit.result = AuditResult::Failed;
        audit.after_data = Some(json!({
            "login_name": login_name,
            "reason": reason,
            "extra": extra,
        }));
        audit.request_id = request_id.map(str::to_owned);
        self.append_best_effort(&audit).await;
    }

    /// 审计写入用独立事务；失败只记日志，不改变登录结果。
    async fn append_best_effort(&self, audit: &AuditEntry) {
        let written = async {
            let mut tx = self.uow.begin().await?;
            let result = self.platform.append_audit(&mut *tx, audit).await;
            match result {
                Ok(()) => tx.commit().await,
                Err(err) => {
                    if let Err(rollback_err) = tx.rollback().await {
                        tracing::warn!(error = %rollback_err, "登录审计失败后回滚也失败");
                    }
                    Err(err)
                }
            }
        }
        .await;

        if let Err(err) = written {
            tracing::warn!(error = %err, action = %audit.action, "登录审计写入失败");
        }
    }

    async fn issue(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        request: &LoginRequest,
    ) -> Result<LoginResult, AppError> {
        let login = self
            .identity
            .find_staff_login(tx, request.login_name.trim())
            .await?;

        let Some(login) = login else {
            // M2：账号不存在也跑一次 Argon2，耗时与真实校验对齐，避免枚举。
            dummy_verify(&request.password);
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

        // M4：登录成功回填最近登录时间（与签发会话同一事务）。
        self.identity
            .touch_last_login(tx, login.identity_id)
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

/// 是否已进入锁定：累计失败**超过**上限（即第 11 次尝试）才拒绝。
///
/// 与 M0 口径一致（H2 off-by-one）：前 10 次失败仍返回 401 `INVALID_CREDENTIALS`，
/// 第 11 次才 429 `RATE_LIMITED`；成功登录清零计数（见 `execute`）。
#[must_use]
pub fn is_locked_out(hits: i32) -> bool {
    hits > LOGIN_FAILURE_LIMIT
}

/// 渐进退避：首次锁定 60s，之后每多失败一次 +60s，上限 10 分钟；不低于窗口剩余时间。
#[must_use]
pub fn lock_seconds(hits: i32, window_remaining: u64) -> u64 {
    let over = u64::try_from(hits - LOGIN_FAILURE_LIMIT)
        .unwrap_or(1)
        .max(1);
    let progressive = (over * LOGIN_WINDOW_SECONDS).min(LOGIN_MAX_LOCK_SECONDS);
    progressive.max(window_remaining.max(1))
}

/// 登录输入的长度/字符集校验（超长直接 422，不做哈希）。
fn validate_credentials_input(login_name: &str, password: &str) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if login_name.is_empty() || login_name.chars().count() > LOGIN_NAME_MAX_CHARS {
        errors.push(FieldError::new(
            "login_name",
            format!("登录名长度必须在 1 到 {LOGIN_NAME_MAX_CHARS} 个字符之间"),
        ));
    }
    if login_name.chars().any(char::is_control) {
        errors.push(FieldError::new("login_name", "登录名包含非法字符"));
    }
    if password.is_empty() || password.len() > PASSWORD_MAX_BYTES {
        errors.push(FieldError::new(
            "password",
            format!("口令长度必须在 1 到 {PASSWORD_MAX_BYTES} 字节之间"),
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 未知账号时用于等时校验的 dummy 摘要，只初始化一次。
fn dummy_verify(password: &str) {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    let hash = DUMMY_HASH.get_or_init(|| {
        hash_password("dummy-password-for-timing-equalization").unwrap_or_else(|_| {
            "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$Zm9vYmFyYmF6".to_owned()
        })
    });
    let _ = verify_password(password, hash);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_length_limits_are_enforced() {
        assert!(validate_credentials_input("admin", "pass").is_ok());
        assert!(validate_credentials_input(&"a".repeat(65), "pass").is_err());
        assert!(validate_credentials_input("admin", &"p".repeat(129)).is_err());
        assert!(validate_credentials_input("", "pass").is_err());
        assert!(validate_credentials_input("ad\nmin", "pass").is_err());
    }

    #[test]
    fn lockout_starts_at_eleventh_failure() {
        // H2 边界：前 10 次失败不锁（仍 401），第 11 次才 429。
        for hits in 1..=LOGIN_FAILURE_LIMIT {
            assert!(!is_locked_out(hits), "第 {hits} 次失败不应锁定");
        }
        assert!(is_locked_out(LOGIN_FAILURE_LIMIT + 1));
    }

    #[test]
    fn lock_backoff_is_progressive_and_capped() {
        // 第 11 次失败（首次锁定）锁 60s
        assert_eq!(lock_seconds(11, 12), 60);
        // 第 12 次失败锁 120s
        assert_eq!(lock_seconds(12, 12), 120);
        // 上限 600s
        assert_eq!(lock_seconds(100, 12), LOGIN_MAX_LOCK_SECONDS);
        // 不低于当前窗口剩余时间
        assert_eq!(lock_seconds(11, 300), 300);
    }

    #[test]
    fn login_result_debug_never_prints_the_token() {
        let result = LoginResult {
            token: "opaque-session-token-value".to_owned(),
            session_id: SessionId::new(11),
            expires_at: Utc::now(),
            user_id: UserId::new(7),
            identity_id: IdentityId::new(3),
            identity_code: "ST-0001".to_owned(),
        };

        let rendered = format!("{result:?}");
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

    #[test]
    fn login_request_debug_never_prints_the_password() {
        let request = LoginRequest {
            login_name: "admin".to_owned(),
            password: "S3cret-Passw0rd!".to_owned(),
        };

        let rendered = format!("{request:?}");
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
}
