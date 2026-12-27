//! invoice 模块：客户发票抬头、开票申请、发票登记与红冲（M4-05，C20 / U34）。
//!
//! 写入主权：
//! - `invoice_titles` / `invoice_applications` / `invoices` / `invoice_red_flushes`
//!   只允许经 [`InvoiceRepository`] 写入，HTTP 层与 workflow 不出现 SQL（R1/R2）；
//! - 发票额度口径（D-M4-10）：`available = 已收款 − 成功退款 − 已开净额 − 申请中`，
//!   由 `v_order_invoice_quota` 计算；申请与登记都在同一事务内复核并占用；
//! - 红冲只追加 `invoice_red_flushes`，原票不删不改金额不改附件（D-M4-11）；
//! - 附件按资源主体鉴权（D-M4-12），未授权统一 403。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, CustomerId, IdentityId, OrderId, TransactionHandle, WarehouseId,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

/// 客户发票抬头记录（契约 `InvoiceTitle`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceTitleRecord {
    pub id: i64,
    pub customer_id: CustomerId,
    pub title_type: String,
    pub title_name: String,
    pub tax_no: Option<String>,
    pub contact_phone: String,
}

/// 订单可开票额度（`v_order_invoice_quota`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InvoiceQuotaRecord {
    pub paid_cent: i64,
    pub refunded_cent: i64,
    pub invoiced_net_cent: i64,
    pub pending_cent: i64,
    pub available_cent: i64,
}

/// 新建发票申请入参。
#[derive(Debug, Clone)]
pub struct NewInvoiceApplication<'a> {
    pub application_no: &'a str,
    pub customer_id: CustomerId,
    pub order_id: OrderId,
    pub title_type: &'a str,
    pub title_name: &'a str,
    pub tax_no: Option<&'a str>,
    pub amount_requested_cent: i64,
    pub created_by: Option<i64>,
}

/// 发票申请记录（契约 `InvoiceApplication`）。
#[derive(Debug, Clone)]
pub struct InvoiceApplicationRecord {
    pub application_id: i64,
    pub application_no: String,
    pub customer_id: CustomerId,
    pub order_id: OrderId,
    pub order_no: String,
    pub title_type: String,
    pub title_name: String,
    pub tax_no: Option<String>,
    pub amount_requested_cent: i64,
    pub status: String,
    pub reject_reason: Option<String>,
    pub reviewed_by: Option<i64>,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub available_cent: i64,
    /// 已开发票号码（未开票为 `None`；取自 `invoices.invoice_no`）。
    pub invoice_no: Option<String>,
    /// 已开发票状态（未开票为 `None`；闭集 `issued/partially_red_flushed/fully_red_flushed`）。
    pub invoice_status: Option<String>,
    /// 发票开具日期（未开票为 `None`；取自 `invoices.issued_date`，业务日非登记时间）。
    pub issued_date: Option<NaiveDate>,
    /// 发票文件 id（未开票为 `None`；私有文件，经 `GET /files/{file_id}` 下载）。
    pub invoice_file_id: Option<i64>,
    /// 数据范围事实（来自订单/客户）。
    pub warehouse_id: WarehouseId,
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope` 判定用）。
    pub order_salesperson_id: Option<IdentityId>,
    pub order_placed_at: DateTime<Utc>,
}

/// 红字发票记录（只追加）。
#[derive(Debug, Clone)]
pub struct InvoiceRedFlushRecord {
    pub red_invoice_no: String,
    pub amount_cent: i64,
    pub reason: String,
    pub file_id: i64,
    pub created_at: DateTime<Utc>,
}

/// 发票记录（契约 `Invoice`）。
#[derive(Debug, Clone)]
pub struct InvoiceRecord {
    pub invoice_id: i64,
    pub invoice_no: String,
    pub application_id: i64,
    pub application_no: String,
    pub order_id: OrderId,
    pub order_no: String,
    pub customer_id: CustomerId,
    pub invoice_type: String,
    pub amount_cent: i64,
    pub red_flushed_cent: i64,
    pub status: String,
    pub issued_date: NaiveDate,
    pub file_id: i64,
    pub file_version: i32,
    pub warehouse_id: WarehouseId,
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope` 判定用）。
    pub order_salesperson_id: Option<IdentityId>,
    pub order_placed_at: DateTime<Utc>,
    pub red_flushes: Vec<InvoiceRedFlushRecord>,
}

