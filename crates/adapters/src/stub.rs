//! 无数据库形态的占位实现：本地起壳、集成测试与「未配置 DATABASE_URL」时使用。
//!
//! 只返回 `NOT_IMPLEMENTED`，不伪造成功——避免出现「看起来能下单、实际没落库」的假象。

use b2b_core::ports::{BoxFuture, FundsTx, TransactionHandle, UnitOfWork};
use b2b_core::{
    AppError, CustomerId, CustomerLevelId, DocumentNo, IdentityId, OrderId, OutboxEventId,
    SessionId, SkuId, SkuUnitId, UserId, WarehouseId,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;

use b2b_modules::{
    AcceptedReturnItem, AddressInput, AdminOrderFilter, AfterSaleAdminFilter,
    AfterSaleCustomerFilter, AfterSaleReceiveUpdate, AfterSaleRecord, AfterSaleRepository,
    AfterSaleRestockLine, ApplicationSubmitOutcome, AuditEntry, AuditRepository,
    CancellationRecord, CancellationRepository, CartRepository, CartSnapshot, CashCollectionFilter,
    CashCollectionList, CashCollectionRecord, CashCollectionRepository, CatalogRepository,
    CategoryNode, ConsumedOutboundLine, CourierAdminView, CourierFeeRecord, CourierIdentityBinding,
    CourierRecord, CourierRepository, CreatedSaleOutbound, CustomerAddress,
    CustomerApplicationInput, CustomerFilter, CustomerLevel, CustomerLevelInput, CustomerProfile,
    CustomerProfileUpdate, CustomerRepository, CustomerStatus, DeliveryNoteRecord,
    DeliveryNoteRepository, DeliveryNoteSnapshot, DeliveryTaskFilter, DeliveryTaskHeader,
    DeliveryTaskRecord, DeliveryTaskRepository, DocumentSequenceRepository, FinanceFile,
    FinanceTaskScope, FollowUpInput, FollowUpRecord, IdempotencyOutcome, IdempotencyRepository,
    IdentityProfile, IdentityStatus, ImportBatchView, ImportKind, ImportRepository, ImportRowView,
    IncomingTransferRecord, InviteAttributionCandidate, InviteResolution, NewAfterSale,
    NewCancellation, NewCancellationInbound, NewDeliveryNote, NewNotification, NewOutboxEvent,
    NewPayment, NewPendingRefund, NewRefundNotification, NewRefundRecord, NewRejectedInbound,
    NewSaleOutbound, NewSession, NewShortageInbound, NewSignRecord, NotificationDraft,
    NotificationRepository, NotificationResult, NotificationView, OccupiedAfterSale,
    OpeningBalanceInput, OpeningStockLine, OpeningStockRepository, OrderDetailView,
    OrderListFilter, OrderRepository, OrderSnapshot, OrderSummaryView, OutboundCostPlan,
    OutboundRepository, OutboxEvent, OutboxRepository, OwnershipChange, PaperReceiptDetail,
    PaperReceiptFilter, PaperReceiptList, PaperReceiptPageRecord, PaperReceiptRepository,
    PaperReceiptSummaryRecord, PaymentMethodSet, PaymentRecord, PaymentRepository,
    PermissionGroupView, PricingRepository, PrintContext, PrintJobFilter, PrintJobRecord,
    PrintJobRepository, PrintSettingsRecord, ProductFilter, ProductInput, ProductStatus,
    ProductView, PurchaseInLine, PurchaseReturnOutCost, PurchaseReturnOutLine, QuoteDraft,
    QuoteRepository, RateLimitOutcome, RateLimitRepository, RecordScope, RecoveryProductRecord,
    RecoveryProductRepository, RefundExecutionRepository, RefundListFilter,
    RefundNotificationRecord, RefundRecord, RefundRepository, ReservationLine,
    ReservationRepository, ReturnInboundRecord, ReturnInboundRepository, ReturnRestockLine,
    ReviewDecision, SaleOutboundCost, SalespersonInvite, SessionRepository, SessionView,
    SignOrderLine, SignProofFile, SignRecord, SignRepository, StaffLogin, StockBalanceView,
    StockMovementView, StockOpsRepository, SubmitOrderInput, TransferGuard, TransferRequestRecord,
    TransferRequestRepository, UnitPriceFacts, VisitInput, VisitRecord,
};

/// 未装配数据库时的事务入口：开启即失败。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopUnitOfWork;

impl UnitOfWork for NoopUnitOfWork {
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async { Err(AppError::Internal("未配置数据库".to_owned())) })
    }

    fn begin_batch(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async { Err(AppError::Internal("未配置数据库".to_owned())) })
    }

    fn begin_repeatable_read(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async { Err(AppError::Internal("未配置数据库".to_owned())) })
    }

    fn begin_funds(&self) -> BoxFuture<'_, Result<FundsTx, AppError>> {
        Box::pin(async { Err(AppError::Internal("未配置数据库".to_owned())) })
    }
}

/// 未装配数据库时的仓库集合：所有端口都返回 `NOT_IMPLEMENTED`。
#[derive(Debug, Default, Clone, Copy)]
pub struct StubRepositories;

impl DocumentSequenceRepository for StubRepositories {
    fn next_document_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _prefix: &'a str,
        _business_date: NaiveDate,
    ) -> BoxFuture<'a, Result<DocumentNo, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::next_document_no")) })
    }
}

impl AuditRepository for StubRepositories {
    fn append<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _entry: &'a AuditEntry,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::append_audit")) })
    }
}

impl IdempotencyRepository for StubRepositories {
    fn claim<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
        _request_hash: &'a str,
    ) -> BoxFuture<'a, Result<IdempotencyOutcome, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::claim_idempotency")) })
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
        Box::pin(async {
            Err(AppError::NotImplemented(
                "platform::save_idempotent_response",
            ))
        })
    }

    fn release<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::release_idempotency")) })
    }
}

impl OutboxRepository for StubRepositories {
    fn enqueue<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _event: NewOutboxEvent<'a>,
    ) -> BoxFuture<'a, Result<Option<OutboxEventId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::enqueue_event")) })
    }

    fn claim_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner: &'a str,
        _limit: i64,
        _lease_seconds: i64,
    ) -> BoxFuture<'a, Result<Vec<OutboxEvent>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::claim_events")) })
    }

    fn mark_done<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner: &'a str,
        _id: OutboxEventId,
        _lease_attempts: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::mark_event_done")) })
    }

    fn mark_failed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner: &'a str,
        _id: OutboxEventId,
        _lease_attempts: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::mark_event_failed")) })
    }
}

