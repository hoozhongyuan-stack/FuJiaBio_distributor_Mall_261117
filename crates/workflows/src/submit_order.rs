//! 「提交订单」用例编排骨架。
//!
//! 真实规则（M2）：报价未过期 → 整单锁库 → 取号 → 落单 → 券占用 → outbox。
//! M0 固定的是**顺序与事务语义**：
//!
//! 1. 先分配 `order_id`，让库存预留与订单行引用同一个 id（order_id 贯穿整个用例）；
//! 2. 先锁库再取号：库存不足时不必消耗一个单号（单号不回收，浪费即永久缺号）；
//! 3. 锁库成功之后任何一步失败，都在同一事务内释放预留，避免「锁了不释放」；
//! 4. 取号与落单同事务；单号只有一个来源（本层），落单不再自己取号。

use std::sync::Arc;

use b2b_core::ports::{TransactionHandle, UnitOfWork};
use b2b_core::{AppError, Clock, DocumentNo, OrderId, ShopTimeZone};
use b2b_modules::{
    InventoryFacade, PlatformFacade, ReservationLine, SubmitOrderInput, TradeFacade,
};
use tracing::warn;

/// 提交订单用例。
#[derive(Clone)]
pub struct SubmitOrderWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    inventory: Arc<InventoryFacade>,
    trade: Arc<TradeFacade>,
}

