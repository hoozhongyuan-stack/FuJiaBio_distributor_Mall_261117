//! settlement 模块：提成结算（JS）、配送费结算（JZ）与对账口径（M4-06，U155–U160）。
//!
//! 写入主权：
//! - `commission_settlements` / `commission_settlement_items` /
//!   `delivery_fee_settlements` / `delivery_fee_settlement_items` 只允许经
//!   [`SettlementRepository`] 写入，HTTP 层与 workflow 不出现 SQL（R1/R2）；
//! - 恒等式（库层 CHECK 兜底）：`closing = accrual − reversal + adjustment − paid`；
//! - 结算三态 `draft → confirmed → paid` 一律条件更新，0 行即 409；
//! - 对账只读：客户净付款走 `v_customer_settlement`，配送员代收走 `cash_collections`。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, FundsTx, IdentityId, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

/// 待结算计提候选（订单行 id、净额、单号）。
pub type PendingCommissionAccrual = (i64, i64, String);
/// 待结算三元组候选（配送费：任务 id / 金额 / 实收量）。
pub type PendingAmountTriple = (i64, i64, i64);
/// 待结算冲减候选（售后明细 id / 订单行 id / 冲减额 / 原结算单号）。
pub type PendingCommissionReversal = (i64, i64, i64, String);

/// 可结算提成明细行（`GET /admin/commission/items`）。
#[derive(Debug, Clone)]
pub struct CommissionItemView {
    pub order_item_id: i64,
    pub order_id: i64,
    pub order_no: String,
    pub salesperson_id: IdentityId,
    pub commission_kind: String,
    pub commission_cent: i64,
    pub settled: bool,
    pub signed_at: Option<DateTime<Utc>>,
}

/// 业务员本人提成计提行（小程序「我的提成」，按签收月归属、订单快照归属人）。
#[derive(Debug, Clone)]
pub struct SalespersonCommissionItemView {
    pub order_item_id: i64,
    pub order_no: String,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub qty: i64,
    pub commission_kind: String,
    pub commission_cent: i64,
    pub settled: bool,
    pub signed_at: DateTime<Utc>,
}

/// 业务员本人提成退货冲减行（按冲减生效月归属、订单快照归属人）。
#[derive(Debug, Clone)]
pub struct SalespersonCommissionReversalView {
    pub after_sale_item_id: i64,
    pub after_sale_no: String,
    pub order_item_id: i64,
    pub order_no: String,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub qty: i64,
    pub reversal_cent: i64,
    pub reversal_at: DateTime<Utc>,
    /// 原计提是否已进入 confirmed/paid 结算单（冲减本身是否已捕获不在此字段表达）。
    pub accrual_settled: bool,
}

/// 可结算配送费明细行（`GET /admin/delivery-fee/items`）。
#[derive(Debug, Clone)]
pub struct DeliveryFeeItemView {
    pub task_id: i64,
    pub task_no: String,
    pub order_no: String,
    pub courier_id: i64,
    /// 配送员收益快照（可空：未配置规则为 None，不参与计提）。
    pub courier_fee_cent: Option<i64>,
    pub qty_received_base: i64,
    pub settled: bool,
    pub signed_at: Option<DateTime<Utc>>,
}

/// 结算明细行（计提 / 冲减 / 手工调整）。
#[derive(Debug, Clone)]
pub struct SettlementItemRecord {
    pub kind: String,
    pub amount_cent: i64,
    pub source_type: String,
    pub source_id: Option<i64>,
    pub note: String,
    pub order_item_id: Option<i64>,
    pub task_id: Option<i64>,
    pub qty_received_base: Option<i64>,
}

/// 结算付款记录（契约 `SettlementPayment`，M4-09 G2）。
#[derive(Debug, Clone)]
pub struct SettlementPaymentRecord {
    pub payment_no: String,
    pub amount_cent: i64,
    pub method: String,
    pub account: String,
    pub voucher_file_id: Option<i64>,
    pub paid_at: DateTime<Utc>,
    pub paid_by: Option<i64>,
    pub note: String,
}

