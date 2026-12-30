//! 配置注入：全部来自环境变量，密钥不落仓库（见 `deploy/.env.example`）。

use std::net::SocketAddr;
use std::time::Duration;

use b2b_core::ShopTimeZone;

/// 日志输出形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// 本地开发可读文本。
    Pretty,
    /// 生产 JSON 行，便于采集。
    Json,
}

/// 运行环境。生产环境收紧：错误细节不外露、缺少必需配置直接启动失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Development,
    Production,
}

impl Environment {
    #[must_use]
    pub fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }
}

/// 支付渠道装配方式（M2-08，真实渠道 V4-B）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentGatewayKind {
    /// 本地网关：只用于开发/测试，生产装配直接报错。
    Local,
    /// 未接入真实渠道：发起支付返回 422 `PAYMENT_CHANNEL_DISABLED`，不谎称成功。
    Disabled,
    /// 微信支付 APIv3（公钥模式）：只有显式配置且凭据齐全才装配。
    Wechat,
}

/// 支付配置（密钥只从环境注入，`Debug` 不出密钥，AGENTS.md R9）。
#[derive(Clone, PartialEq, Eq)]
pub struct PaymentConfig {
    pub gateway: PaymentGatewayKind,
    /// 本地网关验签密钥；非本地网关时为空。
    pub local_secret: String,
    pub mchid: String,
    pub appid: String,
    /// 商户 API 证书序列号（`Authorization` 的 `serial_no`）。
    pub mch_serial_no: String,
    /// 商户 API 私钥 PEM 路径（只读挂载，不入仓）。
    pub private_key_path: String,
    /// APIv3 密钥（32 字节，回调解密用）。
    pub apiv3_key: String,
    /// 微信支付公钥 ID（`PUB_KEY_ID_...`）。
    pub platform_public_key_id: String,
    /// 微信支付公钥 PEM 路径。
    pub platform_public_key_path: String,
    /// 下单时下发给渠道的回调地址。
    pub notify_url: String,
    /// API 基地址（生产恒为官方域名）。
    pub api_base: String,
    /// 回调时间窗（秒）。
    pub callback_time_window_secs: i64,
}

impl PaymentConfig {
    /// 未接入渠道的默认形态（测试与开发默认值复用）。
    fn disabled() -> Self {
        Self {
            gateway: PaymentGatewayKind::Disabled,
            local_secret: String::new(),
            mchid: String::new(),
            appid: String::new(),
            mch_serial_no: String::new(),
            private_key_path: String::new(),
            apiv3_key: String::new(),
            platform_public_key_id: String::new(),
            platform_public_key_path: String::new(),
            notify_url: String::new(),
            api_base: b2b_adapters::payment::DEFAULT_API_BASE.to_owned(),
            callback_time_window_secs: b2b_adapters::payment::CALLBACK_TIME_WINDOW_SECS,
        }
    }
}

impl std::fmt::Debug for PaymentConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaymentConfig")
            .field("gateway", &self.gateway)
            .field("local_secret", &"<redacted>")
            .field("mchid", &self.mchid)
            .field("appid", &self.appid)
            .field("mch_serial_no", &self.mch_serial_no)
            .field("private_key_path", &"<redacted>")
            .field("apiv3_key", &"<redacted>")
            .field("platform_public_key_id", &self.platform_public_key_id)
            .field("platform_public_key_path", &self.platform_public_key_path)
            .field("notify_url", &self.notify_url)
            .field("api_base", &self.api_base)
            .field("callback_time_window_secs", &self.callback_time_window_secs)
            .finish()
    }
}

/// 运行期配置。
///
/// `Debug` 手写实现：`DATABASE_URL` 含口令，打印配置时必须脱敏（AGENTS.md R9）。
#[derive(Clone)]
pub struct Config {
    /// 监听地址，默认 `0.0.0.0:8080`。
    pub bind: SocketAddr,
    /// 独立 metrics 监听地址，默认 `127.0.0.1:9090`（只回环；需要内网抓取时显式覆盖）。
    pub metrics_bind: SocketAddr,
    /// 运行环境（`APP_ENV`，默认 development）。
    pub environment: Environment,
    /// 数据库连接串（含口令，只从环境注入）。
    pub database_url: String,
    /// 连接池上限，ADR-001 §5 建议交互 24。
    pub db_max_connections: u32,
    /// readiness 探针超时。
    pub db_health_timeout: Duration,
    /// 店铺时区：业务日期按它折算（不看 UTC 日期）。
    pub shop_tz: ShopTimeZone,
    pub log_format: LogFormat,
    /// 是否采信网关注入的 `X-Request-Id`（安全复核 L1）。
    ///
    /// 默认 false：入站编号直接丢弃、由服务端生成；只有部署在可信网关之后
    /// 并显式设置 `B2B_TRUST_GATEWAY_REQUEST_ID=1` 时才沿用。
    pub trust_gateway_request_id: bool,
    /// 支付渠道配置（M2-08）。
    pub payment: PaymentConfig,
    /// 凭据主密钥环（B3/S7）：只从环境变量注入，不入库、不入仓、`Debug` 不出密钥。
    pub secrets: b2b_core::SecretCipher,
    /// F1/F2 配置写栅栏（`SETTINGS_WRITE_FENCE`：off/rolling/rollback，默认 off，进程启动读取）。
    pub write_fence: b2b_core::settings_config::WriteFenceMode,
    /// 出站支付/退款熔断（`PAYMENT_OUTBOUND_BREAKER`：on/off，默认 off）。
    pub outbound_breaker_on: bool,
    /// 对外回调 origin（`PUBLIC_BASE_URL` canonical 归一结果；生产必填 https）。
    pub public_base_url: String,
    /// 草稿/发布幂等 HMAC 密钥（首项为当前 active 键，其后为轮换旧键；只从环境注入）。
    pub idempotency_hmac_keys: Vec<String>,
}

