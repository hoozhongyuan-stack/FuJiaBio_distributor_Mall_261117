//! delivery 模块：配送任务生命周期、配送员可用性与转单（M3-05/M3-06，D1–D9）。
//!
//! 写入主权：
//! - `delivery_tasks` 的 **INSERT 由出库事务完成**（M3-02 的 `OutboundRepository`，
//!   一单一任务、`order_id` 唯一），本模块只负责**状态迁移**（发布/撤销/派单/抢单/
//!   开始/转单/取消），不再另建任务；
//! - `transfer_requests` 只由本模块写入（T1–T5，`ux_transfer_pending` 保证同任务
//!   最多一条待确认申请）；
//! - `couriers` 只读：派单/转单前校验「配送员在用 + 绑定身份启用」；配送员档案维护
//!   属 M3-05 之后的档案切片（§4.2 #32/#33），本模块不写该表。
//!
//! 状态机（M3 §3.3.1）：
//! - D1 出库 → `pending_assign`（已由出库事务落库）；
//! - D2 `pending_assign → pending_grab`（发布抢单，写 `grab_published_at`）；
//! - D3 `pending_grab → pending_assign`（撤销发布，清 `grab_published_at`）；
//! - D4 `pending_grab → pending_delivery`（抢单，首个成功者生效）；
//! - D5 `pending_assign → pending_delivery`（后台派单，校验配送员可用）；
//! - D6 `pending_delivery → delivering`（责任人开始配送）；
//! - D8 任一非终态 → `cancelled`（订单关闭/取消时清责任人、保留历史；
//!   本切片的取消/关单路径只覆盖 `pending_payment`，因此是幂等空操作，
//!   M3-08/M3-09 的出库后关闭入口复用同一方法）。
//!
//! 所有迁移都是**条件更新**（AGENTS.md R6）：0 行由用例层翻译成 409，
//! `current_status` 与 `allowed_actions` 由 [`task_allowed_actions_for`] 给出。
//!
//! 门面不开事务、不取号（任务号在出库时取），事务句柄由用例层传入。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, IdentityId, TransactionHandle, UserId, WarehouseId};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

/// 配送员（含绑定身份状态），派单与大厅准入共用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourierRecord {
    pub courier_id: i64,
    pub identity_id: IdentityId,
    pub name: String,
    pub phone: String,
    /// `couriers.status`：`active` / `disabled`。
    pub status: String,
    /// 绑定身份的 `identities.status`：`active` / `disabled`。
    pub identity_status: String,
}

impl CourierRecord {
    /// 可用 = 配送员在用且绑定身份启用。
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.status == "active" && self.identity_status == "active"
    }
}

/// 配送任务视图（契约 `DeliveryTask`）。
///
/// **字段白名单**：不含成本、提成、等级与内部备注（C17 的例外只放开收件资料，
/// 不放开经营数据）。`estimated_delivery_fee_cent` 属费用字段，只在
/// `cost.view` + `can_view_cost` 双条件满足时由用例层输出（R12 / U102）。
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryTaskRecord {
    pub task_id: i64,
    pub task_no: String,
    pub order_id: i64,
    pub order_no: String,
    pub status: String,
    pub warehouse_id: WarehouseId,
    pub warehouse_name: String,
    pub customer_company: String,
    pub receiver: String,
    pub receiver_phone: String,
    pub receiver_address: String,
    pub delivery_area: Option<String>,
    pub expected_slot: Option<String>,
    pub box_count: i64,
    /// 未配置重量时为 `None`（展示「暂无」）。
    pub estimated_weight_kg: Option<Decimal>,
    /// COD 应收 = 应付 − 已付（不低于 0）；在线/零元订单为 0。
    pub receivable_cent: i64,
    /// 预估配送费（Σ 单位配送费 × 数量）；输出前按成本可见性裁剪。
    pub estimated_delivery_fee_cent: i64,
    /// 已代收金额（转单/取消前置：`> 0` 不得转单/作废）。
    pub collected_cent: i64,
    pub courier_id: Option<i64>,
    pub courier_name: Option<String>,
    pub courier_phone: Option<String>,
    pub abnormal_reason: Option<String>,
    pub version: i64,
    pub grab_published_at: Option<DateTime<Utc>>,
    /// 开始配送时间（M3-06 强制转单要求 `started_at IS NULL`）。
    pub started_at: Option<DateTime<Utc>>,
}