/// 新建结算付款记录入参（只追加）。
#[derive(Debug, Clone)]
pub struct NewSettlementPayment<'a> {
    pub payment_no: &'a str,
    pub object_type: &'a str,
    pub settlement_id: i64,
    pub settlement_no: &'a str,
    pub amount_cent: i64,
    pub method: &'a str,
    pub account: &'a str,
    pub voucher_file_id: Option<i64>,
    pub paid_at: DateTime<Utc>,
    pub paid_by: Option<i64>,
    pub idempotency_key: Option<&'a str>,
    pub note: &'a str,
}

/// 提成结算单（契约 `CommissionSettlement`）。
#[derive(Debug, Clone)]
pub struct CommissionSettlementRecord {
    pub settlement_id: i64,
    pub settlement_no: String,
    pub salesperson_id: IdentityId,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub status: String,
    pub accrual_cent: i64,
    pub reversal_cent: i64,
    pub adjustment_cent: i64,
    /// 受限/裁剪视图为 `None`（契约可空），全范围视图为实际已付合计。
    pub paid_cent: Option<i64>,
    /// 受限/裁剪视图为 `None`（契约可空），全范围视图为 `accrual − reversal + adjustment − paid`。
    pub closing_unpaid_cent: Option<i64>,
    pub items: Vec<SettlementItemRecord>,
    /// 付款记录（Σ amount_cent 与 `paid_cent` 恒等）；受限/裁剪视图为 `None`。
    pub payments: Option<Vec<SettlementPaymentRecord>>,
}

/// 配送费结算单（契约 `DeliveryFeeSettlement`）。
#[derive(Debug, Clone)]
pub struct DeliveryFeeSettlementRecord {
    pub settlement_id: i64,
    pub settlement_no: String,
    pub courier_id: i64,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub status: String,
    pub accrual_cent: i64,
    pub reversal_cent: i64,
    pub adjustment_cent: i64,
    /// 受限/裁剪视图为 `None`（契约可空），全范围视图为实际已付合计。
    pub paid_cent: Option<i64>,
    /// 受限/裁剪视图为 `None`（契约可空），全范围视图为 `accrual − reversal + adjustment − paid`。
    pub closing_unpaid_cent: Option<i64>,
    pub items: Vec<SettlementItemRecord>,
    /// 付款记录（Σ amount_cent 与 `paid_cent` 恒等）；受限/裁剪视图为 `None`。
    pub payments: Option<Vec<SettlementPaymentRecord>>,
}

/// 明细列表筛选（含四维数据范围）。
#[derive(Debug, Clone, Default)]
pub struct SettlementItemFilter {
    pub subject_id: Option<i64>,
    pub signed_from: Option<DateTime<Utc>>,
    pub signed_to: Option<DateTime<Utc>>,
    pub only_unsettled: bool,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub scope_owner_salesperson: Option<i64>,
    pub scope_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 结算单列表筛选（含四维数据范围）。
#[derive(Debug, Clone, Default)]
pub struct SettlementListFilter {
    pub subject_id: Option<i64>,
    pub status: Option<String>,
    /// 受限仓库集合；`Some([])` 由适配器 fail-closed 返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属业务员（`customer_scope=own` 收敛为本人）。
    pub scope_owner_salesperson: Option<i64>,
    /// 期间下限（近 N 月，按店铺时区业务日）。
    pub scope_after_date: Option<NaiveDate>,
    pub page: i64,
    pub page_size: i64,
}

/// 对账列表筛选。
#[derive(Debug, Clone, Default)]
pub struct ReconciliationFilter {
    pub subject_id: Option<i64>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub scope_owner_salesperson: Option<i64>,
    pub scope_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 客户净付款对账行（契约 `ReconciliationCustomer`）。
#[derive(Debug, Clone)]
pub struct CustomerReconciliationRow {
    pub order_id: i64,
    pub order_no: String,
    pub customer_id: i64,
    pub paid_cent: i64,
    pub refunded_cent: i64,
    pub net_paid_cent: i64,
}

/// 配送员代收对账行（契约 `ReconciliationCourier`）。
#[derive(Debug, Clone)]
pub struct CourierReconciliationRow {
    pub courier_id: i64,
    pub name: String,
    pub collected_cent: i64,
    pub remitted_cent: i64,
    pub refund_offset_cent: i64,
    /// 结算付款（平台付给配送员的费用；方向与代收相反，不抵减待上交）。
    pub settlement_paid_cent: i64,
    pub outstanding_cent: i64,
}

/// 新建结算单入参。
#[derive(Debug, Clone)]
pub struct NewSettlement<'a> {
    pub settlement_no: &'a str,
    pub subject_id: i64,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub accrual_cent: i64,
    pub reversal_cent: i64,
    pub created_by: Option<i64>,
}

/// 新建结算明细入参。
#[derive(Debug, Clone)]
pub struct NewSettlementItem<'a> {
    pub kind: &'a str,
    pub amount_cent: i64,
    pub source_type: &'a str,
    pub source_id: Option<i64>,
    pub note: &'a str,
    pub order_item_id: Option<i64>,
    pub task_id: Option<i64>,
    pub qty_received_base: Option<i64>,
}

