//! B-14 小程序微信登录的入口装配：微信网关端口解析与按 `code` 的数据库限频。
//!
//! 不持有任何会话状态，不修改 `AppState`（生产启动收口线共用该文件）。
//! 生产网关固定 `https://api.weixin.qq.com`（见 `HttpWechatAuthGateway::new`）；
//! 测试可通过 `shared_wechat_auth_gateway_for_tests` 注入指向本地 mock HTTP 服务的网关。

use std::sync::{Arc, OnceLock};

use b2b_adapters::wechat_auth::HttpWechatAuthGateway;
use b2b_core::AppError;
use b2b_core::auth;
use b2b_core::ports::WechatAuthGateway;
use b2b_modules::PlatformFacade;

const CODE_RATE_WINDOW_SECONDS: u64 = 60;
const CODE_RATE_LIMIT: i32 = 10;

static GATEWAY_OVERRIDE: OnceLock<Arc<dyn WechatAuthGateway>> = OnceLock::new();

/// 测试注入本地 mock 网关（每个测试二进制进程内共享一次初始化，避免并发覆盖）。
#[doc(hidden)]
pub fn shared_wechat_auth_gateway_for_tests(
    init: impl FnOnce() -> Arc<dyn WechatAuthGateway>,
) -> Arc<dyn WechatAuthGateway> {
    GATEWAY_OVERRIDE.get_or_init(init).clone()
}

pub fn resolve_gateway() -> Result<Arc<dyn WechatAuthGateway>, AppError> {
    if let Some(gateway) = GATEWAY_OVERRIDE.get() {
        return Ok(Arc::clone(gateway));
    }
    Ok(Arc::new(HttpWechatAuthGateway::new()?))
}

/// 按 `(app_id, code)` 的 SHA-256 十六进制摘要做 DB 固定窗口限频（`rate_limit_counters`）。
/// 60s 内同一 `code` 最多 10 次，超出返回 429 `RATE_LIMITED`；库表不存明文 `code`。
pub async fn rate_limit_code(
    platform: &PlatformFacade,
    app_id: &str,
    code: &str,
) -> Result<(), AppError> {
    let digest = auth::sha256_hex(format!("mini_login_code:{app_id}:{code}").as_bytes());
    let subject = format!("mini_code:{digest}");
    let outcome = platform
        .hit_rate_limit(
            &subject,
            "auth.mini_login.code",
            CODE_RATE_WINDOW_SECONDS,
            CODE_RATE_LIMIT,
        )
        .await?;
    if !outcome.allowed {
        return Err(AppError::RateLimited {
            retry_after_seconds: outcome.retry_after_seconds.max(1),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rate_subject_hash_contains_no_raw_code() {
        let secret_code = "0c1AbC_top_secret_login_code";
        let digest =
            b2b_core::auth::sha256_hex(format!("mini_login_code:wxappid:{secret_code}").as_bytes());
        let subject = format!("mini_code:{digest}");
        assert!(!subject.contains(secret_code));
        assert_eq!(subject.len(), "mini_code:".len() + 64);
    }
}
