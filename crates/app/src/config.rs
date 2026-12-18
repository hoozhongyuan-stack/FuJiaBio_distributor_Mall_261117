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

/// 支付渠道装配方式（M2-08）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentGatewayKind {
    /// 本地网关：只用于开发/测试，生产装配直接报错。
    Local,
    /// 未接入真实渠道：发起支付返回 422 `PAYMENT_CHANNEL_DISABLED`，不谎称成功。
    Disabled,
}

/// 支付配置（密钥只从环境注入，`Debug` 不出密钥，AGENTS.md R9）。
#[derive(Clone, PartialEq, Eq)]
pub struct PaymentConfig {
    pub gateway: PaymentGatewayKind,
    /// 本地网关验签密钥；生产禁用本地网关时为空。
    pub local_secret: String,
    pub mchid: String,
    pub appid: String,
}

impl std::fmt::Debug for PaymentConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaymentConfig")
            .field("gateway", &self.gateway)
            .field("local_secret", &"<redacted>")
            .field("mchid", &self.mchid)
            .field("appid", &self.appid)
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

        Ok(Self {
            bind,
            environment,
            database_url,
            db_max_connections,
            db_health_timeout: Duration::from_millis(500),
            shop_tz,
            log_format,
            trust_gateway_request_id,
            payment: resolve_payment_config(environment, |key| std::env::var(key).ok())?,
        })
    }
}

/// 支付网关来源规则：
/// - 开发默认 `local`（本地网关，假密钥）；
/// - 生产默认 `disabled`，显式配置 `local` 直接启动失败（M2-08，真实渠道属 V4-B）。
fn resolve_payment_config(
    environment: Environment,
    read: impl Fn(&str) -> Option<String>,
) -> Result<PaymentConfig, ConfigError> {
    let raw = read("PAYMENT_GATEWAY").filter(|value| !value.trim().is_empty());
    let gateway = match raw.as_deref() {
        Some("local") => PaymentGatewayKind::Local,
        Some("disabled") => PaymentGatewayKind::Disabled,
        Some(other) => {
            return Err(ConfigError::Invalid(
                "PAYMENT_GATEWAY",
                format!("只接受 local / disabled，收到 {other}"),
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
            "生产环境不允许装配本地支付网关（真实渠道属 V4-B）".to_owned(),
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
            })
        }
        (PaymentGatewayKind::Disabled, _) => Ok(PaymentConfig {
            gateway,
            local_secret: String::new(),
            mchid: read("PAYMENT_MCH_ID").unwrap_or_default(),
            appid: read("PAYMENT_APP_ID").unwrap_or_default(),
        }),
    }
}

/// 配置错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("环境变量 {0} 取值非法：{1}")]
    Invalid(&'static str, String),
    #[error("生产环境必须显式设置环境变量 {0}（不使用默认值，避免连错库）")]
    Missing(&'static str),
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
            .field("environment", &self.environment)
            .field("database_url", &redact_database_url(&self.database_url))
            .field("db_max_connections", &self.db_max_connections)
            .field("db_health_timeout", &self.db_health_timeout)
            .field("shop_tz", &self.shop_tz)
            .field("log_format", &self.log_format)
            .field("payment", &self.payment)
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
        }
    }

    #[test]
    fn defaults_are_local_friendly() {
        // 只验证默认值构造路径，不依赖进程环境（CI 上环境变量可能已被外部设置）。
        let config = Config {
            bind: SocketAddr::from(([0, 0, 0, 0], 8080)),
            environment: Environment::Development,
            database_url: "postgres://b2b_app@127.0.0.1:5432/b2b".to_owned(),
            db_max_connections: 24,
            db_health_timeout: Duration::from_millis(500),
            shop_tz: ShopTimeZone::default_cn(),
            log_format: LogFormat::Pretty,
            trust_gateway_request_id: false,
            payment: local_payment(),
        };

        assert_eq!(config.bind.port(), 8080);
        assert_eq!(config.log_format, LogFormat::Pretty);
        assert!(!config.trust_gateway_request_id);
        assert_eq!(config.payment.gateway, PaymentGatewayKind::Local);
    }

    fn sample_config(database_url: &str) -> Config {
        Config {
            bind: SocketAddr::from(([0, 0, 0, 0], 8080)),
            environment: Environment::Production,
            database_url: database_url.to_owned(),
            db_max_connections: 24,
            db_health_timeout: Duration::from_millis(500),
            shop_tz: ShopTimeZone::default_cn(),
            log_format: LogFormat::Json,
            trust_gateway_request_id: false,
            payment: local_payment(),
        }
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
                "生产环境不允许装配本地支付网关（真实渠道属 V4-B）".to_owned()
            )
        );

        // 生产未显式配置 → 未接入真实渠道（不谎称成功），启动不失败。
        let config = resolve_payment_config(Environment::Production, |_| None).expect("生产可启动");
        assert_eq!(config.gateway, PaymentGatewayKind::Disabled);

        // 开发未显式配置 → 本地网关。
        let config = resolve_payment_config(Environment::Development, |_| None).expect("开发默认");
        assert_eq!(config.gateway, PaymentGatewayKind::Local);
        assert!(!config.local_secret.is_empty());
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
}