/// 结算仓库端口（结算相关表的唯一写出口）。
///
/// 默认实现返回 `NotImplemented`，仅 PostgreSQL 适配器覆盖。
pub trait SettlementRepository: Send + Sync + std::fmt::Debug {
    fn list_commission_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SettlementItemFilter,
    ) -> BoxFuture<'a, Result<(Vec<CommissionItemView>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_commission_items",
            ))
        })
    }

    /// 业务员本人按店铺时区自然月（签收时间区间）的提成计提明细（订单快照归属人）。
    fn list_salesperson_commission_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _signed_from: DateTime<Utc>,
        _signed_to: DateTime<Utc>,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<SalespersonCommissionItemView>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_salesperson_commission_items",
            ))
        })
    }

    /// 业务员本人按店铺时区自然月（冲减生效时间区间）的退货冲减明细（订单快照归属人）。
    fn list_salesperson_commission_reversals<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _reversal_from: DateTime<Utc>,
        _reversal_to: DateTime<Utc>,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<SalespersonCommissionReversalView>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_salesperson_commission_reversals",
            ))
        })
    }

    fn list_delivery_fee_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SettlementItemFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryFeeItemView>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_delivery_fee_items",
            ))
        })
    }

    /// 结算对象行锁（业务员身份 / 配送员），同一对象的并发生成在此排队。
    fn lock_commission_subject<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::lock_commission_subject",
            ))
        })
    }

    fn lock_delivery_fee_subject<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::lock_delivery_fee_subject",
            ))
        })
    }

    fn has_overlapping_commission<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::has_overlapping_commission",
            ))
        })
    }

    fn has_overlapping_delivery_fee<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::has_overlapping_delivery_fee",
            ))
        })
    }

    /// 取未结算的计提候选（期间内已签收，按允许仓库过滤）与未结算的冲减候选。
    fn pending_commission_accruals<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _signed_from: DateTime<Utc>,
        _signed_to: DateTime<Utc>,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<PendingCommissionAccrual>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::pending_commission_accruals",
            ))
        })
    }

    /// 取「已结算」（所属结算单仅 `confirmed`/`paid`，草稿不算）行上尚未入账的冲减候选（按允许仓库过滤）。
    fn pending_commission_reversals<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: i64,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<PendingCommissionReversal>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::pending_commission_reversals",
            ))
        })
    }

    /// 取配送费未结算候选（按允许仓库与客户当前归属过滤）。
    fn pending_delivery_fee_accruals<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
        _signed_from: DateTime<Utc>,
        _signed_to: DateTime<Utc>,
        _warehouse_ids: Option<&'a [i64]>,
        _owner_salesperson: Option<i64>,
    ) -> BoxFuture<'a, Result<Vec<PendingAmountTriple>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::pending_delivery_fee_accruals",
            ))
        })
    }

    /// 作废前锁住提成结算明细涉及的客户行，防止范围复核后客户归属并发变更。
    fn lock_commission_item_customers<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::lock_commission_item_customers",
            ))
        })
    }

    /// 作废前锁住配送费结算明细涉及的客户行，防止范围复核后客户归属并发变更。
    fn lock_delivery_fee_item_customers<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::lock_delivery_fee_item_customers",
            ))
        })
    }

    fn insert_commission_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSettlement<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::insert_commission_settlement",
            ))
        })
    }

    fn insert_delivery_fee_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSettlement<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::insert_delivery_fee_settlement",
            ))
        })
    }

    fn insert_commission_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
        _item: &'a NewSettlementItem<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::insert_commission_item",
            ))
        })
    }

    fn insert_delivery_fee_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
        _item: &'a NewSettlementItem<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::insert_delivery_fee_item",
            ))
        })
    }

    fn find_commission_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CommissionSettlementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::find_commission_by_no",
            ))
        })
    }

    fn lock_commission_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CommissionSettlementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::lock_commission_by_no",
            ))
        })
    }

    fn find_delivery_fee_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryFeeSettlementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::find_delivery_fee_by_no",
            ))
        })
    }

    /// 按仓库范围裁剪的提成结算详情：`warehouse_ids=Some` 时仅保留允许仓库的明细行并
    /// 按裁剪后明细重算金额合计；与允许仓库无交集返回 `None`（用例层按 404 处理）。
    fn find_commission_by_no_scoped<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Option<CommissionSettlementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::find_commission_by_no_scoped",
            ))
        })
    }

    /// 按仓库范围与归属维度裁剪的配送费结算详情：`warehouse_ids` 与 `owner_salesperson`
    /// 使用与列表/明细相同的谓词；无交集返回 `None`（用例层按 404 处理）。
    fn find_delivery_fee_by_no_scoped<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
        _warehouse_ids: Option<&'a [i64]>,
        _owner_salesperson: Option<i64>,
    ) -> BoxFuture<'a, Result<Option<DeliveryFeeSettlementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::find_delivery_fee_by_no_scoped",
            ))
        })
    }

    fn lock_delivery_fee_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryFeeSettlementRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::lock_delivery_fee_by_no",
            ))
        })
    }

    fn list_commission_settlements<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SettlementListFilter,
    ) -> BoxFuture<'a, Result<(Vec<CommissionSettlementRecord>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_commission_settlements",
            ))
        })
    }

    fn list_delivery_fee_settlements<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SettlementListFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryFeeSettlementRecord>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_delivery_fee_settlements",
            ))
        })
    }

    fn mark_commission_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::mark_commission_confirmed",
            ))
        })
    }

    /// 结算付款（**资金事务**，M4-09 G4）：外部已发生的付款的唯一账内凭证，
    /// 只能经 `FundsTx` 写，普通事务句柄在类型上就写不了。
    fn mark_commission_paid_in_funds<'a>(
        &'a self,
        _tx: &'a mut FundsTx,
        _settlement_id: i64,
        _amount_cent: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::mark_commission_paid_in_funds",
            ))
        })
    }

    fn mark_delivery_fee_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::mark_delivery_fee_confirmed",
            ))
        })
    }

    /// 配送费结算付款（**资金事务**，M4-09 G4）。
    fn mark_delivery_fee_paid_in_funds<'a>(
        &'a self,
        _tx: &'a mut FundsTx,
        _settlement_id: i64,
        _amount_cent: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::mark_delivery_fee_paid_in_funds",
            ))
        })
    }

    /// 追加结算付款记录（**资金事务**，M4-09 G2）：只能经 `FundsTx` 写。
    fn insert_settlement_payment_in_funds<'a>(
        &'a self,
        _tx: &'a mut FundsTx,
        _input: &'a NewSettlementPayment<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::insert_settlement_payment_in_funds",
            ))
        })
    }

    /// 某结算单的付款记录（按付款时间升序）。
    fn list_settlement_payments<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _object_type: &'a str,
        _settlement_id: i64,
    ) -> BoxFuture<'a, Result<Vec<SettlementPaymentRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_settlement_payments",
            ))
        })
    }

    /// 重复付款嫌疑：同一结算单、同一方式、同一金额、同一业务日（`[paid_from, paid_to)`）已有记录。
    #[allow(clippy::too_many_arguments)]
    fn has_duplicate_settlement_payment<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _object_type: &'a str,
        _settlement_id: i64,
        _method: &'a str,
        _amount_cent: i64,
        _paid_from: DateTime<Utc>,
        _paid_to: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::has_duplicate_settlement_payment",
            ))
        })
    }

    /// 作废草稿结算单（仅 `draft`）：删除结算单与明细，释放该 `(对象, 期间)` 以便重新生成。
    /// 受影响行数为 0 表示状态已不是 `draft`（`confirmed` / `paid` 不可作废）。
    fn void_commission_draft<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::void_commission_draft",
            ))
        })
    }

    fn void_delivery_fee_draft<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::void_delivery_fee_draft",
            ))
        })
    }

    fn list_customer_reconciliation<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ReconciliationFilter,
    ) -> BoxFuture<'a, Result<(Vec<CustomerReconciliationRow>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_customer_reconciliation",
            ))
        })
    }

    fn list_courier_reconciliation<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ReconciliationFilter,
    ) -> BoxFuture<'a, Result<(Vec<CourierReconciliationRow>, i64), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "settlement::list_courier_reconciliation",
            ))
        })
    }
}