impl Config {
    /// 从环境变量读取配置；缺失项使用本地开发默认值。
    pub fn from_env() -> Result<Self, ConfigError> {
        let bind = match std::env::var("APP_BIND") {
            Ok(raw) => raw
                .parse::<SocketAddr>()
                .map_err(|err| ConfigError::Invalid("APP_BIND", err.to_string()))?,
            Err(_) => SocketAddr::from(([0, 0, 0, 0], 8080)),
        };

        let metrics_bind = resolve_metrics_bind(std::env::var("METRICS_BIND_ADDR").ok())?;

        let environment = match std::env::var("APP_ENV").as_deref() {
            Ok("production") | Ok("prod") => Environment::Production,
            Ok("development") | Ok("dev") | Err(_) => Environment::Development,
            Ok(other) => {
                return Err(ConfigError::Invalid(
                    "APP_ENV",
                    format!("只接受 production / development，收到 {other}"),
                ));
            }
        };

        let database_url = resolve_database_url(environment, std::env::var("DATABASE_URL").ok())?;

        let db_max_connections = match std::env::var("DB_MAX_CONNECTIONS") {
            Ok(raw) => raw
                .parse::<u32>()
                .map_err(|err| ConfigError::Invalid("DB_MAX_CONNECTIONS", err.to_string()))?,
            Err(_) => 24,
        };

        // 业务日期按店铺时区折算；中国区无夏令时，用固定偏移表达。
        let shop_tz = match std::env::var("SHOP_TZ_OFFSET_MINUTES") {
            Ok(raw) => {
                let minutes = raw.parse::<i32>().map_err(|err| {
                    ConfigError::Invalid("SHOP_TZ_OFFSET_MINUTES", err.to_string())
                })?;
                ShopTimeZone::from_offset_minutes(minutes).ok_or_else(|| {
                    ConfigError::Invalid(
                        "SHOP_TZ_OFFSET_MINUTES",
                        format!("偏移超出 ±24h：{minutes}"),
                    )
                })?
            }
            Err(_) => ShopTimeZone::default_cn(),
        };

        let log_format = match std::env::var("LOG_FORMAT").as_deref() {
            Ok("json") => LogFormat::Json,
            Ok("pretty") | Err(_) => LogFormat::Pretty,
            Ok(other) => {
                return Err(ConfigError::Invalid(
                    "LOG_FORMAT",
                    format!("只接受 json / pretty，收到 {other}"),
                ));
            }
        };

        let trust_gateway_request_id =
            match std::env::var("B2B_TRUST_GATEWAY_REQUEST_ID").as_deref() {
                Ok("1") | Ok("true") => true,
                Ok("0") | Ok("false") | Err(_) => false,
                Ok(other) => {
                    return Err(ConfigError::Invalid(
                        "B2B_TRUST_GATEWAY_REQUEST_ID",
                        format!("只接受 1/0/true/false，收到 {other}"),
                    ));
                }
            };

        let write_fence = b2b_core::settings_config::WriteFenceMode::from_env_value(
            std::env::var("SETTINGS_WRITE_FENCE").ok().as_deref(),
        )
        .map_err(|msg| ConfigError::Invalid("SETTINGS_WRITE_FENCE", msg))?;
        let outbound_breaker_on = b2b_core::settings_config::parse_outbound_breaker(
            std::env::var("PAYMENT_OUTBOUND_BREAKER").ok().as_deref(),
        )
        .map_err(|msg| ConfigError::Invalid("PAYMENT_OUTBOUND_BREAKER", msg))?;
        let public_base_url =
            resolve_public_base_url(environment, std::env::var("PUBLIC_BASE_URL").ok())?;
        let idempotency_hmac_keys = resolve_hmac_keys(environment, |key| std::env::var(key).ok())?;

        Ok(Self {
            bind,
            metrics_bind,
            environment,
            database_url,
            db_max_connections,
            db_health_timeout: Duration::from_millis(500),
            shop_tz,
            log_format,
            trust_gateway_request_id,
            payment: resolve_payment_config(environment, |key| std::env::var(key).ok())?,
            secrets: resolve_secrets_cipher(|key| std::env::var(key).ok())?,
            write_fence,
            outbound_breaker_on,
            public_base_url,
            idempotency_hmac_keys,
        })
    }
}

/// 凭据主密钥环境变量名（部署侧注入；不入库、不入仓）。
pub const SECRETS_MASTER_KEY_ENV: &str = "APP_SECRETS_MASTER_KEY";
/// 当前 active 主密钥版本（默认 1）。
pub const SECRETS_MASTER_KEY_VERSION_ENV: &str = "APP_SECRETS_MASTER_KEY_VERSION";
/// 轮换时保留的旧密钥：逗号分隔 `version:base64`（只用于解密既有密文）。
pub const SECRETS_OLD_KEYS_ENV: &str = "APP_SECRETS_OLD_KEYS";