/// 新建发票入参。
#[derive(Debug, Clone)]
pub struct NewInvoice<'a> {
    pub invoice_no: &'a str,
    pub application_id: i64,
    pub customer_id: CustomerId,
    pub order_id: OrderId,
    pub invoice_type: &'a str,
    pub amount_cent: i64,
    pub issued_date: NaiveDate,
    pub file_id: i64,
    pub created_by: Option<i64>,
}

/// 新红字发票入参。
#[derive(Debug, Clone)]
pub struct NewRedFlush<'a> {
    pub red_invoice_no: &'a str,
    pub invoice_id: i64,
    pub amount_cent: i64,
    pub reason: &'a str,
    pub file_id: i64,
    pub created_by: Option<i64>,
}

/// 发票列表筛选（含后台四维数据范围）。
#[derive(Debug, Clone, Default)]
pub struct InvoiceListFilter {
    pub status: Option<String>,
    pub order_no: Option<String>,
    pub customer_id: Option<CustomerId>,
    /// `None` = 全部仓库；`Some([])` 由用例层 fail-closed 返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub scope_owner_salesperson: Option<i64>,
    /// 员工 `salesperson_scope=self/assigned` 时收敛为本人订单快照（`orders.salesperson_id`）。
    pub scope_order_salesperson: Option<i64>,
    pub scope_placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 文件基础信息（开票登记前校验附件存在与归属）。
#[derive(Debug, Clone)]
pub struct FileBasicRecord {
    pub file_id: i64,
    pub storage_key: String,
    pub mime: String,
    pub visibility: String,
    pub owner_type: Option<String>,
    pub owner_id: Option<i64>,
    /// 上传人（`files.created_by`）；用于「不得引用他人私有附件」判定。
    pub created_by: Option<i64>,
    /// 是否已被其它业务单据（退款/结算/签收/导出/素材等）引用；发票认领前必须为 false。
    pub referenced_elsewhere: bool,
}

/// 附件鉴权所需的资源主体事实（D-M4-12）。
#[derive(Debug, Clone)]
pub struct FileAuthRecord {
    pub file_id: i64,
    pub storage_key: String,
    pub mime: String,
    pub visibility: String,
    pub invoice_id: Option<i64>,
    pub invoice_customer_id: Option<CustomerId>,
    pub invoice_warehouse_id: Option<WarehouseId>,
    /// 客户当前归属业务员（`customer_scope=own` 判定）。
    pub invoice_customer_salesperson_id: Option<IdentityId>,
    /// 订单归属快照业务员（`salesperson_scope=self/assigned` 判定）。
    pub invoice_salesperson_id: Option<IdentityId>,
    pub invoice_placed_at: Option<DateTime<Utc>>,
    pub after_sale_customer_id: Option<CustomerId>,
    pub after_sale_warehouse_id: Option<WarehouseId>,
    /// 客户当前归属业务员（`customer_scope=own` 判定）。
    pub after_sale_customer_salesperson_id: Option<IdentityId>,
    /// 订单归属快照业务员（`salesperson_scope=self/assigned` 判定）。
    pub after_sale_salesperson_id: Option<IdentityId>,
    pub after_sale_placed_at: Option<DateTime<Utc>>,
    /// M5-04：导出产物归属（`export_jobs.file_id`），仅任务创建人且具 `export.execute` 可下载。
    pub export_job_created_by: Option<i64>,
    /// 导出产物所属任务 id / 任务号（下载审计 `export.downloaded` 用）。
    pub export_job_id: Option<i64>,
    pub export_job_no: Option<String>,
    /// 上传者（`files.created_by`）：拜访打卡照片上传者本人可下载。
    pub created_by: Option<i64>,
    /// 拜访打卡主体（`customer_visit_checkins.photo_file_id = files.id`）。
    pub visit_id: Option<i64>,
    /// 该文件被 `customer_visit_checkins` 引用的行数；仅等于 1 才算唯一绑定。
    pub visit_ref_count: i64,
    pub visit_salesperson_id: Option<IdentityId>,
    /// 拜访客户当前归属业务员（`salesperson_scope=self/assigned` 判定）。
    pub visit_customer_salesperson_id: Option<IdentityId>,
    pub visit_checked_in_at: Option<DateTime<Utc>>,
}

/// 发票仓库端口（发票相关表的唯一写出口）。
///
/// 默认实现返回 `NotImplemented`，仅 PostgreSQL 适配器覆盖；未装配数据库时
/// 由 `StubRepositories` 直接继承默认实现。
pub trait InvoiceRepository: Send + Sync + std::fmt::Debug {
    fn list_titles<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<InvoiceTitleRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::list_titles")) })
    }

