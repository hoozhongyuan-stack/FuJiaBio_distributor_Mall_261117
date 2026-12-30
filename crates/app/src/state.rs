//! 应用状态：适配器、工作单元与模块门面的装配结果，由 axum `State` 注入处理函数。
//!
//! 装配顺序：连接池 → 工作单元 + 各模块 repository（适配器实现）→ 模块门面 → workflow。
//! HTTP 层只拿到门面，拿不到连接池与 SQL（见 `AGENTS.md` R1/R2）。

use std::sync::Arc;
use std::time::Duration;

use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::PgSettingsConfig;
use b2b_adapters::repositories::{
    PgAfterSales, PgAgreements, PgArchive, PgAudit, PgCancellations, PgCarts, PgCashCollections,
    PgCashLedger, PgCatalog, PgCoupons, PgCouriers, PgCustomers, PgDashboard, PgDeliveryNotes,
    PgDeliveryTasks, PgDocumentSequence, PgFinanceRead, PgIdempotency, PgImports, PgInvoices,
    PgManualStockIns, PgNotifications, PgOpeningStock, PgOrders, PgOutbounds, PgOutbox,
    PgPaperReceipts, PgPayments, PgPricing, PgPrintJobs, PgPurchases, PgQuotes, PgRecoveryProducts,
    PgRefunds, PgReports, PgReservations, PgReturnInbounds, PgSalespeople, PgSessions, PgSettings,
    PgSettlements, PgSigns, PgStockOps, PgTransferRequests,
};
use b2b_adapters::stub::{NoopUnitOfWork, StubRepositories};
use b2b_core::ports::{PaymentGateway, UnitOfWork};
use b2b_core::settings_config::{SettingsSnapshotHolder, SnapshotSync, WriteFenceMode};
use b2b_core::{Clock, ShopTimeZone, SystemClock};
use b2b_modules::archive_center::ArchiveFacade;
use b2b_modules::dashboard::DashboardFacade;
use b2b_modules::settings_config::{EnvLeaseDefaults, SettingsConfigFacade, initial_env_snapshot};
use b2b_modules::{
    AfterSaleFacade, AgreementsFacade, CartFacade, CashLedgerFacade, CatalogFacade, CouponFacade,
    CustomerFacade, DeliveryFacade, DocumentFacade, FinanceLiteFacade, FinanceReadFacade,
    IdentityFacade, ImportFacade, InventoryFacade, InvoiceFacade, ManualStockInFacade,
    NotificationFacade, OutboundFacade, PaymentFacade, PaymentRepository, PlatformFacade,
    PricingFacade, PurchaseFacade, QuoteFacade, RecoveryProductFacade, RefundExecutionFacade,
    ReportFacade, ReturnInboundFacade, SalespeopleFacade, SettingsFacade, SettlementFacade,
    SignFacade, StockOpsFacade, TradeFacade,
};
use b2b_workflows::settings_config::SettingsConfigWorkflow;
use b2b_workflows::{
    AfterSaleWorkflow, AgreementAdminWorkflow, ArchiveCenterWorkflow, ArchiveWorkflow,
    AuditLogWorkflow, CancellationWorkflow, CartWorkflow, CatalogAdminWorkflow,
    CatalogQueryWorkflow, CloseOrdersWorkflow, CollectionWorkflow, ConfirmOutboundWorkflow,
    CustomerAdminWorkflow, CustomerPricingWorkflow, DashboardWorkflow, DeliveryNoteWorkflow,
    DeliveryRejectWorkflow, DeliveryTaskWorkflow, DeliveryTransferWorkflow,
    DisableIdentityWorkflow, FinanceReadWorkflow, ImportWorkflow, InventoryReportWorkflow,
    InvoiceWorkflow, IssueDocumentNoWorkflow, LoginWorkflow, LogoutWorkflow, ManualStockInWorkflow,
    MarketingWorkflow, NotificationWorkflow, OrderWorkflow, OutboxDispatcher, OutboxWorker,
    PaymentNotifyWorkflow, PaymentWorkflow, PermissionGroupWorkflow, PriceQuoteWorkflow,
    PrintWorkflow, PurchaseWorkflow, QuoteWorkflow, ReceiptWorkflow, RefundNotifyWorkflow,
    RefundWorkflow, ReportWorkflow, ReturnAcceptWorkflow, SalesmanAdminWorkflow,
    SessionAuthenticator, SettingsAdminWorkflow, SettlementWorkflow, SignWorkflow,
    StockOpsWorkflow, SubmitOrderWorkflow, UpdatePermissionsWorkflow, VisitWorkflow,
};

use crate::config::Environment;

/// 本实例的 outbox 租约 owner。
///
/// 容器里 PID 恒为 1，用 `b2b-app:{pid}` 会让多副本共用同一个 owner，
/// 彼此的租约互相冒认（A 的回写被 B 覆盖）。改成「启动时生成的 uuid + 主机名」：
/// 同一进程稳定、不同进程/副本必不相同。
fn worker_owner_id() -> String {
    format!("b2b-app:{}:{}", hostname(), uuid::Uuid::new_v4())
}