/// 解析凭据主密钥环：缺失主密钥即启动失败（fail-closed），错误信息不含密钥内容。
fn resolve_secrets_cipher(
    read: impl Fn(&str) -> Option<String>,
) -> Result<b2b_core::SecretCipher, ConfigError> {
    let active_version = match read(SECRETS_MASTER_KEY_VERSION_ENV) {
        Some(raw) if !raw.trim().is_empty() => {
            let parsed = raw.trim().parse::<i16>().map_err(|_| {
                ConfigError::Invalid(SECRETS_MASTER_KEY_VERSION_ENV, "必须是正整数".to_owned())
            })?;
            if parsed < b2b_core::secrets::SECRET_KEY_VERSION_MIN {
                return Err(ConfigError::Invalid(
                    SECRETS_MASTER_KEY_VERSION_ENV,
                    "必须是正整数".to_owned(),
                ));
            }
            parsed
        }
        _ => 1,
    };

    let raw_master = read(SECRETS_MASTER_KEY_ENV)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or(ConfigError::MissingSecretsKey)?;
    let active_key = decode_secret_key(SECRETS_MASTER_KEY_ENV, &raw_master)?;

    let mut keys = vec![(active_version, active_key)];
    if let Some(raw_old) = read(SECRETS_OLD_KEYS_ENV)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        for item in raw_old.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let Some((version_raw, key_raw)) = item.split_once(':') else {
                return Err(ConfigError::Invalid(
                    SECRETS_OLD_KEYS_ENV,
                    "旧密钥格式必须为 version:base64（逗号分隔）".to_owned(),
                ));
            };
            let version = version_raw.trim().parse::<i16>().map_err(|_| {
                ConfigError::Invalid(SECRETS_OLD_KEYS_ENV, "旧密钥版本必须是正整数".to_owned())
            })?;
            if version < b2b_core::secrets::SECRET_KEY_VERSION_MIN {
                return Err(ConfigError::Invalid(
                    SECRETS_OLD_KEYS_ENV,
                    "旧密钥版本必须是正整数".to_owned(),
                ));
            }
            if version == active_version {
                return Err(ConfigError::Invalid(
                    SECRETS_OLD_KEYS_ENV,
                    "旧密钥版本不得与当前版本相同".to_owned(),
                ));
            }
            let key = decode_secret_key(SECRETS_OLD_KEYS_ENV, key_raw.trim())?;
            keys.push((version, key));
        }
    }

    b2b_core::SecretCipher::new(active_version, keys).map_err(|_| {
        ConfigError::Invalid(
            SECRETS_MASTER_KEY_ENV,
            "主密钥环非法（版本重复或缺少当前版本）".to_owned(),
        )
    })
}

fn decode_secret_key(
    env_name: &'static str,
    encoded: &str,
) -> Result<[u8; b2b_core::secrets::SECRET_KEY_BYTES], ConfigError> {
    use base64::Engine as _;

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| {
            ConfigError::Invalid(
                env_name,
                "必须是 32 字节密钥的标准 base64（可用 openssl rand -base64 32 生成）".to_owned(),
            )
        })?;
    bytes.try_into().map_err(|_| {
        ConfigError::Invalid(
            env_name,
            "解码后必须恰好 32 字节（AES-256 主密钥）".to_owned(),
        )
    })
}

/// `PUBLIC_BASE_URL`：生产缺失或非 canonical https 启动 fail-closed；非生产缺省 `http://127.0.0.1:8080`。
fn resolve_public_base_url(
    environment: Environment,
    raw: Option<String>,
) -> Result<String, ConfigError> {
    let candidate = match raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
        Some(value) => value,
        None if environment.is_production() => {
            return Err(ConfigError::Missing("PUBLIC_BASE_URL"));
        }
        None => "http://127.0.0.1:8080".to_owned(),
    };
    b2b_core::settings_config::canonical_origin(&candidate, environment.is_production())
        .map_err(|_| {
            ConfigError::Invalid(
                "PUBLIC_BASE_URL",
                "必须是符合 R2.6.1 规则的 canonical origin（生产仅 https；非生产 http 限 localhost/127.0.0.1）"
                    .to_owned(),
            )
        })
}

/// `IDEMPOTENCY_HMAC_KEY`（≥32 字节）与轮换旧键 `IDEMPOTENCY_HMAC_OLD_KEYS`；生产缺失/不足长启动失败。
fn resolve_hmac_keys(
    environment: Environment,
    read: impl Fn(&str) -> Option<String>,
) -> Result<Vec<String>, ConfigError> {
    let active = read("IDEMPOTENCY_HMAC_KEY")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let active = match active {
        Some(key) => key,
        None if environment.is_production() => {
            return Err(ConfigError::Missing("IDEMPOTENCY_HMAC_KEY"));
        }
        None => "test-idempotency-hmac-key-0001".to_owned(),
    };
    if environment.is_production() && active.len() < 32 {
        return Err(ConfigError::Invalid(
            "IDEMPOTENCY_HMAC_KEY",
            "生产长度必须不少于 32 字节（错误信息不回显密钥内容）".to_owned(),
        ));
    }
    let mut keys = vec![active];
    if let Some(raw_old) = read("IDEMPOTENCY_HMAC_OLD_KEYS") {
        for item in raw_old.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if environment.is_production() && item.len() < 32 {
                return Err(ConfigError::Invalid(
                    "IDEMPOTENCY_HMAC_OLD_KEYS",
                    "旧键生产长度必须不少于 32 字节（错误信息不回显密钥内容）".to_owned(),
                ));
            }
            keys.push(item.to_owned());
        }
    }
    Ok(keys)
}

