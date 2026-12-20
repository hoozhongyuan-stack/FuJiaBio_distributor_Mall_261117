//! 采购与供应商用例（M4-07，U161–U170 / U183 / U184）。
//!
//! - 供应商档案、采购单（草稿 / 提交 / 分批入库 / 关闭 / 取消）、采购入库确认、
//!   采购退货（价差快照）、供应商付款 / 收回退款与往来台账、供应商期间对账；
//! - 库存过账只经 `InventoryFacade`（D-M4-14），本层不出现库存表名与 SQL（R1）；
//! - 采购单位与仓库经 `CatalogFacade`（R2）；
//! - 数据范围（D-M4-18 / R12）：采购身份库存 / 在途全仓只读，写限采购单目标仓；
//!   列表时间范围默认近 24 个月由后端注入；不接触客户与销售接口（无权限 403）；
//! - 状态迁移一律条件更新，0 行即 409（平铺 `current_status` + `allowed_actions`），
//!   状态变更写 `doc_status_logs`（只追加）；
//! - 成本字段（退货总成本 / 明细成本 / 价差）按 `cost_visible()` 过滤（R12）；
//! - 锁序（AGENTS.md R3 / M4-07）：
//!   入库确认 = 入库单 → 采购单 → 采购明细（id 升序）→ 库存行（sku 升序）→ 往来 → 流水；
//!   退货确认 = 退货单 → 入库明细（id 升序）→ 库存行（sku 升序）→ 往来 → 流水；
//!   建单 = 供应商（`FOR SHARE`）→ 取号 → 单据 INSERT；
//!   对账单生成 = 供应商（`FOR UPDATE`）→ 重叠检查 → 往来聚合 → 对账单 INSERT。

use std::collections::HashMap;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::{
    AuditEntry, AuditResult, CatalogFacade, IdempotencyOutcome, IdentityKind, InventoryFacade,
    InvoiceFacade, NewDocStatusLog, NewLedgerEntry, NewPurchaseOrder, NewPurchaseOrderItem,
    NewPurchaseReceipt, NewPurchaseReceiptItem, NewPurchaseReturn, NewPurchaseReturnItem,
    NewSupplier, NewSupplierPayment, NewSupplierSettlement, PlatformFacade, PurchaseDocFilter,
    PurchaseFacade, PurchaseInLine, PurchaseOrderItemRecord, PurchaseReceiptItemRecord,
    PurchaseReturnOutLine, SessionView, SupplierLedgerFilter, SupplierListFilter,
    SupplierPaymentFilter, SupplierUpdate, purchase_order_allowed_actions, purchase_order_json,
    purchase_receipt_allowed_actions, purchase_receipt_json, purchase_return_allowed_actions,
    purchase_return_json, supplier_json, supplier_ledger_entry_json, supplier_payment_json,
    supplier_payment_json_with_hints, supplier_reconciliation_json,
    supplier_settlement_allowed_actions, supplier_settlement_json,
};
use chrono::{DateTime, Months, NaiveDate, Utc};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::{Value, json};
use tracing::warn;

use crate::collection::{ensure_finance_permission, normalize_page, parse_date};

/// 采购单（CG）。
pub const PURCHASE_ORDER_PREFIX: &str = "CG";
/// 采购入库单（RK）。
pub const PURCHASE_RECEIPT_PREFIX: &str = "RK";
/// 采购退货单（TH）。
pub const PURCHASE_RETURN_PREFIX: &str = "TH";
/// 供应商付款 / 收回退款（FK）。
pub const SUPPLIER_PAYMENT_PREFIX: &str = "FK";
/// 供应商付款确认幂等作用域（资金事务内占位）。
pub const SUPPLIER_PAYMENT_CONFIRM_SCOPE: &str = "supplier_payment.confirm";
/// 供应商对账单作废幂等作用域。
pub const SUPPLIER_SETTLEMENT_VOID_SCOPE: &str = "supplier_settlement.void";

/// 查询授权项。
pub const PURCHASE_VIEW: &str = "purchase.view";
/// 录单与确认授权项。
pub const PURCHASE_MANAGE: &str = "purchase.manage";
/// 付款 / 收回退款授权项。
pub const PURCHASE_PAY: &str = "purchase.pay";
/// 对账授权项。
pub const RECONCILE_PERMISSION: &str = "finance.reconcile";
/// 导出独立授权项（T-07）。
pub const EXPORT_PERMISSION: &str = "export.execute";

/// D-M4-18：采购列表时间范围默认近 24 个月，由后端查询注入。
const DEFAULT_MONTHS_BACK: u32 = 24;

/// 幂等结果。
#[derive(Debug, Clone)]
pub struct PurchaseResult {
    pub replayed: bool,
    pub response: Value,
}

/// 供应商列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListSuppliersRequest {
    pub status: Option<String>,
    pub keyword: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 新建供应商请求。
#[derive(Debug, Clone)]
pub struct CreateSupplierRequest {
    pub code: String,
    pub name: String,
    pub contact_name: String,
    pub phone: String,
    pub address: String,
    pub note: String,
}

/// 编辑供应商请求。
#[derive(Debug, Clone)]
pub struct UpdateSupplierRequest {
    pub supplier_id: i64,
    pub name: String,
    pub contact_name: String,
    pub phone: String,
    pub address: String,
    pub note: String,
}

/// 启停供应商请求。
#[derive(Debug, Clone)]
pub struct SetSupplierStatusRequest {
    pub supplier_id: i64,
    pub status: String,
}

