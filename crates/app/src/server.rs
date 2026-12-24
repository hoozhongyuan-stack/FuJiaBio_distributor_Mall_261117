//! 服务启动与优雅停机。

use std::sync::Arc;

use b2b_adapters::pg::PgAdapter;
use tokio::net::TcpListener;
use tracing::info;

use crate::config::{Config, PaymentConfig, PaymentGatewayKind};
use crate::router::{build_metrics_router, build_router};
use crate::state::AppState;

/// 按配置构造支付网关。
///
/// - `local`：只用于非生产（生产在配置阶段已拒绝）；
/// - `disabled`：未接入渠道，发起支付 422；
/// - `wechat`：真实 APIv3 网关，凭据在构造期校验并加载，任何缺项都在启动期失败。
fn payment_gateway(config: &PaymentConfig) -> Result<Arc<dyn b2b_core::PaymentGateway>, String> {
    let gateway: Arc<dyn b2b_core::PaymentGateway> = match config.gateway {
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
        PaymentGatewayKind::Wechat => {
            let transport = b2b_adapters::payment::ReqwestTransport::new()
                .map_err(|err| format!("支付 HTTP 客户端初始化失败：{err}"))?;
            let wechat = b2b_adapters::payment::WechatpayConfig {
                mchid: config.mchid.clone(),
                appid: config.appid.clone(),
                serial_no: config.mch_serial_no.clone(),
                private_key_path: config.private_key_path.clone().into(),
                apiv3_key: config.apiv3_key.clone(),
                platform_public_key_id: config.platform_public_key_id.clone(),
                platform_public_key_path: config.platform_public_key_path.clone().into(),
                api_base: config.api_base.clone(),
                callback_time_window_secs: config.callback_time_window_secs,
            };
            Arc::new(
                b2b_adapters::payment::WechatGateway::new(
                    wechat,
                    Arc::new(transport),
                    Arc::new(b2b_core::SystemClock),
                )
                .map_err(|err| format!("微信支付网关初始化失败：{err}"))?,
            )
        }
    };
    // 渠道可区分：本地假单与真实单在 `payments.channel` 上都是 `wechat`，靠 adapter 标识留痕。
    info!(
        adapter = gateway.adapter(),
        channel = gateway.channel(),
        "支付网关已装配"
    );
    Ok(gateway)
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
    // B3/S7：凭据主密钥来自环境变量注入的密钥环（缺失已在 Config::from_env fail-closed）。
    .with_secret_cipher(std::sync::Arc::new(config.secrets.clone()))
    // V4-B：回调地址是下单参数，由配置注入，用例层不各写一份。
    .with_payment_notify_url(
        Some(config.payment.notify_url.clone()).filter(|url| !url.trim().is_empty()),
    )
    // M2-08 / V4-B：按配置装配渠道；未接入渠道时发起支付 422，不谎称成功。
    .with_payment_gateway(payment_gateway(&config.payment)?);
    // outbox 消费循环：认领与处理分离，事务内不发外部 IO。
    let _outbox = crate::worker::spawn(&state);
    // M2-10：超时关单循环（每 30 秒一批）。
    let _closer = crate::worker::spawn_close_orders(&state, std::time::Duration::from_secs(30));
    // M5-04：导出任务 worker 循环（每 3 秒认领 pending 任务）。
    let _exporter = crate::worker::spawn_export_jobs(&state, std::time::Duration::from_secs(3));
    // M5-05：归档批次 worker 循环（每 5 秒认领 pending 批次）。
    let _archiver = crate::worker::spawn_archive_jobs(&state, std::time::Duration::from_secs(5));
    // G5-5：metrics 使用独立监听（默认仅回环），不挂主业务路由，避免匿名聚合查询暴露公网。
    let metrics_app = build_metrics_router(state.clone());
    let metrics_listener = TcpListener::bind(config.metrics_bind).await?;
    info!(addr = %config.metrics_bind, "metrics 服务已启动（默认仅回环；仅聚合指标）");
    let metrics_task = tokio::spawn(async move {
        if let Err(error) = axum::serve(metrics_listener, metrics_app).await {
            tracing::error!(error = %error, "metrics 服务异常退出");
        }
    });

    let app = build_router(state);

    let listener = TcpListener::bind(config.bind).await?;
    info!(addr = %config.bind, "HTTP 服务已启动");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    metrics_task.abort();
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