/// metrics 监听默认只绑定回环，避免匿名聚合查询暴露到公网/局域网。
fn resolve_metrics_bind(raw: Option<String>) -> Result<SocketAddr, ConfigError> {
    match raw {
        Some(value) if !value.trim().is_empty() => value
            .trim()
            .parse::<SocketAddr>()
            .map_err(|err| ConfigError::Invalid("METRICS_BIND_ADDR", err.to_string())),
        _ => Ok(SocketAddr::from(([127, 0, 0, 1], 9090))),
    }
}

/// 支付网关来源规则：
/// - 开发默认 `local`（本地网关，假密钥）；
/// - 生产默认 `disabled`，显式配置 `local` 直接启动失败（M2-08）；
/// - `wechat` 必须显式配置且凭据齐全（V4-B），缺一项即启动失败，不做「半配置降级」。
fn resolve_payment_config(
    environment: Environment,
    read: impl Fn(&str) -> Option<String>,
) -> Result<PaymentConfig, ConfigError> {
    let raw = read("PAYMENT_GATEWAY").filter(|value| !value.trim().is_empty());
    let gateway = match raw.as_deref() {
        Some("local") => PaymentGatewayKind::Local,
        Some("disabled") => PaymentGatewayKind::Disabled,
        Some("wechat") => PaymentGatewayKind::Wechat,
        Some(other) => {
            return Err(ConfigError::Invalid(
                "PAYMENT_GATEWAY",
                format!("只接受 local / disabled / wechat，收到 {other}"),
            ));
        }
        None => {
            if environment.is_production() {
                PaymentGatewayKind::Disabled
            } else {
                PaymentGatewayKind::Local
            }
        }
    };

    match (gateway, environment.is_production()) {
        (PaymentGatewayKind::Local, true) => Err(ConfigError::Invalid(
            "PAYMENT_GATEWAY",
            "生产环境不允许装配本地支付网关（真实渠道请用 wechat）".to_owned(),
        )),
        (PaymentGatewayKind::Local, false) => {
            let secret = read("PAYMENT_LOCAL_SECRET")
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "local-dev-payment-secret".to_owned());
            Ok(PaymentConfig {
                gateway,
                local_secret: secret,
                mchid: read("PAYMENT_MCH_ID")
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "LOCALMCHID".to_owned()),
                appid: read("PAYMENT_APP_ID")
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "LOCALAPPID".to_owned()),
                ..PaymentConfig::disabled()
            })
        }
        (PaymentGatewayKind::Disabled, _) => Ok(PaymentConfig {
            mchid: read("PAYMENT_MCH_ID").unwrap_or_default(),
            appid: read("PAYMENT_APP_ID").unwrap_or_default(),
            ..PaymentConfig::disabled()
        }),
        (PaymentGatewayKind::Wechat, _) => resolve_wechat_config(environment, &read),
    }
}

/// 真实微信支付配置：全部为必需项，缺一项就启动失败。
///
/// 宁可起不来，也不要「商户号空着跑起来」——`matches_channel` 在商户号/AppID 双空时
/// 会跳过一致性比对，真实渠道下等于把金额校验也让掉（见 `workflows/src/funds.rs`）。
fn resolve_wechat_config(
    environment: Environment,
    read: &impl Fn(&str) -> Option<String>,
) -> Result<PaymentConfig, ConfigError> {
    let required = |key: &'static str| -> Result<String, ConfigError> {
        read(key)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or(ConfigError::Missing(key))
    };

    let mchid = required("PAYMENT_MCH_ID")?;
    let appid = required("PAYMENT_APP_ID")?;
    let mch_serial_no = required("PAYMENT_MCH_SERIAL_NO")?;
    let private_key_path = required("PAYMENT_PRIVATE_KEY_PATH")?;
    let apiv3_key = required("PAYMENT_APIV3_KEY")?;
    let platform_public_key_id = required("PAYMENT_PLATFORM_PUBLIC_KEY_ID")?;
    let platform_public_key_path = required("PAYMENT_PLATFORM_PUBLIC_KEY_PATH")?;
    let notify_url = required("PAYMENT_NOTIFY_URL")?;

    if apiv3_key.len() != 32 {
        return Err(ConfigError::Invalid(
            "PAYMENT_APIV3_KEY",
            format!("必须是 32 字节，收到 {} 字节", apiv3_key.len()),
        ));
    }
    if environment.is_production() && !notify_url.starts_with("https://") {
        return Err(ConfigError::Invalid(
            "PAYMENT_NOTIFY_URL",
            "生产回调地址必须是 https://".to_owned(),
        ));
    }

    // 联调期允许指向本地 mock 服务；生产只允许官方域名，避免流量被静默代理。
    let api_base = match read("PAYMENT_API_BASE")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        Some(base) => {
            if environment.is_production() && base != b2b_adapters::payment::DEFAULT_API_BASE {
                return Err(ConfigError::Invalid(
                    "PAYMENT_API_BASE",
                    "生产环境不允许改写微信支付 API 域名".to_owned(),
                ));
            }
            base
        }
        None => b2b_adapters::payment::DEFAULT_API_BASE.to_owned(),
    };

    Ok(PaymentConfig {
        gateway: PaymentGatewayKind::Wechat,
        mchid,
        appid,
        mch_serial_no,
        private_key_path,
        apiv3_key,
        platform_public_key_id,
        platform_public_key_path,
        notify_url,
        api_base,
        callback_time_window_secs: b2b_adapters::payment::CALLBACK_TIME_WINDOW_SECS,
        ..PaymentConfig::disabled()
    })
}