    fn find_title<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _title_id: i64,
    ) -> BoxFuture<'a, Result<Option<InvoiceTitleRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::find_title")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_title<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _title_type: &'a str,
        _title_name: &'a str,
        _tax_no: Option<&'a str>,
        _contact_phone: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::insert_title")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn update_title<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _title_id: i64,
        _title_type: &'a str,
        _title_name: &'a str,
        _tax_no: Option<&'a str>,
        _contact_phone: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::update_title")) })
    }

    fn delete_title<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _title_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::delete_title")) })
    }

    fn order_quota<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<InvoiceQuotaRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::order_quota")) })
    }

    fn insert_application<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewInvoiceApplication<'a>,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::insert_application")) })
    }

    fn find_application_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _application_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceApplicationRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::find_application_by_no")) })
    }

    fn lock_application_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _application_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceApplicationRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::lock_application_by_no")) })
    }

    fn list_applications_customer<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _status: Option<&'a str>,
        _order_no: Option<&'a str>,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<InvoiceApplicationRecord>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "invoice::list_applications_customer",
            ))
        })
    }

    /// 订单最新一张发票申请（订单详情摘要用；无申请返回 `None`）。
    fn find_latest_application_by_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceApplicationRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "invoice::find_latest_application_by_order",
            ))
        })
    }

    /// 某发票申请对应的最新发票（订单详情摘要用；未开票返回 `None`）。
    fn find_latest_invoice_by_application<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _application_id: i64,
    ) -> BoxFuture<'a, Result<Option<InvoiceRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "invoice::find_latest_invoice_by_application",
            ))
        })
    }

    fn list_applications_admin<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a InvoiceListFilter,
    ) -> BoxFuture<'a, Result<(Vec<InvoiceApplicationRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::list_applications_admin")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_application_review<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _application_id: i64,
        _to_status: &'a str,
        _reject_reason: Option<&'a str>,
        _reviewed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::mark_application_review")) })
    }

    fn mark_application_issued<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _application_id: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::mark_application_issued")) })
    }

    fn find_invoice_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _invoice_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::find_invoice_by_no")) })
    }

    fn lock_invoice_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _invoice_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::lock_invoice_by_no")) })
    }

    fn insert_invoice<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewInvoice<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::insert_invoice")) })
    }

    fn list_invoices_admin<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a InvoiceListFilter,
    ) -> BoxFuture<'a, Result<(Vec<InvoiceRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::list_invoices_admin")) })
    }

    fn apply_red_flush<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _invoice_id: i64,
        _add_cent: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::apply_red_flush")) })
    }

    fn insert_red_flush<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewRedFlush<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::insert_red_flush")) })
    }

    fn find_red_flush_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _red_invoice_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::find_red_flush_by_no")) })
    }

    fn claim_file<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
        _invoice_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::claim_file")) })
    }

    fn find_file_basic<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FileBasicRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::find_file_basic")) })
    }

    /// 登记新上传的附件（统一文件存储 C26）：固定 `private`，归属上传人。
    fn insert_file<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _storage_key: &'a str,
        _mime: &'a str,
        _size_bytes: i64,
        _sha256: &'a str,
        _created_by: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::insert_file")) })
    }

    fn find_file_for_auth<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FileAuthRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::find_file_for_auth")) })
    }

    /// 插入公开文件（M5-02 营销素材：`visibility='public'`，归属上传人，不绑定单据主体）。
    fn insert_public_file<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _storage_key: &'a str,
        _mime: &'a str,
        _size_bytes: i64,
        _sha256: &'a str,
        _created_by: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::insert_public_file")) })
    }

    /// 删除未归属单据的公开文件记录（M5-02 素材删除；返回是否命中一行）。
    fn delete_public_file<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::delete_public_file")) })
    }

    /// 按主体列附件 id（M4-10：售后举证文件回读；`files` 表归本模块写主权，跨模块经门面读）。
    fn list_files_by_owner<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner_type: &'a str,
        _owner_id: i64,
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::list_files_by_owner")) })
    }

    /// 通用附件认领（M4-07 P2-3）：按 `owner_type` 归属到指定单据，
    /// 已被任何单据占用（`owner_id` 非空）或非私有文件一律认领失败。
    fn claim_file_for_owner<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _file_id: i64,
        _owner_type: &'a str,
        _owner_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::claim_file_for_owner")) })
    }

    /// 上传配额统计（M4-05 P2-R2）：某上传人自 `since` 起的条数与字节数。
    fn upload_usage<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _created_by: i64,
        _since: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(i64, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::upload_usage")) })
    }

    /// 上传配额串行化（M4-09）：对上传人加事务级咨询锁，先于配额读取，
    /// 避免并发上传同时读到「还剩 1 个」后双双写入造成超额。
    fn lock_upload_quota<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _created_by: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::lock_upload_quota")) })
    }

    /// 存储键是否已有库行（M4-05 P2-R1 孤儿文件清理用）。
    fn storage_key_exists<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _storage_key: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::storage_key_exists")) })
    }

    fn has_invoice_for_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("invoice::has_invoice_for_order")) })
    }
}

