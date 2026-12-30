//! 微信支付 APIv3 真实网关（V4-B，公钥模式）。
//!
//! 本文件只做三件事：**下单**（`/v3/pay/transactions/jsapi`）、**查单**
//! （`/v3/pay/transactions/out-trade-no/{no}`）、**回调验签与解密**。
//! 退款、账单下载、平台证书下载都不在这里（退款属 M4，见
//! `docs/V4-B-微信支付配置与回调检查清单.md` §3.2 第 9 项）。
//!
//! 三条硬约束：
//! 1. **凭据只从配置注入**：商户私钥、APIv3 密钥、平台公钥都从环境变量/只读挂载读取，
//!    本文件不写任何默认凭据，`Debug` 也不打印密钥（AGENTS.md R9）。
//! 2. **验签顺序固定**（缺头 → 序列号 → 时间窗 → 签名 → 解密），任一步失败一律
//!    `401 AUTH_REQUIRED`，**不解析业务字段**，避免「验签没通过但已经按明文入账」。
//! 3. **`unknown` 只表示「结果未知」**：网络超时、5xx、响应不可解析返回内部错误，
//!    由用例层置 `unknown`；渠道明确拒绝（4xx）返回 422 `PAYMENT_CHANNEL_DISABLED`，
//!    是「确定未支付」，不能被记成 `unknown`（P5 语义）。
//!
//! 测试不触网：`WechatHttpTransport` 可注入，单测用本地生成的一次性密钥对与
//! 手工构造的密文覆盖验签、时间窗、序列号、解密四类分支。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use b2b_core::ports::{BoxFuture, PaymentGateway};
use b2b_core::settings_config::PlatformKeyRuntime;
use b2b_core::{
    AppError, ChannelNotification, ChannelNotificationHeaders, ChannelPaymentState,
    ChannelQueryResult, ChannelRefundNotification, ChannelRefundResult, ChannelRefundState, Clock,
    FieldError, PrepayParams, PrepayRequest, RefundRequest,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use ring::aead;
use ring::rand::{SecureRandom, SystemRandom};
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs1v15::{Signature, SigningKey, VerifyingKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::signature::{SignatureEncoding, Signer, Verifier};
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::Sha256;
use tracing::warn;

/// 回调时间窗（秒）：微信支付官方要求 ≤ 5 分钟，超出按重放拒绝。
pub const CALLBACK_TIME_WINDOW_SECS: i64 = 300;

/// 微信支付 APIv3 生产域名（`PAYMENT_API_BASE` 只在非生产允许覆盖）。
pub const DEFAULT_API_BASE: &str = "https://api.mch.weixin.qq.com";

/// 微信支付网关配置（凭据只从环境注入，`Debug` 脱敏）。
#[derive(Clone)]
pub struct WechatpayConfig {
    /// 商户号。
    pub mchid: String,
    /// 小程序 AppID（与 B2C 商城共用，ADR-004 K4）。
    pub appid: String,
    /// 商户 API 证书序列号（`Authorization` 头里的 `serial_no`）。
    pub serial_no: String,
    /// 商户 API 私钥 PEM 路径（只读挂载）。
    pub private_key_path: PathBuf,
    /// APIv3 密钥（32 字节，回调解密用）。
    pub apiv3_key: String,
    /// 微信支付公钥 ID（`PUB_KEY_ID_...`，校验 `Wechatpay-Serial`）。
    pub platform_public_key_id: String,
    /// 微信支付公钥 PEM 路径（公钥模式，不落平台证书）。
    pub platform_public_key_path: PathBuf,
    /// API 基地址，生产恒为 [`DEFAULT_API_BASE`]。
    pub api_base: String,
    /// 回调时间窗（秒），默认 [`CALLBACK_TIME_WINDOW_SECS`]。
    pub callback_time_window_secs: i64,
}

impl std::fmt::Debug for WechatpayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WechatpayConfig")
            .field("mchid", &self.mchid)
            .field("appid", &self.appid)
            .field("serial_no", &self.serial_no)
            .field("private_key_path", &"<redacted>")
            .field("apiv3_key", &"<redacted>")
            .field("platform_public_key_id", &self.platform_public_key_id)
            .field("platform_public_key_path", &self.platform_public_key_path)
            .field("api_base", &self.api_base)
            .field("callback_time_window_secs", &self.callback_time_window_secs)
            .finish()
    }
}

impl WechatpayConfig {
    /// 配置自检：缺项或密钥长度不对直接失败，避免「空凭据等于不验签」。
    pub fn validate(&self) -> Result<(), AppError> {
        let required = [
            ("PAYMENT_MCH_ID", self.mchid.as_str()),
            ("PAYMENT_APP_ID", self.appid.as_str()),
            ("PAYMENT_MCH_SERIAL_NO", self.serial_no.as_str()),
            ("PAYMENT_APIV3_KEY", self.apiv3_key.as_str()),
            (
                "PAYMENT_PLATFORM_PUBLIC_KEY_ID",
                self.platform_public_key_id.as_str(),
            ),
            ("PAYMENT_API_BASE", self.api_base.as_str()),
        ];
        for (name, value) in required {
            if value.trim().is_empty() {
                return Err(AppError::Internal(format!("微信支付配置缺少 {name}")));
            }
        }
        if self.private_key_path.as_os_str().is_empty() {
            return Err(AppError::Internal(
                "微信支付配置缺少 PAYMENT_PRIVATE_KEY_PATH".to_owned(),
            ));
        }
        if self.platform_public_key_path.as_os_str().is_empty() {
            return Err(AppError::Internal(
                "微信支付配置缺少 PAYMENT_PLATFORM_PUBLIC_KEY_PATH".to_owned(),
            ));
        }
        if self.apiv3_key.len() != 32 {
            return Err(AppError::Internal(format!(
                "PAYMENT_APIV3_KEY 必须是 32 字节，收到 {} 字节",
                self.apiv3_key.len()
            )));
        }
        if self.callback_time_window_secs <= 0 {
            return Err(AppError::Internal(
                "微信支付回调时间窗必须大于零".to_owned(),
            ));
        }
        Ok(())
    }
}

/// 渠道 HTTP 请求（`adapters` 内部结构，不对外暴露）。
#[derive(Clone)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// C2：手写 Debug 不含 url / headers / body（避免 query 凭据、Authorization 签名头与请求体泄露）。
impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .finish()
    }
}

/// 渠道 HTTP 响应。
#[derive(Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// C2：手写 Debug 不含 body（上游报文可能回显参数或错误详情）。
impl std::fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .finish()
    }
}

/// 渠道 HTTP 传输端口。
///
/// 抽出来是为了让单测在**不触网**的前提下覆盖签名、报文与错误分类：
/// 生产实现是 [`ReqwestTransport`]，测试实现是内存里的假服务。
pub trait WechatHttpTransport: Send + Sync + std::fmt::Debug {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, AppError>>;
}

/// 生产传输实现（rustls，不依赖系统证书库）。
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new() -> Result<Self, AppError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("b2b-mall/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|err| {
                let err = err.without_url();
                AppError::Internal(format!("支付 HTTP 客户端初始化失败：{err}"))
            })?;
        Ok(Self { client })
    }
}

impl WechatHttpTransport for ReqwestTransport {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, AppError>> {
        Box::pin(async move {
            let method = reqwest::Method::from_bytes(request.method.as_bytes())
                .map_err(|err| AppError::Internal(format!("非法 HTTP 方法：{err}")))?;
            let mut builder = self.client.request(method, &request.url);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            let response = builder.send().await.map_err(|err| {
                // 只保留传输层原因（超时/连接/证书），without_url 去除 URL query，也不含请求头与凭据。
                let err = err.without_url();
                AppError::Internal(format!("微信支付请求未得到确定结果：{err}"))
            })?;
            let status = response.status().as_u16();
            let body = response.text().await.map_err(|err| {
                let err = err.without_url();
                AppError::Internal(format!("微信支付响应读取失败：{err}"))
            })?;
            Ok(HttpResponse { status, body })
        })
    }
}

/// 微信支付网关。
pub struct WechatGateway {
    config: Arc<WechatpayConfig>,
    private_key: RsaPrivateKey,
    platform_public_key: Option<RsaPublicKey>,
    transport: Arc<dyn WechatHttpTransport>,
    clock: Arc<dyn Clock>,
    /// 配置中心快照 lease 模式运行时（`Some` 时回调走双时间窗选 key、previous APIv3 双解与新错误码）。
    lease_runtime: Option<Arc<LeaseRuntime>>,
}

