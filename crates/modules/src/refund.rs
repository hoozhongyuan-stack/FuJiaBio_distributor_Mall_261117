//! refund 模块（M4-04）：退款单、退款通知与退款执行的唯一写入主权。
//!
//! 写入主权：`refunds` / `refund_notifications` 只由本门面写入；
//! 订单/订单行退款字段走 `TradeFacade`，售后状态走 `AfterSaleFacade`，
//! 券回退走 `CouponFacade`；跨模块只走门面（AGENTS.md R2）。
//!
//! 锁序（AGENTS.md R3，M4-04 登记）：
//! - 发起退款：订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）→ 取号 → `refunds`（INSERT）；
//! - 退款成功入账/线下确认/回调：退款单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）
//!   → 售后单（`FOR UPDATE`）→ 券实例（`coupon_instance_id` 升序）→ `order_coupons` 更新
//!   → 订单行/订单/售后单条件更新。

use std::sync::Arc;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, FundsTx, IdentityId, OrderId, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

use crate::payment::NotificationResult;

/// 退款单视图（契约 `Refund` + 内部数据范围字段）。
#[derive(Debug, Clone)]
pub struct RefundRecord {
    pub refund_id: i64,
    pub refund_no: String,
    pub order_id: OrderId,
    pub order_no: String,
    pub customer_id: CustomerId,
    pub after_sale_id: Option<i64>,
    pub after_sale_no: Option<String>,
    pub amount_cent: i64,
    pub channel: String,
    pub status: String,
    pub out_refund_no: String,
    pub channel_refund_id: Option<String>,
    pub fail_reason: Option<String>,
    pub attempt_no: i32,
    pub previous_refund_id: Option<i64>,
    pub initiated_by: Option<i64>,
    pub refund_person: Option<String>,
    pub payee: Option<String>,
    pub voucher_file_id: Option<i64>,
    pub offline_paid_date: Option<NaiveDate>,
    pub remark: String,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    /// 订单所属仓库（员工四维数据范围判定用，不对外输出）。
    pub scope_warehouse_id: i64,
    /// 订单客户当前归属业务员（`customer_scope=own` 判定用，不对外输出）。
    pub customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope` 判定用，不对外输出）。
    pub order_salesperson_id: Option<IdentityId>,
    /// 下单时间（近 N 月判定用，不对外输出）。
    pub order_placed_at: DateTime<Utc>,
    pub notifications: Vec<RefundNotificationRecord>,
}

/// 退款回调通知记录（契约 `RefundNotification`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefundNotificationRecord {
    pub notification_key: String,
    pub refund_id: Option<i64>,
    pub out_refund_no: String,
    pub verified: bool,
    pub result: String,
    pub payload_sha256: String,
}

/// 新建退款单入参。
#[derive(Debug, Clone)]
pub struct NewRefundRecord {
    pub refund_no: String,
    pub out_refund_no: String,
    pub order_id: OrderId,
    pub after_sale_id: Option<i64>,
    pub amount_cent: i64,
    pub channel: String,
    pub attempt_no: i32,
    pub previous_refund_id: Option<i64>,
    pub initiated_by: Option<i64>,
    pub refund_person: Option<String>,
    pub payee: Option<String>,
    pub voucher_file_id: Option<i64>,
    pub offline_paid_date: Option<NaiveDate>,
    pub remark: String,
}

/// 后台退款列表筛选（四维范围由用例层注入）。
#[derive(Debug, Clone, Default)]
pub struct RefundListFilter {
    pub status: Option<String>,
    pub channel: Option<String>,
    pub order_no: Option<String>,
    pub after_sale_no: Option<String>,
    /// 受限仓库集合；`Some([])` 由适配器 fail-closed 返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub owner_salesperson: Option<i64>,
    pub placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 退款通知入库入参。
#[derive(Debug, Clone)]
pub struct NewRefundNotification {
    pub notification_key: String,
    pub out_refund_no: String,
    pub refund_id: Option<i64>,
    pub verified: bool,
    pub payload_sha256: String,
}

/// 退款仓库端口（`refunds` / `refund_notifications` 唯一读写出口）。
pub trait RefundExecutionRepository: Send + Sync + std::fmt::Debug {
    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewRefundRecord,
    ) -> BoxFuture<'a, Result<RefundRecord, AppError>>;

    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>>;

    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>>;

    fn lock_by_out_refund_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>>;

    /// 某售后单最近一笔退款（失败重试计算 attempt_no 用）。
    fn latest_for_after_sale<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> BoxFuture<'a, Result<Option<RefundRecord>, AppError>>;

    fn list<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a RefundListFilter,
    ) -> BoxFuture<'a, Result<(Vec<RefundRecord>, i64), AppError>>;

    /// 普通事务的退款单状态迁移（pending → processing/unknown/failed 等），
    /// 条件更新 `WHERE id = $1 AND status = ANY($2)`，显式写 `updated_at = now()`。
    #[allow(clippy::too_many_arguments)]
    fn mark_channel_result<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_id: i64,
        from_statuses: &'a [&'a str],
        to_status: &'a str,
        channel_refund_id: Option<&'a str>,
        fail_reason: Option<&'a str>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 退款成功入账（资金事实）：条件更新为 `succeeded`，写完成时间与 `updated_at`。
    fn mark_succeeded<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_id: i64,
        channel_refund_id: Option<&'a str>,
        confirmed_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    fn insert_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewRefundNotification,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    fn finish_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        notification_key: &'a str,
        refund_id: Option<i64>,
        result: NotificationResult,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    fn notifications_for_refund<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        refund_id: i64,
    ) -> BoxFuture<'a, Result<Vec<RefundNotificationRecord>, AppError>>;
}

/// 退款门面。
#[derive(Debug, Clone)]
pub struct RefundExecutionFacade {
    repo: Arc<dyn RefundExecutionRepository>,
}

impl RefundExecutionFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn RefundExecutionRepository>) -> Self {
        Self { repo }
    }

    pub async fn create(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewRefundRecord,
    ) -> Result<RefundRecord, AppError> {
        self.repo.create(tx, input).await
    }

    pub async fn find_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        refund_no: &str,
    ) -> Result<Option<RefundRecord>, AppError> {
        self.repo.find_by_no(tx, refund_no).await
    }

    pub async fn lock_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        refund_no: &str,
    ) -> Result<Option<RefundRecord>, AppError> {
        self.repo.lock_by_no(tx, refund_no).await
    }

    pub async fn lock_by_out_refund_no(
        &self,
        tx: &mut dyn TransactionHandle,
        out_refund_no: &str,
    ) -> Result<Option<RefundRecord>, AppError> {
        self.repo.lock_by_out_refund_no(tx, out_refund_no).await
    }

    pub async fn latest_for_after_sale(
        &self,
        tx: &mut dyn TransactionHandle,
        after_sale_id: i64,
    ) -> Result<Option<RefundRecord>, AppError> {
        self.repo.latest_for_after_sale(tx, after_sale_id).await
    }

    pub async fn list(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &RefundListFilter,
    ) -> Result<(Vec<RefundRecord>, i64), AppError> {
        self.repo.list(tx, filter).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn mark_channel_result(
        &self,
        tx: &mut dyn TransactionHandle,
        refund_id: i64,
        from_statuses: &[&str],
        to_status: &str,
        channel_refund_id: Option<&str>,
        fail_reason: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo
            .mark_channel_result(
                tx,
                refund_id,
                from_statuses,
                to_status,
                channel_refund_id,
                fail_reason,
                now,
            )
            .await
    }

    /// 退款成功入账：只接受 [`FundsTx`]（R5/L10），普通事务在类型上调不到。
    pub async fn mark_succeeded_in_funds(
        &self,
        tx: &mut FundsTx,
        refund_id: i64,
        channel_refund_id: Option<&str>,
        confirmed_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo
            .mark_succeeded(tx.handle(), refund_id, channel_refund_id, confirmed_by, now)
            .await
    }

    pub async fn insert_notification(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewRefundNotification,
    ) -> Result<bool, AppError> {
        self.repo.insert_notification(tx, input).await
    }

    pub async fn finish_notification(
        &self,
        tx: &mut dyn TransactionHandle,
        notification_key: &str,
        refund_id: Option<i64>,
        result: NotificationResult,
    ) -> Result<(), AppError> {
        self.repo
            .finish_notification(tx, notification_key, refund_id, result)
            .await
    }

    pub async fn notifications_for_refund(
        &self,
        tx: &mut dyn TransactionHandle,
        refund_id: i64,
    ) -> Result<Vec<RefundNotificationRecord>, AppError> {
        self.repo.notifications_for_refund(tx, refund_id).await
    }
}

/// 退款单状态下允许的动作（409 顶层 `allowed_actions`）。
#[must_use]
pub fn refund_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "pending" | "processing" => vec!["confirm_refund".to_owned(), "query_refund".to_owned()],
        "unknown" => vec!["query_refund".to_owned()],
        "failed" => vec!["retry_refund".to_owned()],
        _ => Vec::new(),
    }
}

/// 退款单响应（契约 `Refund`）。
#[must_use]
pub fn refund_json(record: &RefundRecord) -> Value {
    json!({
        "refund_no": record.refund_no,
        "order_no": record.order_no,
        "after_sale_id": record.after_sale_id,
        "amount_cent": record.amount_cent,
        "channel": record.channel,
        "status": record.status,
        "out_refund_no": record.out_refund_no,
        "refund_id": record.channel_refund_id,
        "fail_reason": record.fail_reason,
        "attempt_no": record.attempt_no,
        "previous_refund_id": record.previous_refund_id,
        "refund_person": record.refund_person,
        "payee": record.payee,
        "voucher_file_id": record.voucher_file_id,
        "offline_paid_date": record.offline_paid_date,
        "remark": record.remark,
        "confirmed_by": record.confirmed_by,
        "confirmed_at": record.confirmed_at,
        "finished_at": record.finished_at,
        "notifications": record.notifications.iter().map(|item| json!({
            "notification_key": item.notification_key,
            "refund_id": item.refund_id,
            "out_refund_no": item.out_refund_no,
            "verified": item.verified,
            "result": item.result,
            "payload_sha256": item.payload_sha256,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refund_allowed_actions_cover_manual_paths() {
        assert_eq!(
            refund_allowed_actions("unknown"),
            vec!["query_refund".to_owned()]
        );
        assert_eq!(
            refund_allowed_actions("failed"),
            vec!["retry_refund".to_owned()]
        );
        assert!(refund_allowed_actions("succeeded").is_empty());
    }
}
