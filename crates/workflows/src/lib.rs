//! 用例编排层。
//!
//! 一个 workflow 对应一个跨模块用例，只做三件事：固定调用顺序、划定事务边界、把模块错误
//! 转成对外错误。禁止在此层出现 SQL、表名与库存字段的直接读写（见 `AGENTS.md`）。

pub mod access_denied;
pub mod actor;
pub mod after_sale;
pub mod agreement_admin;
pub mod archive;
mod archive_center;
pub mod audit_log;
pub mod batch;
pub mod cancellation;
pub mod cart;
pub mod catalog_admin;
pub mod catalog_view;
pub mod close_orders;
pub mod collection;
pub mod confirm_outbound;
mod csv;
pub mod customer_admin;
pub mod customer_pricing;
pub mod dashboard;
pub mod delivery_note;
pub mod delivery_reject;
pub mod delivery_task;
pub mod delivery_transfer;
pub mod disable_identity;
pub mod finance_read;
pub mod funds;
pub mod inventory_report;
pub mod invoice;
pub mod issue_document_no;
pub mod login;
pub mod logout;
pub mod manual_stock_in;
pub mod marketing;
pub mod mini_login;
pub mod notify;
pub mod opening_import;
pub mod order;
pub mod outbox;
pub mod payment;
pub mod permission_group;
pub mod price_quote;
pub mod print;
pub mod purchase;
pub mod quote;
pub mod receipt;
pub mod refund;
mod reports;
pub mod return_accept;
pub mod salesman_admin;
pub mod salesman_commission;
pub mod session_check;
pub mod settings_admin;
pub mod settings_config;
pub mod settlement;
pub mod sign;
pub mod stock_ops;
pub mod submit_order;
pub mod update_permissions;
pub mod viewer;
pub mod visit_followup;

