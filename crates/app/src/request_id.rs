//! 请求上下文：把 `request_id` 带到错误响应体、响应头与审计里。
//!
//! 安全口径（复核 L1）：
//! - **只信网关注入**：仅当部署显式声明「网关注入可信 `X-Request-Id`」时沿用入站值，
//!   否则一律服务端生成，避免客户端伪造编号污染审计与日志关联；
//! - 入站值按 `[A-Za-z0-9._:-]`、8–64 字符校验，超长/含空格或控制字符一律丢弃并重新生成；
//! - 出站响应头始终回填最终生效的 `request_id`，前端据此与后端日志对账。
//!
//! 没有上下文时（例如单元测试直接构造响应）返回 `unknown`，保证 `request_id` 字段恒在。

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/// 与 `contracts/openapi.yaml`、Nginx、前端日志一致的请求编号头。
pub const HEADER: &str = "x-request-id";

/// 入站请求编号的最小长度。
pub const MIN_LEN: usize = 8;
/// 入站请求编号的最大长度。
pub const MAX_LEN: usize = 64;

tokio::task_local! {
    static REQUEST_ID: String;
    static ROUTE_TEMPLATE: Option<String>;
}

/// 当前请求的 `request_id`；不在请求上下文中时返回 `None`。
#[must_use]
pub fn current() -> Option<String> {
    REQUEST_ID.try_with(Clone::clone).ok()
}

/// 当前请求命中的真实路由模板（如 `/api/v1/customers/{customer_id}`），供 `access.denied` 审计使用。
#[must_use]
pub fn current_route_template() -> Option<String> {
    ROUTE_TEMPLATE.try_with(Clone::clone).ok().flatten()
}

/// 渲染错误体时使用的 `request_id`。
#[must_use]
pub fn current_or_unknown() -> String {
    current().unwrap_or_else(|| "unknown".to_owned())
}

/// 入站请求编号是否合法：8–64 字符，只允许字母、数字与 `- _ . :`。
#[must_use]
pub fn is_valid(value: &str) -> bool {
    (MIN_LEN..=MAX_LEN).contains(&value.len())
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':'))
}

/// 解析最终生效的请求编号：可信网关且合法才沿用入站值，否则服务端生成。
#[must_use]
pub fn resolve(inbound: Option<&str>, trust_inbound: bool) -> String {
    if trust_inbound {
        if let Some(value) = inbound.map(str::trim).filter(|value| is_valid(value)) {
            return value.to_owned();
        }
    }
    generate()
}

/// 服务端生成请求编号：复用内核随机源，输出 64 位十六进制。
#[must_use]
pub fn generate() -> String {
    b2b_core::auth::generate_session_token().unwrap_or_else(|_| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        format!(
            "srv-{nanos:x}-{:x}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        )
    })
}

/// 中间件：解析 `request_id`、绑定到当前任务，并保证响应头带同一个 id。
pub async fn attach_with(
    header: HeaderName,
    trust_inbound: bool,
    request: Request,
    next: Next,
) -> Response {
    let inbound = request
        .headers()
        .get(&header)
        .and_then(|value| value.to_str().ok());
    let request_id = resolve(inbound, trust_inbound);
    let echoed = request_id.clone();
    // axum 在路由匹配后、进入路由中间件前把 MatchedPath（含 {param} 模板）写入 request extensions。
    let route_template = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|m| m.as_str().to_owned());

    ROUTE_TEMPLATE
        .scope(route_template, async move {
            REQUEST_ID
                .scope(request_id, async move {
                    let mut response = next.run(request).await;
                    // 错误响应与成功响应都回填，便于前端把 `request_id` 与日志对上。
                    if let Ok(value) = HeaderValue::from_str(&echoed) {
                        response.headers_mut().insert(header, value);
                    }
                    response
                })
                .await
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbound_request_id_is_ignored_unless_gateway_is_trusted() {
        let generated = resolve(Some("client-forged-id"), false);
        assert_ne!(generated, "client-forged-id", "默认不得采信客户端编号");
        assert!(is_valid(&generated));

        assert_eq!(resolve(Some("gw-trace-0001"), true), "gw-trace-0001");
    }

    #[test]
    fn invalid_or_untrusted_length_request_ids_are_regenerated() {
        for bad in ["short", "", "has space", "bad!char", &"a".repeat(65)] {
            let resolved = resolve(Some(bad), true);
            assert_ne!(resolved, bad, "非法入站编号必须被丢弃：{bad:?}");
            assert!(is_valid(&resolved));
        }
        // 边界值（8 与 64）合法。
        assert_eq!(resolve(Some("12345678"), true), "12345678");
        let longest = "a".repeat(MAX_LEN);
        assert_eq!(resolve(Some(&longest), true), longest);
    }

    #[tokio::test]
    async fn route_template_task_local_scopes_cleanly() {
        assert!(current_route_template().is_none());
        ROUTE_TEMPLATE
            .scope(Some("/api/v1/customers/{customer_id}".to_owned()), async {
                REQUEST_ID
                    .scope("req-test-0001".to_owned(), async {
                        assert_eq!(
                            current_route_template().as_deref(),
                            Some("/api/v1/customers/{customer_id}")
                        );
                        assert_eq!(current().as_deref(), Some("req-test-0001"));
                    })
                    .await;
            })
            .await;
        assert!(current_route_template().is_none());
        assert!(current().is_none());
    }

    #[test]
    fn generated_ids_are_ascii_and_unique() {
        let first = generate();
        let second = generate();
        assert_ne!(first, second);
        assert!(is_valid(&first));
    }
}