/// 供应商往来明细请求。
#[derive(Debug, Clone)]
pub struct ListSupplierLedgerRequest {
    pub supplier_id: i64,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 采购单 / 入库单 / 退货单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListPurchaseDocsRequest {
    pub supplier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub parent_id: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 采购单明细入参（采购单位必须引用该规格已有单位，C30）。
#[derive(Debug, Clone)]
pub struct CreatePurchaseOrderItem {
    pub sku_code: String,
    pub unit_name: String,
    pub qty_ordered: i64,
    pub unit_price_cent: i64,
}

/// 新建采购单请求。
#[derive(Debug, Clone)]
pub struct CreatePurchaseOrderRequest {
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: Option<String>,
    pub remark: String,
    pub items: Vec<CreatePurchaseOrderItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 采购单动作请求（提交）。
#[derive(Debug, Clone)]
pub struct PurchaseOrderActionRequest {
    pub po_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 关闭采购单剩余请求（必填原因）。
#[derive(Debug, Clone)]
pub struct ClosePurchaseOrderRequest {
    pub po_no: String,
    pub reason: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 入库明细入参（数量为基础单位）。
#[derive(Debug, Clone)]
pub struct CreatePurchaseReceiptItem {
    pub po_item_id: i64,
    pub qty_base: i64,
}

/// 新建入库单请求。
#[derive(Debug, Clone)]
pub struct CreatePurchaseReceiptRequest {
    pub po_no: String,
    pub business_date: Option<String>,
    pub remark: String,
    pub items: Vec<CreatePurchaseReceiptItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 退货明细入参（数量为基础单位）。
#[derive(Debug, Clone)]
pub struct CreatePurchaseReturnItem {
    pub receipt_item_id: i64,
    pub qty_base: i64,
}

/// 新建退货单请求。
#[derive(Debug, Clone)]
pub struct CreatePurchaseReturnRequest {
    pub receipt_no: String,
    pub business_date: Option<String>,
    pub reason: String,
    pub evidence_file_id: Option<i64>,
    pub items: Vec<CreatePurchaseReturnItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 单据确认请求（入库单 / 退货单 / 付款单）。
#[derive(Debug, Clone)]
pub struct ConfirmPurchaseDocRequest {
    pub doc_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 供应商付款列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListSupplierPaymentsRequest {
    pub supplier_id: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 新建供应商付款 / 收回退款请求。
#[derive(Debug, Clone)]
pub struct CreateSupplierPaymentRequest {
    pub supplier_id: i64,
    pub kind: String,
    pub amount_cent: i64,
    pub business_date: Option<String>,
    pub method: String,
    pub voucher_file_id: Option<i64>,
    pub note: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 供应商对账单列表请求。
#[derive(Debug, Clone, Default)]
pub struct ListSupplierSettlementsRequest {
    pub supplier_id: Option<i64>,
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 生成供应商对账单请求。
#[derive(Debug, Clone)]
pub struct CreateSupplierSettlementRequest {
    pub supplier_id: i64,
    pub period_start: String,
    pub period_end: String,
    /// 可选：调用方预期的期末应付；与账本汇总不符时 422 `RECON_AMOUNT_MISMATCH`。
    pub expected_closing_cent: Option<i64>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 确认供应商对账单请求。
#[derive(Debug, Clone)]
pub struct ConfirmSupplierSettlementRequest {
    pub settlement_id: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 作废供应商对账单请求（`draft` 直接作废；`confirmed` 仅在期间内无已确认付款时可作废）。
#[derive(Debug, Clone)]
pub struct VoidSupplierSettlementRequest {
    pub settlement_id: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 供应商往来对账请求（列表与导出共用）。
#[derive(Debug, Clone, Default)]
pub struct ListSupplierReconciliationRequest {
    pub supplier_id: Option<i64>,
    pub page: i64,
    pub page_size: i64,
}

/// 采购数据范围（仓库 + 时间）。
struct PurchaseScope {
    warehouse_ids: Option<Vec<i64>>,
    after_date: Option<NaiveDate>,
    empty_warehouses: bool,
}

/// 采购与供应商用例。
#[derive(Clone)]
pub struct PurchaseWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    purchases: Arc<PurchaseFacade>,
    inventory: Arc<InventoryFacade>,
    catalog: Arc<CatalogFacade>,
    /// 附件归属守卫（P2-3）：只经门面读写 `files`，本模块不直接碰该表（R2）。
    invoices: Arc<InvoiceFacade>,
}

impl PurchaseWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        purchases: Arc<PurchaseFacade>,
        inventory: Arc<InventoryFacade>,
        catalog: Arc<CatalogFacade>,
        invoices: Arc<InvoiceFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            purchases,
            inventory,
            catalog,
            invoices,
        }
    }

    // ---------------------------------------------------------------- 供应商

    pub async fn list_suppliers(
        &self,
        session: Option<&SessionView>,
        request: &ListSuppliersRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_supplier_status(request.status.as_deref())?;
        let filter = SupplierListFilter {
            status: request.status.clone(),
            keyword: request
                .keyword
                .clone()
                .filter(|text| !text.trim().is_empty()),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.purchases.list_suppliers(&mut *tx, &filter).await?;
            Ok(page_response(
                items.iter().map(supplier_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_supplier(
        &self,
        session: Option<&SessionView>,
        request: &CreateSupplierRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        let mut errors = Vec::new();
        if request.code.trim().is_empty() {
            errors.push(FieldError::new("code", "供应商编码不能为空"));
        }
        if request.name.trim().is_empty() {
            errors.push(FieldError::new("name", "供应商名称不能为空"));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let supplier_id = self
                .purchases
                .insert_supplier(
                    &mut *tx,
                    &NewSupplier {
                        code: request.code.trim(),
                        name: request.name.trim(),
                        contact_name: request.contact_name.trim(),
                        phone: request.phone.trim(),
                        address: request.address.trim(),
                        note: request.note.trim(),
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_supplier(&mut *tx, supplier_id)
                .await?
                .ok_or_else(|| AppError::Internal("供应商落库后读不到".to_owned()))?;
            self.append_audit(
                &mut *tx,
                session,
                "supplier.created",
                "supplier",
                Some(supplier_id),
                json!({"code": record.code, "name": record.name}),
                None,
            )
            .await?;
            Ok(supplier_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn update_supplier(
        &self,
        session: Option<&SessionView>,
        request: &UpdateSupplierRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        if request.name.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "name",
                "供应商名称不能为空",
            )]));
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let existing = self
                .purchases
                .lock_supplier(&mut *tx, request.supplier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let updated = self
                .purchases
                .update_supplier(
                    &mut *tx,
                    request.supplier_id,
                    &SupplierUpdate {
                        name: request.name.trim(),
                        contact_name: request.contact_name.trim(),
                        phone: request.phone.trim(),
                        address: request.address.trim(),
                        note: request.note.trim(),
                    },
                )
                .await?;
            if !updated {
                return Err(AppError::NotFound);
            }
            let record = self
                .purchases
                .find_supplier(&mut *tx, request.supplier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_audit(
                &mut *tx,
                session,
                "supplier.updated",
                "supplier",
                Some(request.supplier_id),
                json!({
                    "before": {"name": existing.name, "phone": existing.phone},
                    "after": {"name": record.name, "phone": record.phone},
                }),
                None,
            )
            .await?;
            Ok(supplier_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn set_supplier_status(
        &self,
        session: Option<&SessionView>,
        request: &SetSupplierStatusRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        if !matches!(request.status.as_str(), "active" | "disabled") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "供应商状态非法",
            )]));
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let existing = self
                .purchases
                .lock_supplier(&mut *tx, request.supplier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if existing.status == request.status {
                // 连续设置同一状态：条件更新必然 0 行，按状态冲突返回（平铺 current_status）。
                return Err(AppError::StateConflict {
                    current_status: existing.status,
                    allowed_actions: Vec::new(),
                });
            }
            let changed = self
                .purchases
                .set_supplier_status(
                    &mut *tx,
                    request.supplier_id,
                    &existing.status,
                    &request.status,
                )
                .await?;
            if !changed {
                return Err(AppError::StateConflict {
                    current_status: existing.status,
                    allowed_actions: Vec::new(),
                });
            }
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "supplier",
                        doc_id: request.supplier_id,
                        from_status: Some(&existing.status),
                        to_status: &request.status,
                        event: "supplier_status_changed",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: None,
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_supplier(&mut *tx, request.supplier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_audit(
                &mut *tx,
                session,
                "supplier.status_changed",
                "supplier",
                Some(request.supplier_id),
                json!({"from": existing.status, "to": record.status}),
                None,
            )
            .await?;
            Ok(supplier_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn supplier_ledger(
        &self,
        session: Option<&SessionView>,
        request: &ListSupplierLedgerRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let date_from = parse_date(request.date_from.as_deref(), "date_from")?;
        let date_to = parse_date(request.date_to.as_deref(), "date_to")?;
        let now = self.clock.now();
        let scope = self.purchase_scope_of(session, now);
        let filter = SupplierLedgerFilter {
            supplier_id: request.supplier_id,
            date_from,
            date_to,
            scope_after_date: scope.after_date,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            if self
                .purchases
                .find_supplier(&mut *tx, request.supplier_id)
                .await?
                .is_none()
            {
                return Err(AppError::NotFound);
            }
            let (items, total) = self
                .purchases
                .list_supplier_ledger(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(supplier_ledger_entry_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 采购单

    pub async fn list_purchase_orders(
        &self,
        session: Option<&SessionView>,
        request: &ListPurchaseDocsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_purchase_order_status(request.status.as_deref())?;
        let now = self.clock.now();
        let scope = self.purchase_scope_of(session, now);
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = PurchaseDocFilter {
            supplier_id: request.supplier_id,
            warehouse_id: request.warehouse_id,
            status: request.status.clone(),
            parent_id: request.parent_id,
            date_from: parse_date(request.date_from.as_deref(), "date_from")?,
            date_to: parse_date(request.date_to.as_deref(), "date_to")?,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_after_date: scope.after_date,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_purchase_orders(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(purchase_order_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn purchase_order_detail(
        &self,
        session: Option<&SessionView>,
        po_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .purchases
                .find_purchase_order_by_no(&mut *tx, po_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            Ok(purchase_order_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_purchase_order(
        &self,
        session: Option<&SessionView>,
        request: &CreatePurchaseOrderRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "新建采购单")?;
        if request.items.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "采购单至少需要一行商品",
            )]));
        }
        let mut errors = Vec::new();
        for (index, item) in request.items.iter().enumerate() {
            if item.sku_code.trim().is_empty() {
                errors.push(FieldError::at(index, "sku_code", "商品编码不能为空"));
            }
            if item.unit_name.trim().is_empty() {
                errors.push(FieldError::at(index, "unit_name", "采购单位不能为空"));
            }
            if item.qty_ordered <= 0 {
                errors.push(FieldError::at(index, "qty_ordered", "采购数量必须大于 0"));
            }
            if item.unit_price_cent <= 0 {
                errors.push(FieldError::at(
                    index,
                    "unit_price_cent",
                    "采购单价必须大于 0（分）",
                ));
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        // 写范围：目标仓必须在授权仓库集合内（空集合 fail-closed 403）。
        ensure_warehouse_scope(session, request.warehouse_id)?;
        let now = self.clock.now();
        let business_date = self.resolve_business_date(request.business_date.as_deref(), now)?;
        let hash = quote_version_hash(&json!({
            "supplier_id": request.supplier_id,
            "warehouse_id": request.warehouse_id,
            "business_date": business_date.format("%Y-%m-%d").to_string(),
            "remark": request.remark,
            "items": request.items.iter().map(|item| json!({
                "sku_code": item.sku_code,
                "unit_name": item.unit_name,
                "qty_ordered": item.qty_ordered,
                "unit_price_cent": item.unit_price_cent,
            })).collect::<Vec<_>>(),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 供应商共享锁：防「校验通过后被停用」（与启停的 FOR UPDATE 互斥）。
            let supplier = self
                .purchases
                .lock_supplier_shared(&mut *tx, request.supplier_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("supplier_id", "供应商不存在")])
                })?;
            if supplier.status != "active" {
                return Err(AppError::SupplierDisabled {
                    supplier_id: request.supplier_id,
                });
            }
            self.ensure_active_warehouse(&mut *tx, request.warehouse_id)
                .await?;

            let mut items: Vec<NewPurchaseOrderItem> = Vec::with_capacity(request.items.len());
            let mut seen_units: Vec<i64> = Vec::with_capacity(request.items.len());
            for (index, item) in request.items.iter().enumerate() {
                let unit = self
                    .catalog
                    .find_sku_unit(&mut *tx, item.sku_code.trim(), item.unit_name.trim())
                    .await?
                    .ok_or_else(|| {
                        AppError::Validation(vec![FieldError::at(
                            index,
                            "unit_name",
                            "采购单位不存在：必须引用该规格已有单位（C30）",
                        )])
                    })?;
                let sku_unit_id = unit.sku_unit_id.get();
                if seen_units.contains(&sku_unit_id) {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "unit_name",
                        "同一采购单位在同一采购单只能出现一次",
                    )]));
                }
                seen_units.push(sku_unit_id);
                let factor = i32::try_from(unit.factor_to_base).map_err(|_| {
                    AppError::Validation(vec![FieldError::at(
                        index,
                        "unit_name",
                        "换算倍数超出范围",
                    )])
                })?;
                if item.unit_price_cent % unit.factor_to_base != 0 {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "unit_price_cent",
                        "采购单价必须能被换算倍数整除（入库按基础单位计价）",
                    )]));
                }
                items.push(NewPurchaseOrderItem {
                    line_no: i32::try_from(index + 1).unwrap_or(i32::MAX),
                    sku_id: unit.sku_id.get(),
                    sku_unit_id,
                    qty_ordered: item.qty_ordered,
                    factor_snapshot: factor,
                    qty_base_ordered: item
                        .qty_ordered
                        .checked_mul(unit.factor_to_base)
                        .ok_or_else(|| {
                            AppError::Validation(vec![FieldError::at(
                                index,
                                "qty_ordered",
                                "采购数量超出范围",
                            )])
                        })?,
                    unit_price_cent: item.unit_price_cent,
                    amount_cent: item
                        .qty_ordered
                        .checked_mul(item.unit_price_cent)
                        .ok_or_else(|| {
                            AppError::Validation(vec![FieldError::at(
                                index,
                                "unit_price_cent",
                                "采购金额超出范围",
                            )])
                        })?,
                });
            }

            // 停用规格 / 商品拦截（M4-08 收口 M4-07 N3）：采购单不得引用已停用规格。
            let sku_ids: Vec<i64> = items.iter().map(|item| item.sku_id).collect();
            let statuses = self.catalog.sku_statuses(&mut *tx, &sku_ids).await?;
            let disabled: Vec<FieldError> = statuses
                .iter()
                .filter(|sku| !sku.is_active())
                .map(|sku| {
                    FieldError::new(
                        "sku_code",
                        format!("规格 {} 已停用（规格或商品）", sku.code),
                    )
                })
                .collect();
            if !disabled.is_empty() {
                return Err(AppError::Validation(disabled));
            }

            let po_no = self
                .platform
                .next_document_no(&mut *tx, PURCHASE_ORDER_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let po_id = self
                .purchases
                .insert_purchase_order(
                    &mut *tx,
                    &NewPurchaseOrder {
                        po_no: &po_no,
                        supplier_id: request.supplier_id,
                        warehouse_id: request.warehouse_id,
                        business_date,
                        operator_id: Some(session.session.user_id.get()),
                        remark: request.remark.trim(),
                    },
                    &items,
                )
                .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_order",
                        doc_id: po_id,
                        from_status: None,
                        to_status: "draft",
                        event: "created",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_purchase_order_by_no(&mut *tx, &po_no)
                .await?
                .ok_or_else(|| AppError::Internal("采购单落库后读不到".to_owned()))?;
            let response = purchase_order_json(&record);
            self.append_audit(
                &mut *tx,
                session,
                "purchase_order.created",
                "purchase_order",
                Some(po_id),
                json!({
                    "po_no": po_no,
                    "supplier_id": request.supplier_id,
                    "warehouse_id": request.warehouse_id,
                    "total_amount_cent": record.total_amount_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn submit_purchase_order(
        &self,
        session: Option<&SessionView>,
        request: &PurchaseOrderActionRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "提交采购单")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({"po_no": request.po_no, "action": "submit"}));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.submit",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .purchases
                .lock_purchase_order_by_no(&mut *tx, &request.po_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            if record.status != "draft" {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            let changed = self
                .purchases
                .mark_purchase_order_submitted(&mut *tx, record.id)
                .await?;
            if !changed {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_order",
                        doc_id: record.id,
                        from_status: Some("draft"),
                        to_status: "submitted",
                        event: "submit",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let updated = self
                .purchases
                .find_purchase_order_by_no(&mut *tx, &request.po_no)
                .await?
                .ok_or_else(|| AppError::Internal("采购单状态更新后读不到".to_owned()))?;
            let response = purchase_order_json(&updated);
            self.append_audit(
                &mut *tx,
                session,
                "purchase_order.submitted",
                "purchase_order",
                Some(record.id),
                json!({"po_no": request.po_no}),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.submit",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn close_purchase_order(
        &self,
        session: Option<&SessionView>,
        request: &ClosePurchaseOrderRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "关闭采购单")?;
        if request.reason.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "reason",
                "关闭剩余必须填写原因",
            )]));
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "po_no": request.po_no,
            "action": "close",
            "reason": request.reason,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.close",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .purchases
                .lock_purchase_order_by_no(&mut *tx, &request.po_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            if !matches!(record.status.as_str(), "submitted" | "partially_received") {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            let items = self
                .purchases
                .lock_purchase_order_items(&mut *tx, record.id)
                .await?;
            let open_base: i64 = items.iter().map(PurchaseOrderItemRecord::open_base).sum();
            if open_base <= 0 {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            self.purchases
                .close_purchase_order_items(&mut *tx, record.id)
                .await?;
            let changed = self
                .purchases
                .mark_purchase_order_closed(&mut *tx, record.id, request.reason.trim(), now)
                .await?;
            if !changed {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_order",
                        doc_id: record.id,
                        from_status: Some(&record.status),
                        to_status: "closed",
                        event: "close",
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(request.reason.trim()),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let updated = self
                .purchases
                .find_purchase_order_by_no(&mut *tx, &request.po_no)
                .await?
                .ok_or_else(|| AppError::Internal("采购单关闭后读不到".to_owned()))?;
            let response = purchase_order_json(&updated);
            self.append_audit(
                &mut *tx,
                session,
                "purchase_order.closed",
                "purchase_order",
                Some(record.id),
                json!({"po_no": request.po_no, "closed_base": updated.closed_base()}),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.close",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn cancel_purchase_order(
        &self,
        session: Option<&SessionView>,
        request: &PurchaseOrderActionRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "取消采购单")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({"po_no": request.po_no, "action": "cancel"}));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.cancel",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .purchases
                .lock_purchase_order_by_no(&mut *tx, &request.po_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            let receipts = self
                .purchases
                .count_purchase_receipts(&mut *tx, record.id)
                .await?;
            if receipts > 0 || !matches!(record.status.as_str(), "draft" | "submitted") {
                // 已存在入库单（含草稿）后不得取消，只能关闭剩余（U166）。
                return Err(AppError::PurchaseCancelNotAllowed {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            let changed = self
                .purchases
                .mark_purchase_order_cancelled(&mut *tx, record.id, now)
                .await?;
            if !changed {
                return Err(AppError::PurchaseCancelNotAllowed {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&record.status),
                });
            }
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_order",
                        doc_id: record.id,
                        from_status: Some(&record.status),
                        to_status: "cancelled",
                        event: "cancel",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let updated = self
                .purchases
                .find_purchase_order_by_no(&mut *tx, &request.po_no)
                .await?
                .ok_or_else(|| AppError::Internal("采购单取消后读不到".to_owned()))?;
            let response = purchase_order_json(&updated);
            self.append_audit(
                &mut *tx,
                session,
                "purchase_order.cancelled",
                "purchase_order",
                Some(record.id),
                json!({"po_no": request.po_no}),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_order.cancel",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 入库单

    pub async fn list_purchase_receipts(
        &self,
        session: Option<&SessionView>,
        request: &ListPurchaseDocsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_doc_status(request.status.as_deref())?;
        let now = self.clock.now();
        let scope = self.purchase_scope_of(session, now);
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = PurchaseDocFilter {
            supplier_id: request.supplier_id,
            warehouse_id: request.warehouse_id,
            status: request.status.clone(),
            parent_id: request.parent_id,
            date_from: parse_date(request.date_from.as_deref(), "date_from")?,
            date_to: parse_date(request.date_to.as_deref(), "date_to")?,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_after_date: scope.after_date,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_purchase_receipts(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(purchase_receipt_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn purchase_receipt_detail(
        &self,
        session: Option<&SessionView>,
        receipt_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .purchases
                .find_purchase_receipt_by_no(&mut *tx, receipt_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            Ok(purchase_receipt_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_purchase_receipt(
        &self,
        session: Option<&SessionView>,
        request: &CreatePurchaseReceiptRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "新建采购入库单")?;
        if request.items.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "items",
                "入库单至少需要一行商品",
            )]));
        }
        let mut errors = Vec::new();
        let mut seen: Vec<i64> = Vec::with_capacity(request.items.len());
        for (index, item) in request.items.iter().enumerate() {
            if item.po_item_id <= 0 {
                errors.push(FieldError::at(
                    index,
                    "po_item_id",
                    "采购明细 id 必须为正数",
                ));
            }
            if item.qty_base <= 0 {
                errors.push(FieldError::at(index, "qty_base", "入库数量必须大于 0"));
            }
            if seen.contains(&item.po_item_id) {
                errors.push(FieldError::at(
                    index,
                    "po_item_id",
                    "同一采购明细在入库单只能出现一次",
                ));
            } else {
                seen.push(item.po_item_id);
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let now = self.clock.now();
        let business_date = self.resolve_business_date(request.business_date.as_deref(), now)?;
        let hash = quote_version_hash(&json!({
            "po_no": request.po_no,
            "business_date": business_date.format("%Y-%m-%d").to_string(),
            "remark": request.remark,
            "items": request.items.iter().map(|item| json!({
                "po_item_id": item.po_item_id,
                "qty_base": item.qty_base,
            })).collect::<Vec<_>>(),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_receipt.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let po = self
                .purchases
                .find_purchase_order_by_no(&mut *tx, request.po_no.trim())
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("po_no", "采购单不存在")])
                })?;
            if !matches!(po.status.as_str(), "submitted" | "partially_received") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "po_no",
                    "采购单状态不允许入库（须为已提交或部分入库）",
                )]));
            }
            // 写范围：入库仓 = 采购单目标仓，必须在授权仓库集合内。
            ensure_warehouse_scope(session, po.warehouse_id)?;
            self.ensure_doc_scope(session, po.warehouse_id, po.business_date, now)?;
            let supplier = self
                .purchases
                .lock_supplier_shared(&mut *tx, po.supplier_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("supplier_id", "供应商不存在")])
                })?;
            if supplier.status != "active" {
                return Err(AppError::SupplierDisabled {
                    supplier_id: po.supplier_id,
                });
            }
            // 封账：补录（倒签业务日）到已确认对账单期间 → 409（评审 P1-2）。
            ensure_not_frozen(&self.purchases, &mut *tx, po.supplier_id, business_date).await?;

            let po_items: HashMap<i64, &PurchaseOrderItemRecord> =
                po.items.iter().map(|item| (item.id, item)).collect();
            let mut items: Vec<NewPurchaseReceiptItem> = Vec::with_capacity(request.items.len());
            let mut over: Vec<FieldError> = Vec::new();
            for (index, item) in request.items.iter().enumerate() {
                let Some(po_item) = po_items.get(&item.po_item_id) else {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "po_item_id",
                        "采购明细不属于该采购单",
                    )]));
                };
                if item.qty_base > po_item.open_base() {
                    over.push(FieldError::at(
                        index,
                        "qty_base",
                        format!("超过待收数量 {}（基础单位）", po_item.open_base().max(0)),
                    ));
                    continue;
                }
                let unit_price_cent = po_item.base_unit_price_cent();
                items.push(NewPurchaseReceiptItem {
                    po_item_id: po_item.id,
                    sku_id: po_item.sku_id,
                    qty_base: item.qty_base,
                    unit_price_cent,
                    amount_cent: item.qty_base * unit_price_cent,
                });
            }
            if !over.is_empty() {
                return Err(AppError::PurchaseOverReceipt { details: over });
            }

            let total_qty_base: i64 = items.iter().map(|item| item.qty_base).sum();
            let total_amount_cent: i64 = items.iter().map(|item| item.amount_cent).sum();
            let receipt_no = self
                .platform
                .next_document_no(&mut *tx, PURCHASE_RECEIPT_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let receipt_id = self
                .purchases
                .insert_purchase_receipt(
                    &mut *tx,
                    &NewPurchaseReceipt {
                        receipt_no: &receipt_no,
                        po_id: po.id,
                        supplier_id: po.supplier_id,
                        warehouse_id: po.warehouse_id,
                        business_date,
                        operator_id: Some(session.session.user_id.get()),
                        remark: request.remark.trim(),
                        total_qty_base,
                        total_amount_cent,
                    },
                    &items,
                )
                .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_receipt",
                        doc_id: receipt_id,
                        from_status: None,
                        to_status: "draft",
                        event: "created",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_purchase_receipt_by_no(&mut *tx, &receipt_no)
                .await?
                .ok_or_else(|| AppError::Internal("入库单落库后读不到".to_owned()))?;
            let response = purchase_receipt_json(&record);
            self.append_audit(
                &mut *tx,
                session,
                "purchase_receipt.created",
                "purchase_receipt",
                Some(receipt_id),
                json!({
                    "receipt_no": receipt_no,
                    "po_no": po.po_no,
                    "total_qty_base": total_qty_base,
                    "total_amount_cent": total_amount_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_receipt.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn confirm_purchase_receipt(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmPurchaseDocRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "确认采购入库")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "receipt_no": request.doc_no,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_receipt.confirm",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序：入库单 → 采购单 → 采购明细（id 升序）→ 库存行（sku 升序）→ 往来。
            let receipt = self
                .purchases
                .lock_purchase_receipt_by_no(&mut *tx, &request.doc_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, receipt.warehouse_id, receipt.business_date, now)?;
            if receipt.status != "draft" {
                return Err(AppError::ReceiptAlreadyConfirmed {
                    current_status: receipt.status.clone(),
                    allowed_actions: purchase_receipt_allowed_actions(&receipt.status),
                });
            }
            let po = self
                .purchases
                .lock_purchase_order_by_no(&mut *tx, &receipt.po_no)
                .await?
                .ok_or_else(|| AppError::Internal("入库单关联的采购单不存在".to_owned()))?;
            // 草稿 / 已关闭 / 已取消的采购单不得入库（状态冲突）；`completed` 仍进入下面的超收判定：
            // 此时待收为 0，任何正数入库量都返回 422 `PURCHASE_OVER_RECEIPT`
            // （并发确认与历史草稿在此收敛，U165 / U183）。
            if !matches!(
                po.status.as_str(),
                "submitted" | "partially_received" | "completed"
            ) {
                return Err(AppError::StateConflict {
                    current_status: po.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&po.status),
                });
            }
            let po_items = self
                .purchases
                .lock_purchase_order_items(&mut *tx, po.id)
                .await?;
            let po_items: HashMap<i64, &PurchaseOrderItemRecord> =
                po_items.iter().map(|item| (item.id, item)).collect();

            // 超收判定在采购单行锁内做（并发入库在此排队，U183）。
            let mut over: Vec<FieldError> = Vec::new();
            let mut received_by_item: HashMap<i64, i64> = HashMap::new();
            for (index, item) in receipt.items.iter().enumerate() {
                let Some(po_item) = po_items.get(&item.po_item_id) else {
                    return Err(AppError::Internal(format!(
                        "入库明细 {} 找不到采购明细 {}",
                        item.id, item.po_item_id
                    )));
                };
                let already = received_by_item.get(&item.po_item_id).copied().unwrap_or(0);
                if already + item.qty_base > po_item.open_base() {
                    over.push(FieldError::at(
                        index,
                        "qty_base",
                        format!("超过待收数量 {}（基础单位）", po_item.open_base().max(0)),
                    ));
                    continue;
                }
                received_by_item.insert(item.po_item_id, already + item.qty_base);
            }
            if !over.is_empty() {
                return Err(AppError::PurchaseOverReceipt { details: over });
            }
            // B2：与「对账单确认」互斥——确认侧持供应商共享锁（生成/确认持排他锁），
            // 「读封账 + 写往来」落在同一互斥区间内，消除「读封账→对账确认先提交→入账后提交」窗口。
            self.purchases
                .lock_supplier_shared(&mut *tx, receipt.supplier_id)
                .await?
                .ok_or_else(|| AppError::Internal("入库单关联的供应商不存在".to_owned()))?;
            // 封账：入库业务日落在已确认对账单期间内 → 409（评审 P1-2）。
            ensure_not_frozen(
                &self.purchases,
                &mut *tx,
                receipt.supplier_id,
                receipt.business_date,
            )
            .await?;

            let mut lines: Vec<PurchaseInLine> = receipt
                .items
                .iter()
                .map(|item| PurchaseInLine {
                    receipt_item_id: item.id,
                    sku_id: b2b_core::SkuId::new(item.sku_id),
                    qty_base: item.qty_base,
                    amount_cent: item.amount_cent,
                })
                .collect();
            lines.sort_by_key(|line| (line.sku_id.get(), line.receipt_item_id));
            self.inventory
                .purchase_in(
                    &mut *tx,
                    b2b_core::WarehouseId::new(receipt.warehouse_id),
                    &lines,
                    session.session.user_id.get(),
                )
                .await?;

            for item in &receipt.items {
                let applied = self
                    .purchases
                    .receive_purchase_order_item(&mut *tx, item.po_item_id, item.qty_base)
                    .await?;
                if !applied {
                    return Err(AppError::PurchaseOverReceipt {
                        details: vec![FieldError::new("qty_base", "入库数量超过采购单待收数量")],
                    });
                }
            }

            let confirmed = self
                .purchases
                .mark_purchase_receipt_confirmed(
                    &mut *tx,
                    receipt.id,
                    session.session.user_id.get(),
                    now,
                )
                .await?;
            if !confirmed {
                return Err(AppError::ReceiptAlreadyConfirmed {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }

            // 采购单状态：全部收完 → completed，否则 partially_received。
            let next_status = po_items.values().all(|po_item| {
                let received = received_by_item.get(&po_item.id).copied().unwrap_or(0);
                po_item.open_base() - received <= 0
            });
            let next_status = if next_status {
                "completed"
            } else {
                "partially_received"
            };
            let moved = self
                .purchases
                .set_purchase_order_receipt_status(&mut *tx, po.id, next_status)
                .await?;
            if !moved {
                return Err(AppError::StateConflict {
                    current_status: po.status.clone(),
                    allowed_actions: purchase_order_allowed_actions(&po.status),
                });
            }

            let total_amount_cent: i64 = receipt.items.iter().map(|item| item.amount_cent).sum();
            self.purchases
                .insert_ledger_entry(
                    &mut *tx,
                    &NewLedgerEntry {
                        supplier_id: receipt.supplier_id,
                        entry_date: receipt.business_date,
                        kind: "receipt",
                        amount_cent: total_amount_cent,
                        source_type: "purchase_receipt",
                        source_id: Some(receipt.id),
                        source_no: Some(&receipt.receipt_no),
                        note: "",
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_receipt",
                        doc_id: receipt.id,
                        from_status: Some("draft"),
                        to_status: "confirmed",
                        event: "confirm",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_order",
                        doc_id: po.id,
                        from_status: Some(&po.status),
                        to_status: next_status,
                        event: "receive",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .purchases
                .find_purchase_receipt_by_no(&mut *tx, &receipt.receipt_no)
                .await?
                .ok_or_else(|| AppError::Internal("入库单确认后读不到".to_owned()))?;
            let response = purchase_receipt_json(&updated);
            self.append_audit(
                &mut *tx,
                session,
                "purchase_receipt.confirmed",
                "purchase_receipt",
                Some(receipt.id),
                json!({
                    "receipt_no": receipt.receipt_no,
                    "po_no": po.po_no,
                    "total_qty_base": updated.total_qty_base,
                    "total_amount_cent": total_amount_cent,
                    "po_status": next_status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_receipt.confirm",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 退货单

    pub async fn list_purchase_returns(
        &self,
        session: Option<&SessionView>,
        request: &ListPurchaseDocsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_doc_status(request.status.as_deref())?;
        let now = self.clock.now();
        let scope = self.purchase_scope_of(session, now);
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let cost_visible = session.group.cost_visible();
        let filter = PurchaseDocFilter {
            supplier_id: request.supplier_id,
            warehouse_id: request.warehouse_id,
            status: request.status.clone(),
            parent_id: request.parent_id,
            date_from: parse_date(request.date_from.as_deref(), "date_from")?,
            date_to: parse_date(request.date_to.as_deref(), "date_to")?,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_after_date: scope.after_date,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_purchase_returns(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items
                    .iter()
                    .map(|record| purchase_return_json(record, cost_visible))
                    .collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn purchase_return_detail(
        &self,
        session: Option<&SessionView>,
        return_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let now = self.clock.now();
        let cost_visible = session.group.cost_visible();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .purchases
                .find_purchase_return_by_no(&mut *tx, return_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            Ok(purchase_return_json(&record, cost_visible))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_purchase_return(
        &self,
        session: Option<&SessionView>,
        request: &CreatePurchaseReturnRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "新建采购退货单")?;
        let mut errors = Vec::new();
        if request.reason.trim().is_empty() {
            errors.push(FieldError::new("reason", "退货原因不能为空"));
        }
        if request.items.is_empty() {
            errors.push(FieldError::new("items", "退货单至少需要一行商品"));
        }
        let mut seen: Vec<i64> = Vec::with_capacity(request.items.len());
        for (index, item) in request.items.iter().enumerate() {
            if item.receipt_item_id <= 0 {
                errors.push(FieldError::at(
                    index,
                    "receipt_item_id",
                    "入库明细 id 必须为正数",
                ));
            }
            if item.qty_base <= 0 {
                errors.push(FieldError::at(index, "qty_base", "退货数量必须大于 0"));
            }
            if seen.contains(&item.receipt_item_id) {
                errors.push(FieldError::at(
                    index,
                    "receipt_item_id",
                    "同一入库明细在退货单只能出现一次",
                ));
            } else {
                seen.push(item.receipt_item_id);
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let now = self.clock.now();
        let business_date = self.resolve_business_date(request.business_date.as_deref(), now)?;
        let hash = quote_version_hash(&json!({
            "receipt_no": request.receipt_no,
            "business_date": business_date.format("%Y-%m-%d").to_string(),
            "reason": request.reason,
            "items": request.items.iter().map(|item| json!({
                "receipt_item_id": item.receipt_item_id,
                "qty_base": item.qty_base,
            })).collect::<Vec<_>>(),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_return.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let receipt = self
                .purchases
                .find_purchase_receipt_by_no(&mut *tx, request.receipt_no.trim())
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("receipt_no", "入库单不存在")])
                })?;
            if receipt.status != "confirmed" {
                return Err(AppError::Validation(vec![FieldError::new(
                    "receipt_no",
                    "入库单未确认，不得退货",
                )]));
            }
            ensure_warehouse_scope(session, receipt.warehouse_id)?;
            self.ensure_doc_scope(session, receipt.warehouse_id, receipt.business_date, now)?;
            let supplier = self
                .purchases
                .lock_supplier_shared(&mut *tx, receipt.supplier_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("supplier_id", "供应商不存在")])
                })?;
            if supplier.status != "active" {
                return Err(AppError::SupplierDisabled {
                    supplier_id: receipt.supplier_id,
                });
            }
            // 封账：补录退货到已确认对账单期间 → 409（评审 P1-2）。
            ensure_not_frozen(
                &self.purchases,
                &mut *tx,
                receipt.supplier_id,
                business_date,
            )
            .await?;

            let receipt_items: HashMap<i64, &PurchaseReceiptItemRecord> =
                receipt.items.iter().map(|item| (item.id, item)).collect();
            let mut items: Vec<NewPurchaseReturnItem> = Vec::with_capacity(request.items.len());
            let mut over: Vec<FieldError> = Vec::new();
            for (index, item) in request.items.iter().enumerate() {
                let Some(receipt_item) = receipt_items.get(&item.receipt_item_id) else {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        "receipt_item_id",
                        "入库明细不属于该入库单",
                    )]));
                };
                if item.qty_base > receipt_item.returnable_base() {
                    over.push(FieldError::at(
                        index,
                        "qty_base",
                        format!(
                            "超过未退数量 {}（基础单位）",
                            receipt_item.returnable_base().max(0)
                        ),
                    ));
                    continue;
                }
                items.push(NewPurchaseReturnItem {
                    receipt_item_id: receipt_item.id,
                    sku_id: receipt_item.sku_id,
                    qty_base: item.qty_base,
                    unit_price_cent: receipt_item.unit_price_cent,
                    amount_cent: item.qty_base * receipt_item.unit_price_cent,
                });
            }
            if !over.is_empty() {
                return Err(AppError::PurchaseReturnQtyExceeded { details: over });
            }

            let total_qty_base: i64 = items.iter().map(|item| item.qty_base).sum();
            let total_amount_cent: i64 = items.iter().map(|item| item.amount_cent).sum();
            // P2-3：退货证据附件归属校验（存在 / 私有 / 未被占用 / 本人上传）。
            ensure_claimable_attachment(
                &self.invoices,
                &mut *tx,
                session,
                request.evidence_file_id,
                "evidence_file_id",
                "purchase_return",
            )
            .await?;
            let return_no = self
                .platform
                .next_document_no(&mut *tx, PURCHASE_RETURN_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let return_id = self
                .purchases
                .insert_purchase_return(
                    &mut *tx,
                    &NewPurchaseReturn {
                        return_no: &return_no,
                        receipt_id: receipt.id,
                        supplier_id: receipt.supplier_id,
                        warehouse_id: receipt.warehouse_id,
                        business_date,
                        reason: request.reason.trim(),
                        evidence_file_id: request.evidence_file_id,
                        operator_id: Some(session.session.user_id.get()),
                        total_qty_base,
                        total_amount_cent,
                    },
                    &items,
                )
                .await?;
            claim_attachment(
                &self.invoices,
                &mut *tx,
                request.evidence_file_id,
                "evidence_file_id",
                "purchase_return",
                return_id,
            )
            .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_return",
                        doc_id: return_id,
                        from_status: None,
                        to_status: "draft",
                        event: "created",
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(request.reason.trim()),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_purchase_return_by_no(&mut *tx, &return_no)
                .await?
                .ok_or_else(|| AppError::Internal("退货单落库后读不到".to_owned()))?;
            let response = purchase_return_json(&record, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "purchase_return.created",
                "purchase_return",
                Some(return_id),
                json!({
                    "return_no": return_no,
                    "receipt_no": receipt.receipt_no,
                    "total_qty_base": total_qty_base,
                    "total_amount_cent": total_amount_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_return.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn confirm_purchase_return(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmPurchaseDocRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_MANAGE)?;
        validate_idempotency_key(&request.idempotency_key, "确认采购退货")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "return_no": request.doc_no,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_return.confirm",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序：退货单 → 入库明细（id 升序）→ 库存行（sku 升序）→ 往来。
            let record = self
                .purchases
                .lock_purchase_return_by_no(&mut *tx, &request.doc_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.ensure_doc_scope(session, record.warehouse_id, record.business_date, now)?;
            if record.status != "draft" {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: purchase_return_allowed_actions(&record.status),
                });
            }
            let mut receipt_item_ids: Vec<i64> = record
                .items
                .iter()
                .map(|item| item.receipt_item_id)
                .collect();
            receipt_item_ids.sort_unstable();
            let locked = self
                .purchases
                .lock_purchase_receipt_items(&mut *tx, &receipt_item_ids)
                .await?;
            let locked: HashMap<i64, &PurchaseReceiptItemRecord> =
                locked.iter().map(|item| (item.id, item)).collect();

            let mut over: Vec<FieldError> = Vec::new();
            for (index, item) in record.items.iter().enumerate() {
                let Some(receipt_item) = locked.get(&item.receipt_item_id) else {
                    return Err(AppError::Internal(format!(
                        "退货明细 {} 找不到入库明细 {}",
                        item.id, item.receipt_item_id
                    )));
                };
                if item.qty_base > receipt_item.returnable_base() {
                    over.push(FieldError::at(
                        index,
                        "qty_base",
                        format!(
                            "超过未退数量 {}（基础单位）",
                            receipt_item.returnable_base().max(0)
                        ),
                    ));
                }
            }
            if !over.is_empty() {
                return Err(AppError::PurchaseReturnQtyExceeded { details: over });
            }
            // B2：与「对账单确认」互斥——确认侧持供应商共享锁。
            self.purchases
                .lock_supplier_shared(&mut *tx, record.supplier_id)
                .await?
                .ok_or_else(|| AppError::Internal("退货单关联的供应商不存在".to_owned()))?;
            // 封账：退货业务日落在已确认对账单期间内 → 409（评审 P1-2）。
            ensure_not_frozen(
                &self.purchases,
                &mut *tx,
                record.supplier_id,
                record.business_date,
            )
            .await?;

            let mut lines: Vec<PurchaseReturnOutLine> = record
                .items
                .iter()
                .map(|item| PurchaseReturnOutLine {
                    return_item_id: item.id,
                    sku_id: b2b_core::SkuId::new(item.sku_id),
                    qty_base: item.qty_base,
                })
                .collect();
            lines.sort_by_key(|line| (line.sku_id.get(), line.return_item_id));
            let costs = match self
                .inventory
                .purchase_return_out(
                    &mut *tx,
                    b2b_core::WarehouseId::new(record.warehouse_id),
                    &lines,
                    session.session.user_id.get(),
                )
                .await
            {
                Ok(costs) => costs,
                // 可用库存不足：按采购退货超量口径返回 422（U168）。
                Err(AppError::StockInsufficient(details)) => {
                    return Err(AppError::PurchaseReturnQtyExceeded { details });
                }
                Err(err) => return Err(err),
            };

            for item in &record.items {
                let applied = self
                    .purchases
                    .add_receipt_item_returned(&mut *tx, item.receipt_item_id, item.qty_base)
                    .await?;
                if !applied {
                    return Err(AppError::PurchaseReturnQtyExceeded {
                        details: vec![FieldError::new("qty_base", "退货数量超过入库未退数量")],
                    });
                }
            }

            let mut total_cost_value = Decimal::ZERO;
            for cost in &costs {
                self.purchases
                    .set_purchase_return_item_cost(&mut *tx, cost.return_item_id, cost.amount)
                    .await?;
                total_cost_value += cost.amount;
            }
            let total_amount_cent: i64 = record.items.iter().map(|item| item.amount_cent).sum();
            // 价差快照（D-M4-13）：round(总成本 × 100) − 总退货金额，确认时落库，后续不重算。
            let cost_cent = (total_cost_value * Decimal::from(100))
                .round_dp(0)
                .to_i64()
                .ok_or_else(|| AppError::Internal("退货成本换算溢出".to_owned()))?;
            let price_diff_cent = cost_cent - total_amount_cent;

            let confirmed = self
                .purchases
                .mark_purchase_return_confirmed(
                    &mut *tx,
                    record.id,
                    session.session.user_id.get(),
                    now,
                    total_cost_value,
                    price_diff_cent,
                )
                .await?;
            if !confirmed {
                return Err(AppError::StateConflict {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }

            self.purchases
                .insert_ledger_entry(
                    &mut *tx,
                    &NewLedgerEntry {
                        supplier_id: record.supplier_id,
                        entry_date: record.business_date,
                        kind: "return",
                        amount_cent: -total_amount_cent,
                        source_type: "purchase_return",
                        source_id: Some(record.id),
                        source_no: Some(&record.return_no),
                        note: "",
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "purchase_return",
                        doc_id: record.id,
                        from_status: Some("draft"),
                        to_status: "confirmed",
                        event: "confirm",
                        operator_id: Some(session.session.user_id.get()),
                        reason: Some(&record.reason),
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;

            let updated = self
                .purchases
                .find_purchase_return_by_no(&mut *tx, &record.return_no)
                .await?
                .ok_or_else(|| AppError::Internal("退货单确认后读不到".to_owned()))?;
            let response = purchase_return_json(&updated, session.group.cost_visible());
            self.append_audit(
                &mut *tx,
                session,
                "purchase_return.confirmed",
                "purchase_return",
                Some(record.id),
                json!({
                    "return_no": record.return_no,
                    "receipt_no": record.receipt_no,
                    "total_amount_cent": total_amount_cent,
                    "price_diff_cent": price_diff_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "purchase_return.confirm",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 付款 / 收回退款

    pub async fn list_supplier_payments(
        &self,
        session: Option<&SessionView>,
        request: &ListSupplierPaymentsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_VIEW)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_payment_kind(request.kind.as_deref())?;
        validate_doc_status(request.status.as_deref())?;
        let now = self.clock.now();
        let scope = self.purchase_scope_of(session, now);
        let filter = SupplierPaymentFilter {
            supplier_id: request.supplier_id,
            kind: request.kind.clone(),
            status: request.status.clone(),
            date_from: parse_date(request.date_from.as_deref(), "date_from")?,
            date_to: parse_date(request.date_to.as_deref(), "date_to")?,
            scope_after_date: scope.after_date,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_supplier_payments(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(supplier_payment_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_supplier_payment(
        &self,
        session: Option<&SessionView>,
        request: &CreateSupplierPaymentRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_PAY)?;
        validate_idempotency_key(&request.idempotency_key, "登记供应商付款")?;
        let mut errors = Vec::new();
        if !matches!(request.kind.as_str(), "payment" | "supplier_refund") {
            errors.push(FieldError::new("kind", "款项类型非法"));
        }
        if !matches!(request.method.as_str(), "bank" | "cash" | "offset") {
            errors.push(FieldError::new("method", "付款方式非法"));
        }
        if request.amount_cent <= 0 {
            errors.push(FieldError::new("amount_cent", "金额必须大于 0"));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let now = self.clock.now();
        let business_date = self.resolve_business_date(request.business_date.as_deref(), now)?;
        let hash = quote_version_hash(&json!({
            "supplier_id": request.supplier_id,
            "kind": request.kind,
            "amount_cent": request.amount_cent,
            "business_date": business_date.format("%Y-%m-%d").to_string(),
            "method": request.method,
            "voucher_file_id": request.voucher_file_id,
            "note": request.note,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "supplier_payment.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let supplier = self
                .purchases
                .lock_supplier_shared(&mut *tx, request.supplier_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("supplier_id", "供应商不存在")])
                })?;
            if supplier.status != "active" {
                return Err(AppError::SupplierDisabled {
                    supplier_id: request.supplier_id,
                });
            }
            // 封账：补录付款到已确认对账单期间 → 409（评审 P1-2）。
            ensure_not_frozen(
                &self.purchases,
                &mut *tx,
                request.supplier_id,
                business_date,
            )
            .await?;
            // P2-3：付款凭证附件归属校验（存在 / 私有 / 未被占用 / 本人上传）。
            ensure_claimable_attachment(
                &self.invoices,
                &mut *tx,
                session,
                request.voucher_file_id,
                "voucher_file_id",
                "supplier_payment",
            )
            .await?;
            let payment_no = self
                .platform
                .next_document_no(&mut *tx, SUPPLIER_PAYMENT_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let payment_id = self
                .purchases
                .insert_supplier_payment(
                    &mut *tx,
                    &NewSupplierPayment {
                        payment_no: &payment_no,
                        supplier_id: request.supplier_id,
                        kind: &request.kind,
                        amount_cent: request.amount_cent,
                        business_date,
                        method: &request.method,
                        voucher_file_id: request.voucher_file_id,
                        operator_id: Some(session.session.user_id.get()),
                        note: request.note.trim(),
                    },
                )
                .await?;
            claim_attachment(
                &self.invoices,
                &mut *tx,
                request.voucher_file_id,
                "voucher_file_id",
                "supplier_payment",
                payment_id,
            )
            .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "supplier_payment",
                        doc_id: payment_id,
                        from_status: None,
                        to_status: "draft",
                        event: "created",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_supplier_payment_by_no(&mut *tx, &payment_no)
                .await?
                .ok_or_else(|| AppError::Internal("付款单落库后读不到".to_owned()))?;
            // 提示字段：当前应付余额 + 疑似重复付款（草稿不动余额，故 balance_after 为 null）
            let current_balance_cent = self
                .purchases
                .supplier_balance(&mut *tx, request.supplier_id)
                .await?;
            let duplicate_suspect = self
                .purchases
                .has_duplicate_confirmed_payment(
                    &mut *tx,
                    request.supplier_id,
                    &request.kind,
                    request.amount_cent,
                    business_date,
                    &request.method,
                    None,
                )
                .await?;
            let response = supplier_payment_json_with_hints(
                &record,
                current_balance_cent,
                None,
                false,
                duplicate_suspect,
            );
            self.append_audit(
                &mut *tx,
                session,
                "supplier_payment.created",
                "supplier_payment",
                Some(payment_id),
                json!({
                    "payment_no": payment_no,
                    "kind": request.kind,
                    "amount_cent": request.amount_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "supplier_payment.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn confirm_supplier_payment(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmPurchaseDocRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, PURCHASE_PAY)?;
        validate_idempotency_key(&request.idempotency_key, "确认供应商付款")?;
        let now = self.clock.now();
        // 资金事务（R5 / 评审 P1-1）：付款凭证（单据终态）、应付（往来台账）与状态流水同事务提交，
        // 任一步失败整体回滚；`synchronous_commit=on` 由资金事务保证。
        let (replayed, response) = crate::funds::confirm_supplier_payment(
            self.uow.as_ref(),
            crate::funds::PurchaseFundsDeps {
                purchases: &self.purchases,
                platform: &self.platform,
            },
            session,
            &request.doc_no,
            &request.idempotency_key,
            now,
            request.request_id.as_deref(),
        )
        .await?;
        Ok(PurchaseResult { replayed, response })
    }

    // ---------------------------------------------------------------- 期间对账单

    pub async fn list_supplier_settlements(
        &self,
        session: Option<&SessionView>,
        request: &ListSupplierSettlementsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        validate_settlement_status(request.status.as_deref())?;
        let filter = b2b_modules::SupplierSettlementFilter {
            supplier_id: request.supplier_id,
            status: request.status.clone(),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_supplier_settlements(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(supplier_settlement_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn create_supplier_settlement(
        &self,
        session: Option<&SessionView>,
        request: &CreateSupplierSettlementRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        validate_idempotency_key(&request.idempotency_key, "生成供应商对账单")?;
        if request.supplier_id <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "supplier_id",
                "供应商 id 必须为正数",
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
        // 不得提前生成：期间结束日不得晚于当前业务日（评审 P1-2）。
        if period_end > self.shop_tz.business_date(self.clock.now()) {
            return Err(AppError::Validation(vec![FieldError::new(
                "period_end",
                "期间结束日期不得晚于当前业务日（不得提前生成对账单）",
            )]));
        }
        let hash = quote_version_hash(&json!({
            "supplier_id": request.supplier_id,
            "period_start": period_start.format("%Y-%m-%d").to_string(),
            "period_end": period_end.format("%Y-%m-%d").to_string(),
            "expected_closing_cent": request.expected_closing_cent,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "supplier_settlement.create",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            // 供应商行锁：同一供应商的并发生成在此排队。
            let supplier = self
                .purchases
                .lock_supplier(&mut *tx, request.supplier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if self
                .purchases
                .has_overlapping_supplier_settlement(
                    &mut *tx,
                    request.supplier_id,
                    period_start,
                    period_end,
                )
                .await?
            {
                return Err(AppError::SettlementPeriodOverlap {
                    current_status: "draft".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            let totals = self
                .purchases
                .supplier_period_totals(&mut *tx, request.supplier_id, period_start, period_end)
                .await?;
            // 汇总与台账逐行勾稽：期末必须等于期间结束日（含）之前的台账合计。
            if totals.closing_balance_cent != totals.ledger_closing_cent {
                return Err(AppError::ReconAmountMismatch {
                    details: vec![FieldError::new(
                        "closing_balance_cent",
                        format!(
                            "期末 {} 与台账逐行合计 {} 不一致",
                            totals.closing_balance_cent, totals.ledger_closing_cent
                        ),
                    )],
                });
            }
            if let Some(expected) = request.expected_closing_cent {
                if expected != totals.closing_balance_cent {
                    return Err(AppError::ReconAmountMismatch {
                        details: vec![FieldError::new(
                            "expected_closing_cent",
                            format!("与账本汇总期末 {} 不符", totals.closing_balance_cent),
                        )],
                    });
                }
            }
            let settlement_id = self
                .purchases
                .insert_supplier_settlement(
                    &mut *tx,
                    &NewSupplierSettlement {
                        supplier_id: request.supplier_id,
                        period_start,
                        period_end,
                        opening_balance_cent: totals.opening_balance_cent,
                        receipt_cent: totals.receipt_cent,
                        return_cent: totals.return_cent,
                        payment_cent: totals.payment_cent,
                        supplier_refund_cent: totals.supplier_refund_cent,
                        adjustment_cent: totals.adjustment_cent,
                        closing_balance_cent: totals.closing_balance_cent,
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "supplier_settlement",
                        doc_id: settlement_id,
                        from_status: None,
                        to_status: "draft",
                        event: "created",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let record = self
                .purchases
                .find_supplier_settlement(&mut *tx, settlement_id)
                .await?
                .ok_or_else(|| AppError::Internal("对账单落库后读不到".to_owned()))?;
            let response = supplier_settlement_json(&record);
            self.append_audit(
                &mut *tx,
                session,
                "supplier_settlement.created",
                "supplier_settlement",
                Some(settlement_id),
                json!({
                    "supplier_id": supplier.id,
                    "period_start": record.period_start.format("%Y-%m-%d").to_string(),
                    "period_end": record.period_end.format("%Y-%m-%d").to_string(),
                    "closing_balance_cent": record.closing_balance_cent,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "supplier_settlement.create",
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn confirm_supplier_settlement(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmSupplierSettlementRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        validate_idempotency_key(&request.idempotency_key, "确认供应商对账单")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "settlement_id": request.settlement_id,
            "action": "confirm",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    "supplier_settlement.confirm",
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .purchases
                .lock_supplier_settlement(&mut *tx, request.settlement_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if record.status != "draft" {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: supplier_settlement_allowed_actions(&record.status),
                });
            }
            // B2（评审阻断）：与生成同锁（供应商 `FOR UPDATE`），与「读封账 + 写往来」的入账事务互斥；
            // 并在锁内按**当前台账**重算、与单据快照逐项比对——生成后期间内又有入账时不得把旧快照
            // 置为 confirmed，必须作废后重新生成。
            self.purchases
                .lock_supplier(&mut *tx, record.supplier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let totals = self
                .purchases
                .supplier_period_totals(
                    &mut *tx,
                    record.supplier_id,
                    record.period_start,
                    record.period_end,
                )
                .await?;
            let mut mismatches: Vec<FieldError> = Vec::new();
            for (field, stored, current) in [
                (
                    "opening_balance_cent",
                    record.opening_balance_cent,
                    totals.opening_balance_cent,
                ),
                ("receipt_cent", record.receipt_cent, totals.receipt_cent),
                ("return_cent", record.return_cent, totals.return_cent),
                ("payment_cent", record.payment_cent, totals.payment_cent),
                (
                    "supplier_refund_cent",
                    record.supplier_refund_cent,
                    totals.supplier_refund_cent,
                ),
                (
                    "adjustment_cent",
                    record.adjustment_cent,
                    totals.adjustment_cent,
                ),
                (
                    "closing_balance_cent",
                    record.closing_balance_cent,
                    totals.closing_balance_cent,
                ),
            ] {
                if stored != current {
                    mismatches.push(FieldError::new(
                        field,
                        format!(
                            "生成后期间内台账已变动（单据 {stored}，当前台账 {current}）：请作废该对账单后重新生成"
                        ),
                    ));
                }
            }
            if !mismatches.is_empty() {
                return Err(AppError::ReconAmountMismatch {
                    details: mismatches,
                });
            }
            let confirmed = self
                .purchases
                .mark_supplier_settlement_confirmed(
                    &mut *tx,
                    record.id,
                    session.session.user_id.get(),
                    now,
                )
                .await?;
            if !confirmed {
                return Err(AppError::StateConflict {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            self.purchases
                .insert_doc_status_log(
                    &mut *tx,
                    &NewDocStatusLog {
                        doc_type: "supplier_settlement",
                        doc_id: record.id,
                        from_status: Some("draft"),
                        to_status: "confirmed",
                        event: "confirm",
                        operator_id: Some(session.session.user_id.get()),
                        reason: None,
                        request_id: request.request_id.as_deref(),
                    },
                )
                .await?;
            let updated = self
                .purchases
                .find_supplier_settlement(&mut *tx, record.id)
                .await?
                .ok_or_else(|| AppError::Internal("对账单确认后读不到".to_owned()))?;
            let response = supplier_settlement_json(&updated);
            self.append_audit(
                &mut *tx,
                session,
                "supplier_settlement.confirmed",
                "supplier_settlement",
                Some(record.id),
                json!({"supplier_id": record.supplier_id, "closing_balance_cent": record.closing_balance_cent}),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    "supplier_settlement.confirm",
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 作废供应商对账单（评审 P1-2）。
    ///
    /// - `draft`：直接作废（物理删除），该 `(供应商, 期间)` 可重新生成；
    /// - `confirmed`：仅当期间内**没有已确认付款**时可作废（重开）；已付款不可作废 409；
    /// - 作废后期间解冻，倒签 / 补录可重新入账。
    ///
    /// 锁序：对账单（`FOR UPDATE`）→ 期间内已确认付款计数（读）→ 条件删除。
    pub async fn void_supplier_settlement(
        &self,
        session: Option<&SessionView>,
        request: &VoidSupplierSettlementRequest,
    ) -> Result<PurchaseResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        validate_idempotency_key(&request.idempotency_key, "作废供应商对账单")?;
        let hash = quote_version_hash(&json!({
            "settlement_id": request.settlement_id,
            "action": "void",
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    SUPPLIER_SETTLEMENT_VOID_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PurchaseResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .purchases
                .lock_supplier_settlement(&mut *tx, request.settlement_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if !matches!(record.status.as_str(), "draft" | "confirmed") {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if record.status == "confirmed" {
                let paid = self
                    .purchases
                    .count_confirmed_payments_in_period(
                        &mut *tx,
                        record.supplier_id,
                        record.period_start,
                        record.period_end,
                    )
                    .await?;
                if paid > 0 {
                    // 已付款不可作废：期间内已有**确认付款**（收回退款不计），差异只能走冲正 / 新期间。
                    return Err(AppError::StateConflict {
                        current_status: record.status.clone(),
                        allowed_actions: Vec::new(),
                    });
                }
            }
            let deleted = self
                .purchases
                .delete_supplier_settlement(&mut *tx, record.id, &record.status)
                .await?;
            if !deleted {
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            let period_start = record.period_start.format("%Y-%m-%d").to_string();
            let period_end = record.period_end.format("%Y-%m-%d").to_string();
            let response = json!({
                "id": record.id,
                "supplier_id": record.supplier_id,
                "period_start": period_start,
                "period_end": period_end,
                "status": "voided",
            });
            self.append_audit(
                &mut *tx,
                session,
                "supplier_settlement.voided",
                "supplier_settlement",
                Some(record.id),
                json!({
                    "supplier_id": record.supplier_id,
                    "period_start": period_start,
                    "period_end": period_end,
                    "previous_status": record.status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    SUPPLIER_SETTLEMENT_VOID_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PurchaseResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    // ---------------------------------------------------------------- 往来对账

    pub async fn list_supplier_reconciliation(
        &self,
        session: Option<&SessionView>,
        request: &ListSupplierReconciliationRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_reconcile_view_permission(session)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let filter = b2b_modules::SupplierReconciliationFilter {
            supplier_id: request.supplier_id,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_supplier_reconciliation(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(supplier_reconciliation_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 供应商对账导出（`export.execute` + `finance.reconcile`，T-07 独立授权）。
    pub async fn export_supplier_reconciliation(
        &self,
        session: Option<&SessionView>,
        request: &ListSupplierReconciliationRequest,
    ) -> Result<String, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        // 导出必须同时持有导出授权与对账授权；未授权 403 且不生成文件。
        ensure_finance_permission(session, EXPORT_PERMISSION)?;
        ensure_finance_permission(session, RECONCILE_PERMISSION)?;
        let (page, page_size) = export_page(request.page, request.page_size)?;
        let filter = b2b_modules::SupplierReconciliationFilter {
            supplier_id: request.supplier_id,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .purchases
                .list_supplier_reconciliation(&mut *tx, &filter)
                .await?;
            let mut csv = String::from(
                "supplier_id,code,name,balance_cent,receipt_cent,return_cent,payment_cent,supplier_refund_cent\n",
            );
            for row in &items {
                csv.push_str(&format!(
                    "{},{},{},{},{},{},{},{}\n",
                    row.supplier_id,
                    csv_text(&row.code),
                    csv_text(&row.name),
                    row.balance_cent,
                    row.receipt_cent,
                    row.return_cent,
                    row.payment_cent,
                    row.supplier_refund_cent,
                ));
            }
            self.append_audit(
                &mut *tx,
                session,
                "reconciliation.exported",
                "supplier_reconciliation",
                None,
                json!({
                    "supplier_id": request.supplier_id,
                    "page": page,
                    "page_size": page_size,
                    "total": total,
                    "rows": items.len(),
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

    /// 采购数据范围：仓库集合 + 时间下限（D-M4-18 默认近 24 个月，与权限组近 N 月取更晚者）。
    fn purchase_scope_of(&self, session: &SessionView, now: DateTime<Utc>) -> PurchaseScope {
        let data = &session.group.data;
        let warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
        let empty_warehouses = warehouse_ids.as_ref().is_some_and(Vec::is_empty);
        let today = self.shop_tz.business_date(now);
        let mut after_date = today.checked_sub_months(Months::new(DEFAULT_MONTHS_BACK));
        if let Some(months) = data.months_limit {
            let limit = u32::try_from(months).unwrap_or(u32::MAX);
            if let Some(after) = now.checked_sub_months(Months::new(limit)) {
                let session_after = self.shop_tz.business_date(after);
                after_date =
                    Some(after_date.map_or(session_after, |current| current.max(session_after)));
            }
        }
        PurchaseScope {
            warehouse_ids,
            after_date,
            empty_warehouses,
        }
    }

    /// 单对象范围判定：仓库（空集合 fail-closed 403）+ 权限组显式配置的近 N 月。
    ///
    /// 列表的「默认近 24 个月」是查询默认值（由列表注入），详情只按权限组显式配置判定，
    /// 避免历史单据无法下钻。
    fn ensure_doc_scope(
        &self,
        session: &SessionView,
        warehouse_id: i64,
        business_date: NaiveDate,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        ensure_warehouse_scope(session, warehouse_id)?;
        if let Some(months) = session.group.data.months_limit {
            let limit = u32::try_from(months).unwrap_or(u32::MAX);
            if let Some(after) = now.checked_sub_months(Months::new(limit)) {
                if business_date < self.shop_tz.business_date(after) {
                    return Err(AppError::Forbidden);
                }
            }
        }
        Ok(())
    }

    /// 目标仓必须存在且启用（`CatalogFacade::warehouses` 只返回启用中的仓库）。
    async fn ensure_active_warehouse(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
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

/// 封账判定（评审 P1-2）：业务日落在**已确认**对账单期间内 → 409。
///
/// 倒签 / 补录 / 退货 / 付款等会写往来台账的动作都走这里；`allowed_actions` 给出
/// `void_settlement`（先作废对账单再改），前端直接渲染，不自行推断。
pub(crate) async fn ensure_not_frozen(
    purchases: &PurchaseFacade,
    tx: &mut dyn b2b_core::TransactionHandle,
    supplier_id: i64,
    entry_date: NaiveDate,
) -> Result<(), AppError> {
    if let Some(frozen) = purchases
        .find_frozen_settlement(tx, supplier_id, entry_date)
        .await?
    {
        return Err(AppError::StateConflict {
            current_status: frozen.status,
            allowed_actions: vec!["void_settlement".to_owned()],
        });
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

/// 供应商往来对账：采购查询或财务对账任一授权即可。
fn ensure_reconcile_view_permission(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer {
        return Err(AppError::Forbidden);
    }
    if session.group.has_permission(PURCHASE_VIEW)
        || session.group.has_permission(RECONCILE_PERMISSION)
    {
        return Ok(());
    }
    Err(AppError::Forbidden)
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

/// P2-3：附件归属守卫（与 M4-05 B1 同口径）——文件必须存在、私有、未被任何单据占用，
/// 且必须是**本人上传**的（避免引用他人私有附件）；占用判重由 `claim_file_for_owner`
/// 的条件更新兜底，本函数只做前置校验。
async fn ensure_claimable_attachment(
    invoices: &InvoiceFacade,
    tx: &mut dyn b2b_core::TransactionHandle,
    session: &SessionView,
    file_id: Option<i64>,
    field: &str,
    owner_type: &str,
) -> Result<(), AppError> {
    let Some(file_id) = file_id.filter(|id| *id > 0) else {
        return Ok(());
    };
    let Some(file) = invoices.find_file_basic(tx, file_id).await? else {
        return Err(AppError::Validation(vec![FieldError::new(
            field,
            format!("附件文件 {file_id} 不存在"),
        )]));
    };
    if file.visibility != "private" {
        return Err(AppError::Validation(vec![FieldError::new(
            field,
            "附件必须是私有文件",
        )]));
    }
    let occupied = file.owner_id.is_some()
        || file
            .owner_type
            .as_deref()
            .is_some_and(|kind| kind != owner_type);
    if occupied {
        return Err(AppError::Validation(vec![FieldError::new(
            field,
            "该附件已被其它单据占用，不得复用",
        )]));
    }
    if file
        .created_by
        .is_some_and(|owner| owner != session.session.user_id.get())
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// P2-3：建单后把附件归属到本单据（条件更新，0 行说明已被并发占用 → 422，事务回滚）。
async fn claim_attachment(
    invoices: &InvoiceFacade,
    tx: &mut dyn b2b_core::TransactionHandle,
    file_id: Option<i64>,
    field: &str,
    owner_type: &str,
    owner_id: i64,
) -> Result<(), AppError> {
    let Some(file_id) = file_id.filter(|id| *id > 0) else {
        return Ok(());
    };
    if !invoices
        .claim_file_for_owner(tx, file_id, owner_type, owner_id)
        .await?
    {
        return Err(AppError::Validation(vec![FieldError::new(
            field,
            "该附件已被其它单据占用，不得复用",
        )]));
    }
    Ok(())
}

fn validate_supplier_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "active" | "disabled") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "供应商状态非法",
            )]));
        }
    }
    Ok(())
}

fn validate_purchase_order_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(
            status,
            "draft" | "submitted" | "partially_received" | "completed" | "closed" | "cancelled"
        ) {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "采购单状态非法",
            )]));
        }
    }
    Ok(())
}

fn validate_doc_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "draft" | "confirmed") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "单据状态非法",
            )]));
        }
    }
    Ok(())
}

fn validate_payment_kind(kind: Option<&str>) -> Result<(), AppError> {
    if let Some(kind) = kind {
        if !matches!(kind, "payment" | "supplier_refund") {
            return Err(AppError::Validation(vec![FieldError::new(
                "kind",
                "款项类型非法",
            )]));
        }
    }
    Ok(())
}

fn validate_settlement_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "draft" | "confirmed") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "对账单状态非法",
            )]));
        }
    }
    Ok(())
}

/// 导出分页：单页上限 1000，超限 422（与 M4-06 同口径）。
fn export_page(page: i64, page_size: i64) -> Result<(i64, i64), AppError> {
    const MAX_EXPORT_PAGE_SIZE: i64 = 1000;
    if page_size > MAX_EXPORT_PAGE_SIZE {
        return Err(AppError::Validation(vec![FieldError::new(
            "page_size",
            format!("导出单页上限 {MAX_EXPORT_PAGE_SIZE} 行，请收窄筛选或按 page 分页导出"),
        )]));
    }
    let page = page.max(1);
    let page_size = if page_size <= 0 {
        MAX_EXPORT_PAGE_SIZE
    } else {
        page_size
    };
    Ok((page, page_size))
}

/// CSV 文本字段转义：首字符 `= + - @` 前置 `'`，含逗号/引号/换行加引号。
fn csv_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    if value.starts_with(['=', '+', '-', '@']) {
        out.push('\'');
    }
    if value.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for ch in value.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
    } else {
        out.push_str(value);
    }
    out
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
                warn!(error = %rollback_err, "采购用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