pub use access_denied::AccessDeniedWorkflow;
pub use actor::AuditActor;
pub use after_sale::{
    AFTER_SALE_CREATE_SCOPE, AFTER_SALE_PREFIX, AFTER_SALE_RECEIVE_SCOPE, AFTER_SALE_REVIEW_SCOPE,
    AFTER_SALE_WITHDRAW_SCOPE, AfterSaleListRequest, AfterSaleResult, AfterSaleWorkflow,
    CreateAfterSaleItem, CreateAfterSaleRequest, ReceiveAfterSaleItem, ReceiveAfterSaleRequest,
    ReviewAfterSaleRequest, WithdrawAfterSaleRequest,
};
pub use agreement_admin::{
    AGREEMENT_CODES, AGREEMENT_CONTENT_MAX_CHARS, AGREEMENT_TITLE_MAX_CHARS,
    AgreementAdminWorkflow, CreateAgreementVersionRequest, PublicAgreementResult,
    is_valid_agreement_code,
};
pub use archive::{
    ArchiveWorkflow, CreateCourierRequest, CreateRecoveryProductRequest, courier_json,
    recovery_product_json,
};
pub use archive_center::{
    ARCHIVE_BATCH_PREFIX, ARCHIVE_CANCEL_SCOPE, ARCHIVE_CREATE_SCOPE,
    ARCHIVE_ORDERS_RETENTION_MONTHS, ARCHIVE_STALE_SECONDS_DEFAULT, ARCHIVE_STOCK_RETENTION_MONTHS,
    ArchiveCenterWorkflow, ArchiveWorkerPolicy, run_archive_jobs_once,
};
pub use audit_log::{
    AUDIT_DEFAULT_WINDOW_DAYS, AuditLogListRequest, AuditLogWorkflow, audit_log_json, mask_secrets,
};
pub use cancellation::{
    CANCELLATION_INBOUND_PREFIX, CANCELLATION_PREFIX, CREATE_CANCELLATION_SCOPE,
    CancellationItemInput, CancellationResult, CancellationWorkflow, CreateCancellationRequest,
    WITHDRAW_CANCELLATION_SCOPE, WithdrawCancellationRequest, cancellation_json, is_post_outbound,
};
pub use cart::CartWorkflow;
pub use catalog_admin::{
    BATCH_PRODUCT_STATUS_SCOPE, CatalogAdminWorkflow, MAX_BATCH_STATUS_ITEMS, category_json,
    product_json,
};
pub use catalog_view::{
    CartLineView, CartView, CatalogQueryWorkflow, CategoryView, ProductDetailView, ProductSkuView,
    ProductSummaryView, ProductUnitView,
};
pub use close_orders::{CLOSE_REASON_TIMEOUT, CloseOrdersWorkflow, CloseReport};
pub use collection::{
    COLLECTION_CONFIRM_SCOPE, CollectionWorkflow, ConfirmCollectionRequest,
    ListCashCollectionsRequest, collection_json, collection_summary_json,
};
pub use confirm_outbound::{
    CONFIRM_OUTBOUND_SCOPE, ConfirmOutboundRequest, ConfirmOutboundResult, ConfirmOutboundWorkflow,
};
pub use customer_admin::{ApplicationOutcome, CustomerAdminWorkflow};
pub use customer_pricing::{CustomerPricingWorkflow, PriceOverview};
pub use dashboard::DashboardWorkflow;
pub use delivery_note::{
    DELIVERY_NOTE_PREFIX, DeliveryNoteResult, DeliveryNoteWorkflow, ENSURE_NOTE_SCOPE,
    EnsureDeliveryNoteRequest, REISSUE_NOTE_SCOPE, ReissueDeliveryNoteRequest,
};
pub use delivery_reject::{
    DeliveryRejectWorkflow, REJECT_TASK_SCOPE, REJECTED_INBOUND_PREFIX, RejectAction,
    RejectTaskRequest, RejectTaskResult,
};
pub use delivery_task::{
    ASSIGN_TASK_SCOPE, AdminTaskListRequest, AssignTaskRequest, BATCH_ASSIGN_TASK_SCOPE,
    BatchAssignRequest, DeliveryTaskWorkflow, GRAB_TASK_SCOPE, MAX_BATCH_ASSIGN_TASKS,
    PUBLISH_TASK_SCOPE, START_TASK_SCOPE, TaskActionRequest, TaskActionResult, TaskListRequest,
    UNPUBLISH_TASK_SCOPE, UnpublishTaskRequest, task_json,
};
pub use delivery_transfer::{
    CreateTransferRequest, DeliveryTransferWorkflow, TRANSFER_ACCEPT_SCOPE, TRANSFER_CREATE_SCOPE,
    TRANSFER_REJECT_SCOPE, TransferActionResult, TransferDecisionRequest,
};
pub use disable_identity::{
    DisableIdentityOutcome, DisableIdentityWorkflow, DisableRejection, ensure_disable_allowed,
};
pub use finance_read::{
    FinanceReadWorkflow, RecoveryRecordRequest, SalesReceiptRequest, VarianceRegisterRequest,
};
pub use inventory_report::{InventoryReportWorkflow, StockReport};
pub use invoice::{
    CreateInvoiceApplicationRequest, CreateInvoiceTitleRequest, FileDownload, INVOICE_APPLY_SCOPE,
    INVOICE_ISSUE_SCOPE, INVOICE_PREFIX, INVOICE_RED_FLUSH_SCOPE, INVOICE_REVIEW_SCOPE,
    InvoiceResult, InvoiceWorkflow, IssueInvoiceRequest, ListInvoiceRequest,
    RedFlushInvoiceRequest, ReviewInvoiceApplicationRequest, UpdateInvoiceTitleRequest,
};
pub use issue_document_no::{
    DOCUMENT_ISSUE_SCOPE, DocumentNoIssued, IssueDocumentNoRequest, IssueDocumentNoWorkflow,
};
pub use login::{LoginRequest, LoginResult, LoginWorkflow};
pub use logout::LogoutWorkflow;
pub use manual_stock_in::{
    ConfirmManualStockInRequest, CreateManualStockInItem, CreateManualStockInRequest,
    ListManualStockInsRequest, MANUAL_STOCK_IN_PREFIX, ManualStockInResult, ManualStockInWorkflow,
};
pub use marketing::{
    CLAIM_COUPON_SCOPE, COUPON_BATCH_PREFIX, ISSUE_COUPON_BATCH_SCOPE, IssueCouponBatchRequest,
    MarketingWorkflow, WITHDRAW_COUPON_BATCH_SCOPE, WithdrawCouponBatchRequest,
};
pub use mini_login::{MiniLoginResult, MiniLoginWorkflow, MiniWechatLoginRequest};
pub use notify::{
    DisabledSubscribeGateway, LocalSubscribeGateway, NotificationWorkflow, UNTOUCHED_REASON,
};
pub use opening_import::{ImportOutcome, ImportRowFailure, ImportWorkflow, parse_yuan_cent};
pub use order::{
    AdminOrderListRequest, CANCEL_ORDER_SCOPE, CancelOrderRequest, CancelOrderResult,
    OrderDetailExtra, OrderListRequest, OrderWorkflow, order_detail_json,
};
pub use outbox::{EventHandler, OutboxDispatcher, OutboxWorker};
pub use payment::{
    CREATE_PAYMENT_SCOPE, PaymentNotifyWorkflow, PaymentPrepayResult, PaymentWorkflow,
};
pub use permission_group::{PermissionGroupWorkflow, group_json};
pub use price_quote::PriceQuoteWorkflow;
pub use print::{
    BATCH_JOB_SCOPE, BatchPrintRequest, CONFIRM_JOB_SCOPE, CREATE_JOB_SCOPE,
    ConfirmPrintJobRequest, CreatePrintJobRequest, FAIL_JOB_SCOPE, FailPrintJobRequest,
    ListPrintJobsRequest, PrintJobResult, PrintWorkflow, UpdatePrintSettingsRequest,
};
pub use purchase::{
    ClosePurchaseOrderRequest, ConfirmPurchaseDocRequest, ConfirmSupplierSettlementRequest,
    CreatePurchaseOrderItem, CreatePurchaseOrderRequest, CreatePurchaseReceiptItem,
    CreatePurchaseReceiptRequest, CreatePurchaseReturnItem, CreatePurchaseReturnRequest,
    CreateSupplierPaymentRequest, CreateSupplierRequest, CreateSupplierSettlementRequest,
    ListPurchaseDocsRequest, ListSupplierLedgerRequest, ListSupplierPaymentsRequest,
    ListSupplierReconciliationRequest, ListSupplierSettlementsRequest, ListSuppliersRequest,
    PURCHASE_MANAGE, PURCHASE_ORDER_PREFIX, PURCHASE_PAY, PURCHASE_RECEIPT_PREFIX,
    PURCHASE_RETURN_PREFIX, PURCHASE_VIEW, PurchaseOrderActionRequest, PurchaseResult,
    PurchaseWorkflow, SUPPLIER_PAYMENT_CONFIRM_SCOPE, SUPPLIER_PAYMENT_PREFIX,
    SUPPLIER_SETTLEMENT_VOID_SCOPE, SetSupplierStatusRequest, UpdateSupplierRequest,
    VoidSupplierSettlementRequest,
};
pub use quote::{CreateQuoteRequest, QuoteWorkflow};
pub use receipt::{
    BATCH_CONFIRM_RECEIPT_SCOPE, BatchConfirmReceiptsRequest, ListPaperReceiptsRequest,
    MAX_BATCH_CONFIRM_RECEIPTS, RECEIVE_RECEIPT_SCOPE, ReceiptWorkflow, ReceiveReceiptRequest,
    page_json, summary_json,
};
pub use refund::{
    CreateRefundRequest, REFUND_AND_CLOSE_SCOPE, REFUND_CONFIRM_SCOPE, REFUND_CREATE_SCOPE,
    REFUND_QUERY_SCOPE, REFUND_RETRY_SCOPE, RefundAndCloseRequest, RefundListRequest,
    RefundNotifyWorkflow, RefundResult, RefundWorkflow,
};
pub use reports::{
    EXPORT_CREATE_SCOPE, EXPORT_JOB_PREFIX, EXPORT_MAX_ATTEMPTS_DEFAULT, EXPORT_RETRY_SCOPE,
    EXPORT_STALE_SECONDS_DEFAULT, ExportWorkerPolicy, REPORT_REBUILD_SCOPE, REPORT_SNAPSHOT_SCOPE,
    ReportWorkflow, run_export_jobs_once,
};
pub use return_accept::{
    ACCEPT_RETURN_SCOPE, AcceptReturnItemInput, AcceptReturnRequest, CANCEL_MOVEMENT_KIND,
    REFUND_PREFIX, REJECTED_MOVEMENT_KIND, ReturnAcceptResult, ReturnAcceptWorkflow,
    SHORTAGE_MOVEMENT_KIND, return_inbound_json,
};
pub use salesman_admin::{
    CreateSalesmanRequest, SalesmanAdminWorkflow, SalesmanListRequest, UpdateSalesmanRequest,
    salesperson_json,
};
pub use salesman_commission::SalesmanCommissionWorkflow;
pub use session_check::SessionAuthenticator;
pub use settings_admin::{
    SECRET_AMAP_KEY, SECRET_AMAP_SECURITY_CODE, SECRET_MINIPROGRAM_APP_SECRET,
    SECRET_WECHATPAY_API_V3_KEY, SETTINGS_MAP_UPDATE_SCOPE, SETTINGS_MINIPROGRAM_UPDATE_SCOPE,
    SETTINGS_SHOP_UPDATE_SCOPE, SettingsAdminWorkflow, SettingsGroup, UpdateMapSettingsRequest,
    UpdateMiniprogramSettingsRequest, UpdateShopSettingsRequest,
};
pub use settlement::{
    COMMISSION_PREFIX, ConfirmSettlementRequest, CreateSettlementRequest, DELIVERY_FEE_PREFIX,
    ListReconciliationRequest, ListSettlementItemsRequest, ListSettlementsRequest,
    PaySettlementRequest, SettlementResult, SettlementWorkflow, VoidSettlementRequest,
};
pub use sign::{
    RecoveryItemInput, SHORTAGE_INBOUND_PREFIX, SIGN_TASK_SCOPE, SignItemInput, SignLinePlan,
    SignPreviewRequest, SignRequest, SignResult, SignWorkflow, delivery_fee_total, plan_sign_lines,
    receivable_cent, settle_amounts,
};
pub use stock_ops::{
    CloseVarianceRequest, CreateStockCountRequest, CreateStockOutboundItem,
    CreateStockOutboundRequest, CreateStockTransferItem, CreateStockTransferRequest,
    ListInTransitRequest, ListShortageTicketsRequest, ListStockCountsRequest,
    ListStockOutboundsRequest, ListTransfersRequest, LossSummaryRequest, ReceiveTransferItem,
    ReceiveTransferRequest, RecordCountItem, RecordCountRequest, STOCK_COUNT_PREFIX, STOCK_OPERATE,
    STOCK_OUTBOUND_PREFIX, ShortageTicketActionRequest, StockCountActionRequest, StockOpsResult,
    StockOpsWorkflow, StockOutboundActionRequest, TRANSFER_PREFIX, TransferActionRequest,
    VarianceItem,
};
pub use submit_order::{
    SUBMIT_ORDER_SCOPE, SubmitOrderRequest, SubmitOrderResult, SubmitOrderWorkflow,
};
pub use update_permissions::{
    AGREEMENT_MANAGE_PERMISSION, AUDIT_VIEW_PERMISSION, BOOTSTRAP_GRANTABLE_PERMISSIONS,
    DelegationError, MATERIAL_MANAGE_PERMISSION, SALESMAN_MANAGE_PERMISSION, SENSITIVE_PERMISSIONS,
    SETTINGS_MANAGE_PERMISSION, UpdatePermissionsOutcome, UpdatePermissionsWorkflow,
    ensure_delegatable,
};
pub use viewer::{PriceAudience, PriceViewer, ViewerResolver};
pub use visit_followup::{NewVisit, VisitWorkflow};
