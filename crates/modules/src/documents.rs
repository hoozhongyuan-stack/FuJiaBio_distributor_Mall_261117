//! documents 模块：送货单与版本快照、打印任务（写入主权，M3-03/M3-04）。
//!
//! 职责边界（M3 §3.2 / §6.2 M3-03、M3-04）：
//! - **除出库回填 `outbound_id` 外**，`delivery_notes` / `delivery_note_versions`
//!   只允许本模块经 [`DeliveryNoteRepository`] 写入（`outbound_id` 由 M3-02 确认出库
//!   在出库事务内回填，属履约写入链的既有约定）；
//! - `print_jobs` 只允许本模块经 [`PrintJobRepository`] 写入：`pending → printed`
//!   只能由人工确认触发，`void` 只随版本作废或订单取消发生（PJ4），补打只新建任务、
//!   不升版次（PJ5）；
//! - 一单一送货单（`delivery_notes.order_id` 唯一），任一时刻只允许一版 `active`
//!   （`ux_note_version_active` 兜底）；
//! - 每个版本落**内容快照**：收货信息、明细、金额、每联页数。之后改价/改址/改商品
//!   都不影响已建版本（C16「旧版可重现」）；有效变更走「旧版 `void` + `version_no+1`」，
//!   单号不另取（PRD V1.3-1）；
//! - 快照字段是**白名单**：成本、客户等级、提成、配送工资、内部备注一律不进快照，
//!   打印视图因此拿不到这些字段（R12 / M3 §3.2.1）。
//!
//! 单据号（`SH` 前缀）由用例层经 `PlatformFacade::next_document_no` 取好后传入，
//! 本模块不自己取号（C23）；门面不开事务，事务句柄由用例层传入。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, DocumentNo, OrderId, TransactionHandle, WarehouseId};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

/// 打印视图的一行（快照白名单字段；不含成本/提成/配送费）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryNoteLine {
    pub product_name: String,
    pub spec_text: String,
    /// 包装说明，如「12瓶/箱」；基础单位与销售单位相同（拆零）时为空串。
    pub packing_text: String,
    pub unit_name: String,
    pub qty: i64,
    pub unit_price_cent: i64,
    pub line_amount_cent: i64,
}

/// 送货单版本内容快照（`delivery_note_versions.snapshot`）。
///
/// **这是打印视图的唯一数据来源**：字段集合即白名单，新增字段要同时改本节注释、
/// 契约 `PrintView` 与单元测试（`snapshot_fields_are_whitelisted`）。
#[derive(Debug, Clone)]
pub struct DeliveryNoteSnapshot {
    pub shop_name: String,
    pub shop_phone: String,
    pub warehouse_name: String,
    pub customer_company: String,
    pub receiver_name: String,
    pub receiver_phone: String,
    pub receiver_address: String,
    pub payment_method: String,
    pub goods_amount_cent: i64,
    pub discount_cent: i64,
    pub payable_cent: i64,
    pub paid_cent: i64,
    /// 本次应收：COD 为 `应付 − 已付`（不低于 0）；在线/零元订单为 0。
    pub receivable_cent: i64,
    /// 生成快照时的单页明细行数（打印设置只影响下一次打印，不回溯改旧版）。
    pub lines_per_page: i32,
    /// 每联页数（= 明细行数按 `lines_per_page` 向上取整，至少 1 页）。
    pub page_total: i32,
    pub lines: Vec<DeliveryNoteLine>,
}

impl DeliveryNoteSnapshot {
    /// 快照 JSON：键集合就是打印视图白名单。
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "shop_name": self.shop_name,
            "shop_phone": self.shop_phone,
            "warehouse_name": self.warehouse_name,
            "customer_company": self.customer_company,
            "receiver": self.receiver_name,
            "receiver_phone": self.receiver_phone,
            "receiver_address": self.receiver_address,
            "payment_method": self.payment_method,
            "goods_amount_cent": self.goods_amount_cent,
            "discount_cent": self.discount_cent,
            "payable_cent": self.payable_cent,
            "paid_cent": self.paid_cent,
            "receivable_cent": self.receivable_cent,
            "lines_per_page": self.lines_per_page,
            "page_total": self.page_total,
            "lines": self.lines.iter().map(|line| json!({
                "product_name": line.product_name,
                "spec_text": line.spec_text,
                "packing_text": line.packing_text,
                "unit_name": line.unit_name,
                "qty": line.qty,
                "unit_price_cent": line.unit_price_cent,
                "line_amount_cent": line.line_amount_cent,
            })).collect::<Vec<_>>(),
        })
    }
}