/// settlement 门面。
#[derive(Debug, Clone)]
pub struct SettlementFacade {
    repo: Arc<dyn SettlementRepository>,
}

impl SettlementFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn SettlementRepository>) -> Self {
        Self { repo }
    }

    pub async fn list_commission_items(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SettlementItemFilter,
    ) -> Result<(Vec<CommissionItemView>, i64), AppError> {
        self.repo.list_commission_items(tx, filter).await
    }

    pub async fn list_salesperson_commission_items(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        signed_from: DateTime<Utc>,
        signed_to: DateTime<Utc>,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<Vec<SalespersonCommissionItemView>, AppError> {
        self.repo
            .list_salesperson_commission_items(
                tx,
                salesperson_id,
                signed_from,
                signed_to,
                warehouse_ids,
            )
            .await
    }

    pub async fn list_salesperson_commission_reversals(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        reversal_from: DateTime<Utc>,
        reversal_to: DateTime<Utc>,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<Vec<SalespersonCommissionReversalView>, AppError> {
        self.repo
            .list_salesperson_commission_reversals(
                tx,
                salesperson_id,
                reversal_from,
                reversal_to,
                warehouse_ids,
            )
            .await
    }

    pub async fn list_delivery_fee_items(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SettlementItemFilter,
    ) -> Result<(Vec<DeliveryFeeItemView>, i64), AppError> {
        self.repo.list_delivery_fee_items(tx, filter).await
    }

    pub async fn lock_commission_subject(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.lock_commission_subject(tx, salesperson_id).await
    }

    pub async fn lock_delivery_fee_subject(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.lock_delivery_fee_subject(tx, courier_id).await
    }

    pub async fn has_overlapping_commission(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> Result<bool, AppError> {
        self.repo
            .has_overlapping_commission(tx, salesperson_id, period_start, period_end)
            .await
    }

    pub async fn has_overlapping_delivery_fee(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> Result<bool, AppError> {
        self.repo
            .has_overlapping_delivery_fee(tx, courier_id, period_start, period_end)
            .await
    }

    pub async fn pending_commission_accruals(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        signed_from: DateTime<Utc>,
        signed_to: DateTime<Utc>,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<Vec<PendingCommissionAccrual>, AppError> {
        self.repo
            .pending_commission_accruals(tx, salesperson_id, signed_from, signed_to, warehouse_ids)
            .await
    }

    pub async fn pending_commission_reversals(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: i64,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<Vec<PendingCommissionReversal>, AppError> {
        self.repo
            .pending_commission_reversals(tx, salesperson_id, warehouse_ids)
            .await
    }

    pub async fn pending_delivery_fee_accruals(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
        signed_from: DateTime<Utc>,
        signed_to: DateTime<Utc>,
        warehouse_ids: Option<&[i64]>,
        owner_salesperson: Option<i64>,
    ) -> Result<Vec<PendingAmountTriple>, AppError> {
        self.repo
            .pending_delivery_fee_accruals(
                tx,
                courier_id,
                signed_from,
                signed_to,
                warehouse_ids,
                owner_salesperson,
            )
            .await
    }

    pub async fn lock_commission_item_customers(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
    ) -> Result<(), AppError> {
        self.repo
            .lock_commission_item_customers(tx, settlement_no)
            .await
    }

    pub async fn lock_delivery_fee_item_customers(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
    ) -> Result<(), AppError> {
        self.repo
            .lock_delivery_fee_item_customers(tx, settlement_no)
            .await
    }

    pub async fn insert_commission_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSettlement<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_commission_settlement(tx, input).await
    }

    pub async fn insert_delivery_fee_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSettlement<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_delivery_fee_settlement(tx, input).await
    }

    pub async fn insert_commission_item(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
        item: &NewSettlementItem<'_>,
    ) -> Result<i64, AppError> {
        self.repo
            .insert_commission_item(tx, settlement_id, item)
            .await
    }

    pub async fn insert_delivery_fee_item(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
        item: &NewSettlementItem<'_>,
    ) -> Result<i64, AppError> {
        self.repo
            .insert_delivery_fee_item(tx, settlement_id, item)
            .await
    }

    pub async fn find_commission_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
    ) -> Result<Option<CommissionSettlementRecord>, AppError> {
        self.repo.find_commission_by_no(tx, settlement_no).await
    }

    pub async fn lock_commission_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
    ) -> Result<Option<CommissionSettlementRecord>, AppError> {
        self.repo.lock_commission_by_no(tx, settlement_no).await
    }

    pub async fn find_delivery_fee_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
    ) -> Result<Option<DeliveryFeeSettlementRecord>, AppError> {
        self.repo.find_delivery_fee_by_no(tx, settlement_no).await
    }

    pub async fn find_commission_by_no_scoped(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<Option<CommissionSettlementRecord>, AppError> {
        self.repo
            .find_commission_by_no_scoped(tx, settlement_no, warehouse_ids)
            .await
    }

    pub async fn find_delivery_fee_by_no_scoped(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
        warehouse_ids: Option<&[i64]>,
        owner_salesperson: Option<i64>,
    ) -> Result<Option<DeliveryFeeSettlementRecord>, AppError> {
        self.repo
            .find_delivery_fee_by_no_scoped(tx, settlement_no, warehouse_ids, owner_salesperson)
            .await
    }

    pub async fn lock_delivery_fee_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_no: &str,
    ) -> Result<Option<DeliveryFeeSettlementRecord>, AppError> {
        self.repo.lock_delivery_fee_by_no(tx, settlement_no).await
    }

    pub async fn list_commission_settlements(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SettlementListFilter,
    ) -> Result<(Vec<CommissionSettlementRecord>, i64), AppError> {
        self.repo.list_commission_settlements(tx, filter).await
    }

    pub async fn list_delivery_fee_settlements(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SettlementListFilter,
    ) -> Result<(Vec<DeliveryFeeSettlementRecord>, i64), AppError> {
        self.repo.list_delivery_fee_settlements(tx, filter).await
    }

    pub async fn mark_commission_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_commission_confirmed(tx, settlement_id, confirmed_by, now)
            .await
    }

    /// 结算付款（**资金事务**，M4-09 G4）：只能经 `FundsTx` 写。
    pub async fn mark_commission_paid_in_funds(
        &self,
        tx: &mut FundsTx,
        settlement_id: i64,
        amount_cent: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_commission_paid_in_funds(tx, settlement_id, amount_cent, now)
            .await
    }

    pub async fn mark_delivery_fee_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_delivery_fee_confirmed(tx, settlement_id, confirmed_by, now)
            .await
    }

    /// 配送费结算付款（**资金事务**，M4-09 G4）：只能经 `FundsTx` 写。
    pub async fn mark_delivery_fee_paid_in_funds(
        &self,
        tx: &mut FundsTx,
        settlement_id: i64,
        amount_cent: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_delivery_fee_paid_in_funds(tx, settlement_id, amount_cent, now)
            .await
    }

    /// 追加结算付款记录（**资金事务**，M4-09 G2）：只能经 `FundsTx` 写。
    pub async fn insert_settlement_payment_in_funds(
        &self,
        tx: &mut FundsTx,
        input: &NewSettlementPayment<'_>,
    ) -> Result<i64, AppError> {
        self.repo
            .insert_settlement_payment_in_funds(tx, input)
            .await
    }

    /// 某结算单的付款记录。
    pub async fn list_settlement_payments(
        &self,
        tx: &mut dyn TransactionHandle,
        object_type: &str,
        settlement_id: i64,
    ) -> Result<Vec<SettlementPaymentRecord>, AppError> {
        self.repo
            .list_settlement_payments(tx, object_type, settlement_id)
            .await
    }

    /// 重复付款嫌疑（同结算单 + 同方式 + 同金额 + 同业务日）。
    #[allow(clippy::too_many_arguments)]
    pub async fn has_duplicate_settlement_payment(
        &self,
        tx: &mut dyn TransactionHandle,
        object_type: &str,
        settlement_id: i64,
        method: &str,
        amount_cent: i64,
        paid_from: DateTime<Utc>,
        paid_to: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .has_duplicate_settlement_payment(
                tx,
                object_type,
                settlement_id,
                method,
                amount_cent,
                paid_from,
                paid_to,
            )
            .await
    }

    /// 作废草稿结算单（仅 `draft`），释放该 `(对象, 期间)` 以便重新生成。
    pub async fn void_commission_draft(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.void_commission_draft(tx, settlement_id).await
    }

    pub async fn void_delivery_fee_draft(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.void_delivery_fee_draft(tx, settlement_id).await
    }

    pub async fn list_customer_reconciliation(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ReconciliationFilter,
    ) -> Result<(Vec<CustomerReconciliationRow>, i64), AppError> {
        self.repo.list_customer_reconciliation(tx, filter).await
    }

    pub async fn list_courier_reconciliation(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ReconciliationFilter,
    ) -> Result<(Vec<CourierReconciliationRow>, i64), AppError> {
        self.repo.list_courier_reconciliation(tx, filter).await
    }
}