/// 尽力取主机名：优先 `HOSTNAME`，其次 `/proc`；取不到就退化成 `unknown`（uuid 仍保证唯一）。
fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// 全局共享状态。
///
/// 连接池与事务入口都不对外暴露：处理函数只能经门面（`platform` / `inventory` / `trade` /
/// `identity`）访问数据，改库存只能走 `InventoryFacade`（AGENTS.md R1）。
#[derive(Clone)]
pub struct AppState {
    /// 数据库适配器；`None` 表示未配置数据库，readiness 会如实报 down。
    /// 私有字段：只允许本 crate 的健康检查与 `/metrics` 监控采集读取，不对外提供连接池。
    pg: Option<Arc<PgAdapter>>,
    /// readiness 探针超时。
    pub db_health_timeout: Duration,
    /// 运行环境：决定探针是否回显细节、是否强制必需配置。
    pub environment: Environment,
    /// 是否采信网关注入的 `X-Request-Id`（L1）；默认 false，客户端值一律丢弃后重新生成。
    pub trust_gateway_request_id: bool,
    /// 事务入口：只由用例层使用，处理函数不得自行开启事务。
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    pub identity: Arc<IdentityFacade>,
    pub platform: Arc<PlatformFacade>,
    pub inventory: Arc<InventoryFacade>,
    pub outbounds: Arc<OutboundFacade>,
    /// 送货单门面（M3-03）：`delivery_notes` / `delivery_note_versions` 的唯一写入口。
    pub documents: Arc<DocumentFacade>,
    /// 配送任务门面（M3-05）：`delivery_tasks` 状态迁移与配送员可用性判定。
    pub delivery: Arc<DeliveryFacade>,
    /// 签收门面（M3-07）：签收记录、回收明细、少货入库单与代收行。
    pub signs: Arc<SignFacade>,
    /// 退货入库单门面（M3-08）：拒收退回单的创建与验收（M3-09 扩展其他来源）。
    pub returns: Arc<ReturnInboundFacade>,
    /// 财务轻量门面（M3-10）：代收交款确认与纸质回单核对。
    pub finance: Arc<FinanceLiteFacade>,
    /// 回收商品档案门面（M3-11）。
    pub recovery_products: Arc<RecoveryProductFacade>,
    /// 业务员档案门面（B3/S3）。
    pub salespeople: Arc<SalespeopleFacade>,
    /// 设置与加密凭据门面（B3/S6、S7）。
    pub settings: Arc<SettingsFacade>,
    /// 协议与版本门面（B3/S10）。
    pub agreements: Arc<AgreementsFacade>,
    /// 手工入库单门面（B3/S13）。
    pub manual_stock_ins: Arc<ManualStockInFacade>,
    /// 凭据主密钥环（B3/S7）：只由 server 按配置注入；`None` 时凭据读写 fail-closed。
    secret_cipher: Option<Arc<b2b_core::SecretCipher>>,
    /// 售后门面（M4-02）：after_sales / after_sale_items / 状态流水唯一写入口。
    pub after_sales: Arc<AfterSaleFacade>,
    /// 退款门面（M4-04）：refunds / refund_notifications 唯一写入口。
    pub refunds: Arc<RefundExecutionFacade>,
    /// 发票门面（M4-05）：抬头/申请/发票/红冲的唯一写入口。
    pub invoices: Arc<InvoiceFacade>,
    /// 结算门面（M4-06）：提成/配送费结算单与明细的唯一写入口。
    pub settlements: Arc<SettlementFacade>,
    /// 采购门面（M4-07）：供应商 / 采购单 / 入库 / 退货 / 付款 / 往来 / 对账单的唯一写入口。
    pub purchases: Arc<PurchaseFacade>,
    /// 库存作业门面（M4-08）：盘点 / 缺货工单 / 调拨 / 差异核销的唯一写入口。
    pub stock_ops: Arc<StockOpsFacade>,
    /// 资金台账门面（M4-09 G3）：`cash_ledger_entries` 的唯一写入口。
    pub ledger: Arc<CashLedgerFacade>,
    /// 财务只读视图门面（B2/S11/S12）：差异核对登记 / 销售收款 / 回收记录。
    pub finance_read: Arc<FinanceReadFacade>,
    pub trade: Arc<TradeFacade>,
    pub customer: Arc<CustomerFacade>,
    pub catalog: Arc<CatalogFacade>,
    pub pricing: Arc<PricingFacade>,
    pub cart: Arc<CartFacade>,
    pub quotes: Arc<QuoteFacade>,
    pub coupons: Arc<CouponFacade>,
    pub imports: Arc<ImportFacade>,
    pub notifications: Arc<NotificationFacade>,
    /// 报表/导出门面（M5-04）：日订单/日库存、快照与导出任务。
    pub reports: Arc<ReportFacade>,
    /// 归档中心门面（M5-05）：归档批次与订单/库存流水冷表。
    pub archive_center: Arc<ArchiveFacade>,
    /// 工作台门面（M5-05）：只读聚合摘要。
    pub dashboard: Arc<DashboardFacade>,
    /// 支付仓库端口（门面按需组装，便于测试替换网关）。
    payment_repo: Arc<dyn PaymentRepository>,
    /// 支付渠道：开发/测试用本地网关，生产装配会失败或被显式禁用。
    payment_gateway: Arc<dyn PaymentGateway>,
    /// 渠道回调地址（真实渠道下单参数）；未配置时为空。
    payment_notify_url: Option<String>,
    /// outbox 租约 owner：启动时生成的实例唯一 id（uuid + 主机名），不随 PID 复用。
    outbox_owner: String,
    /// G5-5 metrics 抓取缓存 TTL；`None` 时读 `METRICS_CACHE_TTL_SECONDS`（默认 10s）。
    pub(crate) metrics_cache_ttl: Option<Duration>,
    /// 配置中心门面（草稿/发布/快照/平台公钥仓储端口）。
    settings_config_facade: Arc<SettingsConfigFacade>,
    /// 进程内配置快照持有者（单调替换，多消费者只读）。
    settings_snapshot_holder: Arc<SettingsSnapshotHolder>,
    /// 配置中心工作流（持有密钥环后组装；实现 `SnapshotSync` 供快照同步与消费方共用）。
    settings_workflow: Option<Arc<SettingsConfigWorkflow>>,
    /// 常驻快照同步器（不依赖主密钥，保证非密开关/熔断消费始终走快照；共享 cipher 槽供密钥环注入后解密）。
    app_snapshot_sync: Option<Arc<b2b_workflows::settings_config::ConfigSnapshotSync>>,
    snapshot_cipher_slot: Arc<std::sync::RwLock<Option<Arc<b2b_core::SecretCipher>>>>,
    /// 进程启动读取的写栅栏模式（off/rolling/rollback）。
    pub write_fence_mode: WriteFenceMode,
    /// env 模式租约默认来源（注入给快照组装与锁内重建）。
    env_lease_defaults: EnvLeaseDefaults,
    public_base_url: String,
    hmac_keys: Vec<String>,
    outbound_breaker_on: bool,
    /// readiness secrets 最近一次计算出的缺失版本数（导出为无标签指标）。
    secrets_missing_gauge: Arc<std::sync::atomic::AtomicI64>,
}