impl SubmitOrderWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        inventory: Arc<InventoryFacade>,
        trade: Arc<TradeFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            inventory,
            trade,
        }
    }

    /// 执行提交订单：事务边界在这里，门面只在句柄上写。
    pub async fn execute(&self, input: SubmitOrderInput) -> Result<DocumentNo, AppError> {
        let mut tx = self.uow.begin().await?;

        match self.run(&mut *tx, input).await {
            Ok(order_no) => {
                tx.commit().await?;
                Ok(order_no)
            }
            Err(err) => {
                // 回滚失败不能覆盖业务错误，但必须留痕（否则连接状态异常会被忽视）。
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "提交订单失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 事务内的实际步骤。所有门面调用共享同一个 `tx`。
    async fn run(
        &self,
        tx: &mut dyn TransactionHandle,
        input: SubmitOrderInput,
    ) -> Result<DocumentNo, AppError> {
        let order_id = self.trade.allocate_order_id(tx).await?;
        if order_id.get() <= 0 {
            // 真实断言：id 非正数说明序列/装配有问题，直接失败，不带着脏 id 继续写。
            return Err(AppError::Internal(format!("订单 id 分配异常：{order_id}")));
        }

        let business_date = input
            .requested_date
            .unwrap_or_else(|| self.shop_tz.business_date(self.clock.now()));

        // 1) 整单锁定：任一行不足则整单失败（STOCK_INSUFFICIENT）。
        let lines: Vec<ReservationLine> = input
            .lines
            .iter()
            .map(|line| ReservationLine {
                sku_id: line.sku_id,
                qty: line.qty,
            })
            .collect();
        self.inventory
            .reserve(tx, order_id, input.warehouse_id, &lines)
            .await?;

        // 2) 锁库成功后的每一步失败都要释放预留；失败信息以业务错误为准。
        //
        // 注意：这里的 release 目前等价空操作——取号/落单失败后整个事务会回滚，
        // active 预留随事务一起消失。保留调用是占位：M2 若改为「预留先落库、
        // 单据后补」的跨事务流程，释放才真正必要，届时由 InventoryFacade 实现。
        match self
            .take_number_and_place(tx, order_id, business_date, &input)
            .await
        {
            Ok(order_no) => Ok(order_no),
            Err(err) => {
                if let Err(release_err) = self.inventory.release(tx, order_id).await {
                    warn!(
                        error = %release_err,
                        order_id = order_id.get(),
                        "取号/落单失败后释放预留也失败"
                    );
                }
                Err(err)
            }
        }
    }

    /// 取号 + 落单。单号只在这里产生，落单原样使用，不存在第二个来源。
    async fn take_number_and_place(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        business_date: chrono::NaiveDate,
        input: &SubmitOrderInput,
    ) -> Result<DocumentNo, AppError> {
        // 取号与落单同事务，取号失败不回收复用（C23）。
        let order_no = self
            .platform
            .next_document_no(tx, "XS", business_date)
            .await?;

        self.trade
            .submit_order(tx, order_id, &order_no, input)
            .await?;

        Ok(order_no)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::ports::{BoxFuture, TransactionHandle};
    use b2b_core::{
        CustomerId, IdentityId, Money, OutboxEventId, Quantity, QuoteId, SkuId, WarehouseId,
    };
    use b2b_modules::{
        AuditEntry, AuditRepository, DocumentSequenceRepository, IdempotencyOutcome,
        IdempotencyRepository, NewOutboxEvent, OrderRepository, OutboxEvent, OutboxRepository,
        RateLimitOutcome, RateLimitRepository, ReservationRepository,
    };
    use chrono::{DateTime, Utc};
    use serde_json::Value;
    use std::any::Any;
    use std::sync::Mutex;

    const FIXED_ORDER_ID: i64 = 77;

    /// 记录「事务动作 + 门面调用」的统一日志，用于断言调用顺序。
    #[derive(Debug, Default)]
    struct Recorder {
        log: Mutex<Vec<String>>,
        /// 指定在第几步之后失败（`None` 表示全部成功）。
        fail_at: Option<&'static str>,
    }

    impl Recorder {
        fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }

        fn failing_at(step: &'static str) -> Arc<Self> {
            Arc::new(Self {
                log: Mutex::new(Vec::new()),
                fail_at: Some(step),
            })
        }

        fn push(&self, entry: impl Into<String>) {
            self.log.lock().unwrap().push(entry.into());
        }

        fn calls(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }

        fn should_fail(&self, step: &str) -> bool {
            self.fail_at == Some(step)
        }
    }

    #[derive(Debug)]
    struct FakeUow {
        recorder: Arc<Recorder>,
    }

    impl UnitOfWork for FakeUow {
        fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
            Box::pin(async {
                Ok(Box::new(FakeTransaction {
                    recorder: Arc::clone(&self.recorder),
                }) as Box<dyn TransactionHandle>)
            })
        }

        fn begin_funds(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
            self.begin()
        }
    }

    #[derive(Debug)]
    struct FakeTransaction {
        recorder: Arc<Recorder>,
    }

    impl TransactionHandle for FakeTransaction {
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }

        fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
            Box::pin(async move {
                self.recorder.push("commit");
                Ok(())
            })
        }

        fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
            Box::pin(async move {
                self.recorder.push("rollback");
                Ok(())
            })
        }
    }

    #[derive(Debug)]
    struct FakeClock(DateTime<Utc>);

    impl Clock for FakeClock {
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }

    /// 三个端口共用一个 recorder，从而按时间顺序断言跨门面调用。
    #[derive(Debug)]
    struct FakeRepos {
        recorder: Arc<Recorder>,
    }

    impl OrderRepository for FakeRepos {
        fn allocate_order_id<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
        ) -> BoxFuture<'a, Result<OrderId, AppError>> {
            Box::pin(async move {
                self.recorder.push("allocate_order_id");
                Ok(OrderId::new(FIXED_ORDER_ID))
            })
        }

        fn submit_order<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            order_id: OrderId,
            order_no: &'a DocumentNo,
            _input: &'a SubmitOrderInput,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async move {
                self.recorder
                    .push(format!("submit_order#{order_id}#{order_no}"));
                if self.recorder.should_fail("submit_order") {
                    return Err(AppError::StateConflict {
                        current_status: "pending_payment".to_owned(),
                        allowed_actions: vec!["cancel".to_owned()],
                    });
                }
                Ok(())
            })
        }

        fn cancel_order<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_no: &'a DocumentNo,
            _reason: &'a str,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("trade::cancel_order")) })
        }

        fn count_historical_orders<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _sku_code: &'a str,
        ) -> BoxFuture<'a, Result<i64, AppError>> {
            Box::pin(async { Ok(0) })
        }
    }

    impl ReservationRepository for FakeRepos {
        fn reserve<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            order_id: OrderId,
            _warehouse_id: WarehouseId,
            _lines: &'a [ReservationLine],
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async move {
                self.recorder.push(format!("reserve#{order_id}"));
                if self.recorder.should_fail("reserve") {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "qty",
                        "库存不足",
                    )]));
                }
                Ok(())
            })
        }

        fn release<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            order_id: OrderId,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async move {
                self.recorder.push(format!("release#{order_id}"));
                Ok(())
            })
        }

        fn consume<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_id: OrderId,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("inventory::consume")) })
        }
    }

    impl b2b_modules::OpeningStockRepository for FakeRepos {
        fn post_opening_stock<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _line: &'a b2b_modules::OpeningStockLine,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("inventory::post_opening_stock")) })
        }

        fn balances_for_sku<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _sku_code: &'a str,
        ) -> BoxFuture<'a, Result<Vec<b2b_modules::StockBalanceView>, AppError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn movements_for_sku<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _sku_code: &'a str,
            _limit: i64,
        ) -> BoxFuture<'a, Result<Vec<b2b_modules::StockMovementView>, AppError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn available_for_skus<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _sku_ids: &'a [SkuId],
        ) -> BoxFuture<'a, Result<Vec<(SkuId, i64)>, AppError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn warehouse_by_code<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _code: &'a str,
        ) -> BoxFuture<'a, Result<Option<WarehouseId>, AppError>> {
            Box::pin(async { Ok(None) })
        }
    }

    impl DocumentSequenceRepository for FakeRepos {
        fn next_document_no<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _prefix: &'a str,
            business_date: chrono::NaiveDate,
        ) -> BoxFuture<'a, Result<DocumentNo, AppError>> {
            Box::pin(async move {
                self.recorder
                    .push(format!("next_document_no#{business_date}"));
                if self.recorder.should_fail("next_document_no") {
                    return Err(AppError::Internal("取号失败".to_owned()));
                }
                DocumentNo::parse(format!("XS{}{}", business_date.format("%Y%m%d"), "0001"))
                    .map_err(|err| AppError::Internal(err.to_string()))
            })
        }
    }

    impl AuditRepository for FakeRepos {
        fn append<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _entry: &'a AuditEntry,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Ok(()) })
        }
    }

    impl IdempotencyRepository for FakeRepos {
        fn claim<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _actor: IdentityId,
            _scope: &'a str,
            _key: &'a str,
            _request_hash: &'a str,
        ) -> BoxFuture<'a, Result<IdempotencyOutcome, AppError>> {
            Box::pin(async { Ok(IdempotencyOutcome::Proceed) })
        }

        fn save_response<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _actor: IdentityId,
            _scope: &'a str,
            _key: &'a str,
            _response_code: i32,
            _response_body: &'a Value,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Ok(()) })
        }
    }

    impl OutboxRepository for FakeRepos {
        fn enqueue<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _event: NewOutboxEvent<'a>,
        ) -> BoxFuture<'a, Result<Option<OutboxEventId>, AppError>> {
            Box::pin(async { Ok(Some(OutboxEventId::new(1))) })
        }

        fn claim_batch<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _owner: &'a str,
            _limit: i64,
            _lease_seconds: i64,
        ) -> BoxFuture<'a, Result<Vec<OutboxEvent>, AppError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn mark_done<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _owner: &'a str,
            _id: OutboxEventId,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Ok(()) })
        }

        fn mark_failed<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _owner: &'a str,
            _id: OutboxEventId,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Ok(()) })
        }
    }

    impl RateLimitRepository for FakeRepos {
        fn hit_fixed_window<'a>(
            &'a self,
            _subject: &'a str,
            _action: &'a str,
            _window_seconds: u64,
            _limit: i32,
        ) -> BoxFuture<'a, Result<RateLimitOutcome, AppError>> {
            Box::pin(async {
                Ok(RateLimitOutcome {
                    allowed: true,
                    hits: 1,
                    retry_after_seconds: 60,
                })
            })
        }

        fn peek_fixed_window<'a>(
            &'a self,
            _subject: &'a str,
            _action: &'a str,
            _window_seconds: u64,
        ) -> BoxFuture<'a, Result<Option<RateLimitOutcome>, AppError>> {
            Box::pin(async { Ok(None) })
        }

        fn clear_window<'a>(
            &'a self,
            _subject: &'a str,
            _action: &'a str,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn build(recorder: Arc<Recorder>, now: DateTime<Utc>) -> SubmitOrderWorkflow {
        let repos = Arc::new(FakeRepos {
            recorder: Arc::clone(&recorder),
        });
        SubmitOrderWorkflow::new(
            Arc::new(FakeUow {
                recorder: Arc::clone(&recorder),
            }),
            Arc::new(FakeClock(now)),
            ShopTimeZone::default_cn(),
            Arc::new(PlatformFacade::new(
                repos.clone(),
                repos.clone(),
                repos.clone(),
                repos.clone(),
                repos.clone(),
            )),
            Arc::new(InventoryFacade::new(repos.clone(), repos.clone())),
            Arc::new(TradeFacade::new(repos)),
        )
    }

    fn sample_input() -> SubmitOrderInput {
        SubmitOrderInput {
            quote_id: QuoteId::new(1),
            customer_id: CustomerId::new(2),
            warehouse_id: WarehouseId::new(3),
            acting_identity_id: None,
            idempotency_key: "idem-1".to_owned(),
            goods_amount: Money::from_cent(6000),
            payable: Money::from_cent(6000),
            requested_date: None,
            lines: vec![b2b_modules::SubmitOrderLine {
                sku_id: SkuId::new(4),
                qty: Quantity::new(12),
            }],
        }
    }

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-17T16:30:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[tokio::test]
    async fn happy_path_locks_stock_before_taking_number_and_shares_order_id() {
        let recorder = Recorder::new();
        let workflow = build(Arc::clone(&recorder), fixed_now());

        let order_no = workflow.execute(sample_input()).await.unwrap();

        assert_eq!(order_no.as_str(), "XS202612180001");
        assert_eq!(
            recorder.calls(),
            vec![
                "allocate_order_id".to_owned(),
                format!("reserve#{FIXED_ORDER_ID}"),
                // 业务日期按店铺时区（UTC+8）折算，跨零点算到次日
                "next_document_no#2026-12-18".to_owned(),
                format!("submit_order#{FIXED_ORDER_ID}#XS202612180001"),
                "commit".to_owned(),
            ],
            "顺序必须是 锁库 → 取号 → 落单，且 order_id 贯穿"
        );
    }

    #[tokio::test]
    async fn requested_date_wins_over_shop_timezone() {
        let recorder = Recorder::new();
        let workflow = build(Arc::clone(&recorder), fixed_now());

        let mut input = sample_input();
        input.requested_date = chrono::NaiveDate::from_ymd_opt(2026, 12, 20);
        let order_no = workflow.execute(input).await.unwrap();

        assert_eq!(order_no.as_str(), "XS202612200001");
    }

    #[tokio::test]
    async fn failed_number_allocation_releases_reservation_and_rolls_back() {
        let recorder = Recorder::failing_at("next_document_no");
        let workflow = build(Arc::clone(&recorder), fixed_now());

        let err = workflow.execute(sample_input()).await.unwrap_err();

        assert!(matches!(err, AppError::Internal(_)));
        assert_eq!(
            recorder.calls(),
            vec![
                "allocate_order_id".to_owned(),
                format!("reserve#{FIXED_ORDER_ID}"),
                "next_document_no#2026-12-18".to_owned(),
                format!("release#{FIXED_ORDER_ID}"),
                "rollback".to_owned(),
            ],
            "取号失败必须释放已锁定库存并回滚"
        );
    }

    #[tokio::test]
    async fn failed_submit_releases_reservation_and_keeps_business_error() {
        let recorder = Recorder::failing_at("submit_order");
        let workflow = build(Arc::clone(&recorder), fixed_now());

        let err = workflow.execute(sample_input()).await.unwrap_err();

        // 业务错误不能被释放动作掩盖
        assert_eq!(err.http_status(), 409);
        assert_eq!(
            recorder.calls(),
            vec![
                "allocate_order_id".to_owned(),
                format!("reserve#{FIXED_ORDER_ID}"),
                "next_document_no#2026-12-18".to_owned(),
                format!("submit_order#{FIXED_ORDER_ID}#XS202612180001"),
                format!("release#{FIXED_ORDER_ID}"),
                "rollback".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn reserve_failure_does_not_release_anything() {
        let recorder = Recorder::failing_at("reserve");
        let workflow = build(Arc::clone(&recorder), fixed_now());

        let err = workflow.execute(sample_input()).await.unwrap_err();

        assert_eq!(err.http_status(), 422);
        assert_eq!(
            recorder.calls(),
            vec![
                "allocate_order_id".to_owned(),
                format!("reserve#{FIXED_ORDER_ID}"),
                "rollback".to_owned(),
            ],
            "锁库本身失败时没有预留可释放，不得调用 release"
        );
    }
}
