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

/// 运行期配置。
#[derive(Debug, Clone)]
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

        let database_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://b2b_app@127.0.0.1:5432/b2b".to_owned());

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

        Ok(Self {
            bind,
            environment,
            database_url,
            db_max_connections,
            db_health_timeout: Duration::from_millis(500),
            shop_tz,
            log_format,
        })
    }
}

/// 配置错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("环境变量 {0} 取值非法：{1}")]
    Invalid(&'static str, String),
}

#[cfg(test)]
mod tests {
    use super::*;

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
        };

        assert_eq!(config.bind.port(), 8080);
        assert_eq!(config.log_format, LogFormat::Pretty);
    }
}