/// 结算单允许动作（契约 `allowed_actions` 闭集）。
#[must_use]
pub fn settlement_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec![
            "confirm_settlement".to_owned(),
            "void_settlement".to_owned(),
        ],
        "confirmed" => vec!["pay_settlement".to_owned()],
        _ => Vec::new(),
    }
}

/// 提成明细行响应。
#[must_use]
pub fn commission_item_json(record: &CommissionItemView) -> Value {
    json!({
        "order_item_id": record.order_item_id,
        "order_id": record.order_id,
        "order_no": record.order_no,
        "salesperson_id": record.salesperson_id.get(),
        "commission_kind": record.commission_kind,
        "commission_cent": record.commission_cent,
        "settled": record.settled,
        "signed_at": record.signed_at,
    })
}

/// 配送费明细行响应。
#[must_use]
pub fn delivery_fee_item_json(record: &DeliveryFeeItemView) -> Value {
    json!({
        "task_id": record.task_id,
        "task_no": record.task_no,
        "order_no": record.order_no,
        "courier_id": record.courier_id,
        "courier_fee_cent": record.courier_fee_cent,
        "qty_received_base": record.qty_received_base,
        "settled": record.settled,
        "signed_at": record.signed_at,
    })
}

fn settlement_item_json(item: &SettlementItemRecord) -> Value {
    json!({
        "kind": item.kind,
        "amount_cent": item.amount_cent,
        "source_type": item.source_type,
        "source_id": item.source_id,
        "note": item.note,
        "order_item_id": item.order_item_id,
        "task_id": item.task_id,
        "qty_received_base": item.qty_received_base,
    })
}

