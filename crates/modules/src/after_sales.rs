//! 售后模块（M4-02 起）：售后申请、审核、撤回与可退量/可退额占用。
//!
//! 写入主权：`after_sales`、`after_sale_items`、`after_sale_status_logs`（只追加）
//! 以及售后举证文件归属回填（`files.owner_type='after_sale_proof'`）只由本门面写入。
//! 订单/订单行事实通过 `TradeFacade` 读取，客户/签收事实通过其他门面读取（R2）。
//!
//! 占用口径（D-M4-03）：`pending_review` 不占用；审核通过后进入
//! `approved` / `awaiting_goods` / `refund_pending` / `refunding` 占用数量与金额；
//! 已成功退货/退款以 `order_items.returned_qty` / `refunded_cent` 扣减。

use std::sync::Arc;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, IdentityId, SkuId, TransactionHandle};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// 处理中占用可退量的售后状态（D-M4-03）。
pub const OCCUPYING_STATUSES: &[&str] =
    &["approved", "awaiting_goods", "refund_pending", "refunding"];

/// 新建售后单入参（单号由用例层取号后传入）。
#[derive(Debug, Clone)]
pub struct NewAfterSale {
    pub after_sale_no: String,
    pub order_id: i64,
    pub customer_id: CustomerId,
    pub kind: String,
    pub initiated_by: String,
    pub initiator_id: Option<i64>,
    pub initiated_channel: String,
    pub is_complaint: bool,
    pub reason: String,
    pub description: String,
    pub items: Vec<NewAfterSaleItem>,
}

/// 新建售后明细（销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAfterSaleItem {
    pub order_item_id: i64,
    pub qty: i64,
    pub refund_cent: i64,
}

/// 售后明细视图（含订单行快照字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AfterSaleItemRecord {
    pub after_sale_item_id: i64,
    pub order_item_id: i64,
    pub sku_id: SkuId,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub qty: i64,
    pub refund_cent: i64,
    pub received_qty: i64,
    pub restock_qty: i64,
    pub damage_qty: i64,
    pub commission_reversal_cent: i64,
    pub restock_unit_cost: Option<String>,
    pub restock_value: String,
}

