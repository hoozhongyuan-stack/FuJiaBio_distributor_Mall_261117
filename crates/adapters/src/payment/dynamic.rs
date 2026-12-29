//! 配置中心动态支付网关（规格 v4.0 R3.2.2 / R3.3.4 / R3.4.3 / R3.4.4 / R3.4.5）。
//!
//! 只从进程内 [`SettingsSnapshotHolder`] 读取当前快照，不旁路直读 DB 设置表：
//! - `source_mode = "db"` 且 `PAYMENT_GATEWAY=wechat`：按当前 `PaymentLease` 组装并缓存
//!   [`WechatGateway`]（缓存 key 为 lease 内容指纹，快照切换自动重建）；
//! - `source_mode = "env"`：逐字节兼容委托给装配时的 `env_gateway`（`PAYMENT_*`）；
//! - `PAYMENT_GATEWAY` 为 `local` / `disabled`：始终委托 `env_gateway` 保持基线语义。
//!
//! 出站熔断 `snapshot.gateway_disabled`（`PAYMENT_OUTBOUND_BREAKER=on`）只拦新 `prepay` 与
//! 新 `refund`（422 `PAYMENT_CAPABILITY_NOT_READY`，`details=[{field:"gateway",reason:"breaker_on"}]`），
//! 不拦查单、退款查询、支付/退款回调（E14/E15 继续按当前有效凭据工作）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use b2b_core::ports::{
    BoxFuture, ChannelNotification, ChannelNotificationHeaders, ChannelQueryResult,
    ChannelRefundNotification, ChannelRefundResult, PaymentGateway, PrepayParams, PrepayRequest,
    RefundRequest,
};
use b2b_core::settings_config::{
    ConfigSnapshot, PaymentLease, SettingsSnapshotHolder, SourceMode, hex_lower,
};
use b2b_core::{AppError, Clock, FieldError, SystemClock};
use sha2::{Digest, Sha256};
use tracing::warn;

use super::wechat::{
    CALLBACK_TIME_WINDOW_SECS, DEFAULT_API_BASE, HttpRequest, HttpResponse, ReqwestTransport,
    WechatGateway, WechatHttpTransport, WechatpayConfig,
};

/// 进程启动时按 `PAYMENT_GATEWAY` 装配的基础网关种类（闭集 `local`/`disabled`/`wechat`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicEnvGatewayKind {
    Local,
    Disabled,
    Wechat,
}

/// 便于接线的别名。
pub type EnvGatewayKind = DynamicEnvGatewayKind;

impl DynamicEnvGatewayKind {
    #[must_use]
    pub const fn from_adapter(adapter: &str) -> Self {
        match adapter.as_bytes() {
            b"local" => Self::Local,
            b"wechat" => Self::Wechat,
            _ => Self::Disabled,
        }
    }

    #[must_use]
    pub fn from_gateway(gateway: &dyn PaymentGateway) -> Self {
        Self::from_adapter(gateway.adapter())
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Disabled => "disabled",
            Self::Wechat => "wechat",
        }
    }
}

impl From<&str> for DynamicEnvGatewayKind {
    fn from(value: &str) -> Self {
        Self::from_adapter(value)
    }
}

fn breaker_error() -> AppError {
    AppError::PaymentCapabilityNotReady {
        details: vec![FieldError::new("gateway", "breaker_on")],
    }
}

struct UnavailableTransport;

impl std::fmt::Debug for UnavailableTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnavailableTransport").finish()
    }
}

impl WechatHttpTransport for UnavailableTransport {
    fn send(&self, _request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, AppError>> {
        Box::pin(async {
            Err(AppError::Internal(
                "微信支付 HTTP 客户端初始化失败".to_owned(),
            ))
        })
    }
}

fn default_transport() -> Arc<dyn WechatHttpTransport> {
    match ReqwestTransport::new() {
        Ok(transport) => Arc::new(transport),
        Err(err) => {
            warn!(error = %err, "初始化微信支付默认 HTTP 传输失败");
            Arc::new(UnavailableTransport)
        }
    }
}

fn lease_cache_key(lease: &PaymentLease) -> String {
    let mut hasher = Sha256::new();
    let mut feed = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    feed(lease.mch_id.as_bytes());
    feed(lease.effective_appid.as_bytes());
    feed(lease.mch_serial_no.as_bytes());
    feed(
        lease
            .apiv3_key
            .as_ref()
            .map_or("", |v| v.as_str())
            .as_bytes(),
    );
    feed(
        lease
            .apiv3_previous_key
            .as_ref()
            .map_or("", |v| v.as_str())
            .as_bytes(),
    );
    feed(
        lease
            .apiv3_previous_expires_at
            .map(|t| t.timestamp())
            .unwrap_or(0)
            .to_string()
            .as_bytes(),
    );
    feed(
        lease
            .mch_private_key_pem
            .as_ref()
            .map_or("", |v| v.as_str())
            .as_bytes(),
    );
    for pk in &lease.platform_keys {
        feed(pk.key_id.as_bytes());
        feed(pk.public_key_pem.as_bytes());
        feed(pk.not_before.timestamp().to_string().as_bytes());
        feed(pk.retired_after.timestamp().to_string().as_bytes());
        feed(pk.status.as_bytes());
    }
    hex_lower(&hasher.finalize())
}

/// 按当前配置快照动态路由的支付网关。
pub struct DynamicPaymentGateway {
    holder: Arc<SettingsSnapshotHolder>,
    env_gateway: Arc<dyn PaymentGateway>,
    env_kind: DynamicEnvGatewayKind,
    api_base: String,
    transport: Arc<dyn WechatHttpTransport>,
    clock: Arc<dyn Clock>,
    cache: Mutex<Option<(String, Arc<dyn PaymentGateway>)>>,
}

impl std::fmt::Debug for DynamicPaymentGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 不打印任何 lease 内容（含商户号、密钥、私钥指纹）。
        f.debug_struct("DynamicPaymentGateway")
            .field("env_kind", &self.env_kind.as_str())
            .field("api_base", &self.api_base)
            .finish()
    }
}

impl DynamicPaymentGateway {
    /// 默认生产传输（`ReqwestTransport`）与系统时钟，API 基址取 [`DEFAULT_API_BASE`]。
    #[must_use]
    pub fn new(
        holder: Arc<SettingsSnapshotHolder>,
        env_gateway: Arc<dyn PaymentGateway>,
        env_kind: DynamicEnvGatewayKind,
    ) -> Self {
        Self::from_env_defaults(holder, env_gateway, env_kind, DEFAULT_API_BASE.to_owned())
    }

    /// 默认生产传输与系统时钟，显式指定 API 基址（非生产 `PAYMENT_API_BASE` 覆盖场景）。
    #[must_use]
    pub fn from_env_defaults(
        holder: Arc<SettingsSnapshotHolder>,
        env_gateway: Arc<dyn PaymentGateway>,
        env_kind: DynamicEnvGatewayKind,
        api_base: impl Into<String>,
    ) -> Self {
        Self::with_transport(
            holder,
            env_gateway,
            env_kind,
            api_base,
            default_transport(),
            Arc::new(SystemClock),
        )
    }