struct LeaseRuntime {
    platform_keys: Vec<LeasePlatformKey>,
    apiv3_previous_key: Option<String>,
    apiv3_previous_expires_at: Option<DateTime<Utc>>,
}

struct LeasePlatformKey {
    key_id: String,
    public_key: RsaPublicKey,
    not_before: DateTime<Utc>,
    retired_after: DateTime<Utc>,
    status: String,
}

impl std::fmt::Debug for WechatGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 不打印私钥/公钥/APIv3 密钥。
        f.debug_struct("WechatGateway")
            .field("mchid", &self.config.mchid)
            .field("adapter", &"wechat")
            .finish()
    }
}

impl WechatGateway {
    /// 组装网关：校验配置并加载 PEM。任何一步失败都在**启动期**暴露，不留到首笔支付。
    pub fn new(
        config: WechatpayConfig,
        transport: Arc<dyn WechatHttpTransport>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, AppError> {
        config.validate()?;
        let private_key = load_private_key(&config.private_key_path)?;
        let platform_public_key = load_public_key(&config.platform_public_key_path)?;
        Ok(Self {
            config: Arc::new(config),
            private_key,
            platform_public_key: Some(platform_public_key),
            transport,
            clock,
            lease_runtime: None,
        })
    }

    /// 以内存 PEM 与配置快照 lease 平台公钥集合构造网关（不落盘、不读文件路径）。
    ///
    /// `config` 中 `mchid = lease.mch_id`、`appid = lease.effective_appid`、
    /// `serial_no = lease.mch_serial_no`（商户证书序列号，只用于请求 `Authorization`，
    /// 与回调头 `Wechatpay-Serial` 的平台公钥 `key_id` 不同）、`apiv3_key` 为 32 字节当前 APIv3 密钥。
    /// 回调头 `Wechatpay-Serial` 按平台公钥 `key_id` 在 `platform_keys` 内做双时间窗选 key。
    pub fn from_lease_pem(
        mut config: WechatpayConfig,
        private_key_pem: &str,
        platform_keys: &[PlatformKeyRuntime],
        apiv3_previous_key: Option<String>,
        transport: Arc<dyn WechatHttpTransport>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, AppError> {
        let mut missing = Vec::new();
        for (field, value) in [
            ("mch_id", config.mchid.as_str()),
            ("effective_appid", config.appid.as_str()),
            ("mch_serial_no", config.serial_no.as_str()),
            ("api_base", config.api_base.as_str()),
        ] {
            if value.trim().is_empty() {
                missing.push(FieldError::new(field, "missing"));
            }
        }
        if !missing.is_empty() {
            return Err(AppError::PaymentConfigIncomplete { details: missing });
        }
        if config.apiv3_key.len() != 32 {
            return Err(AppError::PaymentConfigIncomplete {
                details: vec![FieldError::new("apiv3_key", "undecryptable")],
            });
        }
        if let Some(prev) = apiv3_previous_key.as_deref() {
            if prev.len() != 32 {
                return Err(AppError::PaymentConfigIncomplete {
                    details: vec![FieldError::new("apiv3_previous_key", "undecryptable")],
                });
            }
        }

        let private_key = load_private_key_from_pem(private_key_pem)?;
        let mut parsed_keys = Vec::with_capacity(platform_keys.len());
        for pk in platform_keys {
            // R3.4.2：平台公钥仅允许 SPKI（BEGIN PUBLIC KEY）且 RSA >= 2048。
            let public_key =
                RsaPublicKey::from_public_key_pem(&pk.public_key_pem).map_err(|_| {
                    AppError::PlatformKeyInvalid {
                        details: vec![FieldError::new("public_key_pem", "invalid_pem")],
                    }
                })?;
            if public_key.size() < 256 {
                return Err(AppError::PlatformKeyInvalid {
                    details: vec![FieldError::new("public_key_pem", "key_too_short")],
                });
            }
            parsed_keys.push(LeasePlatformKey {
                key_id: pk.key_id.clone(),
                public_key,
                not_before: pk.not_before,
                retired_after: pk.retired_after,
                status: pk.status.clone(),
            });
        }

        let platform_public_key = parsed_keys
            .iter()
            .find(|k| k.status == "active")
            .or_else(|| parsed_keys.first())
            .map(|k| k.public_key.clone());
        if config.callback_time_window_secs <= 0 {
            config.callback_time_window_secs = CALLBACK_TIME_WINDOW_SECS;
        }

        Ok(Self {
            config: Arc::new(config),
            private_key,
            platform_public_key,
            transport,
            clock,
            lease_runtime: Some(Arc::new(LeaseRuntime {
                platform_keys: parsed_keys,
                apiv3_previous_key,
                apiv3_previous_expires_at: None,
            })),
        })
    }

    /// 设置 previous APIv3 密钥到期时刻（来自快照 lease；`None` 表示未设置或已清理到期字段）。
    pub fn set_apiv3_previous_expires_at(&mut self, expires_at: Option<DateTime<Utc>>) {
        if let Some(runtime) = self.lease_runtime.as_mut().and_then(Arc::get_mut) {
            runtime.apiv3_previous_expires_at = expires_at;
        }
    }

    /// lease 模式 AES-256-GCM 解密：先当前 APIv3，认证失败且存在 previous 时再试一次；都失败 → 400。
    fn decrypt_lease(
        &self,
        ciphertext: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, AppError> {
        if nonce.len() != 12 {
            return Err(AppError::CallbackPayloadInvalid);
        }
        let try_key = |key_bytes: &[u8]| -> Option<Vec<u8>> {
            let unbound = aead::UnboundKey::new(&aead::AES_256_GCM, key_bytes).ok()?;
            let key = aead::LessSafeKey::new(unbound);
            let nonce = aead::Nonce::try_assume_unique_for_key(nonce).ok()?;
            let mut in_out = ciphertext.to_vec();
            key.open_in_place(nonce, aead::Aad::from(aad), &mut in_out)
                .ok()
                .map(|plain| plain.to_vec())
        };

        if let Some(plain) = try_key(self.config.apiv3_key.as_bytes()) {
            return Ok(plain);
        }
        // B5：previous APIv3 仅在 now < expires_at 时可解；到期（含仅推进时钟、未递增 version）立即忽略。
        let previous_usable = self.lease_runtime.as_ref().is_none_or(|lease| {
            lease
                .apiv3_previous_expires_at
                .is_none_or(|exp| self.clock.now() < exp)
        });
        if previous_usable {
            if let Some(prev) = self
                .lease_runtime
                .as_ref()
                .and_then(|lease| lease.apiv3_previous_key.as_deref())
            {
                if let Some(plain) = try_key(prev.as_bytes()) {
                    return Ok(plain);
                }
            }
        }
        warn!("微信回调解密失败：当前与 previous APIv3 密钥均无法解密");
        Err(AppError::CallbackPayloadInvalid)
    }

    /// lease 模式公共回调链路：双时间窗选 key 验签 → 解密（含 previous 回退）→ 身份一致性。
    ///
    /// 返回 `(notification_key, event_type, decrypted_resource_json)`。
    fn verify_lease_envelope(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
        require_appid: bool,
    ) -> Result<(String, String, Value), AppError> {
        let lease = self
            .lease_runtime
            .as_ref()
            .ok_or(AppError::CallbackSignatureInvalid)?;

        let (Some(serial), Some(signature), Some(timestamp), Some(nonce)) = (
            headers.serial.as_deref(),
            headers.signature.as_deref(),
            headers.timestamp.as_deref(),
            headers.nonce.as_deref(),
        ) else {
            return Err(AppError::CallbackSignatureInvalid);
        };
        if serial.is_empty() || signature.is_empty() || timestamp.is_empty() || nonce.is_empty() {
            return Err(AppError::CallbackSignatureInvalid);
        }

        let Ok(sent_at) = timestamp.parse::<i64>() else {
            return Err(AppError::CallbackSignatureInvalid);
        };
        let now_ts = self.clock.now().timestamp();
        if sent_at.abs_diff(now_ts) > CALLBACK_TIME_WINDOW_SECS as u64 {
            warn!(sent_at, "lease 回调时间戳超出 300s 容差");
            return Err(AppError::CallbackSignatureInvalid);
        }

        // R3.4.3 双条件：仅匹配回调头 Wechatpay-Serial 的 key_id，绝不回退尝试其它 key 的公钥。
        let Some(candidate) = lease.platform_keys.iter().find(|k| {
            k.key_id == serial
                && k.status == "active"
                && k.not_before.timestamp() <= sent_at
                && sent_at < k.retired_after.timestamp()
        }) else {
            warn!(serial, "lease 回调平台公钥 key_id 未命中或不在有效窗口");
            return Err(AppError::CallbackSignatureInvalid);
        };

        let body = std::str::from_utf8(raw_body).map_err(|_| AppError::CallbackSignatureInvalid)?;
        let message = format!("{timestamp}\n{nonce}\n{body}\n");
        let raw_signature = BASE64
            .decode(signature)
            .map_err(|_| AppError::CallbackSignatureInvalid)?;
        let signature = Signature::try_from(raw_signature.as_slice())
            .map_err(|_| AppError::CallbackSignatureInvalid)?;
        let verifying_key = VerifyingKey::<Sha256>::new(candidate.public_key.clone());
        verifying_key
            .verify(message.as_bytes(), &signature)
            .map_err(|_| AppError::CallbackSignatureInvalid)?;

        let envelope: Value =
            serde_json::from_str(body).map_err(|_| AppError::CallbackPayloadInvalid)?;
        let resource = &envelope["resource"];
        if resource["algorithm"].as_str() != Some("AEAD_AES_256_GCM") {
            return Err(AppError::CallbackPayloadInvalid);
        }
        let ciphertext = BASE64
            .decode(resource["ciphertext"].as_str().unwrap_or_default())
            .map_err(|_| AppError::CallbackPayloadInvalid)?;
        let resource_nonce = resource["nonce"].as_str().unwrap_or_default();
        let associated_data = resource["associated_data"].as_str().unwrap_or_default();
        let plain = self.decrypt_lease(
            &ciphertext,
            resource_nonce.as_bytes(),
            associated_data.as_bytes(),
        )?;
        let transaction: Value =
            serde_json::from_slice(&plain).map_err(|_| AppError::CallbackPayloadInvalid)?;

        // 身份一致性：支付强校验 mchid + appid；退款按 B3 裁定强校验 mchid，仅报文含 appid 时比对。
        let mchid = transaction["mchid"].as_str().unwrap_or_default();
        if mchid != self.config.mchid {
            warn!("微信回调 mchid 与当前 lease 不一致");
            return Err(AppError::CallbackIdentityMismatch);
        }
        let appid_present = transaction.get("appid").is_some_and(|v| !v.is_null());
        if require_appid || appid_present {
            let appid = transaction["appid"].as_str().unwrap_or_default();
            if appid != self.config.appid {
                warn!("微信回调 appid 与当前 lease 不一致");
                return Err(AppError::CallbackIdentityMismatch);
            }
        }

        let notification_key = envelope["id"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or(AppError::CallbackPayloadInvalid)?;
        let event_type = envelope["event_type"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        Ok((notification_key.to_owned(), event_type, transaction))
    }

    fn verify_lease_payment(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<ChannelNotification, AppError> {
        let (notification_key, event_type, transaction) =
            self.verify_lease_envelope(headers, raw_body, true)?;
        let out_trade_no = transaction["out_trade_no"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or(AppError::CallbackPayloadInvalid)?;
        let amount_cent = transaction["amount"]["total"]
            .as_i64()
            .ok_or(AppError::CallbackPayloadInvalid)?;

        Ok(ChannelNotification {
            notification_key,
            out_trade_no: out_trade_no.to_owned(),
            transaction_id: transaction["transaction_id"].as_str().map(str::to_owned),
            amount_cent,
            mchid: transaction["mchid"].as_str().unwrap_or_default().to_owned(),
            appid: transaction["appid"].as_str().unwrap_or_default().to_owned(),
            success: event_type == "TRANSACTION.SUCCESS"
                && transaction["trade_state"].as_str() == Some("SUCCESS"),
            paid_at: parse_rfc3339(transaction["success_time"].as_str()),
        })
    }

    fn verify_lease_refund(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<ChannelRefundNotification, AppError> {
        let (notification_key, _event_type, transaction) =
            self.verify_lease_envelope(headers, raw_body, false)?;
        let out_refund_no = transaction["out_refund_no"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or(AppError::CallbackPayloadInvalid)?;
        let refund_status = transaction["refund_status"].as_str().unwrap_or_default();
        Ok(ChannelRefundNotification {
            notification_key,
            out_refund_no: out_refund_no.to_owned(),
            channel_refund_id: transaction["refund_id"].as_str().map(str::to_owned),
            amount_cent: transaction["amount"]["refund"]
                .as_i64()
                .or_else(|| transaction["amount_cent"].as_i64()),
            mchid: transaction["mchid"].as_str().unwrap_or_default().to_owned(),
            appid: transaction["appid"].as_str().unwrap_or_default().to_owned(),
            success: refund_status == "SUCCESS",
            failed: matches!(refund_status, "CLOSED" | "ABNORMAL"),
            finished_at: parse_rfc3339(transaction["success_time"].as_str()),
            fail_reason: if matches!(refund_status, "CLOSED" | "ABNORMAL") {
                Some(refund_status.to_owned())
            } else {
                None
            },
        })
    }

    /// 商户私钥签名（`WECHATPAY2-SHA256-RSA2048`，PKCS#1 v1.5 + SHA-256）。
    fn sign(&self, message: &str) -> Result<String, AppError> {
        let key = SigningKey::<Sha256>::new(self.private_key.clone());
        let signature = key
            .try_sign(message.as_bytes())
            .map_err(|err| AppError::Internal(format!("微信支付请求签名失败：{err}")))?;
        Ok(BASE64.encode(signature.to_bytes()))
    }

    /// 构造 `Authorization` 头。
    fn authorization(
        &self,
        method: &str,
        path_with_query: &str,
        body: &str,
    ) -> Result<String, AppError> {
        let timestamp = self.clock.now().timestamp().to_string();
        let nonce = random_hex(16)?;
        let message = format!("{method}\n{path_with_query}\n{timestamp}\n{nonce}\n{body}\n");
        let signature = self.sign(&message)?;
        Ok(format!(
            "WECHATPAY2-SHA256-RSA2048 mchid=\"{}\",nonce_str=\"{}\",signature=\"{}\",timestamp=\"{}\",serial_no=\"{}\"",
            self.config.mchid, nonce, signature, timestamp, self.config.serial_no
        ))
    }

    /// 发一次渠道请求（自动带签名头）。
    async fn call(
        &self,
        method: &'static str,
        path_with_query: &str,
        body: Option<String>,
    ) -> Result<HttpResponse, AppError> {
        let body_text = body.clone().unwrap_or_default();
        let authorization = self.authorization(method, path_with_query, &body_text)?;
        let mut headers = vec![
            ("Authorization".to_owned(), authorization),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        if body.is_some() {
            headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
        }
        let url = format!(
            "{}{}",
            self.config.api_base.trim_end_matches('/'),
            path_with_query
        );
        self.transport
            .send(HttpRequest {
                method,
                url,
                headers,
                body,
            })
            .await
    }

    /// 小程序调起参数：`paySign` 的签名串是 `appid\ntimeStamp\nnonceStr\npackage\n`。
    fn jsapi_params(&self, prepay_id: &str) -> Result<PrepayParams, AppError> {
        let time_stamp = self.clock.now().timestamp().to_string();
        let nonce_str = random_hex(16)?;
        let package = format!("prepay_id={prepay_id}");
        let message = format!(
            "{}\n{}\n{}\n{}\n",
            self.config.appid, time_stamp, nonce_str, package
        );
        Ok(PrepayParams {
            pay_sign: self.sign(&message)?,
            time_stamp,
            nonce_str,
            package,
            sign_type: "RSA".to_owned(),
        })
    }

    /// 查单结果映射（`trade_state` → 端口状态）。
    fn map_query(&self, response: &HttpResponse) -> Result<ChannelQueryResult, AppError> {
        let value: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
        match response.status {
            200 => {
                let state = match value["trade_state"].as_str().unwrap_or_default() {
                    // `REFUND` 表示曾经支付成功、当前已退款：支付事实成立。
                    "SUCCESS" | "REFUND" => ChannelPaymentState::Success,
                    "NOTPAY" | "USERPAYING" => ChannelPaymentState::Pending,
                    "CLOSED" | "REVOKED" => ChannelPaymentState::Closed,
                    // 明确失败：不是「结果未知」，不能记 `unknown`。
                    "PAYERROR" => ChannelPaymentState::Failed,
                    other => {
                        return Err(AppError::Internal(format!(
                            "微信查单返回未知 trade_state：{other}"
                        )));
                    }
                };
                Ok(ChannelQueryResult {
                    state,
                    transaction_id: value["transaction_id"].as_str().map(str::to_owned),
                    amount_cent: value["amount"]["total"].as_i64(),
                    paid_at: parse_rfc3339(value["success_time"].as_str()),
                })
            }
            // 渠道还没有这笔单：按「仍未支付」处理，不伪造成功。
            404 if value["code"].as_str() == Some("ORDER_NOT_EXIST") => Ok(ChannelQueryResult {
                state: ChannelPaymentState::Pending,
                transaction_id: None,
                amount_cent: None,
                paid_at: None,
            }),
            status => Err(AppError::Internal(format!(
                "微信查单返回 {status}（code={}）",
                wechat_code(&response.body)
            ))),
        }
    }

    /// AEAD_AES_256_GCM 解密（微信回执 `resource`）。
    fn decrypt(&self, ciphertext: &[u8], nonce: &[u8], aad: &[u8]) -> Result<Vec<u8>, AppError> {
        if nonce.len() != 12 {
            return Err(AppError::Internal(format!(
                "微信回调 resource.nonce 必须是 12 字节，收到 {} 字节",
                nonce.len()
            )));
        }
        let unbound = aead::UnboundKey::new(&aead::AES_256_GCM, self.config.apiv3_key.as_bytes())
            .map_err(|_| AppError::Internal("APIv3 密钥长度非法".to_owned()))?;
        let key = aead::LessSafeKey::new(unbound);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce)
            .map_err(|_| AppError::Internal("微信回调 nonce 非法".to_owned()))?;
        let mut in_out = ciphertext.to_vec();
        let plain = key
            .open_in_place(nonce, aead::Aad::from(aad), &mut in_out)
            // 验签通过却解不开，只可能是 APIv3 密钥不匹配：按「不可信通知」拒绝。
            .map_err(|_| {
                warn!("微信回调解密失败：APIv3 密钥与商户平台不一致");
                AppError::AuthRequired
            })?;
        Ok(plain.to_vec())
    }

    /// 把已验签的信封解成业务事实。
    fn decode_notification(&self, envelope: &Value) -> Result<ChannelNotification, AppError> {
        let notification_key = envelope["id"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| AppError::Internal("微信回调缺少 id".to_owned()))?;
        let event_type = envelope["event_type"].as_str().unwrap_or_default();
        let resource = &envelope["resource"];
        if resource["algorithm"].as_str() != Some("AEAD_AES_256_GCM") {
            return Err(AppError::Internal(format!(
                "微信回调加密算法不支持：{}",
                resource["algorithm"].as_str().unwrap_or("-")
            )));
        }
        let ciphertext = BASE64
            .decode(resource["ciphertext"].as_str().unwrap_or_default())
            .map_err(|_| AppError::Internal("微信回调 ciphertext 不是合法 base64".to_owned()))?;
        let resource_nonce = resource["nonce"].as_str().unwrap_or_default();
        let associated_data = resource["associated_data"].as_str().unwrap_or_default();
        let plain = self.decrypt(
            &ciphertext,
            resource_nonce.as_bytes(),
            associated_data.as_bytes(),
        )?;
        let transaction: Value = serde_json::from_slice(&plain)
            .map_err(|err| AppError::Internal(format!("微信回调明文不是合法 JSON：{err}")))?;

        let out_trade_no = transaction["out_trade_no"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| AppError::Internal("微信回调缺少 out_trade_no".to_owned()))?;
        let amount_cent = transaction["amount"]["total"]
            .as_i64()
            .ok_or_else(|| AppError::Internal("微信回调缺少 amount.total".to_owned()))?;

        Ok(ChannelNotification {
            notification_key: notification_key.to_owned(),
            out_trade_no: out_trade_no.to_owned(),
            transaction_id: transaction["transaction_id"].as_str().map(str::to_owned),
            amount_cent,
            mchid: transaction["mchid"].as_str().unwrap_or_default().to_owned(),
            appid: transaction["appid"].as_str().unwrap_or_default().to_owned(),
            // 退款通知（`REFUND.*`）不算「支付成功」，属 M4；这里只登记不入账。
            success: event_type == "TRANSACTION.SUCCESS"
                && transaction["trade_state"].as_str() == Some("SUCCESS"),
            paid_at: parse_rfc3339(transaction["success_time"].as_str()),
        })
    }
}

impl PaymentGateway for WechatGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "wechat"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        // 构造期已校验配置并加载密钥；能拿到实例就是就绪。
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
            // 回调地址是下单参数：缺了它微信会拒单，必须先于请求失败。
            let notify_url = request
                .notify_url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    AppError::Internal("微信下单缺少 notify_url（PAYMENT_NOTIFY_URL）".to_owned())
                })?;

            let body = json!({
                "appid": self.config.appid,
                "mchid": self.config.mchid,
                "description": truncate_chars(&request.description, 127),
                "out_trade_no": request.out_trade_no,
                "notify_url": notify_url,
                "amount": { "total": request.amount_cent, "currency": "CNY" },
            })
            .to_string();

            let response = self
                .call("POST", "/v3/pay/transactions/jsapi", Some(body))
                .await?;

            match response.status {
                200 => {
                    let value: Value = serde_json::from_str(&response.body).map_err(|err| {
                        AppError::Internal(format!("微信下单响应不是合法 JSON：{err}"))
                    })?;
                    let prepay_id = value["prepay_id"]
                        .as_str()
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            // 2xx 但没有 prepay_id：结果不可解释，按未知处理，不谎报成功。
                            AppError::Internal("微信下单响应缺少 prepay_id".to_owned())
                        })?;
                    self.jsapi_params(prepay_id)
                }
                // 4xx 是渠道**明确拒绝**（参数/商户号/AppID/证书类），确定未支付。
                400..=499 => {
                    let code = wechat_code(&response.body);
                    warn!(
                        status = response.status,
                        code = %code,
                        payment_no = %request.payment_no,
                        "微信下单被明确拒绝"
                    );
                    // `ORDERPAID` 不是拒绝，而是「这笔单其实已经付过了」：
                    // 结论未知（本地没拿到 prepay_id），交给查单/回调收敛，不能记 failed。
                    if code == "ORDERPAID" {
                        return Err(AppError::Internal(
                            "微信下单返回 ORDERPAID：该单已支付，待查单/回调收敛".to_owned(),
                        ));
                    }
                    // 与「未接入渠道」分开的错误码；只带渠道类别，不回显渠道原始报文/错误码。
                    Err(AppError::PaymentChannelRejected {
                        channel: "wechat".to_owned(),
                    })
                }
                // 5xx：渠道侧异常，结果不确定 → 用例层置 `unknown`。
                status => Err(AppError::Internal(format!(
                    "微信下单返回 {status}（code={}）",
                    wechat_code(&response.body)
                ))),
            }
        })
    }

    fn query<'a>(
        &'a self,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        Box::pin(async move {
            let path = format!(
                "/v3/pay/transactions/out-trade-no/{}?mchid={}",
                percent_encode(out_trade_no),
                percent_encode(&self.config.mchid)
            );
            let response = self.call("GET", &path, None).await?;
            self.map_query(&response)
        })
    }

    fn refund<'a>(
        &'a self,
        request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            if request.amount_cent <= 0 || request.total_cent < request.amount_cent {
                return Err(AppError::Internal("微信退款金额非法".to_owned()));
            }
            let notify_url = request
                .notify_url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    AppError::Internal(
                        "微信退款缺少 notify_url（PAYMENT_REFUND_NOTIFY_URL）".to_owned(),
                    )
                })?;
            let mut body = json!({
                "out_refund_no": request.out_refund_no,
                "reason": truncate_chars(&request.reason, 80),
                "notify_url": notify_url,
                "amount": {
                    "refund": request.amount_cent,
                    "total": request.total_cent,
                    "currency": "CNY",
                },
            });
            if let Some(transaction_id) = request.transaction_id.as_deref() {
                body["transaction_id"] = json!(transaction_id);
            } else if let Some(out_trade_no) = request.out_trade_no.as_deref() {
                body["out_trade_no"] = json!(out_trade_no);
            } else {
                return Err(AppError::Internal(
                    "微信退款缺少原支付单号与渠道交易号".to_owned(),
                ));
            }
            let response = self
                .call(
                    "POST",
                    "/v3/refund/domestic/refunds",
                    Some(body.to_string()),
                )
                .await?;
            match response.status {
                200 => Ok(map_refund_state(&response.body)),
                400..=499 => Err(AppError::PaymentChannelRejected {
                    channel: "wechat".to_owned(),
                }),
                status => Err(AppError::Internal(format!(
                    "微信退款返回 {status}（code={}）",
                    wechat_code(&response.body)
                ))),
            }
        })
    }

    fn query_refund<'a>(
        &'a self,
        out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            let path = format!(
                "/v3/refund/domestic/refunds/{}",
                percent_encode(out_refund_no)
            );
            let response = self.call("GET", &path, None).await?;
            match response.status {
                200 => Ok(map_refund_state(&response.body)),
                404 => Ok(ChannelRefundResult {
                    state: ChannelRefundState::Unknown,
                    channel_refund_id: None,
                    fail_reason: None,
                }),
                status => Err(AppError::Internal(format!(
                    "微信退款查询返回 {status}（code={}）",
                    wechat_code(&response.body)
                ))),
            }
        })
    }

    fn verify_refund_notification<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        Box::pin(async move {
            if self.lease_runtime.is_some() {
                return self.verify_lease_refund(headers, raw_body);
            }
            let (Some(serial), Some(signature), Some(timestamp), Some(nonce)) = (
                headers.serial.as_deref(),
                headers.signature.as_deref(),
                headers.timestamp.as_deref(),
                headers.nonce.as_deref(),
            ) else {
                return Err(AppError::AuthRequired);
            };
            if serial.is_empty() || signature.is_empty() || timestamp.is_empty() || nonce.is_empty()
            {
                return Err(AppError::AuthRequired);
            }
            if serial != self.config.platform_public_key_id {
                return Err(AppError::AuthRequired);
            }
            let Ok(sent_at) = timestamp.parse::<i64>() else {
                return Err(AppError::AuthRequired);
            };
            let skew = self.clock.now().timestamp().saturating_sub(sent_at).abs();
            if skew > self.config.callback_time_window_secs {
                return Err(AppError::AuthRequired);
            }
            let body = std::str::from_utf8(raw_body).map_err(|_| AppError::AuthRequired)?;
            let message = format!("{timestamp}\n{nonce}\n{body}\n");
            let raw_signature = BASE64
                .decode(signature)
                .map_err(|_| AppError::AuthRequired)?;
            let signature = Signature::try_from(raw_signature.as_slice())
                .map_err(|_| AppError::AuthRequired)?;
            let key = VerifyingKey::<Sha256>::new(
                self.platform_public_key
                    .clone()
                    .ok_or(AppError::AuthRequired)?,
            );
            key.verify(message.as_bytes(), &signature)
                .map_err(|_| AppError::AuthRequired)?;
            let envelope: Value = serde_json::from_str(body)
                .map_err(|err| AppError::Internal(format!("微信退款回调不是合法 JSON：{err}")))?;
            let notification_key = envelope["id"]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Internal("微信退款回调缺少 id".to_owned()))?;
            let resource = &envelope["resource"];
            if resource["algorithm"].as_str() != Some("AEAD_AES_256_GCM") {
                return Err(AppError::Internal(format!(
                    "微信退款回调加密算法不支持：{}",
                    resource["algorithm"].as_str().unwrap_or("-")
                )));
            }
            let ciphertext = BASE64
                .decode(resource["ciphertext"].as_str().unwrap_or_default())
                .map_err(|_| {
                    AppError::Internal("微信退款回调 ciphertext 不是合法 base64".to_owned())
                })?;
            let resource_nonce = resource["nonce"].as_str().unwrap_or_default();
            let associated_data = resource["associated_data"].as_str().unwrap_or_default();
            let plain = self.decrypt(
                &ciphertext,
                resource_nonce.as_bytes(),
                associated_data.as_bytes(),
            )?;
            let transaction: Value = serde_json::from_slice(&plain).map_err(|err| {
                AppError::Internal(format!("微信退款回调明文不是合法 JSON：{err}"))
            })?;
            let out_refund_no = transaction["out_refund_no"]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Internal("微信退款回调缺少 out_refund_no".to_owned()))?;
            let refund_status = transaction["refund_status"].as_str().unwrap_or_default();
            Ok(ChannelRefundNotification {
                notification_key: notification_key.to_owned(),
                out_refund_no: out_refund_no.to_owned(),
                channel_refund_id: transaction["refund_id"].as_str().map(str::to_owned),
                amount_cent: transaction["amount"]["refund"]
                    .as_i64()
                    .or_else(|| transaction["amount_cent"].as_i64()),
                mchid: transaction["mchid"].as_str().unwrap_or_default().to_owned(),
                appid: transaction["appid"].as_str().unwrap_or_default().to_owned(),
                success: refund_status == "SUCCESS",
                failed: matches!(refund_status, "CLOSED" | "ABNORMAL"),
                finished_at: parse_rfc3339(transaction["success_time"].as_str()),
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
            if self.lease_runtime.is_some() {
                return self.verify_lease_payment(headers, raw_body);
            }
            // 1. 四头齐全且非空。
            let (Some(serial), Some(signature), Some(timestamp), Some(nonce)) = (
                headers.serial.as_deref(),
                headers.signature.as_deref(),
                headers.timestamp.as_deref(),
                headers.nonce.as_deref(),
            ) else {
                return Err(AppError::AuthRequired);
            };
            if serial.is_empty() || signature.is_empty() || timestamp.is_empty() || nonce.is_empty()
            {
                return Err(AppError::AuthRequired);
            }

            // 2. 公钥 ID 必须与配置一致（公钥轮换期间新旧两个 ID 同时有效由配置侧保证）。
            if serial != self.config.platform_public_key_id {
                warn!(serial, "微信回调平台公钥 ID 不匹配");
                return Err(AppError::AuthRequired);
            }

            // 3. 时间窗：防重放。
            let Ok(sent_at) = timestamp.parse::<i64>() else {
                return Err(AppError::AuthRequired);
            };
            let skew = self.clock.now().timestamp().saturating_sub(sent_at).abs();
            if skew > self.config.callback_time_window_secs {
                warn!(sent_at, skew, "微信回调时间戳超出时间窗");
                return Err(AppError::AuthRequired);
            }

            // 4. 验签：签名串 `timestamp\nnonce\nbody\n`，原始字节参与，不重新序列化。
            let body = std::str::from_utf8(raw_body).map_err(|_| AppError::AuthRequired)?;
            let message = format!("{timestamp}\n{nonce}\n{body}\n");
            let raw_signature = BASE64
                .decode(signature)
                .map_err(|_| AppError::AuthRequired)?;
            let signature = Signature::try_from(raw_signature.as_slice())
                .map_err(|_| AppError::AuthRequired)?;
            let key = VerifyingKey::<Sha256>::new(
                self.platform_public_key
                    .clone()
                    .ok_or(AppError::AuthRequired)?,
            );
            key.verify(message.as_bytes(), &signature).map_err(|_| {
                warn!("微信回调验签失败");
                AppError::AuthRequired
            })?;

            // 5. 解密 + 组事实。
            let envelope: Value = serde_json::from_str(body)
                .map_err(|err| AppError::Internal(format!("微信回调不是合法 JSON：{err}")))?;
            self.decode_notification(&envelope)
        })
    }
}