/// 配置错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("环境变量 {0} 取值非法：{1}")]
    Invalid(&'static str, String),
    #[error("生产环境必须显式设置环境变量 {0}（不使用默认值，避免连错库）")]
    Missing(&'static str),
    #[error(
        "必须设置 {SECRETS_MASTER_KEY_ENV}（32 字节 base64 主密钥，可用 `openssl rand -base64 32` 生成）；缺失时拒绝启动（fail-closed）"
    )]
    MissingSecretsKey,
}

/// 连接串的来源规则：生产必须显式注入，开发允许本地默认值。
fn resolve_database_url(
    environment: Environment,
    value: Option<String>,
) -> Result<String, ConfigError> {
    let value = value.filter(|url| !url.trim().is_empty());

    match (value, environment.is_production()) {
        (Some(url), _) => Ok(url),
        (None, true) => Err(ConfigError::Missing("DATABASE_URL")),
        (None, false) => Ok("postgres://b2b_app@127.0.0.1:5432/b2b".to_owned()),
    }
}

/// 连接串脱敏：保留 scheme、账号、主机与库名，口令一律替换为 `***`。
fn redact_database_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "<脱敏>".to_owned();
    };
    let Some((userinfo, host)) = rest.rsplit_once('@') else {
        return format!("{scheme}://{rest}");
    };
    let user = userinfo.split(':').next().unwrap_or("");
    format!("{scheme}://{user}:***@{host}")
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("bind", &self.bind)
            .field("metrics_bind", &self.metrics_bind)
            .field("environment", &self.environment)
            .field("database_url", &redact_database_url(&self.database_url))
            .field("db_max_connections", &self.db_max_connections)
            .field("db_health_timeout", &self.db_health_timeout)
            .field("shop_tz", &self.shop_tz)
            .field("log_format", &self.log_format)
            .field("payment", &self.payment)
            .field("secrets", &"<redacted>")
            .field("write_fence", &self.write_fence)
            .field("outbound_breaker_on", &self.outbound_breaker_on)
            .field("public_base_url", &self.public_base_url)
            .field("idempotency_hmac_keys", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_payment() -> PaymentConfig {
        PaymentConfig {
            gateway: PaymentGatewayKind::Local,
            local_secret: "local-dev-payment-secret".to_owned(),
            mchid: "LOCALMCHID".to_owned(),
            appid: "LOCALAPPID".to_owned(),
            ..PaymentConfig::disabled()
        }
    }

    #[test]
    fn defaults_are_local_friendly() {
        // 只验证默认值构造路径，不依赖进程环境（CI 上环境变量可能已被外部设置）。
        let config = Config {
            bind: SocketAddr::from(([0, 0, 0, 0], 8080)),
            metrics_bind: SocketAddr::from(([127, 0, 0, 1], 9090)),
            environment: Environment::Development,
            database_url: "postgres://b2b_app@127.0.0.1:5432/b2b".to_owned(),
            db_max_connections: 24,
            db_health_timeout: Duration::from_millis(500),
            shop_tz: ShopTimeZone::default_cn(),
            log_format: LogFormat::Pretty,
            trust_gateway_request_id: false,
            payment: local_payment(),
            secrets: b2b_core::SecretCipher::from_single_key(1, [7; 32]).expect("测试主密钥"),
            write_fence: b2b_core::settings_config::WriteFenceMode::Off,
            outbound_breaker_on: false,
            public_base_url: "https://mall.example.com".to_owned(),
            idempotency_hmac_keys: vec!["test-idempotency-hmac-key-0001".to_owned()],
        };

        assert_eq!(config.bind.port(), 8080);
        assert_eq!(config.log_format, LogFormat::Pretty);
        assert!(!config.trust_gateway_request_id);
        assert_eq!(config.payment.gateway, PaymentGatewayKind::Local);
    }

    fn sample_config(database_url: &str) -> Config {
        Config {
            bind: SocketAddr::from(([0, 0, 0, 0], 8080)),
            metrics_bind: SocketAddr::from(([127, 0, 0, 1], 9090)),
            environment: Environment::Production,
            database_url: database_url.to_owned(),
            db_max_connections: 24,
            db_health_timeout: Duration::from_millis(500),
            shop_tz: ShopTimeZone::default_cn(),
            log_format: LogFormat::Json,
            trust_gateway_request_id: false,
            payment: local_payment(),
            secrets: b2b_core::SecretCipher::from_single_key(1, [7; 32]).expect("测试主密钥"),
            write_fence: b2b_core::settings_config::WriteFenceMode::Off,
            outbound_breaker_on: false,
            public_base_url: "https://mall.example.com".to_owned(),
            idempotency_hmac_keys: vec!["test-idempotency-hmac-key-0001".to_owned()],
        }
    }

    #[test]
    fn metrics_bind_defaults_to_loopback_and_validates_override() {
        assert_eq!(
            resolve_metrics_bind(None).expect("默认 metrics 地址"),
            SocketAddr::from(([127, 0, 0, 1], 9090))
        );
        assert_eq!(
            resolve_metrics_bind(Some("127.0.0.1:9191".to_owned())).expect("覆盖 metrics 地址"),
            SocketAddr::from(([127, 0, 0, 1], 9191))
        );
        assert!(resolve_metrics_bind(Some("not-an-addr".to_owned())).is_err());
    }

    #[test]
    fn debug_output_redacts_database_password() {
        let rendered = format!(
            "{:?}",
            sample_config("postgres://b2b_login:s3cret_pw@postgres:5432/b2b")
        );

        assert!(
            !rendered.contains("s3cret_pw"),
            "Debug 输出泄露了口令：{rendered}"
        );
        assert!(
            rendered.contains("b2b_login:***@postgres:5432/b2b"),
            "应保留账号与主机、仅替换口令：{rendered}"
        );
    }

    #[test]
    fn debug_output_redacts_payment_secret() {
        let rendered = format!("{:?}", local_payment());
        assert!(
            !rendered.contains("local-dev-payment-secret"),
            "Debug 输出泄露了支付密钥：{rendered}"
        );
        assert!(
            rendered.contains("\"<redacted>\""),
            "密钥字段应替换为 <redacted>：{rendered}"
        );
    }

    #[test]
    fn local_gateway_is_rejected_in_production() {
        let error = resolve_payment_config(Environment::Production, |key| match key {
            "PAYMENT_GATEWAY" => Some("local".to_owned()),
            _ => None,
        })
        .unwrap_err();
        assert_eq!(
            error,
            ConfigError::Invalid(
                "PAYMENT_GATEWAY",
                "生产环境不允许装配本地支付网关（真实渠道请用 wechat）".to_owned()
            )
        );

        // 生产未显式配置 → 未接入真实渠道（不谎称成功），启动不失败。
        let config = resolve_payment_config(Environment::Production, |_| None).expect("生产可启动");
        assert_eq!(config.gateway, PaymentGatewayKind::Disabled);

        // 开发未显式配置 → 本地网关。
        let config = resolve_payment_config(Environment::Development, |_| None).expect("开发默认");
        assert_eq!(config.gateway, PaymentGatewayKind::Local);
        assert!(!config.local_secret.is_empty());
        // 本地网关不带真实凭据，回调地址也为空（绝不猜一个线上域名）。
        assert!(config.notify_url.is_empty());
        assert!(config.apiv3_key.is_empty());
    }

    /// 一份「凭据齐全」的微信支付环境变量（全部是占位值，不是真实凭据）。
    fn wechat_env() -> std::collections::HashMap<&'static str, String> {
        std::collections::HashMap::from([
            ("PAYMENT_GATEWAY", "wechat".to_owned()),
            ("PAYMENT_MCH_ID", "1900000001".to_owned()),
            ("PAYMENT_APP_ID", "wxtest0000000001".to_owned()),
            ("PAYMENT_MCH_SERIAL_NO", "SERIAL0001".to_owned()),
            (
                "PAYMENT_PRIVATE_KEY_PATH",
                "/run/secrets/apiclient_key.pem".to_owned(),
            ),
            (
                "PAYMENT_APIV3_KEY",
                "0123456789abcdef0123456789abcdef".to_owned(),
            ),
            (
                "PAYMENT_PLATFORM_PUBLIC_KEY_ID",
                "PUB_KEY_ID_TEST".to_owned(),
            ),
            (
                "PAYMENT_PLATFORM_PUBLIC_KEY_PATH",
                "/run/secrets/wechatpay_pub_key.pem".to_owned(),
            ),
            (
                "PAYMENT_NOTIFY_URL",
                "https://mall.example.com/api/v1/callbacks/wechatpay/order".to_owned(),
            ),
        ])
    }

    fn read_map(
        env: std::collections::HashMap<&'static str, String>,
    ) -> impl Fn(&str) -> Option<String> {
        move |key| env.get(key).cloned()
    }

    #[test]
    fn wechat_gateway_requires_every_credential() {
        let full = wechat_env();
        let config = resolve_payment_config(Environment::Production, read_map(full.clone()))
            .expect("齐全可启动");
        assert_eq!(config.gateway, PaymentGatewayKind::Wechat);
        assert_eq!(config.mchid, "1900000001");
        assert_eq!(
            config.notify_url,
            "https://mall.example.com/api/v1/callbacks/wechatpay/order"
        );
        assert_eq!(config.api_base, b2b_adapters::payment::DEFAULT_API_BASE);
        assert_eq!(config.callback_time_window_secs, 300);
        // Debug 不得回显 APIv3 密钥
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("0123456789abcdef0123456789abcdef"));

        // 逐项缺失都必须启动失败（不做半配置降级）
        for key in [
            "PAYMENT_MCH_ID",
            "PAYMENT_APP_ID",
            "PAYMENT_MCH_SERIAL_NO",
            "PAYMENT_PRIVATE_KEY_PATH",
            "PAYMENT_APIV3_KEY",
            "PAYMENT_PLATFORM_PUBLIC_KEY_ID",
            "PAYMENT_PLATFORM_PUBLIC_KEY_PATH",
            "PAYMENT_NOTIFY_URL",
        ] {
            let mut broken = wechat_env();
            broken.remove(key);
            assert_eq!(
                resolve_payment_config(Environment::Production, read_map(broken)),
                Err(ConfigError::Missing(key)),
                "{key} 缺失必须在启动期失败"
            );
        }
    }

    #[test]
    fn wechat_gateway_rejects_bad_key_and_plain_http_notify() {
        let mut env = wechat_env();
        env.insert("PAYMENT_APIV3_KEY", "too-short".to_owned());
        assert!(matches!(
            resolve_payment_config(Environment::Production, read_map(env)),
            Err(ConfigError::Invalid("PAYMENT_APIV3_KEY", _))
        ));

        let mut env = wechat_env();
        env.insert(
            "PAYMENT_NOTIFY_URL",
            "http://mall.example.com/api/v1/callbacks/wechatpay/order".to_owned(),
        );
        assert!(matches!(
            resolve_payment_config(Environment::Production, read_map(env)),
            Err(ConfigError::Invalid("PAYMENT_NOTIFY_URL", _))
        ));

        // 生产不允许把 API 域名改成代理；非生产允许（联调用本地 mock）。
        let mut env = wechat_env();
        env.insert("PAYMENT_API_BASE", "http://127.0.0.1:9099".to_owned());
        assert!(matches!(
            resolve_payment_config(Environment::Production, read_map(env.clone())),
            Err(ConfigError::Invalid("PAYMENT_API_BASE", _))
        ));
        let config = resolve_payment_config(Environment::Development, read_map(env))
            .expect("联调允许本地 mock");
        assert_eq!(config.api_base, "http://127.0.0.1:9099");
    }

    fn b64(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn secrets_master_key_is_required_and_fail_closed() {
        let error = resolve_secrets_cipher(|_| None).unwrap_err();
        assert!(matches!(error, ConfigError::MissingSecretsKey));
        assert!(
            error.to_string().contains("APP_SECRETS_MASTER_KEY"),
            "缺失主密钥的错误必须可读并指明环境变量：{error}"
        );
        let blank =
            resolve_secrets_cipher(|key| (key == SECRETS_MASTER_KEY_ENV).then(|| "   ".to_owned()))
                .unwrap_err();
        assert!(matches!(blank, ConfigError::MissingSecretsKey));
    }

    #[test]
    fn secrets_master_key_rejects_wrong_length_and_bad_base64() {
        let short =
            resolve_secrets_cipher(|key| (key == SECRETS_MASTER_KEY_ENV).then(|| b64(&[1u8; 16])))
                .unwrap_err();
        assert!(matches!(
            short,
            ConfigError::Invalid(SECRETS_MASTER_KEY_ENV, _)
        ));
        let bad = resolve_secrets_cipher(|key| {
            (key == SECRETS_MASTER_KEY_ENV).then(|| "not-base64!!".to_owned())
        })
        .unwrap_err();
        assert!(matches!(
            bad,
            ConfigError::Invalid(SECRETS_MASTER_KEY_ENV, _)
        ));
        assert!(
            !format!("{bad:?}").contains("not-base64!!"),
            "配置错误不得回显密钥内容"
        );
    }

    #[test]
    fn secrets_keyring_supports_rotation_and_redacts_keys() {
        let old_key = [9u8; 32];
        let new_key = [5u8; 32];
        let old_cipher = b2b_core::SecretCipher::from_single_key(1, old_key).expect("旧密钥");
        let old_row = old_cipher
            .encrypt("amap_key", "old-secret-1234")
            .expect("旧密文");

        let map = std::collections::HashMap::from([
            (SECRETS_MASTER_KEY_ENV, b64(&new_key)),
            (SECRETS_MASTER_KEY_VERSION_ENV, "2".to_owned()),
            (SECRETS_OLD_KEYS_ENV, format!("1:{}", b64(&old_key))),
        ]);
        let cipher = resolve_secrets_cipher(|key| map.get(key).cloned()).expect("轮换密钥环");
        assert_eq!(cipher.active_version(), 2);
        assert_eq!(cipher.key_versions(), vec![1, 2]);
        assert_eq!(
            cipher
                .decrypt("amap_key", &old_row.cipher_text, &old_row.nonce, 1)
                .expect("旧密钥仍可解密"),
            "old-secret-1234"
        );
        let rendered = format!("{cipher:?}");
        assert!(!rendered.contains(&b64(&old_key)));
        assert!(!rendered.contains(&b64(&new_key)));

        let duplicate = resolve_secrets_cipher(|key| match key {
            SECRETS_MASTER_KEY_ENV => Some(b64(&new_key)),
            SECRETS_MASTER_KEY_VERSION_ENV => Some("2".to_owned()),
            SECRETS_OLD_KEYS_ENV => Some(format!("2:{}", b64(&old_key))),
            _ => None,
        })
        .unwrap_err();
        assert!(matches!(
            duplicate,
            ConfigError::Invalid(SECRETS_OLD_KEYS_ENV, _)
        ));
    }

    #[test]
    fn database_url_without_credentials_is_left_readable() {
        assert_eq!(
            redact_database_url("postgres://127.0.0.1:5432/b2b"),
            "postgres://127.0.0.1:5432/b2b"
        );
        assert_eq!(redact_database_url("not-a-url"), "<脱敏>");
    }

    #[test]
    fn production_requires_explicit_database_url() {
        assert_eq!(
            resolve_database_url(Environment::Production, None),
            Err(ConfigError::Missing("DATABASE_URL"))
        );
        assert_eq!(
            resolve_database_url(Environment::Production, Some("   ".to_owned())),
            Err(ConfigError::Missing("DATABASE_URL"))
        );
        assert_eq!(
            resolve_database_url(
                Environment::Production,
                Some("postgres://b2b_login@db:5432/b2b".to_owned())
            ),
            Ok("postgres://b2b_login@db:5432/b2b".to_owned())
        );

        // 开发环境保留本地默认值，开箱即用
        assert!(resolve_database_url(Environment::Development, None).is_ok());
    }

    #[test]
    fn public_base_url_canonical_and_production_fail_closed() {
        assert_eq!(
            resolve_public_base_url(Environment::Production, None),
            Err(ConfigError::Missing("PUBLIC_BASE_URL"))
        );
        assert_eq!(
            resolve_public_base_url(
                Environment::Production,
                Some("https://mall.example.com:443/".to_owned())
            )
            .expect("canonical 等价形式"),
            "https://mall.example.com"
        );
        assert!(
            resolve_public_base_url(
                Environment::Production,
                Some("http://mall.example.com".to_owned())
            )
            .is_err()
        );
        assert!(
            resolve_public_base_url(
                Environment::Production,
                Some("https://mall.example.com:8443/path".to_owned())
            )
            .is_err()
        );
        assert_eq!(
            resolve_public_base_url(Environment::Development, None).expect("非生产缺省 origin"),
            "http://127.0.0.1:8080"
        );
        assert!(
            resolve_public_base_url(
                Environment::Development,
                Some("http://example.com".to_owned())
            )
            .is_err()
        );
        assert_eq!(
            resolve_public_base_url(
                Environment::Development,
                Some("http://localhost:3000/".to_owned())
            )
            .expect("非生产 localhost http 允许"),
            "http://localhost:3000"
        );
    }

    #[test]
    fn idempotency_hmac_key_length_and_isolation_fail_closed() {
        assert!(matches!(
            resolve_hmac_keys(Environment::Production, |_| None),
            Err(ConfigError::Missing("IDEMPOTENCY_HMAC_KEY"))
        ));
        assert!(
            resolve_hmac_keys(Environment::Production, |k| {
                (k == "IDEMPOTENCY_HMAC_KEY").then(|| "short".to_owned())
            })
            .is_err()
        );
        let keys = resolve_hmac_keys(Environment::Production, |k| match k {
            "IDEMPOTENCY_HMAC_KEY" => Some("prod-idempotency-hmac-key-00000001".to_owned()),
            "IDEMPOTENCY_HMAC_OLD_KEYS" => Some(
                "prod-idempotency-hmac-key-00000002, prod-idempotency-hmac-key-00000003".to_owned(),
            ),
            _ => None,
        })
        .expect("合法 HMAC 键环");
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0], "prod-idempotency-hmac-key-00000001");
        // R2.6 规定的测试注入键在非生产环境可用
        assert!(
            resolve_hmac_keys(Environment::Development, |k| {
                (k == "IDEMPOTENCY_HMAC_KEY").then(|| "test-idempotency-hmac-key-0001".to_owned())
            })
            .is_ok()
        );
        let dev_keys = resolve_hmac_keys(Environment::Development, |_| None).expect("非生产默认键");
        assert_eq!(dev_keys[0], "test-idempotency-hmac-key-0001");
    }

    #[test]
    fn fence_and_outbound_breaker_env_closed_sets() {
        use b2b_core::settings_config::{WriteFenceMode, parse_outbound_breaker};
        assert_eq!(
            WriteFenceMode::from_env_value(None),
            Ok(WriteFenceMode::Off)
        );
        assert_eq!(
            WriteFenceMode::from_env_value(Some("rolling")),
            Ok(WriteFenceMode::Rolling)
        );
        assert_eq!(
            WriteFenceMode::from_env_value(Some("rollback")),
            Ok(WriteFenceMode::Rollback)
        );
        assert!(WriteFenceMode::from_env_value(Some("on")).is_err());
        assert_eq!(parse_outbound_breaker(None), Ok(false));
        assert_eq!(parse_outbound_breaker(Some("off")), Ok(false));
        assert_eq!(parse_outbound_breaker(Some("on")), Ok(true));
        assert!(parse_outbound_breaker(Some("1")).is_err());
        assert!(parse_outbound_breaker(Some("enabled")).is_err());
    }
}