/// invoice 门面。
#[derive(Debug, Clone)]
pub struct InvoiceFacade {
    repo: Arc<dyn InvoiceRepository>,
}

impl InvoiceFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn InvoiceRepository>) -> Self {
        Self { repo }
    }

    pub async fn list_titles(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Vec<InvoiceTitleRecord>, AppError> {
        self.repo.list_titles(tx, customer_id).await
    }

    pub async fn find_title(
        &self,
        tx: &mut dyn TransactionHandle,
        title_id: i64,
    ) -> Result<Option<InvoiceTitleRecord>, AppError> {
        self.repo.find_title(tx, title_id).await
    }

    pub async fn insert_title(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        title_type: &str,
        title_name: &str,
        tax_no: Option<&str>,
        contact_phone: &str,
    ) -> Result<i64, AppError> {
        self.repo
            .insert_title(
                tx,
                customer_id,
                title_type,
                title_name,
                tax_no,
                contact_phone,
            )
            .await
    }

    pub async fn update_title(
        &self,
        tx: &mut dyn TransactionHandle,
        title_id: i64,
        title_type: &str,
        title_name: &str,
        tax_no: Option<&str>,
        contact_phone: &str,
    ) -> Result<bool, AppError> {
        self.repo
            .update_title(tx, title_id, title_type, title_name, tax_no, contact_phone)
            .await
    }

    pub async fn delete_title(
        &self,
        tx: &mut dyn TransactionHandle,
        title_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.delete_title(tx, title_id).await
    }

    pub async fn order_quota(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<InvoiceQuotaRecord, AppError> {
        self.repo.order_quota(tx, order_id).await
    }

    pub async fn insert_application(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewInvoiceApplication<'_>,
        now: DateTime<Utc>,
    ) -> Result<i64, AppError> {
        self.repo.insert_application(tx, input, now).await
    }

    pub async fn find_application_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        application_no: &str,
    ) -> Result<Option<InvoiceApplicationRecord>, AppError> {
        self.repo.find_application_by_no(tx, application_no).await
    }

    pub async fn lock_application_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        application_no: &str,
    ) -> Result<Option<InvoiceApplicationRecord>, AppError> {
        self.repo.lock_application_by_no(tx, application_no).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn list_applications_customer(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        status: Option<&str>,
        order_no: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<InvoiceApplicationRecord>, i64), AppError> {
        self.repo
            .list_applications_customer(tx, customer_id, status, order_no, page, page_size)
            .await
    }

    pub async fn find_latest_application_by_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
    ) -> Result<Option<InvoiceApplicationRecord>, AppError> {
        self.repo
            .find_latest_application_by_order(tx, order_no)
            .await
    }

    pub async fn find_latest_invoice_by_application(
        &self,
        tx: &mut dyn TransactionHandle,
        application_id: i64,
    ) -> Result<Option<InvoiceRecord>, AppError> {
        self.repo
            .find_latest_invoice_by_application(tx, application_id)
            .await
    }

    pub async fn list_applications_admin(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &InvoiceListFilter,
    ) -> Result<(Vec<InvoiceApplicationRecord>, i64), AppError> {
        self.repo.list_applications_admin(tx, filter).await
    }

    pub async fn mark_application_review(
        &self,
        tx: &mut dyn TransactionHandle,
        application_id: i64,
        to_status: &str,
        reject_reason: Option<&str>,
        reviewed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_application_review(
                tx,
                application_id,
                to_status,
                reject_reason,
                reviewed_by,
                now,
            )
            .await
    }

    pub async fn mark_application_issued(
        &self,
        tx: &mut dyn TransactionHandle,
        application_id: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_application_issued(tx, application_id, now)
            .await
    }

    pub async fn find_invoice_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        invoice_no: &str,
    ) -> Result<Option<InvoiceRecord>, AppError> {
        self.repo.find_invoice_by_no(tx, invoice_no).await
    }

    pub async fn lock_invoice_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        invoice_no: &str,
    ) -> Result<Option<InvoiceRecord>, AppError> {
        self.repo.lock_invoice_by_no(tx, invoice_no).await
    }

    pub async fn insert_invoice(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewInvoice<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_invoice(tx, input).await
    }

    pub async fn list_invoices_admin(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &InvoiceListFilter,
    ) -> Result<(Vec<InvoiceRecord>, i64), AppError> {
        self.repo.list_invoices_admin(tx, filter).await
    }

    pub async fn apply_red_flush(
        &self,
        tx: &mut dyn TransactionHandle,
        invoice_id: i64,
        add_cent: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .apply_red_flush(tx, invoice_id, add_cent, now)
            .await
    }

    pub async fn insert_red_flush(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewRedFlush<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_red_flush(tx, input).await
    }

    pub async fn find_red_flush_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        red_invoice_no: &str,
    ) -> Result<bool, AppError> {
        self.repo.find_red_flush_by_no(tx, red_invoice_no).await
    }

    pub async fn claim_file(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
        invoice_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.claim_file(tx, file_id, invoice_id).await
    }

    pub async fn find_file_basic(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
    ) -> Result<Option<FileBasicRecord>, AppError> {
        self.repo.find_file_basic(tx, file_id).await
    }

    pub async fn insert_file(
        &self,
        tx: &mut dyn TransactionHandle,
        storage_key: &str,
        mime: &str,
        size_bytes: i64,
        sha256: &str,
        created_by: i64,
    ) -> Result<i64, AppError> {
        self.repo
            .insert_file(tx, storage_key, mime, size_bytes, sha256, created_by)
            .await
    }

    pub async fn insert_public_file(
        &self,
        tx: &mut dyn TransactionHandle,
        storage_key: &str,
        mime: &str,
        size_bytes: i64,
        sha256: &str,
        created_by: i64,
    ) -> Result<i64, AppError> {
        self.repo
            .insert_public_file(tx, storage_key, mime, size_bytes, sha256, created_by)
            .await
    }

    pub async fn delete_public_file(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.delete_public_file(tx, file_id).await
    }

    pub async fn find_file_for_auth(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
    ) -> Result<Option<FileAuthRecord>, AppError> {
        self.repo.find_file_for_auth(tx, file_id).await
    }

    /// 按主体列附件 id（M4-10：售后举证回读）。
    pub async fn list_files_by_owner(
        &self,
        tx: &mut dyn TransactionHandle,
        owner_type: &str,
        owner_id: i64,
    ) -> Result<Vec<i64>, AppError> {
        self.repo
            .list_files_by_owner(tx, owner_type, owner_id)
            .await
    }

    /// 通用附件认领（M4-07 P2-3）：`owner_type` + `owner_id` 条件更新，0 行即已被占用。
    pub async fn claim_file_for_owner(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
        owner_type: &str,
        owner_id: i64,
    ) -> Result<bool, AppError> {
        self.repo
            .claim_file_for_owner(tx, file_id, owner_type, owner_id)
            .await
    }

    /// 上传配额统计（M4-05 P2-R2）。
    pub async fn upload_usage(
        &self,
        tx: &mut dyn TransactionHandle,
        created_by: i64,
        since: DateTime<Utc>,
    ) -> Result<(i64, i64), AppError> {
        self.repo.upload_usage(tx, created_by, since).await
    }

    /// 上传配额串行化：对上传人加事务级咨询锁（AGENTS.md R3 登记）。
    pub async fn lock_upload_quota(
        &self,
        tx: &mut dyn TransactionHandle,
        created_by: i64,
    ) -> Result<(), AppError> {
        self.repo.lock_upload_quota(tx, created_by).await
    }

    /// 存储键是否已有库行（M4-05 P2-R1 孤儿文件清理用）。
    pub async fn storage_key_exists(
        &self,
        tx: &mut dyn TransactionHandle,
        storage_key: &str,
    ) -> Result<bool, AppError> {
        self.repo.storage_key_exists(tx, storage_key).await
    }

    pub async fn has_invoice_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<bool, AppError> {
        self.repo.has_invoice_for_order(tx, order_id).await
    }
}