/// 加载商户私钥：兼容 PKCS#8（微信默认 `BEGIN PRIVATE KEY`）与 PKCS#1。
fn load_private_key(path: &std::path::Path) -> Result<RsaPrivateKey, AppError> {
    let pem = std::fs::read_to_string(path).map_err(|err| {
        AppError::Internal(format!("读取商户私钥 {} 失败：{err}", path.display()))
    })?;
    RsaPrivateKey::from_pkcs8_pem(&pem)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(&pem))
        .map_err(|_| {
            AppError::Internal(format!(
                "商户私钥 {} 不是可用的 RSA PEM（PKCS#8/PKCS#1）",
                path.display()
            ))
        })
}

/// 从内存 PEM 字符串加载商户私钥：兼容 PKCS#8（`BEGIN PRIVATE KEY`）与 PKCS#1。
pub fn load_private_key_from_pem(pem: &str) -> Result<RsaPrivateKey, AppError> {
    RsaPrivateKey::from_pkcs8_pem(pem)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(pem))
        .map_err(|_| AppError::PaymentConfigIncomplete {
            details: vec![FieldError::new("mch_private_key", "undecryptable")],
        })
}

/// 加载微信支付公钥：兼容 SPKI（`BEGIN PUBLIC KEY`）与 PKCS#1。
fn load_public_key(path: &std::path::Path) -> Result<RsaPublicKey, AppError> {
    let pem = std::fs::read_to_string(path).map_err(|err| {
        AppError::Internal(format!("读取微信支付公钥 {} 失败：{err}", path.display()))
    })?;
    RsaPublicKey::from_public_key_pem(&pem)
        .or_else(|_| RsaPublicKey::from_pkcs1_pem(&pem))
        .map_err(|_| {
            AppError::Internal(format!(
                "微信支付公钥 {} 不是可用的 RSA PEM（SPKI/PKCS#1）",
                path.display()
            ))
        })
}

