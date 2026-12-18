//! 后台任务装配：outbox 消费者（M2 通知）与超时关单循环（M2-10）。
//!
//! 分两类处理器：
//! - `document.issued` / `identity.disabled` / `permission.changed`：只记录（M0 骨架）；
//! - `order.submitted` / `payment.succeeded` / `outbound.confirmed`：写站内通知与未触达留痕
//!   （M2-11），失败只让事件重试，不回滚业务事务。
//!
//! 关单循环与 outbox 独立：即使通知积压，超时订单也会被关闭并释放库存与券。

use std::sync::Arc;
use std::time::Duration;

use b2b_core::AppError;
use b2b_core::ports::BoxFuture;
use b2b_modules::OutboxEvent;
use b2b_workflows::{CloseOrdersWorkflow, EventHandler, NotificationWorkflow, OutboxDispatcher};
use tokio::task::JoinHandle;

use crate::state::AppState;

/// 只记录的事件类型（与各用例入队时使用的 `event_type` 一致）。
pub const LOGGED_EVENTS: [&str; 3] = ["document.issued", "identity.disabled", "permission.changed"];

/// 通知类事件类型（M2-11）。
pub const NOTIFICATION_EVENTS: [&str; 3] =
    ["order.submitted", "payment.succeeded", "outbound.confirmed"];

/// 已接入的全部事件类型。
pub const HANDLED_EVENTS: [&str; 6] = [
    "document.issued",
    "identity.disabled",
    "permission.changed",
    "order.submitted",
    "payment.succeeded",
    "outbound.confirmed",
];

#[derive(Debug)]
struct LoggingHandler {
    event_type: &'static str,
}

impl EventHandler for LoggingHandler {
    fn event_type(&self) -> &'static str {
        self.event_type
    }

    fn handle<'a>(&'a self, event: &'a OutboxEvent) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            tracing::info!(
                event_id = event.id.get(),
                event_type = %event.event_type,
                aggregate_type = %event.aggregate_type,
                aggregate_id = event.aggregate_id,
                attempts = event.attempts,
                "outbox 事件已消费（仅记录，无外部 IO）"
            );
            Ok(())
        })
    }
}

/// 通知处理器：把事件交给通知用例（自己开事务，幂等由 dedupe_key 兜底）。
struct NotificationHandler {
    workflow: NotificationWorkflow,
    event_type: &'static str,
}

impl std::fmt::Debug for NotificationHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotificationHandler")
            .field("event_type", &self.event_type)
            .finish()
    }
}

impl EventHandler for NotificationHandler {
    fn event_type(&self) -> &'static str {
        self.event_type
    }

    fn handle<'a>(&'a self, event: &'a OutboxEvent) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { self.workflow.handle(event).await })
    }
}

/// 构造分发器。
#[must_use]
pub fn dispatcher(state: &AppState) -> OutboxDispatcher {
    let mut dispatcher = OutboxDispatcher::new();
    for event_type in LOGGED_EVENTS {
        dispatcher = dispatcher.with_handler(Arc::new(LoggingHandler { event_type }));
    }
    let workflow = state.notification_workflow();
    for event_type in NOTIFICATION_EVENTS {
        dispatcher = dispatcher.with_handler(Arc::new(NotificationHandler {
            workflow: workflow.clone(),
            event_type,
        }));
    }
    dispatcher
}

/// 有数据库时启动 outbox 消费循环；无数据库（本地起壳）返回 `None`。
pub fn spawn(state: &AppState) -> Option<JoinHandle<()>> {
    if !state.has_database() {
        return None;
    }
    let worker = state.outbox_worker(Arc::new(dispatcher(state)));
    Some(tokio::spawn(worker.run_forever(Duration::from_secs(2))))
}

/// 启动超时关单循环（每 30 秒一批，单调递增无重叠）。
pub fn spawn_close_orders(state: &AppState, interval: Duration) -> Option<JoinHandle<()>> {
    if !state.has_database() {
        return None;
    }
    let workflow = state.close_orders_workflow();
    Some(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        loop {
            ticker.tick().await;
            run_close_orders_once(&workflow).await;
        }
    }))
}

/// 执行一次关单扫描，失败只记日志（下一轮会重试同一批订单）。
pub async fn run_close_orders_once(workflow: &CloseOrdersWorkflow) {
    match workflow.run_once(50, None).await {
        Ok(report) if report.closed > 0 || report.anomalies > 0 => {
            tracing::info!(
                scanned = report.scanned,
                closed = report.closed,
                skipped = report.skipped,
                anomalies = report.anomalies,
                "超时关单批次完成"
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(error = %error, "超时关单批次失败，下一轮重试");
        }
    }
}
