//! 库存作业用例（M4-08，U171–U180）：盘点 / 缺货工单 / 调拨 / 报损与其他出库 / 损耗指标。
//!
//! - 库存只经 `InventoryFacade` 过账（D-M4-14），本层不出现库存表名与 SQL（R1）；
//! - 报损 / 其他出库单经 `OutboundFacade`（fulfillment 门面，R2）；规格状态经 `CatalogFacade`；
//! - 数据范围（R12）：`stock.operate` + 仓库范围（空仓库集合 fail-closed：列表空页、单据 403）；
//!   损耗指标需 `cost.view` + `can_view_cost` 双条件；
//! - 状态迁移一律条件更新，0 行即 409（平铺 `current_status` + `allowed_actions`），
//!   状态变更写 `doc_status_logs`（只追加）；
//! - 锁序（AGENTS.md R3 / M4-08）：
//!   盘点确认 = 盘点单头 → 盘点明细（id 升序）→ 预留行（order_id、id 升序）→
//!   库存行（sku_id 升序；换仓处置按 (warehouse_id, sku_id) 排序）→ 流水；
//!   调拨调出 / 接收 = 调拨单头 → 调拨明细（id 升序）→ 库存行（sku_id 升序）→ 流水；
//!   差异核销 = 调拨单头 → 调拨明细 → 库存行（`return` 退回原调出仓）→ 报损单 / 反向调拨 → 差异行；
//!   报损 / 其他出库确认 = 出库单头 → 出库明细（id 升序）→ 库存行（sku_id 升序）→ 流水 → 条件更新。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, Clock, FieldError, OrderId, ShopTimeZone, SkuId, TransactionHandle, WarehouseId,
};
use b2b_modules::{
    AuditEntry, AuditResult, CatalogFacade, CountEntry, CountPostLine, IdempotencyOutcome,
    IdentityKind, InTransitFilter, InventoryFacade, LossSummaryFilter, NewShortageTicket,
    NewStockCount, NewStockCountItem, NewStockDocLog, NewStockOutbound, NewStockOutboundItem,
    NewTransfer, NewTransferItem, NewTransferVariance, OutboundFacade, PlatformFacade,
    ReservationTake, SessionView, ShortageTicketFilter, StockCountFilter, StockCountItemRecord,
    StockOpsFacade, StockOutboundFilter, StockOutboundPostLine, TradeFacade, TransferFilter,
    TransferInLine, TransferItemRecord, TransferOutLine, in_transit_json, loss_summary_json,
    shortage_ticket_allowed_actions, stock_count_allowed_actions, stock_count_json,
    stock_outbound_allowed_actions, stock_outbound_json, stock_shortage_ticket_json,
    transfer_allowed_actions, transfer_json,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tracing::warn;

use crate::collection::{ensure_finance_permission, normalize_page, parse_date};

/// 盘点单（PD）。
pub const STOCK_COUNT_PREFIX: &str = "PD";
/// 调拨单（DB）。
pub const TRANSFER_PREFIX: &str = "DB";
/// 报损 / 其他出库单（BS）。
pub const STOCK_OUTBOUND_PREFIX: &str = "BS";

/// 库存作业授权项。
pub const STOCK_OPERATE: &str = "stock.operate";
/// 成本查看授权项（损耗指标还需权限组 `can_view_cost`）。
pub const COST_VIEW: &str = "cost.view";

/// 成本小数位（与 `numeric(28,8)` 一致）。
const COST_SCALE: u32 = 8;

/// 列表日期筛选的 UTC 半开区间 `[from, to)`。
pub type CreatedRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// 幂等结果。
#[derive(Debug, Clone)]
pub struct StockOpsResult {
    pub replayed: bool,
    pub response: Value,
}

/// 盘点单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListStockCountsRequest {
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 新建盘点单请求。
#[derive(Debug, Clone)]
pub struct CreateStockCountRequest {
    pub warehouse_id: i64,
    pub scope: String,
    pub category_id: Option<i64>,
    pub sku_ids: Vec<i64>,
    pub remark: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 盘点单单据动作请求（开始 / 确认）。
#[derive(Debug, Clone)]
pub struct StockCountActionRequest {
    pub count_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 录入实盘一行。
#[derive(Debug, Clone)]
pub struct RecordCountItem {
    pub sku_id: i64,
    pub counted_qty: i64,
    pub reason: String,
    pub unit_cost: Option<String>,
    pub disposition: Option<String>,
    pub disposition_warehouse_id: Option<i64>,
}

/// 录入实盘与处置请求。
#[derive(Debug, Clone)]
pub struct RecordCountRequest {
    pub count_no: String,
    pub items: Vec<RecordCountItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 缺货工单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListShortageTicketsRequest {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub order_id: Option<i64>,
    pub page: i64,
    pub page_size: i64,
}

/// 缺货工单处置请求。
#[derive(Debug, Clone)]
pub struct ShortageTicketActionRequest {
    pub ticket_id: i64,
    pub action: String,
    pub resolution: Option<String>,
    pub to_warehouse_id: Option<i64>,
    pub result: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 调拨单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListTransfersRequest {
    pub from_warehouse_id: Option<i64>,
    pub to_warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 调拨明细入参。
#[derive(Debug, Clone)]
pub struct CreateStockTransferItem {
    pub sku_id: i64,
    pub qty: i64,
}

/// 新建调拨单请求。
#[derive(Debug, Clone)]
pub struct CreateStockTransferRequest {
    pub from_warehouse_id: i64,
    pub to_warehouse_id: i64,
    pub business_date: Option<String>,
    pub remark: String,
    pub items: Vec<CreateStockTransferItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 调拨单动作请求（调出确认）。
#[derive(Debug, Clone)]
pub struct TransferActionRequest {
    pub transfer_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 接收一行。
#[derive(Debug, Clone)]
pub struct ReceiveTransferItem {
    pub sku_id: i64,
    pub qty: i64,
}

/// 调拨接收请求（`items` 为空 = 一次接收全部在途）。
#[derive(Debug, Clone)]
pub struct ReceiveTransferRequest {
    pub transfer_no: String,
    pub items: Vec<ReceiveTransferItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 差异核销一行。
#[derive(Debug, Clone)]
pub struct VarianceItem {
    pub sku_id: i64,
    pub qty: i64,
}

/// 调拨差异核销请求。
#[derive(Debug, Clone)]
pub struct CloseVarianceRequest {
    pub transfer_no: String,
    pub kind: String,
    pub reason: String,
    pub items: Vec<VarianceItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 在途清单请求。
#[derive(Debug, Clone, Default)]
pub struct ListInTransitRequest {
    pub warehouse_id: Option<i64>,
    pub overdue_only: bool,
    pub page: i64,
    pub page_size: i64,
}

/// 报损 / 其他出库列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListStockOutboundsRequest {
    pub warehouse_id: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 报损 / 其他出库明细入参。
#[derive(Debug, Clone)]
pub struct CreateStockOutboundItem {
    pub sku_id: i64,
    pub qty: i64,
}

/// 新建报损 / 其他出库请求。
#[derive(Debug, Clone)]
pub struct CreateStockOutboundRequest {
    pub warehouse_id: i64,
    pub kind: String,
    pub reason: String,
    pub items: Vec<CreateStockOutboundItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 出库单动作请求（确认）。
#[derive(Debug, Clone)]
pub struct StockOutboundActionRequest {
    pub outbound_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 损耗指标请求。
#[derive(Debug, Clone, Default)]
pub struct LossSummaryRequest {
    pub warehouse_id: Option<i64>,
    pub month: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 库存作业用例。
#[derive(Clone)]
pub struct StockOpsWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    stock_ops: Arc<StockOpsFacade>,
    inventory: Arc<InventoryFacade>,
    outbounds: Arc<OutboundFacade>,
    catalog: Arc<CatalogFacade>,
    /// 订单门面（评审 B1）：换仓时锁订单行并回写 `orders.warehouse_id`。
    trade: Arc<TradeFacade>,
}

impl StockOpsWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        stock_ops: Arc<StockOpsFacade>,
        inventory: Arc<InventoryFacade>,
        outbounds: Arc<OutboundFacade>,
        catalog: Arc<CatalogFacade>,
        trade: Arc<TradeFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            stock_ops,
            inventory,
            outbounds,
            catalog,
            trade,
        }
    }

    // ---------------------------------------------------------------- 盘点

    pub async fn list_stock_counts(
        &self,
        session: Option<&SessionView>,
        request: &ListStockCountsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_count_status(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (created_from, created_to) =
            self.created_range(request.date_from.as_deref(), request.date_to.as_deref())?;
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = StockCountFilter {
            warehouse_id: request.warehouse_id,
            status: request.status.clone(),
            created_from,
            created_to,
            scope_warehouse_ids: scope,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.stock_ops.list_stock_counts(&mut *tx, &filter).await?;
            Ok(page_response(
                items
                    .iter()
                    .map(|record| stock_count_json(record, session.group.cost_visible()))
                    .collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn stock_count_detail(
        &self,
        session: Option<&SessionView>,
        count_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let count = self
                .stock_ops
                .find_stock_count_by_no(&mut *tx, count_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, count.warehouse_id)?;
            Ok(stock_count_json(&count, session.group.cost_visible()))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_stock_count(
        &self,
        session: Option<&SessionView>,
        request: &CreateStockCountRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "新建盘点单")?;
        if !matches!(request.scope.as_str(), "all" | "category" | "sku") {
            return Err(AppError::Validation(vec![FieldError::new(
                "scope",
                "盘点范围只能是 all / category / sku",
            )]));
        }
        let mut sku_ids = request.sku_ids.clone();
        sku_ids.sort_unstable();
        sku_ids.dedup();
        if request.scope == "category" && request.category_id.is_none() {
            return Err(AppError::Validation(vec![FieldError::new(
                "category_id",
                "按分类盘点必须指定分类",
            )]));
        }
        if request.scope == "sku" && sku_ids.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "sku_ids",
                "按规格盘点必须至少指定一个规格",
            )]));
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "warehouse_id": request.warehouse_id,
            "scope": request.scope,
            "category_id": request.category_id,
            "sku_ids": sku_ids,
            "remark": request.remark.trim(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            ensure_warehouse_scope(session, request.warehouse_id)?;
            self.ensure_active_warehouse(&mut *tx, request.warehouse_id)
                .await?;
            if request.scope == "sku" {
                self.ensure_active_skus(&mut *tx, &sku_ids).await?;
            }

            let business_date = self.shop_tz.business_date(now);
            let count_no = self
                .platform
                .next_document_no(&mut *tx, STOCK_COUNT_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let scope_ref = match request.scope.as_str() {
                "category" => request
                    .category_id
                    .map(|id| format!("category:{id}"))
                    .unwrap_or_default(),
                "sku" => sku_ids
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
                _ => String::new(),
            };
            let count_id = self
                .stock_ops
                .insert_stock_count(
                    &mut *tx,
                    &NewStockCount {
                        count_no: &count_no,
                        warehouse_id: request.warehouse_id,
                        scope: &request.scope,
                        scope_ref: &scope_ref,
                        remark: request.remark.trim(),
                        operator_id: Some(session.session.user_id.get()),
                    },
                )
                .await?;
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "stock_count",
                        doc_id: count_id,
                        from_status: None,
                        to_status: "draft",
                        event: "create",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let created = self
                .stock_ops
                .find_stock_count_by_no(&mut *tx, &count_no)
                .await?
                .ok_or_else(|| AppError::Internal("盘点单创建后读不到".to_owned()))?;
            let response = stock_count_json(&created, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "stock_count.created",
                "stock_count",
                Some(count_id),
                json!({
                    "count_no": count_no,
                    "warehouse_id": request.warehouse_id,
                    "scope": request.scope,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 开始盘点 / 复核重取快照。
    pub async fn start_stock_count(
        &self,
        session: Option<&SessionView>,
        request: &StockCountActionRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "开始盘点")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "count_no": request.count_no,
            "action": "start",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.start",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let count = self
                .stock_ops
                .lock_stock_count_by_no(&mut *tx, &request.count_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, count.warehouse_id)?;
            if !matches!(
                count.status.as_str(),
                "draft" | "counting" | "pending_disposition"
            ) {
                return Err(AppError::StateConflict {
                    current_status: count.status.clone(),
                    allowed_actions: stock_count_allowed_actions(&count.status),
                });
            }

            // 账面快照：all = 该仓全部余额行；category / sku = 指定规格（无余额行按 0 建行）。
            let warehouse = WarehouseId::new(count.warehouse_id);
            let mut snapshot: Vec<NewStockCountItem> = Vec::new();
            match count.scope.as_str() {
                "sku" => {
                    let sku_ids = parse_scope_skus(&count.scope_ref)?;
                    self.ensure_active_skus(&mut *tx, &sku_ids).await?;
                    let rows = self
                        .inventory
                        .snapshot_balances(&mut *tx, warehouse, Some(&sku_ids))
                        .await?;
                    let found: HashMap<i64, (i64, i64)> = rows
                        .iter()
                        .map(|row| (row.sku_id, (row.on_hand, row.reserved)))
                        .collect();
                    for sku_id in sku_ids {
                        let (on_hand, reserved) =
                            found.get(&sku_id).copied().unwrap_or((0_i64, 0_i64));
                        snapshot.push(NewStockCountItem {
                            sku_id,
                            book_qty: on_hand,
                            reserved_qty_snapshot: reserved,
                        });
                    }
                }
                "category" => {
                    let category_id = parse_scope_category(&count.scope_ref)?;
                    let skus = self.catalog.skus_in_category(&mut *tx, category_id).await?;
                    let sku_ids: Vec<i64> = skus.iter().map(|sku| sku.sku_id).collect();
                    let rows = self
                        .inventory
                        .snapshot_balances(&mut *tx, warehouse, Some(&sku_ids))
                        .await?;
                    let found: HashMap<i64, (i64, i64)> = rows
                        .iter()
                        .map(|row| (row.sku_id, (row.on_hand, row.reserved)))
                        .collect();
                    for sku_id in sku_ids {
                        let (on_hand, reserved) =
                            found.get(&sku_id).copied().unwrap_or((0_i64, 0_i64));
                        snapshot.push(NewStockCountItem {
                            sku_id,
                            book_qty: on_hand,
                            reserved_qty_snapshot: reserved,
                        });
                    }
                }
                _ => {
                    let rows = self
                        .inventory
                        .snapshot_balances(&mut *tx, warehouse, None)
                        .await?;
                    snapshot = rows
                        .iter()
                        .map(|row| NewStockCountItem {
                            sku_id: row.sku_id,
                            book_qty: row.on_hand,
                            reserved_qty_snapshot: row.reserved,
                        })
                        .collect();
                }
            }
            if snapshot.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "scope",
                    "盘点范围内没有可盘点的规格",
                )]));
            }
            snapshot.sort_by_key(|item| item.sku_id);

            let replaced = self
                .stock_ops
                .replace_count_snapshot(&mut *tx, count.id, &snapshot, now, now)
                .await?;
            if !replaced {
                return Err(AppError::StateConflict {
                    current_status: count.status.clone(),
                    allowed_actions: stock_count_allowed_actions(&count.status),
                });
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "stock_count",
                        doc_id: count.id,
                        from_status: Some(&count.status),
                        to_status: "counting",
                        event: "start",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .stock_ops
                .find_stock_count_by_no(&mut *tx, &count.count_no)
                .await?
                .ok_or_else(|| AppError::Internal("盘点单开始后读不到".to_owned()))?;
            let response = stock_count_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "stock_count.started",
                "stock_count",
                Some(count.id),
                json!({
                    "count_no": count.count_no,
                    "items": snapshot.len(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.start",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 录入实盘与处置方式（C07）。
    pub async fn record_count(
        &self,
        session: Option<&SessionView>,
        request: &RecordCountRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "录入实盘")?;
        if request.items.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "至少需要录入一行实盘",
            )]));
        }
        let hash = quote_version_hash(&json!({
            "count_no": request.count_no,
            "action": "count",
            "items": request.items.iter().map(|item| json!({
                "sku_id": item.sku_id,
                "counted_qty": item.counted_qty,
                "disposition": item.disposition,
                "disposition_warehouse_id": item.disposition_warehouse_id,
                "unit_cost": item.unit_cost,
            })).collect::<Vec<_>>(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.count",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let count = self
                .stock_ops
                .lock_stock_count_by_no(&mut *tx, &request.count_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, count.warehouse_id)?;
            if !matches!(count.status.as_str(), "counting" | "pending_disposition") {
                return Err(AppError::StateConflict {
                    current_status: count.status.clone(),
                    allowed_actions: stock_count_allowed_actions(&count.status),
                });
            }
            let items = self
                .stock_ops
                .lock_stock_count_items(&mut *tx, count.id)
                .await?;
            let snapshot: HashMap<i64, &StockCountItemRecord> =
                items.iter().map(|item| (item.sku_id, item)).collect();

            let mut errors: Vec<FieldError> = Vec::new();
            let mut disposition_required: Vec<FieldError> = Vec::new();
            let mut entries: Vec<CountEntry> = Vec::with_capacity(request.items.len());
            let mut seen: HashSet<i64> = HashSet::new();
            for (index, item) in request.items.iter().enumerate() {
                if item.counted_qty < 0 {
                    errors.push(FieldError::at(index, "counted_qty", "实存数量不能为负"));
                    continue;
                }
                if !seen.insert(item.sku_id) {
                    errors.push(FieldError::at(index, "sku_id", "同一规格只能录入一行"));
                    continue;
                }
                let Some(snapshot_item) = snapshot.get(&item.sku_id) else {
                    errors.push(FieldError::at(index, "sku_id", "该规格不在盘点快照内"));
                    continue;
                };
                let unit_cost = match &item.unit_cost {
                    Some(text) if !text.trim().is_empty() => match Decimal::from_str(text.trim()) {
                        Ok(cost) if cost > Decimal::ZERO => Some(cost),
                        _ => {
                            errors.push(FieldError::at(
                                index,
                                "unit_cost",
                                "录入成本必须是大于 0 的金额",
                            ));
                            continue;
                        }
                    },
                    _ => None,
                };
                if let Some(disposition) = item.disposition.as_deref() {
                    if !matches!(disposition, "none" | "transfer" | "shortage_ticket") {
                        errors.push(FieldError::at(
                            index,
                            "disposition",
                            "处置方式只能是 none / transfer / shortage_ticket",
                        ));
                        continue;
                    }
                    if disposition == "transfer" && item.disposition_warehouse_id.is_none() {
                        errors.push(FieldError::at(
                            index,
                            "disposition_warehouse_id",
                            "换仓处置必须指定目标仓",
                        ));
                        continue;
                    }
                    if disposition == "transfer"
                        && item.disposition_warehouse_id == Some(count.warehouse_id)
                    {
                        return Err(AppError::TransferSameWarehouse);
                    }
                    // 显式声明「不处置」但实存 < 锁定量：直接拒绝（省略字段则停在待处置）。
                    if disposition == "none"
                        && item.counted_qty < snapshot_item.reserved_qty_snapshot
                    {
                        disposition_required.push(FieldError::at(
                            index,
                            "disposition",
                            "实存小于锁定量，必须选择换仓或缺货工单",
                        ));
                        continue;
                    }
                }
                entries.push(CountEntry {
                    sku_id: item.sku_id,
                    counted_qty: item.counted_qty,
                    reason: item.reason.trim().to_owned(),
                    unit_cost,
                    disposition: item.disposition.clone(),
                    disposition_warehouse_id: item.disposition_warehouse_id,
                });
            }
            if !errors.is_empty() {
                return Err(AppError::Validation(errors));
            }
            if !disposition_required.is_empty() {
                return Err(AppError::StockCountDispositionRequired {
                    details: disposition_required,
                });
            }

            let missing = self
                .stock_ops
                .record_count_entries(&mut *tx, count.id, &entries)
                .await?;
            if !missing.is_empty() {
                return Err(AppError::Validation(
                    missing
                        .into_iter()
                        .map(|sku_id| {
                            FieldError::new("sku_id", format!("规格 {sku_id} 不在盘点快照内"))
                        })
                        .collect(),
                ));
            }

            let updated = self
                .stock_ops
                .find_stock_count_by_no(&mut *tx, &count.count_no)
                .await?
                .ok_or_else(|| AppError::Internal("录入实盘后读不到盘点单".to_owned()))?;
            let needs_disposition = updated
                .items
                .iter()
                .any(StockCountItemRecord::needs_disposition);
            let next_status = if needs_disposition {
                "pending_disposition"
            } else {
                "counting"
            };
            if next_status != updated.status {
                let moved = self
                    .stock_ops
                    .mark_stock_count_status(&mut *tx, count.id, &updated.status, next_status)
                    .await?;
                if !moved {
                    return Err(AppError::StateConflict {
                        current_status: updated.status.clone(),
                        allowed_actions: stock_count_allowed_actions(&updated.status),
                    });
                }
                self.stock_ops
                    .insert_doc_status_log(
                        &mut *tx,
                        &NewStockDocLog {
                            doc_type: "stock_count",
                            doc_id: count.id,
                            from_status: Some(&updated.status),
                            to_status: next_status,
                            event: "count",
                            operator_id: Some(session.session.user_id.get()),
                            reason: None,
                            request_id: request.request_id.as_deref(),
                        },
                    )
                    .await?;
            }

            let latest = self
                .stock_ops
                .find_stock_count_by_no(&mut *tx, &count.count_no)
                .await?
                .ok_or_else(|| AppError::Internal("录入实盘后读不到盘点单".to_owned()))?;
            let response = stock_count_json(&latest, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "stock_count.recorded",
                "stock_count",
                Some(count.id),
                json!({
                    "count_no": count.count_no,
                    "entries": entries.len(),
                    "status": next_status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.count",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 确认盘点（复核账面、校验处置、过账差异；D-M4-15）。
    pub async fn confirm_stock_count(
        &self,
        session: Option<&SessionView>,
        request: &StockCountActionRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "确认盘点")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "count_no": request.count_no,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.confirm",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序：盘点单头 → 盘点明细（id 升序）→ 预留行 → 库存行 → 流水。
            let count = self
                .stock_ops
                .lock_stock_count_by_no(&mut *tx, &request.count_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, count.warehouse_id)?;
            if !matches!(count.status.as_str(), "counting" | "pending_disposition") {
                return Err(AppError::StateConflict {
                    current_status: count.status.clone(),
                    allowed_actions: stock_count_allowed_actions(&count.status),
                });
            }
            let items = self
                .stock_ops
                .lock_stock_count_items(&mut *tx, count.id)
                .await?;

            let mut missing: Vec<FieldError> = Vec::new();
            let mut disposition_required: Vec<FieldError> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if item.counted_qty.is_none() {
                    missing.push(FieldError::at(index, "counted_qty", "尚未录入实盘"));
                }
                if item.needs_disposition() {
                    disposition_required.push(FieldError::at(
                        index,
                        "disposition",
                        "实存小于锁定量，必须先选择处置方式",
                    ));
                }
            }
            if !missing.is_empty() {
                return Err(AppError::Validation(missing));
            }
            if !disposition_required.is_empty() {
                return Err(AppError::StockCountDispositionRequired {
                    details: disposition_required,
                });
            }
            // 处置目标仓预校验（启用 + 可见 + 不等于本仓）。
            for item in &items {
                if item.disposition == "transfer" {
                    let target = item.disposition_warehouse_id.ok_or_else(|| {
                        AppError::Validation(vec![FieldError::new(
                            "disposition_warehouse_id",
                            "换仓处置必须指定目标仓",
                        )])
                    })?;
                    if target == count.warehouse_id {
                        return Err(AppError::TransferSameWarehouse);
                    }
                    ensure_warehouse_scope(session, target)?;
                    self.ensure_active_warehouse(&mut *tx, target).await?;
                }
            }

            let warehouse = WarehouseId::new(count.warehouse_id);
            let mut ordered: Vec<&StockCountItemRecord> = items.iter().collect();
            ordered.sort_by_key(|item| item.sku_id);

            // 停用规格复查（评审 P3）：建单后被停用的规格不得继续确认。
            let confirm_sku_ids: Vec<i64> = ordered.iter().map(|item| item.sku_id).collect();
            self.ensure_active_skus(&mut *tx, &confirm_sku_ids).await?;

            let deficit_of = |item: &StockCountItemRecord| {
                item.reserved_qty_snapshot - item.counted_qty.unwrap_or_default()
            };
            let transfer_targets: HashMap<i64, i64> = ordered
                .iter()
                .filter(|item| deficit_of(item) > 0 && item.disposition == "transfer")
                .map(|item| {
                    (
                        item.sku_id,
                        item.disposition_warehouse_id.unwrap_or_default(),
                    )
                })
                .collect();

            // ---- 阶段 A：订单行 → 预留行（R3：订单 → 预留 → 库存）----
            let mut transfer_orders: Vec<(i64, i64)> = Vec::new();
            let mut transfer_holds: Vec<b2b_modules::ActiveReservation> = Vec::new();
            if !transfer_targets.is_empty() {
                let sku_ids: Vec<i64> = transfer_targets.keys().copied().collect();
                let order_ids = self
                    .inventory
                    .list_active_order_ids(&mut *tx, warehouse, &sku_ids)
                    .await?;
                for order_id in &order_ids {
                    let order = self
                        .trade
                        .lock_order_by_id(&mut *tx, OrderId::new(*order_id))
                        .await?
                        .ok_or_else(|| AppError::Internal(format!("订单 {order_id} 不存在")))?;
                    if order.warehouse_id.get() != count.warehouse_id {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "disposition_warehouse_id",
                            format!("订单 {} 当前出库仓不是盘点仓，无法换仓", order.order_no),
                        )]));
                    }
                    if !matches!(
                        order.status.as_str(),
                        "pending_payment" | "pending_print" | "pending_outbound"
                    ) {
                        return Err(AppError::StateConflict {
                            current_status: order.status.clone(),
                            allowed_actions: Vec::new(),
                        });
                    }
                }
                transfer_holds = self
                    .inventory
                    .lock_order_holds(&mut *tx, warehouse, &order_ids)
                    .await?;
                // 同一订单的换仓 SKU 必须指向同一目标仓（不得留跨仓状态）。
                let mut target_by_order: HashMap<i64, i64> = HashMap::new();
                for hold in &transfer_holds {
                    if let Some(target) = transfer_targets.get(&hold.sku_id) {
                        match target_by_order.get(&hold.order_id) {
                            Some(existing) if existing != target => {
                                return Err(AppError::Validation(vec![FieldError::new(
                                    "disposition_warehouse_id",
                                    format!(
                                        "订单 {} 的换仓目标仓不一致，无法整单换仓",
                                        hold.order_id
                                    ),
                                )]));
                            }
                            _ => {
                                target_by_order.insert(hold.order_id, *target);
                            }
                        }
                    }
                }
                let mut pairs: Vec<(i64, i64)> = target_by_order.into_iter().collect();
                pairs.sort_unstable();
                transfer_orders = pairs;
            }
            let moved_orders: HashSet<i64> = transfer_orders.iter().map(|(id, _)| *id).collect();

            // 缺货处置的预留行同样先于库存行加锁。
            let mut shortage_holds: HashMap<i64, Vec<b2b_modules::ActiveReservation>> =
                HashMap::new();
            for item in &ordered {
                if deficit_of(item) > 0 && item.disposition == "shortage_ticket" {
                    let holds = self
                        .inventory
                        .lock_active_holds(&mut *tx, warehouse, SkuId::new(item.sku_id))
                        .await?;
                    shortage_holds.insert(item.sku_id, holds);
                }
            }

            // ---- 阶段 B：库存行按 (sku_id, warehouse_id) 升序统一加锁（评审 P1）----
            let mut rows_by_sku: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
            for item in &ordered {
                let entry = rows_by_sku.entry(item.sku_id).or_default();
                entry.insert(count.warehouse_id);
                if deficit_of(item) > 0 && item.disposition == "transfer" {
                    entry.insert(item.disposition_warehouse_id.unwrap_or_default());
                }
            }
            for hold in &transfer_holds {
                let entry = rows_by_sku.entry(hold.sku_id).or_default();
                entry.insert(count.warehouse_id);
                if let Some((_, target)) = transfer_orders
                    .iter()
                    .find(|(order_id, _)| *order_id == hold.order_id)
                {
                    entry.insert(*target);
                }
            }
            for (sku_id, warehouses) in &rows_by_sku {
                let ids: Vec<i64> = warehouses.iter().copied().collect();
                self.inventory
                    .lock_balance_rows(&mut *tx, SkuId::new(*sku_id), &ids)
                    .await?;
            }

            // ---- 阶段 C：账面复核（任一变化即 409，不写任何差异流水）----
            let mut book: HashMap<i64, (i64, i64)> = HashMap::new();
            for item in &ordered {
                let balance = self
                    .inventory
                    .lock_balance(&mut *tx, warehouse, SkuId::new(item.sku_id))
                    .await?;
                let (on_hand, reserved) = balance
                    .as_ref()
                    .map(|row| (row.on_hand, row.reserved))
                    .unwrap_or((0_i64, 0_i64));
                if on_hand != item.book_qty || reserved != item.reserved_qty_snapshot {
                    return Err(AppError::StockCountBookChanged {
                        current_status: count.status.clone(),
                        allowed_actions: vec!["restart_count".to_owned()],
                    });
                }
                book.insert(item.sku_id, (on_hand, reserved));
            }

            // ---- 阶段 D：换仓（以订单为单位整单迁移 + 回写订单出库仓，评审 B1）----
            for (order_id, target) in &transfer_orders {
                self.inventory
                    .move_order_holds_for_order(
                        &mut *tx,
                        *order_id,
                        warehouse,
                        WarehouseId::new(*target),
                    )
                    .await?;
                let moved = self
                    .trade
                    .set_order_warehouse(
                        &mut *tx,
                        OrderId::new(*order_id),
                        warehouse,
                        WarehouseId::new(*target),
                    )
                    .await?;
                if !moved {
                    return Err(AppError::StateConflict {
                        current_status: count.status.clone(),
                        allowed_actions: vec!["restart_count".to_owned()],
                    });
                }
            }

            // ---- 阶段 E：缺货工单（释放缺口预留，不自动取消订单）+ 差异过账行 ----
            let mut post_lines: Vec<CountPostLine> = Vec::new();
            let mut tickets: Vec<(i64, NewShortageTicket)> = Vec::new();
            for item in &ordered {
                let counted = item.counted_qty.unwrap_or_default();
                let sku = SkuId::new(item.sku_id);
                let (on_hand, reserved_now) = book.get(&item.sku_id).copied().unwrap_or((0, 0));

                if item.disposition == "shortage_ticket" {
                    // 换仓已把部分订单的预留整单迁走：按当前源仓余额重算缺口。
                    let moved_qty: i64 = shortage_holds
                        .get(&item.sku_id)
                        .map(|holds| {
                            holds
                                .iter()
                                .filter(|hold| moved_orders.contains(&hold.order_id))
                                .map(|hold| hold.qty)
                                .sum()
                        })
                        .unwrap_or(0);
                    let mut remaining = reserved_now - moved_qty - counted;
                    if remaining > 0 {
                        let mut takes: Vec<ReservationTake> = Vec::new();
                        for hold in shortage_holds.get(&item.sku_id).into_iter().flatten() {
                            if remaining <= 0 {
                                break;
                            }
                            if moved_orders.contains(&hold.order_id) {
                                continue;
                            }
                            let take = remaining.min(hold.qty);
                            remaining -= take;
                            takes.push(ReservationTake {
                                reservation_id: hold.id,
                                order_id: hold.order_id,
                                qty: take,
                            });
                            tickets.push((
                                item.id,
                                NewShortageTicket {
                                    count_id: Some(count.id),
                                    count_item_id: Some(item.id),
                                    order_id: hold.order_id,
                                    order_item_id: None,
                                    warehouse_id: count.warehouse_id,
                                    sku_id: item.sku_id,
                                    shortage_qty: take,
                                },
                            ));
                        }
                        if remaining > 0 {
                            return Err(AppError::StockCountBookChanged {
                                current_status: count.status.clone(),
                                allowed_actions: vec!["restart_count".to_owned()],
                            });
                        }
                        self.inventory
                            .release_order_hold_qty(&mut *tx, warehouse, sku, &takes)
                            .await?;
                    }
                }

                let diff = counted - on_hand;
                if diff != 0 {
                    post_lines.push(CountPostLine {
                        count_item_id: item.id,
                        sku_id: sku,
                        diff_qty: diff,
                        unit_cost: item.unit_cost,
                    });
                }
            }

            let posted = self
                .inventory
                .count_post(
                    &mut *tx,
                    warehouse,
                    &post_lines,
                    session.session.user_id.get(),
                )
                .await?;

            // 缺货工单落库并回写处置引用（同一事务）。
            let mut ticket_ids_by_item: HashMap<i64, Vec<i64>> = HashMap::new();
            for (item_id, input) in &tickets {
                let ticket_id = self
                    .stock_ops
                    .insert_shortage_ticket(&mut *tx, input)
                    .await?;
                ticket_ids_by_item
                    .entry(*item_id)
                    .or_default()
                    .push(ticket_id);
            }
            for (item_id, ids) in &ticket_ids_by_item {
                let reference = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                self.stock_ops
                    .set_count_item_disposition_ref(&mut *tx, *item_id, &reference)
                    .await?;
            }
            for item in &ordered {
                if item.disposition == "transfer" {
                    if let Some(target) = item.disposition_warehouse_id {
                        self.stock_ops
                            .set_count_item_disposition_ref(
                                &mut *tx,
                                item.id,
                                &format!("warehouse:{target}"),
                            )
                            .await?;
                    }
                }
            }

            let confirmed = self
                .stock_ops
                .mark_stock_count_confirmed(&mut *tx, count.id, now)
                .await?;
            if !confirmed {
                return Err(AppError::StateConflict {
                    current_status: count.status.clone(),
                    allowed_actions: stock_count_allowed_actions(&count.status),
                });
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "stock_count",
                        doc_id: count.id,
                        from_status: Some(&count.status),
                        to_status: "confirmed",
                        event: "confirm",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .stock_ops
                .find_stock_count_by_no(&mut *tx, &count.count_no)
                .await?
                .ok_or_else(|| AppError::Internal("盘点确认后读不到".to_owned()))?;
            let response = stock_count_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "stock_count.confirmed",
                "stock_count",
                Some(count.id),
                json!({
                    "count_no": count.count_no,
                    "posted": posted.len(),
                    "tickets": tickets.len(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_count.confirm",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 缺货工单

    pub async fn list_shortage_tickets(
        &self,
        session: Option<&SessionView>,
        request: &ListShortageTicketsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_ticket_status(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = ShortageTicketFilter {
            status: request.status.clone(),
            warehouse_id: request.warehouse_id,
            order_id: request.order_id,
            scope_warehouse_ids: scope,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .stock_ops
                .list_shortage_tickets(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(stock_shortage_ticket_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 缺货工单联系 / 处理 / 归档（人工确认后才处理订单侧动作；系统不自动取消订单）。
    pub async fn shortage_ticket_action(
        &self,
        session: Option<&SessionView>,
        request: &ShortageTicketActionRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "处理缺货工单")?;
        if !matches!(request.action.as_str(), "contact" | "resolve" | "close") {
            return Err(AppError::Validation(vec![FieldError::new(
                "action",
                "动作只能是 contact / resolve / close",
            )]));
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "ticket_id": request.ticket_id,
            "action": request.action,
            "resolution": request.resolution,
            "to_warehouse_id": request.to_warehouse_id,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "shortage_ticket.action",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let ticket = self
                .stock_ops
                .lock_shortage_ticket(&mut *tx, request.ticket_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, ticket.warehouse_id)?;

            let (to_status, resolved_at) = match request.action.as_str() {
                "contact" => ("contacting".to_owned(), None),
                "close" => ("closed".to_owned(), Some(now)),
                _ => {
                    let resolution = request.resolution.as_deref().ok_or_else(|| {
                        AppError::Validation(vec![FieldError::new(
                            "resolution",
                            "处理工单必须给出处置结论",
                        )])
                    })?;
                    let to_status = match resolution {
                        "reduce" => "resolved_reduce",
                        "cancel" => "resolved_cancel",
                        "transfer" => "resolved_transfer",
                        _ => {
                            return Err(AppError::Validation(vec![FieldError::new(
                                "resolution",
                                "处置结论只能是 reduce / cancel / transfer",
                            )]));
                        }
                    };
                    (to_status.to_owned(), Some(now))
                }
            };

            // `resolved_transfer`：以**订单**为单位把该订单在本仓的全部预留迁到补货仓（评审 B1 / P3-2），
            // 同时回写 `orders.warehouse_id`；本仓已无锁定时 422（不再新建预留行，避免撞「同订单同 SKU 唯一 active」的部分唯一索引）。
            if to_status == "resolved_transfer" {
                let target = request.to_warehouse_id.ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "to_warehouse_id",
                        "换仓补货必须指定目标仓",
                    )])
                })?;
                if target == ticket.warehouse_id {
                    return Err(AppError::TransferSameWarehouse);
                }
                ensure_warehouse_scope(session, target)?;
                self.ensure_active_warehouse(&mut *tx, target).await?;

                let from = WarehouseId::new(ticket.warehouse_id);
                let to = WarehouseId::new(target);
                // 锁序：订单行 → 预留行 → 库存行（sku 升序、仓 id 升序）。
                let order = self
                    .trade
                    .lock_order_by_id(&mut *tx, OrderId::new(ticket.order_id))
                    .await?
                    .ok_or(AppError::NotFound)?;
                if order.warehouse_id.get() != ticket.warehouse_id {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "to_warehouse_id",
                        format!("订单 {} 当前出库仓不是本工单仓库，无法换仓", order.order_no),
                    )]));
                }
                if !matches!(
                    order.status.as_str(),
                    "pending_payment" | "pending_print" | "pending_outbound"
                ) {
                    return Err(AppError::StateConflict {
                        current_status: order.status.clone(),
                        allowed_actions: Vec::new(),
                    });
                }
                let holds = self
                    .inventory
                    .lock_order_holds(&mut *tx, from, &[ticket.order_id])
                    .await?;
                if holds.is_empty() {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "to_warehouse_id",
                        "该订单在本仓已无锁定，无法换仓，请改用其它处置",
                    )]));
                }
                let mut rows_by_sku: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
                for hold in &holds {
                    let entry = rows_by_sku.entry(hold.sku_id).or_default();
                    entry.insert(ticket.warehouse_id);
                    entry.insert(target);
                }
                for (sku_id, warehouses) in &rows_by_sku {
                    let ids: Vec<i64> = warehouses.iter().copied().collect();
                    self.inventory
                        .lock_balance_rows(&mut *tx, SkuId::new(*sku_id), &ids)
                        .await?;
                }
                self.inventory
                    .move_order_holds_for_order(&mut *tx, ticket.order_id, from, to)
                    .await?;
                let moved_order = self
                    .trade
                    .set_order_warehouse(&mut *tx, OrderId::new(ticket.order_id), from, to)
                    .await?;
                if !moved_order {
                    return Err(AppError::StateConflict {
                        current_status: order.status.clone(),
                        allowed_actions: Vec::new(),
                    });
                }
            }

            let moved = self
                .stock_ops
                .mark_shortage_ticket_status(
                    &mut *tx,
                    ticket.id,
                    &ticket.status,
                    &to_status,
                    Some(session.session.user_id.get()),
                    Some(request.result.trim()),
                    resolved_at,
                )
                .await?;
            if !moved {
                return Err(AppError::StateConflict {
                    current_status: ticket.status.clone(),
                    allowed_actions: shortage_ticket_allowed_actions(&ticket.status),
                });
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "stock_shortage_ticket",
                        doc_id: ticket.id,
                        from_status: Some(&ticket.status),
                        to_status: &to_status,
                        event: &request.action,
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(request.result.trim()),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .stock_ops
                .find_shortage_ticket(&mut *tx, ticket.id)
                .await?
                .ok_or_else(|| AppError::Internal("工单处理后读不到".to_owned()))?;
            let response = stock_shortage_ticket_json(&updated);
            self.append_audit(
                &mut *tx,
                session,
                "stock_shortage_ticket.acted",
                "stock_shortage_ticket",
                Some(ticket.id),
                json!({
                    "action": request.action,
                    "resolution": request.resolution,
                    "to_warehouse_id": request.to_warehouse_id,
                    "status": to_status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "shortage_ticket.action",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 调拨

    pub async fn list_transfers(
        &self,
        session: Option<&SessionView>,
        request: &ListTransfersRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_transfer_status(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = TransferFilter {
            from_warehouse_id: request.from_warehouse_id,
            to_warehouse_id: request.to_warehouse_id,
            status: request.status.clone(),
            date_from: parse_date(request.date_from.as_deref(), "date_from")?,
            date_to: parse_date(request.date_to.as_deref(), "date_to")?,
            scope_warehouse_ids: scope,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.stock_ops.list_transfers(&mut *tx, &filter).await?;
            Ok(page_response(
                items
                    .iter()
                    .map(|record| transfer_json(record, session.group.cost_visible()))
                    .collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn transfer_detail(
        &self,
        session: Option<&SessionView>,
        transfer_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let transfer = self
                .stock_ops
                .find_transfer_by_no(&mut *tx, transfer_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_transfer_scope(session, &transfer)?;
            Ok(transfer_json(&transfer, session.group.cost_visible()))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_transfer(
        &self,
        session: Option<&SessionView>,
        request: &CreateStockTransferRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "新建调拨单")?;
        if request.from_warehouse_id == request.to_warehouse_id {
            return Err(AppError::TransferSameWarehouse);
        }
        if request.items.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "调拨至少需要一行商品",
            )]));
        }
        let mut errors: Vec<FieldError> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        let mut sku_ids: Vec<i64> = Vec::new();
        for (index, item) in request.items.iter().enumerate() {
            if item.qty <= 0 {
                errors.push(FieldError::at(index, "qty", "调出数量必须大于 0"));
            }
            if !seen.insert(item.sku_id) {
                errors.push(FieldError::at(index, "sku_id", "同一规格只能一行"));
            }
            sku_ids.push(item.sku_id);
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let now = self.clock.now();
        let business_date = self.resolve_business_date(request.business_date.as_deref(), now)?;
        let hash = quote_version_hash(&json!({
            "from_warehouse_id": request.from_warehouse_id,
            "to_warehouse_id": request.to_warehouse_id,
            "business_date": business_date.format("%Y-%m-%d").to_string(),
            "items": request.items.iter().map(|item| json!({"sku_id": item.sku_id, "qty": item.qty})).collect::<Vec<_>>(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            ensure_warehouse_scope(session, request.from_warehouse_id)?;
            ensure_warehouse_scope(session, request.to_warehouse_id)?;
            self.ensure_active_warehouse(&mut *tx, request.from_warehouse_id)
                .await?;
            self.ensure_active_warehouse(&mut *tx, request.to_warehouse_id)
                .await?;
            self.ensure_active_skus(&mut *tx, &sku_ids).await?;

            let transfer_no = self
                .platform
                .next_document_no(&mut *tx, TRANSFER_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let items: Vec<NewTransferItem> = request
                .items
                .iter()
                .map(|item| NewTransferItem {
                    sku_id: item.sku_id,
                    qty: item.qty,
                })
                .collect();
            let transfer_id = self
                .stock_ops
                .insert_transfer(
                    &mut *tx,
                    &NewTransfer {
                        transfer_no: &transfer_no,
                        from_warehouse_id: request.from_warehouse_id,
                        to_warehouse_id: request.to_warehouse_id,
                        business_date,
                        remark: request.remark.trim(),
                        operator_id: Some(session.session.user_id.get()),
                        source_transfer_id: None,
                        status: "draft",
                        out_confirmed_at: None,
                        received_at: None,
                    },
                    &items,
                )
                .await?;
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "transfer",
                        doc_id: transfer_id,
                        from_status: None,
                        to_status: "draft",
                        event: "create",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let created = self
                .stock_ops
                .find_transfer_by_no(&mut *tx, &transfer_no)
                .await?
                .ok_or_else(|| AppError::Internal("调拨单创建后读不到".to_owned()))?;
            let response = transfer_json(&created, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "transfer.created",
                "transfer",
                Some(transfer_id),
                json!({
                    "transfer_no": transfer_no,
                    "from_warehouse_id": request.from_warehouse_id,
                    "to_warehouse_id": request.to_warehouse_id,
                    "items": items.len(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 调出确认：扣调出仓、记在途、不消耗锁定量（U174 / U175）。
    pub async fn confirm_transfer_out(
        &self,
        session: Option<&SessionView>,
        request: &TransferActionRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "确认调出")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "transfer_no": request.transfer_no,
            "action": "confirm_out",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.confirm_out",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let transfer = self
                .stock_ops
                .lock_transfer_by_no(&mut *tx, &request.transfer_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, transfer.from_warehouse_id)?;
            if transfer.status != "draft" {
                return Err(AppError::StateConflict {
                    current_status: transfer.status.clone(),
                    allowed_actions: transfer_allowed_actions(&transfer.status),
                });
            }
            let items = self
                .stock_ops
                .lock_transfer_items(&mut *tx, transfer.id)
                .await?;
            if items.is_empty() {
                return Err(AppError::Internal("调拨单没有明细".to_owned()));
            }
            // 停用规格复查（评审 P3）：建单后被停用的规格不得继续确认。
            let sku_ids: Vec<i64> = items.iter().map(|item| item.sku_id).collect();
            self.ensure_active_skus(&mut *tx, &sku_ids).await?;
            let mut lines: Vec<TransferOutLine> = items
                .iter()
                .map(|item| TransferOutLine {
                    transfer_item_id: item.id,
                    sku_id: SkuId::new(item.sku_id),
                    qty: item.qty,
                })
                .collect();
            lines.sort_by_key(|line| (line.sku_id.get(), line.transfer_item_id));

            let costs = self
                .inventory
                .transfer_out(
                    &mut *tx,
                    WarehouseId::new(transfer.from_warehouse_id),
                    &lines,
                    session.session.user_id.get(),
                )
                .await?;
            for cost in &costs {
                self.stock_ops
                    .set_transfer_item_cost(
                        &mut *tx,
                        cost.transfer_item_id,
                        cost.unit_cost,
                        cost.amount,
                    )
                    .await?;
            }

            let confirmed = self
                .stock_ops
                .mark_transfer_out_confirmed(&mut *tx, transfer.id, now)
                .await?;
            if !confirmed {
                return Err(AppError::StateConflict {
                    current_status: transfer.status.clone(),
                    allowed_actions: transfer_allowed_actions(&transfer.status),
                });
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "transfer",
                        doc_id: transfer.id,
                        from_status: Some("draft"),
                        to_status: "in_transit",
                        event: "confirm_out",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .stock_ops
                .find_transfer_by_no(&mut *tx, &transfer.transfer_no)
                .await?
                .ok_or_else(|| AppError::Internal("调出确认后读不到".to_owned()))?;
            let response = transfer_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "transfer.out_confirmed",
                "transfer",
                Some(transfer.id),
                json!({
                    "transfer_no": transfer.transfer_no,
                    "lines": costs.len(),
                    "in_transit_base": updated.in_transit_base(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.confirm_out",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 调拨接收：按调出成本入目标仓，未收留在途（U176）。
    pub async fn receive_transfer(
        &self,
        session: Option<&SessionView>,
        request: &ReceiveTransferRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "接收调拨")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "transfer_no": request.transfer_no,
            "action": "receive",
            "items": request.items.iter().map(|item| json!({"sku_id": item.sku_id, "qty": item.qty})).collect::<Vec<_>>(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.receive",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let transfer = self
                .stock_ops
                .lock_transfer_by_no(&mut *tx, &request.transfer_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, transfer.to_warehouse_id)?;
            if !matches!(
                transfer.status.as_str(),
                "in_transit" | "partially_received"
            ) {
                return Err(AppError::StateConflict {
                    current_status: transfer.status.clone(),
                    allowed_actions: transfer_allowed_actions(&transfer.status),
                });
            }
            let items = self
                .stock_ops
                .lock_transfer_items(&mut *tx, transfer.id)
                .await?;
            let by_sku: HashMap<i64, &TransferItemRecord> =
                items.iter().map(|item| (item.sku_id, item)).collect();
            // 停用规格复查（评审 P3）。
            let sku_ids: Vec<i64> = items.iter().map(|item| item.sku_id).collect();
            self.ensure_active_skus(&mut *tx, &sku_ids).await?;

            // 本次接收量：显式指定，或一次接收全部在途。
            let mut plan: Vec<(i64, i64)> = Vec::new();
            if request.items.is_empty() {
                for item in &items {
                    // 评审 P2-3：空 items 只取**未接收过**的明细，避免撞 `ux_movements_transfer_in_item`。
                    if item.qty_received > 0 {
                        continue;
                    }
                    let in_transit = item.in_transit();
                    if in_transit > 0 {
                        plan.push((item.sku_id, in_transit));
                    }
                }
            } else {
                let mut exceeded: Vec<FieldError> = Vec::new();
                let mut seen: HashSet<i64> = HashSet::new();
                for (index, line) in request.items.iter().enumerate() {
                    let Some(item) = by_sku.get(&line.sku_id) else {
                        return Err(AppError::Validation(vec![FieldError::at(
                            index,
                            "sku_id",
                            "该规格不在调拨单内",
                        )]));
                    };
                    if !seen.insert(line.sku_id) {
                        return Err(AppError::Validation(vec![FieldError::at(
                            index,
                            "sku_id",
                            "同一规格只能一行",
                        )]));
                    }
                    if line.qty <= 0 {
                        return Err(AppError::Validation(vec![FieldError::at(
                            index,
                            "qty",
                            "接收数量必须大于 0",
                        )]));
                    }
                    if item.qty_received > 0 {
                        // 同一明细只允许一次接收；剩余在途只能经差异核销关闭。
                        return Err(AppError::StateConflict {
                            current_status: transfer.status.clone(),
                            allowed_actions: vec!["close_variance".to_owned()],
                        });
                    }
                    if line.qty > item.in_transit() {
                        exceeded.push(FieldError::at(
                            index,
                            "qty",
                            format!("超过在途数量 {}", item.in_transit()),
                        ));
                        continue;
                    }
                    plan.push((line.sku_id, line.qty));
                }
                if !exceeded.is_empty() {
                    return Err(AppError::TransferQtyExceeded { details: exceeded });
                }
            }
            if plan.is_empty() {
                return Err(AppError::StateConflict {
                    current_status: transfer.status.clone(),
                    allowed_actions: vec!["close_variance".to_owned()],
                });
            }

            let mut lines: Vec<TransferInLine> = Vec::with_capacity(plan.len());
            for (sku_id, qty) in &plan {
                let item = by_sku
                    .get(sku_id)
                    .copied()
                    .ok_or_else(|| AppError::Internal("接收明细找不到调拨明细".to_owned()))?;
                let amount = (item.unit_cost * Decimal::from(*qty)).round_dp(COST_SCALE);
                lines.push(TransferInLine {
                    transfer_item_id: item.id,
                    sku_id: SkuId::new(*sku_id),
                    qty: *qty,
                    unit_cost: item.unit_cost,
                    amount,
                });
            }
            lines.sort_by_key(|line| (line.sku_id.get(), line.transfer_item_id));

            self.inventory
                .transfer_in(
                    &mut *tx,
                    WarehouseId::new(transfer.to_warehouse_id),
                    &lines,
                    session.session.user_id.get(),
                )
                .await?;
            for line in &lines {
                let applied = self
                    .stock_ops
                    .receive_transfer_item(&mut *tx, line.transfer_item_id, line.qty, line.amount)
                    .await?;
                if !applied {
                    return Err(AppError::StateConflict {
                        current_status: transfer.status.clone(),
                        allowed_actions: vec!["close_variance".to_owned()],
                    });
                }
            }

            let refreshed = self
                .stock_ops
                .lock_transfer_items(&mut *tx, transfer.id)
                .await?;
            let remaining: i64 = refreshed.iter().map(TransferItemRecord::in_transit).sum();
            let next_status = if remaining == 0 {
                "received"
            } else {
                "partially_received"
            };
            let moved = self
                .stock_ops
                .mark_transfer_received(&mut *tx, transfer.id, next_status, now)
                .await?;
            if !moved {
                return Err(AppError::StateConflict {
                    current_status: transfer.status.clone(),
                    allowed_actions: transfer_allowed_actions(&transfer.status),
                });
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "transfer",
                        doc_id: transfer.id,
                        from_status: Some(&transfer.status),
                        to_status: next_status,
                        event: "receive",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .stock_ops
                .find_transfer_by_no(&mut *tx, &transfer.transfer_no)
                .await?
                .ok_or_else(|| AppError::Internal("接收后读不到调拨单".to_owned()))?;
            let response = transfer_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "transfer.received",
                "transfer",
                Some(transfer.id),
                json!({
                    "transfer_no": transfer.transfer_no,
                    "lines": lines.len(),
                    "in_transit_base": updated.in_transit_base(),
                    "status": next_status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.receive",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 调拨差异核销：仅 `loss`（报损出库单冲在途）/ `return`（反向调拨）（C09 / D-M4-16）。
    pub async fn close_transfer_variance(
        &self,
        session: Option<&SessionView>,
        request: &CloseVarianceRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "核销调拨差异")?;
        if !matches!(request.kind.as_str(), "loss" | "return") {
            return Err(AppError::Validation(vec![FieldError::new(
                "kind",
                "差异核销只能是 loss 或 return",
            )]));
        }
        if request.items.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "至少需要核销一行",
            )]));
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "transfer_no": request.transfer_no,
            "action": "variance",
            "kind": request.kind,
            "reason": request.reason.trim(),
            "items": request.items.iter().map(|item| json!({"sku_id": item.sku_id, "qty": item.qty})).collect::<Vec<_>>(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.variance",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let transfer = self
                .stock_ops
                .lock_transfer_by_no(&mut *tx, &request.transfer_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_transfer_scope(session, &transfer)?;
            if !matches!(
                transfer.status.as_str(),
                "in_transit" | "partially_received"
            ) {
                // 在途已归零再核销 = 差异已核销过。
                return Err(AppError::TransferVarianceAlreadyClosed {
                    current_status: transfer.status.clone(),
                    allowed_actions: transfer_allowed_actions(&transfer.status),
                });
            }
            let items = self
                .stock_ops
                .lock_transfer_items(&mut *tx, transfer.id)
                .await?;
            let by_sku: HashMap<i64, &TransferItemRecord> =
                items.iter().map(|item| (item.sku_id, item)).collect();
            // 停用规格复查（评审 P3）。
            let sku_ids: Vec<i64> = items.iter().map(|item| item.sku_id).collect();
            self.ensure_active_skus(&mut *tx, &sku_ids).await?;

            let mut plan: Vec<(&TransferItemRecord, i64)> = Vec::new();
            let mut exceeded: Vec<FieldError> = Vec::new();
            let mut seen: HashSet<i64> = HashSet::new();
            for (index, line) in request.items.iter().enumerate() {
                let Some(item) = by_sku.get(&line.sku_id).copied() else {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "sku_id",
                        "该规格不在调拨单内",
                    )]));
                };
                if !seen.insert(line.sku_id) {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "sku_id",
                        "同一规格只能一行",
                    )]));
                }
                if line.qty <= 0 {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "qty",
                        "核销数量必须大于 0",
                    )]));
                }
                let in_transit = item.in_transit();
                if in_transit == 0 {
                    return Err(AppError::TransferVarianceAlreadyClosed {
                        current_status: transfer.status.clone(),
                        allowed_actions: transfer_allowed_actions(&transfer.status),
                    });
                }
                if line.qty > in_transit {
                    exceeded.push(FieldError::at(
                        index,
                        "qty",
                        format!("超过在途数量 {in_transit}"),
                    ));
                    continue;
                }
                plan.push((item, line.qty));
            }
            if !exceeded.is_empty() {
                return Err(AppError::TransferQtyExceeded { details: exceeded });
            }
            if request.kind == "loss" && request.reason.trim().is_empty() {
                return Err(AppError::OutboundLossReasonRequired {
                    details: vec![FieldError::new("reason", "报损核销必须填写原因")],
                });
            }
            plan.sort_by_key(|(item, _)| (item.sku_id, item.id));

            let business_date = self.shop_tz.business_date(now);
            for (item, qty) in &plan {
                let amount = (item.unit_cost * Decimal::from(*qty)).round_dp(COST_SCALE);
                match request.kind.as_str() {
                    "loss" => {
                        // 先落核销行，再落报损单（`outbounds.source_id` 指向核销行）。
                        let variance_id = self
                            .stock_ops
                            .insert_transfer_variance(
                                &mut *tx,
                                &NewTransferVariance {
                                    transfer_id: transfer.id,
                                    transfer_item_id: item.id,
                                    kind: "loss",
                                    qty: *qty,
                                    amount,
                                    reason: request.reason.trim(),
                                    reverse_transfer_id: None,
                                    created_by: Some(session.session.user_id.get()),
                                },
                            )
                            .await?;
                        let outbound_no = self
                            .platform
                            .next_document_no(&mut *tx, STOCK_OUTBOUND_PREFIX, business_date)
                            .await?
                            .as_str()
                            .to_owned();
                        let outbound_id = self
                            .outbounds
                            .insert_stock_outbound(
                                &mut *tx,
                                &NewStockOutbound {
                                    outbound_no: &outbound_no,
                                    warehouse_id: transfer.to_warehouse_id,
                                    kind: "loss",
                                    reason: request.reason.trim(),
                                    source_type: Some("transfer_variance"),
                                    source_id: Some(variance_id),
                                },
                                &[NewStockOutboundItem {
                                    sku_id: item.sku_id,
                                    qty: *qty,
                                }],
                            )
                            .await?;
                        let created = self
                            .outbounds
                            .find_stock_outbound_by_no(&mut *tx, &outbound_no)
                            .await?
                            .ok_or_else(|| {
                                AppError::Internal("差异报损单创建后读不到".to_owned())
                            })?;
                        for outbound_item in &created.items {
                            self.outbounds
                                .set_stock_outbound_item_cost(
                                    &mut *tx,
                                    outbound_item.id,
                                    item.unit_cost,
                                    amount,
                                )
                                .await?;
                        }
                        let confirmed = self
                            .outbounds
                            .mark_stock_outbound_confirmed(
                                &mut *tx,
                                outbound_id,
                                amount,
                                session.session.user_id.get(),
                                now,
                            )
                            .await?;
                        if !confirmed {
                            return Err(AppError::StateConflict {
                                current_status: "draft".to_owned(),
                                allowed_actions: stock_outbound_allowed_actions("draft"),
                            });
                        }
                        // 评审 P2-1：差异报损单不动余额，但补零数量流水让「单据 ↔ 流水」可 1:1 勾稽。
                        for outbound_item in &created.items {
                            self.inventory
                                .post_variance_loss_marker(
                                    &mut *tx,
                                    WarehouseId::new(transfer.to_warehouse_id),
                                    outbound_item.id,
                                    SkuId::new(outbound_item.sku_id),
                                    request.reason.trim(),
                                    session.session.user_id.get(),
                                )
                                .await?;
                        }
                    }
                    _ => {
                        // return：生成反向调拨把在途退回原调出仓（`transfer_in` 流水）。
                        let reverse_no = self
                            .platform
                            .next_document_no(&mut *tx, TRANSFER_PREFIX, business_date)
                            .await?
                            .as_str()
                            .to_owned();
                        let reverse_id = self
                            .stock_ops
                            .insert_transfer(
                                &mut *tx,
                                &NewTransfer {
                                    transfer_no: &reverse_no,
                                    from_warehouse_id: transfer.to_warehouse_id,
                                    to_warehouse_id: transfer.from_warehouse_id,
                                    business_date,
                                    remark: request.reason.trim(),
                                    operator_id: Some(session.session.user_id.get()),
                                    source_transfer_id: Some(transfer.id),
                                    status: "received",
                                    out_confirmed_at: Some(now),
                                    received_at: Some(now),
                                },
                                &[NewTransferItem {
                                    sku_id: item.sku_id,
                                    qty: *qty,
                                }],
                            )
                            .await?;
                        let reverse_items = self
                            .stock_ops
                            .lock_transfer_items(&mut *tx, reverse_id)
                            .await?;
                        let reverse_item = reverse_items
                            .iter()
                            .find(|row| row.sku_id == item.sku_id)
                            .ok_or_else(|| AppError::Internal("反向调拨明细读不到".to_owned()))?;
                        self.stock_ops
                            .set_transfer_item_cost(
                                &mut *tx,
                                reverse_item.id,
                                item.unit_cost,
                                amount,
                            )
                            .await?;
                        self.inventory
                            .transfer_in(
                                &mut *tx,
                                WarehouseId::new(transfer.from_warehouse_id),
                                &[TransferInLine {
                                    transfer_item_id: reverse_item.id,
                                    sku_id: SkuId::new(item.sku_id),
                                    qty: *qty,
                                    unit_cost: item.unit_cost,
                                    amount,
                                }],
                                session.session.user_id.get(),
                            )
                            .await?;
                        self.stock_ops
                            .insert_transfer_variance(
                                &mut *tx,
                                &NewTransferVariance {
                                    transfer_id: transfer.id,
                                    transfer_item_id: item.id,
                                    kind: "return",
                                    qty: *qty,
                                    amount,
                                    reason: request.reason.trim(),
                                    reverse_transfer_id: Some(reverse_id),
                                    created_by: Some(session.session.user_id.get()),
                                },
                            )
                            .await?;
                    }
                }

                let applied = self
                    .stock_ops
                    .add_transfer_item_variance(&mut *tx, item.id, *qty)
                    .await?;
                if !applied {
                    return Err(AppError::TransferQtyExceeded {
                        details: vec![FieldError::new("qty", "超过在途数量")],
                    });
                }
            }

            let refreshed = self
                .stock_ops
                .lock_transfer_items(&mut *tx, transfer.id)
                .await?;
            let remaining: i64 = refreshed.iter().map(TransferItemRecord::in_transit).sum();
            let mut next_status = transfer.status.clone();
            if remaining == 0 {
                let closed = self
                    .stock_ops
                    .mark_transfer_variance_closed(&mut *tx, transfer.id, now)
                    .await?;
                if !closed {
                    return Err(AppError::StateConflict {
                        current_status: transfer.status.clone(),
                        allowed_actions: transfer_allowed_actions(&transfer.status),
                    });
                }
                next_status = "closed".to_owned();
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "transfer",
                        doc_id: transfer.id,
                        from_status: Some(&transfer.status),
                        to_status: &next_status,
                        event: "variance",
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(request.reason.trim()),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .stock_ops
                .find_transfer_by_no(&mut *tx, &transfer.transfer_no)
                .await?
                .ok_or_else(|| AppError::Internal("核销后读不到调拨单".to_owned()))?;
            let response = transfer_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "transfer.variance_closed",
                "transfer",
                Some(transfer.id),
                json!({
                    "transfer_no": transfer.transfer_no,
                    "kind": request.kind,
                    "lines": plan.len(),
                    "in_transit_base": updated.in_transit_base(),
                    "status": next_status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "transfer.variance",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 在途与超期异常清单（只读）。
    pub async fn list_in_transit(
        &self,
        session: Option<&SessionView>,
        request: &ListInTransitRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = InTransitFilter {
            warehouse_id: request.warehouse_id,
            scope_warehouse_ids: scope,
            overdue_only: request.overdue_only,
            now: self.clock.now(),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.stock_ops.list_in_transit(&mut *tx, &filter).await?;
            Ok(page_response(
                items.iter().map(in_transit_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 报损 / 其他出库

    pub async fn list_stock_outbounds(
        &self,
        session: Option<&SessionView>,
        request: &ListStockOutboundsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_outbound_kind(request.kind.as_deref())?;
        validate_outbound_status(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let (created_from, created_to) =
            self.created_range(request.date_from.as_deref(), request.date_to.as_deref())?;
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = StockOutboundFilter {
            warehouse_id: request.warehouse_id,
            kind: request.kind.clone(),
            status: request.status.clone(),
            created_from,
            created_to,
            scope_warehouse_ids: scope,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .outbounds
                .list_stock_outbounds(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items
                    .iter()
                    .map(|record| stock_outbound_json(record, session.group.cost_visible()))
                    .collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn stock_outbound_detail(
        &self,
        session: Option<&SessionView>,
        outbound_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .outbounds
                .find_stock_outbound_by_no(&mut *tx, outbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, record.warehouse_id)?;
            Ok(stock_outbound_json(&record, session.group.cost_visible()))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_stock_outbound(
        &self,
        session: Option<&SessionView>,
        request: &CreateStockOutboundRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "新建报损/其他出库")?;
        if !matches!(request.kind.as_str(), "loss" | "other") {
            return Err(AppError::Validation(vec![FieldError::new(
                "kind",
                "出库类型只能是 loss 或 other",
            )]));
        }
        if request.reason.trim().is_empty() {
            return Err(AppError::OutboundLossReasonRequired {
                details: vec![FieldError::new("reason", "报损或调整出库必须填写原因")],
            });
        }
        if request.items.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "出库至少需要一行商品",
            )]));
        }
        let mut errors: Vec<FieldError> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        let mut sku_ids: Vec<i64> = Vec::new();
        for (index, item) in request.items.iter().enumerate() {
            if item.qty <= 0 {
                errors.push(FieldError::at(index, "qty", "出库数量必须大于 0"));
            }
            if !seen.insert(item.sku_id) {
                errors.push(FieldError::at(index, "sku_id", "同一规格只能一行"));
            }
            sku_ids.push(item.sku_id);
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "warehouse_id": request.warehouse_id,
            "kind": request.kind,
            "reason": request.reason.trim(),
            "items": request.items.iter().map(|item| json!({"sku_id": item.sku_id, "qty": item.qty})).collect::<Vec<_>>(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_outbound.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            ensure_warehouse_scope(session, request.warehouse_id)?;
            self.ensure_active_warehouse(&mut *tx, request.warehouse_id)
                .await?;
            self.ensure_active_skus(&mut *tx, &sku_ids).await?;

            let business_date = self.shop_tz.business_date(now);
            let outbound_no = self
                .platform
                .next_document_no(&mut *tx, STOCK_OUTBOUND_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let items: Vec<NewStockOutboundItem> = request
                .items
                .iter()
                .map(|item| NewStockOutboundItem {
                    sku_id: item.sku_id,
                    qty: item.qty,
                })
                .collect();
            let outbound_id = self
                .outbounds
                .insert_stock_outbound(
                    &mut *tx,
                    &NewStockOutbound {
                        outbound_no: &outbound_no,
                        warehouse_id: request.warehouse_id,
                        kind: &request.kind,
                        reason: request.reason.trim(),
                        source_type: None,
                        source_id: None,
                    },
                    &items,
                )
                .await?;
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "stock_outbound",
                        doc_id: outbound_id,
                        from_status: None,
                        to_status: "draft",
                        event: "create",
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(request.reason.trim()),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let created = self
                .outbounds
                .find_stock_outbound_by_no(&mut *tx, &outbound_no)
                .await?
                .ok_or_else(|| AppError::Internal("出库单创建后读不到".to_owned()))?;
            let response = stock_outbound_json(&created, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "stock_outbound.created",
                "stock_outbound",
                Some(outbound_id),
                json!({
                    "outbound_no": outbound_no,
                    "kind": request.kind,
                    "items": items.len(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_outbound.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 确认报损 / 其他出库：按当前均价扣减，流水 `loss_out` / `adjust_out`（U178）。
    pub async fn confirm_stock_outbound(
        &self,
        session: Option<&SessionView>,
        request: &StockOutboundActionRequest,
    ) -> Result<StockOpsResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_stock_permission(session)?;
        validate_idempotency_key(&request.idempotency_key, "确认报损/其他出库")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "outbound_no": request.outbound_no,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_outbound.confirm",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(StockOpsResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let outbound = self
                .outbounds
                .lock_stock_outbound_by_no(&mut *tx, &request.outbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, outbound.warehouse_id)?;
            if outbound.status != "draft" {
                return Err(AppError::StateConflict {
                    current_status: outbound.status.clone(),
                    allowed_actions: stock_outbound_allowed_actions(&outbound.status),
                });
            }
            if outbound.reason.trim().is_empty() {
                return Err(AppError::OutboundLossReasonRequired {
                    details: vec![FieldError::new("reason", "报损或调整出库必须填写原因")],
                });
            }
            // 停用规格复查（评审 P3）。
            let sku_ids: Vec<i64> = outbound.items.iter().map(|item| item.sku_id).collect();
            self.ensure_active_skus(&mut *tx, &sku_ids).await?;
            let mut lines: Vec<StockOutboundPostLine> = outbound
                .items
                .iter()
                .map(|item| StockOutboundPostLine {
                    outbound_item_id: item.id,
                    sku_id: SkuId::new(item.sku_id),
                    qty: item.qty,
                })
                .collect();
            lines.sort_by_key(|line| (line.sku_id.get(), line.outbound_item_id));

            let movement_kind = if outbound.kind == "loss" {
                "loss_out"
            } else {
                "adjust_out"
            };
            let costs = self
                .inventory
                .stock_outbound_post(
                    &mut *tx,
                    WarehouseId::new(outbound.warehouse_id),
                    movement_kind,
                    outbound.reason.trim(),
                    &lines,
                    session.session.user_id.get(),
                )
                .await?;
            let mut total_cost = Decimal::ZERO;
            for cost in &costs {
                total_cost += cost.amount;
                self.outbounds
                    .set_stock_outbound_item_cost(
                        &mut *tx,
                        cost.outbound_item_id,
                        cost.unit_cost,
                        cost.amount,
                    )
                    .await?;
            }

            let confirmed = self
                .outbounds
                .mark_stock_outbound_confirmed(
                    &mut *tx,
                    outbound.id,
                    total_cost,
                    session.session.user_id.get(),
                    now,
                )
                .await?;
            if !confirmed {
                return Err(AppError::StateConflict {
                    current_status: outbound.status.clone(),
                    allowed_actions: stock_outbound_allowed_actions(&outbound.status),
                });
            }
            self.stock_ops
                .insert_doc_status_log(
                    &mut *tx,
                    &NewStockDocLog {
                        doc_type: "stock_outbound",
                        doc_id: outbound.id,
                        from_status: Some("draft"),
                        to_status: "confirmed",
                        event: "confirm",
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(outbound.reason.trim()),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .outbounds
                .find_stock_outbound_by_no(&mut *tx, &outbound.outbound_no)
                .await?
                .ok_or_else(|| AppError::Internal("出库确认后读不到".to_owned()))?;
            let response = stock_outbound_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "stock_outbound.confirmed",
                "stock_outbound",
                Some(outbound.id),
                json!({
                    "outbound_no": outbound.outbound_no,
                    "kind": outbound.kind,
                    "total_cost": total_cost.to_string(),
                    "lines": costs.len(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "stock_outbound.confirm",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(StockOpsResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 损耗指标

    /// 损耗指标（报损单列，不进货品毛利；`cost.view` + `can_view_cost` 双条件）。
    pub async fn loss_summary(
        &self,
        session: Option<&SessionView>,
        request: &LossSummaryRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if session.session.identity_kind == IdentityKind::Customer || !session.group.cost_visible()
        {
            return Err(AppError::Forbidden);
        }
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let month = match request
            .month
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            Some(text) => Some(
                NaiveDate::parse_from_str(&format!("{text}-01"), "%Y-%m-%d").map_err(|_| {
                    AppError::Validation(vec![FieldError::new("month", "月份格式必须为 YYYY-MM")])
                })?,
            ),
            None => None,
        };
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = LossSummaryFilter {
            warehouse_id: request.warehouse_id,
            month,
            scope_warehouse_ids: scope,
            tz_offset_minutes: self.shop_tz.offset_minutes(),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.stock_ops.list_loss_summary(&mut *tx, &filter).await?;
            Ok(page_response(
                items.iter().map(loss_summary_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 内部

    /// 仓库必须存在且启用（`CatalogFacade::warehouses` 只返回启用中的仓库）。
    async fn ensure_active_warehouse(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: i64,
    ) -> Result<(), AppError> {
        let warehouses = self.catalog.warehouses(tx).await?;
        if warehouses
            .iter()
            .any(|warehouse| warehouse.warehouse_id == warehouse_id)
        {
            return Ok(());
        }
        Err(AppError::Validation(vec![FieldError::new(
            "warehouse_id",
            "仓库不存在或已停用",
        )]))
    }

    /// 停用规格 / 商品拦截（M4-07 N3 收口）：新建单据引用的规格必须启用。
    async fn ensure_active_skus(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_ids: &[i64],
    ) -> Result<(), AppError> {
        if sku_ids.is_empty() {
            return Ok(());
        }
        let statuses = self.catalog.sku_statuses(tx, sku_ids).await?;
        let found: HashMap<i64, &b2b_modules::SkuStatusRef> =
            statuses.iter().map(|sku| (sku.sku_id, sku)).collect();
        let mut errors: Vec<FieldError> = Vec::new();
        for sku_id in sku_ids {
            match found.get(sku_id) {
                None => errors.push(FieldError::new("sku_id", format!("规格 {sku_id} 不存在"))),
                Some(sku) if !sku.is_active() => errors.push(FieldError::new(
                    "sku_id",
                    format!("规格 {} 已停用（规格或商品）", sku.code),
                )),
                Some(_) => {}
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(AppError::Validation(errors))
        }
    }

    /// 业务日：缺省取店铺时区当天。
    fn resolve_business_date(
        &self,
        raw: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<NaiveDate, AppError> {
        match parse_date(raw, "business_date")? {
            Some(date) => Ok(date),
            None => Ok(self.shop_tz.business_date(now)),
        }
    }

    /// 列表日期筛选：店铺时区业务日 → UTC 半开区间 `[from, to)`。
    fn created_range(
        &self,
        date_from: Option<&str>,
        date_to: Option<&str>,
    ) -> Result<CreatedRange, AppError> {
        let from = parse_date(date_from, "date_from")?;
        let to = parse_date(date_to, "date_to")?;
        let start = from.and_then(|date| self.shop_tz.business_day_start_utc(date));
        let end = to
            .and_then(|date| date.succ_opt())
            .and_then(|next| self.shop_tz.business_day_start_utc(next));
        Ok((start, end))
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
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

/// 库存作业授权项判定：必须是非客户身份且持有 `stock.operate`。
fn ensure_stock_permission(session: &SessionView) -> Result<(), AppError> {
    ensure_finance_permission(session, STOCK_OPERATE)
}

/// 仓库范围判定（空集合 fail-closed 403）。
fn ensure_warehouse_scope(session: &SessionView, warehouse_id: i64) -> Result<(), AppError> {
    if let Some(ids) = session.group.data.visible_warehouses() {
        if ids.is_empty() || !ids.contains(&warehouse_id) {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

/// 调拨单范围：调出仓或调入仓任一可见即可（单据跨两仓）。
fn ensure_transfer_scope(
    session: &SessionView,
    transfer: &b2b_modules::TransferRecord,
) -> Result<(), AppError> {
    if let Some(ids) = session.group.data.visible_warehouses() {
        if ids.is_empty()
            || (!ids.contains(&transfer.from_warehouse_id)
                && !ids.contains(&transfer.to_warehouse_id))
        {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

fn scope_warehouses(session: &SessionView) -> Option<Vec<i64>> {
    session.group.data.visible_warehouses().map(<[i64]>::to_vec)
}

fn validate_idempotency_key(key: &str, action: &str) -> Result<(), AppError> {
    if key.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            format!("{action}必须携带幂等键"),
        )]));
    }
    Ok(())
}

fn validate_count_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(
            status,
            "draft" | "counting" | "pending_disposition" | "confirmed"
        ) {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "盘点单状态非法",
            )]));
        }
    }
    Ok(())
}

fn validate_ticket_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(
            status,
            "open"
                | "contacting"
                | "resolved_reduce"
                | "resolved_cancel"
                | "resolved_transfer"
                | "closed"
        ) {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "缺货工单状态非法",
            )]));
        }
    }
    Ok(())
}

fn validate_transfer_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(
            status,
            "draft" | "in_transit" | "partially_received" | "received" | "closed"
        ) {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "调拨单状态非法",
            )]));
        }
    }
    Ok(())
}

fn validate_outbound_kind(kind: Option<&str>) -> Result<(), AppError> {
    if let Some(kind) = kind {
        if !matches!(kind, "loss" | "other") {
            return Err(AppError::Validation(vec![FieldError::new(
                "kind",
                "出库类型只能是 loss 或 other",
            )]));
        }
    }
    Ok(())
}

fn validate_outbound_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "draft" | "confirmed") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "出库单状态非法",
            )]));
        }
    }
    Ok(())
}

/// 解析 `scope_ref` 中的规格 id 列表（`scope=sku`）。
fn parse_scope_skus(scope_ref: &str) -> Result<Vec<i64>, AppError> {
    let mut ids: Vec<i64> = Vec::new();
    for part in scope_ref
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let id = part
            .parse::<i64>()
            .map_err(|_| AppError::Internal(format!("盘点范围规格 id 非法：{part}")))?;
        ids.push(id);
    }
    if ids.is_empty() {
        return Err(AppError::Internal("盘点范围缺少规格".to_owned()));
    }
    Ok(ids)
}

/// 解析 `scope_ref` 中的分类 id（`scope=category`）。
fn parse_scope_category(scope_ref: &str) -> Result<i64, AppError> {
    scope_ref
        .strip_prefix("category:")
        .and_then(|text| text.trim().parse::<i64>().ok())
        .ok_or_else(|| AppError::Internal(format!("盘点范围分类 id 非法：{scope_ref}")))
}

fn page_response(items: Vec<Value>, page: i64, page_size: i64, total: i64) -> Value {
    json!({
        "items": items,
        "page": {"page": page, "page_size": page_size, "total": total},
    })
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "库存作业用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