/// 结算付款记录响应（契约 `SettlementPayment`）。
#[must_use]
pub fn settlement_payment_json(record: &SettlementPaymentRecord) -> Value {
    json!({
        "payment_no": record.payment_no,
        "amount_cent": record.amount_cent,
        "method": record.method,
        "account": record.account,
        "voucher_file_id": record.voucher_file_id,
        "paid_at": record.paid_at,
        "paid_by": record.paid_by,
        "note": record.note,
    })
}

fn settlement_payments_json(records: &[SettlementPaymentRecord]) -> Vec<Value> {
    records.iter().map(settlement_payment_json).collect()
}

fn optional_settlement_payments_json(records: &Option<Vec<SettlementPaymentRecord>>) -> Value {
    match records {
        Some(records) => json!(settlement_payments_json(records)),
        None => Value::Null,
    }
}

/// 提成结算单响应（契约 `CommissionSettlement`）。
///
/// 受限/裁剪视图：`paid_cent`/`closing_unpaid_cent`/`payments` 输出 `null`（彻底断开反推通道），
/// `accrual_cent`/`reversal_cent`/`adjustment_cent` 按裁剪后明细重算，`status` 保留。
#[must_use]
pub fn commission_settlement_json(record: &CommissionSettlementRecord) -> Value {
    json!({
        "settlement_no": record.settlement_no,
        "salesperson_id": record.salesperson_id.get(),
        "period_start": record.period_start.format("%Y-%m-%d").to_string(),
        "period_end": record.period_end.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "accrual_cent": record.accrual_cent,
        "reversal_cent": record.reversal_cent,
        "adjustment_cent": record.adjustment_cent,
        "paid_cent": record.paid_cent,
        "closing_unpaid_cent": record.closing_unpaid_cent,
        "items": record.items.iter().map(settlement_item_json).collect::<Vec<_>>(),
        "payments": optional_settlement_payments_json(&record.payments),
    })
}

