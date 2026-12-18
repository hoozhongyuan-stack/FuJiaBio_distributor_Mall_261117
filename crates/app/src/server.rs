//! 服务启动与优雅停机。

use std::sync::Arc;

use b2b_adapters::pg::PgAdapter;
use tokio::net::TcpListener;
use tracing::info;

use crate::config::{Config, PaymentConfig, PaymentGatewayKind};
use crate::router::build_router;
use crate::state::AppState;

/// 按配置构造支付网关：本地网关只用于非生产环境。
fn payment_gateway(config: &PaymentConfig) -> Arc<dyn b2b_core::PaymentGateway> {
    match config.gateway {
        // 生产 + 本地网关在 `Config::from_env` 已拒绝，能走到这里的一定是非生产。
        PaymentGatewayKind::Local => {
            let local = b2b_adapters::payment::LocalGatewayConfig::new(
                config.local_secret.clone(),
                config.mchid.clone(),
                config.appid.clone(),
            )
            .unwrap_or_else(|_| b2b_adapters::payment::LocalGatewayConfig::development_default());
            Arc::new(b2b_adapters::payment::LocalGateway::new(local))
        }
        PaymentGatewayKind::Disabled => Arc::new(b2b_adapters::payment::DisabledGateway),
    }
}

/// 启动 HTTP 服务，直到收到 Ctrl-C / SIGTERM。
pub async fn run(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    // 不用 connect() 阻断启动：数据库未起时进程仍可提供 liveness，readiness 如实报 down。
    let pg = PgAdapter::connect_lazy(&config.database_url, config.db_max_connections)
        .map_err(|err| format!("数据库连接池初始化失败：{err}"))?;

    let expose_detail = !config.environment.is_production();
    let initial = pg
        .health_check(config.db_health_timeout, expose_detail)
        .await;
    if initial.status == b2b_core::CheckStatus::Down {
        tracing::warn!(
            detail = initial.detail.as_deref().unwrap_or_default(),
            "启动时数据库不可用，readiness 将保持 down"
        );
    }

    let state = AppState::new(
        Some(Arc::new(pg)),
        config.db_health_timeout,
        config.shop_tz,
        config.environment,
    )
    // L1：只有部署显式声明网关注入可信时才沿用入站 `X-Request-Id`。
    .with_trusted_gateway_request_id(config.trust_gateway_request_id)
    // M2-08：开发用本地网关；生产只允许「未接入渠道」（装配本地网关在配置阶段已报错）。
    .with_payment_gateway(payment_gateway(&config.payment));
    // outbox 消费循环：认领与处理分离，事务内不发外部 IO。
    let _outbox = crate::worker::spawn(&state);
    // M2-10：超时关单循环（每 30 秒一批）。
    let _closer = crate::worker::spawn_close_orders(&state, std::time::Duration::from_secs(30));
    let app = build_router(state);

    let listener = TcpListener::bind(config.bind).await?;
    info!(addr = %config.bind, "HTTP 服务已启动");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("HTTP 服务已退出");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("无法注册 Ctrl-C 处理器");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("无法注册 SIGTERM 处理器")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    info!("收到停机信号，开始优雅停机");
}