impl RateLimitRepository for StubRepositories {
    fn hit_fixed_window<'a>(
        &'a self,
        _subject: &'a str,
        _action: &'a str,
        _window_seconds: u64,
        _limit: i32,
    ) -> BoxFuture<'a, Result<RateLimitOutcome, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::hit_rate_limit")) })
    }

    fn peek_fixed_window<'a>(
        &'a self,
        _subject: &'a str,
        _action: &'a str,
        _window_seconds: u64,
    ) -> BoxFuture<'a, Result<Option<RateLimitOutcome>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::peek_rate_limit")) })
    }

    fn clear_window<'a>(
        &'a self,
        _subject: &'a str,
        _action: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::clear_rate_limit")) })
    }
}

impl OrderRepository for StubRepositories {
    fn apply_refund_success<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _refund_cent: i64,
        _lines: &'a [b2b_modules::RefundLineSettlement],
        _operator_user_id: Option<b2b_core::UserId>,
        _now: chrono::DateTime<chrono::Utc>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("orders::apply_refund_success")) })
    }

    fn close_refunded_before_outbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _from_status: &'a str,
        _reason: &'a str,
        _operator_user_id: Option<b2b_core::UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "orders::close_refunded_before_outbound",
            ))
        })
    }

    fn allocate_order_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<OrderId, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::allocate_order_id")) })
    }

    fn submit_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _order_no: &'a DocumentNo,
        _input: &'a SubmitOrderInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::submit_order")) })
    }

    fn list_customer_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _filter: &'a OrderListFilter,
    ) -> BoxFuture<'a, Result<(Vec<OrderSummaryView>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::list_customer_orders")) })
    }

    fn list_admin_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a AdminOrderFilter,
    ) -> BoxFuture<'a, Result<(Vec<OrderSummaryView>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::list_admin_orders")) })
    }

    fn find_order_detail<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<OrderDetailView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::find_order_detail")) })
    }

    fn lock_order_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<OrderSnapshot>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::lock_order_by_no")) })
    }

    fn lock_order_by_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<OrderSnapshot>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::lock_order_by_id")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn cancel_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _from_status: &'a str,
        _reason: &'a str,
        _operator_user_id: UserId,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::cancel_order")) })
    }

    fn close_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _reason: &'a str,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::close_order")) })
    }

    fn mark_paid<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _paid_cent: i64,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::mark_paid")) })
    }

    fn mark_printed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::mark_printed")) })
    }

    fn mark_outbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::mark_outbound")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_delivery_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _from_status: &'a str,
        _to_status: &'a str,
        _event: &'a str,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::mark_delivery_status")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_signed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _collected_cent: i64,
        _recovery_cent: i64,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::mark_signed")) })
    }

    fn close_after_rejection<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _reason: &'a str,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::close_after_rejection")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn close_after_cancellation<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _from_status: &'a str,
        _reason: &'a str,
        _operator_user_id: Option<UserId>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::close_after_cancellation")) })
    }

    fn due_payment_order_ids<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _now: chrono::DateTime<chrono::Utc>,
        _limit: i64,
    ) -> BoxFuture<'a, Result<Vec<OrderId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::due_payment_order_ids")) })
    }

    fn historical_order_counts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_code: &'a str,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<(i64, i64)>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::historical_order_counts")) })
    }

    fn set_order_warehouse<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _from_warehouse_id: WarehouseId,
        _to_warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::set_order_warehouse")) })
    }
}

impl AfterSaleRepository for StubRepositories {
    fn find_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<AfterSaleRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::find_by_no")) })
    }

    fn lock_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<AfterSaleRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::lock_by_no")) })
    }

    fn create<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewAfterSale,
        _actor_user_id: i64,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<AfterSaleRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::create")) })
    }

    fn list_customer<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a AfterSaleCustomerFilter,
    ) -> BoxFuture<'a, Result<(Vec<AfterSaleRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::list_customer")) })
    }

    fn list_admin<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a AfterSaleAdminFilter,
    ) -> BoxFuture<'a, Result<(Vec<AfterSaleRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::list_admin")) })
    }

    fn occupied_for_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: i64,
    ) -> BoxFuture<'a, Result<Vec<OccupiedAfterSale>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::occupied_for_order")) })
    }

    fn transition<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
        _event: &'a str,
        _reject_reason: Option<&'a str>,
        _operator_user_id: Option<i64>,
        _now: DateTime<Utc>,
        _request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::transition")) })
    }

    fn receive<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _update: &'a AfterSaleReceiveUpdate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::receive")) })
    }

    fn bind_proof_files<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_id: i64,
        _file_ids: &'a [i64],
        _allowed_owner_user_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::bind_proof_files")) })
    }
}

impl CancellationRepository for StubRepositories {
    fn create<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewCancellation,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::create_cancellation")) })
    }

    fn find_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _cancel_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::find_cancellation_by_no")) })
    }

    fn lock_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _cancel_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::lock_cancellation_by_no")) })
    }

    fn find_active_by_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::find_active_cancellation")) })
    }

    fn complete<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _cancellation_id: i64,
        _completed_at: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::complete_cancellation")) })
    }

    fn cancel<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _cancellation_id: i64,
        _withdrawn_at: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::cancel_cancellation")) })
    }
}

impl b2b_modules::InvoiceRepository for StubRepositories {}

impl b2b_modules::SettlementRepository for StubRepositories {}

impl b2b_modules::CashLedgerRepository for StubRepositories {}

impl b2b_modules::PurchaseRepository for StubRepositories {}

impl RefundRepository for StubRepositories {
    fn create_pending<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewPendingRefund,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::create_pending_refund")) })
    }
}