/// 配送费结算单响应（契约 `DeliveryFeeSettlement`）。
///
/// 受限/裁剪视图：`paid_cent`/`closing_unpaid_cent`/`payments` 输出 `null`。
#[must_use]
pub fn delivery_fee_settlement_json(record: &DeliveryFeeSettlementRecord) -> Value {
    json!({
        "settlement_no": record.settlement_no,
        "courier_id": record.courier_id,
        "period_start": record.period_start.format("%Y-%m-%d").to_string(),
        "period_end": record.period_end.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "accrual_cent": record.accrual_cent,
        "reversal_cent": record.reversal_cent,
        "adjustment_cent": record.adjustment_cent,
        "paid_cent": record.paid_cent,
        "closing_unpaid_cent": record.closing_unpaid_cent,
        "items": record.items.iter().map(settlement_item_json).collect::<Vec<_>>(),
        "payments": optional_settlement_payments_json(&record.payments),
    })
}

/// 客户净付款对账行响应（契约 `ReconciliationCustomer`）。
#[must_use]
pub fn customer_reconciliation_json(record: &CustomerReconciliationRow) -> Value {
    json!({
        "order_id": record.order_id,
        "order_no": record.order_no,
        "customer_id": record.customer_id,
        "paid_cent": record.paid_cent,
        "refunded_cent": record.refunded_cent,
        "net_paid_cent": record.net_paid_cent,
    })
}

/// 配送员代收对账行响应（契约 `ReconciliationCourier`）。
#[must_use]
pub fn courier_reconciliation_json(record: &CourierReconciliationRow) -> Value {
    json!({
        "courier_id": record.courier_id,
        "name": record.name,
        "collected_cent": record.collected_cent,
        "remitted_cent": record.remitted_cent,
        "refund_offset_cent": record.refund_offset_cent,
        "settlement_paid_cent": record.settlement_paid_cent,
        "outstanding_cent": record.outstanding_cent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_actions_follow_status() {
        assert_eq!(
            settlement_allowed_actions("draft"),
            vec![
                "confirm_settlement".to_owned(),
                "void_settlement".to_owned()
            ]
        );
        assert_eq!(
            settlement_allowed_actions("confirmed"),
            vec!["pay_settlement".to_owned()]
        );
        assert!(settlement_allowed_actions("paid").is_empty());
    }
}
