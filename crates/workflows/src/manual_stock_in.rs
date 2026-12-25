//! 手工入库单用例（B3/S13，无采购来源）。
//!
//! - 授权：S13 明确不新增授权项——建单/确认复用 `stock.operate`（影响库存），
//!   列表/详情复用 `purchase.view`；路由与工作流双层 `IdentityKind::Staff` 守卫
//!   （非 Staff 403，路由层独立事务写 `access.denied`）；
//! - 成本必填：`unit_cost_cent` 缺失/非正 → 422 字段级（库层 CHECK 兜底）；
//! - 取号：`next_document_no('SG', business_date)` 与建单同事务（取号失败不回收）；
//! - 确认：同事务写库存流水与库存余额（经 `InventoryFacade`）并条件更新
//!   `draft → confirmed`；重复确认 409 平铺 `current_status`（`confirmed`）+ 空 `allowed_actions`；
//! - 成本红线：响应成本字段按 `cost_visible()`（`can_view_cost` 且 `cost.view`）双条件下发；
//! - 幂等：建单/确认均要求 `Idempotency-Key`，同键同体重放缓存响应（不重复写审计与库存流水），
//!   同键异体 409 `IDEMPOTENCY_KEY_REUSED`；
//! - 手工入库不生成 `purchase_receipts`、不进供应商往来与应付；不定义作废/冲销端点（S13）。
//!
//! 锁序（AGENTS.md R3 / B3/S13）：确认 = 手工入库单（`FOR UPDATE`）→ 库存行
//! （`sku_id` 升序、同 SKU 内 `item_id` 升序）→ 流水；建单只 INSERT 单据（取号行锁在单据插入前），
//! 不申请采购/供应商/订单锁。

use std::collections::HashMap;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone, SkuId, TransactionHandle, WarehouseId};
use b2b_modules::{
    AuditEntry, AuditResult, CatalogFacade, IdempotencyOutcome, IdentityKind, InventoryFacade,
    MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE, MAX_MANUAL_STOCK_IN_UNIT_COST_CENT, ManualStockInFacade,
    ManualStockInFilter, ManualStockInLine, ManualStockInOrderRecord, NewManualStockInItem,
    NewManualStockInOrder, PlatformFacade, SessionView, is_valid_manual_stock_in_doc_no,
    manual_stock_in_json,
};
use serde_json::{Value, json};
use tracing::warn;

use crate::collection::{normalize_page, parse_date};
use crate::purchase::PURCHASE_VIEW;
use crate::stock_ops::STOCK_OPERATE;

/// 手工入库单号前缀（两位大写，document_sequence 口径内；S13 示例 `SG`）。
pub const MANUAL_STOCK_IN_PREFIX: &str = "SG";

/// 幂等结果。
#[derive(Debug, Clone)]
pub struct ManualStockInResult {
    pub replayed: bool,
    pub response: Value,
}

/// 新建手工入库明细入参（缺失字段以 `None` 进入工作流做字段级 422）。
#[derive(Debug, Clone)]
pub struct CreateManualStockInItem {
    pub sku_unit_id: Option<i64>,
    pub qty_base: Option<i64>,
    pub unit_cost_cent: Option<i64>,
}

