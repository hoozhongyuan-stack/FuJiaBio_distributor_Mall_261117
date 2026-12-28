//! 本地支付网关（仅开发/测试）。
//!
//! 用途：在没有真实微信支付凭据的环境里，把「发起支付 → 回调验签 → 入账」整条链路
//! 跑通并可断言。它**不是**生产实现，也不模拟微信的 RSA 公钥签名：
//!
//! - 回调验签用「`secret|timestamp|nonce|body` 的 SHA-256」摘要，密钥只从环境变量注入；
//! - 回调体里的 `resource.ciphertext` 是十六进制编码的明文 JSON（真实渠道是 AEAD 密文），
//!   因此「解密」在这里等于十六进制解码，不涉及任何加密算法；
//! - 发起支付返回的 `pay_sign` 同样是本地摘要，仅供链路自检，不能拿去调起真实支付。
//!
//! 生产环境装配本实现会失败（见 `b2b-app::config::Config::from_env`），
//! 真实微信支付公钥模式属 V4-B（密钥与回调域名未闭环前不接线）。

use std::sync::Arc;

use b2b_core::ports::{BoxFuture, PaymentGateway};
use b2b_core::{
    AppError, ChannelNotification, ChannelNotificationHeaders, ChannelPaymentState,
    ChannelQueryResult, ChannelRefundNotification, ChannelRefundResult, ChannelRefundState,
    PrepayParams, PrepayRequest, RefundRequest,
};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

/// 本地网关配置（全部来自环境变量，不入库、不入仓）。
///
/// L9：`secret` 是验签凭据，不得经 `Debug` 外泄，因此**不 derive `Debug`**。
#[derive(Clone)]
pub struct LocalGatewayConfig {
    /// 验签密钥（开发环境用固定假值，生产不装配本网关）。
    secret: String,
    /// 期望的商户号，回调一致性校验用。
    mchid: String,
    /// 期望的 AppID，回调一致性校验用。
    appid: String,
}

impl std::fmt::Debug for LocalGatewayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalGatewayConfig")
            .field("secret", &"<redacted>")
            .field("mchid", &self.mchid)
            .field("appid", &self.appid)
            .finish()
    }
}

impl LocalGatewayConfig {
    /// 构造配置。`secret` 为空即配置缺失，直接拒绝，避免「空密钥等于不验签」。
    pub fn new(
        secret: impl Into<String>,
        mchid: impl Into<String>,
        appid: impl Into<String>,
    ) -> Result<Self, AppError> {
        let secret = secret.into();
        if secret.trim().is_empty() {
            return Err(AppError::Internal("本地支付网关缺少验签密钥".to_owned()));
        }
        Ok(Self {
            secret,
            mchid: mchid.into(),
            appid: appid.into(),
        })
    }

    /// 测试与本地启动用的默认值：不是凭据，也不用于任何生产环境。
    #[must_use]
    pub fn development_default() -> Self {
        Self {
            secret: "local-dev-payment-secret".to_owned(),
            mchid: "LOCALMCHID".to_owned(),
            appid: "LOCALAPPID".to_owned(),
        }
    }
}

/// 本地支付网关。
///
/// L9：内部持有验签密钥，`Debug` 只透传配置的手写实现（密钥已脱敏）。
#[derive(Clone)]
pub struct LocalGateway {
    config: Arc<LocalGatewayConfig>,
}

impl std::fmt::Debug for LocalGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalGateway")
            .field("config", &self.config)
            .finish()
    }
}

impl LocalGateway {
    #[must_use]
    pub fn new(config: LocalGatewayConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }

    /// 回调签名：`sha256(secret|timestamp|nonce|body)` 的十六进制。
    fn sign(&self, timestamp: &str, nonce: &str, body: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.config.secret.as_bytes());
        hasher.update(b"|");
        hasher.update(timestamp.as_bytes());
        hasher.update(b"|");
        hasher.update(nonce.as_bytes());
        hasher.update(b"|");
        hasher.update(hex_encode(body).as_bytes());
        hex_encode(&hasher.finalize())
    }

    /// 供测试与本地脚本构造一条合法通知（生产不用）。
    #[must_use]
    pub fn sign_for_test(&self, timestamp: &str, nonce: &str, body: &[u8]) -> String {
        self.sign(timestamp, nonce, body)
    }
}

