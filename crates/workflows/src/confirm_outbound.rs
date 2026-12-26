//! 确认出库用例（M3-02，状态机 O8）。
//!
//! 一个事务里按固定顺序完成（AGENTS.md R3 锁序：订单 → 预留 → 库存行）：
//! 1. 锁订单行、校验 `pending_outbound`（`pending_print` 直接 409，U87）；
//! 2. 成本计划：锁库存行、按移动加权平均算逐行成本（不足 422 `STOCK_INSUFFICIENT`）；
//! 3. 取号（`CK` 出库单、`PS` 配送任务）→ 落出库单 + 配送任务 + 送货单回填；
//! 4. 扣库存/结转成本/释放锁定，写 `consume` 与 `sale_out` 两条流水；
//! 5. 订单条件更新 `pending_outbound → pending_assign` + 状态流水 + outbox。
//!
//! 幂等三段（R7）：请求级 `Idempotency-Key`（按身份隔离）＋ 单一销售出库单唯一索引
//! ＋ `outbound_items` 上的 `sale_out` 流水唯一索引。并发出库由订单行锁串行化：
//! 后到者要么命中幂等重放（同键），要么看到 `pending_assign` 返回 409（U110）。
//!
//! 本层不出现任何库存表名与 SQL（R1）——库存只经 `InventoryFacade`。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    ConsumedOutboundLine, IdempotencyOutcome, InventoryFacade, NewOutboxEvent, NewSaleOutbound,
    OutboundFacade, PlatformFacade, SaleOutboundLine, SessionView, TradeFacade,
};
use serde_json::{Value, json};
use tracing::warn;

use crate::order::{ensure_staff_scope, order_is_fully_refunded};

/// 幂等作用域（与契约 `outbound.confirm` 一致）。
pub const CONFIRM_OUTBOUND_SCOPE: &str = "outbound.confirm";
/// 出库单前缀（PRD §2.3）。
pub const OUTBOUND_PREFIX: &str = "CK";
/// 配送任务前缀（M3 新增五个前缀之一）。
pub const DELIVERY_TASK_PREFIX: &str = "PS";

/// 确认出库请求。
#[derive(Debug, Clone)]
pub struct ConfirmOutboundRequest {
    pub order_no: String,
    pub idempotency_key: String,
}

/// 确认出库结果（契约 `Outbound`）。
#[derive(Debug, Clone)]
pub struct ConfirmOutboundResult {
    pub replayed: bool,
    pub response: Value,
}

/// 确认出库用例。
#[derive(Clone)]
pub struct ConfirmOutboundWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    inventory: Arc<InventoryFacade>,
    outbounds: Arc<OutboundFacade>,
}