impl AppState {
    #[must_use]
    pub fn new(
        pg: Option<Arc<PgAdapter>>,
        db_health_timeout: Duration,
        shop_tz: ShopTimeZone,
        environment: Environment,
    ) -> Self {
        let (
            uow,
            identity,
            platform,
            inventory,
            outbounds,
            trade,
            customer,
            catalog,
            pricing,
            cart,
            quotes,
            coupons,
            imports,
            payment_repo,
            documents,
            delivery,
            signs,
            returns,
            finance,
            recovery_products,
            salespeople,
            settings,
            agreements,
            notifications,
            reports,
            archive_center,
            dashboard,
            after_sales,
            refunds,
            invoices,
            settlements,
            purchases,
            stock_ops,
            ledger,
            finance_read,
            manual_stock_ins,
        ) = match pg.as_deref() {
            Some(adapter) => (
                Arc::new(adapter.unit_of_work()) as Arc<dyn UnitOfWork>,
                Arc::new(IdentityFacade::new(Arc::new(PgSessions))),
                Arc::new(PlatformFacade::new(
                    Arc::new(PgDocumentSequence),
                    Arc::new(PgAudit),
                    Arc::new(PgIdempotency),
                    Arc::new(PgOutbox),
                    Arc::new(adapter.rate_limits()),
                )),
                Arc::new(InventoryFacade::new(
                    Arc::new(PgReservations),
                    Arc::new(PgOpeningStock),
                )),
                Arc::new(OutboundFacade::new(Arc::new(PgOutbounds))),
                Arc::new(TradeFacade::new(
                    Arc::new(PgOrders),
                    Arc::new(PgCancellations),
                    Arc::new(PgRefunds),
                )),
                Arc::new(CustomerFacade::new(Arc::new(PgCustomers))),
                Arc::new(CatalogFacade::new(Arc::new(PgCatalog))),
                Arc::new(PricingFacade::new(Arc::new(PgPricing))),
                Arc::new(CartFacade::new(Arc::new(PgCarts))),
                Arc::new(QuoteFacade::new(Arc::new(PgQuotes))),
                Arc::new(CouponFacade::new(Arc::new(PgCoupons))),
                Arc::new(ImportFacade::new(Arc::new(PgImports))),
                Arc::new(PgPayments) as Arc<dyn PaymentRepository>,
                Arc::new(DocumentFacade::new(
                    Arc::new(PgDeliveryNotes),
                    Arc::new(PgPrintJobs),
                )),
                Arc::new(DeliveryFacade::new(
                    Arc::new(PgDeliveryTasks),
                    Arc::new(PgCouriers),
                    Arc::new(PgTransferRequests),
                )),
                Arc::new(SignFacade::new(Arc::new(PgSigns))),
                Arc::new(ReturnInboundFacade::new(Arc::new(PgReturnInbounds))),
                Arc::new(FinanceLiteFacade::new(
                    Arc::new(PgCashCollections),
                    Arc::new(PgPaperReceipts),
                )),
                Arc::new(RecoveryProductFacade::new(Arc::new(PgRecoveryProducts))),
                Arc::new(SalespeopleFacade::new(Arc::new(PgSalespeople))),
                Arc::new(SettingsFacade::new(Arc::new(PgSettings))),
                Arc::new(AgreementsFacade::new(Arc::new(PgAgreements))),
                Arc::new(NotificationFacade::new(Arc::new(PgNotifications))),
                Arc::new(ReportFacade::new(Arc::new(PgReports))),
                Arc::new(ArchiveFacade::new(Arc::new(PgArchive))),
                Arc::new(DashboardFacade::new(Arc::new(PgDashboard))),
                Arc::new(AfterSaleFacade::new(Arc::new(PgAfterSales))),
                Arc::new(RefundExecutionFacade::new(Arc::new(PgRefunds))),
                Arc::new(InvoiceFacade::new(Arc::new(PgInvoices))),
                Arc::new(SettlementFacade::new(Arc::new(PgSettlements))),
                Arc::new(PurchaseFacade::new(Arc::new(PgPurchases))),
                Arc::new(StockOpsFacade::new(Arc::new(PgStockOps))),
                Arc::new(CashLedgerFacade::new(Arc::new(PgCashLedger))),
                Arc::new(FinanceReadFacade::new(Arc::new(PgFinanceRead))),
                Arc::new(ManualStockInFacade::new(Arc::new(PgManualStockIns))),
            ),
            None => {
                let stub = StubRepositories::shared();
                (
                    Arc::new(NoopUnitOfWork) as Arc<dyn UnitOfWork>,
                    Arc::new(IdentityFacade::new(stub.clone())),
                    Arc::new(PlatformFacade::new(
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                    )),
                    Arc::new(InventoryFacade::new(stub.clone(), stub.clone())),
                    Arc::new(OutboundFacade::new(stub.clone())),
                    Arc::new(TradeFacade::new(stub.clone(), stub.clone(), stub.clone())),
                    Arc::new(CustomerFacade::new(stub.clone())),
                    Arc::new(CatalogFacade::new(stub.clone())),
                    Arc::new(PricingFacade::new(stub.clone())),
                    Arc::new(CartFacade::new(stub.clone())),
                    Arc::new(QuoteFacade::new(stub.clone())),
                    Arc::new(CouponFacade::new(stub.clone())),
                    Arc::new(ImportFacade::new(stub.clone())),
                    stub.clone() as Arc<dyn PaymentRepository>,
                    Arc::new(DocumentFacade::new(stub.clone(), stub.clone())),
                    Arc::new(DeliveryFacade::new(
                        stub.clone(),
                        stub.clone(),
                        stub.clone(),
                    )),
                    Arc::new(SignFacade::new(stub.clone())),
                    Arc::new(ReturnInboundFacade::new(stub.clone())),
                    Arc::new(FinanceLiteFacade::new(stub.clone(), stub.clone())),
                    Arc::new(RecoveryProductFacade::new(stub.clone())),
                    Arc::new(SalespeopleFacade::new(stub.clone())),
                    Arc::new(SettingsFacade::new(stub.clone())),
                    Arc::new(AgreementsFacade::new(stub.clone())),
                    Arc::new(NotificationFacade::new(stub.clone())),
                    Arc::new(ReportFacade::new(stub.clone())),
                    Arc::new(ArchiveFacade::new(stub.clone())),
                    Arc::new(DashboardFacade::new(stub.clone())),
                    Arc::new(AfterSaleFacade::new(stub.clone())),
                    Arc::new(RefundExecutionFacade::new(stub.clone())),
                    Arc::new(InvoiceFacade::new(stub.clone())),
                    Arc::new(SettlementFacade::new(stub.clone())),
                    Arc::new(PurchaseFacade::new(stub.clone())),
                    Arc::new(StockOpsFacade::new(stub.clone())),
                    Arc::new(CashLedgerFacade::new(stub.clone())),
                    Arc::new(FinanceReadFacade::new(stub.clone())),
                    Arc::new(ManualStockInFacade::new(stub)),
                )
            }
        };

        let mut state =
            Self {
                pg,
                db_health_timeout,
                environment,
                trust_gateway_request_id: false,
                uow,
                clock: Arc::new(SystemClock),
                shop_tz,
                identity,
                platform,
                inventory,
                outbounds,
                documents,
                delivery,
                signs,
                returns,
                finance,
                recovery_products,
                salespeople,
                settings,
                agreements,
                secret_cipher: None,
                after_sales,
                refunds,
                invoices,
                settlements,
                purchases,
                stock_ops,
                ledger,
                finance_read,
                manual_stock_ins,
                trade,
                customer,
                catalog,
                pricing,
                cart,
                quotes,
                coupons,
                imports,
                notifications,
                reports,
                archive_center,
                dashboard,
                payment_repo,
                // 默认「未接入渠道」：本地网关只能由 `server.rs` 按 `Config` 显式注入。
                // 这样测试、子命令或其他绕过入口的装配不会意外拿到可用的本地支付网关
                // （M2-08 生产禁用、V4-B 真实渠道只能显式开启）。
                payment_gateway: Arc::new(b2b_adapters::payment::DisabledGateway),
                payment_notify_url: None,
                outbox_owner: worker_owner_id(),
                metrics_cache_ttl: None,
                settings_config_facade: Arc::new(SettingsConfigFacade::new(Arc::new(
                    PgSettingsConfig::new(),
                ))),
                settings_snapshot_holder: Arc::new(SettingsSnapshotHolder::new(
                    initial_env_snapshot(&EnvLeaseDefaults::default(), false, chrono::Utc::now()),
                )),
                settings_workflow: None,
                app_snapshot_sync: None,
                snapshot_cipher_slot: Arc::new(std::sync::RwLock::new(None)),
                write_fence_mode: WriteFenceMode::Off,
                env_lease_defaults: EnvLeaseDefaults::default(),
                public_base_url: "http://127.0.0.1:8080".to_owned(),
                hmac_keys: vec!["test-idempotency-hmac-key-0001".to_owned()],
                outbound_breaker_on: false,
                secrets_missing_gauge: Arc::new(std::sync::atomic::AtomicI64::new(0)),
            };
        state.rebuild_settings_workflow();
        state
    }