impl RefundExecutionRepository for StubRepositories {
    fn create<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewRefundRecord,
    ) -> BoxFuture<'a, Result<RefundRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::create")) })
    }

    fn find_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::find_by_no")) })
    }

    fn lock_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::lock_by_no")) })
    }

    fn lock_by_out_refund_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::lock_by_out_refund_no")) })
    }

    fn latest_for_after_sale<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_id: i64,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::latest_for_after_sale")) })
    }

    fn list<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a RefundListFilter,
    ) -> BoxFuture<'a, Result<(Vec<RefundRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::list")) })
    }

    fn mark_channel_result<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _refund_id: i64,
        _from_statuses: &'a [&'a str],
        _to_status: &'a str,
        _channel_refund_id: Option<&'a str>,
        _fail_reason: Option<&'a str>,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::mark_channel_result")) })
    }

    fn mark_succeeded<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _refund_id: i64,
        _channel_refund_id: Option<&'a str>,
        _confirmed_by: Option<i64>,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::mark_succeeded")) })
    }

    fn insert_notification<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewRefundNotification,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::insert_notification")) })
    }

    fn finish_notification<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _notification_key: &'a str,
        _refund_id: Option<i64>,
        _result: NotificationResult,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::finish_notification")) })
    }

    fn notifications_for_refund<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _refund_id: i64,
    ) -> BoxFuture<'a, Result<Vec<RefundNotificationRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("refund::notifications_for_refund")) })
    }
}

impl CashCollectionRepository for StubRepositories {
    fn create_pending<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_id: i64,
        _receivable_cent: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::create_cash_collection")) })
    }

    fn find_by_task_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CashCollectionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::find_collection")) })
    }

    fn lock_by_task_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CashCollectionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::lock_collection")) })
    }

    fn find_task_scope<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<FinanceTaskScope>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::find_task_scope")) })
    }

    fn confirm<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _collection_id: i64,
        _amount_cent: i64,
        _confirmed_by: i64,
        _confirmed_at: chrono::DateTime<chrono::Utc>,
        _from_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::confirm_collection")) })
    }

    fn list<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a CashCollectionFilter,
    ) -> BoxFuture<'a, Result<CashCollectionList, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::list_collections")) })
    }

    fn find_voucher_file<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FinanceFile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::find_voucher_file")) })
    }
}

impl PaperReceiptRepository for StubRepositories {
    fn generate<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_version_id: i64,
        _page_total: i32,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::generate_receipts")) })
    }

    fn find_receipt<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_id: i64,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptPageRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::find_receipt")) })
    }

    fn receive<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_id: i64,
        _received_by: i64,
        _received_at: chrono::DateTime<chrono::Utc>,
        _archived_location: Option<&'a str>,
        _remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::receive_receipt")) })
    }

    fn list_summaries<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a PaperReceiptFilter,
    ) -> BoxFuture<'a, Result<PaperReceiptList, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::list_receipts")) })
    }

    fn find_summary_by_note_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptSummaryRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::find_receipt_summary")) })
    }

    fn find_detail<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptDetail>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::find_receipt_detail")) })
    }
}

impl ReservationRepository for StubRepositories {
    fn reserve<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _warehouse_id: WarehouseId,
        _lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::reserve")) })
    }

    fn release<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::release")) })
    }

    fn plan_outbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<OutboundCostPlan, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::plan_outbound")) })
    }

    fn consume<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _warehouse_id: WarehouseId,
        _lines: &'a [ConsumedOutboundLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::consume")) })
    }

    fn restock_return<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _inbound_id: i64,
        _movement_kind: &'a str,
        _lines: &'a [ReturnRestockLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::restock_return")) })
    }

    fn restock_after_sale<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [AfterSaleRestockLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::restock_after_sale")) })
    }

    fn purchase_in<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [PurchaseInLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::purchase_in")) })
    }

    fn purchase_return_out<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [PurchaseReturnOutLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseReturnOutCost>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::purchase_return_out")) })
    }

    fn snapshot_balances<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::BalanceRow>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::snapshot_balances")) })
    }

    fn lock_balance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_id: SkuId,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::BalanceSnapshot>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::lock_balance")) })
    }

    fn lock_active_reservations<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_id: SkuId,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::ActiveReservation>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "inventory::lock_active_reservations",
            ))
        })
    }

    fn list_active_order_ids<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::list_active_order_ids")) })
    }

    fn lock_order_reservations<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _order_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::ActiveReservation>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "inventory::lock_order_reservations",
            ))
        })
    }

    fn lock_balance_rows<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_id: SkuId,
        _warehouse_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::lock_balance_rows")) })
    }

    fn move_order_reservations<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: i64,
        _from_warehouse_id: WarehouseId,
        _to_warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "inventory::move_order_reservations",
            ))
        })
    }

    fn post_variance_loss_marker<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _outbound_item_id: i64,
        _sku_id: SkuId,
        _reason: &'a str,
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "inventory::post_variance_loss_marker",
            ))
        })
    }

    fn release_reservation_qty<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_id: SkuId,
        _takes: &'a [b2b_modules::ReservationTake],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "inventory::release_reservation_qty",
            ))
        })
    }

    fn count_post<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [b2b_modules::CountPostLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::CountPostResult>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::count_post")) })
    }

    fn transfer_out<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [b2b_modules::TransferOutLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::TransferOutCost>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::transfer_out")) })
    }

    fn transfer_in<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [b2b_modules::TransferInLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::transfer_in")) })
    }

    fn stock_outbound_post<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _movement_kind: &'a str,
        _reason: &'a str,
        _lines: &'a [b2b_modules::StockOutboundPostLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::StockOutboundPostCost>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::stock_outbound_post")) })
    }
}

impl OutboundRepository for StubRepositories {
    fn create_sale_outbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSaleOutbound,
    ) -> BoxFuture<'a, Result<CreatedSaleOutbound, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::create_sale_outbound",
            ))
        })
    }

    fn find_sale_unit_costs<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<SaleOutboundCost>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::find_sale_unit_costs",
            ))
        })
    }

    fn list_stock_outbounds<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a b2b_modules::StockOutboundFilter,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::StockOutboundRecord>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::list_stock_outbounds",
            ))
        })
    }

    fn insert_stock_outbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::NewStockOutbound<'a>,
        _items: &'a [b2b_modules::NewStockOutboundItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::insert_stock_outbound",
            ))
        })
    }

    fn find_stock_outbound_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _outbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::StockOutboundRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::find_stock_outbound_by_no",
            ))
        })
    }

    fn lock_stock_outbound_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _outbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::StockOutboundRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::lock_stock_outbound_by_no",
            ))
        })
    }

    fn set_stock_outbound_item_cost<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _item_id: i64,
        _unit_cost: rust_decimal::Decimal,
        _amount: rust_decimal::Decimal,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::set_stock_outbound_item_cost",
            ))
        })
    }

    fn mark_stock_outbound_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _outbound_id: i64,
        _total_cost: rust_decimal::Decimal,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::mark_stock_outbound_confirmed",
            ))
        })
    }
}

