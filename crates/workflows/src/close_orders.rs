//! 超时关单用例（M2-10）。
//!
//! 规则（O6 / C06）：`pay_deadline_at <= now()` 的待付款订单关闭，
//! 同事务释放预留与券；**先核实支付**——已到账不关单，走 O4。
//!
//! 并发（U09）：关单只锁订单行、读支付单不加锁；回调先锁支付单再锁订单。
//! 两者锁序不构成环，最终只能是「已入账」或「已关闭」之一。
//!
//! 幂等（U66）：`close_order` 是条件更新，重复执行第二次 0 行直接跳过，
//! 预留与券不会二次释放（释放本身也按 `status='active'/'occupied'` 收敛）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, TransactionHandle};
use b2b_modules::{
    AuditEntry, CouponFacade, DeliveryFacade, DocumentFacade, InventoryFacade, PaymentFacade,
    PlatformFacade, TradeFacade,
};
use serde_json::json;
use tracing::warn;

/// 一次关单扫描的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CloseReport {
    /// 扫描到的到期订单数。
    pub scanned: usize,
    /// 本次真正关闭的订单数。
    pub closed: usize,
    /// 已被别处推进/未到期/未到扫描时的订单数。
    pub skipped: usize,
    /// 已到账但被扫到的订单数（不关单，留待财务核对）。
    pub anomalies: usize,
}

/// 关单理由（落 `orders.closed_reason`，前端按此标注）。
pub const CLOSE_REASON_TIMEOUT: &str = "pay_timeout";

/// 超时关单审计动作（`audit_logs.action`）。
pub const CLOSE_AUDIT_ACTION: &str = "order.timeout_closed";

/// 关单用例。
#[derive(Clone)]
pub struct CloseOrdersWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    trade: Arc<TradeFacade>,
    coupons: Arc<CouponFacade>,
    inventory: Arc<InventoryFacade>,
    payment: Arc<PaymentFacade>,
    documents: Arc<DocumentFacade>,
    delivery: Arc<DeliveryFacade>,
    platform: Arc<PlatformFacade>,
}

impl CloseOrdersWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        trade: Arc<TradeFacade>,
        coupons: Arc<CouponFacade>,
        inventory: Arc<InventoryFacade>,
        payment: Arc<PaymentFacade>,
        documents: Arc<DocumentFacade>,
        delivery: Arc<DeliveryFacade>,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            trade,
            coupons,
            inventory,
            payment,
            documents,
            delivery,
            platform,
        }
    }

    /// 扫描并关闭一批到期订单（每单一个事务，避免长事务与跨单锁）。
    pub async fn run_once(
        &self,
        batch: i64,
        request_id: Option<&str>,
    ) -> Result<CloseReport, AppError> {
        let now = self.clock.now();
        let mut report = CloseReport::default();

        // 扫描单独一个短事务：只读，不锁行。
        let mut tx = self.uow.begin().await?;
        let due = self.trade.due_payment_order_ids(&mut *tx, now, batch).await;
        tx.commit().await?;
        let due = due?;
        report.scanned = due.len();

        for order_id in due {
            let mut tx = self.uow.begin().await?;
            let result = self.close_one(&mut *tx, order_id, now, request_id).await;
            match result {
                Ok(Some(true)) => {
                    tx.commit().await?;
                    report.closed += 1;
                }
                Ok(Some(false)) => {
                    tx.commit().await?;
                    report.anomalies += 1;
                }
                Ok(None) => {
                    tx.commit().await?;
                    report.skipped += 1;
                }
                Err(err) => {
                    if let Err(rollback_err) = tx.rollback().await {
                        warn!(error = %rollback_err, order_id = order_id.get(), "关单失败后回滚也失败");
                    }
                    return Err(err);
                }
            }
        }
        Ok(report)
    }

    /// 关闭单笔订单：`Some(true)` 已关闭，`Some(false)` 已到账（异常），`None` 跳过。
    async fn close_one(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: b2b_core::OrderId,
        now: chrono::DateTime<chrono::Utc>,
        request_id: Option<&str>,
    ) -> Result<Option<bool>, AppError> {
        let Some(order) = self.trade.lock_order_by_id(tx, order_id).await? else {
            return Ok(None);
        };
        if order.status != "pending_payment" {
            return Ok(None);
        }
        if order.pay_deadline_at.is_none_or(|deadline| deadline > now) {
            return Ok(None);
        }
        // 先核实支付：已到账不能关单（走 O4），留给异常清单核对。
        if self.payment.has_succeeded(tx, order_id).await? {
            return Ok(Some(false));
        }

        // 锁序：订单已锁 → 券实例（id 升序）→ 预留行 → 库存行（sku 升序）。
        self.coupons.release(tx, order_id, now).await?;
        self.inventory.release(tx, order_id).await?;
        let affected = self
            .trade
            .close_order(tx, order_id, CLOSE_REASON_TIMEOUT, request_id)
            .await?;
        if affected == 1 {
            // 纸单作废（M3-04 / 评审 B）：超时关单与取消共用同一作废链。
            // 关单当前只处理 `pending_payment`（尚无纸单），故为幂等空操作；
            // 待打印/出库后关单入口属 M3-09，接入时复用本链。
            self.documents
                .void_note_for_order(tx, &order.order_no, CLOSE_REASON_TIMEOUT)
                .await?;
            // 配送任务作废（M3-05 / D8）：同一关单事务内作废非终态任务（当前为空操作）。
            self.delivery
                .cancel_for_order(tx, &order.order_no, CLOSE_REASON_TIMEOUT)
                .await?;
            // 批次关单审计：每关一单写一条，和订单状态迁移同事务（R4 只追加）。
            let mut audit = AuditEntry::ok(CLOSE_AUDIT_ACTION, "order", Some(order_id.get()));
            audit.actor_identity = Some("system:close_orders".to_owned());
            audit.before_data = Some(json!({"status": "pending_payment"}));
            audit.after_data = Some(json!({
                "status": "closed",
                "closed_reason": CLOSE_REASON_TIMEOUT,
            }));
            audit.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(tx, &audit).await?;
        }
        Ok(if affected == 1 { Some(true) } else { None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_starts_empty() {
        let report = CloseReport::default();
        assert_eq!(
            report,
            CloseReport {
                scanned: 0,
                closed: 0,
                skipped: 0,
                anomalies: 0
            }
        );
        assert_eq!(CLOSE_REASON_TIMEOUT, "pay_timeout");
        assert_eq!(CLOSE_AUDIT_ACTION, "order.timeout_closed");
    }
}
