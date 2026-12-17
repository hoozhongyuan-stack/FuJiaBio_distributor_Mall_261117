//! 结构化日志初始化。

use tracing_subscriber::EnvFilter;

use crate::config::LogFormat;

/// 初始化全局 tracing subscriber。`RUST_LOG` 控制级别，默认 `info`。
pub fn init(log_format: LogFormat) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    match log_format {
        LogFormat::Json => {
            tracing_subscriber::fmt()
                .json()
                .with_env_filter(filter)
                .with_current_span(false)
                .init();
        }
        LogFormat::Pretty => {
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_target(false)
                .init();
        }
    }
}