/// 新建手工入库单请求。
#[derive(Debug, Clone)]
pub struct CreateManualStockInRequest {
    pub warehouse_id: Option<i64>,
    pub business_date: Option<String>,
    pub remark: String,
    pub items: Vec<CreateManualStockInItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 手工入库单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListManualStockInsRequest {
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 确认手工入库单请求。
#[derive(Debug, Clone)]
pub struct ConfirmManualStockInRequest {
    pub doc_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 手工入库单用例。
#[derive(Clone)]
pub struct ManualStockInWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    manual_stock_ins: Arc<ManualStockInFacade>,
    inventory: Arc<InventoryFacade>,
    catalog: Arc<CatalogFacade>,
}

impl ManualStockInWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        manual_stock_ins: Arc<ManualStockInFacade>,
        inventory: Arc<InventoryFacade>,
        catalog: Arc<CatalogFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            manual_stock_ins,
            inventory,
            catalog,
        }
    }

    /// 分页列表（`GET /admin/manual-stock-ins`，`purchase.view`）。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &ListManualStockInsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, PURCHASE_VIEW)?;
        validate_status(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let date_from = parse_date(request.date_from.as_deref(), "date_from")?;
        let date_to = parse_date(request.date_to.as_deref(), "date_to")?;
        let scope = scope_warehouses(session);
        if scope.as_ref().is_some_and(Vec::is_empty) {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = ManualStockInFilter {
            warehouse_id: request.warehouse_id,
            status: request.status.clone(),
            date_from,
            date_to,
            scope_warehouse_ids: scope,
            page,
            page_size,
        };
        let cost_visible = session.group.cost_visible();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (orders, total) = self.manual_stock_ins.list_orders(&mut *tx, &filter).await?;
            Ok(page_response(
                orders
                    .iter()
                    .map(|order| manual_stock_in_json(order, cost_visible))
                    .collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 详情（`GET /admin/manual-stock-ins/{doc_no}`，`purchase.view`）。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        doc_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, PURCHASE_VIEW)?;
        let doc_no = doc_no.trim();
        if !is_valid_manual_stock_in_doc_no(doc_no) {
            return Err(AppError::NotFound);
        }
        let cost_visible = session.group.cost_visible();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let order = self
                .manual_stock_ins
                .find_order_by_no(&mut *tx, doc_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, order.warehouse_id)?;
            Ok(manual_stock_in_json(&order, cost_visible))
        }
        .await;
        finish(tx, result).await
    }

    /// 建单（`POST /admin/manual-stock-ins`，`stock.operate`，幂等键必填）。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        request: &CreateManualStockInRequest,
    ) -> Result<ManualStockInResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, STOCK_OPERATE)?;
        validate_idempotency_key(&request.idempotency_key, "新建手工入库单")?;

        let now = self.clock.now();
        let business_date = match parse_date(request.business_date.as_deref(), "business_date")? {
            Some(date) => date,
            None => self.shop_tz.business_date(now),
        };
        let remark = request.remark.trim();
        let warehouse_id = request.warehouse_id.filter(|id| *id > 0).ok_or_else(|| {
            AppError::Validation(vec![FieldError::new(
                "warehouse_id",
                "仓库必填且必须为正整数",
            )])
        })?;

        let mut errors: Vec<FieldError> = Vec::new();
        if remark.chars().count() > 500 {
            errors.push(FieldError::new("remark", "备注不超过 500 字"));
        }
        if remark.contains('\0') {
            errors.push(FieldError::new("remark", "备注不得包含空字符"));
        }
        if request.items.is_empty() {
            errors.push(FieldError::new("items", "手工入库至少需要一行商品"));
        }

        struct ValidatedItem {
            sku_unit_id: i64,
            qty_base: i64,
            unit_cost_cent: i64,
            amount_cent: i64,
        }
        let mut validated: Vec<ValidatedItem> = Vec::with_capacity(request.items.len());
        let mut seen_units: HashMap<i64, usize> = HashMap::new();
        let mut total_qty_base: i64 = 0;
        let mut total_cost_cent: i64 = 0;

        for (index, item) in request.items.iter().enumerate() {
            let sku_unit_id = match item.sku_unit_id.filter(|id| *id > 0) {
                Some(id) => id,
                None => {
                    errors.push(FieldError::at(
                        index,
                        "sku_unit_id",
                        "销售单位必填且必须为正整数",
                    ));
                    continue;
                }
            };
            let qty_base = match item.qty_base.filter(|qty| *qty > 0) {
                Some(qty) => qty,
                None => {
                    errors.push(FieldError::at(index, "qty_base", "入库数量必须大于 0"));
                    continue;
                }
            };
            if qty_base > MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE {
                errors.push(FieldError::at(
                    index,
                    "qty_base",
                    format!("单行入库数量不能超过 {MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE}"),
                ));
                continue;
            }
            let Some(unit_cost_cent) = item.unit_cost_cent.filter(|cost| *cost > 0) else {
                errors.push(FieldError::at(
                    index,
                    "unit_cost_cent",
                    "成本单价必填且必须大于 0",
                ));
                continue;
            };
            if unit_cost_cent > MAX_MANUAL_STOCK_IN_UNIT_COST_CENT {
                errors.push(FieldError::at(
                    index,
                    "unit_cost_cent",
                    format!("单行成本单价不能超过 {MAX_MANUAL_STOCK_IN_UNIT_COST_CENT}"),
                ));
                continue;
            }
            if let Some(first) = seen_units.insert(sku_unit_id, index) {
                errors.push(FieldError::at(
                    index,
                    "sku_unit_id",
                    format!(
                        "同一入库单内销售单位不可重复（首次出现在第 {} 行）",
                        first + 1
                    ),
                ));
                continue;
            }
            let Some(amount_cent) = qty_base.checked_mul(unit_cost_cent) else {
                errors.push(FieldError::at(index, "amount_cent", "金额计算溢出"));
                continue;
            };
            let Some(next_qty) = total_qty_base.checked_add(qty_base) else {
                errors.push(FieldError::at(index, "qty_base", "数量合计溢出"));
                continue;
            };
            let Some(next_cost) = total_cost_cent.checked_add(amount_cent) else {
                errors.push(FieldError::at(index, "unit_cost_cent", "成本合计溢出"));
                continue;
            };
            total_qty_base = next_qty;
            total_cost_cent = next_cost;
            validated.push(ValidatedItem {
                sku_unit_id,
                qty_base,
                unit_cost_cent,
                amount_cent,
            });
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }

        let hash = quote_version_hash(&json!({
            "warehouse_id": warehouse_id,
            "business_date": business_date.format("%Y-%m-%d").to_string(),
            "remark": remark,
            "items": validated.iter().map(|item| json!({
                "sku_unit_id": item.sku_unit_id,
                "qty_base": item.qty_base,
                "unit_cost_cent": item.unit_cost_cent,
            })).collect::<Vec<_>>(),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "manual_stock_in.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    let response = self
                        .replay_response(&mut *tx, session, &response_body)
                        .await?;
                    return Ok(ManualStockInResult {
                        replayed: true,
                        response,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            ensure_warehouse_scope(session, warehouse_id)?;
            self.ensure_active_warehouse(&mut *tx, warehouse_id).await?;

            // 单位 → 规格解析与停用拦截（停用规格/商品 422，与库存作业/采购建单同口径）。
            let unit_ids: Vec<i64> = validated.iter().map(|item| item.sku_unit_id).collect();
            let units = self.catalog.sku_units_by_ids(&mut *tx, &unit_ids).await?;
            let units_by_id: HashMap<i64, _> = units
                .into_iter()
                .map(|unit| (unit.sku_unit_id.get(), unit))
                .collect();
            let mut unit_errors: Vec<FieldError> = Vec::new();
            let mut sku_ids: Vec<i64> = Vec::new();
            for (index, item) in validated.iter().enumerate() {
                match units_by_id.get(&item.sku_unit_id) {
                    Some(unit) => {
                        if !sku_ids.contains(&unit.sku_id.get()) {
                            sku_ids.push(unit.sku_id.get());
                        }
                    }
                    None => unit_errors.push(FieldError::at(
                        index,
                        "sku_unit_id",
                        format!("销售单位 {} 不存在", item.sku_unit_id),
                    )),
                }
            }
            if !unit_errors.is_empty() {
                return Err(AppError::Validation(unit_errors));
            }
            let statuses = self.catalog.sku_statuses(&mut *tx, &sku_ids).await?;
            let status_by_sku: HashMap<i64, _> = statuses
                .iter()
                .map(|status| (status.sku_id, status))
                .collect();
            let mut sku_errors: Vec<FieldError> = Vec::new();
            for (index, item) in validated.iter().enumerate() {
                let sku_id = units_by_id
                    .get(&item.sku_unit_id)
                    .map(|unit| unit.sku_id.get())
                    .unwrap_or(0);
                match status_by_sku.get(&sku_id) {
                    Some(status) if status.is_active() => {}
                    Some(status) => sku_errors.push(FieldError::at(
                        index,
                        "sku_unit_id",
                        format!("规格 {} 已停用（规格或商品）", status.code),
                    )),
                    None => sku_errors.push(FieldError::at(
                        index,
                        "sku_unit_id",
                        format!("规格 {sku_id} 不存在"),
                    )),
                }
            }
            if !sku_errors.is_empty() {
                return Err(AppError::Validation(sku_errors));
            }

            let doc_no = self
                .platform
                .next_document_no(&mut *tx, MANUAL_STOCK_IN_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let new_items: Vec<NewManualStockInItem> = validated
                .iter()
                .map(|item| NewManualStockInItem {
                    sku_unit_id: item.sku_unit_id,
                    qty_base: item.qty_base,
                    unit_cost_cent: item.unit_cost_cent,
                    amount_cent: item.amount_cent,
                })
                .collect();
            let order_id = self
                .manual_stock_ins
                .insert_order(
                    &mut *tx,
                    &NewManualStockInOrder {
                        doc_no: &doc_no,
                        warehouse_id,
                        business_date,
                        operator_id: Some(session.session.user_id.get()),
                        remark,
                        total_qty_base,
                        total_cost_cent,
                    },
                    &new_items,
                )
                .await?;
            let record = self
                .manual_stock_ins
                .find_order_by_no(&mut *tx, &doc_no)
                .await?
                .ok_or_else(|| AppError::Internal("手工入库单落库后读不到".to_owned()))?;
            let response = manual_stock_in_json(&record, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "manual_stock_in.created",
                Some(order_id),
                audit_payload(&record),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "manual_stock_in.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(ManualStockInResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 确认入库（`POST /admin/manual-stock-ins/{doc_no}/confirm`，`stock.operate`，幂等键必填）。
    pub async fn confirm(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmManualStockInRequest,
    ) -> Result<ManualStockInResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, STOCK_OPERATE)?;
        validate_idempotency_key(&request.idempotency_key, "确认手工入库")?;
        let doc_no = request.doc_no.trim();
        if !is_valid_manual_stock_in_doc_no(doc_no) {
            return Err(AppError::NotFound);
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "doc_no": doc_no,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "manual_stock_in.confirm",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    let response = self
                        .replay_response(&mut *tx, session, &response_body)
                        .await?;
                    return Ok(ManualStockInResult {
                        replayed: true,
                        response,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let order = self
                .manual_stock_ins
                .lock_order_by_no(&mut *tx, doc_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_warehouse_scope(session, order.warehouse_id)?;
            if order.status != "draft" {
                return Err(AppError::ReceiptAlreadyConfirmed {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if order.items.is_empty() {
                return Err(AppError::Internal(
                    "手工入库单缺少明细，无法确认".to_owned(),
                ));
            }

            let mut lines: Vec<ManualStockInLine> = order
                .items
                .iter()
                .map(|item| ManualStockInLine {
                    item_id: item.id,
                    sku_id: SkuId::new(item.sku_id),
                    qty_base: item.qty_base,
                    unit_cost_cent: item.unit_cost_cent,
                    amount_cent: item.amount_cent,
                })
                .collect();
            lines.sort_by_key(|line| (line.sku_id.get(), line.item_id));
            self.inventory
                .manual_stock_in(
                    &mut *tx,
                    WarehouseId::new(order.warehouse_id),
                    &order.doc_no,
                    &lines,
                    session.session.user_id.get(),
                )
                .await?;

            let confirmed = self
                .manual_stock_ins
                .mark_confirmed(&mut *tx, order.id, session.session.user_id.get(), now)
                .await?;
            if !confirmed {
                return Err(AppError::ReceiptAlreadyConfirmed {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            let updated = self
                .manual_stock_ins
                .find_order_by_no(&mut *tx, &order.doc_no)
                .await?
                .ok_or_else(|| AppError::Internal("手工入库单确认后读不到".to_owned()))?;
            let response = manual_stock_in_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "manual_stock_in.confirmed",
                Some(order.id),
                audit_payload(&updated),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "manual_stock_in.confirm",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(ManualStockInResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 幂等重放：不得原样回吐首次缓存体（会绕过当前成本可见性与仓库范围）。
    /// 按缓存单据 `id + doc_no` 在当前事务内重读，再用当前会话 `cost_visible()` 重新序列化，
    /// 并在返回前重新执行 `ensure_warehouse_scope`；越出当前范围直接 403 且不带单据体。
    async fn replay_response(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        cached: &Value,
    ) -> Result<Value, AppError> {
        let doc_no = cached
            .get("doc_no")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::Internal("幂等缓存缺少单号".to_owned()))?;
        let cached_id = cached.get("id").and_then(Value::as_i64);
        let order = self
            .manual_stock_ins
            .find_order_by_no(tx, doc_no)
            .await?
            .ok_or(AppError::NotFound)?;
        if cached_id.is_some_and(|id| id != order.id) {
            return Err(AppError::Internal(
                "幂等缓存单据与库内单据不一致".to_owned(),
            ));
        }
        ensure_warehouse_scope(session, order.warehouse_id)?;
        Ok(manual_stock_in_json(&order, session.group.cost_visible()))
    }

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

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        action: &str,
        object_id: Option<i64>,
        after_data: Value,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok(action, "manual_stock_in", object_id);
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

/// 审计载荷：成本键统一使用含 `cost` 的键名（`total_cost_cent` / `unit_cost_cent` /
/// `line_cost_cent`），确保读面 `redact_audit_payload` 的成本保护集覆盖、不得用
/// `amount_cent` 之类通用金额键绕过；不含 remark/密钥/完整 URL 等敏感项。
fn audit_payload(record: &ManualStockInOrderRecord) -> Value {
    json!({
        "doc_no": record.doc_no,
        "warehouse_id": record.warehouse_id,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "total_qty_base": record.total_qty_base,
        "total_cost_cent": record.total_cost_cent,
        "item_count": record.items.len(),
        "items": record
            .items
            .iter()
            .map(|item| json!({
                "sku_unit_id": item.sku_unit_id,
                "sku_id": item.sku_id,
                "qty_base": item.qty_base,
                "unit_cost_cent": item.unit_cost_cent,
                "line_cost_cent": item.amount_cent,
            }))
            .collect::<Vec<_>>(),
    })
}

fn ensure_staff_permission(session: &SessionView, permission: &str) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Staff
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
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

fn validate_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "draft" | "confirmed") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "手工入库单状态只能是 draft 或 confirmed",
            )]));
        }
    }
    Ok(())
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
                warn!(error = %rollback_err, "手工入库用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, TimeZone, Utc};

    fn sample() -> ManualStockInOrderRecord {
        ManualStockInOrderRecord {
            id: 1,
            doc_no: "SG202612250001".to_owned(),
            warehouse_id: 2,
            business_date: NaiveDate::from_ymd_opt(2026, 12, 25).expect("日期"),
            status: "confirmed".to_owned(),
            total_qty_base: 12,
            total_cost_cent: 3600,
            remark: "手工入库".to_owned(),
            operator_id: Some(3),
            confirmed_by: Some(3),
            confirmed_at: Some(Utc.with_ymd_and_hms(2026, 12, 25, 1, 0, 0).unwrap()),
            created_at: Utc.with_ymd_and_hms(2026, 12, 25, 0, 0, 0).unwrap(),
            updated_at: Utc.with_ymd_and_hms(2026, 12, 25, 1, 0, 0).unwrap(),
            version: 2,
            items: vec![b2b_modules::ManualStockInItemRecord {
                id: 4,
                order_id: 1,
                sku_unit_id: 5,
                sku_id: 6,
                sku_code: "SKU-1".to_owned(),
                unit_name: "箱".to_owned(),
                qty_base: 12,
                unit_cost_cent: 300,
                amount_cent: 3600,
            }],
        }
    }

    #[test]
    fn audit_payload_uses_cost_keys_covered_by_redaction() {
        let payload = audit_payload(&sample());
        assert_eq!(payload["total_cost_cent"], 3600);
        assert_eq!(payload["items"][0]["unit_cost_cent"], 300);
        assert_eq!(payload["items"][0]["line_cost_cent"], 3600);
        assert!(payload.get("remark").is_none());
        assert!(payload["items"][0].get("amount_cent").is_none());
        let hidden = b2b_modules::redact_audit_payload(&payload, false);
        assert!(hidden["total_cost_cent"].is_null());
        assert!(hidden["items"][0]["unit_cost_cent"].is_null());
        assert!(hidden["items"][0]["line_cost_cent"].is_null());
    }
}
