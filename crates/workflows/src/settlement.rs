//! 结算与对账用例（M4-06，U155–U160 / U162 / U158 / U159）。
//!
//! - 提成结算（`JS`）与配送费结算（`JZ`）两项独立授权（D-M4-17 / T-06）：只授其一不得
//!   查看或操作另一项；恒等式 `closing = accrual − reversal + adjustment − paid`；
//! - 结算三态 `draft → confirmed → paid` 一律条件更新，0 行即 409（平铺 `current_status` +
//!   `allowed_actions`）；同期重复生成返回 409 `SETTLEMENT_PERIOD_OVERLAP`；
//! - 退货退款冲减：未结算的行在生成时重算（计提扣未结算冲减），已结算的行追加负向
//!   `refund_reversal` 明细，不覆盖已付记录（U156）；
//! - 配送费按签收任务的独立收益快照 `courier_fee_cent` 计提（未配置 null 不计提，已取消 0），退货不冲配送费（U157 / C18）；
//! - 对账只读：客户净付款走 `v_customer_settlement`，配送员代收走 `cash_collections`；
//! - 导出是独立授权项 `export.execute`（T-07），未授权 403 且不生成文件；
//! - 锁序（AGENTS.md R3）：结算对象行（`identities` / `couriers` `FOR UPDATE`）→ 取号 →
//!   结算单（INSERT / `FOR UPDATE`）→ 结算明细。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::{
    AuditEntry, AuditResult, CashLedgerFacade, FinanceLiteFacade, IdempotencyOutcome,
    LedgerCoverage, NewSettlement, NewSettlementItem, PendingAmountTriple,
    PendingCommissionAccrual, PendingCommissionReversal, PlatformFacade, ReconciliationFilter,
    SessionView, SettlementFacade, SettlementItemFilter, SettlementListFilter,
    commission_item_json, commission_settlement_json, courier_reconciliation_json,
    customer_reconciliation_json, delivery_fee_item_json, delivery_fee_settlement_json,
    ledger_coverage_json, settlement_allowed_actions,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

use crate::csv::csv_text;
use tracing::warn;

use crate::collection::{ensure_finance_permission, finance_scope_of, normalize_page, parse_date};

/// 提成结算（JS）。
pub const COMMISSION_PREFIX: &str = "JS";
/// 配送费结算（JZ）。
pub const DELIVERY_FEE_PREFIX: &str = "JZ";
/// 对账授权项。
pub const RECONCILE_PERMISSION: &str = "finance.reconcile";
/// 导出授权项（T-07 独立授权）。
pub const EXPORT_PERMISSION: &str = "export.execute";

/// 结算种类（两项授权严格分离）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Commission,
    DeliveryFee,
}

impl Kind {
    pub(crate) fn permission(self) -> &'static str {
        match self {
            Self::Commission => "commission.settle",
            Self::DeliveryFee => "delivery_fee.settle",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Commission => COMMISSION_PREFIX,
            Self::DeliveryFee => DELIVERY_FEE_PREFIX,
        }
    }

    fn settle_scope(self) -> &'static str {
        self.permission()
    }

    fn confirm_scope(self) -> &'static str {
        match self {
            Self::Commission => "commission.confirm",
            Self::DeliveryFee => "delivery_fee.confirm",
        }
    }

    pub(crate) fn pay_scope(self) -> &'static str {
        match self {
            Self::Commission => "commission.pay",
            Self::DeliveryFee => "delivery_fee.pay",
        }
    }

    fn void_scope(self) -> &'static str {
        match self {
            Self::Commission => "commission.void",
            Self::DeliveryFee => "delivery_fee.void",
        }
    }

    pub(crate) fn object_type(self) -> &'static str {
        match self {
            Self::Commission => "commission_settlement",
            Self::DeliveryFee => "delivery_fee_settlement",
        }
    }
}

/// 生成时一次性取到的候选明细（避免二次查询导致口径漂移）。
enum PendingItems {
    Commission {
        accruals: Vec<PendingCommissionAccrual>,
        reversals: Vec<PendingCommissionReversal>,
    },
    DeliveryFee(Vec<PendingAmountTriple>),
}

/// 业务日区间对应的 UTC 半开区间。
type PeriodRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// 作废草稿前锁内读到的结算单事实（两种结算单同构）。
struct VoidTarget {
    settlement_id: i64,
    subject_id: i64,
    period_start: NaiveDate,
    period_end: NaiveDate,
    status: String,
    accrual_cent: i64,
    reversal_cent: i64,
    items: usize,
}

/// 明细列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListSettlementItemsRequest {
    pub subject_id: Option<i64>,
    pub period_start: Option<String>,
    pub period_end: Option<String>,
    pub only_unsettled: bool,
    pub page: i64,
    pub page_size: i64,
}

