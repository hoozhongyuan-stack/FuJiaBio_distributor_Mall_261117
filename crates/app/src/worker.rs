//! outbox 消费者装配（M0 骨架）。
//!
//! 三个事件都只是「记录 + 占位」：没有外部 IO，处理器里也不开事务。
//! 真正的通知/消息投递随 M2 的通知模块补齐，接线方式不变。

use std::sync::Arc;
use std::time::Duration;

use b2b_core::AppError;
use b2b_core::ports::BoxFuture;
use b2b_modules::OutboxEvent;
use b2b_workflows::{EventHandler, OutboxDispatcher};
use tokio::task::JoinHandle;

use crate::state::AppState;

/// 已接入的事件类型（与各用例入队时使用的 `event_type` 一致）。
pub const HANDLED_EVENTS: [&str; 3] =
    ["document.issued", "identity.disabled", "permission.changed"];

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
                "outbox 事件已消费（M0 骨架：仅记录，无外部 IO）"
            );
            Ok(())
        })
    }
}

/// 构造分发器。
#[must_use]
pub fn dispatcher() -> OutboxDispatcher {
    let mut dispatcher = OutboxDispatcher::new();
    for event_type in HANDLED_EVENTS {
        dispatcher = dispatcher.with_handler(Arc::new(LoggingHandler { event_type }));
    }
    dispatcher
}

/// 有数据库时启动消费循环；无数据库（本地起壳）返回 `None`。
pub fn spawn(state: &AppState) -> Option<JoinHandle<()>> {
    if !state.has_database() {
        return None;
    }
    let worker = state.outbox_worker(Arc::new(dispatcher()));
    Some(tokio::spawn(worker.run_forever(Duration::from_secs(2))))
}
