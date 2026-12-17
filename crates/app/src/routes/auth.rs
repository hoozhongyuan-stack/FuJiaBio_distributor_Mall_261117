//! 鉴权路由（M0 只落「匿名判定」这一条真实行为）。
//!
//! 会话体系（小程序 Bearer、PC Cookie+CSRF）随 M1 落地；M0 不伪造登录成功，
//! 因此凡需要会话的端点在没有会话时一律返回 401 `AUTH_REQUIRED`，
//! 这也是前端与 Nginx 走通 `/api/v1` 基路径的最小可验证链路。

use crate::error::ApiError;
use b2b_core::AppError;

/// `GET /api/v1/auth/me`：读取当前登录身份。
///
/// M0 尚无会话实现，任何请求都视为匿名 → 401 `AUTH_REQUIRED`（与契约一致）。
pub async fn me() -> Result<(), ApiError> {
    Err(ApiError(AppError::AuthRequired))
}
