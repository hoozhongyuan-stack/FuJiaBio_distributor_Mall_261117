//! 售后申请与审核用例（M4-02，C19 / U127–U130 / U143 / U181）。
//!
//! - 客户自助：仅本人已签收订单且在 `signed_at + after_sale_days` 内；
//! - 后台代客发起：`after_sale.manage` + 四维范围（客户归属），标注客诉代发起（`is_complaint=true`）；
//! - 审核前 `pending_review` 不占用可退量/可退额；审核通过时在订单锁内复核并占用；
//! - 审核 = 订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）→ 占用聚合读 → 条件更新；
//! - 撤回/审核幂等键按 `(scope,key,actor_identity_id)` 隔离，失败整体回滚。
//!
//! 锁序（AGENTS.md R3，M4-02 登记）：`订单 → 售后单 → 售后明细聚合读`；撤回/提交为单行/只读。

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, CustomerId, FieldError, ShopTimeZone};
use b2b_modules::{
    AfterSaleAdminFilter, AfterSaleCustomerFilter, AfterSaleFacade, AfterSaleReceiveItemUpdate,
    AfterSaleReceiveUpdate, AfterSaleRecord, AfterSaleRestockLine, AuditEntry, AuditResult,
    CustomerFacade, CustomerScope, DeliveryFacade, IdempotencyOutcome, IdentityFacade,
    IdentityKind, InventoryFacade, InvoiceFacade, NewAfterSale, NewAfterSaleItem, NewOutboxEvent,
    OutboundFacade, PlatformFacade, RefundExecutionFacade, SalespersonScope, SessionView,
    TradeFacade, after_sale_allowed_actions, after_sale_json,
};
use chrono::{Duration, Months};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// 幂等作用域（与契约一致）。
pub const AFTER_SALE_CREATE_SCOPE: &str = "after_sale.create";
pub const AFTER_SALE_WITHDRAW_SCOPE: &str = "after_sale.withdraw";
pub const AFTER_SALE_REVIEW_SCOPE: &str = "after_sale.review";
pub const AFTER_SALE_RECEIVE_SCOPE: &str = "after_sale.receive";
/// 售后单号前缀（PRD §2.3 两位大写前缀）。
pub const AFTER_SALE_PREFIX: &str = "AS";

const AFTER_SALE_STATUSES: &[&str] = &[
    "pending_review",
    "approved",
    "rejected",
    "awaiting_goods",
    "refund_pending",
    "refunding",
    "refunded",
    "cancelled",
    "closed",
];

/// 提交售后的一行明细（销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAfterSaleItem {
    pub order_item_id: i64,
    pub qty: i64,
    pub refund_cent: i64,
}

/// 提交售后请求（`POST /orders/{order_no}/after-sales`）。
#[derive(Debug, Clone)]
pub struct CreateAfterSaleRequest {
    pub order_no: String,
    pub kind: String,
    pub reason: String,
    pub description: String,
    /// `None` = 未显式传：员工代客发起缺省按客诉代发起（U129，`true`），客户缺省 `false`；
    /// 显式 `false` 可关闭客诉标记（M4-10 复评 P2-2：PC 勾选框真正落库）。
    pub is_complaint: Option<bool>,
    pub proof_file_ids: Vec<i64>,
    pub items: Vec<CreateAfterSaleItem>,
    pub acting_customer_id: Option<CustomerId>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 售后列表请求（客户本人 / 后台）。
#[derive(Debug, Clone, Default)]
pub struct AfterSaleListRequest {
    pub status: Option<String>,
    pub order_no: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 撤回售后请求。
#[derive(Debug, Clone)]
pub struct WithdrawAfterSaleRequest {
    pub after_sale_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 审核售后请求。
#[derive(Debug, Clone)]
pub struct ReviewAfterSaleRequest {
    pub after_sale_no: String,
    pub decision: String,
    pub reject_reason: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 收货登记的一行入参（销售单位；M4-03 U131/U133）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiveAfterSaleItem {
    pub order_item_id: i64,
    pub received_qty: i64,
    pub restock_qty: i64,
    pub damage_qty: i64,
}

/// 收货登记请求（`POST /after-sales/{after_sale_no}/receive`）。
#[derive(Debug, Clone)]
pub struct ReceiveAfterSaleRequest {
    pub after_sale_no: String,
    pub warehouse_id: i64,
    pub remark: String,
    pub items: Vec<ReceiveAfterSaleItem>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 提交/撤回/审核/收货结果：`replayed` 区分首次与幂等重放。
#[derive(Debug, Clone)]
pub struct AfterSaleResult {
    pub replayed: bool,
    pub response: Value,
}

/// 售后用例。
#[derive(Clone)]
pub struct AfterSaleWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    customer: Arc<CustomerFacade>,
    identity: Arc<IdentityFacade>,
    delivery: Arc<DeliveryFacade>,
    after_sales: Arc<AfterSaleFacade>,
    inventory: Arc<InventoryFacade>,
    outbounds: Arc<OutboundFacade>,
    /// M4-10：售后详情附带最近一笔退款摘要（跨模块只走门面，R2）。
    refunds: Arc<RefundExecutionFacade>,
    /// M4-10：举证文件 id 回读（`files` 表归发票/附件模块，跨模块只经 `InvoiceFacade`）。
    invoices: Arc<InvoiceFacade>,
}

impl AfterSaleWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        customer: Arc<CustomerFacade>,
        identity: Arc<IdentityFacade>,
        delivery: Arc<DeliveryFacade>,
        after_sales: Arc<AfterSaleFacade>,
        inventory: Arc<InventoryFacade>,
        outbounds: Arc<OutboundFacade>,
        refunds: Arc<RefundExecutionFacade>,
        invoices: Arc<InvoiceFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            customer,
            identity,
            delivery,
            after_sales,
            inventory,
            outbounds,
            refunds,
            invoices,
        }
    }