/// 每联页数：明细行数按单页行数向上取整；空单也占 1 页（不出现 0 页送货单）。
#[must_use]
pub fn page_total_for(line_count: usize, lines_per_page: i32) -> i32 {
    let per_page = lines_per_page.max(1);
    let lines = i64::try_from(line_count).unwrap_or(i64::MAX);
    let pages = (lines + i64::from(per_page) - 1) / i64::from(per_page);
    i32::try_from(pages.max(1)).unwrap_or(i32::MAX)
}

/// 已落库的一个版本。
#[derive(Debug, Clone)]
pub struct DeliveryNoteVersionRecord {
    /// 版本行 id：打印任务挂在它上面（`print_jobs.note_version_id`）。
    pub version_id: i64,
    pub version_no: i32,
    pub status: String,
    pub page_total: i32,
    /// 该版已确认出纸的打印任务数（补打不改变版次，只累加次数）。
    pub print_count: i64,
    pub void_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    /// 最后一次确认出纸时间；未打印为 `None`。
    pub printed_at: Option<DateTime<Utc>>,
    /// 建版时定格的内容快照。
    pub snapshot: Value,
}

/// 一张送货单及其全部版次（契约 `DeliveryNote`）。
#[derive(Debug, Clone)]
pub struct DeliveryNoteRecord {
    pub note_no: String,
    pub order_no: String,
    pub outbound_no: Option<String>,
    pub status: String,
    /// 当前 `active` 版次；全部作废时为 `None`。
    pub current_version_no: Option<i32>,
    pub versions: Vec<DeliveryNoteVersionRecord>,
}

impl DeliveryNoteRecord {
    /// 当前 `active` 版本（打印视图只认它）。
    #[must_use]
    pub fn active_version(&self) -> Option<&DeliveryNoteVersionRecord> {
        self.versions
            .iter()
            .find(|version| version.status == "active")
    }
}

/// 打印上下文：门店与仓库主数据的只读投影（店名/电话/仓名/单页行数）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintContext {
    pub shop_name: String,
    pub shop_phone: String,
    pub warehouse_name: String,
    pub lines_per_page: i32,
}

/// 打印设置（M3-13 / 契约 `PrintSettings`）：全店单行配置（`shop_settings.id = 1`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintSettingsRecord {
    pub shop_name: String,
    pub shop_phone: String,
    pub lines_per_page: i32,
    pub margin_mm: i32,
    pub footer_note: String,
}

/// 建单入参（首个版本的快照由用例层按订单事实组装）。
#[derive(Debug, Clone)]
pub struct NewDeliveryNote {
    pub order_id: OrderId,
    pub order_no: String,
    /// `SH` 前缀送货单号（用例层取号）。
    pub note_no: DocumentNo,
    pub snapshot: DeliveryNoteSnapshot,
}

/// 已落库的打印任务（契约 `PrintJob`）。
///
/// `version_status` 只给门面/用例判定「版本是否已作废」，不参与对外 JSON。
#[derive(Debug, Clone)]
pub struct PrintJobRecord {
    pub job_id: i64,
    pub note_no: String,
    pub order_no: String,
    pub note_version_id: i64,
    pub status: String,
    pub pages: i32,
    /// 所属版本的每联页数（回单应交页数来源，M3-10 PJ2）。
    pub page_total: i32,
    pub attempt_no: i32,
    pub is_reprint: bool,
    pub reprint_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub printed_at: Option<DateTime<Utc>>,
    pub version_status: String,
}

/// 建打印任务入参：`attempt_no` 由仓库按同版本已有任务递增（PJ1）。
#[derive(Debug, Clone)]
pub struct NewPrintJob {
    pub note_version_id: i64,
    pub pages: i32,
    pub is_reprint: bool,
    pub reprint_reason: Option<String>,
}

