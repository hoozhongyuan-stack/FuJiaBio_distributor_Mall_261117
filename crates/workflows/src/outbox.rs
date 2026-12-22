//! outbox 消费者骨架。
//!
//! 约束（AGENTS.md R7 异步级幂等）：
//! - 认领与处理分离：先在**一个短事务**里 `FOR UPDATE SKIP LOCKED` 认领并提交，
//!   业事务之外才调用处理器——**事务内不发任何外部 IO**（通知、HTTP、文件都不行）；
//! - 处理结果用第二个事务回写：成功 `done`，失败 `attempts + 1` 并退避，
//!   超过上限置 `failed` 等人工介入；
//! - `outbox_events.dedupe_key` 唯一，重复入队只落一条。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use b2b_core::AppError;
use b2b_core::ports::{BoxFuture, UnitOfWork};
use b2b_modules::{OutboxEvent, PlatformFacade};

/// 事件处理器。实现方必须自己保证幂等（同一事件可能被重复投递）。
pub trait EventHandler: Send + Sync + std::fmt::Debug {
    /// 处理的事件类型（与 `outbox_events.event_type` 对应）。
    fn event_type(&self) -> &'static str;

    /// 处理事件。返回值只影响 outbox 状态，不阻断其他事件。
    fn handle<'a>(&'a self, event: &'a OutboxEvent) -> BoxFuture<'a, Result<(), AppError>>;
}

/// 事件分发器：按 `event_type` 路由。
#[derive(Debug, Default, Clone)]
pub struct OutboxDispatcher {
    handlers: HashMap<&'static str, Arc<dyn EventHandler>>,
}

impl OutboxDispatcher {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册处理器；同一类型重复注册以后者为准。
    #[must_use]
    pub fn with_handler(mut self, handler: Arc<dyn EventHandler>) -> Self {
        self.handlers.insert(handler.event_type(), handler);
        self
    }

    /// 已注册的事件类型（测试与运维自检用）。
    #[must_use]
    pub fn event_types(&self) -> Vec<&'static str> {
        let mut types: Vec<&'static str> = self.handlers.keys().copied().collect();
        types.sort_unstable();
        types
    }

    /// 分发一条事件。
    pub async fn dispatch(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let handler = self
            .handlers
            .get(event.event_type.as_str())
            .ok_or_else(|| {
                AppError::Internal(format!("outbox 事件无处理器：{}", event.event_type))
            })?;
        handler.handle(event).await
    }
}

/// 消费者。
#[derive(Clone)]
pub struct OutboxWorker {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    dispatcher: Arc<OutboxDispatcher>,
    owner: String,
    batch_size: i64,
    lease_seconds: i64,
}

impl OutboxWorker {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        dispatcher: Arc<OutboxDispatcher>,
        owner: impl Into<String>,
    ) -> Self {
        Self {
            uow,
            platform,
            dispatcher,
            owner: owner.into(),
            batch_size: 20,
            lease_seconds: 30,
        }
    }

    /// 拉取并处理一批事件，返回本批条数。测试与定时任务都调它。
    pub async fn run_once(&self) -> Result<usize, AppError> {
        // 1) 认领并立即提交：之后处理器里的任何外部 IO 都不在事务内。
        let mut claim_tx = self.uow.begin().await?;
        let events = self
            .platform
            .claim_events(
                &mut *claim_tx,
                &self.owner,
                self.batch_size,
                self.lease_seconds,
            )
            .await;
        let events = match events {
            Ok(events) => {
                claim_tx.commit().await?;
                events
            }
            Err(err) => {
                if let Err(rollback_err) = claim_tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "outbox 认领失败后回滚也失败");
                }
                return Err(err);
            }
        };

        let count = events.len();
        for event in events {
            // 2) 事务外处理。`event.attempts` 是本次租约的令牌，回写时必须原样带回：
            //    租约过期被别人重认领后 attempts 已自增，旧令牌写不进去（防越期回写）。
            let lease_token = event.attempts;
            let outcome = self.dispatcher.dispatch(&event).await;

            // 3) 回写结果（独立事务）。
            let mut tx = self.uow.begin().await?;
            let marked = match outcome {
                Ok(()) => {
                    self.platform
                        .mark_event_done(&mut *tx, &self.owner, event.id, lease_token)
                        .await
                }
                Err(err) => {
                    tracing::warn!(
                        signal = "outbox.event.failed",
                        event_id = event.id.get(),
                        event_type = %event.event_type,
                        attempts = event.attempts,
                        error = %err,
                        "outbox 事件处理失败，按退避重试"
                    );
                    self.platform
                        .mark_event_failed(&mut *tx, &self.owner, event.id, lease_token)
                        .await
                }
            };
            match marked {
                Ok(()) => tx.commit().await?,
                Err(err) => {
                    if let Err(rollback_err) = tx.rollback().await {
                        tracing::warn!(error = %rollback_err, "outbox 回写失败后回滚也失败");
                    }
                    return Err(err);
                }
            }
        }

        Ok(count)
    }

    /// 常驻循环：每 `interval` 拉一次，单批失败只记日志不退出。
    pub async fn run_forever(self, interval: Duration) {
        let mut ticker = tokio::time::interval(interval);
        loop {
            ticker.tick().await;
            match self.run_once().await {
                Ok(0) => {}
                Ok(count) => tracing::debug!(count, "outbox 已处理一批事件"),
                Err(err) => {
                    tracing::warn!(
                        signal = "outbox.worker.failed",
                        error = %err,
                        "outbox 消费循环失败，下一轮重试"
                    )
                }
            }
        }
    }
}