/// 生成结算单请求。
#[derive(Debug, Clone)]
pub struct CreateSettlementRequest {
    pub subject_id: i64,
    pub period_start: String,
    pub period_end: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 结算单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListSettlementsRequest {
    pub subject_id: Option<i64>,
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 确认结算单请求。
#[derive(Debug, Clone)]
pub struct ConfirmSettlementRequest {
    pub settlement_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 登记付款请求（M4-09 G2：方式 / 账户 / 凭证 / 备注入账，可多次部分付款）。
#[derive(Debug, Clone)]
pub struct PaySettlementRequest {
    pub settlement_no: String,
    pub amount_cent: Option<i64>,
    pub method: String,
    pub account: String,
    pub voucher_file_id: Option<i64>,
    pub note: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 作废草稿结算单请求（仅 `draft` 可作废，作废后该期间可重新生成）。
#[derive(Debug, Clone)]
pub struct VoidSettlementRequest {
    pub settlement_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 对账列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListReconciliationRequest {
    pub subject_id: Option<i64>,
    pub period_start: Option<String>,
    pub period_end: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 幂等结果。
#[derive(Debug, Clone)]
pub struct SettlementResult {
    pub replayed: bool,
    pub response: Value,
}

/// 结算与对账用例。
#[derive(Clone)]
pub struct SettlementWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    settlements: Arc<SettlementFacade>,
    /// 付款凭证文件校验（存在性 + 上传人）。
    finance: Arc<FinanceLiteFacade>,
    /// M4-09 G1/G3：台账覆盖起点（对账响应说明）+ 结算付款台账。
    ledger: Arc<CashLedgerFacade>,
}

impl SettlementWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        settlements: Arc<SettlementFacade>,
        finance: Arc<FinanceLiteFacade>,
        ledger: Arc<CashLedgerFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            settlements,
            finance,
            ledger,
        }
    }

    // ---------------------------------------------------------------- 明细

    pub async fn list_commission_items(
        &self,
        session: Option<&SessionView>,
        request: &ListSettlementItemsRequest,
    ) -> Result<Value, AppError> {
        self.items(Kind::Commission, session, request).await
    }

    pub async fn list_delivery_fee_items(
        &self,
        session: Option<&SessionView>,
        request: &ListSettlementItemsRequest,
    ) -> Result<Value, AppError> {
        self.items(Kind::DeliveryFee, session, request).await
    }

    async fn items(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &ListSettlementItemsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (signed_from, signed_to) = self.period_range(
            parse_date(request.period_start.as_deref(), "period_start")?,
            parse_date(request.period_end.as_deref(), "period_end")?,
        )?;
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = SettlementItemFilter {
            subject_id: request.subject_id,
            signed_from,
            signed_to,
            only_unsettled: request.only_unsettled,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_after: scope.months_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            match kind {
                Kind::Commission => {
                    let (items, total) = self
                        .settlements
                        .list_commission_items(&mut *tx, &filter)
                        .await?;
                    Ok(page_response(
                        items.iter().map(commission_item_json).collect(),
                        page,
                        page_size,
                        total,
                    ))
                }
                Kind::DeliveryFee => {
                    let (items, total) = self
                        .settlements
                        .list_delivery_fee_items(&mut *tx, &filter)
                        .await?;
                    Ok(page_response(
                        items.iter().map(delivery_fee_item_json).collect(),
                        page,
                        page_size,
                        total,
                    ))
                }
            }
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 生成

    pub async fn create_commission_settlement(
        &self,
        session: Option<&SessionView>,
        request: &CreateSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.create(Kind::Commission, session, request).await
    }

    pub async fn create_delivery_fee_settlement(
        &self,
        session: Option<&SessionView>,
        request: &CreateSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.create(Kind::DeliveryFee, session, request).await
    }

    async fn create(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &CreateSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        validate_idempotency_key(&request.idempotency_key)?;
        if request.subject_id <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "subject_id",
                "结算对象 id 必须为正数",
            )]));
        }
        let period_start = parse_date(Some(request.period_start.as_str()), "period_start")?
            .ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("period_start", "期间开始日期必填")])
            })?;
        let period_end =
            parse_date(Some(request.period_end.as_str()), "period_end")?.ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("period_end", "期间结束日期必填")])
            })?;
        if period_start > period_end {
            return Err(AppError::Validation(vec![FieldError::new(
                "period_end",
                "期间结束日期不得早于开始日期",
            )]));
        }
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let (signed_from, signed_to) = self.period_range(Some(period_start), Some(period_end))?;
        let signed_from =
            signed_from.ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?;
        let signed_to = signed_to.ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?;
        self.ensure_subject_scope(session, kind, request.subject_id, period_end, now)?;
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Err(AppError::NotFound);
        }
        let hash = quote_version_hash(&json!({
            "kind": kind.prefix(),
            "subject_id": request.subject_id,
            "period_start": period_start.format("%Y-%m-%d").to_string(),
            "period_end": period_end.format("%Y-%m-%d").to_string(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    kind.settle_scope(),
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(SettlementResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            // 结算对象行锁：同一对象的并发生成在此排队。
            let exists = match kind {
                Kind::Commission => {
                    self.settlements
                        .lock_commission_subject(&mut *tx, request.subject_id)
                        .await?
                }
                Kind::DeliveryFee => {
                    self.settlements
                        .lock_delivery_fee_subject(&mut *tx, request.subject_id)
                        .await?
                }
            };
            if !exists {
                return Err(AppError::NotFound);
            }
            let overlap = match kind {
                Kind::Commission => {
                    self.settlements
                        .has_overlapping_commission(
                            &mut *tx,
                            request.subject_id,
                            period_start,
                            period_end,
                        )
                        .await?
                }
                Kind::DeliveryFee => {
                    self.settlements
                        .has_overlapping_delivery_fee(
                            &mut *tx,
                            request.subject_id,
                            period_start,
                            period_end,
                        )
                        .await?
                }
            };
            if overlap {
                return Err(AppError::SettlementPeriodOverlap {
                    current_status: "draft".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }

            // 先取候选并算合计，再落结算单，最后逐条落明细（候选只取一次，避免口径漂移）。
            // B-NEW-1（裁决）：create 与 confirm/pay/void 同口径——候选集合必须全部落在允许
            // 仓库/归属范围内才允许落单；期间内存在任何范围外待结算候选时一律 404，不取号、
            // 不落单、不占订单行、不占期间，避免草稿/确认后阻塞其他范围同期间结算。
            let (accrual_cent, reversal_cent, pending) = match kind {
                Kind::Commission => {
                    let all_accruals = self
                        .settlements
                        .pending_commission_accruals(
                            &mut *tx,
                            request.subject_id,
                            signed_from,
                            signed_to,
                            None,
                        )
                        .await?;
                    let all_reversals = self
                        .settlements
                        .pending_commission_reversals(&mut *tx, request.subject_id, None)
                        .await?;
                    let (accruals, reversals) = if scope.warehouse_ids.is_some() {
                        let accruals = self
                            .settlements
                            .pending_commission_accruals(
                                &mut *tx,
                                request.subject_id,
                                signed_from,
                                signed_to,
                                scope.warehouse_ids.as_deref(),
                            )
                            .await?;
                        let reversals = self
                            .settlements
                            .pending_commission_reversals(
                                &mut *tx,
                                request.subject_id,
                                scope.warehouse_ids.as_deref(),
                            )
                            .await?;
                        if accruals.len() != all_accruals.len()
                            || reversals.len() != all_reversals.len()
                        {
                            return Err(AppError::NotFound);
                        }
                        (accruals, reversals)
                    } else {
                        (all_accruals, all_reversals)
                    };
                    if scope.warehouse_ids.is_some() && accruals.is_empty() && reversals.is_empty()
                    {
                        return Err(AppError::NotFound);
                    }
                    let accrual_sum: i64 = accruals.iter().map(|(_, net, _)| (*net).max(0)).sum();
                    let reversal_sum: i64 = reversals.iter().map(|(_, _, cent, _)| *cent).sum();
                    (
                        accrual_sum,
                        reversal_sum,
                        PendingItems::Commission {
                            accruals,
                            reversals,
                        },
                    )
                }
                Kind::DeliveryFee => {
                    let all_accruals = self
                        .settlements
                        .pending_delivery_fee_accruals(
                            &mut *tx,
                            request.subject_id,
                            signed_from,
                            signed_to,
                            None,
                            None,
                        )
                        .await?;
                    let accruals =
                        if scope.warehouse_ids.is_some() || scope.owner_salesperson.is_some() {
                            let accruals = self
                                .settlements
                                .pending_delivery_fee_accruals(
                                    &mut *tx,
                                    request.subject_id,
                                    signed_from,
                                    signed_to,
                                    scope.warehouse_ids.as_deref(),
                                    scope.owner_salesperson,
                                )
                                .await?;
                            if accruals.len() != all_accruals.len() {
                                return Err(AppError::NotFound);
                            }
                            accruals
                        } else {
                            all_accruals
                        };
                    if (scope.warehouse_ids.is_some() || scope.owner_salesperson.is_some())
                        && accruals.is_empty()
                    {
                        return Err(AppError::NotFound);
                    }
                    let accrual_sum: i64 = accruals.iter().map(|(_, cent, _)| *cent).sum();
                    (accrual_sum, 0, PendingItems::DeliveryFee(accruals))
                }
            };
            if accrual_cent == 0 && reversal_cent == 0 {
                return Err(AppError::Validation(vec![FieldError::new(
                    "period",
                    "期间内没有可结算明细",
                )]));
            }
            let settlement_no = self
                .platform
                .next_document_no(&mut *tx, kind.prefix(), business_date)
                .await?
                .as_str()
                .to_owned();
            let settlement_id = match kind {
                Kind::Commission => {
                    self.settlements
                        .insert_commission_settlement(
                            &mut *tx,
                            &NewSettlement {
                                settlement_no: &settlement_no,
                                subject_id: request.subject_id,
                                period_start,
                                period_end,
                                accrual_cent,
                                reversal_cent,
                                created_by: Some(session.session.user_id.get()),
                            },
                        )
                        .await?
                }
                Kind::DeliveryFee => {
                    self.settlements
                        .insert_delivery_fee_settlement(
                            &mut *tx,
                            &NewSettlement {
                                settlement_no: &settlement_no,
                                subject_id: request.subject_id,
                                period_start,
                                period_end,
                                accrual_cent,
                                reversal_cent,
                                created_by: Some(session.session.user_id.get()),
                            },
                        )
                        .await?
                }
            };
            match pending {
                PendingItems::Commission {
                    accruals,
                    reversals,
                } => {
                    for (order_item_id, net_cent, order_no) in accruals {
                        if net_cent <= 0 {
                            continue;
                        }
                        let note = format!("订单 {order_no} 计提");
                        self.settlements
                            .insert_commission_item(
                                &mut *tx,
                                settlement_id,
                                &NewSettlementItem {
                                    kind: "accrual",
                                    amount_cent: net_cent,
                                    source_type: "order",
                                    source_id: Some(order_item_id),
                                    note: &note,
                                    order_item_id: Some(order_item_id),
                                    task_id: None,
                                    qty_received_base: None,
                                },
                            )
                            .await?;
                    }
                    for (after_sale_item_id, order_item_id, reversal, origin_no) in reversals {
                        let note = if origin_no.is_empty() {
                            format!("售后冲减（行 {order_item_id}）")
                        } else {
                            format!("售后冲减（行 {order_item_id}，原结算单 {origin_no}）")
                        };
                        self.settlements
                            .insert_commission_item(
                                &mut *tx,
                                settlement_id,
                                &NewSettlementItem {
                                    kind: "refund_reversal",
                                    amount_cent: -reversal,
                                    source_type: "after_sale",
                                    source_id: Some(after_sale_item_id),
                                    note: &note,
                                    order_item_id: Some(order_item_id),
                                    task_id: None,
                                    qty_received_base: None,
                                },
                            )
                            .await?;
                    }
                }
                PendingItems::DeliveryFee(accruals) => {
                    for (task_id, fee_cent, qty_received_base) in accruals {
                        let note = format!("任务 {task_id} 配送费计提");
                        self.settlements
                            .insert_delivery_fee_item(
                                &mut *tx,
                                settlement_id,
                                &NewSettlementItem {
                                    kind: "accrual",
                                    amount_cent: fee_cent,
                                    source_type: "delivery_task",
                                    source_id: Some(task_id),
                                    note: &note,
                                    order_item_id: None,
                                    task_id: Some(task_id),
                                    qty_received_base: Some(qty_received_base),
                                },
                            )
                            .await?;
                    }
                }
            }
            let response = match kind {
                Kind::Commission => {
                    let record = self
                        .settlements
                        .find_commission_by_no_scoped(
                            &mut *tx,
                            &settlement_no,
                            scope.warehouse_ids.as_deref(),
                        )
                        .await?
                        .ok_or_else(|| AppError::Internal("结算单落库后读不到".to_owned()))?;
                    commission_settlement_json(&record)
                }
                Kind::DeliveryFee => {
                    let record = self
                        .settlements
                        .find_delivery_fee_by_no_scoped(
                            &mut *tx,
                            &settlement_no,
                            scope.warehouse_ids.as_deref(),
                            scope.owner_salesperson,
                        )
                        .await?
                        .ok_or_else(|| AppError::Internal("结算单落库后读不到".to_owned()))?;
                    delivery_fee_settlement_json(&record)
                }
            };
            self.append_audit(
                &mut *tx,
                session,
                "settlement.created",
                kind.object_type(),
                Some(settlement_id),
                json!({
                    "settlement_no": settlement_no,
                    "subject_id": request.subject_id,
                    "accrual_cent": accrual_cent,
                    "reversal_cent": reversal_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    kind.settle_scope(),
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(SettlementResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 列表/详情

    pub async fn list_commission_settlements(
        &self,
        session: Option<&SessionView>,
        request: &ListSettlementsRequest,
    ) -> Result<Value, AppError> {
        self.list(Kind::Commission, session, request).await
    }

    pub async fn list_delivery_fee_settlements(
        &self,
        session: Option<&SessionView>,
        request: &ListSettlementsRequest,
    ) -> Result<Value, AppError> {
        self.list(Kind::DeliveryFee, session, request).await
    }

    async fn list(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &ListSettlementsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_status(request.status.as_deref())?;
        // 四维数据范围（评审 B2）：空仓库集合 fail-closed 返回空页。
        let now = self.clock.now();
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = SettlementListFilter {
            subject_id: request.subject_id,
            status: request.status.clone(),
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_after_date: scope
                .months_after
                .map(|after| self.shop_tz.business_date(after)),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            match kind {
                Kind::Commission => {
                    let (items, total) = self
                        .settlements
                        .list_commission_settlements(&mut *tx, &filter)
                        .await?;
                    Ok(page_response(
                        items.iter().map(commission_settlement_json).collect(),
                        page,
                        page_size,
                        total,
                    ))
                }
                Kind::DeliveryFee => {
                    let (items, total) = self
                        .settlements
                        .list_delivery_fee_settlements(&mut *tx, &filter)
                        .await?;
                    Ok(page_response(
                        items.iter().map(delivery_fee_settlement_json).collect(),
                        page,
                        page_size,
                        total,
                    ))
                }
            }
        }
        .await;
        finish(tx, result).await
    }

    pub async fn commission_detail(
        &self,
        session: Option<&SessionView>,
        settlement_no: &str,
    ) -> Result<Value, AppError> {
        self.detail(Kind::Commission, session, settlement_no).await
    }

    pub async fn delivery_fee_detail(
        &self,
        session: Option<&SessionView>,
        settlement_no: &str,
    ) -> Result<Value, AppError> {
        self.detail(Kind::DeliveryFee, session, settlement_no).await
    }

    async fn detail(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        settlement_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        if settlement_no.trim().is_empty() {
            return Err(AppError::NotFound);
        }
        let now = self.clock.now();
        // 四维仓库范围裁剪（安全存量 P0）：详情与列表同口径按允许仓库过滤明细并重算金额合计；
        // 与允许仓库无交集返回 404（不泄露跨仓结算单存在性），空仓库集合同样无交集 → 404。
        // 配送费归属维度统一取客户当前归属 `customers.salesperson_id`（与列表 EXISTS/明细过滤同谓词）。
        let scope = finance_scope_of(session, now)?;
        let warehouse_ids = scope.warehouse_ids;
        let owner_salesperson = scope.owner_salesperson;
        let mut tx = self.uow.begin().await?;
        let result = async {
            match kind {
                Kind::Commission => {
                    let record = self
                        .settlements
                        .find_commission_by_no_scoped(
                            &mut *tx,
                            settlement_no,
                            warehouse_ids.as_deref(),
                        )
                        .await?
                        .ok_or(AppError::NotFound)?;
                    self.ensure_subject_scope(
                        session,
                        kind,
                        record.salesperson_id.get(),
                        record.period_end,
                        now,
                    )?;
                    Ok(commission_settlement_json(&record))
                }
                Kind::DeliveryFee => {
                    let record = self
                        .settlements
                        .find_delivery_fee_by_no_scoped(
                            &mut *tx,
                            settlement_no,
                            warehouse_ids.as_deref(),
                            owner_salesperson,
                        )
                        .await?
                        .ok_or(AppError::NotFound)?;
                    self.ensure_subject_scope(
                        session,
                        kind,
                        record.courier_id,
                        record.period_end,
                        now,
                    )?;
                    Ok(delivery_fee_settlement_json(&record))
                }
            }
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 确认/付款

    pub async fn confirm_commission(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.confirm(Kind::Commission, session, request).await
    }

    pub async fn confirm_delivery_fee(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.confirm(Kind::DeliveryFee, session, request).await
    }

    async fn confirm(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &ConfirmSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        validate_idempotency_key(&request.idempotency_key)?;
        let now = self.clock.now();
        let scope = finance_scope_of(session, now)?;
        // 空仓库范围 fail-closed：与详情同源按 404 拒绝，不写状态。
        if scope.empty_warehouses {
            return Err(AppError::NotFound);
        }
        let hash = quote_version_hash(&json!({
            "settlement_no": request.settlement_no,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    kind.confirm_scope(),
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(SettlementResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let (settlement_id, subject_id, period_end, status, item_count) = match kind {
                Kind::Commission => {
                    let record = self
                        .settlements
                        .lock_commission_by_no(&mut *tx, &request.settlement_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    (
                        record.settlement_id,
                        record.salesperson_id.get(),
                        record.period_end,
                        record.status,
                        record.items.len(),
                    )
                }
                Kind::DeliveryFee => {
                    let record = self
                        .settlements
                        .lock_delivery_fee_by_no(&mut *tx, &request.settlement_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    (
                        record.settlement_id,
                        record.courier_id,
                        record.period_end,
                        record.status,
                        record.items.len(),
                    )
                }
            };
            // R-1（裁决）：写路径取更严口径——结算单全部明细都落在允许范围内才允许写；
            // 空范围或跨仓混合单据一律 404，不改状态、不写资金、不占订单行。
            match kind {
                Kind::Commission => {
                    if scope.warehouse_ids.is_some() {
                        let scoped = self
                            .settlements
                            .find_commission_by_no_scoped(
                                &mut *tx,
                                &request.settlement_no,
                                scope.warehouse_ids.as_deref(),
                            )
                            .await?;
                        if !matches!(scoped, Some(record) if record.items.len() == item_count) {
                            return Err(AppError::NotFound);
                        }
                    }
                }
                Kind::DeliveryFee => {
                    if scope.warehouse_ids.is_some() || scope.owner_salesperson.is_some() {
                        let scoped = self
                            .settlements
                            .find_delivery_fee_by_no_scoped(
                                &mut *tx,
                                &request.settlement_no,
                                scope.warehouse_ids.as_deref(),
                                scope.owner_salesperson,
                            )
                            .await?;
                        if !matches!(scoped, Some(record) if record.items.len() == item_count) {
                            return Err(AppError::NotFound);
                        }
                    }
                }
            }
            self.ensure_subject_scope(session, kind, subject_id, period_end, now)?;
            if status != "draft" {
                let allowed_actions = settlement_allowed_actions(&status);
                return Err(AppError::StateConflict {
                    current_status: status,
                    allowed_actions,
                });
            }
            let updated = match kind {
                Kind::Commission => {
                    self.settlements
                        .mark_commission_confirmed(
                            &mut *tx,
                            settlement_id,
                            session.session.user_id.get(),
                            now,
                        )
                        .await?
                }
                Kind::DeliveryFee => {
                    self.settlements
                        .mark_delivery_fee_confirmed(
                            &mut *tx,
                            settlement_id,
                            session.session.user_id.get(),
                            now,
                        )
                        .await?
                }
            };
            if !updated {
                return Err(AppError::StateConflict {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: vec!["pay_settlement".to_owned()],
                });
            }
            let response = match kind {
                Kind::Commission => {
                    let record = self
                        .settlements
                        .find_commission_by_no_scoped(
                            &mut *tx,
                            &request.settlement_no,
                            scope.warehouse_ids.as_deref(),
                        )
                        .await?
                        .ok_or(AppError::NotFound)?;
                    if record.items.len() != item_count {
                        return Err(AppError::NotFound);
                    }
                    commission_settlement_json(&record)
                }
                Kind::DeliveryFee => {
                    let record = self
                        .settlements
                        .find_delivery_fee_by_no_scoped(
                            &mut *tx,
                            &request.settlement_no,
                            scope.warehouse_ids.as_deref(),
                            scope.owner_salesperson,
                        )
                        .await?
                        .ok_or(AppError::NotFound)?;
                    if record.items.len() != item_count {
                        return Err(AppError::NotFound);
                    }
                    delivery_fee_settlement_json(&record)
                }
            };
            self.append_audit(
                &mut *tx,
                session,
                "settlement.confirmed",
                kind.object_type(),
                Some(settlement_id),
                json!({"settlement_no": request.settlement_no}),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    kind.confirm_scope(),
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(SettlementResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn pay_commission(
        &self,
        session: Option<&SessionView>,
        request: &PaySettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.pay(Kind::Commission, session, request).await
    }

    pub async fn pay_delivery_fee(
        &self,
        session: Option<&SessionView>,
        request: &PaySettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.pay(Kind::DeliveryFee, session, request).await
    }

    async fn pay(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &PaySettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        validate_idempotency_key(&request.idempotency_key)?;
        let now = self.clock.now();
        // G4（M4-07 评审 P1-1 同类）：结算付款是外部已发生的资金动作，
        // 统一在 `funds.rs` 的资金事务（`begin_funds()`）里写，普通事务写不了钱。
        let (replayed, response) = crate::funds::pay_settlement(
            self.uow.as_ref(),
            crate::funds::SettlementFundsDeps {
                settlements: self.settlements.as_ref(),
                platform: self.platform.as_ref(),
                finance: self.finance.as_ref(),
                ledger: self.ledger.as_ref(),
                shop_tz: self.shop_tz,
            },
            session,
            kind,
            &request.settlement_no,
            request.amount_cent,
            &request.method,
            &request.account,
            request.voucher_file_id,
            &request.note,
            &request.idempotency_key,
            now,
            request.request_id.as_deref(),
        )
        .await?;
        Ok(SettlementResult { replayed, response })
    }

    // ---------------------------------------------------------------- 作废草稿

    pub async fn void_commission(
        &self,
        session: Option<&SessionView>,
        request: &VoidSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.void(Kind::Commission, session, request).await
    }

    pub async fn void_delivery_fee(
        &self,
        session: Option<&SessionView>,
        request: &VoidSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        self.void(Kind::DeliveryFee, session, request).await
    }

    /// 作废草稿结算单（评审 P2-2）：仅 `draft` 可作废，条件删除后释放该 `(对象, 期间)`，
    /// 该期间可重新生成；`confirmed` / `paid` 一律 409。
    async fn void(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &VoidSettlementRequest,
    ) -> Result<SettlementResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, kind.permission())?;
        validate_idempotency_key(&request.idempotency_key)?;
        let now = self.clock.now();
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Err(AppError::NotFound);
        }
        let hash = quote_version_hash(&json!({
            "settlement_no": request.settlement_no,
            "action": "void",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    kind.void_scope(),
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(SettlementResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let target = match kind {
                Kind::Commission => {
                    let record = self
                        .settlements
                        .lock_commission_by_no(&mut *tx, &request.settlement_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    VoidTarget {
                        settlement_id: record.settlement_id,
                        subject_id: record.salesperson_id.get(),
                        period_start: record.period_start,
                        period_end: record.period_end,
                        status: record.status,
                        accrual_cent: record.accrual_cent,
                        reversal_cent: record.reversal_cent,
                        items: record.items.len(),
                    }
                }
                Kind::DeliveryFee => {
                    let record = self
                        .settlements
                        .lock_delivery_fee_by_no(&mut *tx, &request.settlement_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    VoidTarget {
                        settlement_id: record.settlement_id,
                        subject_id: record.courier_id,
                        period_start: record.period_start,
                        period_end: record.period_end,
                        status: record.status,
                        accrual_cent: record.accrual_cent,
                        reversal_cent: record.reversal_cent,
                        items: record.items.len(),
                    }
                }
            };
            // R-1（裁决）：写路径要求结算单全部明细都落在允许范围内；跨仓混合/空范围一律 404。
            // 作废是物理删除、删后无行可回读：先锁住明细涉及的客户行并做 items.len()==item_count
            // 同源复核，防止复核后并发改客户归属造成部分可见仍提交。
            match kind {
                Kind::Commission => {
                    self.settlements
                        .lock_commission_item_customers(&mut *tx, &request.settlement_no)
                        .await?;
                }
                Kind::DeliveryFee => {
                    self.settlements
                        .lock_delivery_fee_item_customers(&mut *tx, &request.settlement_no)
                        .await?;
                }
            }
            match kind {
                Kind::Commission => {
                    if scope.warehouse_ids.is_some() {
                        let scoped = self
                            .settlements
                            .find_commission_by_no_scoped(
                                &mut *tx,
                                &request.settlement_no,
                                scope.warehouse_ids.as_deref(),
                            )
                            .await?;
                        if !matches!(scoped, Some(record) if record.items.len() == target.items) {
                            return Err(AppError::NotFound);
                        }
                    }
                }
                Kind::DeliveryFee => {
                    if scope.warehouse_ids.is_some() || scope.owner_salesperson.is_some() {
                        let scoped = self
                            .settlements
                            .find_delivery_fee_by_no_scoped(
                                &mut *tx,
                                &request.settlement_no,
                                scope.warehouse_ids.as_deref(),
                                scope.owner_salesperson,
                            )
                            .await?;
                        if !matches!(scoped, Some(record) if record.items.len() == target.items) {
                            return Err(AppError::NotFound);
                        }
                    }
                }
            }
            self.ensure_subject_scope(session, kind, target.subject_id, target.period_end, now)?;
            if target.status != "draft" {
                let allowed_actions = settlement_allowed_actions(&target.status);
                return Err(AppError::StateConflict {
                    current_status: target.status,
                    allowed_actions,
                });
            }
            let voided = match kind {
                Kind::Commission => {
                    self.settlements
                        .void_commission_draft(&mut *tx, target.settlement_id)
                        .await?
                }
                Kind::DeliveryFee => {
                    self.settlements
                        .void_delivery_fee_draft(&mut *tx, target.settlement_id)
                        .await?
                }
            };
            if !voided {
                return Err(AppError::StateConflict {
                    current_status: "draft".to_owned(),
                    allowed_actions: settlement_allowed_actions("draft"),
                });
            }
            let response = json!({
                "settlement_no": request.settlement_no,
                "status": "voided",
            });
            self.append_audit(
                &mut *tx,
                session,
                "settlement.voided",
                kind.object_type(),
                Some(target.settlement_id),
                json!({
                    "settlement_no": request.settlement_no,
                    "subject_id": target.subject_id,
                    "period_start": target.period_start.format("%Y-%m-%d").to_string(),
                    "period_end": target.period_end.format("%Y-%m-%d").to_string(),
                    "accrual_cent": target.accrual_cent,
                    "reversal_cent": target.reversal_cent,
                    "items": target.items,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    kind.void_scope(),
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(SettlementResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 对账

    pub async fn list_customer_reconciliation(
        &self,
        session: Option<&SessionView>,
        request: &ListReconciliationRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (from, to) = self.period_range(
            parse_date(request.period_start.as_deref(), "period_start")?,
            parse_date(request.period_end.as_deref(), "period_end")?,
        )?;
        let scope = finance_scope_of(session, now)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            // G1：对账响应如实说明台账覆盖起点（0017 之前的行由迁移回填）。
            let coverage = self.ledger.coverage(&mut *tx).await?;
            if scope.empty_warehouses {
                let mut body = page_response(Vec::new(), page, page_size, 0);
                body["ledger"] = Self::ledger_json(coverage.as_ref(), from);
                return Ok(body);
            }
            let filter = ReconciliationFilter {
                subject_id: request.subject_id,
                from,
                to,
                scope_warehouse_ids: scope.warehouse_ids,
                scope_owner_salesperson: scope.owner_salesperson,
                scope_after: scope.months_after,
                page,
                page_size,
            };
            let (items, total) = self
                .settlements
                .list_customer_reconciliation(&mut *tx, &filter)
                .await?;
            let mut body = page_response(
                items.iter().map(customer_reconciliation_json).collect(),
                page,
                page_size,
                total,
            );
            body["ledger"] = Self::ledger_json(coverage.as_ref(), from);
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }

    pub async fn list_courier_reconciliation(
        &self,
        session: Option<&SessionView>,
        request: &ListReconciliationRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (from, to) = self.period_range(
            parse_date(request.period_start.as_deref(), "period_start")?,
            parse_date(request.period_end.as_deref(), "period_end")?,
        )?;
        let scope = finance_scope_of(session, now)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            // G1：对账响应如实说明台账覆盖起点（0017 之前的行由迁移回填）。
            let coverage = self.ledger.coverage(&mut *tx).await?;
            if scope.empty_warehouses {
                let mut body = page_response(Vec::new(), page, page_size, 0);
                body["ledger"] = Self::ledger_json(coverage.as_ref(), from);
                return Ok(body);
            }
            let filter = ReconciliationFilter {
                subject_id: request.subject_id,
                from,
                to,
                scope_warehouse_ids: scope.warehouse_ids,
                scope_owner_salesperson: scope.owner_salesperson,
                scope_after: scope.months_after,
                page,
                page_size,
            };
            let (items, total) = self
                .settlements
                .list_courier_reconciliation(&mut *tx, &filter)
                .await?;
            let mut body = page_response(
                items.iter().map(courier_reconciliation_json).collect(),
                page,
                page_size,
                total,
            );
            body["ledger"] = Self::ledger_json(coverage.as_ref(), from);
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 导出

    pub async fn export_commission_settlements(
        &self,
        session: Option<&SessionView>,
        request: &ListSettlementsRequest,
    ) -> Result<String, AppError> {
        self.export_settlements(Kind::Commission, session, request)
            .await
    }

    pub async fn export_delivery_fee_settlements(
        &self,
        session: Option<&SessionView>,
        request: &ListSettlementsRequest,
    ) -> Result<String, AppError> {
        self.export_settlements(Kind::DeliveryFee, session, request)
            .await
    }

    async fn export_settlements(
        &self,
        kind: Kind,
        session: Option<&SessionView>,
        request: &ListSettlementsRequest,
    ) -> Result<String, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        // 导出是独立授权项：未授权直接 403，不生成文件（T-07）。
        ensure_finance_permission(session, EXPORT_PERMISSION)?;
        ensure_finance_permission(session, kind.permission())?;
        validate_status(request.status.as_deref())?;
        let (page, page_size) = export_page(request.page, request.page_size)?;
        // 四维数据范围（评审 B2）：空仓库集合 fail-closed 直接 403，不生成文件。
        let now = self.clock.now();
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Err(AppError::Forbidden);
        }
        let filter = SettlementListFilter {
            subject_id: request.subject_id,
            status: request.status.clone(),
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_after_date: scope
                .months_after
                .map(|after| self.shop_tz.business_date(after)),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let mut csv = String::from(
                "settlement_no,subject_id,period_start,period_end,status,accrual_cent,reversal_cent,adjustment_cent,paid_cent,closing_unpaid_cent\n",
            );
            let mut rows = 0_i64;
            let total = match kind {
                Kind::Commission => {
                    let (items, total) = self
                        .settlements
                        .list_commission_settlements(&mut *tx, &filter)
                        .await?;
                    for record in items {
                        csv.push_str(&format!(
                            "{},{},{},{},{},{},{},{},{},{}\n",
                            csv_text(&record.settlement_no),
                            record.salesperson_id.get(),
                            record.period_start.format("%Y-%m-%d"),
                            record.period_end.format("%Y-%m-%d"),
                            csv_text(&record.status),
                            record.accrual_cent,
                            record.reversal_cent,
                            record.adjustment_cent,
                            csv_optional_cent(record.paid_cent),
                            csv_optional_cent(record.closing_unpaid_cent),
                        ));
                        rows += 1;
                    }
                    total
                }
                Kind::DeliveryFee => {
                    let (items, total) = self
                        .settlements
                        .list_delivery_fee_settlements(&mut *tx, &filter)
                        .await?;
                    for record in items {
                        csv.push_str(&format!(
                            "{},{},{},{},{},{},{},{},{},{}\n",
                            csv_text(&record.settlement_no),
                            record.courier_id,
                            record.period_start.format("%Y-%m-%d"),
                            record.period_end.format("%Y-%m-%d"),
                            csv_text(&record.status),
                            record.accrual_cent,
                            record.reversal_cent,
                            record.adjustment_cent,
                            csv_optional_cent(record.paid_cent),
                            csv_optional_cent(record.closing_unpaid_cent),
                        ));
                        rows += 1;
                    }
                    total
                }
            };
            // 导出留审计（评审 P2-3）：筛选条件 + 分页 + 行数 + 操作者。
            self.append_audit(
                &mut *tx,
                session,
                "settlement.exported",
                kind.object_type(),
                None,
                json!({
                    "subject_id": request.subject_id,
                    "status": request.status,
                    "page": page,
                    "page_size": page_size,
                    "total": total,
                    "rows": rows,
                }),
                None,
            )
            .await?;
            Ok(csv)
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 内部

    /// 对账响应的台账说明：显式给出「请求期间是否落在覆盖起点之后」。
    fn ledger_json(coverage: Option<&LedgerCoverage>, from: Option<DateTime<Utc>>) -> Value {
        let period_covered = match (coverage, from) {
            (Some(value), Some(start)) => start >= value.covered_from,
            _ => false,
        };
        ledger_coverage_json(coverage, period_covered)
    }

    /// 业务日 → UTC 半开区间（店铺时区，不依赖 DB 会话时区）。
    fn period_range(
        &self,
        start: Option<NaiveDate>,
        end: Option<NaiveDate>,
    ) -> Result<PeriodRange, AppError> {
        let from = match start {
            Some(date) => Some(
                self.shop_tz
                    .business_day_start_utc(date)
                    .ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?,
            ),
            None => None,
        };
        let to = match end {
            Some(date) => {
                let next = date
                    .succ_opt()
                    .ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?;
                Some(
                    self.shop_tz
                        .business_day_start_utc(next)
                        .ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?,
                )
            }
            None => None,
        };
        Ok((from, to))
    }

    /// 单对象四维判定：授权项 + 仓库（空集合 fail-closed）+ 客户归属 + 近 N 月。
    fn ensure_subject_scope(
        &self,
        session: &SessionView,
        kind: Kind,
        subject_id: i64,
        period_end: NaiveDate,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        ensure_settlement_subject_scope(session, self.shop_tz, kind, subject_id, period_end, now)
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        action: &str,
        object_type: &str,
        object_id: Option<i64>,
        after_data: Value,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok(action, object_type, object_id);
        entry.actor_user_id = Some(session.session.user_id);
        entry.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        entry.after_data = Some(after_data);
        entry.result = AuditResult::Ok;
        entry.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &entry).await
    }
}

fn validate_idempotency_key(key: &str) -> Result<(), AppError> {
    if key.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "结算操作必须携带幂等键",
        )]));
    }
    Ok(())
}

/// 结算对象四维范围判定（生成 / 确认 / 付款共用；资金用例也调它）。
pub(crate) fn ensure_settlement_subject_scope(
    session: &SessionView,
    shop_tz: ShopTimeZone,
    kind: Kind,
    subject_id: i64,
    period_end: NaiveDate,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    ensure_finance_permission(session, kind.permission())?;
    let scope = finance_scope_of(session, now)?;
    if scope.empty_warehouses {
        // B1：空仓库范围 fail-closed，与详情同口径按不存在拒绝（404）。
        return Err(AppError::NotFound);
    }
    if let Some(owner) = scope.owner_salesperson {
        if kind == Kind::Commission && owner != subject_id {
            return Err(AppError::Forbidden);
        }
    }
    if let Some(after) = scope.months_after {
        let end = shop_tz
            .business_day_start_utc(period_end)
            .ok_or(AppError::Forbidden)?;
        if end < after {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

/// 受限/裁剪视图的 `paid_cent`/`closing_unpaid_cent` 为 `None`，CSV 对应列留空（与列表 null 同义）。
fn csv_optional_cent(value: Option<i64>) -> String {
    value.map_or_else(String::new, |cent| cent.to_string())
}

/// 结算状态闭集校验（列表与导出同口径，非法值 422）。
fn validate_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "draft" | "confirmed" | "paid") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "结算状态非法",
            )]));
        }
    }
    Ok(())
}

/// 导出分页（评审 P2-3）：显式按 `page` / `page_size` 拉取，不再固定 1000 行静默截断；
/// 单页上限 1000，超限 422 提示收窄筛选或分页导出。
fn export_page(page: i64, page_size: i64) -> Result<(i64, i64), AppError> {
    const MAX_EXPORT_PAGE_SIZE: i64 = 1000;
    if page_size > MAX_EXPORT_PAGE_SIZE {
        return Err(AppError::Validation(vec![FieldError::new(
            "page_size",
            format!("导出单页上限 {MAX_EXPORT_PAGE_SIZE} 行，请收窄筛选或按 page 分页导出"),
        )]));
    }
    let page = page.max(1);
    if page > b2b_core::pagination::MAX_PAGE {
        return Err(AppError::Validation(vec![FieldError::new(
            "page",
            format!(
                "导出页码上限 {}，请收窄筛选条件",
                b2b_core::pagination::MAX_PAGE
            ),
        )]));
    }
    let page_size = if page_size <= 0 {
        MAX_EXPORT_PAGE_SIZE
    } else {
        page_size
    };
    Ok((page, page_size))
}

fn page_response(items: Vec<Value>, page: i64, page_size: i64, total: i64) -> Value {
    json!({
        "items": items,
        "page": {"page": page, "page_size": page_size, "total": total},
    })
}

async fn finish<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "结算用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