/// 转单申请（契约 `TransferRequest` + 交接历史所需的内部时间与操作方）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferRequestRecord {
    pub request_id: i64,
    pub task_id: i64,
    pub task_no: String,
    pub from_courier_id: i64,
    pub to_courier_id: i64,
    /// `courier`（配送员申请）/ `staff`（后台强制）。
    pub initiated_by: String,
    /// `pending` / `accepted` / `rejected` / `withdrawn` / `expired`。
    pub status: String,
    pub reason: String,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

/// 任务单头（只读定位用）：先拿订单号，再按「订单 → 任务」加锁（AGENTS.md R3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryTaskHeader {
    pub order_no: String,
    pub status: String,
    pub courier_id: Option<i64>,
}

/// 配送任务筛选（大厅/我的/后台共用）；范围字段由会话注入，前端不可放宽。
#[derive(Debug, Clone, Default)]
pub struct DeliveryTaskFilter {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub delivery_area_id: Option<i64>,
    pub cod_only: bool,
    pub abnormal_only: bool,
    /// `None` = 全部仓库；`Some([])` = 受限但为空，调用方必须 fail-closed。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属为本人时只返回该业务员名下客户的任务。
    pub scope_owner_salesperson: Option<i64>,
    /// 近 N 个月范围（下单时间下限）。
    pub scope_placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 配送任务仓库端口（`delivery_tasks` 状态迁移的唯一出口）。
pub trait DeliveryTaskRepository: Send + Sync + std::fmt::Debug {
    /// 按任务号取单头（只读，不加锁）；不存在返回 `None`。
    fn find_task_header<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskHeader>, AppError>>;

    /// 按任务号取任务视图（只读，不加锁）；不存在返回 `None`。
    fn find_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>>;

    /// 锁定任务行（`FOR UPDATE`），必须在订单行锁之后调用。
    fn lock_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>>;

    /// D2：`pending_assign → pending_grab`，写 `grab_published_at`；存在 pending 转单时不动。
    fn publish<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D3：`pending_grab → pending_assign`，清 `grab_published_at`。
    fn unpublish<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D5：`pending_assign → pending_delivery`，写责任人；同事务让 pending 转单失效。
    fn assign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D4：`pending_grab → pending_delivery`（条件更新，首个成功者生效）。
    fn grab<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D6：`pending_delivery → delivering`，写 `started_at`。
    fn start<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D9：转单生效，责任人从 `from` 换成 `to`（`pending_delivery`/`delivering`，未代收）。
    fn transfer_to<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D9（后台强制）：仅 `pending_delivery` 且 `started_at IS NULL` 时换责任人。
    fn force_transfer_to<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D8：订单关闭/取消时把非终态任务置 `cancelled`，清责任人并让 pending 转单失效。
    ///
    /// 有未处理代收（`collected_cent > 0`）的任务不动；返回受影响行数。
    fn cancel_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 配送任务列表（大厅/我的/后台共用）：按筛选分页，返回 `(items, total)`。
    fn list_tasks<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a DeliveryTaskFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryTaskRecord>, i64), AppError>>;
}

/// 配送员仓库端口（`couriers` 只读）。
pub trait CourierRepository: Send + Sync + std::fmt::Debug {
    /// 按绑定身份取配送员；不存在返回 `None`（该身份不是配送员）。
    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>>;

    /// 按 id 取「在用 + 身份启用」的配送员；不可用返回 `None`（派单 422）。
    fn find_available<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>>;

    /// 以 `FOR SHARE` 锁住配送员行与绑定身份行，再返回可用性（M1：派单 TOCTOU）。
    ///
    /// 锁在事务提交时释放；与停用配送员/身份的事务互斥，校验结果在本事务内稳定。
    fn lock_available<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>>;
}

