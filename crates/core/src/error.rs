//! 统一错误与错误码。
//!
//! 错误码取值对齐 `design/state-machines.md` §0.2 与 §8「非法迁移拒绝矩阵」，
//! HTTP 状态码由本层给出，响应体渲染由 app 层完成（本层不依赖 axum）。
//!
//! 对外错误码**必须**在 `contracts/openapi.yaml` 的 `Error.code` 枚举里；
//! [`AppError::NotImplemented`] 只是 M0 骨架的内部占位，对外一律渲染成 500 `INTERNAL`，
//! 不出现在任何对外响应里（`crates/app/tests/contract_error_codes.rs` 守住这条）。

use serde::Serialize;

/// 字段级校验错误，用于 422 响应的 `details[]`（`details` 只放数组）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: String,
    pub reason: String,
}

impl FieldError {
    pub fn new(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

/// 应用统一错误。
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("需要登录")]
    AuthRequired,

    /// 登录名或口令不正确。对外文案统一，不区分「账号不存在」与「口令错误」。
    #[error("登录名或口令不正确")]
    InvalidCredentials,

    /// 登录失败限频（PRD §14.2 / ADR-002 D2、D6）：返回 429 + `Retry-After`。
    #[error("请求过于频繁")]
    RateLimited { retry_after_seconds: u64 },

    #[error("无权访问")]
    Forbidden,

    #[error("身份已停用")]
    IdentityDisabled,

    /// 客户档案未审核通过/已停用：只拦新下单与报价，不拦在途履约（C31）。
    #[error("客户账号不可用，请联系商家")]
    CustomerDisabled,

    #[error("资源不存在")]
    NotFound,

    #[error("参数校验失败")]
    Validation(Vec<FieldError>),

    /// 状态机冲突。响应必须带 `current_status` 与 `allowed_actions[]`（state-machines.md §0.2），
    /// 且两者**平铺在顶层**，不塞进 `details`。
    #[error("状态冲突：当前状态 {current_status}")]
    StateConflict {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    #[error("幂等键已被不同参数使用")]
    IdempotencyKeyReused,

    /// 不允许停用最后一个持有 `admin.identity` 的启用身份（安全复核 M5）：会把后台锁死。
    #[error("不能停用最后一个管理员身份")]
    LastAdmin,

    /// M0 骨架占位：该门面尚未实现业务规则。**只用于内部**，对外一律 500 `INTERNAL`。
    #[error("未实现：{0}")]
    NotImplemented(&'static str),

    #[error("内部错误：{0}")]
    Internal(String),
}

impl AppError {
    /// 对应的 HTTP 状态码。
    pub fn http_status(&self) -> u16 {
        match self {
            Self::AuthRequired => 401,
            Self::InvalidCredentials => 401,
            Self::RateLimited { .. } => 429,
            Self::Forbidden | Self::IdentityDisabled | Self::CustomerDisabled => 403,
            Self::NotFound => 404,
            Self::Validation(_) => 422,
            Self::StateConflict { .. } | Self::IdempotencyKeyReused | Self::LastAdmin => 409,
            // 未实现是「服务端还没做好」，不是「功能不存在」，对外按内部错误处理。
            Self::NotImplemented(_) | Self::Internal(_) => 500,
        }
    }

    /// 稳定错误码，前端按此分支，不解析文案。
    pub fn code(&self) -> &'static str {
        match self {
            Self::AuthRequired => "AUTH_REQUIRED",
            Self::InvalidCredentials => "INVALID_CREDENTIALS",
            Self::RateLimited { .. } => "RATE_LIMITED",
            Self::Forbidden => "FORBIDDEN",
            Self::IdentityDisabled => "IDENTITY_DISABLED",
            Self::CustomerDisabled => "CUSTOMER_DISABLED",
            Self::NotFound => "NOT_FOUND",
            Self::Validation(_) => "VALIDATION_FAILED",
            Self::StateConflict { .. } => "STATE_CONFLICT",
            Self::IdempotencyKeyReused => "IDEMPOTENCY_KEY_REUSED",
            Self::LastAdmin => "LAST_ADMIN",
            Self::NotImplemented(_) | Self::Internal(_) => "INTERNAL",
        }
    }

    /// 422 的字段明细。`details` 只承载数组形式的结构化校验信息。
    #[must_use]
    pub fn field_errors(&self) -> Option<&[FieldError]> {
        match self {
            Self::Validation(fields) => Some(fields),
            _ => None,
        }
    }

    /// 409 的当前状态与允许动作（渲染时平铺到响应顶层）。
    #[must_use]
    pub fn conflict(&self) -> Option<(&str, &[String])> {
        match self {
            Self::StateConflict {
                current_status,
                allowed_actions,
            } => Some((current_status.as_str(), allowed_actions.as_slice())),
            _ => None,
        }
    }

    /// 429 的 `Retry-After` 秒数；其他错误没有该语义。
    #[must_use]
    pub fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Self::RateLimited {
                retry_after_seconds,
            } => Some(*retry_after_seconds),
            _ => None,
        }
    }

    /// 只进日志、不回显给客户端的内部细节。
    #[must_use]
    pub fn internal_detail(&self) -> Option<&str> {
        match self {
            Self::Internal(detail) => Some(detail.as_str()),
            Self::NotImplemented(target) => Some(target),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_conflict_exposes_flat_fields() {
        let err = AppError::StateConflict {
            current_status: "pending_payment".to_owned(),
            allowed_actions: vec!["cancel".to_owned()],
        };

        assert_eq!(err.http_status(), 409);
        assert_eq!(err.code(), "STATE_CONFLICT");

        let (current_status, allowed_actions) = err.conflict().expect("409 必须带状态与动作");
        assert_eq!(current_status, "pending_payment");
        assert_eq!(allowed_actions, ["cancel".to_owned()]);
    }

    #[test]
    fn validation_carries_field_level_array() {
        let err = AppError::Validation(vec![FieldError::new("qty", "库存不足")]);

        assert_eq!(err.http_status(), 422);
        assert_eq!(err.code(), "VALIDATION_FAILED");
        assert_eq!(err.field_errors().unwrap()[0].field, "qty");
        // 409 专属字段不得出现在其他错误上
        assert!(err.conflict().is_none());
    }

    #[test]
    fn rate_limited_carries_retry_after() {
        let err = AppError::RateLimited {
            retry_after_seconds: 42,
        };

        assert_eq!(err.http_status(), 429);
        assert_eq!(err.code(), "RATE_LIMITED");
        assert_eq!(err.retry_after_seconds(), Some(42));
        assert_eq!(AppError::InvalidCredentials.http_status(), 401);
        assert_eq!(AppError::InvalidCredentials.code(), "INVALID_CREDENTIALS");
    }

    #[test]
    fn not_implemented_is_reported_as_internal() {
        let err = AppError::NotImplemented("platform::next_document_no");

        assert_eq!(err.http_status(), 500);
        assert_eq!(err.code(), "INTERNAL");
        assert_eq!(
            err.internal_detail(),
            Some("platform::next_document_no"),
            "占位目标只进日志，不进响应"
        );
    }
}