/// 打印队列筛选（`GET /admin/print-jobs`）；范围字段由会话注入，前端不可放宽。
#[derive(Debug, Clone, Default)]
pub struct PrintJobFilter {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub is_reprint: Option<bool>,
    /// `None` = 全部仓库；`Some([])` = 受限但为空，调用方必须 fail-closed。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属为本人时只返回该业务员名下客户的订单。
    pub scope_owner_salesperson: Option<i64>,
    /// 近 N 个月范围（下单时间下限）。
    pub scope_placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 送货单仓库端口（`delivery_notes` / `delivery_note_versions` 的唯一出口）。
pub trait DeliveryNoteRepository: Send + Sync + std::fmt::Debug {
    /// 按订单号取送货单（含全部版次）；不存在返回 `None`。
    fn find_note_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryNoteRecord>, AppError>>;

    /// 按送货单号取订单号（只读单头，不读版本、不加锁）；不存在返回 `None`。
    ///
    /// 打印用例先拿它定位订单，再按 R3「订单 → 版本 → 打印任务」加锁，
    /// 避免在读版本/插任务之后再申请订单锁（评审 P0-2）。
    fn find_note_order_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>>;

    /// 按送货单号取送货单（含全部版次）；不存在返回 `None`。
    fn find_note<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryNoteRecord>, AppError>>;

    /// 建单头 + 首个 `active` 版本；`delivery_notes.order_id` 已有行时返回 `false`
    /// （`ON CONFLICT DO NOTHING`，不抛异常、不落 500，由门面决定返回 200 还是 409）。
    fn create_note<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewDeliveryNote,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 把当前 `active` 版本置 `void` 并写原因，返回被作废的版次（无 active 返回 `None`）。
    fn void_active_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<Option<i32>, AppError>>;

    /// 追加一版并置 `active`（`ux_note_version_active` 兜底并发并存两版）。
    fn append_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
        version_no: i32,
        snapshot: &'a DeliveryNoteSnapshot,
        page_total: i32,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 只读：门店/仓库打印上下文（`shop_settings` + `warehouses` 主数据）。
    fn load_print_context<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<PrintContext, AppError>>;

    /// 只读：打印设置（全店单行 `shop_settings`）。
    fn find_print_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<PrintSettingsRecord, AppError>>;

    /// 保存打印设置（下一次打印生效，不影响已打印版本）。
    #[allow(clippy::too_many_arguments)]
    fn update_print_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        shop_name: &'a str,
        shop_phone: &'a str,
        lines_per_page: i32,
        margin_mm: i32,
        footer_note: &'a str,
    ) -> BoxFuture<'a, Result<PrintSettingsRecord, AppError>>;

    /// 该订单当前 active 版本是否存在失败打印任务（详情打印轴 `failed` 判定）。
    fn has_failed_print_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 订单取消/关闭时整体作废送货单：`active` 单头 → `void`，当前有效版本置
    /// `void` 并写原因。返回被作废的送货单号（本就没有有效送货单时返回 `None`）。
    fn void_note_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>>;
}

/// 打印任务仓库端口（`print_jobs` 的唯一出口）。
pub trait PrintJobRepository: Send + Sync + std::fmt::Debug {
    /// 按任务 id 取任务（连同版本状态）；不存在返回 `None`。
    fn find_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_id: i64,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>>;

    /// 建任务并递增 `attempt_no`；同版本已有 `pending` 时返回 `None`
    /// （`ux_print_jobs_inflight` 冲突，门面映射 409 `PRINT_JOB_INFLIGHT`）。
    fn create_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPrintJob,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>>;

    /// `pending → printed`（条件更新）；返回更新后的任务，0 行返回 `None`。
    fn confirm_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_id: i64,
        printed_by: i64,
        printed_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>>;

    /// `pending → failed`（条件更新）；返回更新后的任务，0 行返回 `None`。
    fn fail_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_id: i64,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>>;

    /// 版本作废时把该版 `pending`/`failed` 任务置 `void`（`printed` 事实保留）。
    fn void_jobs_for_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
        version_no: i32,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 订单取消/关闭时把该单全部 `pending`/`failed` 任务置 `void`。
    fn void_jobs_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 打印队列（后台清单）：按筛选与数据范围分页，返回 `(items, total)`。
    fn list_jobs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PrintJobFilter,
    ) -> BoxFuture<'a, Result<(Vec<PrintJobRecord>, i64), AppError>>;
}