/// 转单申请仓库端口（`transfer_requests` 的唯一写出口，M3-06）。
///
/// 锁序统一为「任务 → 配送员/身份 → 转单申请」：接受转单也先锁任务，
/// 避免与强制转单/派单的「任务 → 申请」方向成环（AGENTS.md R3）。
pub trait TransferRequestRepository: Send + Sync + std::fmt::Debug {
    /// 同任务的待确认申请（只读）；没有返回 `None`。
    fn find_pending_for_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// 按 id 只读申请；不存在返回 `None`。
    fn find_request<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// 锁定申请行（`FOR UPDATE`），必须在任务行锁之后调用。
    fn lock_request<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// T1：插入 `pending` 申请；同任务已有 pending（含并发触发唯一键）返回 `None`。
    #[allow(clippy::too_many_arguments)]
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
        initiated_by: &'a str,
        reason: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// T2–T4：条件迁移 `pending → accepted/rejected/withdrawn`。
    fn mark_decided<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
        from_status: &'a str,
        to_status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// T5：把同任务的 pending 申请置 `expired`。
    fn expire_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;
}

/// 当前任务状态下允许的动作（409 顶层 `allowed_actions`，由后端给出）。
#[must_use]
pub fn task_allowed_actions_for(status: &str) -> Vec<String> {
    match status {
        "pending_assign" => vec!["publish".to_owned(), "assign".to_owned()],
        "pending_grab" => vec!["unpublish".to_owned(), "grab".to_owned()],
        "pending_delivery" => vec!["start".to_owned(), "transfer".to_owned()],
        // 配送中只能转单；签收属 M3-07，暂不列出未实现动作。
        "delivering" => vec!["transfer".to_owned()],
        _ => Vec::new(),
    }
}

/// 已有待确认转单时，本任务仍允许的动作（转单本身被挡住）。
#[must_use]
pub fn transfer_blocked_actions_for(status: &str) -> Vec<String> {
    match status {
        "pending_delivery" => vec!["start".to_owned()],
        _ => Vec::new(),
    }
}

/// delivery 门面。
#[derive(Debug, Clone)]
pub struct DeliveryFacade {
    tasks: Arc<dyn DeliveryTaskRepository>,
    couriers: Arc<dyn CourierRepository>,
    transfers: Arc<dyn TransferRequestRepository>,
}

impl DeliveryFacade {
    #[must_use]
    pub fn new(
        tasks: Arc<dyn DeliveryTaskRepository>,
        couriers: Arc<dyn CourierRepository>,
        transfers: Arc<dyn TransferRequestRepository>,
    ) -> Self {
        Self {
            tasks,
            couriers,
            transfers,
        }
    }

    /// 按绑定身份取配送员（大厅/抢单/开始配送的准入）。
    pub async fn find_courier_by_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<CourierRecord>, AppError> {
        self.couriers.find_by_identity(tx, identity_id).await
    }

    /// 按 id 取可用配送员（派单前置：配送员在用 + 身份启用）。
    pub async fn find_available_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Option<CourierRecord>, AppError> {
        self.couriers.find_available(tx, courier_id).await
    }

    /// 以 `FOR SHARE` 锁读可用配送员（派单用；锁定后到提交前不会被停用）。
    pub async fn lock_available_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Option<CourierRecord>, AppError> {
        self.couriers.lock_available(tx, courier_id).await
    }

    /// 只读单头（定位订单号，不锁任务）。
    pub async fn find_task_header(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<DeliveryTaskHeader>, AppError> {
        self.tasks.find_task_header(tx, task_no).await
    }

    /// 只读任务视图。
    pub async fn find_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<DeliveryTaskRecord>, AppError> {
        self.tasks.find_task(tx, task_no).await
    }

    /// 锁定任务行（调用方必须已持订单锁）。
    pub async fn lock_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<DeliveryTaskRecord>, AppError> {
        self.tasks.lock_task(tx, task_no).await
    }

    /// D2 发布抢单。
    pub async fn publish(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks.publish(tx, task_no, now).await
    }

    /// D3 撤销发布。
    pub async fn unpublish(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<bool, AppError> {
        self.tasks.unpublish(tx, task_no).await
    }

    /// D5 后台派单。
    pub async fn assign(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks
            .assign(tx, task_no, courier_id, assigned_by, now)
            .await
    }

    /// D4 抢单。
    pub async fn grab(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks
            .grab(tx, task_no, courier_id, assigned_by, now)
            .await
    }

    /// D6 开始配送。
    pub async fn start(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks.start(tx, task_no, now).await
    }

    /// D9 转单生效（换责任人）。
    pub async fn transfer_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> Result<bool, AppError> {
        self.tasks
            .transfer_to(tx, task_no, from_courier_id, to_courier_id)
            .await
    }

    /// D9 强制转单（仅待配送且未开始）。
    pub async fn force_transfer_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> Result<bool, AppError> {
        self.tasks
            .force_transfer_to(tx, task_no, from_courier_id, to_courier_id)
            .await
    }

    /// 同任务的待确认转单（只读）。
    pub async fn find_pending_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers.find_pending_for_task(tx, task_no).await
    }

    /// 按 id 只读转单申请。
    pub async fn find_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        request_id: i64,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers.find_request(tx, request_id).await
    }