impl StockOpsRepository for StubRepositories {}

impl ReturnInboundRepository for StubRepositories {
    fn find_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _inbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReturnInboundRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("fulfillment::find_return_inbound")) })
    }

    fn lock_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _inbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReturnInboundRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("fulfillment::lock_return_inbound")) })
    }

    fn create_rejected<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewRejectedInbound,
    ) -> BoxFuture<'a, Result<ReturnInboundRecord, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::create_rejected_inbound",
            ))
        })
    }

    fn create_cancellation<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewCancellationInbound,
    ) -> BoxFuture<'a, Result<ReturnInboundRecord, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::create_cancellation_inbound",
            ))
        })
    }

    fn accept<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _inbound_id: i64,
        _accepted_by: UserId,
        _accepted_at: chrono::DateTime<chrono::Utc>,
        _items: &'a [AcceptedReturnItem],
        _remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("fulfillment::accept_inbound")) })
    }

    fn mark_cancelled<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _inbound_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::mark_inbound_cancelled",
            ))
        })
    }

    fn has_pending_for_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "fulfillment::has_pending_return_inbound",
            ))
        })
    }
}

impl DeliveryNoteRepository for StubRepositories {
    fn find_note_by_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryNoteRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::find_note_by_order")) })
    }

    fn find_note_order_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::find_note_order_no")) })
    }

    fn find_note<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryNoteRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::find_note")) })
    }

    fn create_note<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewDeliveryNote,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::create_note")) })
    }

    fn void_active_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<Option<i32>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::void_active_version")) })
    }

    fn append_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
        _version_no: i32,
        _snapshot: &'a DeliveryNoteSnapshot,
        _page_total: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::append_version")) })
    }

    fn load_print_context<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<PrintContext, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::load_print_context")) })
    }

    fn find_print_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<PrintSettingsRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::find_print_settings")) })
    }

    fn update_print_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _shop_name: &'a str,
        _shop_phone: &'a str,
        _lines_per_page: i32,
        _margin_mm: i32,
        _footer_note: &'a str,
    ) -> BoxFuture<'a, Result<PrintSettingsRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::update_print_settings")) })
    }

    fn has_failed_print_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::has_failed_print_job")) })
    }

    fn void_note_for_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::void_note_for_order")) })
    }
}

impl PrintJobRepository for StubRepositories {
    fn find_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_id: i64,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::find_job")) })
    }

    fn create_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::NewPrintJob,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::create_job")) })
    }

    fn confirm_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_id: i64,
        _printed_by: i64,
        _printed_at: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::confirm_job")) })
    }

    fn fail_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_id: i64,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::fail_job")) })
    }

    fn void_jobs_for_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _note_no: &'a str,
        _version_no: i32,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::void_jobs_for_version")) })
    }

    fn void_jobs_for_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::void_jobs_for_order")) })
    }

    fn list_jobs<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a PrintJobFilter,
    ) -> BoxFuture<'a, Result<(Vec<PrintJobRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("documents::list_jobs")) })
    }
}

impl DeliveryTaskRepository for StubRepositories {
    fn find_task_header<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskHeader>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_task_header")) })
    }

    fn find_task<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_task")) })
    }

    fn find_task_by_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_task_by_order")) })
    }

    fn lock_task<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::lock_task")) })
    }

    fn publish<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::publish")) })
    }

    fn unpublish<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::unpublish")) })
    }

    fn assign<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _courier_id: i64,
        _assigned_by: UserId,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::assign")) })
    }

    fn grab<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _courier_id: i64,
        _assigned_by: UserId,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::grab")) })
    }

    fn start<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::start")) })
    }

    fn complete_sign<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _signed_at: chrono::DateTime<chrono::Utc>,
        _delivery_fee_cent: i64,
        _collected_cent: i64,
        _recovery_cent: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::complete_sign")) })
    }

    fn retry_delivery<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::retry_delivery")) })
    }

    fn reject_to_cancelled<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::reject_to_cancelled")) })
    }

    fn transfer_to<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _from_courier_id: i64,
        _to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::transfer_to")) })
    }

    fn force_transfer_to<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
        _from_courier_id: i64,
        _to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::force_transfer_to")) })
    }

    fn cancel_for_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::cancel_for_order")) })
    }

    fn list_tasks<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a DeliveryTaskFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryTaskRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::list_tasks")) })
    }

    fn list_courier_fees<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
        _from: chrono::DateTime<chrono::Utc>,
        _to: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Vec<CourierFeeRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::list_courier_fees")) })
    }
}

impl CourierRepository for StubRepositories {
    fn find_by_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "delivery::find_courier_by_identity",
            ))
        })
    }

    fn find_available<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_available_courier")) })
    }

    fn lock_available<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::lock_available_courier")) })
    }

    fn list_couriers<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _status: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<CourierAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::list_couriers")) })
    }

    fn find_courier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_courier")) })
    }

    fn lock_courier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::lock_courier")) })
    }

    fn find_identity_binding<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierIdentityBinding>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_identity_binding")) })
    }

    fn find_courier_by_phone<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::find_courier_by_phone")) })
    }

    fn create_courier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
        _name: &'a str,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<CourierAdminView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::create_courier")) })
    }

    fn count_active_tasks<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::count_active_tasks")) })
    }

    fn set_courier_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("delivery::set_courier_status")) })
    }
}

impl b2b_modules::SalespersonRepository for StubRepositories {
    fn list_salespeople<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a b2b_modules::SalespersonFilter,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::SalespersonAdminView>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::list_salespeople")) })
    }

    fn find_salesperson<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::SalespersonAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::find_salesperson")) })
    }

    fn lock_salesperson<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::SalespersonAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::lock_salesperson")) })
    }

    fn find_by_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::SalespersonAdminView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::find_by_identity")) })
    }

    fn find_identity_binding<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::SalespersonIdentityBinding>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "salespeople::find_identity_binding",
            ))
        })
    }

    fn create_salesperson<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
        _name: &'a str,
        _phone: &'a str,
        _region_text: &'a str,
        _remark: &'a str,
    ) -> BoxFuture<'a, Result<b2b_modules::SalespersonAdminView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::create_salesperson")) })
    }

    fn update_profile<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _name: &'a str,
        _phone: &'a str,
        _region_text: &'a str,
        _remark: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::update_profile")) })
    }

    fn set_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("salespeople::set_status")) })
    }
}

