//! 财务轻量轴（M3-10）：代收交款确认与纸质回单核对。
//!
//! 写入主权：
//! - `cash_collections`：签收时创建 `pending` 行（本门面），财务登记交款按金额累加
//!   （`pending → partial → cleared`，累计不得超过应收）；交款确认必须走资金事务
//!   （`confirm_collection_in_funds` 只接受 [`FundsTx`]，D-M3-06）；
//! - `paper_receipts`：打印确认时按 active 版本页数幂等生成财务联/回单联应交行
//!   （客户联不计应交）；财务逐页登记 `pending → received`；聚合按送货单 + active 版本。
//!
//! 三轴隔离（U123）：交款与回单只写各自表与 `audit_logs`，**不写 `orders` 任何字段**，
//! 也不新增 `payments` / 销售收入 / 状态流水。

use std::sync::Arc;

use b2b_core::ports::{BoxFuture, FundsTx};
use b2b_core::{AppError, IdentityId, TransactionHandle};
use chrono::{DateTime, Utc};

/// 代收交款行（含任务/订单/配送员投影）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashCollectionRecord {
    pub collection_id: i64,
    /// 任务 id（台账关联单据用，不对外输出）。
    pub task_id: i64,
    pub task_no: String,
    pub order_id: i64,
    pub order_no: String,
    pub customer_id: i64,
    /// 配送员 id（台账主体用，不对外输出）。
    pub courier_id: Option<i64>,
    pub courier_name: Option<String>,
    pub signed_at: Option<DateTime<Utc>>,
    pub receivable_cent: i64,
    pub confirmed_cent: i64,
    pub status: String,
    /// 任务所属仓库（财务四维数据范围判定用，不对外输出）。
    pub warehouse_id: i64,
    /// 订单客户的归属业务员（财务四维数据范围判定用，不对外输出）。
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope` 判定用，不对外输出）。
    pub order_salesperson_id: Option<IdentityId>,
}

impl CashCollectionRecord {
    /// 待上交 = 应收 − 已确认。
    #[must_use]
    pub fn outstanding_cent(&self) -> i64 {
        self.receivable_cent - self.confirmed_cent
    }
}

/// 代收交款列表结果：（当前页行、总条数、筛选范围内待上交合计）。
pub type CashCollectionList = (Vec<CashCollectionRecord>, i64, i64);

/// 回单聚合列表结果：（当前页行、总条数）。
pub type PaperReceiptList = (Vec<PaperReceiptSummaryRecord>, i64);

/// 代收交款筛选（后台列表；按签收时刻、配送员、状态 + 财务四维数据范围）。
#[derive(Debug, Clone, Default)]
pub struct CashCollectionFilter {
    pub courier_id: Option<i64>,
    pub status: Option<String>,
    /// 签收时间下界（含，UTC 时刻；业务日已按店铺时区换算）。
    pub signed_from: Option<DateTime<Utc>>,
    /// 签收时间上界（不含，UTC 时刻；业务日次日零点已按店铺时区换算）。
    pub signed_to_exclusive: Option<DateTime<Utc>>,
    /// `None` = 全部仓库；`Some([])` 由用例层 fail-closed 直接返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属业务员过滤（`customer_scope=own` 收敛为本人）。
    pub scope_owner_salesperson: Option<i64>,
    /// 签收时间下限（近 N 月范围）。
    pub scope_signed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 任务维度（无代收行时区分 404/409 并做数据范围判定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinanceTaskScope {
    pub status: String,
    pub warehouse_id: i64,
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope` 判定用）。
    pub order_salesperson_id: Option<IdentityId>,
    pub placed_at: DateTime<Utc>,
}

/// 财务凭证文件只读投影（校验存在性与归属）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinanceFile {
    pub file_id: i64,
    pub created_by: Option<i64>,
}

/// 缺联项（联次 + 页码）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingReceiptPage {
    pub copy_kind: String,
    pub page_no: i32,
}