    /// 注入自定义 HTTP 传输与时钟（测试或特殊装配用）。
    #[must_use]
    pub fn with_transport(
        holder: Arc<SettingsSnapshotHolder>,
        env_gateway: Arc<dyn PaymentGateway>,
        env_kind: DynamicEnvGatewayKind,
        api_base: impl Into<String>,
        transport: Arc<dyn WechatHttpTransport>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            holder,
            env_gateway,
            env_kind,
            api_base: api_base.into(),
            transport,
            clock,
            cache: Mutex::new(None),
        }
    }

    /// 当前快照中的支付租约（固有方法，只读当前 `SettingsSnapshotHolder`，不直读 DB）。
    #[must_use]
    pub fn payment_lease(&self) -> PaymentLease {
        self.holder.current().payment.clone()
    }

    /// 当前生效的 lease 网关（仅 `source_mode="db"` 且 `PAYMENT_GATEWAY=wechat` 时存在）。
    #[must_use]
    pub fn current_lease_gateway(&self) -> Option<Arc<dyn PaymentGateway>> {
        let snapshot = self.holder.current();
        if self.db_lease_active(&snapshot) {
            self.cached_lease_gateway(&snapshot.payment).ok()
        } else {
            None
        }
    }

    fn db_lease_active(&self, snapshot: &ConfigSnapshot) -> bool {
        snapshot.source_mode == SourceMode::Db && self.env_kind == DynamicEnvGatewayKind::Wechat
    }

    fn cached_lease_gateway(
        &self,
        lease: &PaymentLease,
    ) -> Result<Arc<dyn PaymentGateway>, AppError> {
        let key = lease_cache_key(lease);
        {
            let guard = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((cached_key, cached_gw)) = guard.as_ref() {
                if cached_key == &key {
                    return Ok(Arc::clone(cached_gw));
                }
            }
        }

        // 在锁外解析 RSA PEM，避免持锁做 CPU 计算；并发重复构造幂等无副作用。
        let built: Arc<dyn PaymentGateway> = Arc::new(self.build_lease_gateway(lease)?);
        let mut guard = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some((key, Arc::clone(&built)));
        Ok(built)
    }

    fn build_lease_gateway(&self, lease: &PaymentLease) -> Result<WechatGateway, AppError> {
        let mut details = Vec::new();
        if lease.mch_id.trim().is_empty() {
            details.push(FieldError::new("mch_id", "missing"));
        }
        if lease.effective_appid.trim().is_empty() {
            details.push(FieldError::new("effective_appid", "missing"));
        }
        if lease.mch_serial_no.trim().is_empty() {
            details.push(FieldError::new("mch_serial_no", "missing"));
        }
        let private_key_pem = lease
            .mch_private_key_pem
            .as_deref()
            .map(String::as_str)
            .unwrap_or("");
        if private_key_pem.trim().is_empty() {
            details.push(FieldError::new("mch_private_key", "missing"));
        }
        let apiv3_key = lease.apiv3_key.as_deref().map(String::as_str).unwrap_or("");
        if apiv3_key.is_empty() {
            details.push(FieldError::new("apiv3_key", "missing"));
        } else if apiv3_key.len() != 32 {
            details.push(FieldError::new("apiv3_key", "undecryptable"));
        }
        let previous_key = lease
            .apiv3_previous_key
            .as_deref()
            .map(String::as_str)
            .map(str::to_owned);
        if let Some(prev) = previous_key.as_deref() {
            if prev.len() != 32 {
                details.push(FieldError::new("apiv3_previous_key", "undecryptable"));
            }
        }
        if !details.is_empty() {
            return Err(AppError::PaymentConfigIncomplete { details });
        }

        let platform_public_key_id = lease
            .platform_keys
            .iter()
            .find(|k| k.status == "active")
            .or_else(|| lease.platform_keys.first())
            .map(|k| k.key_id.clone())
            .unwrap_or_default();

        let config = WechatpayConfig {
            mchid: lease.mch_id.clone(),
            appid: lease.effective_appid.clone(),
            serial_no: lease.mch_serial_no.clone(),
            private_key_path: PathBuf::new(),
            apiv3_key: apiv3_key.to_owned(),
            platform_public_key_id,
            platform_public_key_path: PathBuf::new(),
            api_base: self.api_base.clone(),
            callback_time_window_secs: CALLBACK_TIME_WINDOW_SECS,
        };

        match WechatGateway::from_lease_pem(
            config,
            private_key_pem,
            &lease.platform_keys,
            previous_key,
            Arc::clone(&self.transport),
            Arc::clone(&self.clock),
        ) {
            Ok(mut gw) => {
                gw.set_apiv3_previous_expires_at(lease.apiv3_previous_expires_at);
                Ok(gw)
            }
            Err(err) => {
                warn!(code = err.code(), "按当前 lease 组装微信支付网关失败");
                Err(AppError::PaymentConfigIncomplete {
                    details: err
                        .field_errors()
                        .map(|fields| {
                            fields
                                .into_iter()
                                .map(|f| FieldError::new(f.field, "undecryptable"))
                                .collect()
                        })
                        .unwrap_or_else(|| vec![FieldError::new("payment", "undecryptable")]),
                })
            }
        }
    }

    fn resolve_backend(&self) -> Result<Arc<dyn PaymentGateway>, AppError> {
        let snapshot = self.holder.current();
        if self.db_lease_active(&snapshot) {
            self.cached_lease_gateway(&snapshot.payment)
        } else {
            Ok(Arc::clone(&self.env_gateway))
        }
    }

    fn active_backend(&self) -> Arc<dyn PaymentGateway> {
        self.resolve_backend()
            .unwrap_or_else(|_| Arc::clone(&self.env_gateway))
    }
}