    fn rebuild_settings_workflow(&mut self) {
        self.settings_workflow = self.secret_cipher.as_ref().map(|cipher| {
            Arc::new(
                SettingsConfigWorkflow::new(
                    Arc::clone(&self.uow),
                    Arc::clone(&self.clock),
                    Arc::clone(&self.platform),
                    Arc::clone(&self.identity),
                    Arc::clone(&self.settings_config_facade),
                    Arc::clone(cipher),
                    Arc::clone(&self.settings_snapshot_holder),
                    self.env_lease_defaults.clone(),
                    self.public_base_url.clone(),
                    self.environment.is_production(),
                    self.outbound_breaker_on,
                    self.hmac_keys.clone(),
                )
                .with_fence_mode(self.write_fence_mode),
            )
        });
        *self
            .snapshot_cipher_slot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.secret_cipher.clone();
        let shared_sync = Arc::new(b2b_workflows::settings_config::ConfigSnapshotSync::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            Arc::clone(&self.settings_config_facade),
            Arc::clone(&self.settings_snapshot_holder),
            self.env_lease_defaults.clone(),
            self.outbound_breaker_on,
            Arc::clone(&self.snapshot_cipher_slot),
        ));
        if self.pg.is_some() {
            self.customer
                .set_snapshot_sync(shared_sync.clone() as Arc<dyn SnapshotSync>);
        }
        self.app_snapshot_sync = Some(shared_sync);
    }

    /// 显式装配支付网关（`Config` 决定本地网关、真实网关或「未接入渠道」）。
    #[must_use]
    pub fn with_payment_gateway(mut self, gateway: Arc<dyn PaymentGateway>) -> Self {
        self.payment_gateway = gateway;
        self
    }

    /// 显式声明渠道回调地址（真实渠道下单时下发）。
    #[must_use]
    pub fn with_payment_notify_url(mut self, notify_url: Option<String>) -> Self {
        self.payment_notify_url = notify_url;
        self
    }

    /// 显式注入凭据主密钥环（B3/S7）；未注入时凭据读写 fail-closed。
    #[must_use]
    pub fn with_secret_cipher(mut self, cipher: Arc<b2b_core::SecretCipher>) -> Self {
        self.secret_cipher = Some(cipher);
        self.rebuild_settings_workflow();
        self
    }

    /// 注入配置中心运行期参数（env 租约默认、回调 origin、写栅栏、熔断开关、HMAC 键环）。
    #[must_use]
    pub fn with_config_center_settings(
        mut self,
        env_defaults: EnvLeaseDefaults,
        public_base_url: String,
        write_fence: WriteFenceMode,
        outbound_breaker_on: bool,
        hmac_keys: Vec<String>,
    ) -> Self {
        self.env_lease_defaults = env_defaults;
        self.public_base_url = public_base_url;
        self.write_fence_mode = write_fence;
        self.outbound_breaker_on = outbound_breaker_on;
        self.hmac_keys = hmac_keys;
        self.rebuild_settings_workflow();
        self
    }

    /// 注入可替换时钟（生产为 `SystemClock`，测试注入 `MockClock` 推进窗口/TTL）。
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self.rebuild_settings_workflow();
        self
    }

    /// 配置中心工作流句柄（未注入主密钥时返回错误，凭据相关接口 fail-closed）。
    pub fn settings_config_workflow(
        &self,
    ) -> Result<Arc<SettingsConfigWorkflow>, b2b_core::AppError> {
        self.settings_workflow.clone().ok_or_else(|| {
            b2b_core::AppError::Internal("配置中心工作流未就绪：缺少凭据主密钥".to_owned())
        })
    }

    /// 进程内配置快照持有者（支付网关动态路由与监控读取共用）。
    #[must_use]
    pub fn settings_snapshot_holder(&self) -> Arc<SettingsSnapshotHolder> {
        Arc::clone(&self.settings_snapshot_holder)
    }

    /// 快照同步端口（后台 5 秒收敛循环使用）。
    #[must_use]
    pub fn snapshot_sync_port(&self) -> Option<Arc<dyn SnapshotSync>> {
        self.pg.as_ref()?;
        self.app_snapshot_sync
            .as_ref()
            .map(|s| s.clone() as Arc<dyn SnapshotSync>)
    }

    /// 当前主密钥环 active 版本（可选指标 `settings_secrets_active_key_version`）。
    #[must_use]
    pub fn secret_active_key_version(&self) -> Option<i16> {
        self.secret_cipher.as_ref().map(|c| c.active_version())
    }

    /// readiness secrets 最近一次计算的缺失版本计数。
    #[must_use]
    pub fn secrets_missing_count(&self) -> i64 {
        self.secrets_missing_gauge
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 支付门面（仓库端口 + 渠道网关 + 回调地址）。
    #[must_use]
    pub fn payment_facade(&self) -> Arc<PaymentFacade> {
        Arc::new(PaymentFacade::new(
            Arc::clone(&self.payment_repo),
            Arc::clone(&self.payment_gateway),
            self.payment_notify_url.clone(),
        ))
    }

    /// 声明「网关注入可信 `X-Request-Id`」（L1）。生产默认关闭，由 `Config` 决定。
    #[must_use]
    pub fn with_trusted_gateway_request_id(mut self, trusted: bool) -> Self {
        self.trust_gateway_request_id = trusted;
        self
    }

    /// 显式覆盖 `/metrics` 抓取缓存 TTL（`Duration::ZERO` 关闭缓存，供真库用例验证数据变化）。
    #[must_use]
    pub fn with_metrics_cache_ttl(mut self, ttl: Duration) -> Self {
        self.metrics_cache_ttl = Some(ttl);
        self
    }

    /// 无数据库形态，用于本地起壳与单元测试。
    #[must_use]
    pub fn without_database() -> Self {
        Self::new(
            None,
            Duration::from_millis(500),
            ShopTimeZone::default_cn(),
            Environment::Development,
        )
    }

    /// 是否装配了数据库（决定是否启动 outbox 消费循环）。
    #[must_use]
    pub fn has_database(&self) -> bool {
        self.pg.is_some()
    }

    /// 仅限本 crate 的健康检查与 `/metrics` 监控采集读取数据库适配器（不提供连接池本身）。
    pub(crate) fn database(&self) -> Option<&Arc<PgAdapter>> {
        self.pg.as_ref()
    }

    /// 组装「提交订单」用例：workflow 只持有工作单元与门面，不持有连接池。
    #[must_use]
    pub fn submit_order_workflow(&self) -> SubmitOrderWorkflow {
        SubmitOrderWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.inventory),
            Arc::clone(&self.trade),
            Arc::clone(&self.customer),
            Arc::clone(&self.pricing),
            Arc::clone(&self.quotes),
            Arc::clone(&self.coupons),
        )
    }

    /// 组装「登录」用例。
    #[must_use]
    pub fn login_workflow(&self) -> LoginWorkflow {
        LoginWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
            Arc::clone(&self.clock),
        )
    }

    /// 组装小程序客户登录用例（生产环境由路由层拒绝）。
    #[must_use]
    pub fn mini_login_workflow(&self) -> b2b_workflows::MiniLoginWorkflow {
        b2b_workflows::MiniLoginWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.delivery),
            Arc::clone(&self.clock),
        )
    }

    /// 组装每请求会话校验器。
    #[must_use]
    pub fn session_authenticator(&self) -> SessionAuthenticator {
        SessionAuthenticator::new(Arc::clone(&self.uow), Arc::clone(&self.identity))
    }

    /// 组装退出登录用例。
    #[must_use]
    pub fn logout_workflow(&self) -> LogoutWorkflow {
        LogoutWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
        )
    }

    /// 组装越权拒绝审计用例（M4）。
    #[must_use]
    pub fn access_denied_workflow(&self) -> b2b_workflows::AccessDeniedWorkflow {
        b2b_workflows::AccessDeniedWorkflow::new(Arc::clone(&self.uow), Arc::clone(&self.platform))
    }

    /// 组装停用身份用例。
    #[must_use]
    pub fn disable_identity_workflow(&self) -> DisableIdentityWorkflow {
        DisableIdentityWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
        )
    }

    /// 组装授权变更用例。
    #[must_use]
    pub fn update_permissions_workflow(&self) -> UpdatePermissionsWorkflow {
        UpdatePermissionsWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.identity),
            Arc::clone(&self.platform),
        )
    }

    /// 组装取号用例（④ 编号接线 + ⑤ 幂等）。
    #[must_use]
    pub fn issue_document_no_workflow(&self) -> IssueDocumentNoWorkflow {
        IssueDocumentNoWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            Arc::clone(&self.clock),
            self.shop_tz,
        )
    }

    /// 组装 outbox 消费者。
    #[must_use]
    pub fn outbox_worker(&self, dispatcher: Arc<OutboxDispatcher>) -> OutboxWorker {
        OutboxWorker::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            dispatcher,
            self.outbox_owner.clone(),
        )
    }

    /// 本实例的 outbox 租约 owner（运维自检与测试读取）。
    #[must_use]
    pub fn outbox_owner(&self) -> &str {
        &self.outbox_owner
    }

    /// 当前时间（用于查询时间窗口等接口层计算）。
    #[must_use]
    pub fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.now()
    }

    /// 组装商品浏览用例（列表/搜索/详情/分享共用）。
    #[must_use]
    pub fn catalog_query_workflow(&self) -> CatalogQueryWorkflow {
        CatalogQueryWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.customer),
            Arc::clone(&self.catalog),
            Arc::clone(&self.pricing),
            Arc::clone(&self.inventory),
        )
    }

    /// 组装购物车用例（读取 + 加购/改量/换单位/删除）。
    #[must_use]
    pub fn cart_workflow(&self) -> CartWorkflow {
        CartWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.customer),
            Arc::clone(&self.cart),
            Arc::clone(&self.pricing),
        )
    }

    /// 组装报价用例（快照 + 版本 + 有效期，只算不占）。
    #[must_use]
    pub fn quote_workflow(&self) -> QuoteWorkflow {
        QuoteWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            Arc::clone(&self.customer),
            Arc::clone(&self.pricing),
            Arc::clone(&self.quotes),
            Arc::clone(&self.coupons),
        )
    }

    /// 组装报价用例。
    #[must_use]
    pub fn price_quote_workflow(&self) -> PriceQuoteWorkflow {
        PriceQuoteWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.customer),
            Arc::clone(&self.pricing),
        )
    }

    /// 组装客户管理用例。
    #[must_use]
    pub fn customer_admin_workflow(&self) -> CustomerAdminWorkflow {
        CustomerAdminWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.customer),
            Arc::clone(&self.platform),
        )
    }

    /// 组装客户定价用例。
    #[must_use]
    pub fn customer_pricing_workflow(&self) -> CustomerPricingWorkflow {
        CustomerPricingWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.pricing),
            Arc::clone(&self.platform),
        )
    }

    /// 组装拜访与跟进用例。
    #[must_use]
    pub fn visit_workflow(&self) -> VisitWorkflow {
        VisitWorkflow::new(Arc::clone(&self.uow), Arc::clone(&self.customer))
    }

    /// 组装期初导入用例。
    #[must_use]
    pub fn import_workflow(&self) -> ImportWorkflow {
        ImportWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.imports),
            Arc::clone(&self.platform),
            Arc::clone(&self.catalog),
            Arc::clone(&self.customer),
            Arc::clone(&self.identity),
            Arc::clone(&self.inventory),
        )
    }

    /// 组装商品资料维护用例。
    #[must_use]
    pub fn catalog_admin_workflow(&self) -> CatalogAdminWorkflow {
        CatalogAdminWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.catalog),
            Arc::clone(&self.platform),
            Arc::clone(&self.invoices),
        )
    }

    /// 组装权限组只读用例（B2/S4）。
    #[must_use]
    pub fn permission_group_workflow(&self) -> PermissionGroupWorkflow {
        PermissionGroupWorkflow::new(Arc::clone(&self.uow), Arc::clone(&self.identity))
    }

    /// 组装操作日志只读用例（B2/S18）。
    #[must_use]
    pub fn audit_log_workflow(&self) -> AuditLogWorkflow {
        AuditLogWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
        )
    }

    /// 组装财务只读列表用例（B2/S11/S12）。
    #[must_use]
    pub fn finance_read_workflow(&self) -> FinanceReadWorkflow {
        FinanceReadWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.finance_read),
        )
    }

    /// 组装库存核对报表用例。
    #[must_use]
    pub fn inventory_report_workflow(&self) -> InventoryReportWorkflow {
        InventoryReportWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.inventory),
            Arc::clone(&self.trade),
        )
    }

    /// 组装订单查询与取消用例（M2-07）。
    #[must_use]
    pub fn order_workflow(&self) -> OrderWorkflow {
        OrderWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.coupons),
            Arc::clone(&self.inventory),
            self.payment_facade(),
            Arc::clone(&self.customer),
            Arc::clone(&self.documents),
            Arc::clone(&self.delivery),
            Arc::clone(&self.signs),
            Arc::clone(&self.finance),
            Arc::clone(&self.invoices),
        )
    }

    /// 组装确认出库用例（M3-02）。
    #[must_use]
    pub fn confirm_outbound_workflow(&self) -> ConfirmOutboundWorkflow {
        ConfirmOutboundWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.inventory),
            Arc::clone(&self.outbounds),
        )
    }

    /// 组装「送货单」用例（M3-03）。
    #[must_use]
    pub fn delivery_note_workflow(&self) -> DeliveryNoteWorkflow {
        DeliveryNoteWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.documents),
        )
    }

    /// 组装支付发起/查单用例（M2-09）。
    #[must_use]
    pub fn payment_workflow(&self) -> PaymentWorkflow {
        let workflow = PaymentWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            self.payment_facade(),
            Arc::clone(&self.trade),
            Arc::clone(&self.coupons),
            Arc::clone(&self.customer),
            Arc::clone(&self.ledger),
        );
        let workflow = workflow
            .with_production(self.environment.is_production())
            .with_env_lease_defaults(self.env_lease_defaults.clone());
        if let Some(sync) = self.snapshot_sync_port() {
            workflow.with_snapshot_runtime(
                sync,
                Arc::clone(&self.settings_config_facade),
                self.secret_cipher.clone(),
            )
        } else {
            workflow
        }
    }

    /// 组装支付回调入账用例（M2-09）。
    #[must_use]
    pub fn payment_notify_workflow(&self) -> PaymentNotifyWorkflow {
        PaymentNotifyWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            self.payment_facade(),
            Arc::clone(&self.trade),
            Arc::clone(&self.coupons),
            Arc::clone(&self.ledger),
        )
    }

    /// 组装超时关单用例（M2-10）。
    #[must_use]
    pub fn close_orders_workflow(&self) -> CloseOrdersWorkflow {
        CloseOrdersWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            Arc::clone(&self.trade),
            Arc::clone(&self.coupons),
            Arc::clone(&self.inventory),
            self.payment_facade(),
            Arc::clone(&self.documents),
            Arc::clone(&self.delivery),
            Arc::clone(&self.platform),
        )
    }

    /// 组装配送任务用例（M3-05）。
    #[must_use]
    pub fn delivery_task_workflow(&self) -> DeliveryTaskWorkflow {
        DeliveryTaskWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.delivery),
            Arc::clone(&self.documents),
            Arc::clone(&self.signs),
            Arc::clone(&self.finance),
        )
    }

    /// 组装转单用例（M3-06）。
    #[must_use]
    pub fn delivery_transfer_workflow(&self) -> DeliveryTransferWorkflow {
        DeliveryTransferWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.delivery),
        )
    }

    /// 组装签收用例（M3-07）。
    #[must_use]
    pub fn sign_workflow(&self) -> SignWorkflow {
        SignWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.delivery),
            Arc::clone(&self.coupons),
            Arc::clone(&self.signs),
            Arc::clone(&self.returns),
            Arc::clone(&self.finance),
            Arc::clone(&self.ledger),
        )
    }

    /// 组装拒收/重派用例（M3-08）。
    #[must_use]
    pub fn delivery_reject_workflow(&self) -> DeliveryRejectWorkflow {
        DeliveryRejectWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.delivery),
            Arc::clone(&self.returns),
        )
    }

    /// 组装出库后取消用例（M3-09）。
    #[must_use]
    pub fn cancellation_workflow(&self) -> CancellationWorkflow {
        CancellationWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.returns),
        )
    }

    /// 组装退货入库验收用例（M3-08 / M3-09）。
    #[must_use]
    pub fn return_accept_workflow(&self) -> ReturnAcceptWorkflow {
        ReturnAcceptWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.delivery),
            Arc::clone(&self.returns),
            Arc::clone(&self.inventory),
            Arc::clone(&self.documents),
        )
    }

    /// 组装打印任务用例（M3-04）。
    #[must_use]
    pub fn print_workflow(&self) -> PrintWorkflow {
        PrintWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.documents),
            Arc::clone(&self.finance),
        )
    }

    /// 组装售后申请/审核用例（M4-02）。
    #[must_use]
    pub fn after_sale_workflow(&self) -> AfterSaleWorkflow {
        AfterSaleWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.customer),
            Arc::clone(&self.identity),
            Arc::clone(&self.delivery),
            Arc::clone(&self.after_sales),
            Arc::clone(&self.inventory),
            Arc::clone(&self.outbounds),
            Arc::clone(&self.refunds),
            Arc::clone(&self.invoices),
        )
    }

    /// 组装退款执行用例（M4-04）。
    #[must_use]
    pub fn refund_workflow(&self) -> RefundWorkflow {
        let workflow = RefundWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.after_sales),
            Arc::clone(&self.coupons),
            Arc::clone(&self.refunds),
            self.payment_facade(),
            Arc::clone(&self.customer),
            Arc::clone(&self.finance),
            Arc::clone(&self.inventory),
            Arc::clone(&self.documents),
            Arc::clone(&self.delivery),
            Arc::clone(&self.invoices),
            Arc::clone(&self.ledger),
        );
        if let Some(sync) = self.snapshot_sync_port() {
            workflow.with_snapshot_sync(sync)
        } else {
            workflow
        }
    }

    /// 组装发票用例（M4-05）。
    #[must_use]
    pub fn invoice_workflow(&self) -> InvoiceWorkflow {
        InvoiceWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.trade),
            Arc::clone(&self.customer),
            Arc::clone(&self.invoices),
        )
    }

    /// 组装业务员本人提成用例（小程序「我的提成」）。
    #[must_use]
    pub fn salesman_commission_workflow(&self) -> b2b_workflows::SalesmanCommissionWorkflow {
        b2b_workflows::SalesmanCommissionWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.settlements),
            Arc::clone(&self.trade),
        )
    }

    /// 组装结算与对账用例（M4-06）。
    #[must_use]
    pub fn settlement_workflow(&self) -> SettlementWorkflow {
        SettlementWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.settlements),
            Arc::clone(&self.finance),
            Arc::clone(&self.ledger),
        )
    }

    /// 组装采购与供应商用例（M4-07）。
    #[must_use]
    pub fn purchase_workflow(&self) -> PurchaseWorkflow {
        PurchaseWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.purchases),
            Arc::clone(&self.inventory),
            Arc::clone(&self.catalog),
            Arc::clone(&self.invoices),
        )
    }

    /// 组装手工入库单用例（B3/S13）。
    #[must_use]
    pub fn manual_stock_in_workflow(&self) -> ManualStockInWorkflow {
        ManualStockInWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.manual_stock_ins),
            Arc::clone(&self.inventory),
            Arc::clone(&self.catalog),
        )
    }

    /// 组装库存作业用例（M4-08）。
    #[must_use]
    pub fn stock_ops_workflow(&self) -> StockOpsWorkflow {
        StockOpsWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.stock_ops),
            Arc::clone(&self.inventory),
            Arc::clone(&self.outbounds),
            Arc::clone(&self.catalog),
            Arc::clone(&self.trade),
        )
    }

    /// 组装退款回调入账用例（M4-04）。
    #[must_use]
    pub fn refund_notify_workflow(&self) -> RefundNotifyWorkflow {
        RefundNotifyWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            self.payment_facade(),
            Arc::clone(&self.refunds),
            Arc::clone(&self.trade),
            Arc::clone(&self.after_sales),
            Arc::clone(&self.coupons),
            Arc::clone(&self.platform),
            Arc::clone(&self.inventory),
            Arc::clone(&self.documents),
            Arc::clone(&self.delivery),
            Arc::clone(&self.invoices),
            Arc::clone(&self.ledger),
            Arc::clone(&self.finance),
        )
    }

    /// 组装代收交款用例（M3-10）。
    #[must_use]
    pub fn collection_workflow(&self) -> CollectionWorkflow {
        CollectionWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.finance),
            Arc::clone(&self.platform),
            Arc::clone(&self.ledger),
        )
    }

    /// 组装纸质回单用例（M3-10）。
    #[must_use]
    pub fn receipt_workflow(&self) -> ReceiptWorkflow {
        ReceiptWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            Arc::clone(&self.finance),
            Arc::clone(&self.platform),
        )
    }

    /// 组装通知消费用例（M2-11）：生产未接真实微信订阅网关，使用 `DisabledSubscribeGateway`
    /// （订阅尝试落 `untouched`/`gateway_disabled` 不假 `sent`，站内消息照常可用）；非生产用本地模拟网关。
    #[must_use]
    pub fn notification_workflow(&self) -> NotificationWorkflow {
        NotificationWorkflow::for_environment(
            Arc::clone(&self.uow),
            Arc::clone(&self.notifications),
            Arc::clone(&self.identity),
            Arc::clone(&self.customer),
            Arc::clone(&self.platform),
            Arc::clone(&self.clock),
            self.shop_tz,
            self.environment.is_production(),
        )
    }

    /// 组装报表/导出用例（M5-04）。
    #[must_use]
    pub fn report_workflow(&self) -> ReportWorkflow {
        ReportWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.reports),
            Arc::clone(&self.invoices),
            Arc::clone(&self.identity),
            Arc::clone(&self.trade),
            Arc::clone(&self.settlements),
            Arc::clone(&self.purchases),
            Arc::clone(&self.finance_read),
        )
    }

    /// 组装归档中心用例（M5-05：归档批次与冷表）。
    #[must_use]
    pub fn archive_center_workflow(&self) -> ArchiveCenterWorkflow {
        ArchiveCenterWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.platform),
            Arc::clone(&self.archive_center),
        )
    }

    /// 组装工作台用例（M5-05：只读聚合摘要）。
    #[must_use]
    pub fn dashboard_workflow(&self) -> DashboardWorkflow {
        DashboardWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.clock),
            self.shop_tz,
            Arc::clone(&self.dashboard),
        )
    }

    /// 组装基础档案用例（M3-11：配送员档案、回收商品档案）。
    #[must_use]
    pub fn archive_workflow(&self) -> ArchiveWorkflow {
        ArchiveWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            Arc::clone(&self.identity),
            Arc::clone(&self.delivery),
            Arc::clone(&self.recovery_products),
        )
    }

    /// 组装业务员档案用例（B3/S3）。
    #[must_use]
    pub fn salesman_admin_workflow(&self) -> SalesmanAdminWorkflow {
        SalesmanAdminWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            Arc::clone(&self.identity),
            Arc::clone(&self.salespeople),
        )
    }

    /// 组装后台设置与加密凭据用例（B3/S6、S7）。
    #[must_use]
    pub fn settings_admin_workflow(&self) -> SettingsAdminWorkflow {
        SettingsAdminWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            Arc::clone(&self.identity),
            Arc::clone(&self.settings),
            Arc::clone(&self.invoices),
            self.secret_cipher.clone(),
        )
    }

    /// 组装协议管理用例（B3/S10）。
    #[must_use]
    pub fn agreement_admin_workflow(&self) -> AgreementAdminWorkflow {
        AgreementAdminWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.platform),
            Arc::clone(&self.agreements),
        )
    }

    /// 当前凭据密钥环版本集合；未注入主密钥时返回 `None`（readiness 据此跳过检查）。
    #[must_use]
    pub(crate) fn secret_key_versions(&self) -> Option<Vec<i16>> {
        self.secret_cipher
            .as_ref()
            .map(|cipher| cipher.key_versions())
    }

    /// readiness 密钥环完备性检查（B3-3 返工回退）：只扫描 `app_secrets.key_version` 是否
    /// 都在当前密钥环内，不解密任何密文。
    ///
    /// 口径：`app_secrets` 每行都是**当前生效**凭据，没有「历史行可豁免」；
    /// **任何现存行的 `key_version` 不在当前密钥环 → 503**（`missing` 非空即 down），
    /// 并记录带 `active_key_version` / `missing_key_versions` 的告警日志。
    /// 若将来真要豁免，必须按显式废弃的 secret `name` 过滤，绝不按版本号比较。
    pub async fn secrets_keyring_check(
        &self,
        timeout: Duration,
        expose_detail: bool,
    ) -> b2b_core::Check {
        // 无密钥环时 known 为空：active 表无行则空集全覆盖判 up；有 active 行则全部版本缺失判 down。
        let known: Vec<i16> = self
            .secret_cipher
            .as_ref()
            .map_or_else(Vec::new, |c| c.key_versions());
        let active_version: i16 = self
            .secret_cipher
            .as_ref()
            .map_or(0, |c| c.active_version());
        let query = async {
            let mut tx = self.uow.begin().await?;
            let versions = self.settings.distinct_secret_key_versions(&mut *tx).await?;
            if let Err(err) = tx.rollback().await {
                tracing::warn!(error = %err, "凭据密钥版本检查回滚失败");
            }
            Ok::<Vec<i16>, b2b_core::AppError>(versions)
        };
        match tokio::time::timeout(timeout, query).await {
            Ok(Ok(versions)) => {
                let missing: Vec<i16> = versions
                    .into_iter()
                    .filter(|version| !known.contains(version))
                    .collect();
                self.secrets_missing_gauge
                    .store(missing.len() as i64, std::sync::atomic::Ordering::Relaxed);
                if missing.is_empty() {
                    b2b_core::Check::up("secrets")
                } else {
                    tracing::warn!(
                        active_key_version = active_version,
                        missing_key_versions = ?missing,
                        "app_secrets 存在密钥环外 key_version，readiness secrets 判 down"
                    );
                    let _ = expose_detail;
                    b2b_core::Check::down("secrets", "凭据密钥环不完整")
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "凭据密钥版本检查失败");
                b2b_core::Check::down(
                    "secrets",
                    if expose_detail {
                        "凭据密钥版本检查失败"
                    } else {
                        "不可用"
                    },
                )
            }
            Err(_) => b2b_core::Check::down(
                "secrets",
                if expose_detail {
                    "凭据密钥版本检查超时"
                } else {
                    "不可用"
                },
            ),
        }
    }

    /// 组装营销用例（M2-12/13：我的券、自领、后台券配置）。
    #[must_use]
    pub fn marketing_workflow(&self) -> MarketingWorkflow {
        MarketingWorkflow::new(
            Arc::clone(&self.uow),
            Arc::clone(&self.coupons),
            Arc::clone(&self.platform),
            Arc::clone(&self.invoices),
            Arc::clone(&self.clock),
            self.shop_tz,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbox_owner_is_unique_per_instance_and_not_pid_based() {
        let first = AppState::without_database();
        let second = AppState::without_database();

        assert_ne!(
            first.outbox_owner(),
            second.outbox_owner(),
            "同一台机器上的两个实例（容器里 PID 都是 1）必须拿到不同 owner"
        );
        assert!(
            first.outbox_owner().starts_with("b2b-app:"),
            "owner 前缀应可读"
        );
        // 容器里 PID 恒 1，owner 不能再以 PID 结尾（否则多副本会冒认租约）。
        assert!(
            !first
                .outbox_owner()
                .ends_with(&format!(":{}", std::process::id())),
            "owner 不得由 PID 决定：{}",
            first.outbox_owner()
        );
    }

    #[test]
    fn notification_workflow_gateway_matches_environment() {
        let production = AppState::new(
            None,
            Duration::from_millis(500),
            ShopTimeZone::default_cn(),
            Environment::Production,
        );
        assert_eq!(
            production.notification_workflow().subscribe_gateway_label(),
            "disabled",
            "生产装配必须使用 DisabledSubscribeGateway，不得用本地模拟网关假 sent"
        );

        let development = AppState::without_database();
        assert_eq!(
            development
                .notification_workflow()
                .subscribe_gateway_label(),
            "local",
            "开发/测试默认仍用本地模拟网关"
        );
    }
}