/// 按送货单聚合的回单行（契约 `PaperReceiptSummary`）。
#[derive(Debug, Clone, PartialEq)]
pub struct PaperReceiptSummaryRecord {
    pub note_no: String,
    pub order_no: String,
    pub courier_name: Option<String>,
    pub signed_at: Option<DateTime<Utc>>,
    pub expected_pages: i32,
    pub finance_received_pages: i64,
    pub returned_received_pages: i64,
    pub missing: Vec<MissingReceiptPage>,
    pub receivable_cent: i64,
    pub confirmed_cent: i64,
    pub diff_cent: i64,
    pub status: String,
    /// 该送货单当前 active 版本里**待收**（status='pending'）的回单行 id 列表。
    /// 已交回（received）与缺联（missing）行不重复计入——批量核对（batch-confirm）
    /// 只需要核销待收行。供前端列表勾选后直接展平传给 `POST /paper-receipts/batch-confirm`。
    pub receipt_ids: Vec<i64>,
    /// 订单所属仓库（财务四维数据范围判定用，不对外输出）。
    pub warehouse_id: i64,
    /// 订单客户的归属业务员（财务四维数据范围判定用，不对外输出）。
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope` 判定用，不对外输出）。
    pub order_salesperson_id: Option<IdentityId>,
    /// 订单下单时间（月份范围判定用，不对外输出）。
    pub order_placed_at: DateTime<Utc>,
}

/// 回单逐页行（契约 `PaperReceiptPage`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaperReceiptPageRecord {
    pub receipt_id: i64,
    pub note_no: String,
    pub note_version_id: Option<i64>,
    pub copy_kind: String,
    pub page_no: i32,
    pub status: String,
    pub received_at: Option<DateTime<Utc>>,
    pub archived_location: Option<String>,
    pub remark: Option<String>,
}

/// 某送货单的回单聚合行 + 逐页明细（`GET /paper-receipts/{note_no}`）。
pub type PaperReceiptDetail = (PaperReceiptSummaryRecord, Vec<PaperReceiptPageRecord>);

/// 回单聚合列表筛选（含财务四维数据范围）。
#[derive(Debug, Clone, Default)]
pub struct PaperReceiptFilter {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub note_no: Option<String>,
    /// `None` = 全部仓库；`Some([])` 由用例层 fail-closed 直接返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属业务员过滤（`customer_scope=own` 收敛为本人）。
    pub scope_owner_salesperson: Option<i64>,
    /// 下单时间下限（近 N 月）。
    pub scope_placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 代收交款仓库端口（`cash_collections` 的唯一写出口）。
pub trait CashCollectionRepository: Send + Sync + std::fmt::Debug {
    /// 签收时创建 `pending` 代收行（`receivable_cent > 0` 才建），返回代收行 id。
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        receivable_cent: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 按任务号只读（不存在返回 `None`）。
    fn find_by_task_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CashCollectionRecord>, AppError>>;

    /// 锁定代收行（`FOR UPDATE`），必须作为交款确认事务的第一把锁。
    fn lock_by_task_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CashCollectionRecord>, AppError>>;

    /// 按任务号读任务范围（无代收行时区分 404 与 409，并做数据范围判定）。
    fn find_task_scope<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<FinanceTaskScope>, AppError>>;

    /// 条件累加交款：`confirmed_cent + amount <= receivable_cent`，按结果置 `partial/cleared`。
    fn confirm<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        collection_id: i64,
        amount_cent: i64,
        confirmed_by: i64,
        confirmed_at: DateTime<Utc>,
        from_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 列表（返回行、总数、筛选范围内待上交合计）。
    fn list<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a CashCollectionFilter,
    ) -> BoxFuture<'a, Result<CashCollectionList, AppError>>;

    /// 某配送员名下全部代收行（B-06 配送员自助查询待上交；仅本人，不含四维范围）。
    fn list_by_courier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<CashCollectionRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance::list_by_courier")) })
    }

    /// 读凭证文件（只读；不存在返回 `None`）。
    fn find_voucher_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FinanceFile>, AppError>>;
}

/// 回单仓库端口（`paper_receipts` 的唯一写出口）。
pub trait PaperReceiptRepository: Send + Sync + std::fmt::Debug {
    /// 按版本页数幂等生成财务联/回单联应交行（客户联不计应交，唯一键兜底）。
    fn generate<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_version_id: i64,
        page_total: i32,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 按回单 id 只读。
    fn find_receipt<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_id: i64,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptPageRecord>, AppError>>;

    /// 条件登记交回：仅 `pending → received`，不覆盖已收到的 `received_at`。
    fn receive<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        receipt_id: i64,
        received_by: i64,
        received_at: DateTime<Utc>,
        archived_location: Option<&'a str>,
        remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 聚合列表（按送货单一行）。
    fn list_summaries<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PaperReceiptFilter,
    ) -> BoxFuture<'a, Result<PaperReceiptList, AppError>>;

    /// 某送货单聚合行（不存在返回 `None`）。
    fn find_summary_by_note_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptSummaryRecord>, AppError>>;

    /// 某送货单明细：聚合行 + 逐页行（送货单不存在返回 `None`）。
    fn find_detail<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaperReceiptDetail>, AppError>>;
}

/// 财务轻量门面。
#[derive(Debug, Clone)]
pub struct FinanceLiteFacade {
    collections: Arc<dyn CashCollectionRepository>,
    receipts: Arc<dyn PaperReceiptRepository>,
}

impl FinanceLiteFacade {
    #[must_use]
    pub fn new(
        collections: Arc<dyn CashCollectionRepository>,
        receipts: Arc<dyn PaperReceiptRepository>,
    ) -> Self {
        Self {
            collections,
            receipts,
        }
    }

    /// 签收时创建 `pending` 代收行，返回代收行 id（台账关联单据用）。
    pub async fn create_cash_collection(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
        receivable_cent: i64,
    ) -> Result<i64, AppError> {
        self.collections
            .create_pending(tx, task_id, receivable_cent)
            .await
    }

    /// 按任务号读代收行。
    pub async fn find_collection_by_task_no(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<CashCollectionRecord>, AppError> {
        self.collections.find_by_task_no(tx, task_no).await
    }

    /// 锁定代收行（`FOR UPDATE`）。
    pub async fn lock_collection_by_task_no(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<CashCollectionRecord>, AppError> {
        self.collections.lock_by_task_no(tx, task_no).await
    }

    /// 按任务号读任务范围（无代收行时区分 404/409，并做数据范围判定）。
    pub async fn find_task_scope(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<FinanceTaskScope>, AppError> {
        self.collections.find_task_scope(tx, task_no).await
    }

    /// 登记代收交款（资金写入）：只接受 [`FundsTx`]，普通事务在类型上就调不到（D-M3-06）。
    pub async fn confirm_collection_in_funds(
        &self,
        tx: &mut FundsTx,
        collection_id: i64,
        amount_cent: i64,
        confirmed_by: i64,
        confirmed_at: DateTime<Utc>,
        from_status: &str,
    ) -> Result<bool, AppError> {
        self.collections
            .confirm(
                tx.handle(),
                collection_id,
                amount_cent,
                confirmed_by,
                confirmed_at,
                from_status,
            )
            .await
    }

    /// 代收交款列表。
    pub async fn list_collections(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &CashCollectionFilter,
    ) -> Result<CashCollectionList, AppError> {
        self.collections.list(tx, filter).await
    }

    /// 配送员本人代收行列表。
    pub async fn list_courier_collections(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Vec<CashCollectionRecord>, AppError> {
        self.collections.list_by_courier(tx, courier_id).await
    }

    /// 读凭证文件。
    pub async fn find_voucher_file(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
    ) -> Result<Option<FinanceFile>, AppError> {
        self.collections.find_voucher_file(tx, file_id).await
    }

    /// 打印确认时生成回单应交行。
    pub async fn generate_receipts(
        &self,
        tx: &mut dyn TransactionHandle,
        note_version_id: i64,
        page_total: i32,
    ) -> Result<u64, AppError> {
        self.receipts
            .generate(tx, note_version_id, page_total)
            .await
    }

    /// 按回单 id 读行。
    pub async fn find_receipt(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_id: i64,
    ) -> Result<Option<PaperReceiptPageRecord>, AppError> {
        self.receipts.find_receipt(tx, receipt_id).await
    }

    /// 条件登记回单交回。
    pub async fn receive_receipt(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_id: i64,
        received_by: i64,
        received_at: DateTime<Utc>,
        archived_location: Option<&str>,
        remark: Option<&str>,
    ) -> Result<bool, AppError> {
        self.receipts
            .receive(
                tx,
                receipt_id,
                received_by,
                received_at,
                archived_location,
                remark,
            )
            .await
    }

    /// 回单聚合列表。
    pub async fn list_receipt_summaries(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &PaperReceiptFilter,
    ) -> Result<PaperReceiptList, AppError> {
        self.receipts.list_summaries(tx, filter).await
    }

    /// 某送货单聚合行。
    pub async fn find_receipt_summary(
        &self,
        tx: &mut dyn TransactionHandle,
        note_no: &str,
    ) -> Result<Option<PaperReceiptSummaryRecord>, AppError> {
        self.receipts.find_summary_by_note_no(tx, note_no).await
    }

    /// 某送货单聚合行 + 逐页明细。
    pub async fn find_receipt_detail(
        &self,
        tx: &mut dyn TransactionHandle,
        note_no: &str,
    ) -> Result<Option<PaperReceiptDetail>, AppError> {
        self.receipts.find_detail(tx, note_no).await
    }
}