fn map_refund_state(body: &str) -> ChannelRefundResult {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let state = match value["status"].as_str().unwrap_or_default() {
        "SUCCESS" => ChannelRefundState::Success,
        "PROCESSING" => ChannelRefundState::Processing,
        "CLOSED" | "ABNORMAL" => ChannelRefundState::Failed,
        _ => ChannelRefundState::Unknown,
    };
    let fail_reason = if state == ChannelRefundState::Failed {
        value["status"].as_str().map(str::to_owned)
    } else {
        None
    };
    ChannelRefundResult {
        state,
        channel_refund_id: value["refund_id"].as_str().map(str::to_owned),
        fail_reason,
    }
}

/// 渠道错误码（只用于日志，不进响应体；按 R3.6.3 `ChannelCode` 白名单收口，非白名单一律 `-`）。
fn wechat_code(body: &str) -> String {
    let raw = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| match &value["code"] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default();
    b2b_core::settings_config::ChannelCode::parse(&raw)
        .map(|code| code.as_str().to_owned())
        .unwrap_or_else(|_| "-".to_owned())
}

fn parse_rfc3339(raw: Option<&str>) -> Option<DateTime<Utc>> {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
}

fn truncate_chars(raw: &str, max: usize) -> String {
    raw.chars().take(max).collect()
}