impl b2b_modules::AgreementRepository for StubRepositories {
    fn list_agreements<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::AgreementRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::list_agreements")) })
    }

    fn find_agreement_by_code<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _code: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::AgreementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "agreements::find_agreement_by_code",
            ))
        })
    }

    fn lock_agreement_by_code<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _code: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::AgreementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "agreements::lock_agreement_by_code",
            ))
        })
    }

    fn list_versions<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::AgreementVersionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::list_versions")) })
    }

    fn find_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
        _version_no: i32,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::AgreementVersionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::find_version")) })
    }

    fn lock_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
        _version_no: i32,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::AgreementVersionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::lock_version")) })
    }

    fn find_published<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::AgreementVersionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::find_published")) })
    }

    fn next_version_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
    ) -> BoxFuture<'a, Result<i32, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::next_version_no")) })
    }

    fn create_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
        _version_no: i32,
        _title: &'a str,
        _content_html: &'a str,
        _created_by: Option<i64>,
    ) -> BoxFuture<'a, Result<b2b_modules::AgreementVersionRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::create_version")) })
    }

    fn archive_published<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::archive_published")) })
    }

    fn mark_published<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
        _version_no: i32,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::mark_published")) })
    }

    fn mark_archived<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _agreement_id: i64,
        _version_no: i32,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("agreements::mark_archived")) })
    }

    fn find_public_published<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _code: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::PublicAgreementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "agreements::find_public_published",
            ))
        })
    }
}

impl b2b_modules::SettingsRepository for StubRepositories {
    fn load_shop_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<b2b_modules::ShopSettingsRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::load_shop_settings")) })
    }

    fn lock_shop_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<b2b_modules::ShopSettingsRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::lock_shop_settings")) })
    }

    fn update_shop_info<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::ShopInfoUpdate,
    ) -> BoxFuture<'a, Result<b2b_modules::ShopSettingsRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::update_shop_info")) })
    }

    fn update_trade_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::TradeSettingsUpdate,
    ) -> BoxFuture<'a, Result<b2b_modules::ShopSettingsRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::update_trade_settings")) })
    }

    fn update_payment_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::PaymentSettingsUpdate,
    ) -> BoxFuture<'a, Result<b2b_modules::ShopSettingsRecord, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settings::update_payment_settings",
            ))
        })
    }

    fn update_miniprogram_app_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _app_id: &'a str,
    ) -> BoxFuture<'a, Result<b2b_modules::ShopSettingsRecord, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settings::update_miniprogram_app_id",
            ))
        })
    }

    fn find_secrets<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _names: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::SecretRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::find_secrets")) })
    }

    fn upsert_secret<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
        _cipher_text: &'a [u8],
        _nonce: &'a [u8],
        _key_version: i16,
        _updated_by: Option<i64>,
    ) -> BoxFuture<'a, Result<b2b_modules::SecretRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::upsert_secret")) })
    }

    fn delete_secret<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("settings::delete_secret")) })
    }

    fn distinct_secret_key_versions<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<i16>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settings::distinct_secret_key_versions",
            ))
        })
    }
}

impl RecoveryProductRepository for StubRepositories {
    fn list_products<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _status: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("recovery::list_products")) })
    }

    fn find_product<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _product_id: i64,
    ) -> BoxFuture<'a, Result<Option<RecoveryProductRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("recovery::find_product")) })
    }

    fn find_product_by_name<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
    ) -> BoxFuture<'a, Result<Option<RecoveryProductRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("recovery::find_product_by_name")) })
    }

    fn create_product<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
        _unit_name: &'a str,
        _unit_price_cent: i64,
    ) -> BoxFuture<'a, Result<RecoveryProductRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("recovery::create_product")) })
    }

    fn set_product_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _product_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("recovery::set_product_status")) })
    }
}

impl TransferRequestRepository for StubRepositories {
    fn find_pending_for_task<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::find_pending_for_task")) })
    }

    fn list_for_task<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_no: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TransferRequestRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::list_for_task")) })
    }

    fn find_request<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::find_request")) })
    }

    fn lock_request<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::lock_request")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_pending<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_id: i64,
        _task_no: &'a str,
        _from_courier_id: i64,
        _to_courier_id: i64,
        _initiated_by: &'a str,
        _reason: &'a str,
        _proof_file_id: Option<i64>,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::create_pending")) })
    }

    fn mark_decided<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _request_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::mark_decided")) })
    }

    fn expire_pending<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_id: i64,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::expire_pending")) })
    }

    fn list_pending_incoming<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IncomingTransferRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("transfer::list_pending_incoming")) })
    }
}

impl SignRepository for StubRepositories {
    fn load_sign_lines<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: i64,
    ) -> BoxFuture<'a, Result<Vec<SignOrderLine>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::load_sign_lines")) })
    }

    fn list_recovery_products<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::list_recovery_products")) })
    }

    fn find_recovery_products<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _recovery_product_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::find_recovery_products")) })
    }

    fn find_sign_by_task<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_id: i64,
    ) -> BoxFuture<'a, Result<Option<SignRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::find_sign_by_task")) })
    }

    fn create_sign<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSignRecord,
    ) -> BoxFuture<'a, Result<SignRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::create_sign")) })
    }

    fn find_shortage_inbound_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _task_id: i64,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::find_shortage_inbound_no")) })
    }

    fn create_shortage_inbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewShortageInbound,
    ) -> BoxFuture<'a, Result<String, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::create_shortage_inbound")) })
    }

    fn find_proof_file<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
    ) -> BoxFuture<'a, Result<Option<SignProofFile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("sign::find_proof_file")) })
    }
}

