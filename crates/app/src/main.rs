//! 服务入口。

use b2b_app::{Config, server, telemetry};
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("配置错误：{err}");
            return ExitCode::FAILURE;
        }
    };

    telemetry::init(config.log_format);

    if let Err(err) = server::run(config).await {
        tracing::error!(error = %err, "服务启动失败");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
