//! 业务模块层。
//!
//! 分层约定（见仓库根 `AGENTS.md`）：
//! - 每个模块只有一个写入主权，其他模块与 HTTP 层只能通过本层门面访问；
//! - 门面方法签名描述「做什么」，不暴露表名、SQL 或事务细节；
//! - 每个模块对外的 repository 端口定义在本层，实现放 `b2b-adapters`，由 `app` 装配；
//! - **门面不开启事务**：事务句柄由用例层传进来（见 `b2b_core::ports::UnitOfWork`）。
//!
//! 模块划分与里程碑归属见 `design/delivery-plan.md` §1：
//! M0 落 `identity`、`platform` 与被主链依赖的 `inventory`、`trade`；
//! M1 增补 `customer`、`catalog`、`pricing` 与只读 `cart`。

pub mod after_sales;
pub mod agreements;
pub mod archive_center;
pub mod cart;
pub mod cash_ledger;
pub mod catalog;
pub mod customer;
pub mod dashboard;
pub mod delivery;
pub mod documents;
pub mod finance_lite;
pub mod finance_read;
pub mod fulfillment;
pub mod identity;
pub mod inventory;
pub mod invoice;
pub mod manual_stock_in;
pub mod marketing;
pub mod notify;
pub mod payment;
pub mod platform;
pub mod pricing;
pub mod purchase;
pub mod refund;
pub mod report;
pub mod salespeople;
pub mod settings;
pub mod settings_audit;
pub mod settings_config;
pub mod settlement;
pub mod stock_ops;
pub mod trade;

