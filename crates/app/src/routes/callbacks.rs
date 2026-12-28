//! 渠道回调（M2-09）：微信支付通知（公钥模式）的验签入口。
//!
//! 本入口**无会话**：安全边界是验签（`Wechatpay-Serial/-Signature/-Timestamp/-Nonce`）。
//! 验签失败返回 401 且不写任何业务结论；验签通过后由用例层在资金事务里入账。
//! M2 只装配本地网关（开发/测试），真实微信公钥验签属 V4-B。

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, ChannelNotificationHeaders};
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::state::AppState;

/// `POST /api/v1/callbacks/wechatpay/order`
pub async fn wechatpay_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let channel_headers = ChannelNotificationHeaders {
        serial: header(&headers, "wechatpay-serial"),
        signature: header(&headers, "wechatpay-signature"),
        timestamp: header(&headers, "wechatpay-timestamp"),
        nonce: header(&headers, "wechatpay-nonce"),
    };

    state
        .payment_notify_workflow()
        .handle(&channel_headers, &body)
        .await
        .map_err(ApiError)?;

    // 按渠道协议应答：重复通知、异常通知同样 200，不再触发重投。
    Ok((
        StatusCode::OK,
        Json(json!({"code": "SUCCESS", "message": "成功"})),
    ))
}

/// `POST /api/v1/callbacks/wechatpay/refund`
pub async fn wechatpay_refund(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let channel_headers = ChannelNotificationHeaders {
        serial: header(&headers, "wechatpay-serial"),
        signature: header(&headers, "wechatpay-signature"),
        timestamp: header(&headers, "wechatpay-timestamp"),
        nonce: header(&headers, "wechatpay-nonce"),
    };
    match state
        .refund_notify_workflow()
        .handle(&channel_headers, &body)
        .await
    {
        Ok((notification_key, _)) => Ok((
            StatusCode::OK,
            Json(json!({
                "code": "SUCCESS",
                "message": "成功",
                "notification_key": notification_key,
            })),
        )),
        // 契约退款回调验签失败返回 400（与订单回调的 401 分开，避免重投风暴）。
        Err(AppError::AuthRequired) => Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"code": "FAIL", "message": "验签失败"})),
        )),
        Err(err) => Err(ApiError(err)),
    }
}

fn header(headers: &HeaderMap, name: &'static str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}
