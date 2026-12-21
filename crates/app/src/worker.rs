//! 后台任务装配：outbox 消费者（M2 通知）与超时关单循环（M2-10）。
//!
//! 分两类处理器：
//! - `document.issued` / `identity.disabled` / `permission.changed` /
//!   `delivery.transfer_requested` / `delivery.transfer_decided`：只记录（M0 骨架 + M3-12 履约事件）；
//! - `order.submitted` / `payment.succeeded` / `outbound.confirmed` / `delivery.assigned` /
//!   `delivery.started` / `order.signed` / `delivery.signed` / `after_sale.updated` /
//!   `refund.succeeded` / `coupon.arrived`：写通知中心/未触达/发送记录（M2-11 / M3-12 / M5-03），
//!   失败只让事件重试，不回滚业务事务。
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
///
/// M3-12 起履约类事件也在此登记：`delivery.assigned`（派单/抢单/转单生效）、
/// `delivery.transfer_requested` / `delivery.transfer_decided`（转单申请与决定）
/// 只落 outbox 供后续触达消费，不写站内通知（节点 4/5/6 之外无通知节点）。
pub const LOGGED_EVENTS: [&str; 5] = [
    "document.issued",
    "identity.disabled",
    "permission.changed",
    "delivery.transfer_requested",
    "delivery.transfer_decided",
];

/// 通知类事件类型（M2-11 首批 + M3-12 履约 + M5-03 九节点）。
pub const NOTIFICATION_EVENTS: [&str; 10] = [
    "order.submitted",
    "payment.succeeded",
    "outbound.confirmed",
    "delivery.assigned",
    "delivery.started",
    "order.signed",
    "delivery.signed",
    "after_sale.updated",
    "refund.succeeded",
    "coupon.arrived",
];

/// 已接入的全部事件类型。
pub const HANDLED_EVENTS: [&str; 15] = [
    "document.issued",
    "identity.disabled",
    "permission.changed",
    "delivery.transfer_requested",
    "delivery.transfer_decided",
    "order.submitted",
    "payment.succeeded",
    "outbound.confirmed",
    "delivery.assigned",
    "delivery.started",
    "order.signed",
    "delivery.signed",
    "after_sale.updated",
    "refund.succeeded",
    "coupon.arrived",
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

/// M5-04：导出任务 worker 循环（每 `interval` 回收超时 running 并认领处理 pending 导出任务）。
///
/// 可配环境变量（下限 1）：
/// - `EXPORT_JOB_STALE_SECONDS`：`running` 任务 `processing_at` 超过该秒数视为崩溃/卡死并回收（默认 600）；
/// - `EXPORT_JOB_MAX_ATTEMPTS`：单任务最大认领次数（达到上限后超时回收转 `failed`，默认 3）。
pub fn spawn_export_jobs(state: &AppState, interval: Duration) -> Option<JoinHandle<()>> {
    if !state.has_database() {
        return None;
    }
    let stale_seconds = std::env::var("EXPORT_JOB_STALE_SECONDS")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(b2b_workflows::EXPORT_STALE_SECONDS_DEFAULT);
    let max_attempts = std::env::var("EXPORT_JOB_MAX_ATTEMPTS")
        .ok()
        .and_then(|raw| raw.trim().parse::<i32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(b2b_workflows::EXPORT_MAX_ATTEMPTS_DEFAULT);
    let workflow = state
        .report_workflow()
        .with_export_policy(stale_seconds, max_attempts);
    Some(tokio::spawn(async move {
        loop {
            b2b_workflows::run_export_jobs_once(&workflow, 5).await;
            tokio::time::sleep(interval).await;
        }
    }))
}

/// M5-05：归档批次 worker 循环（每 `interval` 回收超时 running 并认领执行 pending 归档批次）。
///
/// 可配环境变量（下限 1）：
/// - `ARCHIVE_JOB_STALE_SECONDS`：`running` 批次 `processing_at` 超过该秒数视为崩溃/卡死并回收为 `failed`（默认 600）。
pub fn spawn_archive_jobs(state: &AppState, interval: Duration) -> Option<JoinHandle<()>> {
    if !state.has_database() {
        return None;
    }
    let stale_seconds = std::env::var("ARCHIVE_JOB_STALE_SECONDS")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(b2b_workflows::ARCHIVE_STALE_SECONDS_DEFAULT);
    let workflow = state
        .archive_center_workflow()
        .with_archive_policy(stale_seconds);
    Some(tokio::spawn(async move {
        loop {
            b2b_workflows::run_archive_jobs_once(&workflow, 3).await;
            tokio::time::sleep(interval).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handled_events_match_dispatcher_registrations_one_to_one() {
        let state = AppState::without_database();
        let dispatcher = dispatcher(&state);
        let mut registered = dispatcher.event_types();
        registered.sort_unstable();

        let mut handled = HANDLED_EVENTS.to_vec();
        handled.sort_unstable();

        assert_eq!(
            registered, handled,
            "HANDLED_EVENTS 必须与 dispatcher 注册的 event_type 一一对应（漏注册/多登记都会让 CI 失败）"
        );
        assert_eq!(
            registered.len(),
            LOGGED_EVENTS.len() + NOTIFICATION_EVENTS.len(),
            "LOGGED_EVENTS 与 NOTIFICATION_EVENTS 不得重复登记同一事件类型"
        );
    }
}