impl PaymentGateway for LocalGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "local"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        // 本地网关不依赖外部凭据：进程起来了就就绪。
        Ok(())
    }

    fn merchant(&self) -> (&str, &str) {
        (&self.config.mchid, &self.config.appid)
    }

    fn prepay<'a>(
        &'a self,
        request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        Box::pin(async move {
            if request.amount_cent <= 0 {
                return Err(AppError::Internal("发起支付金额必须大于零".to_owned()));
            }
            let timestamp = Utc::now().timestamp().to_string();
            let nonce = hex_encode(&Sha256::digest(
                format!("{}|{}", request.payment_no, timestamp).as_bytes(),
            ))[..16]
                .to_owned();
            let pay_sign = self.sign(&timestamp, &nonce, request.out_trade_no.as_bytes());
            Ok(PrepayParams {
                time_stamp: timestamp,
                nonce_str: nonce,
                package: format!("prepay_id={}", request.out_trade_no),
                sign_type: "RSA".to_owned(),
                pay_sign,
            })
        })
    }

    fn query<'a>(
        &'a self,
        _out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        Box::pin(async move {
            // 本地网关无渠道侧状态：一律回「仍未支付」。
            // 真实查单（P6 收敛 unknown → succeeded/failed）在 V4-B 接入后实现。
            Ok(ChannelQueryResult {
                state: ChannelPaymentState::Pending,
                transaction_id: None,
                amount_cent: None,
                paid_at: None,
            })
        })
    }

    fn refund<'a>(
        &'a self,
        request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            if request.amount_cent <= 0 {
                return Err(AppError::Internal("退款金额必须大于零".to_owned()));
            }
            Ok(ChannelRefundResult {
                state: ChannelRefundState::Processing,
                channel_refund_id: Some(format!("LOCAL-{}", request.out_refund_no)),
                fail_reason: None,
            })
        })
    }

    fn query_refund<'a>(
        &'a self,
        _out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            // 本地网关没有渠道侧退款状态：保持处理中，等待回调/人工确认。
            Ok(ChannelRefundResult {
                state: ChannelRefundState::Processing,
                channel_refund_id: None,
                fail_reason: None,
            })
        })
    }

    fn verify_refund_notification<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        Box::pin(async move {
            let (Some(timestamp), Some(nonce), Some(signature)) = (
                headers.timestamp.as_deref(),
                headers.nonce.as_deref(),
                headers.signature.as_deref(),
            ) else {
                return Err(AppError::AuthRequired);
            };
            if self.sign(timestamp, nonce, raw_body) != signature {
                return Err(AppError::AuthRequired);
            }
            let envelope: serde_json::Value = serde_json::from_slice(raw_body)
                .map_err(|err| AppError::Internal(format!("本地退款回调体不是合法 JSON：{err}")))?;
            let notification_key = envelope["id"]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Internal("本地退款回调体缺少 id".to_owned()))?;
            let ciphertext = envelope["resource"]["ciphertext"].as_str().ok_or_else(|| {
                AppError::Internal("本地退款回调体缺少 resource.ciphertext".to_owned())
            })?;
            let plain = hex_decode(ciphertext)
                .ok_or_else(|| AppError::Internal("本地退款回调密文不是合法十六进制".to_owned()))?;
            let resource: serde_json::Value = serde_json::from_slice(&plain).map_err(|err| {
                AppError::Internal(format!("本地退款回调密文不是合法 JSON：{err}"))
            })?;
            let out_refund_no = resource["out_refund_no"]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Internal("本地退款回调缺少 out_refund_no".to_owned()))?;
            let refund_status = resource["refund_status"].as_str().unwrap_or_default();
            let finished_at = resource["success_time"]
                .as_str()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map(|value| value.with_timezone(&Utc));
            Ok(ChannelRefundNotification {
                notification_key: notification_key.to_owned(),
                out_refund_no: out_refund_no.to_owned(),
                channel_refund_id: resource["refund_id"].as_str().map(str::to_owned),
                amount_cent: resource["amount_cent"].as_i64(),
                mchid: resource["mchid"].as_str().unwrap_or_default().to_owned(),
                appid: resource["appid"].as_str().unwrap_or_default().to_owned(),
                success: refund_status == "SUCCESS",
                failed: matches!(refund_status, "CLOSED" | "ABNORMAL"),
                finished_at,
                fail_reason: if matches!(refund_status, "CLOSED" | "ABNORMAL") {
                    Some(refund_status.to_owned())
                } else {
                    None
                },
            })
        })
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        Box::pin(async move {
            let (Some(timestamp), Some(nonce), Some(signature)) = (
                headers.timestamp.as_deref(),
                headers.nonce.as_deref(),
                headers.signature.as_deref(),
            ) else {
                // 缺头即验签失败：不解析业务，也不落任何结论。
                return Err(AppError::AuthRequired);
            };
            if self.sign(timestamp, nonce, raw_body) != signature {
                return Err(AppError::AuthRequired);
            }

            let envelope: serde_json::Value = serde_json::from_slice(raw_body)
                .map_err(|err| AppError::Internal(format!("本地回调体不是合法 JSON：{err}")))?;
            let notification_key = envelope["id"]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Internal("本地回调体缺少 id".to_owned()))?;
            let ciphertext = envelope["resource"]["ciphertext"].as_str().ok_or_else(|| {
                AppError::Internal("本地回调体缺少 resource.ciphertext".to_owned())
            })?;
            let plain = hex_decode(ciphertext)
                .ok_or_else(|| AppError::Internal("本地回调密文不是合法十六进制".to_owned()))?;
            let resource: serde_json::Value = serde_json::from_slice(&plain)
                .map_err(|err| AppError::Internal(format!("本地回调密文不是合法 JSON：{err}")))?;

            let out_trade_no = resource["out_trade_no"]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Internal("本地回调缺少 out_trade_no".to_owned()))?;
            let amount_cent = resource["amount_cent"]
                .as_i64()
                .ok_or_else(|| AppError::Internal("本地回调缺少 amount_cent".to_owned()))?;
            let paid_at = resource["paid_at"]
                .as_str()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map(|value| value.with_timezone(&Utc));

            Ok(ChannelNotification {
                notification_key: notification_key.to_owned(),
                out_trade_no: out_trade_no.to_owned(),
                transaction_id: resource["transaction_id"].as_str().map(str::to_owned),
                amount_cent,
                mchid: resource["mchid"].as_str().unwrap_or_default().to_owned(),
                appid: resource["appid"].as_str().unwrap_or_default().to_owned(),
                success: resource["trade_state"].as_str() == Some("SUCCESS"),
                paid_at,
            })
        })
    }
}