/// 发票申请允许动作（契约 `allowed_actions` 闭集）。
#[must_use]
pub fn invoice_application_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "submitted" => vec!["accept_invoice".to_owned(), "reject_invoice".to_owned()],
        "accepted" => vec!["issue_invoice".to_owned()],
        _ => Vec::new(),
    }
}

/// 发票允许动作（契约 `allowed_actions` 闭集）。
#[must_use]
pub fn invoice_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "issued" | "partially_red_flushed" => vec!["red_flush".to_owned()],
        _ => Vec::new(),
    }
}

/// 发票抬头响应（契约 `InvoiceTitle`）。
#[must_use]
pub fn invoice_title_json(record: &InvoiceTitleRecord) -> Value {
    json!({
        "id": record.id,
        "customer_id": record.customer_id.get(),
        "title_type": record.title_type,
        "title_name": record.title_name,
        "tax_no": record.tax_no,
        "contact_phone": record.contact_phone,
    })
}

/// 发票申请响应（契约 `InvoiceApplication`）。
#[must_use]
pub fn invoice_application_json(record: &InvoiceApplicationRecord) -> Value {
    json!({
        "application_no": record.application_no,
        "order_no": record.order_no,
        "customer_id": record.customer_id.get(),
        "title_type": record.title_type,
        "title_name": record.title_name,
        "tax_no": record.tax_no,
        "amount_requested_cent": record.amount_requested_cent,
        "status": record.status,
        "reject_reason": record.reject_reason,
        "available_cent": record.available_cent,
        "reviewed_by": record.reviewed_by,
        "reviewed_at": record.reviewed_at,
        "invoice_no": record.invoice_no,
        "invoice_status": record.invoice_status,
        "issued_date": record.issued_date.map(|date| date.format("%Y-%m-%d").to_string()),
        "invoice_file_id": record.invoice_file_id,
    })
}

