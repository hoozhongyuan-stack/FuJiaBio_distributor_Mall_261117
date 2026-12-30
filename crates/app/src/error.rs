//! HTTP 错误渲染：把 [`AppError`] 转成统一响应体。
//!
//! 响应形态（与 `contracts/openapi.yaml` 的 `Error` 一致）：
//!
//! ```json
//! {"code":"STATE_CONFLICT","message":"...","request_id":"...",
//!  "current_status":"pending_payment","allowed_actions":["cancel"],
//!  "details":[{"field":"qty","reason":"库存不足"}]}
//! ```
//!
//! - `request_id` 恒在；
//! - 409 的 `current_status` / `allowed_actions` **平铺顶层**，不放 `details`；
//! - `details` 只放数组（当前只有 422 使用）；
//! - 内部错误统一 `INTERNAL`，细节只进日志；`NOT_IMPLEMENTED` 不出现在对外响应里。

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use b2b_core::{AppError, FieldError};
use serde::Serialize;
use tracing::error;

use crate::request_id;

/// HTTP 层错误包装（因孤儿规则不能直接为 `AppError` 实现 `IntoResponse`）。
#[derive(Debug)]
pub struct ApiError(pub AppError);

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
    request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allowed_actions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Vec<FieldError>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_version: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_draft_revision: Option<i64>,
}

impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        Self(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

        // 内部细节只进日志，不回给客户端；占位实现也要留痕，便于定位未接线的门面。
        // L6：这里落日志的 `internal_detail` 必须是**已脱敏**的摘要——适配器用
        // `map_sqlx_error` 把 sqlx 原文收敛成 SQLSTATE/表名/约束名，唯一约束 detail 的
        // 业务字段值不会进 `AppError::Internal`，因此也不会进日志。
        let message = match &self.0 {
            AppError::Internal(_) => {
                error!(
                    error = self.0.internal_detail().unwrap_or_default(),
                    "未处理的服务端错误"
                );
                "服务器内部错误".to_owned()
            }
            AppError::NotImplemented(target) => {
                error!(feature = %target, "门面尚未实现，按内部错误对外呈现");
                "服务器内部错误".to_owned()
            }
            other => other.to_string(),
        };

        let (current_status, allowed_actions) = match self.0.conflict() {
            Some((current_status, allowed_actions)) => (
                Some(current_status.to_owned()),
                Some(allowed_actions.to_vec()),
            ),
            None => (None, None),
        };

        let body = ErrorBody {
            code: self.0.code(),
            message,
            request_id: request_id::current_or_unknown(),
            current_status,
            allowed_actions,
            details: self.0.field_errors(),
            retry_after_seconds: self.0.retry_after_seconds(),
            current_version: self.0.current_version(),
            current_draft_revision: self.0.current_draft_revision(),
        };

        let mut response = (status, Json(body)).into_response();
        if let Some(seconds) = self.0.retry_after_seconds() {
            // ADR-002 D6：429 必须带 Retry-After，客户端按它退避，不重试风暴。
            if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn render(err: AppError) -> (StatusCode, serde_json::Value) {
        let response = ApiError(err).into_response();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn state_conflict_is_flattened_and_carries_request_id() {
        let (status, body) = render(AppError::StateConflict {
            current_status: "pending_payment".to_owned(),
            allowed_actions: vec!["cancel".to_owned(), "pay".to_owned()],
        })
        .await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "STATE_CONFLICT");
        assert_eq!(body["current_status"], "pending_payment");
        assert_eq!(body["allowed_actions"][1], "pay");
        // 平铺顶层：不得再塞进 details
        assert!(body.get("details").is_none(), "409 不应带 details");
        assert!(body.get("request_id").is_some_and(|id| id.is_string()));
    }

    #[tokio::test]
    async fn validation_details_is_an_array() {
        let (status, body) = render(AppError::Validation(vec![FieldError::new(
            "qty",
            "库存不足",
        )]))
        .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "VALIDATION_FAILED");
        assert_eq!(body["details"][0]["field"], "qty");
        assert!(body["details"].is_array(), "details 只放数组");
        assert!(body.get("current_status").is_none());
    }

    #[tokio::test]
    async fn quote_changed_flattens_state_and_actions() {
        let (status, body) = render(AppError::quote_changed()).await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "QUOTE_CHANGED");
        assert_eq!(body["current_status"], "changed");
        assert_eq!(body["allowed_actions"][0], "requote");
        assert_eq!(body["allowed_actions"][1], "submit");
        assert!(body.get("details").is_none(), "409 不得带 details");
    }

    #[tokio::test]
    async fn m2_validation_codes_render_details_array() {
        let (status, body) = render(AppError::CouponDuplicate { coupon_id: 7 }).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "COUPON_DUPLICATE");
        assert_eq!(body["details"][0]["field"], "coupons");
        assert!(body.get("current_status").is_none());
    }

    #[tokio::test]
    async fn m3_codes_render_flat_409_and_array_422() {
        // 409：current_status 与 allowed_actions 平铺顶层，不得进入 details
        let (status, body) = render(AppError::note_version_void()).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "NOTE_VERSION_VOID");
        assert_eq!(body["current_status"], "void");
        assert_eq!(body["allowed_actions"][0], "reissue");
        assert!(body.get("details").is_none(), "409 不得带 details");

        let (status, body) = render(AppError::TransferNotAllowed {
            current_status: "delivering".to_owned(),
            allowed_actions: vec![],
        })
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "TRANSFER_NOT_ALLOWED");
        assert_eq!(body["current_status"], "delivering");
        assert!(body["allowed_actions"].is_array());

        // 422：details 必须是数组，且每项含 field/reason，不带 current_status
        let (status, body) = render(AppError::RecoveryProductDisabled {
            index: 0,
            recovery_product_id: 5,
        })
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "RECOVERY_PRODUCT_DISABLED");
        assert!(body["details"].is_array());
        assert_eq!(
            body["details"][0]["field"],
            "recovery_items[0].recovery_product_id"
        );
        assert!(body["details"][0]["reason"].is_string());
        assert!(body.get("current_status").is_none());

        let (status, body) = render(AppError::SignQtyMismatch {
            details: vec![FieldError::new(
                "actual_collected_cent",
                "在线已付不得再收款",
            )],
        })
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "SIGN_QTY_MISMATCH");
        assert!(body["details"].is_array());

        let (status, body) = render(AppError::CourierUnavailable { courier_id: 3 }).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "COURIER_UNAVAILABLE");
        assert_eq!(body["details"][0]["field"], "courier_id");
    }

    #[tokio::test]
    async fn m4_codes_render_flat_409_and_array_422() {
        // 409：current_status 与 allowed_actions 平铺顶层
        let (status, body) = render(AppError::PurchaseCancelNotAllowed {
            current_status: "partially_received".to_owned(),
            allowed_actions: vec!["close_purchase".to_owned()],
        })
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "PURCHASE_CANCEL_NOT_ALLOWED");
        assert_eq!(body["current_status"], "partially_received");
        assert_eq!(body["allowed_actions"][0], "close_purchase");
        assert!(body.get("details").is_none(), "409 不得带 details");

        let (status, body) = render(AppError::StockCountBookChanged {
            current_status: "counting".to_owned(),
            allowed_actions: vec!["recount".to_owned()],
        })
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["code"], "STOCK_COUNT_BOOK_CHANGED");
        assert_eq!(body["current_status"], "counting");

        // 403：售后超期
        let (status, body) = render(AppError::AfterSaleWindowExpired).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["code"], "AFTER_SALE_WINDOW_EXPIRED");
        assert!(body.get("current_status").is_none());

        // 422：details 必须是数组，不带 current_status
        let (status, body) = render(AppError::PurchaseOverReceipt {
            details: vec![FieldError::new("items[0].qty_received", "超过待收 2 箱")],
        })
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "PURCHASE_OVER_RECEIPT");
        assert!(body["details"].is_array());
        assert_eq!(body["details"][0]["field"], "items[0].qty_received");
        assert!(body.get("current_status").is_none());

        let (status, body) = render(AppError::InvoiceQuotaExceeded {
            details: vec![FieldError::new("amount_cent", "可开额度不足")],
        })
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "INVOICE_QUOTA_EXCEEDED");
        assert!(body["details"].is_array());
    }

    #[tokio::test]
    async fn not_implemented_never_reaches_the_client() {
        let (status, body) = render(AppError::NotImplemented("inventory::reserve")).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["code"], "INTERNAL");
        assert_eq!(body["message"], "服务器内部错误");
        let raw = body.to_string();
        assert!(
            !raw.contains("NOT_IMPLEMENTED") && !raw.contains("inventory::reserve"),
            "占位标记与门面名不得出现在对外响应：{raw}"
        );
    }

    #[tokio::test]
    async fn internal_detail_is_hidden() {
        let (_, body) = render(AppError::Internal(
            "connection refused: postgres://b2b_app:secret@db/b2b".to_owned(),
        ))
        .await;

        let raw = body.to_string();
        assert_eq!(body["code"], "INTERNAL");
        assert!(!raw.contains("secret"), "内部细节不得回显：{raw}");
    }
}