/// 售后单视图（契约 `AfterSale` + 内部数据范围字段）。
#[derive(Debug, Clone, PartialEq)]
pub struct AfterSaleRecord {
    pub after_sale_id: i64,
    pub after_sale_no: String,
    pub order_id: i64,
    pub order_no: String,
    pub customer_id: CustomerId,
    pub company_name: String,
    pub kind: String,
    pub status: String,
    pub initiated_by: String,
    pub initiator_id: Option<i64>,
    pub initiated_channel: String,
    pub is_complaint: bool,
    pub description: String,
    pub reason: String,
    pub reject_reason: Option<String>,
    pub reviewed_by: Option<i64>,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub warehouse_id: Option<i64>,
    pub received_by: Option<i64>,
    pub received_at: Option<DateTime<Utc>>,
    pub received_mismatch: bool,
    pub received_remark: String,
    pub invoice_check_required: bool,
    pub created_at: DateTime<Utc>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i64,
    pub items: Vec<AfterSaleItemRecord>,
    /// 举证文件 id（`files.owner_type='after_sale_proof' AND owner_id=after_sale_id`；
    /// 由用例层经 `InvoiceFacade::list_files_by_owner` 回填，M4-10）。
    pub proof_file_ids: Vec<i64>,
    /// 订单所属仓库（员工四维数据范围判定用，不对外输出）。
    pub scope_warehouse_id: i64,
    /// 客户当前归属业务员（`customer_scope=own` 判定用）。
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope=self/assigned` 判定用）。
    pub order_salesperson_id: Option<IdentityId>,
    /// 下单时间（近 N 月判定用）。
    pub order_placed_at: DateTime<Utc>,
}

/// 订单行上的处理中占用（数量为销售单位，金额为分）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OccupiedAfterSale {
    pub order_item_id: i64,
    pub qty: i64,
    pub refund_cent: i64,
}

/// 收货登记的一行更新（落库值已含原出库成本单价与回库金额快照，M4-03）。
#[derive(Debug, Clone, PartialEq)]
pub struct AfterSaleReceiveItemUpdate {
    pub after_sale_item_id: i64,
    pub order_item_id: i64,
    pub received_qty: i64,
    pub restock_qty: i64,
    pub damage_qty: i64,
    pub restock_unit_cost: Option<Decimal>,
    pub restock_value: Decimal,
}

/// 收货登记更新（`awaiting_goods → refund_pending`，A6）。
#[derive(Debug, Clone)]
pub struct AfterSaleReceiveUpdate {
    pub after_sale_id: i64,
    pub warehouse_id: i64,
    pub received_by: i64,
    pub received_remark: String,
    pub received_mismatch: bool,
    pub items: Vec<AfterSaleReceiveItemUpdate>,
    pub operator_user_id: i64,
    pub now: DateTime<Utc>,
    pub request_id: Option<String>,
}

/// 客户侧「我的售后」筛选（分页 + 可选状态）。
#[derive(Debug, Clone)]
pub struct AfterSaleCustomerFilter {
    pub customer_id: CustomerId,
    pub status: Option<String>,
    /// 按订单号过滤（M4-10：小程序按订单计算处理中占用）。
    pub order_no: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 后台售后列表筛选（四维范围由用例层注入）。
#[derive(Debug, Clone)]
pub struct AfterSaleAdminFilter {
    pub status: Option<String>,
    pub order_no: Option<String>,
    /// 受限仓库集合；`Some([])` 由适配器 fail-closed 返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属业务员（`customer_scope=own` 收敛为本人）。
    pub owner_salesperson: Option<i64>,
    /// 订单归属快照业务员（`salesperson_scope=self/assigned` 收敛为本人；NULL 快照排除）。
    pub order_salesperson: Option<i64>,
    /// 下单时间下限（近 N 月）。
    pub placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 售后仓库端口（`after_sales` / `after_sale_items` / 状态流水唯一写出口）。
pub trait AfterSaleRepository: Send + Sync + std::fmt::Debug {
    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<AfterSaleRecord>, AppError>>;

    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<AfterSaleRecord>, AppError>>;

    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewAfterSale,
        actor_user_id: i64,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<AfterSaleRecord, AppError>>;

    fn list_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AfterSaleCustomerFilter,
    ) -> BoxFuture<'a, Result<(Vec<AfterSaleRecord>, i64), AppError>>;

    fn list_admin<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AfterSaleAdminFilter,
    ) -> BoxFuture<'a, Result<(Vec<AfterSaleRecord>, i64), AppError>>;

    fn occupied_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
    ) -> BoxFuture<'a, Result<Vec<OccupiedAfterSale>, AppError>>;

    /// 条件状态迁移（R6）：`WHERE id = $1 AND status = $2`，成功时追加售后状态流水。
    /// 受影响行数为 0 即冲突；返回 `true` 表示迁移成功。
    #[allow(clippy::too_many_arguments)]
    fn transition<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
        from_status: &'a str,
        to_status: &'a str,
        event: &'a str,
        reject_reason: Option<&'a str>,
        operator_user_id: Option<i64>,
        now: DateTime<Utc>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 退款成功同事务写提成冲减快照（M4-06 B1 / U156）。
    ///
    /// 退货退款（`return_refund`）：固定提成按退回数量、比例提成按「退款额 ÷ 行净额」计算；
    /// 仅退款不退货（`refund_only`）：没有退回数量，固定与比例提成一律按「退款额 ÷ 行净额」
    /// 比例计算；行净额 ≤ 0 时明确写 0。同一订单行的累计冲减不超过原提成；按行覆盖为
    /// 确定性值，重复回调/重试重算同值、不重复冲减。返回该售后单当前冲减合计（分）。
    fn apply_commission_reversal<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "after_sales::apply_commission_reversal",
            ))
        })
    }

    /// 已开票订单退货退款归档时置 `invoice_check_required=true`（M4-05 / U139）。
    fn mark_invoice_check_required<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _after_sale_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("after_sales::invoice_check")) })
    }

    /// 收货登记：条件迁移 `awaiting_goods → refund_pending` 并回写逐行实收/回库/破损与成本快照，
    /// 同时追加售后状态流水。返回 `false` 表示状态已被并发推进。
    fn receive<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        update: &'a AfterSaleReceiveUpdate,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 校验并回填售后举证文件（`files.owner_type='after_sale_proof'`）。
    ///
    /// `allowed_owner_user_ids`：允许的文件上传人 users.id 集合——客户本人（或代客发起时的
    /// acting customer）与当前会话 user（M4-10 复评 B1：客服代客发起时允许用自己会话上传的凭证）。
    fn bind_proof_files<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
        file_ids: &'a [i64],
        allowed_owner_user_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// 售后门面。
pub struct AfterSaleFacade {
    repo: Arc<dyn AfterSaleRepository>,
}

impl std::fmt::Debug for AfterSaleFacade {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AfterSaleFacade").finish()
    }
}

impl AfterSaleFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn AfterSaleRepository>) -> Self {
        Self { repo }
    }

    pub async fn find_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_no: &str,
    ) -> Result<Option<AfterSaleRecord>, AppError> {
        self.repo.find_by_no(tx, after_sale_no).await
    }

    pub async fn lock_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_no: &str,
    ) -> Result<Option<AfterSaleRecord>, AppError> {
        self.repo.lock_by_no(tx, after_sale_no).await
    }

    pub async fn create(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewAfterSale,
        actor_user_id: i64,
        request_id: Option<&str>,
    ) -> Result<AfterSaleRecord, AppError> {
        self.repo.create(tx, input, actor_user_id, request_id).await
    }

    pub async fn list_customer(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &AfterSaleCustomerFilter,
    ) -> Result<(Vec<AfterSaleRecord>, i64), AppError> {
        self.repo.list_customer(tx, filter).await
    }

    pub async fn list_admin(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &AfterSaleAdminFilter,
    ) -> Result<(Vec<AfterSaleRecord>, i64), AppError> {
        self.repo.list_admin(tx, filter).await
    }

    pub async fn occupied_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: i64,
    ) -> Result<Vec<OccupiedAfterSale>, AppError> {
        self.repo.occupied_for_order(tx, order_id).await
    }

    /// 退款成功同事务写提成冲减快照（M4-06 B1 / U156），返回该售后单冲减合计（分）。
    pub async fn apply_commission_reversal(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> Result<i64, AppError> {
        self.repo.apply_commission_reversal(tx, after_sale_id).await
    }

    /// 标记售后单需要核对已开发票（M4-05 / U139）。
    pub async fn mark_invoice_check_required(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_invoice_check_required(tx, after_sale_id)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn transition(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_id: i64,
        from_status: &str,
        to_status: &str,
        event: &str,
        reject_reason: Option<&str>,
        operator_user_id: Option<i64>,
        now: DateTime<Utc>,
        request_id: Option<&str>,
    ) -> Result<bool, AppError> {
        self.repo
            .transition(
                tx,
                after_sale_id,
                from_status,
                to_status,
                event,
                reject_reason,
                operator_user_id,
                now,
                request_id,
            )
            .await
    }

    pub async fn receive(
        &self,
        tx: &mut dyn TransactionHandle,
        update: &AfterSaleReceiveUpdate,
    ) -> Result<bool, AppError> {
        self.repo.receive(tx, update).await
    }

    pub async fn bind_proof_files(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_id: i64,
        file_ids: &[i64],
        allowed_owner_user_ids: &[i64],
    ) -> Result<(), AppError> {
        self.repo
            .bind_proof_files(tx, after_sale_id, file_ids, allowed_owner_user_ids)
            .await
    }
}

/// 当前售后状态下允许的动作（409 顶层 `allowed_actions`）。
#[must_use]
pub fn after_sale_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "pending_review" => vec![
            "withdraw_after_sale".to_owned(),
            "review_after_sale".to_owned(),
        ],
        "approved" => vec!["initiate_refund".to_owned()],
        // 待收货只能登记实收；退款只能从 approved / refund_pending 发起（A6/A7）。
        "awaiting_goods" => vec!["receive_goods".to_owned()],
        "refund_pending" => vec!["initiate_refund".to_owned()],
        "refunding" => vec!["query_refund".to_owned(), "confirm_refund".to_owned()],
        _ => Vec::new(),
    }
}

/// 售后单响应（契约 `AfterSale`）。
///
/// `cost_visible=false` 时明细的成本/货值字段输出 `null`（R12/U186）：
/// 客户本人与无 `cost.view`（或 `can_view_cost` 未同时满足）的员工均不得看到成本。
/// `commission_visible=false` 时明细的 `commission_reversal_cent` 输出 `null`：
/// 客户侧列表/详情不下发提成冲减额，员工/后台保持原值。
#[must_use]
pub fn after_sale_json(
    record: &AfterSaleRecord,
    cost_visible: bool,
    commission_visible: bool,
) -> Value {
    json!({
        "after_sale_no": record.after_sale_no,
        "order_no": record.order_no,
        "customer_id": record.customer_id.get(),
        "company_name": record.company_name,
        "kind": record.kind,
        "status": record.status,
        "initiated_by": record.initiated_by,
        "initiator_id": record.initiator_id,
        "initiated_channel": record.initiated_channel,
        "is_complaint": record.is_complaint,
        "description": record.description,
        "reason": record.reason,
        "reject_reason": record.reject_reason,
        "reviewed_by": record.reviewed_by,
        "reviewed_at": record.reviewed_at,
        "warehouse_id": record.warehouse_id,
        "received_by": record.received_by,
        "received_at": record.received_at,
        "received_mismatch": record.received_mismatch,
        "received_remark": record.received_remark,
        "invoice_check_required": record.invoice_check_required,
        "items": record
            .items
            .iter()
            .map(|item| after_sale_item_json(item, cost_visible, commission_visible))
            .collect::<Vec<_>>(),
        "created_at": record.created_at,
        "cancelled_at": record.cancelled_at,
        "closed_at": record.closed_at,
        // M4-10：当前状态下允许的动作（与 409 顶层 `allowed_actions` 同源），
        // 前端（小程序详情 / PC 售后）据此驱动按钮，不再只靠状态闭集推导。
        "allowed_actions": after_sale_allowed_actions(&record.status),
        // M4-10：举证文件 id（附件下载走 `GET /files/{file_id}`，U144 鉴权）。
        "proof_file_ids": record.proof_file_ids,
    })
}

/// 售后明细响应（契约 `AfterSaleItem`）。
///
/// `cost_visible=false` 时 `restock_unit_cost`/`restock_value` 均为 `null`（R12/U186）。
/// `commission_visible=false` 时 `commission_reversal_cent` 为 `null`（客户侧不下发提成冲减额）。
#[must_use]
pub fn after_sale_item_json(
    item: &AfterSaleItemRecord,
    cost_visible: bool,
    commission_visible: bool,
) -> Value {
    json!({
        "order_item_id": item.order_item_id,
        "product_name": item.product_name,
        "spec_text": item.spec_text,
        "unit_name": item.unit_name,
        "factor_to_base": item.factor_to_base,
        "qty": item.qty,
        "refund_cent": item.refund_cent,
        "received_qty": item.received_qty,
        "restock_qty": item.restock_qty,
        "damage_qty": item.damage_qty,
        "commission_reversal_cent": if commission_visible {
            json!(item.commission_reversal_cent)
        } else {
            Value::Null
        },
        "restock_unit_cost": if cost_visible { json!(item.restock_unit_cost) } else { Value::Null },
        "restock_value": if cost_visible { json!(item.restock_value) } else { Value::Null },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_actions_cover_review_and_withdraw() {
        assert_eq!(
            after_sale_allowed_actions("pending_review"),
            vec![
                "withdraw_after_sale".to_owned(),
                "review_after_sale".to_owned()
            ]
        );
        assert_eq!(
            after_sale_allowed_actions("awaiting_goods"),
            vec!["receive_goods".to_owned()]
        );
        assert!(after_sale_allowed_actions("rejected").is_empty());
        assert!(after_sale_allowed_actions("cancelled").is_empty());
    }

    #[test]
    fn restock_cost_fields_follow_cost_visible() {
        let item = AfterSaleItemRecord {
            after_sale_item_id: 1,
            order_item_id: 2,
            sku_id: SkuId::new(3),
            product_name: "测试品".to_owned(),
            spec_text: "500ml×12".to_owned(),
            unit_name: "箱".to_owned(),
            factor_to_base: 12,
            qty: 2,
            refund_cent: 9600,
            received_qty: 2,
            restock_qty: 2,
            damage_qty: 0,
            commission_reversal_cent: 400,
            restock_unit_cost: Some("3.25000000".to_owned()),
            restock_value: "78.00000000".to_owned(),
        };
        let hidden = after_sale_item_json(&item, false, false);
        assert!(hidden["restock_unit_cost"].is_null());
        assert!(hidden["restock_value"].is_null());
        assert!(
            hidden["commission_reversal_cent"].is_null(),
            "客户侧不得下发提成冲减额：{hidden}"
        );
        let visible = after_sale_item_json(&item, true, true);
        assert_eq!(visible["restock_unit_cost"], "3.25000000");
        assert_eq!(visible["restock_value"], "78.00000000");
        assert_eq!(visible["commission_reversal_cent"], 400);
        // 员工无成本权限时仍保留提成冲减额原值。
        let staff_no_cost = after_sale_item_json(&item, false, true);
        assert_eq!(staff_no_cost["commission_reversal_cent"], 400);
        assert!(staff_no_cost["restock_unit_cost"].is_null());
    }
}