impl SessionRepository for StubRepositories {
    fn load_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _token_hash: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<SessionView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::load_session")) })
    }

    fn load_staff_data_scope<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _user_id: UserId,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::StaffDataScope>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::load_staff_data_scope")) })
    }

    fn auth_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::auth_version")) })
    }

    fn bump_auth_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::bump_auth_version")) })
    }

    fn find_staff_login<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _login_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<StaffLogin>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::find_staff_login")) })
    }

    fn find_staff_password_hash<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::find_staff_password_hash",
            ))
        })
    }

    fn create_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionId, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::create_session")) })
    }

    fn revoke_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _session_id: SessionId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::revoke_session")) })
    }

    fn set_identity_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
        _status: IdentityStatus,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::set_identity_status")) })
    }

    fn identity_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<IdentityStatus>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::identity_status")) })
    }

    fn user_id_of_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<UserId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::user_id_of_identity")) })
    }

    fn active_permission_holder_count<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _permission: &'a str,
        _exclude: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::active_permission_holder_count",
            ))
        })
    }

    fn touch_last_login<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::touch_last_login")) })
    }

    fn load_permission_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::load_permission_group")) })
    }

    fn group_by_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::group_by_id")) })
    }

    fn replace_group_permissions<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
        _permissions: &'a [String],
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::replace_group_permissions",
            ))
        })
    }

    fn identities_in_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IdentityId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::identities_in_group")) })
    }

    fn group_has_non_staff_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::group_has_non_staff_identity",
            ))
        })
    }

    fn find_identities_by_phone<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::PhoneIdentityRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::find_identities_by_phone",
            ))
        })
    }

    fn ensure_customer_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::ensure_customer_identity",
            ))
        })
    }

    fn ensure_courier_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::ensure_courier_identity",
            ))
        })
    }

    fn ensure_salesperson_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::ensure_salesperson_identity",
            ))
        })
    }
}

impl StubRepositories {
    /// 以 `Arc` 形式取出，便于同一实例装配到四个门面。
    #[must_use]
    pub fn shared() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self)
    }
}

impl OpeningStockRepository for StubRepositories {
    fn post_opening_stock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _line: &'a OpeningStockLine,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::post_opening_stock")) })
    }

    fn balances_for_sku<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_code: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StockBalanceView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::stock_balances")) })
    }

    fn movements_for_sku<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_code: &'a str,
        _limit: i64,
    ) -> BoxFuture<'a, Result<Vec<StockMovementView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::stock_movements")) })
    }

    fn available_for_skus<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_ids: &'a [b2b_core::SkuId],
    ) -> BoxFuture<'a, Result<Vec<(b2b_core::SkuId, i64)>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::available_stock")) })
    }

    fn warehouse_by_code<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _code: &'a str,
    ) -> BoxFuture<'a, Result<Option<WarehouseId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::warehouse_by_code")) })
    }
}

impl CustomerRepository for StubRepositories {
    fn shop_payment_methods<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<PaymentMethodSet, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::shop_payment_methods")) })
    }

    fn shop_min_order_cent<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::shop_min_order_cent")) })
    }

    fn shop_pay_timeout_minutes<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "customer::shop_pay_timeout_minutes",
            ))
        })
    }

    fn shop_after_sale_days<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::shop_after_sale_days")) })
    }

    fn find_by_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::find_by_identity")) })
    }

    fn find_by_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::find_by_id")) })
    }

    fn find_by_phone<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _phone: &'a str,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::find_by_phone")) })
    }

    fn find_by_ids<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_ids: &'a [CustomerId],
    ) -> BoxFuture<'a, Result<Vec<CustomerProfile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::find_by_ids")) })
    }

    fn identity_profile<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<IdentityProfile>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::identity_profile")) })
    }

    fn submit_application<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
        _input: &'a CustomerApplicationInput,
    ) -> BoxFuture<'a, Result<ApplicationSubmitOutcome, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::submit_application")) })
    }

    fn assign_owner_for_application<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _expected_owner: Option<IdentityId>,
        _salesperson_id: IdentityId,
        _reason: &'a str,
        _actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "customer::assign_owner_for_application",
            ))
        })
    }

    fn find_active_invite_by_token<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _token: &'a str,
    ) -> BoxFuture<'a, Result<Option<InviteAttributionCandidate>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "customer::find_active_invite_by_token",
            ))
        })
    }

    fn record_invite_hit<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _invite_id: i64,
        _user_id: Option<UserId>,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::record_invite_hit")) })
    }

    fn review<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _decision: &'a ReviewDecision,
        _actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::review")) })
    }

    fn list<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a CustomerFilter,
    ) -> BoxFuture<'a, Result<(Vec<CustomerProfile>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::list")) })
    }

    fn replace_payment_methods<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_ids: &'a [CustomerId],
        _payment: PaymentMethodSet,
        _scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "customer::replace_payment_methods",
            ))
        })
    }

    fn transfer<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _guard: TransferGuard,
        _to_salesperson_id: IdentityId,
        _reason: &'a str,
        _actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<CustomerProfile, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::transfer")) })
    }

    fn ownership_changes<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<OwnershipChange>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::ownership_changes")) })
    }

    fn levels<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _active_only: bool,
    ) -> BoxFuture<'a, Result<Vec<CustomerLevel>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::levels")) })
    }

    fn upsert_level<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _level_id: Option<CustomerLevelId>,
        _input: &'a CustomerLevelInput,
    ) -> BoxFuture<'a, Result<CustomerLevel, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::upsert_level")) })
    }

    fn update_profile<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _input: &'a CustomerProfileUpdate,
        _scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<CustomerProfile, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::update_profile")) })
    }

    fn set_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _target: CustomerStatus,
        _scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::set_status")) })
    }

    fn assign_level<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _level_id: CustomerLevelId,
        _scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::assign_level")) })
    }

    fn addresses<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<CustomerAddress>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::addresses")) })
    }

    fn save_address<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _address_id: Option<i64>,
        _input: &'a AddressInput,
    ) -> BoxFuture<'a, Result<CustomerAddress, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::save_address")) })
    }

    fn delete_address<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _address_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::delete_address")) })
    }

    fn set_default_address<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _address_id: i64,
    ) -> BoxFuture<'a, Result<CustomerAddress, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::set_default_address")) })
    }

    fn create_invite<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: IdentityId,
        _share_target: &'a str,
        _share_ref: Option<&'a str>,
    ) -> BoxFuture<'a, Result<SalespersonInvite, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::create_invite")) })
    }

    fn resolve_invite<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _token: &'a str,
        _user_id: Option<UserId>,
        _customer_id: Option<CustomerId>,
    ) -> BoxFuture<'a, Result<InviteResolution, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::resolve_invite")) })
    }

    fn add_visit<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a VisitInput,
    ) -> BoxFuture<'a, Result<VisitRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::add_visit")) })
    }

    fn visits<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _scope: &'a RecordScope,
    ) -> BoxFuture<'a, Result<Vec<VisitRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::visits")) })
    }

    fn add_follow_up<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a FollowUpInput,
    ) -> BoxFuture<'a, Result<FollowUpRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::add_follow_up")) })
    }

    fn follow_ups<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _scope: &'a RecordScope,
    ) -> BoxFuture<'a, Result<Vec<FollowUpRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::follow_ups")) })
    }

    fn count_customers_by_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_name: &'a str,
        _owner: Option<b2b_core::IdentityId>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "customer::count_customers_by_group",
            ))
        })
    }

    fn upsert_opening_balance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a OpeningBalanceInput,
        _import_batch_id: Option<i64>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::upsert_opening_balance")) })
    }

    fn find_level_by_name<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
    ) -> BoxFuture<'a, Result<Option<CustomerLevelId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("customer::find_level_by_name")) })
    }

    fn upsert_imported_customer<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
        _company_name: &'a str,
        _contact_name: &'a str,
        _phone: &'a str,
        _group_name: &'a str,
        _level_id: Option<CustomerLevelId>,
        _payment: PaymentMethodSet,
    ) -> BoxFuture<'a, Result<CustomerId, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "customer::upsert_imported_customer",
            ))
        })
    }
}