    /// 售后响应 + 举证文件 id（M4-10）：附件下载鉴权（U144）的消费方。
    async fn json_with_proofs(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        record: &AfterSaleRecord,
        cost_visible: bool,
        commission_visible: bool,
    ) -> Result<Value, AppError> {
        let mut body = after_sale_json(record, cost_visible, commission_visible);
        body["proof_file_ids"] = json!(
            self.invoices
                .list_files_by_owner(tx, "after_sale_proof", record.after_sale_id)
                .await?
        );
        Ok(body)
    }

    /// 提交售后（客户本人或客服代客发起）。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        request: &CreateAfterSaleRequest,
    ) -> Result<AfterSaleResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_create(request)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let mut proof_files = request.proof_file_ids.clone();
        proof_files.sort_unstable();
        proof_files.dedup();

        let mut sorted_items = request.items.clone();
        sorted_items.sort_by_key(|item| item.order_item_id);
        let request_hash = quote_version_hash(&json!({
            "order_no": request.order_no,
            "kind": request.kind,
            "reason": request.reason,
            "description": request.description,
            "is_complaint": request.is_complaint,
            "proof_file_ids": &proof_files,
            "items": sorted_items.iter().map(|item| json!({
                "order_item_id": item.order_item_id,
                "qty": item.qty,
                "refund_cent": item.refund_cent,
            })).collect::<Vec<_>>(),
            "acting_customer_id": request.acting_customer_id.map(CustomerId::get),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    AFTER_SALE_CREATE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(AfterSaleResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let is_staff = session.session.identity_kind != IdentityKind::Customer;
            let denial_permission = if is_staff {
                "after_sale.manage"
            } else {
                "after_sale.view"
            };
            let (customer_id, proof_owner_user_id) = match self
                .resolve_customer(&mut *tx, session, request.acting_customer_id)
                .await
            {
                Ok(value) => value,
                Err(err) => {
                    if matches!(err, AppError::Forbidden | AppError::CustomerDisabled) {
                        self.record_access_denied(
                            session,
                            denial_permission,
                            "/api/v1/orders/{order_no}/after-sales",
                            "after_sale",
                            None,
                            request.request_id.as_deref(),
                        )
                        .await;
                    }
                    return Err(err);
                }
            };
            if !is_staff && request.is_complaint == Some(true) {
                return Err(AppError::Validation(vec![FieldError::new(
                    "is_complaint",
                    "仅后台代客发起可标注客诉代发起",
                )]));
            }
            // M4-10 复评 P2-2：员工代客发起缺省为客诉代发起（U129），显式 false 可关闭；
            // 客户侧恒为 false。
            let is_complaint = if is_staff {
                request.is_complaint.unwrap_or(true)
            } else {
                false
            };

            let order = self
                .trade
                .find_order_detail(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if order.customer_id != customer_id {
                self.record_access_denied(
                    session,
                    denial_permission,
                    "/api/v1/orders/{order_no}/after-sales",
                    "order",
                    Some(order.order_id.get()),
                    request.request_id.as_deref(),
                )
                .await;
                return Err(AppError::Forbidden);
            }
            if is_staff {
                // P2-1：后台代客发起与详情/审核同口径，统一走共享四维范围
                // （仓库 / customer_scope / salesperson_scope 含订单快照 / 近 N 月）。
                if let Err(err) = crate::order::ensure_staff_scope(
                    session,
                    "after_sale.manage",
                    order.warehouse_id.get(),
                    order.customer_salesperson_id,
                    order.salesperson_id,
                    order.placed_at,
                    now,
                ) {
                    if matches!(err, AppError::Forbidden) {
                        self.record_access_denied(
                            session,
                            "after_sale.manage",
                            "/api/v1/orders/{order_no}/after-sales",
                            "order",
                            Some(order.order_id.get()),
                            request.request_id.as_deref(),
                        )
                        .await;
                    }
                    return Err(err);
                }
            }

            // 订单状态与自助时限（C19 / U129）。
            if is_staff {
                let proxy_allowed = order.status == "completed"
                    || (request.kind == "refund_only"
                        && matches!(
                            order.status.as_str(),
                            "pending_print"
                                | "pending_outbound"
                                | "pending_assign"
                                | "pending_grab"
                                | "pending_delivery"
                                | "delivering"
                        ));
                if !proxy_allowed {
                    return Err(AppError::StateConflict {
                        current_status: order.status.clone(),
                        allowed_actions: b2b_modules::trade::allowed_actions_for(&order.status),
                    });
                }
            } else {
                if order.status != "completed" {
                    return Err(AppError::StateConflict {
                        current_status: order.status.clone(),
                        allowed_actions: b2b_modules::trade::allowed_actions_for(&order.status),
                    });
                }
                let task = self
                    .delivery
                    .find_task_by_order(&mut *tx, &order.order_no)
                    .await?;
                let signed_at = task
                    .as_ref()
                    .and_then(|task| task.signed_at)
                    .ok_or(AppError::AfterSaleWindowExpired)?;
                let days = self.customer.shop_after_sale_days(&mut *tx).await?;
                let deadline = signed_at + Duration::days(days);
                if now > deadline {
                    return Err(AppError::AfterSaleWindowExpired);
                }
            }

            let occupied = self
                .after_sales
                .occupied_for_order(&mut *tx, order.order_id.get())
                .await?;
            let occupied_map: HashMap<i64, (i64, i64)> = occupied
                .iter()
                .map(|item| (item.order_item_id, (item.qty, item.refund_cent)))
                .collect();
            let line_map: HashMap<i64, &b2b_modules::OrderLineView> = order
                .items
                .iter()
                .map(|item| (item.order_item_id, item))
                .collect();

            let mut qty_errors = Vec::new();
            let mut amount_errors = Vec::new();
            for (index, item) in request.items.iter().enumerate() {
                let Some(line) = line_map.get(&item.order_item_id) else {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        format!("items[{index}].order_item_id"),
                        "订单行不存在",
                    )]));
                };
                let (occ_qty, occ_amount) = occupied_map
                    .get(&item.order_item_id)
                    .copied()
                    .unwrap_or((0, 0));
                let available_qty = line.qty - line.returned_qty - occ_qty;
                if item.qty > available_qty {
                    qty_errors.push(FieldError::at(
                        index,
                        format!("items[{index}].qty"),
                        format!(
                            "申请数量 {} 超过可申请数量 {}",
                            item.qty,
                            available_qty.max(0)
                        ),
                    ));
                }
                let available_amount = line.net_amount_cent - line.refunded_cent - occ_amount;
                if item.refund_cent > available_amount {
                    amount_errors.push(FieldError::at(
                        index,
                        format!("items[{index}].refund_cent"),
                        format!(
                            "申请退款 {} 分超过可退金额 {} 分",
                            item.refund_cent,
                            available_amount.max(0)
                        ),
                    ));
                }
            }
            if !qty_errors.is_empty() {
                return Err(AppError::AfterSaleQtyExceeds {
                    details: qty_errors,
                });
            }
            if !amount_errors.is_empty() {
                return Err(AppError::AfterSaleAmountExceeds {
                    details: amount_errors,
                });
            }

            let after_sale_no = self
                .platform
                .next_document_no(&mut *tx, AFTER_SALE_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let new_input = NewAfterSale {
                after_sale_no,
                order_id: order.order_id.get(),
                customer_id,
                kind: request.kind.clone(),
                initiated_by: if is_staff { "staff" } else { "customer" }.to_owned(),
                initiator_id: Some(session.session.user_id.get()),
                initiated_channel: if is_staff { "admin" } else { "miniprogram" }.to_owned(),
                // 后台代客发起缺省标注「客诉代发起」（PRD §9.1 / U129）；请求显式 false 时尊重之。
                is_complaint,
                reason: request.reason.trim().to_owned(),
                description: request.description.trim().to_owned(),
                items: request
                    .items
                    .iter()
                    .map(|item| NewAfterSaleItem {
                        order_item_id: item.order_item_id,
                        qty: item.qty,
                        refund_cent: item.refund_cent,
                    })
                    .collect(),
            };
            let record = self
                .after_sales
                .create(
                    &mut *tx,
                    &new_input,
                    session.session.user_id.get(),
                    request.request_id.as_deref(),
                )
                .await?;
            // M4-10 复评 B1：允许的上传人 = acting customer（或客户本人）的 users.id
            // 与当前会话 user 的 users.id（客服代客发起时可用自己会话上传的举证凭证）。
            let mut proof_owner_ids = vec![proof_owner_user_id, session.session.user_id.get()];
            proof_owner_ids.sort_unstable();
            proof_owner_ids.dedup();
            self.after_sales
                .bind_proof_files(
                    &mut *tx,
                    record.after_sale_id,
                    &proof_files,
                    &proof_owner_ids,
                )
                .await?;

            let response = self
                .json_with_proofs(
                    &mut *tx,
                    &record,
                    response_cost_visible(session),
                    response_commission_visible(session),
                )
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                "after_sale.submitted",
                record.after_sale_id,
                json!({
                    "after_sale_no": record.after_sale_no,
                    "order_no": record.order_no,
                    "kind": record.kind,
                    "initiated_by": record.initiated_by,
                    "is_complaint": record.is_complaint,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    AFTER_SALE_CREATE_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(AfterSaleResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 客户侧「我的售后」列表。
    pub async fn list_mine(
        &self,
        session: Option<&SessionView>,
        request: &AfterSaleListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if session.session.identity_kind != IdentityKind::Customer {
            return Err(AppError::Forbidden);
        }
        validate_status_filter(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let mut tx = self.uow.begin().await?;
        let result = async {
            let profile = self
                .customer
                .find_by_identity(&mut *tx, session.session.identity_id)
                .await?
                .ok_or(AppError::Forbidden)?;
            let filter = AfterSaleCustomerFilter {
                customer_id: profile.customer_id,
                status: request.status.clone(),
                order_no: request.order_no.clone(),
                page,
                page_size,
            };
            let (mut items, total) = self.after_sales.list_customer(&mut *tx, &filter).await?;
            for item in &mut items {
                item.proof_file_ids = self
                    .invoices
                    .list_files_by_owner(&mut *tx, "after_sale_proof", item.after_sale_id)
                    .await?;
            }
            Ok(list_response(&items, page, page_size, total, false, false))
        }
        .await;
        finish(tx, result).await
    }

    /// 售后详情（客户本人或后台 `after_sale.view` + 四维范围）。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        after_sale_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .after_sales
                .find_by_no(&mut *tx, after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if session.session.identity_kind == IdentityKind::Customer {
                let profile = self
                    .customer
                    .find_by_identity(&mut *tx, session.session.identity_id)
                    .await?;
                let allowed = profile
                    .as_ref()
                    .is_some_and(|profile| profile.customer_id == record.customer_id);
                if !allowed {
                    self.record_access_denied(
                        session,
                        "after_sale.view",
                        "/api/v1/after-sales/{after_sale_no}",
                        "after_sale",
                        Some(record.after_sale_id),
                        None,
                    )
                    .await;
                    return Err(AppError::Forbidden);
                }
            } else if let Err(err) = crate::order::ensure_staff_scope(
                session,
                "after_sale.view",
                record.scope_warehouse_id,
                record.customer_salesperson_id,
                record.order_salesperson_id,
                record.order_placed_at,
                now,
            ) {
                if matches!(err, AppError::Forbidden) {
                    self.record_access_denied(
                        session,
                        "after_sale.view",
                        "/api/v1/after-sales/{after_sale_no}",
                        "after_sale",
                        Some(record.after_sale_id),
                        None,
                    )
                    .await;
                }
                return Err(err);
            }
            let mut body = self
                .json_with_proofs(
                    &mut *tx,
                    &record,
                    response_cost_visible(session),
                    response_commission_visible(session),
                )
                .await?;
            // M4-10：进度需要退款环节——附最近一笔退款摘要（无退款单时为 null）。
            body["refund"] = match self
                .refunds
                .latest_for_after_sale(&mut *tx, record.after_sale_id)
                .await?
            {
                Some(refund) => json!({
                    "refund_no": refund.refund_no,
                    "status": refund.status,
                    "amount_cent": refund.amount_cent,
                    "channel": refund.channel,
                    "attempt_no": refund.attempt_no,
                    "finished_at": refund.finished_at,
                    "fail_reason": refund.fail_reason,
                }),
                None => Value::Null,
            };
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }

    /// 后台售后列表（`after_sale.view` + 四维范围 SQL 注入）。
    pub async fn admin_list(
        &self,
        session: Option<&SessionView>,
        request: &AfterSaleListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if session.session.identity_kind == IdentityKind::Customer
            || !session.group.has_permission("after_sale.view")
        {
            self.record_access_denied(
                session,
                "after_sale.view",
                "/api/v1/admin/after-sales",
                "after_sale",
                None,
                None,
            )
            .await;
            return Err(AppError::Forbidden);
        }
        validate_status_filter(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let now = self.clock.now();
        let data = &session.group.data;
        let scope_warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
        // 与共享 `ensure_staff_scope` 同口径：salesperson_scope=self/assigned 同时约束
        // 客户当前归属与订单快照 `o.salesperson_id`（NULL 快照被等值条件排除，保持 fail-closed）。
        let salesperson_limited = !matches!(data.salesperson_scope, SalespersonScope::All);
        let owner_salesperson =
            if salesperson_limited || matches!(data.customer_scope, CustomerScope::Own) {
                Some(session.session.identity_id.get())
            } else {
                None
            };
        let order_salesperson = salesperson_limited.then(|| session.session.identity_id.get());
        let placed_after = match data.months_limit {
            Some(months) => {
                let limit = u32::try_from(months).unwrap_or(u32::MAX);
                now.checked_sub_months(Months::new(limit))
            }
            None => None,
        };
        let filter = AfterSaleAdminFilter {
            status: request.status.clone(),
            order_no: request
                .order_no
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            scope_warehouse_ids,
            owner_salesperson,
            order_salesperson,
            placed_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (mut items, total) = self.after_sales.list_admin(&mut *tx, &filter).await?;
            for item in &mut items {
                item.proof_file_ids = self
                    .invoices
                    .list_files_by_owner(&mut *tx, "after_sale_proof", item.after_sale_id)
                    .await?;
            }
            Ok(list_response(
                &items,
                page,
                page_size,
                total,
                response_cost_visible(session),
                response_commission_visible(session),
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 客户撤回售后（仅 `pending_review`）。
    pub async fn withdraw(
        &self,
        session: Option<&SessionView>,
        request: &WithdrawAfterSaleRequest,
    ) -> Result<AfterSaleResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_withdraw(request)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({ "after_sale_no": request.after_sale_no }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    AFTER_SALE_WITHDRAW_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(AfterSaleResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            if session.session.identity_kind != IdentityKind::Customer {
                return Err(AppError::Forbidden);
            }
            let profile = self
                .customer
                .find_by_identity(&mut *tx, session.session.identity_id)
                .await?
                .ok_or(AppError::Forbidden)?;
            let found = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if found.customer_id != profile.customer_id {
                return Err(AppError::Forbidden);
            }

            // 锁序（R3/M4-02）：撤回只锁售后单行（不触碰订单/库存）。
            let locked = self
                .after_sales
                .lock_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked.customer_id != profile.customer_id {
                return Err(AppError::Forbidden);
            }
            if locked.status != "pending_review" {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&locked.status),
                });
            }
            let moved = self
                .after_sales
                .transition(
                    &mut *tx,
                    locked.after_sale_id,
                    "pending_review",
                    "cancelled",
                    "withdrawn",
                    None,
                    Some(session.session.user_id.get()),
                    now,
                    request.request_id.as_deref(),
                )
                .await?;
            if !moved {
                let current = self
                    .after_sales
                    .find_by_no(&mut *tx, &request.after_sale_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                return Err(AppError::StateConflict {
                    current_status: current.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&current.status),
                });
            }
            let record = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = self
                .json_with_proofs(
                    &mut *tx,
                    &record,
                    response_cost_visible(session),
                    response_commission_visible(session),
                )
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                "after_sale.withdrawn",
                record.after_sale_id,
                json!({ "after_sale_no": record.after_sale_no }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    AFTER_SALE_WITHDRAW_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(AfterSaleResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 后台审核售后（通过／驳回；C19 全量审核 + 审核通过时复核占用）。
    pub async fn review(
        &self,
        session: Option<&SessionView>,
        request: &ReviewAfterSaleRequest,
    ) -> Result<AfterSaleResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_review(request)?;
        let now = self.clock.now();
        let decision = request.decision.trim();
        let reject_reason = request
            .reject_reason
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let request_hash = quote_version_hash(&json!({
            "after_sale_no": request.after_sale_no,
            "decision": decision,
            "reject_reason": reject_reason,
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    AFTER_SALE_REVIEW_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(AfterSaleResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            if let Err(err) = ensure_staff_permission(session, "after_sale.manage") {
                self.record_access_denied(
                    session,
                    "after_sale.manage",
                    "/api/v1/after-sales/{after_sale_no}/review",
                    "after_sale",
                    None,
                    request.request_id.as_deref(),
                )
                .await;
                return Err(err);
            }
            let found = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;

            // 锁序（R3/M4-02）：先锁订单，再锁售后单，再聚合读占用。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &found.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if let Err(err) = crate::order::ensure_staff_scope(
                session,
                "after_sale.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            ) {
                if matches!(err, AppError::Forbidden) {
                    self.record_access_denied(
                        session,
                        "after_sale.manage",
                        "/api/v1/after-sales/{after_sale_no}/review",
                        "after_sale",
                        Some(found.after_sale_id),
                        request.request_id.as_deref(),
                    )
                    .await;
                }
                return Err(err);
            }

            let locked = self
                .after_sales
                .lock_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked.customer_id != order.customer_id {
                return Err(AppError::Internal("售后单与订单客户不一致".to_owned()));
            }
            if locked.status != "pending_review" {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&locked.status),
                });
            }

            if decision == "reject" {
                let reason = reject_reason.ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("reject_reason", "驳回必须填写理由")])
                })?;
                let moved = self
                    .after_sales
                    .transition(
                        &mut *tx,
                        locked.after_sale_id,
                        "pending_review",
                        "rejected",
                        "rejected",
                        Some(reason),
                        Some(session.session.user_id.get()),
                        now,
                        request.request_id.as_deref(),
                    )
                    .await?;
                if !moved {
                    let current = self
                        .after_sales
                        .find_by_no(&mut *tx, &request.after_sale_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    return Err(AppError::StateConflict {
                        current_status: current.status.clone(),
                        allowed_actions: after_sale_allowed_actions(&current.status),
                    });
                }
                let record = self
                    .after_sales
                    .find_by_no(&mut *tx, &request.after_sale_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                let response = self
                    .json_with_proofs(
                        &mut *tx,
                        &record,
                        response_cost_visible(session),
                        response_commission_visible(session),
                    )
                    .await?;
                self.enqueue_after_sale_updated(&mut *tx, &record).await?;
                self.append_audit(
                    &mut *tx,
                    session,
                    "after_sale.rejected",
                    record.after_sale_id,
                    json!({
                        "after_sale_no": record.after_sale_no,
                        "reject_reason": record.reject_reason,
                    }),
                    request.request_id.as_deref(),
                )
                .await?;
                self.platform
                    .save_idempotent_response(
                        &mut *tx,
                        actor,
                        AFTER_SALE_REVIEW_SCOPE,
                        &request.idempotency_key,
                        200,
                        &response,
                    )
                    .await?;
                return Ok(AfterSaleResult {
                    replayed: false,
                    response,
                });
            }

            // 通过：订单锁内复核可退量/可退额（C19 审核通过才占用）。
            let detail = self
                .trade
                .find_order_detail(&mut *tx, &locked.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let occupied = self
                .after_sales
                .occupied_for_order(&mut *tx, locked.order_id)
                .await?;
            let occupied_map: HashMap<i64, (i64, i64)> = occupied
                .iter()
                .map(|item| (item.order_item_id, (item.qty, item.refund_cent)))
                .collect();
            let line_map: HashMap<i64, &b2b_modules::OrderLineView> = detail
                .items
                .iter()
                .map(|item| (item.order_item_id, item))
                .collect();
            let mut qty_errors = Vec::new();
            let mut amount_errors = Vec::new();
            for (index, item) in locked.items.iter().enumerate() {
                let Some(line) = line_map.get(&item.order_item_id) else {
                    return Err(AppError::Internal("订单明细缺失售后关联行".to_owned()));
                };
                let (occ_qty, occ_amount) = occupied_map
                    .get(&item.order_item_id)
                    .copied()
                    .unwrap_or((0, 0));
                let available_qty = line.qty - line.returned_qty - occ_qty;
                if item.qty > available_qty {
                    qty_errors.push(FieldError::at(
                        index,
                        format!("items[{index}].qty"),
                        format!(
                            "审核数量 {} 超过可申请数量 {}",
                            item.qty,
                            available_qty.max(0)
                        ),
                    ));
                }
                let available_amount = line.net_amount_cent - line.refunded_cent - occ_amount;
                if item.refund_cent > available_amount {
                    amount_errors.push(FieldError::at(
                        index,
                        format!("items[{index}].refund_cent"),
                        format!(
                            "审核退款 {} 分超过可退金额 {} 分",
                            item.refund_cent,
                            available_amount.max(0)
                        ),
                    ));
                }
            }
            if !qty_errors.is_empty() {
                return Err(AppError::AfterSaleQtyExceeds {
                    details: qty_errors,
                });
            }
            if !amount_errors.is_empty() {
                return Err(AppError::AfterSaleAmountExceeds {
                    details: amount_errors,
                });
            }

            let (to_status, event) = if locked.kind == "refund_only" {
                ("approved", "approved")
            } else {
                ("awaiting_goods", "awaiting_goods")
            };
            let moved = self
                .after_sales
                .transition(
                    &mut *tx,
                    locked.after_sale_id,
                    "pending_review",
                    to_status,
                    event,
                    None,
                    Some(session.session.user_id.get()),
                    now,
                    request.request_id.as_deref(),
                )
                .await?;
            if !moved {
                let current = self
                    .after_sales
                    .find_by_no(&mut *tx, &request.after_sale_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                return Err(AppError::StateConflict {
                    current_status: current.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&current.status),
                });
            }
            let record = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = self
                .json_with_proofs(
                    &mut *tx,
                    &record,
                    response_cost_visible(session),
                    response_commission_visible(session),
                )
                .await?;
            self.enqueue_after_sale_updated(&mut *tx, &record).await?;
            self.append_audit(
                &mut *tx,
                session,
                "after_sale.approved",
                record.after_sale_id,
                json!({
                    "after_sale_no": record.after_sale_no,
                    "status": record.status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    AFTER_SALE_REVIEW_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(AfterSaleResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 仓库登记售后实收与可回库（M4-03 A6 / U131/U133/U146/U184）。
    pub async fn receive(
        &self,
        session: Option<&SessionView>,
        request: &ReceiveAfterSaleRequest,
    ) -> Result<AfterSaleResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_receive(request)?;
        ensure_receive_scope(session, request.warehouse_id)?;
        let now = self.clock.now();
        let mut sorted_items = request.items.clone();
        sorted_items.sort_by_key(|item| item.order_item_id);
        let request_hash = quote_version_hash(&json!({
            "after_sale_no": request.after_sale_no,
            "warehouse_id": request.warehouse_id,
            "remark": request.remark,
            "items": sorted_items.iter().map(|item| json!({
                "order_item_id": item.order_item_id,
                "received_qty": item.received_qty,
                "restock_qty": item.restock_qty,
                "damage_qty": item.damage_qty,
            })).collect::<Vec<_>>(),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    AFTER_SALE_RECEIVE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(AfterSaleResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let found = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;

            // 锁序（R3/M4-03）：订单 → 售后单 → 库存行（sku 升序）→ 明细/流水。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &found.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if order.warehouse_id.get() != request.warehouse_id {
                return Err(AppError::Validation(vec![FieldError::new(
                    "warehouse_id",
                    "收货仓库必须与原销售出库仓库一致",
                )]));
            }
            let locked = self
                .after_sales
                .lock_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked.status != "awaiting_goods" {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&locked.status),
                });
            }

            for (index, input) in request.items.iter().enumerate() {
                if !locked
                    .items
                    .iter()
                    .any(|item| item.order_item_id == input.order_item_id)
                {
                    return Err(AppError::Validation(vec![FieldError::at(
                        index,
                        format!("items[{index}].order_item_id"),
                        "订单行不属于该售后单",
                    )]));
                }
            }

            let costs = self
                .outbounds
                .find_sale_unit_costs(&mut *tx, order.order_id)
                .await?;
            let cost_map: HashMap<i64, Decimal> = costs
                .into_iter()
                .map(|cost| (cost.sku_id.get(), cost.unit_cost))
                .collect();

            let mut update_items = Vec::with_capacity(locked.items.len());
            let mut restock_lines = Vec::new();
            let mut mismatch = false;
            for item in &locked.items {
                let input = request
                    .items
                    .iter()
                    .find(|input| input.order_item_id == item.order_item_id);
                let (received_qty, restock_qty, damage_qty) = match input {
                    Some(input) => (input.received_qty, input.restock_qty, input.damage_qty),
                    None => (0, 0, 0),
                };
                if received_qty > item.qty {
                    return Err(AppError::ReturnQtyExceeds {
                        details: vec![FieldError::new(
                            format!("items[{}].received_qty", item.order_item_id),
                            format!(
                                "实收 {received_qty} 不能超过申请数量 {}（订单行 {}）",
                                item.qty, item.order_item_id
                            ),
                        )],
                    });
                }
                let sum = restock_qty
                    .checked_add(damage_qty)
                    .ok_or_else(|| AppError::Internal("售后收货数量溢出".to_owned()))?;
                if sum > received_qty {
                    return Err(AppError::ReturnQtyExceeds {
                        details: vec![FieldError::new(
                            format!("items[{}].qty_restock", item.order_item_id),
                            format!(
                                "可回库 {restock_qty} + 破损 {damage_qty} 不能超过实收 {received_qty}（订单行 {}）",
                                item.order_item_id
                            ),
                        )],
                    });
                }
                // D-M4-04：实收 < 申请量、可回库+破损 < 实收，或存在破损（U133）均转人工核对。
                if received_qty < item.qty || sum < received_qty || damage_qty > 0 {
                    mismatch = true;
                }
                let (restock_unit_cost, restock_value) = if restock_qty > 0 {
                    let unit_cost = *cost_map.get(&item.sku_id.get()).ok_or_else(|| {
                        AppError::Internal(format!(
                            "缺少原销售出库成本：order={} sku={}",
                            locked.order_no,
                            item.sku_id.get()
                        ))
                    })?;
                    let qty_base = restock_qty
                        .checked_mul(item.factor_to_base)
                        .ok_or_else(|| AppError::Internal("回库基础数量溢出".to_owned()))?;
                    let value = unit_cost
                        .checked_mul(Decimal::from(qty_base))
                        .ok_or_else(|| AppError::Internal("回库金额溢出".to_owned()))?;
                    // 零成本赠品/零成本 SKU 允许 0 金额回库（P2-1）：数量照常回补，成本与货值为 0。
                    restock_lines.push(AfterSaleRestockLine {
                        after_sale_item_id: item.after_sale_item_id,
                        sku_id: item.sku_id,
                        qty_base,
                        unit_cost,
                        amount: value,
                    });
                    (Some(unit_cost), value)
                } else {
                    (None, Decimal::ZERO)
                };
                update_items.push(AfterSaleReceiveItemUpdate {
                    after_sale_item_id: item.after_sale_item_id,
                    order_item_id: item.order_item_id,
                    received_qty,
                    restock_qty,
                    damage_qty,
                    restock_unit_cost,
                    restock_value,
                });
            }
            restock_lines.sort_by_key(|line| (line.sku_id.get(), line.after_sale_item_id));
            if !restock_lines.is_empty() {
                self.inventory
                    .restock_after_sale(
                        &mut *tx,
                        order.warehouse_id,
                        &restock_lines,
                        session.session.user_id.get(),
                    )
                    .await?;
            }

            let update = AfterSaleReceiveUpdate {
                after_sale_id: locked.after_sale_id,
                warehouse_id: request.warehouse_id,
                received_by: session.session.user_id.get(),
                received_remark: request.remark.trim().to_owned(),
                received_mismatch: mismatch,
                items: update_items,
                operator_user_id: session.session.user_id.get(),
                now,
                request_id: request.request_id.clone(),
            };
            let moved = self.after_sales.receive(&mut *tx, &update).await?;
            if !moved {
                let current = self
                    .after_sales
                    .find_by_no(&mut *tx, &request.after_sale_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                return Err(AppError::StateConflict {
                    current_status: current.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&current.status),
                });
            }
            let record = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = self
                .json_with_proofs(
                    &mut *tx,
                    &record,
                    response_cost_visible(session),
                    response_commission_visible(session),
                )
                .await?;
            self.enqueue_after_sale_updated(&mut *tx, &record).await?;
            self.append_audit(
                &mut *tx,
                session,
                "after_sale.received",
                record.after_sale_id,
                json!({
                    "after_sale_no": record.after_sale_no,
                    "warehouse_id": request.warehouse_id,
                    "received_mismatch": mismatch,
                    "restock_lines": restock_lines.len(),
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    AFTER_SALE_RECEIVE_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(AfterSaleResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    async fn resolve_customer(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<(CustomerId, i64), AppError> {
        if session.session.identity_kind == IdentityKind::Customer {
            let profile = self
                .customer
                .find_by_identity(tx, session.session.identity_id)
                .await?
                .ok_or(AppError::Forbidden)?;
            if !profile.status.can_purchase() {
                return Err(AppError::Forbidden);
            }
            return Ok((profile.customer_id, session.session.user_id.get()));
        }
        if !session.group.has_permission("after_sale.manage") {
            return Err(AppError::Forbidden);
        }
        let Some(customer_id) = acting_customer_id else {
            return Err(AppError::Validation(vec![FieldError::new(
                "X-Acting-Customer-Id",
                "后台代客发起售后必须指定客户",
            )]));
        };
        let profile = self
            .customer
            .find_by_id(tx, customer_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if !profile.status.can_purchase() {
            return Err(AppError::CustomerDisabled);
        }
        if session.group.data.customer_scope == CustomerScope::Own
            && profile.salesperson_id != Some(session.session.identity_id)
        {
            return Err(AppError::Forbidden);
        }
        // P1-1：客服代客发起时，举证文件归属 acting customer 的 users.id。
        let owner_user_id = self
            .identity
            .user_id_of_identity(tx, profile.identity_id)
            .await?
            .ok_or_else(|| AppError::Internal("客户身份缺少所属账号".to_owned()))?;
        Ok((profile.customer_id, owner_user_id.get()))
    }

    /// 售后状态变化入队 `after_sale.updated`（与业务同事务；outbox 异步写通知）。
    async fn enqueue_after_sale_updated(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        record: &AfterSaleRecord,
    ) -> Result<(), AppError> {
        let dedupe_key = format!(
            "after_sale.updated:{}:{}",
            record.after_sale_no, record.status
        );
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "after_sale.updated",
                    aggregate_type: "after_sale",
                    aggregate_id: record.after_sale_id,
                    payload: json!({
                        "after_sale_no": record.after_sale_no,
                        "after_sale_id": record.after_sale_id,
                        "order_id": record.order_id,
                        "order_no": record.order_no,
                        "customer_id": record.customer_id.get(),
                        "status": record.status,
                        "kind": record.kind,
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;
        Ok(())
    }

    /// 售后越权拒绝审计（独立事务）：主事务回滚不影响 403 留痕；失败仅记日志。
    #[allow(clippy::too_many_arguments)]
    async fn record_access_denied(
        &self,
        session: &SessionView,
        permission: &str,
        endpoint_template: &str,
        object_type: &str,
        object_id: Option<i64>,
        request_id: Option<&str>,
    ) {
        let dto = b2b_modules::settings_audit::ConfigAuditDTO::AccessDenied {
            endpoint_template: endpoint_template.to_owned(),
            required_identity_kind: b2b_modules::settings_audit::RequiredStaffTag::Staff,
            permission_code: Some(permission.to_owned()),
        };
        let Ok(payload) = dto.to_audit_json("failed") else {
            return;
        };
        let Ok(mut tx) = self.uow.begin().await else {
            return;
        };
        let mut audit = AuditEntry::ok("access.denied", object_type, object_id);
        audit.result = AuditResult::Failed;
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.before_data = None;
        audit.after_data = Some(payload);
        audit.request_id = request_id.map(str::to_owned);
        if let Err(err) = self.platform.append_audit(&mut *tx, &audit).await {
            tracing::warn!(error = %err, permission, "售后越权审计写入失败");
            let _ = tx.rollback().await;
            return;
        }
        if let Err(err) = tx.commit().await {
            tracing::warn!(error = %err, "售后越权审计提交失败");
        }
    }

    async fn append_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        action: &str,
        after_sale_id: i64,
        after_data: Value,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok(action, "after_sale", Some(after_sale_id));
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

fn ensure_staff_permission(session: &SessionView, permission: &str) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn ensure_receive_scope(session: &SessionView, warehouse_id: i64) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("after_sale.receive")
    {
        return Err(AppError::Forbidden);
    }
    if let Some(ids) = session.group.data.visible_warehouses() {
        if ids.is_empty() || !ids.contains(&warehouse_id) {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

fn validate_receive(request: &ReceiveAfterSaleRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.after_sale_no.trim().is_empty() {
        errors.push(FieldError::new("after_sale_no", "售后单号不能为空"));
    }
    if request.warehouse_id <= 0 {
        errors.push(FieldError::new("warehouse_id", "收货仓库不能为空"));
    }
    if request.remark.chars().count() > 500 {
        errors.push(FieldError::new("remark", "收货备注不能超过 500 字"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "登记售后收货必须携带幂等键",
        ));
    }
    if request.items.is_empty() {
        errors.push(FieldError::new("items", "收货明细不能为空"));
    }
    let mut seen = BTreeSet::new();
    for (index, item) in request.items.iter().enumerate() {
        if item.received_qty < 0 || item.restock_qty < 0 || item.damage_qty < 0 {
            errors.push(FieldError::at(
                index,
                format!("items[{index}]"),
                "实收/可回库/破损数量不能为负数",
            ));
        }
        if !seen.insert(item.order_item_id) {
            errors.push(FieldError::at(
                index,
                format!("items[{index}].order_item_id"),
                "同一订单行不得重复上报",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_status_filter(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !AFTER_SALE_STATUSES.contains(&status) {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "售后状态不合法",
            )]));
        }
    }
    Ok(())
}

fn validate_create(request: &CreateAfterSaleRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.order_no.trim().is_empty() {
        errors.push(FieldError::new("order_no", "订单号不能为空"));
    }
    if !matches!(request.kind.as_str(), "refund_only" | "return_refund") {
        errors.push(FieldError::new(
            "kind",
            "售后类型只能是 refund_only / return_refund",
        ));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "售后原因不能为空"));
    } else if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "售后原因不能超过 200 字"));
    }
    if request.description.chars().count() > 1000 {
        errors.push(FieldError::new("description", "售后说明不能超过 1000 字"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "提交售后必须携带幂等键"));
    }
    if request.items.is_empty() {
        errors.push(FieldError::new("items", "售后明细不能为空"));
    }
    let mut seen = BTreeSet::new();
    for (index, item) in request.items.iter().enumerate() {
        if item.qty < 1 {
            errors.push(FieldError::at(
                index,
                format!("items[{index}].qty"),
                "售后数量必须大于 0",
            ));
        }
        // 0 元售后无业务意义（退款单要求合计 > 0），提交即 422，不进入 refund_pending。
        if item.refund_cent < 1 {
            errors.push(FieldError::at(
                index,
                format!("items[{index}].refund_cent"),
                "退款金额必须大于 0（至少 1 分）",
            ));
        }
        if !seen.insert(item.order_item_id) {
            errors.push(FieldError::at(
                index,
                format!("items[{index}].order_item_id"),
                "同一订单行不得重复上报",
            ));
        }
    }
    if request.proof_file_ids.iter().any(|id| *id <= 0) {
        errors.push(FieldError::new("proof_file_ids", "举证文件 id 必须为正数"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_withdraw(request: &WithdrawAfterSaleRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.after_sale_no.trim().is_empty() {
        errors.push(FieldError::new("after_sale_no", "售后单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "撤回售后必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_review(request: &ReviewAfterSaleRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.after_sale_no.trim().is_empty() {
        errors.push(FieldError::new("after_sale_no", "售后单号不能为空"));
    }
    if !matches!(request.decision.as_str(), "approve" | "reject") {
        errors.push(FieldError::new(
            "decision",
            "审核结论只能是 approve / reject",
        ));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "审核售后必须携带幂等键"));
    }
    if request.decision == "reject" {
        let reason = request.reject_reason.as_deref().unwrap_or("").trim();
        if reason.is_empty() {
            errors.push(FieldError::new("reject_reason", "驳回必须填写理由"));
        } else if reason.chars().count() > 200 {
            errors.push(FieldError::new("reject_reason", "驳回理由不能超过 200 字"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn response_cost_visible(session: &SessionView) -> bool {
    session.session.identity_kind != IdentityKind::Customer && session.group.cost_visible()
}

/// 客户侧售后明细不下发提成冲减额；员工/后台保持原值。
fn response_commission_visible(session: &SessionView) -> bool {
    session.session.identity_kind != IdentityKind::Customer
}

fn list_response(
    records: &[AfterSaleRecord],
    page: i64,
    page_size: i64,
    total: i64,
    cost_visible: bool,
    commission_visible: bool,
) -> Value {
    json!({
        "items": records
            .iter()
            .map(|record| after_sale_json(record, cost_visible, commission_visible))
            .collect::<Vec<_>>(),
        "page": { "page": page, "page_size": page_size, "total": total },
    })
}

fn normalize_page(page: i64, page_size: i64) -> (i64, i64) {
    b2b_core::pagination::normalize_page(page, page_size)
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
                tracing::warn!(error = %rollback_err, "售后用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