/// 下一版次：已有最大版次 + 1（作废后按原单号升版次，不另取新号）。
#[must_use]
pub fn next_version_no(versions: &[DeliveryNoteVersionRecord]) -> i32 {
    versions
        .iter()
        .map(|version| version.version_no)
        .max()
        .unwrap_or(0)
        + 1
}

/// documents 门面。
#[derive(Debug, Clone)]
pub struct DocumentFacade {
    notes: Arc<dyn DeliveryNoteRepository>,
    jobs: Arc<dyn PrintJobRepository>,
}

impl DocumentFacade {
    #[must_use]
    pub fn new(notes: Arc<dyn DeliveryNoteRepository>, jobs: Arc<dyn PrintJobRepository>) -> Self {
        Self { notes, jobs }
    }

    /// 按订单号取送货单（含版次历史）。
    pub async fn find_note_by_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
    ) -> Result<Option<DeliveryNoteRecord>, AppError> {
        self.notes.find_note_by_order(tx, order_no).await
    }

    /// 按送货单号取订单号（只读单头，不加锁）。
    pub async fn find_note_order_no(
        &self,
        tx: &mut dyn TransactionHandle,
        note_no: &str,
    ) -> Result<Option<String>, AppError> {
        self.notes.find_note_order_no(tx, note_no).await
    }

    /// 按送货单号取送货单（含版次历史）。
    pub async fn find_note(
        &self,
        tx: &mut dyn TransactionHandle,
        note_no: &str,
    ) -> Result<Option<DeliveryNoteRecord>, AppError> {
        self.notes.find_note(tx, note_no).await
    }

    /// 打印上下文（店名/电话/仓名/单页行数），只读。
    pub async fn print_context(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
    ) -> Result<PrintContext, AppError> {
        self.notes.load_print_context(tx, warehouse_id).await
    }

    /// 打印设置（全店单行）。
    pub async fn find_print_settings(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<PrintSettingsRecord, AppError> {
        self.notes.find_print_settings(tx).await
    }

    /// 保存打印设置。
    #[allow(clippy::too_many_arguments)]
    pub async fn update_print_settings(
        &self,
        tx: &mut dyn TransactionHandle,
        shop_name: &str,
        shop_phone: &str,
        lines_per_page: i32,
        margin_mm: i32,
        footer_note: &str,
    ) -> Result<PrintSettingsRecord, AppError> {
        self.notes
            .update_print_settings(
                tx,
                shop_name,
                shop_phone,
                lines_per_page,
                margin_mm,
                footer_note,
            )
            .await
    }

    /// 该订单当前 active 版本是否存在失败打印任务。
    pub async fn has_failed_print_job(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
    ) -> Result<bool, AppError> {
        self.notes.has_failed_print_job(tx, order_no).await
    }

    /// 建单或取当前有效版本：已有 `active` 版直接返回（幂等），不重复建单也不升版次。
    ///
    /// **硬前置（E）**：调用方必须已在同一事务内持有该订单的行锁
    /// （`TradeFacade::lock_order_by_no`）。建单读的是订单事实（地址/金额/明细），
    /// 不持锁会让并发建单读到半更新的快照；`delivery_notes.order_id` 的唯一冲突
    /// 说明调用方跳过了锁，本门面按 200/409 收敛，不落 500。
    ///
    /// 返回 `(记录, 是否本次新建)`。单头存在但已无有效版本（被关单作废）时不静默重建，
    /// 返回 409 `NOTE_VERSION_VOID`，避免「客户已取消却重新打印」。
    pub async fn ensure_note(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewDeliveryNote,
    ) -> Result<(DeliveryNoteRecord, bool), AppError> {
        if let Some(record) = self.notes.find_note_by_order(tx, &input.order_no).await? {
            if record.current_version_no.is_some() {
                return Ok((record, false));
            }
            return Err(AppError::note_version_void());
        }

        // 唯一冲突不抛错：`ON CONFLICT DO NOTHING` → 重新读一次。
        // 读到有效版本说明并发建单已成功（200）；读不到有效版本说明单据已作废（409）。
        if !self.notes.create_note(tx, input).await? {
            let record = self
                .notes
                .find_note_by_order(tx, &input.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if record.current_version_no.is_some() {
                return Ok((record, false));
            }
            return Err(AppError::note_version_void());
        }
        let record = self
            .notes
            .find_note_by_order(tx, &input.order_no)
            .await?
            .ok_or_else(|| AppError::Internal("送货单建单后读不回来".to_owned()))?;
        Ok((record, true))
    }

    /// 有效变更：旧版 `void` + 升版次（单号不变），返回升版后的记录。
    ///
    /// 同事务把被作废版本上的 `pending`/`failed` 打印任务置 `void`（PJ4 / U89）；
    /// 已确认出纸的 `printed` 任务保留事实供追溯。
    pub async fn reissue(
        &self,
        tx: &mut dyn TransactionHandle,
        note_no: &str,
        reason: &str,
        snapshot: &DeliveryNoteSnapshot,
        page_total: i32,
    ) -> Result<DeliveryNoteRecord, AppError> {
        let record = self
            .notes
            .find_note(tx, note_no)
            .await?
            .ok_or(AppError::NotFound)?;

        // 送货单整体作废（订单取消/关闭）后不得再升版：只能查历史。
        if record.status != "active" || record.active_version().is_none() {
            return Err(AppError::note_version_void());
        }

        let voided = self
            .notes
            .void_active_version(tx, note_no, reason)
            .await?
            .ok_or_else(AppError::note_version_void)?;
        self.jobs.void_jobs_for_version(tx, note_no, voided).await?;
        let next = next_version_no(&record.versions);
        if next <= voided {
            return Err(AppError::Internal(format!(
                "版次推进异常：作废 v{voided}，下一版 v{next}"
            )));
        }

        self.notes
            .append_version(tx, note_no, next, snapshot, page_total)
            .await?;
        self.notes
            .find_note(tx, note_no)
            .await?
            .ok_or_else(|| AppError::Internal("送货单升版后读不回来".to_owned()))
    }

    /// 建打印任务（PJ1）：`attempt_no` 递增；同版本已有进行中任务时 409 `PRINT_JOB_INFLIGHT`。
    pub async fn create_job(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewPrintJob,
    ) -> Result<PrintJobRecord, AppError> {
        self.jobs
            .create_job(tx, input)
            .await?
            .ok_or_else(AppError::print_job_inflight)
    }

    /// 按 id 取打印任务；不存在返回 `None`。
    pub async fn find_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_id: i64,
    ) -> Result<Option<PrintJobRecord>, AppError> {
        self.jobs.find_job(tx, job_id).await
    }

    /// 人工确认出纸（PJ2）：`pending → printed`；版本已作废时 409 `NOTE_VERSION_VOID`。
    pub async fn confirm_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_id: i64,
        printed_by: i64,
        printed_at: DateTime<Utc>,
    ) -> Result<PrintJobRecord, AppError> {
        let current = self
            .jobs
            .find_job(tx, job_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if current.version_status != "active" {
            return Err(AppError::note_version_void());
        }
        match self
            .jobs
            .confirm_job(tx, job_id, printed_by, printed_at)
            .await?
        {
            Some(job) => Ok(job),
            None => Err(AppError::StateConflict {
                current_status: current.status,
                allowed_actions: Vec::new(),
            }),
        }
    }

    /// 登记打印失败（PJ3）：`pending → failed`，不推进订单。
    pub async fn fail_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_id: i64,
    ) -> Result<PrintJobRecord, AppError> {
        let current = self
            .jobs
            .find_job(tx, job_id)
            .await?
            .ok_or(AppError::NotFound)?;
        match self.jobs.fail_job(tx, job_id).await? {
            Some(job) => Ok(job),
            None => Err(AppError::StateConflict {
                current_status: current.status,
                allowed_actions: Vec::new(),
            }),
        }
    }

    /// 订单取消/关闭时整体作废送货单与待打任务（PJ4）。
    ///
    /// 返回被作废的送货单号；本就没有有效送货单时返回 `None`（不报错）。
    pub async fn void_note_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
        reason: &str,
    ) -> Result<Option<String>, AppError> {
        let Some(note_no) = self.notes.void_note_for_order(tx, order_no, reason).await? else {
            return Ok(None);
        };
        self.jobs.void_jobs_for_order(tx, order_no).await?;
        Ok(Some(note_no))
    }

    /// 打印队列（后台清单）：筛选 + 数据范围 + 分页。
    pub async fn list_jobs(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &PrintJobFilter,
    ) -> Result<(Vec<PrintJobRecord>, i64), AppError> {
        self.jobs.list_jobs(tx, filter).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(version_no: i32, status: &str) -> DeliveryNoteVersionRecord {
        DeliveryNoteVersionRecord {
            version_id: i64::from(version_no),
            version_no,
            status: status.to_owned(),
            page_total: 1,
            print_count: 0,
            void_reason: None,
            created_at: Utc::now(),
            printed_at: None,
            snapshot: json!({}),
        }
    }

    fn sample_snapshot() -> DeliveryNoteSnapshot {
        DeliveryNoteSnapshot {
            shop_name: "福佳生物".to_owned(),
            shop_phone: "0755-00000000".to_owned(),
            warehouse_name: "深圳仓".to_owned(),
            customer_company: "客户甲".to_owned(),
            receiver_name: "丁老板".to_owned(),
            receiver_phone: "13900000000".to_owned(),
            receiver_address: "上海市浦东新区".to_owned(),
            payment_method: "cod".to_owned(),
            goods_amount_cent: 46800,
            discount_cent: 0,
            payable_cent: 46800,
            paid_cent: 0,
            receivable_cent: 46800,
            lines_per_page: 12,
            page_total: 1,
            lines: vec![DeliveryNoteLine {
                product_name: "M3啤酒".to_owned(),
                spec_text: "330ml".to_owned(),
                packing_text: "12瓶/箱".to_owned(),
                unit_name: "箱".to_owned(),
                qty: 10,
                unit_price_cent: 4680,
                line_amount_cent: 46800,
            }],
        }
    }

    #[test]
    fn next_version_increases_from_max() {
        assert_eq!(next_version_no(&[]), 1);
        assert_eq!(next_version_no(&[version(1, "active")]), 2);
        assert_eq!(
            next_version_no(&[version(1, "void"), version(2, "active")]),
            3
        );
        // 版次只增不回收：中间缺号也按最大版次推进。
        assert_eq!(
            next_version_no(&[version(1, "void"), version(3, "void")]),
            4
        );
    }

    #[test]
    fn page_total_rounds_up_and_never_zero() {
        assert_eq!(page_total_for(0, 12), 1);
        assert_eq!(page_total_for(12, 12), 1);
        assert_eq!(page_total_for(13, 12), 2);
        assert_eq!(page_total_for(25, 12), 3);
        // 单页行数非法时退化为 1 行/页，不 panic 也不返回 0 页。
        assert_eq!(page_total_for(2, 0), 2);
    }

    #[test]
    fn snapshot_fields_are_whitelisted() {
        let snapshot = sample_snapshot().to_json();
        let object = snapshot.as_object().expect("快照必须是对象");

        let allowed: Vec<&str> = vec![
            "shop_name",
            "shop_phone",
            "warehouse_name",
            "customer_company",
            "receiver",
            "receiver_phone",
            "receiver_address",
            "payment_method",
            "goods_amount_cent",
            "discount_cent",
            "payable_cent",
            "paid_cent",
            "receivable_cent",
            "lines_per_page",
            "page_total",
            "lines",
        ];
        for key in object.keys() {
            assert!(
                allowed.contains(&key.as_str()),
                "快照出现白名单外字段 {key}：打印视图不得带成本/等级/提成/配送费/内部备注"
            );
        }
        assert_eq!(object.len(), allowed.len(), "快照字段集合必须与白名单一致");

        let line = &snapshot["lines"][0];
        let line_allowed = [
            "product_name",
            "spec_text",
            "packing_text",
            "unit_name",
            "qty",
            "unit_price_cent",
            "line_amount_cent",
        ];
        for key in line.as_object().expect("明细行必须是对象").keys() {
            assert!(
                line_allowed.contains(&key.as_str()),
                "明细行出现白名单外字段 {key}"
            );
        }

        // 敏感键名逐一点名，避免将来「加字段时顺手带出来」。
        let serialized = snapshot.to_string();
        for forbidden in [
            "cost",
            "commission",
            "level",
            "delivery_fee",
            "remark",
            "discount_share_cent",
            "net_amount_cent",
            "price_source",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "快照出现禁用字段 {forbidden}"
            );
        }
    }
}