impl b2b_modules::FinanceReadRepository for StubRepositories {}

impl b2b_modules::ManualStockInRepository for StubRepositories {}

impl CatalogRepository for StubRepositories {
    fn categories<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _include_hidden: bool,
    ) -> BoxFuture<'a, Result<Vec<CategoryNode>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::categories")) })
    }

    fn products<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ProductFilter,
    ) -> BoxFuture<'a, Result<(Vec<ProductView>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::products")) })
    }

    fn product<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _product_id: b2b_core::ProductId,
    ) -> BoxFuture<'a, Result<Option<ProductView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::product")) })
    }

    fn create_category<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
        _parent_id: Option<b2b_core::CategoryId>,
        _icon_key: Option<&'a str>,
        _sort_no: i32,
    ) -> BoxFuture<'a, Result<CategoryNode, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::create_category")) })
    }

    fn create_product<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a ProductInput,
    ) -> BoxFuture<'a, Result<ProductView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::create_product")) })
    }

    fn set_product_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _product_id: b2b_core::ProductId,
        _status: ProductStatus,
    ) -> BoxFuture<'a, Result<ProductView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::set_product_status")) })
    }

    fn set_level_price<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_unit_id: SkuUnitId,
        _level_id: CustomerLevelId,
        _amount_cent: Option<i64>,
        _coupon_allowed: bool,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::set_level_price")) })
    }

    fn find_sku_unit<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_code: &'a str,
        _unit_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::SkuUnitRef>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::find_sku_unit")) })
    }

    fn find_category_by_name<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _parent_id: Option<b2b_core::CategoryId>,
        _name: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_core::CategoryId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::find_category_by_name")) })
    }

    fn find_product_by_code<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _code: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_core::ProductId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::find_product_by_code")) })
    }

    fn warehouses<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::WarehouseView>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn sku_statuses<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::SkuStatusRef>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::sku_statuses")) })
    }

    fn skus_in_category<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _category_id: i64,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::SkuStatusRef>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::skus_in_category")) })
    }
}

impl PricingRepository for StubRepositories {
    fn price_facts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _sku_unit_ids: &'a [SkuUnitId],
    ) -> BoxFuture<'a, Result<Vec<UnitPriceFacts>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("pricing::price_facts")) })
    }

    fn all_price_facts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<UnitPriceFacts>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("pricing::all_price_facts")) })
    }

    fn upsert_customer_price<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _sku_unit_id: SkuUnitId,
        _amount_cent: i64,
        _coupon_allowed: bool,
        _actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("pricing::upsert_customer_price")) })
    }

    fn delete_customer_price<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _sku_unit_id: SkuUnitId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("pricing::delete_customer_price")) })
    }

    fn customer_prices<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::CustomerPrice>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("pricing::customer_prices")) })
    }
}

impl CartRepository for StubRepositories {
    fn load<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner_user_id: UserId,
        _acting_customer_id: Option<CustomerId>,
    ) -> BoxFuture<'a, Result<CartSnapshot, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("cart::load")) })
    }

    fn add_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner_user_id: UserId,
        _acting_customer_id: Option<CustomerId>,
        _sku_unit_id: SkuUnitId,
        _qty: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("cart::add_item")) })
    }

    fn update_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner_user_id: UserId,
        _acting_customer_id: Option<CustomerId>,
        _item_id: i64,
        _qty: Option<i64>,
        _sku_unit_id: Option<SkuUnitId>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("cart::update_item")) })
    }

    fn remove_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner_user_id: UserId,
        _acting_customer_id: Option<CustomerId>,
        _item_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("cart::remove_item")) })
    }
}

impl QuoteRepository for StubRepositories {
    fn warehouse_active<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("quote::warehouse_active")) })
    }

    fn insert_quote<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _draft: &'a QuoteDraft,
        _snapshot: Value,
        _version_hash: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("quote::insert_quote")) })
    }

    fn find_quote<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _quote_id: b2b_core::QuoteId,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::QuoteView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("quote::find_quote")) })
    }

    fn lock_quote<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _quote_id: b2b_core::QuoteId,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::QuoteView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("quote::lock_quote")) })
    }

    fn consume<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _quote_id: b2b_core::QuoteId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("quote::consume")) })
    }
}