/// 发票响应（契约 `Invoice`）。
#[must_use]
pub fn invoice_json(record: &InvoiceRecord) -> Value {
    json!({
        "invoice_no": record.invoice_no,
        "application_no": record.application_no,
        "order_no": record.order_no,
        "invoice_type": record.invoice_type,
        "amount_cent": record.amount_cent,
        "red_flushed_cent": record.red_flushed_cent,
        "status": record.status,
        "issued_date": record.issued_date.format("%Y-%m-%d").to_string(),
        "file_id": record.file_id,
        "file_version": record.file_version,
        "red_flushes": record.red_flushes.iter().map(|item| json!({
            "red_invoice_no": item.red_invoice_no,
            "amount_cent": item.amount_cent,
            "reason": item.reason,
            "file_id": item.file_id,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_actions_follow_status() {
        assert_eq!(
            invoice_application_allowed_actions("submitted"),
            vec!["accept_invoice".to_owned(), "reject_invoice".to_owned()]
        );
        assert_eq!(
            invoice_application_allowed_actions("accepted"),
            vec!["issue_invoice".to_owned()]
        );
        assert!(invoice_application_allowed_actions("issued").is_empty());
        assert_eq!(
            invoice_allowed_actions("fully_red_flushed"),
            Vec::<String>::new()
        );
        assert_eq!(
            invoice_allowed_actions("partially_red_flushed"),
            vec!["red_flush".to_owned()]
        );
    }
}
