//! 统一错误与错误码。
//!
//! 错误码取值对齐 `design/state-machines.md` §0.2 与 §8「非法迁移拒绝矩阵」，
//! HTTP 状态码由本层给出，响应体渲染由 app 层完成（本层不依赖 axum）。

use serde::Serialize;

/// 字段级校验错误，用于 422 响应的 `details[]`。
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

    #[error("无权访问")]
    Forbidden,

    #[error("身份已停用")]
    IdentityDisabled,

    #[error("资源不存在")]
    NotFound,

    #[error("参数校验失败")]
    Validation(Vec<FieldError>),

    /// 状态机冲突。响应必须带 `current_status` 与 `allowed_actions[]`（state-machines.md §0.2）。
    #[error("状态冲突：当前状态 {current_status}")]
    StateConflict {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    #[error("幂等键已被不同参数使用")]
    IdempotencyKeyReused,

    /// M0 骨架占位：该门面尚未实现业务规则。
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
            Self::Forbidden | Self::IdentityDisabled => 403,
            Self::NotFound => 404,
            Self::Validation(_) => 422,
            Self::StateConflict { .. } | Self::IdempotencyKeyReused => 409,
            Self::NotImplemented(_) => 501,
            Self::Internal(_) => 500,
        }
    }

    /// 稳定错误码，前端按此分支，不解析文案。
    pub fn code(&self) -> &'static str {
        match self {
            Self::AuthRequired => "AUTH_REQUIRED",
            Self::Forbidden => "FORBIDDEN",
            Self::IdentityDisabled => "IDENTITY_DISABLED",
            Self::NotFound => "NOT_FOUND",
            Self::Validation(_) => "VALIDATION_FAILED",
            Self::StateConflict { .. } => "STATE_CONFLICT",
            Self::IdempotencyKeyReused => "IDEMPOTENCY_KEY_REUSED",
            Self::NotImplemented(_) => "NOT_IMPLEMENTED",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }

    /// 附加信息（422 的字段明细、409 的当前状态与允许动作）。
    pub fn details(&self) -> Option<serde_json::Value> {
        match self {
            Self::Validation(fields) => serde_json::to_value(fields).ok(),
            Self::StateConflict {
                current_status,
                allowed_actions,
            } => Some(serde_json::json!({
                "current_status": current_status,
                "allowed_actions": allowed_actions,
            })),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_conflict_renders_current_status_and_allowed_actions() {
        let err = AppError::StateConflict {
            current_status: "pending_payment".to_owned(),
            allowed_actions: vec!["cancel".to_owned()],
        };

        assert_eq!(err.http_status(), 409);
        assert_eq!(err.code(), "STATE_CONFLICT");

        let details = err.details().expect("409 必须带附加信息");
        assert_eq!(details["current_status"], "pending_payment");
        assert_eq!(details["allowed_actions"][0], "cancel");
    }

    #[test]
    fn validation_carries_field_level_details() {
        let err = AppError::Validation(vec![FieldError::new("qty", "库存不足")]);

        assert_eq!(err.http_status(), 422);
        assert_eq!(err.code(), "VALIDATION_FAILED");
        assert_eq!(err.details().unwrap()[0]["field"], "qty");
    }
}