impl PaymentGateway for DynamicPaymentGateway {
    fn channel(&self) -> &'static str {
        self.active_backend().channel()
    }

    fn adapter(&self) -> &'static str {
        self.active_backend().adapter()
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        self.resolve_backend().and_then(|gw| gw.ensure_ready())
    }

    fn merchant(&self) -> (&str, &str) {
        self.env_gateway.merchant()
    }

    fn current_merchant(&self) -> (String, String) {
        let snapshot = self.holder.current();
        if self.db_lease_active(&snapshot) {
            return (
                snapshot.payment.mch_id.clone(),
                snapshot.payment.effective_appid.clone(),
            );
        }
        self.env_gateway.current_merchant()
    }

    fn payment_lease(&self) -> Option<PaymentLease> {
        Some(self.holder.current().payment.clone())
    }

    fn snapshot_config_version(&self) -> Option<i64> {
        Some(self.holder.current().config_version)
    }

    fn uses_db_lease(&self) -> bool {
        self.db_lease_active(&self.holder.current())
    }

    fn prepay<'a>(
        &'a self,
        request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        Box::pin(async move {
            let snapshot = self.holder.current();
            if snapshot.gateway_disabled {
                return Err(breaker_error());
            }
            if self.db_lease_active(&snapshot) {
                let gw = self.cached_lease_gateway(&snapshot.payment)?;
                let mut lease_request = request.clone();
                if !snapshot.payment.notify_url.is_empty() {
                    lease_request.notify_url = Some(snapshot.payment.notify_url.clone());
                }
                return gw.prepay(&lease_request).await;
            }
            self.env_gateway.prepay(request).await
        })
    }

    fn prepay_with_lease<'a>(
        &'a self,
        request: &'a PrepayRequest,
        lease: Option<&'a PaymentLease>,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        Box::pin(async move {
            if self.holder.current().gateway_disabled {
                return Err(breaker_error());
            }
            if let Some(lease) = lease.filter(|_| self.env_kind == DynamicEnvGatewayKind::Wechat) {
                let gw = self.cached_lease_gateway(lease)?;
                let mut lease_request = request.clone();
                if !lease.notify_url.is_empty() {
                    lease_request.notify_url = Some(lease.notify_url.clone());
                }
                return gw.prepay(&lease_request).await;
            }
            self.prepay(request).await
        })
    }

    fn query<'a>(
        &'a self,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        Box::pin(async move {
            // 熔断不阻断查单（E14 需收敛真实渠道状态）。
            let backend = self.resolve_backend()?;
            backend.query(out_trade_no).await
        })
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        Box::pin(async move {
            // 熔断不阻断 E15 回调验签解密入账。
            let backend = self.resolve_backend()?;
            backend.verify_and_decrypt(headers, raw_body).await
        })
    }

    fn refund<'a>(
        &'a self,
        request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            let snapshot = self.holder.current();
            if snapshot.gateway_disabled {
                return Err(breaker_error());
            }
            if self.db_lease_active(&snapshot) {
                let gw = self.cached_lease_gateway(&snapshot.payment)?;
                let mut lease_request = request.clone();
                if !snapshot.payment.refund_notify_url.is_empty() {
                    lease_request.notify_url = Some(snapshot.payment.refund_notify_url.clone());
                }
                return gw.refund(&lease_request).await;
            }
            self.env_gateway.refund(request).await
        })
    }

    fn query_refund<'a>(
        &'a self,
        out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            // 熔断不阻断退款查询/同步。
            let backend = self.resolve_backend()?;
            backend.query_refund(out_refund_no).await
        })
    }

    fn verify_refund_notification<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        Box::pin(async move {
            // 熔断不阻断退款回调。
            let backend = self.resolve_backend()?;
            backend.verify_refund_notification(headers, raw_body).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::ports::{ChannelPaymentState, ChannelRefundState};
    use b2b_core::settings_config::{
        CapabilityFlags, MiniProgramLease, ORDER_CALLBACK_PATH, PlatformKeyRuntime,
        REFUND_CALLBACK_PATH, ShopSettingsView, TradeSettingsView,
    };
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use chrono::{DateTime, Duration as ChronoDuration, Utc};
    use rand::rngs::OsRng;
    use ring::aead;
    use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding as Pkcs1LineEnding};
    use rsa::pkcs1v15::{Signature, SigningKey, VerifyingKey};
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
    use rsa::signature::{SignatureEncoding, Signer, Verifier};
    use rsa::{RsaPrivateKey, RsaPublicKey};
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    const APIV3_CURRENT: &str = "0123456789abcdef0123456789abcdef";
    const APIV3_PREVIOUS: &str = "abcdef0123456789abcdef0123456789";
    const APIV3_OTHER: &str = "ffffffffffffffffffffffffffffffff";
    const MCH_ID: &str = "1900000999";
    const APPID: &str = "wxlease000000001";
    const SERIAL_NO: &str = "MCHSERIAL0001";

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-28T12:00:00Z")
            .expect("fixed rfc3339")
            .with_timezone(&Utc)
    }

    #[derive(Debug)]
    struct FixedClock(DateTime<Utc>);

    impl Clock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }

    struct TestKeys {
        merchant_priv: RsaPrivateKey,
        merchant_priv_pkcs8_pem: String,
        merchant_priv_pkcs1_pem: String,
        plat_a_priv: RsaPrivateKey,
        plat_a_pub_pem: String,
        plat_b_priv: RsaPrivateKey,
        plat_b_pub_pem: String,
    }

    fn keys() -> &'static TestKeys {
        static KEYS: OnceLock<TestKeys> = OnceLock::new();
        KEYS.get_or_init(|| {
            let mut rng = OsRng;
            let merchant_priv = RsaPrivateKey::new(&mut rng, 2048).expect("merchant key");
            let merchant_priv_pkcs8_pem = merchant_priv
                .to_pkcs8_pem(LineEnding::LF)
                .expect("pkcs8")
                .to_string();
            let merchant_priv_pkcs1_pem = merchant_priv
                .to_pkcs1_pem(Pkcs1LineEnding::LF)
                .expect("pkcs1")
                .to_string();
            let plat_a_priv = RsaPrivateKey::new(&mut rng, 2048).expect("plat a");
            let plat_a_pub_pem = RsaPublicKey::from(&plat_a_priv)
                .to_public_key_pem(LineEnding::LF)
                .expect("plat a pem");
            let plat_b_priv = RsaPrivateKey::new(&mut rng, 2048).expect("plat b");
            let plat_b_pub_pem = RsaPublicKey::from(&plat_b_priv)
                .to_public_key_pem(LineEnding::LF)
                .expect("plat b pem");
            TestKeys {
                merchant_priv,
                merchant_priv_pkcs8_pem,
                merchant_priv_pkcs1_pem,
                plat_a_priv,
                plat_a_pub_pem,
                plat_b_priv,
                plat_b_pub_pem,
            }
        })
    }

    fn platform_key(
        key_id: &str,
        pem: &str,
        not_before: DateTime<Utc>,
        retired_after: DateTime<Utc>,
        status: &str,
    ) -> PlatformKeyRuntime {
        PlatformKeyRuntime {
            key_id: key_id.to_owned(),
            public_key_pem: pem.to_owned(),
            not_before,
            retired_after,
            status: status.to_owned(),
        }
    }

    fn default_lease() -> PaymentLease {
        let now = fixed_now();
        PaymentLease {
            online_pay_enabled: true,
            mch_id: MCH_ID.to_owned(),
            effective_appid: APPID.to_owned(),
            mch_serial_no: SERIAL_NO.to_owned(),
            notify_url: format!("https://mall.example.com{ORDER_CALLBACK_PATH}"),
            refund_notify_url: format!("https://mall.example.com{REFUND_CALLBACK_PATH}"),
            mch_private_key_pem: Some(keys().merchant_priv_pkcs8_pem.clone().into()),
            apiv3_key: Some(APIV3_CURRENT.to_owned().into()),
            apiv3_previous_key: Some(APIV3_PREVIOUS.to_owned().into()),
            apiv3_previous_expires_at: None,
            platform_keys: vec![
                platform_key(
                    "PUB_KEY_A",
                    &keys().plat_a_pub_pem,
                    now - ChronoDuration::hours(2),
                    now + ChronoDuration::hours(2),
                    "active",
                ),
                platform_key(
                    "PUB_KEY_B",
                    &keys().plat_b_pub_pem,
                    now - ChronoDuration::minutes(30),
                    now + ChronoDuration::hours(24),
                    "active",
                ),
            ],
            identity_locked: true,
            locked_mch_id: MCH_ID.to_owned(),
            locked_effective_appid: APPID.to_owned(),
        }
    }

    fn make_snapshot(
        version: i64,
        source_mode: SourceMode,
        lease: PaymentLease,
        gateway_disabled: bool,
    ) -> ConfigSnapshot {
        ConfigSnapshot {
            config_version: version,
            built_at: fixed_now(),
            source_mode,
            shop: ShopSettingsView {
                shop_name: "测试店".to_owned(),
                service_phone: String::new(),
                service_note: String::new(),
                logo_key: String::new(),
                address: String::new(),
                business_hours: String::new(),
                notice: String::new(),
            },
            trade: TradeSettingsView {
                min_order_cent: 0,
                pay_timeout_minutes: 30,
                after_sale_days: 7,
                auto_confirm_days: 7,
                cod_reminder_days: 3,
                cod_enabled: true,
            },
            miniprogram: MiniProgramLease {
                app_id: APPID.to_owned(),
                app_secret: None,
            },
            payment: lease,
            capabilities: CapabilityFlags {
                wechat_login_v4a_ready: false,
                sun_code_ready: false,
                payment_ready: true,
            },
            gateway_disabled,
        }
    }

    fn prepay_request() -> PrepayRequest {
        PrepayRequest {
            payment_no: "ZF202612280001".to_owned(),
            out_trade_no: "B2BZF202612280001".to_owned(),
            amount_cent: 5200,
            description: "测试商品".to_owned(),
            notify_url: Some("https://should-be-overridden.example.com/cb".to_owned()),
        }
    }

    fn refund_request() -> RefundRequest {
        RefundRequest {
            refund_no: "TK202612280001".to_owned(),
            out_refund_no: "B2BTK202612280001".to_owned(),
            out_trade_no: Some("B2BZF202612280001".to_owned()),
            transaction_id: None,
            amount_cent: 1000,
            total_cent: 5200,
            reason: "测试退款".to_owned(),
            notify_url: Some("https://should-be-overridden.example.com/rcb".to_owned()),
        }
    }

    #[derive(Debug, Default)]
    struct RecordingTransport {
        seen: Mutex<Vec<HttpRequest>>,
    }

    impl RecordingTransport {
        fn count(&self) -> usize {
            self.seen.lock().expect("transport lock").len()
        }
    }

    impl WechatHttpTransport for RecordingTransport {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, AppError>> {
            Box::pin(async move {
                let response = if request.url.contains("/v3/pay/transactions/jsapi") {
                    HttpResponse {
                        status: 200,
                        body: r#"{"prepay_id":"prepay_lease_1"}"#.to_owned(),
                    }
                } else if request.method == "POST"
                    && request.url.contains("/v3/refund/domestic/refunds")
                {
                    HttpResponse {
                        status: 200,
                        body: r#"{"refund_id":"rf_1","status":"PROCESSING"}"#.to_owned(),
                    }
                } else if request.url.contains("/v3/refund/domestic/refunds") {
                    HttpResponse {
                        status: 200,
                        body: r#"{"refund_id":"rf_1","status":"SUCCESS"}"#.to_owned(),
                    }
                } else {
                    HttpResponse {
                        status: 200,
                        body:
                            r#"{"trade_state":"SUCCESS","transaction_id":"tx_lease_1","amount":{"total":5200}}"#
                                .to_owned(),
                    }
                };
                self.seen.lock().expect("transport lock").push(request);
                Ok(response)
            })
        }
    }

    #[derive(Debug, Default)]
    struct StubEnvGateway {
        prepay_calls: AtomicUsize,
        refund_calls: AtomicUsize,
        query_calls: AtomicUsize,
        refund_query_calls: AtomicUsize,
        callback_calls: AtomicUsize,
        refund_callback_calls: AtomicUsize,
    }

    impl PaymentGateway for StubEnvGateway {
        fn channel(&self) -> &'static str {
            "wechat"
        }

        fn adapter(&self) -> &'static str {
            "wechat"
        }

        fn ensure_ready(&self) -> Result<(), AppError> {
            Ok(())
        }

        fn merchant(&self) -> (&str, &str) {
            ("ENV_MCH", "ENV_APPID")
        }

        fn prepay<'a>(
            &'a self,
            _request: &'a PrepayRequest,
        ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
            Box::pin(async move {
                self.prepay_calls.fetch_add(1, Ordering::SeqCst);
                Ok(PrepayParams {
                    time_stamp: "1700000000".to_owned(),
                    nonce_str: "env-nonce".to_owned(),
                    package: "env-package".to_owned(),
                    sign_type: "RSA".to_owned(),
                    pay_sign: "env-sign".to_owned(),
                })
            })
        }

        fn query<'a>(
            &'a self,
            _out_trade_no: &'a str,
        ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
            Box::pin(async move {
                self.query_calls.fetch_add(1, Ordering::SeqCst);
                Ok(ChannelQueryResult {
                    state: ChannelPaymentState::Closed,
                    transaction_id: Some("env-tx".to_owned()),
                    amount_cent: Some(1),
                    paid_at: None,
                })
            })
        }

        fn verify_and_decrypt<'a>(
            &'a self,
            _headers: &'a ChannelNotificationHeaders,
            _raw_body: &'a [u8],
        ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
            Box::pin(async move {
                self.callback_calls.fetch_add(1, Ordering::SeqCst);
                Err(AppError::AuthRequired)
            })
        }

        fn refund<'a>(
            &'a self,
            _request: &'a RefundRequest,
        ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
            Box::pin(async move {
                self.refund_calls.fetch_add(1, Ordering::SeqCst);
                Ok(ChannelRefundResult {
                    state: ChannelRefundState::Failed,
                    channel_refund_id: Some("env-refund".to_owned()),
                    fail_reason: None,
                })
            })
        }

        fn query_refund<'a>(
            &'a self,
            _out_refund_no: &'a str,
        ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
            Box::pin(async move {
                self.refund_query_calls.fetch_add(1, Ordering::SeqCst);
                Ok(ChannelRefundResult {
                    state: ChannelRefundState::Failed,
                    channel_refund_id: Some("env-refund-query".to_owned()),
                    fail_reason: None,
                })
            })
        }

        fn verify_refund_notification<'a>(
            &'a self,
            _headers: &'a ChannelNotificationHeaders,
            _raw_body: &'a [u8],
        ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
            Box::pin(async move {
                self.refund_callback_calls.fetch_add(1, Ordering::SeqCst);
                Err(AppError::AuthRequired)
            })
        }
    }

    fn gw_with(
        holder: Arc<SettingsSnapshotHolder>,
        env_gw: Arc<dyn PaymentGateway>,
        env_kind: DynamicEnvGatewayKind,
        transport: Arc<RecordingTransport>,
    ) -> DynamicPaymentGateway {
        DynamicPaymentGateway::with_transport(
            holder,
            env_gw,
            env_kind,
            DEFAULT_API_BASE,
            transport,
            Arc::new(FixedClock(fixed_now())),
        )
    }

    fn encrypt_resource(plain: &Value, key32: &str) -> Value {
        static NONCE_SEQ: AtomicUsize = AtomicUsize::new(1);
        let seq = NONCE_SEQ.fetch_add(1, Ordering::SeqCst);
        let nonce_str = format!("n{seq:011}");
        assert_eq!(nonce_str.len(), 12);
        let unbound =
            aead::UnboundKey::new(&aead::AES_256_GCM, key32.as_bytes()).expect("32-byte key");
        let key = aead::LessSafeKey::new(unbound);
        let mut in_out = plain.to_string().into_bytes();
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(
                nonce_str.as_bytes().try_into().expect("12 byte nonce"),
            ),
            aead::Aad::from(b"transaction"),
            &mut in_out,
        )
        .expect("seal resource");
        json!({
            "algorithm": "AEAD_AES_256_GCM",
            "ciphertext": BASE64.encode(&in_out),
            "nonce": nonce_str,
            "associated_data": "transaction",
        })
    }

    fn payment_body(plain: &Value, key32: &str) -> Vec<u8> {
        json!({
            "id": "evt-pay-1",
            "event_type": "TRANSACTION.SUCCESS",
            "resource": encrypt_resource(plain, key32),
        })
        .to_string()
        .into_bytes()
    }

    fn refund_body(plain: &Value, key32: &str) -> Vec<u8> {
        json!({
            "id": "evt-refund-1",
            "event_type": "REFUND.SUCCESS",
            "resource": encrypt_resource(plain, key32),
        })
        .to_string()
        .into_bytes()
    }

    fn payment_plain(mchid: &str, appid: &str) -> Value {
        json!({
            "mchid": mchid,
            "appid": appid,
            "out_trade_no": "B2BZF202612280001",
            "transaction_id": "42000099990001",
            "trade_state": "SUCCESS",
            "amount": { "total": 5200, "payer_total": 5200, "currency": "CNY" },
            "success_time": "2026-12-28T20:00:00+08:00",
        })
    }

    fn refund_plain(mchid: &str, appid: &str) -> Value {
        json!({
            "mchid": mchid,
            "appid": appid,
            "out_refund_no": "B2BTK202612280001",
            "refund_id": "5030000001",
            "refund_status": "SUCCESS",
            "amount": { "refund": 1000, "total": 5200 },
            "success_time": "2026-12-28T20:05:00+08:00",
        })
    }

    fn sign_headers(
        priv_key: &RsaPrivateKey,
        key_id: &str,
        ts: i64,
        body: &[u8],
    ) -> ChannelNotificationHeaders {
        let nonce = "cb-nonce-1";
        let message = format!(
            "{ts}\n{nonce}\n{}\n",
            std::str::from_utf8(body).expect("utf8")
        );
        let signature = SigningKey::<Sha256>::new(priv_key.clone())
            .try_sign(message.as_bytes())
            .expect("sign callback");
        ChannelNotificationHeaders {
            serial: Some(key_id.to_owned()),
            signature: Some(BASE64.encode(signature.to_bytes())),
            timestamp: Some(ts.to_string()),
            nonce: Some(nonce.to_owned()),
        }
    }

    fn assert_sig_401(err: &AppError) {
        assert_eq!(err.http_status(), 401, "expected 401, got {err:?}");
        assert_eq!(err.code(), "PAYMENT_CALLBACK_SIGNATURE_INVALID");
    }

    #[tokio::test]
    async fn breaker_blocks_prepay_and_refund_in_both_modes_but_not_query_or_callbacks() {
        for source_mode in [SourceMode::Db, SourceMode::Env] {
            let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
                1,
                source_mode,
                default_lease(),
                true,
            )));
            let transport = Arc::new(RecordingTransport::default());
            let stub = Arc::new(StubEnvGateway::default());
            let gw = gw_with(
                holder,
                stub.clone(),
                DynamicEnvGatewayKind::Wechat,
                transport.clone(),
            );

            let pre_err = gw
                .prepay(&prepay_request())
                .await
                .expect_err("breaker prepay");
            assert_eq!(pre_err.http_status(), 422);
            assert_eq!(pre_err.code(), "PAYMENT_CAPABILITY_NOT_READY");
            let details = pre_err.field_errors().expect("breaker details");
            assert_eq!(details.len(), 1);
            assert_eq!(details[0], FieldError::new("gateway", "breaker_on"));
            assert!(details[0].index.is_none());

            let ref_err = gw
                .refund(&refund_request())
                .await
                .expect_err("breaker refund");
            assert_eq!(ref_err.http_status(), 422);
            assert_eq!(ref_err.code(), "PAYMENT_CAPABILITY_NOT_READY");
            assert_eq!(
                ref_err.field_errors().expect("breaker refund details")[0],
                FieldError::new("gateway", "breaker_on")
            );

            assert_eq!(transport.count(), 0, "熔断时不得有任何渠道 HTTP 外呼");
            assert_eq!(stub.prepay_calls.load(Ordering::SeqCst), 0);
            assert_eq!(stub.refund_calls.load(Ordering::SeqCst), 0);

            // query / query_refund / callback / refund callback 不被熔断拦截。
            let q = gw
                .query("B2BZF202612280001")
                .await
                .expect("query not blocked");
            let after_query_transport = transport.count();
            let after_query_stub = stub.query_calls.load(Ordering::SeqCst);
            assert_eq!(
                after_query_transport + after_query_stub,
                1,
                "query 必须路由到一个后端执行"
            );
            if source_mode == SourceMode::Db {
                assert_eq!(q.state, ChannelPaymentState::Success);
                assert_eq!(q.transaction_id.as_deref(), Some("tx_lease_1"));
            } else {
                assert_eq!(q.state, ChannelPaymentState::Closed);
            }

            let rq = gw
                .query_refund("B2BTK202612280001")
                .await
                .expect("query_refund not blocked");
            assert!(matches!(
                rq.state,
                ChannelRefundState::Success | ChannelRefundState::Failed
            ));

            let now_ts = fixed_now().timestamp();
            let body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_CURRENT);
            let headers = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
            let cb = gw.verify_and_decrypt(&headers, &body).await;
            if source_mode == SourceMode::Db {
                let cb = cb.expect("callback not blocked");
                assert_eq!(cb.mchid, MCH_ID);
                assert_eq!(cb.appid, APPID);
                assert!(cb.success);
            } else {
                // env 模式委托 env_gateway：未被 breaker 拦截（到达 stub 并返回 stub 的 AuthRequired）。
                assert!(matches!(cb, Err(AppError::AuthRequired)));
                assert_eq!(stub.callback_calls.load(Ordering::SeqCst), 1);
            }

            let rbody = refund_body(&refund_plain(MCH_ID, APPID), APIV3_CURRENT);
            let rheaders = sign_headers(&keys().plat_b_priv, "PUB_KEY_B", now_ts, &rbody);
            let rcb = gw.verify_refund_notification(&rheaders, &rbody).await;
            if source_mode == SourceMode::Db {
                let rcb = rcb.expect("refund callback not blocked");
                assert_eq!(rcb.out_refund_no, "B2BTK202612280001");
                assert!(rcb.success);
                assert!(!rcb.failed);
            } else {
                assert!(matches!(rcb, Err(AppError::AuthRequired)));
                assert_eq!(stub.refund_callback_calls.load(Ordering::SeqCst), 1);
            }
        }
    }

    #[tokio::test]
    async fn gateway_disabled_with_payments_gateway_disabled_keeps_baseline_disabled_semantics() {
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Env,
            default_lease(),
            true,
        )));
        let transport = Arc::new(RecordingTransport::default());
        let gw = gw_with(
            holder,
            Arc::new(super::super::DisabledGateway),
            DynamicEnvGatewayKind::Disabled,
            transport.clone(),
        );

        let pre_err = gw.prepay(&prepay_request()).await.expect_err("breaker");
        assert_eq!(pre_err.code(), "PAYMENT_CAPABILITY_NOT_READY");
        assert_eq!(
            pre_err.field_errors().unwrap()[0],
            FieldError::new("gateway", "breaker_on")
        );
        // 非熔断对照：gateway_disabled=false 时 DisabledGateway prepay 是 PaymentChannelDisabled。
        let holder2 = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Env,
            default_lease(),
            false,
        )));
        let gw2 = gw_with(
            holder2,
            Arc::new(super::super::DisabledGateway),
            DynamicEnvGatewayKind::Disabled,
            transport.clone(),
        );
        let disabled_err = gw2.prepay(&prepay_request()).await.expect_err("disabled");
        assert_eq!(disabled_err.code(), "PAYMENT_CHANNEL_DISABLED");

        // E14/E15 保持 DisabledGateway 基线语义（假 Pending / 401 AUTH_REQUIRED），不被 breaker 改成真实外呼。
        let q = gw.query("ANY").await.expect("disabled query pending");
        assert_eq!(q.state, ChannelPaymentState::Pending);
        let cb_err = gw
            .verify_and_decrypt(&ChannelNotificationHeaders::default(), b"{}")
            .await
            .expect_err("disabled callback 401");
        assert_eq!(cb_err.code(), "AUTH_REQUIRED");
        assert_eq!(transport.count(), 0);
    }

    #[test]
    fn payment_lease_tracks_holder_snapshot_and_debug_redacts() {
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            10,
            SourceMode::Db,
            default_lease(),
            false,
        )));
        let transport = Arc::new(RecordingTransport::default());
        let gw1 = gw_with(
            holder.clone(),
            Arc::new(StubEnvGateway::default()),
            DynamicEnvGatewayKind::Wechat,
            transport.clone(),
        );
        let gw2 = gw_with(
            holder.clone(),
            Arc::new(StubEnvGateway::default()),
            DynamicEnvGatewayKind::Wechat,
            transport,
        );

        assert_eq!(gw1.payment_lease().mch_id, MCH_ID);
        assert_eq!(PaymentGateway::payment_lease(&gw1).unwrap().mch_id, MCH_ID);
        assert_eq!(gw1.snapshot_config_version(), Some(10));
        assert!(gw1.uses_db_lease());

        let mut next_lease = default_lease();
        next_lease.mch_id = "1900000888".to_owned();
        next_lease.effective_appid = "wxrotated0000001".to_owned();
        next_lease.notify_url =
            "https://mall2.example.com/api/v1/callbacks/wechatpay/order".to_owned();
        assert!(holder.replace_monotonic(make_snapshot(11, SourceMode::Db, next_lease, false,)));

        // 多实例共享同一 holder：另一个实例立即看到新 lease。
        assert_eq!(gw2.payment_lease().mch_id, "1900000888");
        assert_eq!(gw2.payment_lease().effective_appid, "wxrotated0000001");
        assert_eq!(
            gw2.current_merchant(),
            ("1900000888".to_owned(), "wxrotated0000001".to_owned())
        );
        // 老 trait 方法 merchant() 保持委托 env_gateway（借用引用兼容）。
        assert_eq!(gw2.merchant(), ("ENV_MCH", "ENV_APPID"));

        assert!(!holder.replace_monotonic(make_snapshot(
            9,
            SourceMode::Db,
            default_lease(),
            false,
        )));
        assert_eq!(gw1.payment_lease().mch_id, "1900000888");

        let dbg = format!("{gw1:?}");
        assert!(!dbg.contains(MCH_ID));
        assert!(!dbg.contains("1900000888"));
        assert!(!dbg.contains(APIV3_CURRENT));
        assert!(!dbg.contains(APIV3_PREVIOUS));
        assert!(!dbg.contains("BEGIN PRIVATE KEY"));
    }

    #[tokio::test]
    #[allow(clippy::vec_init_then_push)]
    async fn lease_callbacks_platform_key_windows_signatures_and_error_codes() {
        let now = fixed_now();
        let now_ts = now.timestamp();
        let mut lease = default_lease();
        lease.platform_keys.extend([
            platform_key(
                "PUB_KEY_NARROW",
                &keys().plat_a_pub_pem,
                now - ChronoDuration::seconds(60),
                now - ChronoDuration::seconds(20),
                "active",
            ),
            platform_key(
                "PUB_KEY_RETIRED",
                &keys().plat_a_pub_pem,
                now - ChronoDuration::hours(2),
                now + ChronoDuration::hours(2),
                "retired",
            ),
        ]);
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Db,
            lease,
            false,
        )));
        let gw = gw_with(
            holder,
            Arc::new(StubEnvGateway::default()),
            DynamicEnvGatewayKind::Wechat,
            Arc::new(RecordingTransport::default()),
        );

        // 1) 窗口内两把不同 key_id 各自签名通过；边界 ±300s 与 not_before 含端点通过。
        for (key_id, priv_key, ts) in [
            ("PUB_KEY_A", &keys().plat_a_priv, now_ts - 100),
            ("PUB_KEY_B", &keys().plat_b_priv, now_ts),
            ("PUB_KEY_B", &keys().plat_b_priv, now_ts - 300),
            ("PUB_KEY_B", &keys().plat_b_priv, now_ts + 300),
            ("PUB_KEY_NARROW", &keys().plat_a_priv, now_ts - 60),
            ("PUB_KEY_NARROW", &keys().plat_a_priv, now_ts - 21),
        ] {
            let body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_CURRENT);
            let headers = sign_headers(priv_key, key_id, ts, &body);
            let n = gw
                .verify_and_decrypt(&headers, &body)
                .await
                .unwrap_or_else(|e| panic!("{key_id} ts={ts} 应通过: {e:?}"));
            assert_eq!(n.out_trade_no, "B2BZF202612280001");
            assert_eq!(n.amount_cent, 5200);
            assert_eq!(n.mchid, MCH_ID);
            assert_eq!(n.appid, APPID);
            assert!(n.success);
        }

        // 2) 负向：全部 401 PAYMENT_CALLBACK_SIGNATURE_INVALID。
        let body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_CURRENT);
        let mut bad_cases = Vec::new();
        // 未信任 key_id
        bad_cases.push(sign_headers(
            &keys().plat_b_priv,
            "PUB_KEY_EVIL",
            now_ts,
            &body,
        ));
        // 用 B 私钥签名却冒充 A 的 key_id（不得回退尝试 B 公钥）
        bad_cases.push(sign_headers(
            &keys().plat_b_priv,
            "PUB_KEY_A",
            now_ts,
            &body,
        ));
        // 超出 300s 容差
        bad_cases.push(sign_headers(
            &keys().plat_a_priv,
            "PUB_KEY_A",
            now_ts - 301,
            &body,
        ));
        bad_cases.push(sign_headers(
            &keys().plat_a_priv,
            "PUB_KEY_A",
            now_ts + 301,
            &body,
        ));
        // retired status（即使 retired_after 在未来）
        bad_cases.push(sign_headers(
            &keys().plat_a_priv,
            "PUB_KEY_RETIRED",
            now_ts,
            &body,
        ));
        // ts < not_before 与 ts >= retired_after
        bad_cases.push(sign_headers(
            &keys().plat_a_priv,
            "PUB_KEY_NARROW",
            now_ts - 61,
            &body,
        ));
        bad_cases.push(sign_headers(
            &keys().plat_a_priv,
            "PUB_KEY_NARROW",
            now_ts - 20,
            &body,
        ));
        // 非法时间戳 / 空 serial / 缺 signature
        let mut non_int = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
        non_int.timestamp = Some("not-a-number".to_owned());
        bad_cases.push(non_int);
        let mut empty_serial = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
        empty_serial.serial = Some(String::new());
        bad_cases.push(empty_serial);
        let mut missing_sig = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
        missing_sig.signature = None;
        bad_cases.push(missing_sig);
        bad_cases.push(ChannelNotificationHeaders::default());

        for headers in bad_cases {
            let err = gw
                .verify_and_decrypt(&headers, &body)
                .await
                .expect_err("must reject signature");
            assert_sig_401(&err);
        }

        // 篡改报文（验签后多一个空格）：签名原文不匹配 → 401。
        let headers = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
        let mut tampered = body.clone();
        tampered.push(b' ');
        assert_sig_401(
            &gw.verify_and_decrypt(&headers, &tampered)
                .await
                .expect_err("tampered"),
        );
    }

    #[tokio::test]
    async fn lease_callbacks_previous_apiv3_window_and_payload_and_identity_codes() {
        let now_ts = fixed_now().timestamp();
        let lease = default_lease();
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Db,
            lease,
            false,
        )));
        let gw = gw_with(
            holder.clone(),
            Arc::new(StubEnvGateway::default()),
            DynamicEnvGatewayKind::Wechat,
            Arc::new(RecordingTransport::default()),
        );

        // previous APIv3 密钥可解（当前密钥解不开时回退一次）。
        let prev_body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_PREVIOUS);
        let headers = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &prev_body);
        let n = gw
            .verify_and_decrypt(&headers, &prev_body)
            .await
            .expect("previous apiv3 decrypt");
        assert_eq!(n.amount_cent, 5200);

        // 窗口轮换：新 current 可解、旧 current 成为 previous 可解、更老的 previous 过期不可解 → 400。
        let mut rotated = default_lease();
        rotated.apiv3_key = Some(APIV3_OTHER.to_owned().into());
        rotated.apiv3_previous_key = Some(APIV3_CURRENT.to_owned().into());
        assert!(holder.replace_monotonic(make_snapshot(2, SourceMode::Db, rotated, false)));

        for good_key in [APIV3_OTHER, APIV3_CURRENT] {
            let body = payment_body(&payment_plain(MCH_ID, APPID), good_key);
            let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
            assert!(gw.verify_and_decrypt(&h, &body).await.is_ok());
        }
        let expired_prev = payment_body(&payment_plain(MCH_ID, APPID), APIV3_PREVIOUS);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &expired_prev);
        let err = gw
            .verify_and_decrypt(&h, &expired_prev)
            .await
            .expect_err("expired previous must fail");
        assert_eq!(err.http_status(), 400);
        assert_eq!(err.code(), "PAYMENT_CALLBACK_PAYLOAD_INVALID");

        // 两把密钥都解不开（用第三把密钥加密并正常签名）→ 400 PAYLOAD_INVALID（不是 401 也不是 500）。
        let alien_key = "abababababababababababababababab";
        let alien_body = payment_body(&payment_plain(MCH_ID, APPID), alien_key);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &alien_body);
        let err = gw
            .verify_and_decrypt(&h, &alien_body)
            .await
            .expect_err("alien key must fail");
        assert_eq!(err.http_status(), 400);
        assert_eq!(err.code(), "PAYMENT_CALLBACK_PAYLOAD_INVALID");

        // 明文非合法 JSON → 400 PAYLOAD_INVALID。
        {
            let plain_text = b"this is not json at all";
            let nonce_bytes = *b"nonce-json01";
            assert_eq!(nonce_bytes.len(), 12);
            let unbound =
                aead::UnboundKey::new(&aead::AES_256_GCM, APIV3_OTHER.as_bytes()).unwrap();
            let key = aead::LessSafeKey::new(unbound);
            let mut in_out = plain_text.to_vec();
            key.seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce_bytes),
                aead::Aad::from(b"transaction"),
                &mut in_out,
            )
            .unwrap();
            let body = json!({
                "id": "evt-badjson",
                "event_type": "TRANSACTION.SUCCESS",
                "resource": {
                    "algorithm": "AEAD_AES_256_GCM",
                    "ciphertext": BASE64.encode(&in_out),
                    "nonce": std::str::from_utf8(&nonce_bytes).unwrap(),
                    "associated_data": "transaction",
                }
            })
            .to_string()
            .into_bytes();
            let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
            let err = gw
                .verify_and_decrypt(&h, &body)
                .await
                .expect_err("bad plaintext json");
            assert_eq!(err.http_status(), 400);
            assert_eq!(err.code(), "PAYMENT_CALLBACK_PAYLOAD_INVALID");
        }

        // mchid / appid 不匹配 → 400 PAYMENT_CALLBACK_IDENTITY_MISMATCH（各自独立用例）。
        let body_mch = payment_body(&payment_plain("OTHER_MCH", APPID), APIV3_OTHER);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body_mch);
        let err = gw
            .verify_and_decrypt(&h, &body_mch)
            .await
            .expect_err("mchid mismatch");
        assert_eq!(err.http_status(), 400);
        assert_eq!(err.code(), "PAYMENT_CALLBACK_IDENTITY_MISMATCH");

        let body_app = payment_body(&payment_plain(MCH_ID, "wx_other_appid"), APIV3_OTHER);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body_app);
        let err = gw
            .verify_and_decrypt(&h, &body_app)
            .await
            .expect_err("appid mismatch");
        assert_eq!(err.http_status(), 400);
        assert_eq!(err.code(), "PAYMENT_CALLBACK_IDENTITY_MISMATCH");

        // 退款回调：同一验签 / previous 解密 / 身份路径。
        let rbody = refund_body(&refund_plain(MCH_ID, APPID), APIV3_CURRENT);
        let rh = sign_headers(&keys().plat_b_priv, "PUB_KEY_B", now_ts, &rbody);
        let rn = gw
            .verify_refund_notification(&rh, &rbody)
            .await
            .expect("refund previous decrypt");
        assert_eq!(rn.out_refund_no, "B2BTK202612280001");
        assert_eq!(rn.amount_cent, Some(1000));
        assert!(rn.success);
        assert!(!rn.failed);

        let rbody_bad_id = refund_body(&refund_plain("WRONG_MCH", APPID), APIV3_OTHER);
        let rh = sign_headers(&keys().plat_b_priv, "PUB_KEY_B", now_ts, &rbody_bad_id);
        let rerr = gw
            .verify_refund_notification(&rh, &rbody_bad_id)
            .await
            .expect_err("refund identity mismatch");
        assert_eq!(rerr.http_status(), 400);
        assert_eq!(rerr.code(), "PAYMENT_CALLBACK_IDENTITY_MISMATCH");

        let rbody_prev_bad_sig = refund_body(&refund_plain(MCH_ID, APPID), APIV3_OTHER);
        let rh_wrong = sign_headers(
            &keys().plat_a_priv,
            "PUB_KEY_B",
            now_ts,
            &rbody_prev_bad_sig,
        );
        assert_sig_401(
            &gw.verify_refund_notification(&rh_wrong, &rbody_prev_bad_sig)
                .await
                .expect_err("refund wrong key sig"),
        );
    }

    #[tokio::test]
    async fn env_mode_and_non_wechat_kind_delegate_to_env_gateway() {
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Env,
            default_lease(),
            false,
        )));
        let transport = Arc::new(RecordingTransport::default());
        let stub = Arc::new(StubEnvGateway::default());
        let gw = gw_with(
            holder.clone(),
            stub.clone(),
            DynamicEnvGatewayKind::Wechat,
            transport.clone(),
        );

        let params = gw.prepay(&prepay_request()).await.expect("env prepay");
        assert_eq!(params.package, "env-package");
        assert_eq!(stub.prepay_calls.load(Ordering::SeqCst), 1);
        assert!(gw.current_lease_gateway().is_none());
        assert!(!gw.uses_db_lease());
        assert_eq!(
            gw.current_merchant(),
            ("ENV_MCH".to_owned(), "ENV_APPID".to_owned())
        );
        assert_eq!(PaymentGateway::payment_lease(&gw).unwrap().mch_id, MCH_ID);

        let r = gw.refund(&refund_request()).await.expect("env refund");
        assert_eq!(r.channel_refund_id.as_deref(), Some("env-refund"));
        assert_eq!(stub.refund_calls.load(Ordering::SeqCst), 1);

        let q = gw.query("NO").await.expect("env query");
        assert_eq!(q.state, ChannelPaymentState::Closed);
        assert_eq!(stub.query_calls.load(Ordering::SeqCst), 1);

        let now_ts = fixed_now().timestamp();
        let body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_CURRENT);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
        // env 模式下即便 lease 里有合法密钥也不用于回调，而是按基线 env_gateway 行为（此处 stub 401）。
        let err = gw
            .verify_and_decrypt(&h, &body)
            .await
            .expect_err("env stub returns 401");
        assert_eq!(err.code(), "AUTH_REQUIRED");
        assert_eq!(stub.callback_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            transport.count(),
            0,
            "env 模式不得触达 lease 网关 transport"
        );

        // source_mode=db 但 env_kind != Wechat（如 local）：同样不启用 lease 网关。
        let holder_local = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Db,
            default_lease(),
            false,
        )));
        let gw_local = gw_with(
            holder_local,
            stub.clone(),
            DynamicEnvGatewayKind::Local,
            transport.clone(),
        );
        assert!(gw_local.current_lease_gateway().is_none());
        let p = gw_local
            .prepay(&prepay_request())
            .await
            .expect("local prepay");
        assert_eq!(p.package, "env-package");
        assert_eq!(transport.count(), 0);
    }

    #[tokio::test]
    async fn lease_prepay_refund_use_snapshot_credentials_urls_and_rebuild_cache_on_rotation() {
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Db,
            default_lease(),
            false,
        )));
        let transport = Arc::new(RecordingTransport::default());
        let stub = Arc::new(StubEnvGateway::default());
        let gw = gw_with(
            holder.clone(),
            stub.clone(),
            DynamicEnvGatewayKind::Wechat,
            transport.clone(),
        );
        assert_eq!(gw.channel(), "wechat");
        assert_eq!(gw.adapter(), "wechat");
        assert_eq!(gw.current_lease_gateway().unwrap().adapter(), "wechat");

        let params = gw.prepay(&prepay_request()).await.expect("lease prepay");
        assert_eq!(params.package, "prepay_id=prepay_lease_1");
        assert_eq!(params.sign_type, "RSA");
        assert_eq!(stub.prepay_calls.load(Ordering::SeqCst), 0);

        let mch_pub = RsaPublicKey::from(&keys().merchant_priv);
        let pay_msg = format!(
            "{}\n{}\n{}\n{}\n",
            APPID, params.time_stamp, params.nonce_str, params.package
        );
        let pay_sig =
            Signature::try_from(BASE64.decode(&params.pay_sign).expect("base64").as_slice())
                .expect("sig bytes");
        VerifyingKey::<Sha256>::new(mch_pub)
            .verify(pay_msg.as_bytes(), &pay_sig)
            .expect("pay_sign 必须用 lease 商户私钥且 appid 为 effective_appid");

        let rf = gw.refund(&refund_request()).await.expect("lease refund");
        assert_eq!(rf.state, ChannelRefundState::Processing);

        {
            let seen = transport.seen.lock().expect("lock");
            assert_eq!(seen.len(), 2);
            let pre_req = &seen[0];
            let auth = pre_req
                .headers
                .iter()
                .find(|(k, _)| k == "Authorization")
                .map(|(_, v)| v.as_str())
                .expect("auth header");
            assert!(auth.contains(&format!("mchid=\"{MCH_ID}\"")), "{auth}");
            assert!(
                auth.contains(&format!("serial_no=\"{SERIAL_NO}\"")),
                "{auth}"
            );
            assert!(
                !auth.contains("PUB_KEY_A"),
                "Authorization 用商户证书序列号而非平台公钥 ID"
            );
            let body: Value = serde_json::from_str(pre_req.body.as_deref().unwrap()).unwrap();
            assert_eq!(body["mchid"], MCH_ID);
            assert_eq!(body["appid"], APPID);
            assert_eq!(
                body["notify_url"],
                format!("https://mall.example.com{ORDER_CALLBACK_PATH}")
            );

            let ref_req = &seen[1];
            let rbody: Value = serde_json::from_str(ref_req.body.as_deref().unwrap()).unwrap();
            assert_eq!(
                rbody["notify_url"],
                format!("https://mall.example.com{REFUND_CALLBACK_PATH}")
            );
        }

        // 同身份轮换 APIv3 密钥 + 改回调域名：缓存 key 变化触发重建，prepay 用新 notify_url，回调用新 key。
        let mut rotated = default_lease();
        rotated.apiv3_key = Some(APIV3_OTHER.to_owned().into());
        rotated.apiv3_previous_key = None;
        rotated.notify_url =
            "https://new-origin.example.com/api/v1/callbacks/wechatpay/order".to_owned();
        assert!(holder.replace_monotonic(make_snapshot(2, SourceMode::Db, rotated, false)));
        gw.prepay(&prepay_request()).await.expect("rotated prepay");
        {
            let seen = transport.seen.lock().expect("lock");
            let body: Value =
                serde_json::from_str(seen.last().unwrap().body.as_deref().unwrap()).unwrap();
            assert_eq!(
                body["notify_url"],
                "https://new-origin.example.com/api/v1/callbacks/wechatpay/order"
            );
        }
        let now_ts = fixed_now().timestamp();
        let body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_OTHER);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &body);
        assert!(gw.verify_and_decrypt(&h, &body).await.is_ok());
        // 旧 previous 已清空：用旧 APIV3_CURRENT 加密现在解不开 → 400 PAYLOAD_INVALID。
        let old_body = payment_body(&payment_plain(MCH_ID, APPID), APIV3_CURRENT);
        let h = sign_headers(&keys().plat_a_priv, "PUB_KEY_A", now_ts, &old_body);
        assert_eq!(
            gw.verify_and_decrypt(&h, &old_body)
                .await
                .expect_err("old key gone")
                .code(),
            "PAYMENT_CALLBACK_PAYLOAD_INVALID"
        );
    }

    #[tokio::test]
    async fn incomplete_lease_yields_422_config_incomplete_without_panic_or_env_fallback() {
        let mut lease = default_lease();
        lease.mch_private_key_pem = None;
        lease.apiv3_key = Some("too-short".to_owned().into());
        let holder = Arc::new(SettingsSnapshotHolder::new(make_snapshot(
            1,
            SourceMode::Db,
            lease,
            false,
        )));
        let transport = Arc::new(RecordingTransport::default());
        let stub = Arc::new(StubEnvGateway::default());
        let gw = gw_with(
            holder,
            stub.clone(),
            DynamicEnvGatewayKind::Wechat,
            transport.clone(),
        );

        for err in [
            gw.prepay(&prepay_request())
                .await
                .expect_err("prepay incomplete"),
            gw.refund(&refund_request())
                .await
                .expect_err("refund incomplete"),
            gw.query("B2BZF1").await.expect_err("query incomplete"),
        ] {
            assert_eq!(err.http_status(), 422);
            assert_eq!(err.code(), "PAYMENT_CONFIG_INCOMPLETE");
        }
        assert_eq!(stub.prepay_calls.load(Ordering::SeqCst), 0);
        assert_eq!(stub.refund_calls.load(Ordering::SeqCst), 0);
        assert_eq!(stub.query_calls.load(Ordering::SeqCst), 0);
        assert_eq!(transport.count(), 0);
    }

    #[test]
    fn wechat_from_lease_pem_accepts_pkcs1_and_pkcs8_and_checks_key_lengths() {
        let k = keys();
        let lease = default_lease();
        let transport = Arc::new(RecordingTransport::default());
        let clock = Arc::new(FixedClock(fixed_now()));
        let cfg = |api_key: &str| WechatpayConfig {
            mchid: lease.mch_id.clone(),
            appid: lease.effective_appid.clone(),
            serial_no: lease.mch_serial_no.clone(),
            private_key_path: PathBuf::new(),
            apiv3_key: api_key.to_owned(),
            platform_public_key_id: "PUB_KEY_A".to_owned(),
            platform_public_key_path: PathBuf::new(),
            api_base: DEFAULT_API_BASE.to_owned(),
            callback_time_window_secs: CALLBACK_TIME_WINDOW_SECS,
        };

        assert!(
            WechatGateway::from_lease_pem(
                cfg(APIV3_CURRENT),
                &k.merchant_priv_pkcs8_pem,
                &lease.platform_keys,
                Some(APIV3_PREVIOUS.to_owned()),
                transport.clone(),
                clock.clone(),
            )
            .is_ok()
        );
        assert!(
            WechatGateway::from_lease_pem(
                cfg(APIV3_CURRENT),
                &k.merchant_priv_pkcs1_pem,
                &lease.platform_keys,
                None,
                transport.clone(),
                clock.clone(),
            )
            .is_ok()
        );

        assert!(matches!(
            WechatGateway::from_lease_pem(
                cfg("short"),
                &k.merchant_priv_pkcs8_pem,
                &lease.platform_keys,
                None,
                transport.clone(),
                clock.clone(),
            ),
            Err(AppError::PaymentConfigIncomplete { .. })
        ));
        assert!(matches!(
            WechatGateway::from_lease_pem(
                cfg(APIV3_CURRENT),
                &k.merchant_priv_pkcs8_pem,
                &lease.platform_keys,
                Some("bad-prev".to_owned()),
                transport.clone(),
                clock.clone(),
            ),
            Err(AppError::PaymentConfigIncomplete { .. })
        ));
        assert!(matches!(
            WechatGateway::from_lease_pem(
                cfg(APIV3_CURRENT),
                "not a pem",
                &lease.platform_keys,
                None,
                transport.clone(),
                clock.clone(),
            ),
            Err(AppError::PaymentConfigIncomplete { .. })
        ));

        // 非法平台公钥 PEM → PlatformKeyInvalid。
        let mut bad_keys = lease.platform_keys.clone();
        bad_keys[0].public_key_pem = "not spki".to_owned();
        assert!(matches!(
            WechatGateway::from_lease_pem(
                cfg(APIV3_CURRENT),
                &k.merchant_priv_pkcs8_pem,
                &bad_keys,
                None,
                transport,
                clock,
            ),
            Err(AppError::PlatformKeyInvalid { .. })
        ));
    }
}
