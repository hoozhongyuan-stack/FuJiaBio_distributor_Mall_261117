//! 平台路由（④ 编号接线 + ⑤ 幂等）。
//!
//! `POST /api/v1/platform/document-numbers` 是取号在 HTTP 层的唯一入口：
//! 带 `Idempotency-Key` 时同键同参重放首次结果，同键不同参 409 `IDEMPOTENCY_KEY_REUSED`。
//!
//! 幂等键按契约校验（复核 L3）：8–64 字符，只允许字母、数字与 `- _ . :`；
//! 非法一律 422 `VALIDATION_FAILED`，不把它写进幂等表。

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use b2b_core::{AppError, FieldError};
use b2b_workflows::IssueDocumentNoRequest;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::routes::admin;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 幂等键请求头（与 AGENTS.md R7 的请求级幂等一致）。
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
/// 幂等键最小长度（契约 `components.parameters.IdempotencyKey`）。
pub const IDEMPOTENCY_MIN_LEN: usize = 8;
/// 幂等键最大长度。
pub const IDEMPOTENCY_MAX_LEN: usize = 64;

/// 解析并校验 `Idempotency-Key`：缺省返回 `None`，非法返回 422。
pub(crate) fn parse_idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(raw) = headers.get(IDEMPOTENCY_HEADER) else {
        return Ok(None);
    };
    let value = raw
        .to_str()
        .map_err(|_| invalid_key("必须是 ASCII 可见字符"))?
        .trim();

    if !(IDEMPOTENCY_MIN_LEN..=IDEMPOTENCY_MAX_LEN).contains(&value.len()) {
        return Err(invalid_key(format!(
            "长度必须在 {IDEMPOTENCY_MIN_LEN} 到 {IDEMPOTENCY_MAX_LEN} 个字符之间"
        )));
    }
    if !value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':'))
    {
        return Err(invalid_key("只允许字母、数字与 - _ . :"));
    }
    Ok(Some(value.to_owned()))
}

fn invalid_key(reason: impl Into<String>) -> ApiError {
    ApiError(AppError::Validation(vec![FieldError::new(
        "Idempotency-Key",
        reason,
    )]))
}

#[derive(Debug, Deserialize)]
pub struct IssueDocumentNoBody {
    pub prefix: String,
    pub business_date: Option<NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct IssueDocumentNoResponse {
    pub document_no: String,
    pub replayed: bool,
}

/// `POST /api/v1/platform/document-numbers`
pub async fn issue_document_no(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<IssueDocumentNoBody>,
) -> Result<Json<IssueDocumentNoResponse>, ApiError> {
    admin::require_permission(
        &state,
        &view,
        "order.edit",
        &b2b_modules::AccessTarget::scoped_rows(),
    )
    .await?;

    let idempotency_key = parse_idempotency_key(&headers)?;

    let issued = state
        .issue_document_no_workflow()
        .execute(IssueDocumentNoRequest {
            actor: view.session.identity_id,
            prefix: body.prefix,
            business_date: body.business_date,
            idempotency_key,
        })
        .await
        .map_err(ApiError)?;

    Ok(Json(IssueDocumentNoResponse {
        document_no: issued.document_no,
        replayed: issued.replayed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers_with(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            IDEMPOTENCY_HEADER,
            HeaderValue::from_str(value).expect("构造请求头"),
        );
        headers
    }

    #[test]
    fn missing_key_is_allowed_but_invalid_keys_are_rejected() {
        assert_eq!(parse_idempotency_key(&HeaderMap::new()).unwrap(), None);

        for bad in ["short", "", "has space", "bad!char", "bad/slash"] {
            let err = parse_idempotency_key(&headers_with(bad));
            assert!(err.is_err(), "非法幂等键必须 422：{bad:?}");
        }
        let long = "a".repeat(IDEMPOTENCY_MAX_LEN + 1);
        assert!(parse_idempotency_key(&headers_with(&long)).is_err());
    }

    #[test]
    fn boundary_lengths_and_charset_are_accepted() {
        for good in ["12345678", "m1-idem.001:a_b", &"a".repeat(64)] {
            assert_eq!(
                parse_idempotency_key(&headers_with(good)).unwrap(),
                Some(good.to_owned())
            );
        }
    }
}