impl ConfirmOutboundWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        inventory: Arc<InventoryFacade>,
        outbounds: Arc<OutboundFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            inventory,
            outbounds,
        }
    }

    /// 执行确认出库。
    pub async fn execute(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmOutboundRequest,
        request_id: Option<&str>,
    ) -> Result<ConfirmOutboundResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate(request)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            let request_hash = quote_version_hash(&json!({"order_no": request.order_no}));
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    CONFIRM_OUTBOUND_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(ConfirmOutboundResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;

            // 授权：`outbound.confirm` + 仓库/归属/时间四维范围（R12）。
            ensure_staff_scope(
                session,
                "outbound.confirm",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            // M4-04 B2：已终态订单不得出库（U138）。
            if matches!(order.status.as_str(), "cancelled" | "closed") {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            // O8 前置：只有待出库可出库；待打印（未确认出纸）一律 409（U87）。
            // 放在退款守卫之前，保证非待出库状态返回真实可执行动作（评审 P2-1）。
            if order.status != "pending_outbound" {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }
            // R3（M4-09 定稿口径）：未出库订单发生**任何退款**（含全额）即禁止出库——
            // 已退数量不得随单发出，且本系统**不拆单**。命中返回 409 顶层
            // `current_status` + `allowed_actions=['refund-and-close']`（复评 P1-1：动作闭环，
            // 不再给无法收口的 `cancel`），由「退款并关单」动作
            // （`POST /orders/{order_no}/refund-and-close`）补退剩余金额并整单关闭。
            if order.refunded_cent > 0 || order_is_fully_refunded(&order) {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: vec!["refund-and-close".to_owned()],
                });
            }

            // 第一步：算成本并锁住库存行（不写数据）。
            let plan = self
                .inventory
                .plan_outbound(&mut *tx, order.order_id)
                .await?;

            // 第二步：取号并落单据（出库单 + 配送任务 + 送货单回填）。
            let outbound_no = self
                .platform
                .next_document_no(&mut *tx, OUTBOUND_PREFIX, business_date)
                .await?;
            let task_no = self
                .platform
                .next_document_no(&mut *tx, DELIVERY_TASK_PREFIX, business_date)
                .await?;
            let created = self
                .outbounds
                .create_sale_outbound(
                    &mut *tx,
                    &NewSaleOutbound {
                        order_id: order.order_id,
                        warehouse_id: plan.warehouse_id,
                        outbound_no,
                        task_no,
                        operator_user_id: session.session.user_id,
                        lines: plan
                            .lines
                            .iter()
                            .map(|line| SaleOutboundLine {
                                sku_id: line.sku_id,
                                qty: line.qty,
                                unit_cost: line.unit_cost,
                                amount: line.amount,
                            })
                            .collect(),
                    },
                )
                .await?;

            // 第三步：扣库存、结转成本、释放锁定，写两条流水。
            // 加锁顺序（R3）：必须按 `sku_id` 升序，且与出库明细顺序无关——
            // 两张订单共享同一组 sku 时，行序相反才不会交叉等待（40P01）。
            let mut consumed: Vec<ConsumedOutboundLine> = created
                .items
                .iter()
                .map(|item| ConsumedOutboundLine {
                    sku_id: item.sku_id,
                    qty: item.qty,
                    unit_cost: item.unit_cost,
                    amount: item.amount,
                    outbound_item_id: item.outbound_item_id,
                })
                .collect();
            consumed.sort_by_key(|line| line.sku_id.get());
            self.inventory
                .consume(&mut *tx, order.order_id, plan.warehouse_id, &consumed)
                .await?;

            // 第四步：订单条件更新（0 行说明状态被并发改动，必须显式失败）。
            let affected = self
                .trade
                .mark_outbound(
                    &mut *tx,
                    order.order_id,
                    Some(session.session.user_id),
                    request_id,
                )
                .await?;
            if affected != 1 {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }

            let dedupe_key = format!("outbound.confirmed:{}", created.outbound_no);
            self.platform
                .enqueue_event(
                    &mut *tx,
                    NewOutboxEvent {
                        event_type: "outbound.confirmed",
                        aggregate_type: "outbound",
                        aggregate_id: created.outbound_id,
                        payload: json!({
                            "outbound_no": created.outbound_no,
                            "order_id": order.order_id.get(),
                            "order_no": order.order_no,
                            "customer_id": order.customer_id.get(),
                            "warehouse_id": created.warehouse_id.get(),
                            "total_cost": created.total_cost.to_string(),
                        }),
                        dedupe_key: Some(&dedupe_key),
                    },
                )
                .await?;

            let response = json!({
                "outbound_no": created.outbound_no,
                "order_no": order.order_no,
                "kind": "sale",
                "warehouse_id": created.warehouse_id.get(),
                "total_cost": created.total_cost.to_string(),
                "confirmed_at": created.confirmed_at,
                "items": created.items.iter().map(|item| json!({
                    "sku_id": item.sku_id.get(),
                    "qty": item.qty,
                    "unit_cost": item.unit_cost.to_string(),
                    "amount": item.amount.to_string(),
                })).collect::<Vec<_>>(),
            });

            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    CONFIRM_OUTBOUND_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;

            Ok(ConfirmOutboundResult {
                replayed: false,
                response,
            })
        }
        .await;

        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "确认出库失败后回滚也失败");
                }
                Err(err)
            }
        }
    }
}

fn validate(request: &ConfirmOutboundRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.order_no.trim().is_empty() {
        errors.push(FieldError::new("order_no", "订单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "确认出库必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}