/// 32 字节随机数的十六进制（`nonce_str` / 签名随机串）。
fn random_hex(bytes: usize) -> Result<String, AppError> {
    let mut buffer = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut buffer)
        .map_err(|_| AppError::Internal("随机数生成失败".to_owned()))?;
    let mut out = String::with_capacity(bytes * 2);
    for byte in buffer {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

/// 路径/查询参数的最小百分号编码（单号与商户号只含 `[A-Za-z0-9._-]`）。
fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            other => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::SystemClock;
    use rand::rngs::OsRng;
    use std::sync::Mutex;
    use std::sync::OnceLock;

    /// 一次性密钥对：测试内生成，不入仓、不落盘。
    fn keys() -> &'static (RsaPrivateKey, RsaPublicKey) {
        static KEYS: OnceLock<(RsaPrivateKey, RsaPublicKey)> = OnceLock::new();
        KEYS.get_or_init(|| {
            let mut rng = OsRng;
            let private = RsaPrivateKey::new(&mut rng, 2048).expect("生成测试密钥");
            let public = RsaPublicKey::from(&private);
            (private, public)
        })
    }

    fn write_pem(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("b2b-wechat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let path = dir.join(name);
        std::fs::write(&path, body).expect("写临时 PEM");
        path
    }

    /// PEM 只写一次：并发测试共享同一份文件，重复 write 会造成读到半截文件。
    fn pem_paths() -> &'static (PathBuf, PathBuf) {
        use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};
        static PEMS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
        PEMS.get_or_init(|| {
            let (private, public) = keys();
            let private_pem = private
                .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
                .expect("私钥 PEM");
            let public_pem = public
                .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
                .expect("公钥 PEM");
            (
                write_pem("apiclient_key.pem", &private_pem),
                write_pem("wechatpay_pub_key.pem", &public_pem),
            )
        })
    }

    fn config() -> WechatpayConfig {
        let (private_key_path, platform_public_key_path) = pem_paths();
        WechatpayConfig {
            mchid: "1900000001".to_owned(),
            appid: "wxtest0000000001".to_owned(),
            serial_no: "SERIAL0001".to_owned(),
            private_key_path: private_key_path.clone(),
            apiv3_key: "0123456789abcdef0123456789abcdef".to_owned(),
            platform_public_key_id: "PUB_KEY_ID_TEST".to_owned(),
            platform_public_key_path: platform_public_key_path.clone(),
            api_base: DEFAULT_API_BASE.to_owned(),
            callback_time_window_secs: CALLBACK_TIME_WINDOW_SECS,
        }
    }

    /// 假渠道：记录请求，返回预置响应。
    #[derive(Debug)]
    struct MockTransport {
        response: HttpResponse,
        seen: Mutex<Vec<HttpRequest>>,
    }

    impl MockTransport {
        fn new(status: u16, body: &str) -> Arc<Self> {
            Arc::new(Self {
                response: HttpResponse {
                    status,
                    body: body.to_owned(),
                },
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    impl WechatHttpTransport for MockTransport {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, AppError>> {
            Box::pin(async move {
                self.seen.lock().expect("锁").push(request);
                Ok(self.response.clone())
            })
        }
    }

    fn gateway(transport: Arc<MockTransport>) -> WechatGateway {
        WechatGateway::new(config(), transport, Arc::new(SystemClock)).expect("构造网关")
    }

    fn request() -> PrepayRequest {
        PrepayRequest {
            payment_no: "ZF202612180001".to_owned(),
            out_trade_no: "B2BZF202612180001".to_owned(),
            amount_cent: 5200,
            description: "订单 XS202612180001".to_owned(),
            notify_url: Some(
                "https://mall.example.com/api/v1/callbacks/wechatpay/order".to_owned(),
            ),
        }
    }

    #[test]
    fn adapter_is_distinguishable_from_local() {
        let transport = MockTransport::new(200, "{}");
        let gateway = gateway(transport);
        assert_eq!(gateway.channel(), "wechat");
        assert_eq!(gateway.adapter(), "wechat");
        assert_eq!(gateway.merchant(), ("1900000001", "wxtest0000000001"));
        assert!(gateway.ensure_ready().is_ok());
    }

    #[tokio::test]
    async fn prepay_signs_request_and_returns_jsapi_params() {
        let transport = MockTransport::new(200, r#"{"prepay_id":"wx20261218"}"#);
        let gateway = gateway(Arc::clone(&transport));
        let params = gateway.prepay(&request()).await.expect("下单成功");

        assert_eq!(params.package, "prepay_id=wx20261218");
        assert_eq!(params.sign_type, "RSA");
        assert!(!params.pay_sign.is_empty());

        // paySign 必须能被商户公钥验签（appid\ntimeStamp\nnonceStr\npackage\n）。
        let message = format!(
            "{}\n{}\n{}\n{}\n",
            "wxtest0000000001", params.time_stamp, params.nonce_str, params.package
        );
        let signature =
            Signature::try_from(BASE64.decode(&params.pay_sign).expect("base64").as_slice())
                .expect("签名格式");
        VerifyingKey::<Sha256>::new(keys().1.clone())
            .verify(message.as_bytes(), &signature)
            .expect("调起参数签名可验证");

        let seen = transport.seen.lock().expect("锁");
        assert_eq!(seen.len(), 1);
        let request_sent = &seen[0];
        assert_eq!(request_sent.method, "POST");
        assert!(request_sent.url.ends_with("/v3/pay/transactions/jsapi"));
        let authorization = request_sent
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.clone())
            .expect("Authorization 头");
        assert!(
            authorization.starts_with("WECHATPAY2-SHA256-RSA2048 "),
            "签名方案不对：{authorization}"
        );
        assert!(authorization.contains("serial_no=\"SERIAL0001\""));

        let body_text = request_sent.body.as_deref().expect("请求体");
        let body: Value = serde_json::from_str(body_text).expect("JSON");
        assert_eq!(body["amount"]["total"], 5200);
        assert_eq!(body["amount"]["currency"], "CNY");
        assert_eq!(
            body["notify_url"], "https://mall.example.com/api/v1/callbacks/wechatpay/order",
            "回调地址必须作为下单参数下发"
        );

        // Authorization 必须能被商户公钥验签：POST\n/path\n timestamp\nnonce\nbody\n。
        verify_authorization(
            &authorization,
            "POST",
            "/v3/pay/transactions/jsapi",
            body_text,
        );
    }

    /// 拆 `WECHATPAY2-SHA256-RSA2048 k="v",...` 为键值对。
    fn authorization_fields(header: &str) -> std::collections::HashMap<String, String> {
        header
            .split_once(' ')
            .expect("Authorization 必须带签名方案")
            .1
            .split(',')
            .map(|pair| {
                let (key, value) = pair.split_once('=').expect("Authorization 键值对");
                (
                    key.trim().to_owned(),
                    value.trim().trim_matches('"').to_owned(),
                )
            })
            .collect()
    }

    /// 用商户公钥验签 `Authorization`（`WECHATPAY2-SHA256-RSA2048`）。
    fn verify_authorization(header: &str, method: &str, path: &str, body: &str) {
        let fields = authorization_fields(header);
        assert_eq!(fields.get("mchid").map(String::as_str), Some("1900000001"));
        assert_eq!(
            fields.get("serial_no").map(String::as_str),
            Some("SERIAL0001")
        );
        let message = format!(
            "{method}\n{path}\n{}\n{}\n{body}\n",
            fields["timestamp"], fields["nonce_str"]
        );
        let raw = BASE64
            .decode(&fields["signature"])
            .expect("signature base64");
        let signature = Signature::try_from(raw.as_slice()).expect("signature 格式");
        VerifyingKey::<Sha256>::new(keys().1.clone())
            .verify(message.as_bytes(), &signature)
            .expect("Authorization 必须可被商户公钥验签");
    }

    #[tokio::test]
    async fn query_uses_expected_path_with_mchid_and_verifiable_authorization() {
        let transport = MockTransport::new(200, r#"{"trade_state":"NOTPAY"}"#);
        let gateway = gateway(Arc::clone(&transport));
        let result = gateway.query("B2BZF202612180001").await.expect("查单");
        assert_eq!(result.state, ChannelPaymentState::Pending);

        let seen = transport.seen.lock().expect("锁");
        assert_eq!(seen.len(), 1);
        let sent = &seen[0];
        assert_eq!(sent.method, "GET");
        assert_eq!(
            sent.url,
            "https://api.mch.weixin.qq.com/v3/pay/transactions/out-trade-no/B2BZF202612180001?mchid=1900000001",
            "查单路径必须带 ?mchid= 商户号"
        );
        assert!(sent.body.is_none(), "GET 查单不带请求体");
        let authorization = sent
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.as_str())
            .expect("Authorization 头");
        verify_authorization(
            authorization,
            "GET",
            "/v3/pay/transactions/out-trade-no/B2BZF202612180001?mchid=1900000001",
            "",
        );
    }

    #[tokio::test]
    async fn prepay_without_notify_url_is_refused_locally() {
        let transport = MockTransport::new(200, r#"{"prepay_id":"wx"}"#);
        let gateway = gateway(Arc::clone(&transport));
        let mut payload = request();
        payload.notify_url = None;

        let error = gateway.prepay(&payload).await.expect_err("缺 notify_url");
        assert!(error.to_string().contains("notify_url"));
        assert!(
            transport.seen.lock().expect("锁").is_empty(),
            "缺回调地址不得触达渠道"
        );
    }

    #[tokio::test]
    async fn prepay_definite_rejection_is_not_unknown() {
        let transport = MockTransport::new(400, r#"{"code":"PARAM_ERROR","message":"参数错误"}"#);
        let gateway = gateway(transport);
        let error = gateway.prepay(&request()).await.expect_err("拒绝");
        assert!(
            matches!(error, AppError::PaymentChannelRejected { .. }),
            "4xx 必须按「渠道明确拒绝」处理：{error:?}"
        );
        assert_eq!(error.http_status(), 422);
        assert_eq!(error.code(), "PAYMENT_CHANNEL_REJECTED");
        // 渠道类别只进 details；渠道原始报文/错误码不外泄。
        let details = error.field_errors().expect("422 必须带 details");
        assert_eq!(details[0].field, "channel");
        assert!(details[0].reason.contains("wechat"));
        let rendered = format!("{error} {error:?} {details:?}");
        assert!(
            !rendered.contains("PARAM_ERROR"),
            "不得回显渠道错误码：{rendered}"
        );
        assert!(
            !rendered.contains("参数错误"),
            "不得回显渠道原始报文：{rendered}"
        );
    }

    #[tokio::test]
    async fn prepay_order_already_paid_is_unknown_not_failed() {
        // 渠道说「这笔单已付过」：本地拿不到 prepay_id，结论未知，交给查单/回调收敛。
        let transport = MockTransport::new(400, r#"{"code":"ORDERPAID","message":"订单已支付"}"#);
        let gateway = gateway(transport);
        let error = gateway.prepay(&request()).await.expect_err("ORDERPAID");
        assert!(
            matches!(error, AppError::Internal(_)),
            "ORDERPAID 不能记成确定未支付：{error:?}"
        );
    }

    #[tokio::test]
    async fn prepay_server_error_stays_unknown() {
        let transport = MockTransport::new(503, r#"{"code":"SYSTEM_ERROR"}"#);
        let gateway = gateway(transport);
        let error = gateway.prepay(&request()).await.expect_err("5xx");
        assert!(
            matches!(error, AppError::Internal(_)),
            "5xx 是结果未知，交给用例层置 unknown：{error:?}"
        );
    }

    #[tokio::test]
    async fn query_maps_channel_states() {
        for (state, expected) in [
            ("SUCCESS", ChannelPaymentState::Success),
            ("REFUND", ChannelPaymentState::Success),
            ("NOTPAY", ChannelPaymentState::Pending),
            ("USERPAYING", ChannelPaymentState::Pending),
            ("CLOSED", ChannelPaymentState::Closed),
            ("REVOKED", ChannelPaymentState::Closed),
            ("PAYERROR", ChannelPaymentState::Failed),
        ] {
            let body = format!(
                r#"{{"trade_state":"{state}","transaction_id":"4200001","amount":{{"total":5200}},"success_time":"2026-12-18T10:00:00+08:00"}}"#
            );
            let gw = gateway(MockTransport::new(200, &body));
            let result = gw.query("B2BZF202612180001").await.expect("查单");
            assert_eq!(result.state, expected, "trade_state={state}");
        }

        // 渠道还没有这笔单：仍未支付。
        let gw = gateway(MockTransport::new(
            404,
            r#"{"code":"ORDER_NOT_EXIST","message":"订单不存在"}"#,
        ));
        let result = gw.query("B2BZF202612180001").await.expect("查单");
        assert_eq!(result.state, ChannelPaymentState::Pending);

        // 其它错误（签名/商户号）不得被当成「未支付」，否则会一直轮询。
        let gw = gateway(MockTransport::new(401, r#"{"code":"SIGN_ERROR"}"#));
        assert!(gw.query("B2BZF202612180001").await.is_err());
    }

    fn encrypted_notification(plain: &str) -> (WechatpayConfig, Vec<u8>) {
        // 用同一配置里的 APIv3 密钥加密，模拟微信侧密文。
        let config = config();
        let unbound =
            aead::UnboundKey::new(&aead::AES_256_GCM, config.apiv3_key.as_bytes()).expect("密钥");
        let key = aead::LessSafeKey::new(unbound);
        let mut in_out = plain.as_bytes().to_vec();
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(*b"123456789012"),
            aead::Aad::from(b"transaction"),
            &mut in_out,
        )
        .expect("加密");
        let body = json!({
            "id": "evt-1",
            "event_type": "TRANSACTION.SUCCESS",
            "resource": {
                "algorithm": "AEAD_AES_256_GCM",
                "ciphertext": BASE64.encode(&in_out),
                "nonce": "123456789012",
                "associated_data": "transaction"
            }
        })
        .to_string()
        .into_bytes();
        (config, body)
    }

    fn signed_headers(
        private: &RsaPrivateKey,
        timestamp: i64,
        body: &[u8],
        serial: &str,
    ) -> ChannelNotificationHeaders {
        let nonce = "nonce-1";
        let message = format!("{timestamp}\n{nonce}\n{}\n", String::from_utf8_lossy(body));
        let signing = SigningKey::<Sha256>::new(private.clone());
        let signature = signing.try_sign(message.as_bytes()).expect("签名");
        ChannelNotificationHeaders {
            serial: Some(serial.to_owned()),
            signature: Some(BASE64.encode(signature.to_bytes())),
            timestamp: Some(timestamp.to_string()),
            nonce: Some(nonce.to_owned()),
        }
    }

    #[tokio::test]
    async fn callback_verified_and_decrypted() {
        let plain = json!({
            "out_trade_no": "B2BZF202612180001",
            "transaction_id": "4200000000001",
            "amount": {"total": 5200},
            "mchid": "1900000001",
            "appid": "wxtest0000000001",
            "trade_state": "SUCCESS",
            "success_time": "2026-12-18T10:00:00+08:00"
        })
        .to_string();
        let (config, body) = encrypted_notification(&plain);
        let transport = MockTransport::new(200, "{}");
        let gateway = WechatGateway::new(config, transport, Arc::new(SystemClock)).expect("网关");
        let headers = signed_headers(&keys().0, Utc::now().timestamp(), &body, "PUB_KEY_ID_TEST");

        let notification = gateway
            .verify_and_decrypt(&headers, &body)
            .await
            .expect("验签解密");
        assert_eq!(notification.notification_key, "evt-1");
        assert_eq!(notification.out_trade_no, "B2BZF202612180001");
        assert_eq!(notification.amount_cent, 5200);
        assert_eq!(notification.mchid, "1900000001");
        assert!(notification.success);
        assert!(notification.paid_at.is_some());
    }

    #[tokio::test]
    async fn callback_rejects_missing_serial_mismatch_and_stale_timestamp() {
        let plain =
            json!({"out_trade_no": "B2BZF202612180001", "amount": {"total": 5200}}).to_string();
        let (config, body) = encrypted_notification(&plain);
        let transport = MockTransport::new(200, "{}");
        let gateway = WechatGateway::new(config, transport, Arc::new(SystemClock)).expect("网关");

        // 缺头：四件套缺任一（含全缺）都必须 401。
        assert!(matches!(
            gateway
                .verify_and_decrypt(&ChannelNotificationHeaders::default(), &body)
                .await,
            Err(AppError::AuthRequired)
        ));
        for missing in ["serial", "signature", "timestamp", "nonce"] {
            let mut headers =
                signed_headers(&keys().0, Utc::now().timestamp(), &body, "PUB_KEY_ID_TEST");
            match missing {
                "serial" => headers.serial = None,
                "signature" => headers.signature = None,
                "timestamp" => headers.timestamp = None,
                "nonce" => headers.nonce = None,
                _ => unreachable!(),
            }
            assert!(
                matches!(
                    gateway.verify_and_decrypt(&headers, &body).await,
                    Err(AppError::AuthRequired)
                ),
                "缺 {missing} 必须 401"
            );
            // 空串同样视为缺失。
            match missing {
                "serial" => headers.serial = Some(String::new()),
                "signature" => headers.signature = Some(String::new()),
                "timestamp" => headers.timestamp = Some(String::new()),
                "nonce" => headers.nonce = Some(String::new()),
                _ => unreachable!(),
            }
            assert!(
                matches!(
                    gateway.verify_and_decrypt(&headers, &body).await,
                    Err(AppError::AuthRequired)
                ),
                "{missing} 为空串必须 401"
            );
        }

        // 公钥 ID 不匹配
        let headers = signed_headers(&keys().0, Utc::now().timestamp(), &body, "OTHER");
        assert!(matches!(
            gateway.verify_and_decrypt(&headers, &body).await,
            Err(AppError::AuthRequired)
        ));

        // 超出 300s 时间窗（重放）
        let stale = Utc::now().timestamp() - (CALLBACK_TIME_WINDOW_SECS + 1);
        let headers = signed_headers(&keys().0, stale, &body, "PUB_KEY_ID_TEST");
        assert!(matches!(
            gateway.verify_and_decrypt(&headers, &body).await,
            Err(AppError::AuthRequired)
        ));

        // 签名对应的原文被篡改（多一个字节）
        let headers = signed_headers(&keys().0, Utc::now().timestamp(), &body, "PUB_KEY_ID_TEST");
        let mut tampered = body.clone();
        tampered.push(b' ');
        assert!(matches!(
            gateway.verify_and_decrypt(&headers, &tampered).await,
            Err(AppError::AuthRequired)
        ));

        // 验签通过但密文被改动：解密失败同样 401，不落业务结论
        let mut value: Value = serde_json::from_slice(&body).expect("JSON");
        value["resource"]["ciphertext"] = Value::String(BASE64.encode(b"tampered"));
        let broken = value.to_string().into_bytes();
        let headers = signed_headers(
            &keys().0,
            Utc::now().timestamp(),
            &broken,
            "PUB_KEY_ID_TEST",
        );
        assert!(matches!(
            gateway.verify_and_decrypt(&headers, &broken).await,
            Err(AppError::AuthRequired)
        ));
    }

    #[test]
    fn c2_http_debug_and_channel_code_whitelist_redact_secrets() {
        let req = HttpRequest {
            method: "POST",
            url: "https://api.mch.weixin.qq.com/v3/pay?token=QUERY_SECRET_999".to_owned(),
            headers: vec![(
                "Authorization".to_owned(),
                "WECHATPAY2-SHA256-RSA2048 mchid=\"1600000000\",signature=\"SIG_SECRET\""
                    .to_owned(),
            )],
            body: Some("{\"body\":\"BODY_SECRET_888\"}".to_owned()),
        };
        let req_dbg = format!("{req:?}");
        assert!(req_dbg.contains("POST"));
        for leak in [
            "QUERY_SECRET_999",
            "SIG_SECRET",
            "BODY_SECRET_888",
            "url",
            "headers",
            "body",
        ] {
            assert!(
                !req_dbg.contains(leak),
                "HttpRequest Debug 泄露 {leak}: {req_dbg}"
            );
        }

        let resp = HttpResponse {
            status: 400,
            body: "{\"code\":\"FAIL\",\"detail\":\"RESP_BODY_SECRET_777\"}".to_owned(),
        };
        let resp_dbg = format!("{resp:?}");
        assert!(resp_dbg.contains("400"));
        assert!(!resp_dbg.contains("RESP_BODY_SECRET_777"));
        assert!(!resp_dbg.contains("body"));
        assert!(!resp_dbg.contains("FAIL"));

        // 上游 code 白名单：仅合法 ChannelCode 透出，非法字符串/注入载荷一律收口为 "-"。
        assert_eq!(wechat_code(r#"{"code":"ORDERPAID"}"#), "ORDERPAID");
        assert_eq!(wechat_code(r#"{"code":"-1"}"#), "-1");
        assert_eq!(wechat_code(r#"{"code":"40001"}"#), "40001");
        assert_eq!(wechat_code(r#"{"code":-1}"#), "-1");
        assert_eq!(wechat_code(r#"{"code":"INVALID\norder paid"}"#), "-");
        assert_eq!(wechat_code(r#"{"code":"xiaomi-secret"}"#), "-");
        assert_eq!(wechat_code(r#"{"code":"中文错误码"}"#), "-");
        assert_eq!(
            wechat_code(r#"{"code":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#),
            "-"
        );
        assert_eq!(wechat_code("not json"), "-");
        assert_eq!(wechat_code(r#"{"code":null}"#), "-");
    }

    #[tokio::test]
    async fn c2_reqwest_error_without_url_hides_query_credentials() {
        let transport = ReqwestTransport::new().expect("transport init");
        let req = HttpRequest {
            method: "GET",
            url: "http://127.0.0.1:1/pay?secret_token=LEAK_QUERY_555".to_owned(),
            headers: vec![],
            body: None,
        };
        let err = transport
            .send(req)
            .await
            .expect_err("127.0.0.1:1 应立即连接拒绝");
        let msg = format!("{err} {err:?}");
        assert!(
            !msg.contains("LEAK_QUERY_555"),
            "reqwest 错误泄露 query: {msg}"
        );
        assert!(
            !msg.contains("127.0.0.1:1"),
            "without_url 后仍泄露 URL: {msg}"
        );
    }
}