    /// 锁定转单申请行（调用方必须已持任务锁）。
    pub async fn lock_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        request_id: i64,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers.lock_request(tx, request_id).await
    }

    /// 新建待确认转单申请（同任务已有 pending 返回 `None`）。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_pending_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
        task_no: &str,
        from_courier_id: i64,
        to_courier_id: i64,
        initiated_by: &str,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers
            .create_pending(
                tx,
                task_id,
                task_no,
                from_courier_id,
                to_courier_id,
                initiated_by,
                reason,
                now,
            )
            .await
    }

    /// 转单申请条件迁移。
    pub async fn mark_transfer_decided(
        &self,
        tx: &mut dyn TransactionHandle,
        request_id: i64,
        from_status: &str,
        to_status: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.transfers
            .mark_decided(tx, request_id, from_status, to_status, now)
            .await
    }

    /// 把同任务的 pending 申请置 `expired`。
    pub async fn expire_pending_transfers(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.transfers.expire_pending(tx, task_id, now).await
    }

    /// D8 订单关闭/取消时作废任务（幂等；无任务时 0 行）。
    pub async fn cancel_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
        reason: &str,
    ) -> Result<u64, AppError> {
        self.tasks.cancel_for_order(tx, order_no, reason).await
    }

    /// 配送任务列表。
    pub async fn list_tasks(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &DeliveryTaskFilter,
    ) -> Result<(Vec<DeliveryTaskRecord>, i64), AppError> {
        self.tasks.list_tasks(tx, filter).await
    }
}

/// 重量展示值：`numeric` 转 `f64`（只用于展示，不参与金额运算）。
#[must_use]
pub fn weight_as_f64(weight: Option<Decimal>) -> Option<f64> {
    weight.and_then(|value| value.to_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_actions_follow_state_machine() {
        assert_eq!(
            task_allowed_actions_for("pending_assign"),
            vec!["publish".to_owned(), "assign".to_owned()]
        );
        assert_eq!(
            task_allowed_actions_for("pending_grab"),
            vec!["unpublish".to_owned(), "grab".to_owned()]
        );
        assert_eq!(
            task_allowed_actions_for("pending_delivery"),
            vec!["start".to_owned(), "transfer".to_owned()]
        );
        assert_eq!(
            task_allowed_actions_for("delivering"),
            vec!["transfer".to_owned()]
        );
        assert!(task_allowed_actions_for("completed").is_empty());
        assert!(task_allowed_actions_for("cancelled").is_empty());
        assert_eq!(
            transfer_blocked_actions_for("pending_delivery"),
            vec!["start".to_owned()],
            "已有待确认转单时仍可开始配送"
        );
        assert!(transfer_blocked_actions_for("delivering").is_empty());
    }

    #[test]
    fn courier_availability_requires_both_statuses() {
        let base = CourierRecord {
            courier_id: 1,
            identity_id: IdentityId::new(2),
            name: "配送员 E".to_owned(),
            phone: "13900000000".to_owned(),
            status: "active".to_owned(),
            identity_status: "active".to_owned(),
        };
        assert!(base.is_available());

        let mut disabled = base.clone();
        disabled.status = "disabled".to_owned();
        assert!(!disabled.is_available(), "配送员停用不得派单");

        let mut identity_disabled = base;
        identity_disabled.identity_status = "disabled".to_owned();
        assert!(!identity_disabled.is_available(), "绑定身份停用不得派单");
    }
}