/// 未接入渠道时的占位网关：生产可启动，但发起支付一律 422（不谎称成功）。
#[derive(Debug, Clone, Copy, Default)]
pub struct DisabledGateway;

impl PaymentGateway for DisabledGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "disabled"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        // 422 短路口：用例层在建支付单之前就拿到「渠道未接入」。
        Err(AppError::PaymentChannelDisabled {
            payment_method: "online".to_owned(),
        })
    }

    fn merchant(&self) -> (&str, &str) {
        ("", "")
    }

    fn prepay<'a>(
        &'a self,
        _request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        Box::pin(async move {
            Err(AppError::PaymentChannelDisabled {
                payment_method: "online".to_owned(),
            })
        })
    }

    fn query<'a>(
        &'a self,
        _out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        Box::pin(async move {
            Ok(ChannelQueryResult {
                state: ChannelPaymentState::Pending,
                transaction_id: None,
                amount_cent: None,
                paid_at: None,
            })
        })
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        _headers: &'a ChannelNotificationHeaders,
        _raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        Box::pin(async move { Err(AppError::AuthRequired) })
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn hex_decode(raw: &str) -> Option<Vec<u8>> {
    if raw.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    let bytes = raw.as_bytes();
    for pair in bytes.chunks(2) {
        let text = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(text, 16).ok()?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway() -> LocalGateway {
        LocalGateway::new(LocalGatewayConfig::development_default())
    }

    fn body(key: &str, amount_cent: i64, state: &str) -> Vec<u8> {
        let inner = serde_json::json!({
            "out_trade_no": "B2BZF202612180001",
            "transaction_id": "4200000000001",
            "amount_cent": amount_cent,
            "mchid": "LOCALMCHID",
            "appid": "LOCALAPPID",
            "trade_state": state,
            "paid_at": "2026-12-18T02:00:00Z",
        });
        serde_json::json!({
            "id": key,
            "event_type": "TRANSACTION.SUCCESS",
            "resource": {
                "algorithm": "LOCAL_HEX_JSON",
                "ciphertext": hex_encode(inner.to_string().as_bytes()),
                "nonce": "abc",
                "associated_data": ""
            }
        })
        .to_string()
        .into_bytes()
    }

    fn headers(timestamp: &str, nonce: &str, signature: String) -> ChannelNotificationHeaders {
        ChannelNotificationHeaders {
            serial: Some("LOCAL".to_owned()),
            signature: Some(signature),
            timestamp: Some(timestamp.to_owned()),
            nonce: Some(nonce.to_owned()),
        }
    }

    #[tokio::test]
    async fn verification_accepts_signed_body_and_rejects_tampering() {
        let gateway = gateway();
        let raw = body("ntf-1", 52000, "SUCCESS");
        let signature = gateway.sign_for_test("1700000000", "nonce-1", &raw);

        let decoded = gateway
            .verify_and_decrypt(&headers("1700000000", "nonce-1", signature.clone()), &raw)
            .await
            .expect("验签通过");
        assert_eq!(decoded.notification_key, "ntf-1");
        assert_eq!(decoded.out_trade_no, "B2BZF202612180001");
        assert_eq!(decoded.amount_cent, 52000);
        assert!(decoded.success);
        assert_eq!(decoded.mchid, "LOCALMCHID");

        // 篡改金额：签名不再匹配 → 401，且不返回任何业务结论。
        let tampered = body("ntf-1", 51999, "SUCCESS");
        let err = gateway
            .verify_and_decrypt(&headers("1700000000", "nonce-1", signature), &tampered)
            .await
            .expect_err("篡改必须验签失败");
        assert_eq!(err.http_status(), 401);
    }

    #[tokio::test]
    async fn verification_requires_all_signature_headers() {
        let gateway = gateway();
        let raw = body("ntf-2", 100, "SUCCESS");
        let err = gateway
            .verify_and_decrypt(&ChannelNotificationHeaders::default(), &raw)
            .await
            .expect_err("缺头必须拒绝");
        assert_eq!(err.code(), "AUTH_REQUIRED");
    }

    #[tokio::test]
    async fn prepay_is_deterministic_in_shape_and_rejects_zero_amount() {
        let gateway = gateway();
        let request = PrepayRequest {
            payment_no: "ZF202612180001".to_owned(),
            out_trade_no: "B2BZF202612180001".to_owned(),
            amount_cent: 52000,
            description: "M2 订单".to_owned(),
            notify_url: None,
        };
        let params = gateway.prepay(&request).await.expect("下单");
        assert_eq!(params.sign_type, "RSA");
        assert_eq!(params.package, "prepay_id=B2BZF202612180001");
        assert!(!params.pay_sign.is_empty());

        let zero = PrepayRequest {
            amount_cent: 0,
            ..request
        };
        assert!(gateway.prepay(&zero).await.is_err());
    }

    #[tokio::test]
    async fn query_reports_pending_and_disabled_gateway_refuses_prepay() {
        let gateway = gateway();
        let result = gateway.query("B2BZF202612180001").await.expect("查单");
        assert_eq!(result.state, ChannelPaymentState::Pending);

        let disabled = DisabledGateway;
        let err = disabled
            .prepay(&PrepayRequest {
                payment_no: "ZF1".to_owned(),
                out_trade_no: "B2BZF1".to_owned(),
                amount_cent: 100,
                description: String::new(),
                notify_url: None,
            })
            .await
            .expect_err("未接入渠道必须拒绝发起支付");
        assert_eq!(err.code(), "PAYMENT_CHANNEL_DISABLED");
    }

    #[test]
    fn empty_secret_is_rejected() {
        assert!(LocalGatewayConfig::new("  ", "m", "a").is_err());
        assert!(LocalGatewayConfig::new("secret", "m", "a").is_ok());
    }

    #[test]
    fn debug_output_never_prints_the_secret() {
        let gateway = LocalGateway::new(
            LocalGatewayConfig::new("real-local-secret-value", "MCHID1", "APPID1")
                .expect("配置合法"),
        );

        let rendered = format!("{gateway:?}");
        assert!(
            !rendered.contains("real-local-secret-value"),
            "验签密钥不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
        assert!(rendered.contains("MCHID1"), "商户号可留：{rendered}");
    }
}