impl b2b_modules::CouponRepository for StubRepositories {
    fn list_customer_coupons<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::MyCouponView>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn claim<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _coupon_id: i64,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::ClaimedCoupon, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("coupon::claim")) })
    }

    fn load_facts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _coupon_instance_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::CouponFacts>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn occupy<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _order_id: Option<OrderId>,
        _coupon_instance_ids: &'a [i64],
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::OccupiedCoupon>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn attach_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _coupon_instance_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }

    fn lock_refund_coupons<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::CouponRefundFact>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_coupon_restore<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _order_coupon_id: i64,
        _coupon_instance_id: i64,
        _add_cent: i64,
        _restored_status: &'a str,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Ok(false) })
    }

    fn release<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Ok(0) })
    }

    fn consume<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Ok(0) })
    }

    fn list_configs<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _status: Option<&'a str>,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::CouponConfigView>, i64), AppError>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }

    fn find_config<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _coupon_id: i64,
        _for_update: bool,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::CouponConfigView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn create_config<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _config: &'a b2b_modules::NewCouponConfig,
    ) -> BoxFuture<'a, Result<b2b_modules::CouponConfigView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("coupon::create_config")) })
    }

    fn set_config_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _coupon_id: i64,
        _expected: &'a str,
        _next: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Ok(0) })
    }

    fn list_batches<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _coupon_id: Option<i64>,
        _status: Option<&'a str>,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::CouponBatchView>, i64), AppError>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }

    fn find_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::CouponBatchView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn preview_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::NewCouponBatch,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::CouponBatchPreview, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("coupon::preview_batch")) })
    }

    fn issue_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::NewCouponBatch,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::CouponBatchView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("coupon::issue_batch")) })
    }

    fn withdraw_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_no: &'a str,
        _reason: &'a str,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::CouponBatchView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("coupon::withdraw_batch")) })
    }

    fn create_page<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a b2b_modules::DecorationPageInput,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::PageView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::create_page")) })
    }

    fn list_pages<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::PageView>, i64), AppError>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }

    fn find_page<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::PageView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn save_page_draft<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page_id: i64,
        _title: &'a str,
        _remark: &'a str,
        _components: &'a [b2b_modules::DecorationComponentInput],
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::PageView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::save_page_draft")) })
    }

    fn publish_page<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page_id: i64,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::PageView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::publish_page")) })
    }

    fn rollback_page<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page_id: i64,
        _version_id: i64,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<(b2b_modules::PageView, Vec<i64>), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::rollback_page")) })
    }

    fn offline_page<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page_id: i64,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::PageView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::offline_page")) })
    }

    fn list_slots<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: b2b_modules::DecorationSlotKind,
        _status: Option<&'a str>,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::DecorationSlotView>, i64), AppError>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }

    fn find_slot<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: b2b_modules::DecorationSlotKind,
        _slot_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::DecorationSlotView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn create_slot<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: b2b_modules::DecorationSlotKind,
        _input: &'a b2b_modules::DecorationSlotInput,
        _created_by: Option<i64>,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::DecorationSlotView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::create_slot")) })
    }

    fn update_slot<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: b2b_modules::DecorationSlotKind,
        _slot_id: i64,
        _input: &'a b2b_modules::DecorationSlotInput,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::DecorationSlotView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::update_slot")) })
    }

    fn set_slot_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: b2b_modules::DecorationSlotKind,
        _slot_id: i64,
        _status: &'a str,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::DecorationSlotView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("decoration::set_slot_status")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_material<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
        _name: &'a str,
        _kind: &'a str,
        _group_id: Option<i64>,
        _created_by: Option<i64>,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::MaterialView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("material::create")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn list_materials<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: Option<&'a str>,
        _group_id: Option<i64>,
        _ungrouped: bool,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::MaterialView>, i64), AppError>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }

    fn find_material<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _material_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::MaterialView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn update_material<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _material_id: i64,
        _name: &'a str,
        _kind: &'a str,
        _group_change: b2b_modules::MaterialGroupChange,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::MaterialView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("material::update")) })
    }

    fn delete_material<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _material_id: i64,
    ) -> BoxFuture<'a, Result<Option<(b2b_modules::MaterialView, String)>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("material::delete")) })
    }

    fn lock_material_group_share<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Ok(false) })
    }

    fn create_material_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
        _sort_no: i32,
        _created_by: Option<i64>,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<b2b_modules::MaterialGroupView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("material_group::create")) })
    }

    fn list_material_groups<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<b2b_modules::MaterialGroupView>, i64), AppError>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }

    fn find_material_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::MaterialGroupView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn update_material_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
        _name: Option<&'a str>,
        _sort_no: Option<i32>,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::MaterialGroupView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("material_group::update")) })
    }

    fn delete_material_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Option<(b2b_modules::MaterialGroupView, i64)>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("material_group::delete")) })
    }

    fn list_public_slots<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _kind: b2b_modules::DecorationSlotKind,
        _now: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::DecorationSlotView>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn list_published_pages<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::PublishedPageSummary>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn find_published_page<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _slug: &'a str,
    ) -> BoxFuture<'a, Result<Option<b2b_modules::PublishedPageView>, AppError>> {
        Box::pin(async { Ok(None) })
    }
}

impl ImportRepository for StubRepositories {
    fn create_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_no: &'a str,
        _kind: ImportKind,
        _rows: &'a [Value],
        _actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<(i64, Vec<i64>), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("import::create_batch")) })
    }

    fn mark_row<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _row_id: i64,
        _ok: bool,
        _reason: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("import::mark_row")) })
    }

    fn complete_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _succeeded: bool,
        _success_rows: i32,
        _failed_rows: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("import::complete_batch")) })
    }

    fn find_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ImportBatchView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("import::find_batch")) })
    }

    fn rows<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _only_failed: bool,
    ) -> BoxFuture<'a, Result<Vec<ImportRowView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("import::rows")) })
    }
}

impl PaymentRepository for StubRepositories {
    fn find_inflight<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::find_inflight")) })
    }

    fn create<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewPayment,
    ) -> BoxFuture<'a, Result<PaymentRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::create")) })
    }

    fn find_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::find_by_no")) })
    }

    fn lock_by_out_trade_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::lock_by_out_trade_no")) })
    }

    fn transition<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _payment_id: b2b_core::PaymentId,
        _from: &'a [&'a str],
        _to: &'a str,
        _transaction_id: Option<&'a str>,
        _paid_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::transition")) })
    }

    fn insert_notification<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewNotification,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::insert_notification")) })
    }

    fn finish_notification<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _notification_key: &'a str,
        _payment_id: Option<b2b_core::PaymentId>,
        _result: NotificationResult,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::finish_notification")) })
    }

    fn list_by_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<PaymentRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::list_by_order")) })
    }

    fn has_succeeded<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::has_succeeded")) })
    }

    fn find_succeeded_by_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("payment::find_succeeded_by_order")) })
    }
}

impl NotificationRepository for StubRepositories {
    fn append<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _draft: &'a NotificationDraft,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::append")) })
    }

    fn record_untouched<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _node: &'a str,
        _order_id: Option<OrderId>,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::record_untouched")) })
    }

    fn list_for_customer<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _limit: i64,
    ) -> BoxFuture<'a, Result<Vec<NotificationView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::list_for_customer")) })
    }
}

impl b2b_modules::ReportRepository for StubRepositories {}

impl b2b_modules::archive_center::ArchiveRepository for StubRepositories {}

impl b2b_modules::dashboard::DashboardRepository for StubRepositories {}