pub use after_sales::{
    AfterSaleAdminFilter, AfterSaleCustomerFilter, AfterSaleFacade, AfterSaleItemRecord,
    AfterSaleReceiveItemUpdate, AfterSaleReceiveUpdate, AfterSaleRecord, AfterSaleRepository,
    NewAfterSale, NewAfterSaleItem, OCCUPYING_STATUSES, OccupiedAfterSale,
    after_sale_allowed_actions, after_sale_item_json, after_sale_json,
};
pub use agreements::{
    AgreementRecord, AgreementRepository, AgreementVersionRecord, AgreementsFacade,
    PublicAgreementRecord,
};
pub use cart::{CartFacade, CartItem, CartRepository, CartSnapshot};
pub use cash_ledger::{
    CashLedgerFacade, CashLedgerRepository, DIRECTION_IN, DIRECTION_OUT, KIND_COLLECTED,
    KIND_PAYMENT, KIND_REFUND_OFFSET, KIND_REMITTED, KIND_SETTLEMENT_PAID, LedgerCoverage,
    NewCashLedgerEntry, SUBJECT_COURIER, SUBJECT_CUSTOMER, SUBJECT_SALESPERSON,
    ledger_coverage_json,
};
pub use catalog::{
    CatalogFacade, CatalogRepository, CategoryNode, LevelPriceInput, LevelPriceView,
    MAX_DETAIL_HTML_CHARS, ProductFilter, ProductInput, ProductStatus, ProductUpdateInput,
    ProductView, SkuInput, SkuStatusRef, SkuUnitInput, SkuUnitRef, SkuUnitUpdateInput, SkuUnitView,
    SkuUpdateInput, SkuView, WarehouseView, sanitize_detail_html, sanitize_detail_html_bounded,
    sanitize_detail_html_readonly,
};
pub use customer::{
    AddressInput, ApplicationSubmitOutcome, CustomerAddress, CustomerApplicationInput,
    CustomerApplicationResult, CustomerFacade, CustomerFilter, CustomerLevel, CustomerLevelInput,
    CustomerProfile, CustomerProfileUpdate, CustomerRepository, CustomerStatus, FollowUpInput,
    FollowUpRecord, IdentityProfile, InviteAttributionCandidate, InviteAttributionOutcome,
    InviteResolution, OpeningBalanceInput, OwnershipChange, PaymentMethodSet, RecordScope,
    ReviewDecision, ReviewOutcome, SalespersonInvite, TransferGuard, VisitInput, VisitRecord,
    effective_payment_methods,
};
pub use delivery::{
    CourierAdminView, CourierFeeRecord, CourierIdentityBinding, CourierPendingFeeRecord,
    CourierRecord, CourierRepository, DeliveryFacade, DeliveryTaskFilter, DeliveryTaskHeader,
    DeliveryTaskRecord, DeliveryTaskRepository, IncomingTransferRecord, NewRecoveryItem,
    NewShortageInbound, NewShortageInboundItem, NewSignItem, NewSignRecord, RecoveryProductFacade,
    RecoveryProductRecord, RecoveryProductRepository, SignFacade, SignOrderLine, SignProofFile,
    SignRecord, SignRepository, TransferRequestRecord, TransferRequestRepository,
    task_allowed_actions_for, transfer_blocked_actions_for, weight_as_f64,
};
pub use documents::{
    DeliveryNoteLine, DeliveryNoteRecord, DeliveryNoteRepository, DeliveryNoteSnapshot,
    DeliveryNoteVersionRecord, DocumentFacade, NewDeliveryNote, NewPrintJob, PrintContext,
    PrintJobFilter, PrintJobRecord, PrintJobRepository, PrintSettingsRecord, next_version_no,
    page_total_for,
};
pub use finance_lite::{
    CashCollectionFilter, CashCollectionList, CashCollectionRecord, CashCollectionRepository,
    FinanceFile, FinanceLiteFacade, FinanceTaskScope, MissingReceiptPage, PaperReceiptDetail,
    PaperReceiptFilter, PaperReceiptList, PaperReceiptPageRecord, PaperReceiptRepository,
    PaperReceiptSummaryRecord,
};
pub use finance_read::{
    FinanceReadFacade, FinanceReadRepository, RecoveryRecordFilter, RecoveryRecordRow,
    SalesReceiptFilter, SalesReceiptList, SalesReceiptRow, SalesReceiptSummary,
    VarianceRegisterFilter, VarianceRegisterRow,
};
pub use fulfillment::{
    AcceptedReturnItem, CreatedOutboundItem, CreatedSaleOutbound, NewCancellationInbound,
    NewCancellationInboundItem, NewRejectedInbound, NewRejectedInboundItem, NewSaleOutbound,
    NewStockOutbound, NewStockOutboundItem, OutboundFacade, OutboundRepository,
    ReturnInboundFacade, ReturnInboundItemRecord, ReturnInboundRecord, ReturnInboundRepository,
    SaleOutboundCost, SaleOutboundLine, StockOutboundFilter, StockOutboundItemRecord,
    StockOutboundRecord, stock_outbound_allowed_actions, stock_outbound_json,
};
pub use identity::{
    AccessDenied, AccessEntry, AccessGrant, AccessTarget, CustomerOwnerTarget, CustomerScope,
    DataScope, IdentityFacade, IdentityKind, IdentityStatus, MonthsBack, NewSession,
    PERMISSION_CODES, PermissionGroupSummary, PermissionGroupView, PhoneIdentityRecord,
    SalespersonScope, SalespersonTarget, SessionChannel, SessionRepository, SessionSnapshot,
    SessionView, StaffDataScope, StaffLogin, WarehouseTarget, WechatUserBinding,
};
pub use inventory::{
    ActiveReservation, AfterSaleRestockLine, BalanceRow, BalanceSnapshot, ConsumedOutboundLine,
    CountPostLine, CountPostResult, InventoryFacade, ManualStockInLine, OpeningStockLine,
    OpeningStockRepository, OutboundCostLine, OutboundCostPlan, PurchaseInLine,
    PurchaseReturnOutCost, PurchaseReturnOutLine, ReservationLine, ReservationRepository,
    ReservationTake, ReturnRestockLine, StockBalanceView, StockMovementView, StockOutboundPostCost,
    StockOutboundPostLine, TransferInLine, TransferOutCost, TransferOutLine,
};
pub use invoice::{
    FileAuthRecord, FileBasicRecord, InvoiceApplicationRecord, InvoiceFacade, InvoiceListFilter,
    InvoiceQuotaRecord, InvoiceRecord, InvoiceRedFlushRecord, InvoiceRepository,
    InvoiceTitleRecord, NewInvoice, NewInvoiceApplication, NewRedFlush, invoice_allowed_actions,
    invoice_application_allowed_actions, invoice_application_json, invoice_json,
    invoice_title_json,
};
pub use manual_stock_in::{
    MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE, MAX_MANUAL_STOCK_IN_UNIT_COST_CENT,
    MAX_STOCK_ON_HAND_PER_WAREHOUSE_SKU, ManualStockInFacade, ManualStockInFilter,
    ManualStockInItemRecord, ManualStockInOrderRecord, ManualStockInRepository,
    NewManualStockInItem, NewManualStockInOrder, is_valid_manual_stock_in_doc_no,
    manual_stock_in_item_json, manual_stock_in_json,
};
pub use marketing::{
    ClaimedCoupon, CouponBatchPreview, CouponBatchView, CouponConfigView, CouponFacade,
    CouponFacts, CouponQuoteContext, CouponRefundFact, CouponRepository, CouponRestoreOutcome,
    CouponRestoreSkip, CouponableLine, DecorationComponentInput, DecorationPageInput,
    DecorationSlotInput, DecorationSlotKind, DecorationSlotView, MaterialGroupChange,
    MaterialGroupView, MaterialView, MyCouponView, NewCouponBatch, NewCouponConfig, OccupiedCoupon,
    OrderCouponDraft, PageComponentView, PageVersionView, PageView, PublishedPageSummary,
    PublishedPageView, coupon_status_actions, order_coupon_drafts, validate_coupon_config,
};
pub use notify::{
    NODES as NOTIFICATION_NODES, NewSendAttempt, NotificationCenterItem, NotificationDraft,
    NotificationFacade, NotificationRecord, NotificationRepository, NotificationSettingsView,
    NotificationTemplateView, NotificationView, SubscribeGateway, SubscribeGatewayError,
    SubscribeRequest, SubscriptionPreferenceView, default_template, is_valid_node,
};
pub use payment::{
    NewNotification, NewPayment, NotificationResult, PaymentFacade, PaymentRecord,
    PaymentRepository,
};
pub use platform::{
    AuditEntry, AuditLogFilter, AuditLogRecord, AuditRepository, AuditResult, BATCH_LEASE_SECONDS,
    BATCH_RENEW_INTERVAL_SECONDS, DEFAULT_LEASE_SECONDS, DocumentSequenceRepository,
    IdempotencyOutcome, IdempotencyRepository, ImportBatchView, ImportFacade, ImportKind,
    ImportRepository, ImportRowView, NewOutboxEvent, OutboxEvent, OutboxRepository, PlatformFacade,
    REFUND_LEASE_SECONDS, RateLimitOutcome, RateLimitRepository, TwoPhaseClaimOutcome, is_cost_key,
    is_sensitive_key, mask_audit_secrets, normalize_mask_key, redact_audit_payload,
};
pub use pricing::{
    BulkChangePreview, BulkChangeResult, BulkChangeRow, CustomerPrice, EffectivePrice,
    PriceQueryLine, PriceQuote, PricedLine, PricingFacade, PricingRepository, QuoteChannel,
    QuoteCoupon, QuoteDraft, QuoteDraftLine, QuoteFacade, QuoteLineView, QuoteRepository,
    QuoteView, UnitPriceFacts,
};
pub use purchase::{
    NewDocStatusLog, NewLedgerEntry, NewPurchaseOrder, NewPurchaseOrderItem, NewPurchaseReceipt,
    NewPurchaseReceiptItem, NewPurchaseReturn, NewPurchaseReturnItem, NewSupplier,
    NewSupplierPayment, NewSupplierSettlement, PurchaseDocFilter, PurchaseFacade,
    PurchaseOrderItemRecord, PurchaseOrderRecord, PurchaseReceiptItemRecord, PurchaseReceiptRecord,
    PurchaseReceiptSummary, PurchaseRepository, PurchaseReturnItemRecord, PurchaseReturnRecord,
    SupplierLedgerEntryRecord, SupplierLedgerFilter, SupplierListFilter, SupplierPaymentFilter,
    SupplierPaymentRecord, SupplierPeriodTotals, SupplierReconciliationFilter,
    SupplierReconciliationRow, SupplierRecord, SupplierSettlementFilter, SupplierSettlementRecord,
    SupplierUpdate, purchase_order_allowed_actions, purchase_order_item_json, purchase_order_json,
    purchase_receipt_allowed_actions, purchase_receipt_item_json, purchase_receipt_json,
    purchase_return_allowed_actions, purchase_return_item_json, purchase_return_json,
    supplier_json, supplier_ledger_entry_json, supplier_payment_allowed_actions,
    supplier_payment_json, supplier_payment_json_with_hints, supplier_reconciliation_json,
    supplier_settlement_allowed_actions, supplier_settlement_json,
};
pub use refund::{
    NewRefundNotification, NewRefundRecord, RefundExecutionFacade, RefundExecutionRepository,
    RefundListFilter, RefundNotificationRecord, RefundRecord, refund_allowed_actions, refund_json,
};
pub use report::{
    DailyOrderRow, DailyStockRow, ExportJobFilter, ExportJobRecord, NewExportJob,
    NewReportSnapshot, ReportFacade, ReportFilter, ReportRepository, ReportSnapshotRecord,
    SnapshotFilter,
};
pub use salespeople::{
    SalespeopleFacade, SalespersonAdminView, SalespersonFilter, SalespersonIdentityBinding,
    SalespersonRepository,
};
pub use settings::{
    PaymentSettingsUpdate, SecretRecord, SettingsFacade, SettingsRepository, ShopInfoUpdate,
    ShopSettingsRecord, TradeSettingsUpdate,
};
pub use settings_config::{
    SettingsConfigFacade, SettingsConfigRepository, SettingsIdempotencyClaim,
};
pub use settlement::{
    CommissionItemView, CommissionSettlementRecord, CourierReconciliationRow,
    CustomerReconciliationRow, DeliveryFeeItemView, DeliveryFeeSettlementRecord, NewSettlement,
    NewSettlementItem, NewSettlementPayment, PendingAmountTriple, PendingCommissionAccrual,
    PendingCommissionReversal, ReconciliationFilter, SalespersonCommissionItemView,
    SalespersonCommissionReversalView, SettlementFacade, SettlementItemFilter,
    SettlementItemRecord, SettlementListFilter, SettlementPaymentRecord, SettlementRepository,
    commission_item_json, commission_settlement_json, courier_reconciliation_json,
    customer_reconciliation_json, delivery_fee_item_json, delivery_fee_settlement_json,
    settlement_allowed_actions, settlement_payment_json,
};
pub use stock_ops::{
    CountEntry, InTransitFilter, InTransitRow, LossSummaryFilter, LossSummaryRow,
    NewShortageTicket, NewStockCount, NewStockCountItem, NewStockDocLog, NewTransfer,
    NewTransferItem, NewTransferVariance, ShortageTicketFilter, StockCountFilter,
    StockCountItemRecord, StockCountRecord, StockOpsFacade, StockOpsRepository,
    StockShortageTicketRecord, TransferFilter, TransferItemRecord, TransferRecord,
    TransferVarianceRecord, in_transit_json, loss_summary_json, shortage_ticket_allowed_actions,
    stock_count_allowed_actions, stock_count_item_json, stock_count_json,
    stock_shortage_ticket_json, transfer_allowed_actions, transfer_item_json, transfer_json,
    transfer_variance_json,
};
pub use trade::{
    AdminOrderFilter, CancellationItemRecord, CancellationRecord, CancellationRepository,
    FrequentProductView, NewCancellation, NewPendingRefund, OrderCouponView, OrderDetailView,
    OrderLineView, OrderListFilter, OrderReceiver, OrderReceiverView, OrderRepository, OrderScope,
    OrderSnapshot, OrderSummaryItemView, OrderSummaryView, OrderTimelineEntry,
    RefundLineSettlement, RefundRepository, SalespersonPerformanceView, SubmitOrderCoupon,
    SubmitOrderInput, SubmitOrderLine, TradeFacade, allowed_actions_for, customer_status_of,
};
