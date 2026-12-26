//! 订单查询与取消用例（M2-07）。
//!
//! 四类入口分别授权（AGENTS.md R12）：客户侧列表/详情只看本人；后台列表与详情在
//! SQL 内注入四维范围（仓库/业务员/客户归属/时间），越权一律 403 且不返回订单摘要。
//!
//! 取消（O5）：锁订单行 → 校验未支付 → 释放券 → 释放预留 → 条件更新 + 状态流水，
//! 全流程一个事务；任何一步失败都不留下「券已释放、库存没放」的半截状态。
//! 锁序（AGENTS.md R3）：订单（`FOR UPDATE`）→ 券实例（id 升序）→ 预留行 → 库存行（sku 升序）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, CustomerId, FieldError, ShopTimeZone, TransactionHandle};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AdminOrderFilter, CouponFacade, CustomerFacade, DeliveryFacade, DocumentFacade,
    FinanceLiteFacade, IdempotencyOutcome, IdentityKind, InventoryFacade, InvoiceFacade,
    OrderDetailView, OrderListFilter, OrderScope, OrderSummaryView, PaymentFacade, PlatformFacade,
    SessionView, SignFacade, TradeFacade,
};
use chrono::{DateTime, Days, Duration, Months, NaiveDate, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::viewer::ViewerResolver;

/// 幂等作用域（与契约 `order.cancel` 一致）。
pub const CANCEL_ORDER_SCOPE: &str = "order.cancel";

/// 常购清单聚合时间窗（天，V2-B-05）：近 365 天有效订单。
pub const FREQUENT_WINDOW_DAYS: i64 = 365;

/// 客户侧订单列表请求。
#[derive(Debug, Clone)]
pub struct OrderListRequest {
    pub customer_status: Option<String>,
    /// 业务日 `YYYY-MM-DD`（店铺时区 `SHOP_TZ_OFFSET_MINUTES`，含当日）。
    pub date_from: Option<String>,
    /// 业务日 `YYYY-MM-DD`（店铺时区，含当日）。
    pub date_to: Option<String>,
    /// 关键词：订单号 / 收货人 / 收货手机号（模糊匹配，最长 50 字）。
    pub keyword: Option<String>,
    /// 按客户筛选（B-15）：业务员/员工查归属客户订单；客户身份只可填本人。
    pub customer_id: Option<i64>,
    pub page: i64,
    pub page_size: i64,
}

/// 后台订单列表请求（范围由会话注入，前端传入的 `salesperson_id` 只作筛选）。
#[derive(Debug, Clone, Default)]
pub struct AdminOrderListRequest {
    pub order_no: Option<String>,
    pub placed_from: Option<chrono::DateTime<Utc>>,
    pub placed_to: Option<chrono::DateTime<Utc>>,
    pub company: Option<String>,
    pub phone: Option<String>,
    pub salesperson_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub payment_method: Option<String>,
    pub status: Option<String>,
    /// 打印轴筛选（M3-13 待打印队列）：`pending`/`printed`/`failed`/`reprint`/`void`。
    pub print_status: Option<String>,
    pub cod_overdue: bool,
    pub page: i64,
    pub page_size: i64,
}

/// 取消订单请求。
#[derive(Debug, Clone)]
pub struct CancelOrderRequest {
    pub order_no: String,
    pub reason: String,
    pub idempotency_key: String,
}

/// 取消结果。
#[derive(Debug, Clone)]
pub struct CancelOrderResult {
    pub replayed: bool,
    pub response: Value,
}

/// 订单用例。
#[derive(Clone)]
pub struct OrderWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    coupons: Arc<CouponFacade>,
    inventory: Arc<InventoryFacade>,
    payment: Arc<PaymentFacade>,
    customer: Arc<CustomerFacade>,
    documents: Arc<DocumentFacade>,
    delivery: Arc<DeliveryFacade>,
    signs: Arc<SignFacade>,
    finance: Arc<FinanceLiteFacade>,
    invoices: Arc<InvoiceFacade>,
}

impl OrderWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        coupons: Arc<CouponFacade>,
        inventory: Arc<InventoryFacade>,
        payment: Arc<PaymentFacade>,
        customer: Arc<CustomerFacade>,
        documents: Arc<DocumentFacade>,
        delivery: Arc<DeliveryFacade>,
        signs: Arc<SignFacade>,
        finance: Arc<FinanceLiteFacade>,
        invoices: Arc<InvoiceFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            coupons,
            inventory,
            payment,
            customer,
            documents,
            delivery,
            signs,
            finance,
            invoices,
        }
    }

    fn viewer(&self) -> ViewerResolver {
        ViewerResolver::new(Arc::clone(&self.customer))
    }

    /// 客户侧订单列表（5 态派生过滤 + 下单日期区间 + 关键词）。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        request: &OrderListRequest,
    ) -> Result<Value, AppError> {
        let (placed_from, placed_to_exclusive) = parse_customer_placed_range(
            request.date_from.as_deref(),
            request.date_to.as_deref(),
            self.shop_tz,
        )?;
        let keyword = normalize_order_keyword(request.keyword.as_deref())?;
        let cod_overdue_before = cod_overdue_before(self.shop_tz, self.clock.now())?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let session = session.ok_or(AppError::AuthRequired)?;
            let mut scope_warehouse_ids = None;
            let mut scope_owner_salesperson = None;
            let mut scope_order_salesperson = None;
            let mut scope_placed_after = None;
            // 只有登录身份是 Customer 才走本人分支；员工/业务员无论是否带代客头都走员工分支，
            // 统一执行 `order.view` 预检 + 四维范围（含 salesperson_scope 与订单快照归属）。
            let customer_id = if session.session.identity_kind == IdentityKind::Customer {
                let viewer = self.viewer().resolve(&mut *tx, Some(session), None).await?;
                let own = viewer.customer_id().ok_or(AppError::Forbidden)?;
                if let Some(requested) = request.customer_id {
                    if requested <= 0 {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "customer_id",
                            "customer_id 必须为正整数",
                        )]));
                    }
                    if CustomerId::new(requested) != own {
                        return Err(AppError::Forbidden);
                    }
                }
                own
            } else {
                if !session.group.has_permission("order.view") {
                    return Err(AppError::Forbidden);
                }
                let Some(requested) = request
                    .customer_id
                    .or_else(|| acting_customer_id.map(CustomerId::get))
                else {
                    return Err(AppError::Forbidden);
                };
                if requested <= 0 {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "customer_id",
                        "customer_id 必须为正整数",
                    )]));
                }
                let scope = scope_of(session)?;
                let profile = self
                    .customer
                    .find_by_id(&mut *tx, CustomerId::new(requested))
                    .await?
                    .ok_or(AppError::NotFound)?;
                if let Some(owner) = scope.owner_salesperson {
                    if profile.salesperson_id != Some(owner) {
                        // 与不存在统一为 404（路由层同口径并写 access.denied）。
                        return Err(AppError::NotFound);
                    }
                }
                scope_warehouse_ids = scope.warehouse_ids;
                scope_owner_salesperson = scope.owner_salesperson.map(b2b_core::IdentityId::get);
                scope_order_salesperson = scope.order_salesperson.map(b2b_core::IdentityId::get);
                scope_placed_after = match scope.months_limit {
                    Some(months) => {
                        let limit = u32::try_from(months).unwrap_or(u32::MAX);
                        self.clock.now().checked_sub_months(Months::new(limit))
                    }
                    None => None,
                };
                CustomerId::new(requested)
            };
            let filter = OrderListFilter {
                customer_status: request.customer_status.clone(),
                placed_from,
                placed_to_exclusive,
                keyword,
                cod_overdue_before,
                scope_warehouse_ids,
                scope_owner_salesperson,
                scope_order_salesperson,
                scope_placed_after,
                page: request.page.max(1),
                page_size: clamp_page_size(request.page_size),
            };
            let (items, total) = self
                .trade
                .list_customer_orders(&mut *tx, customer_id, &filter)
                .await?;
            Ok(list_response(&items, total, filter.page, filter.page_size))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台订单列表（四维范围在 SQL 内注入）。
    pub async fn admin_list(
        &self,
        session: Option<&SessionView>,
        request: &AdminOrderListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let scope = scope_of(session)?;
        if let Some(print_status) = request.print_status.as_deref() {
            validate_print_status(print_status)?;
        }
        let cod_overdue_before = cod_overdue_before(self.shop_tz, self.clock.now())?;
        let filter = AdminOrderFilter {
            order_no: request.order_no.clone(),
            placed_from: request.placed_from,
            placed_to: request.placed_to,
            company: request.company.clone(),
            phone: request.phone.clone(),
            salesperson_id: request.salesperson_id.map(b2b_core::IdentityId::new),
            warehouse_id: request.warehouse_id.map(b2b_core::WarehouseId::new),
            payment_method: request.payment_method.clone(),
            status: request.status.clone(),
            print_status: request.print_status.clone(),
            cod_overdue: request.cod_overdue,
            order_ids: None,
            order_nos: None,
            cod_overdue_before,
            scope,
            page: request.page.max(1),
            page_size: clamp_page_size(request.page_size),
        };

        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.trade.list_admin_orders(&mut *tx, &filter).await?;
            Ok(list_response(&items, total, filter.page, filter.page_size))
        }
        .await;
        finish(tx, result).await
    }

    /// 常购清单（V2-B-05，`GET /customers/me/frequent-products`）。
    ///
    /// 身份与数据范围：仅客户本人（客户会话 + 本人客户档案，不接受 customer_id 参数；
    /// 员工/业务员 403，匿名 401）。聚合口径见仓库实现（近 365 天有效订单按 sku_unit_id 聚合，
    /// 仅当前可售项，下架/停售/停用单位/已删除过滤）；价格不可见（未审核/驳回/停用）时
    /// `last_unit_price_cent` 置空，与 PRD §3.2 一致。
    pub async fn frequent_products(
        &self,
        session: Option<&SessionView>,
        customer_id: CustomerId,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let since = self.clock.now() - Duration::days(FREQUENT_WINDOW_DAYS);
        let mut tx = self.uow.begin().await?;
        let result = async {
            let session = session.ok_or(AppError::AuthRequired)?;
            if session.session.identity_kind != IdentityKind::Customer {
                return Err(AppError::Forbidden);
            }
            let profile = self
                .customer
                .find_by_identity(&mut *tx, session.session.identity_id)
                .await?
                .ok_or(AppError::Forbidden)?;
            if profile.customer_id != customer_id {
                return Err(AppError::Forbidden);
            }
            let viewer = self.viewer().resolve(&mut *tx, Some(session), None).await?;
            let can_view_price = viewer.can_view_price();
            let (items, total) = self
                .trade
                .list_frequent_products(&mut *tx, customer_id, since, page, page_size)
                .await?;
            Ok(json!({
                "items": items.iter().map(|item| json!({
                    "product_id": item.product_id,
                    "sku_id": item.sku_id,
                    "sku_unit_id": item.sku_unit_id,
                    "name": item.product_name,
                    "spec_text": item.spec_text,
                    "unit_name": item.unit_name,
                    "cover_key": item.cover_key,
                    "min_order_qty": item.min_order_qty,
                    "order_count": item.order_count,
                    "total_qty": item.total_qty,
                    "last_unit_price_cent": if can_view_price {
                        Some(item.last_unit_price_cent)
                    } else {
                        None
                    },
                    "last_ordered_at": item.last_ordered_at.to_rfc3339(),
                })).collect::<Vec<_>>(),
                "page": {
                    "page": page,
                    "page_size": page_size,
                    "total": total,
                },
                "window_days": FREQUENT_WINDOW_DAYS,
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 订单详情。客户本人或具备 `order.view` 且落在数据范围内的员工。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        _acting_customer_id: Option<CustomerId>,
        order_no: &str,
    ) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let session = session.ok_or(AppError::AuthRequired)?;
            let detail = self
                .trade
                .find_order_detail(&mut *tx, order_no)
                .await?
                .ok_or(AppError::NotFound)?;

            // 只有登录身份是 Customer 且会话客户匹配才算本人；员工即使带代客头也按非本人路径。
            let include_invoice = if session.session.identity_kind == IdentityKind::Customer {
                let viewer = self.viewer().resolve(&mut *tx, Some(session), None).await?;
                let own = viewer.customer_id().ok_or(AppError::Forbidden)?;
                if own != detail.customer_id {
                    return Err(AppError::Forbidden);
                }
                true
            } else {
                ensure_staff_scope(
                    session,
                    "order.view",
                    detail.warehouse_id.get(),
                    detail.customer_salesperson_id,
                    detail.salesperson_id,
                    detail.placed_at,
                    self.clock.now(),
                )?;
                // 非客户本人路径：发票摘要（含税号/抬头/金额/发票号/附件）需 `invoice.manage`。
                session.group.has_permission("invoice.manage")
            };
            let extra = self
                .load_detail_extra(&mut *tx, &detail.order_no, include_invoice)
                .await?;
            Ok(order_detail_json(&detail, &extra))
        }
        .await;
        finish(tx, result).await
    }

    /// 履约只读派生段（缺口 #15）：配送任务、打印/回单/代收三轴与售后截止日。
    async fn load_detail_extra(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
        include_invoice: bool,
    ) -> Result<OrderDetailExtra, AppError> {
        let task = self.delivery.find_task_by_order(&mut *tx, order_no).await?;
        let note = self
            .documents
            .find_note_by_order(&mut *tx, order_no)
            .await?;
        let sign = match &task {
            Some(task) => self.signs.find_sign_by_task(&mut *tx, task.task_id).await?,
            None => None,
        };
        let receipt = match &note {
            Some(note) => {
                self.finance
                    .find_receipt_summary(&mut *tx, &note.note_no)
                    .await?
            }
            None => None,
        };
        let collection = match &task {
            Some(task) => {
                self.finance
                    .find_collection_by_task_no(&mut *tx, &task.task_no)
                    .await?
            }
            None => None,
        };
        let signed_at = task
            .as_ref()
            .and_then(|task| task.signed_at)
            .or_else(|| sign.as_ref().map(|record| record.signed_at));
        let after_sale_deadline_at = match signed_at {
            Some(at) => {
                let days = self.customer.shop_after_sale_days(&mut *tx).await?;
                Some(at + Duration::days(days))
            }
            None => None,
        };
        let (note_no, version_no, print_status) = match &note {
            None => (None, None, None),
            Some(note) => match note.active_version() {
                Some(version) => {
                    let status = if version.print_count > 0 {
                        "printed"
                    } else if self
                        .documents
                        .has_failed_print_job(&mut *tx, order_no)
                        .await?
                    {
                        "failed"
                    } else {
                        "pending"
                    };
                    (
                        Some(note.note_no.clone()),
                        Some(version.version_no),
                        Some(status),
                    )
                }
                None => (Some(note.note_no.clone()), None, Some("void")),
            },
        };
        let received_qty = sign
            .as_ref()
            .map(|record| {
                record
                    .items
                    .iter()
                    .map(|item| (item.order_item_id, item.qty_received))
                    .collect::<std::collections::HashMap<_, _>>()
            })
            .unwrap_or_default();
        // B-05：订单详情发票申请摘要（最新一张申请 + 已开发票信息；无申请/无权限为 null）。
        let invoice = if !include_invoice {
            Value::Null
        } else {
            match self
                .invoices
                .find_latest_application_by_order(&mut *tx, order_no)
                .await?
            {
                None => Value::Null,
                Some(application) => {
                    let issued = self
                        .invoices
                        .find_latest_invoice_by_application(&mut *tx, application.application_id)
                        .await?;
                    json!({
                        "application_no": application.application_no,
                        "status": application.status,
                        "title_type": application.title_type,
                        "title_name": application.title_name,
                        "tax_no": application.tax_no,
                        "amount_requested_cent": application.amount_requested_cent,
                        "reject_reason": application.reject_reason,
                        "reviewed_at": application.reviewed_at,
                        "invoice_no": issued.as_ref().map(|record| record.invoice_no.as_str()),
                        "invoice_status": issued.as_ref().map(|record| record.status.as_str()),
                        "issued_date": issued.as_ref().map(|record| {
                            record.issued_date.format("%Y-%m-%d").to_string()
                        }),
                        "invoice_file_id": issued.as_ref().map(|record| record.file_id),
                    })
                }
            }
        };
        Ok(OrderDetailExtra {
            received_qty,
            delivery: task.as_ref().map(|task| {
                json!({
                    "task_no": task.task_no,
                    "task_status": task.status,
                    "courier_name": task.courier_name,
                    "courier_phone": task.courier_phone,
                    "signed_at": signed_at,
                    "can_force_transfer":
                        task.status == "pending_delivery" && task.started_at.is_none(),
                })
            }),
            documents: json!({
                "note_no": note_no,
                "version_no": version_no,
                "print_status": print_status,
                "receipt_status": receipt.as_ref().map(|item| item.status.clone()),
                "collection_status": collection.as_ref().map(|item| item.status.clone()),
            }),
            after_sale_deadline_at,
            invoice,
        })
    }

    /// 取消未支付订单（O5）：释放券与预留、条件更新状态、写流水与审计、回填幂等响应。
    pub async fn cancel(
        &self,
        session: Option<&SessionView>,
        _acting_customer_id: Option<CustomerId>,
        request: &CancelOrderRequest,
        request_id: Option<&str>,
    ) -> Result<CancelOrderResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_cancel(request)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let request_hash = cancel_request_hash(&request.order_no, &request.reason);
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    CANCEL_ORDER_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(CancelOrderResult {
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

            // 授权：登录身份是 Customer 且为本人，或具备 order.edit 且落在范围内的员工
            // （员工带代客头仍按员工路径，不会因此获得本人取消权）。
            let is_customer_self = if session.session.identity_kind == IdentityKind::Customer {
                let viewer = self.viewer().resolve(&mut *tx, Some(session), None).await?;
                let own = viewer.customer_id().ok_or(AppError::Forbidden)?;
                if own != order.customer_id {
                    return Err(AppError::Forbidden);
                }
                true
            } else {
                ensure_staff_scope(
                    session,
                    "order.edit",
                    order.warehouse_id.get(),
                    order.customer_salesperson_id,
                    order.salesperson_id,
                    order.placed_at,
                    now,
                )?;
                false
            };

            // O5 前置：只有未出库（待付款/待打印/待出库）且未收款才允许直接取消；
            // 已出库订单必须走出库后取消单（M3-09），已支付未出库只能走 M4 售后。
            if !matches!(
                order.status.as_str(),
                "pending_payment" | "pending_print" | "pending_outbound"
            ) {
                let allowed_actions = if crate::cancellation::is_post_outbound(&order.status) {
                    vec!["create_cancellation".to_owned()]
                } else {
                    allowed_actions_for(&order.status)
                };
                return Err(AppError::CancellationNotAllowed {
                    current_status: order.status.clone(),
                    allowed_actions,
                });
            }
            if order.paid_cent > 0 || self.payment.has_succeeded(&mut *tx, order.order_id).await? {
                // 复评 P1-1：已收款订单取消必须指向能真正收口的动作，避免「取消被拒 → 只能退款 → 订单悬空」绕圈。
                return Err(AppError::CancellationNotAllowed {
                    current_status: order.status.clone(),
                    allowed_actions: vec!["refund-and-close".to_owned()],
                });
            }

            // 锁序：订单已锁 → 券实例（id 升序）→ 预留行 → 库存行（sku 升序）。
            self.coupons.release(&mut *tx, order.order_id, now).await?;
            self.inventory.release(&mut *tx, order.order_id).await?;

            // 纸单作废（M3-04 / M3-09）：订单已锁，作废送货单/版本与待打任务；
            // 锁序仍为 订单 → 送货单 → 版本 → 打印任务。
            self.documents
                .void_note_for_order(&mut *tx, &order.order_no, &request.reason)
                .await?;

            let affected = self
                .trade
                .cancel_order(
                    &mut *tx,
                    order.order_id,
                    &order.status,
                    &request.reason,
                    session.session.user_id,
                    request_id,
                )
                .await?;
            if affected != 1 {
                // 订单行已 `FOR UPDATE` 且状态刚校验过，0 行说明账实异常，必须显式失败。
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }

            // 配送任务作废（M3-05 / D8）：订单已锁，非终态任务置 `cancelled`。
            // 待打印/待出库订单尚无任务（幂等空操作）；出库后任务作废在取消单验收时触发。
            self.delivery
                .cancel_for_order(&mut *tx, &order.order_no, &request.reason)
                .await?;

            let detail = self
                .trade
                .find_order_detail(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let include_invoice = if is_customer_self {
                true
            } else {
                session.group.has_permission("invoice.manage")
            };
            let extra = self
                .load_detail_extra(&mut *tx, &request.order_no, include_invoice)
                .await?;
            let response = order_detail_json(&detail, &extra);

            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    CANCEL_ORDER_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;

            Ok(CancelOrderResult {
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
                    warn!(error = %rollback_err, "取消订单失败后回滚也失败");
                }
                Err(err)
            }
        }
    }
}

/// 会话四维范围 → 订单查询范围（受限但为空即 fail-closed 403）。
pub(crate) fn scope_of(session: &SessionView) -> Result<OrderScope, AppError> {
    let data = &session.group.data;
    let warehouse_ids = match data.visible_warehouses() {
        Some([]) => return Err(AppError::Forbidden),
        Some(ids) => Some(ids.to_vec()),
        None => None,
    };
    // 与 `/sales` 既有口径一致：salesperson_scope=self/assigned 同时约束客户当前归属与订单快照归属；
    // `customer_scope=all + salesperson_scope=self` 也不得借此跨业务员读取他人客户订单。
    let salesperson_limited = !matches!(data.salesperson_scope, b2b_modules::SalespersonScope::All);
    let owner_salesperson =
        if salesperson_limited || matches!(data.customer_scope, b2b_modules::CustomerScope::Own) {
            Some(session.session.identity_id)
        } else {
            None
        };
    let order_salesperson = if salesperson_limited {
        Some(session.session.identity_id)
    } else {
        None
    };
    Ok(OrderScope {
        warehouse_ids,
        owner_salesperson,
        order_salesperson,
        months_limit: data.months_limit,
    })
}

/// 员工访问单条订单前的范围判定：授权项 + 仓库 + 客户归属 + 时间。
///
/// 出库（`confirm_outbound`）复用同一判定，避免两处口径漂移。
/// 打印轴的入口授权（评审 D）：先判 `print.execute`，再取资源。
///
/// 只判授权项与身份类型，不碰仓库/归属/时间维度——那三维必须拿到订单才能判。
/// 放在任何查询/加锁之前，未授权请求因此拿不到 404/403 的枚举差异，也不会先占订单行锁。
pub(crate) fn ensure_print_permission(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("print.execute")
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 订单是否已全额退款（在线按实付，COD 按累计代收；阈值 > 0 防 0 元单误判）。
pub(crate) fn order_is_fully_refunded(order: &b2b_modules::OrderSnapshot) -> bool {
    let basis = if order.payment_method == "cod" {
        order.collected_cent
    } else {
        order.paid_cent
    };
    basis > 0 && order.refunded_cent >= basis
}

pub(crate) fn ensure_staff_scope(
    session: &SessionView,
    permission: &str,
    warehouse_id: i64,
    customer_salesperson_id: Option<b2b_core::IdentityId>,
    order_salesperson_id: Option<b2b_core::IdentityId>,
    placed_at: chrono::DateTime<Utc>,
    now: chrono::DateTime<Utc>,
) -> Result<(), AppError> {
    // 客户身份不走员工范围判定：客户只能看本人订单，越权已在调用方 403。
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    let data = &session.group.data;
    if !data.all_warehouses && !data.warehouse_ids.contains(&warehouse_id) {
        return Err(AppError::Forbidden);
    }
    let viewer = Some(session.session.identity_id);
    if data.customer_scope == b2b_modules::CustomerScope::Own && customer_salesperson_id != viewer {
        return Err(AppError::Forbidden);
    }
    // 与 `/orders` 的 `scope_of` 同口径：salesperson_scope=self/assigned 同时约束
    // 客户当前归属与订单快照归属（订单划转后历史订单不因客户归属当前而可读）。
    if !matches!(data.salesperson_scope, b2b_modules::SalespersonScope::All)
        && (customer_salesperson_id != viewer || order_salesperson_id != viewer)
    {
        return Err(AppError::Forbidden);
    }
    if let Some(months) = data.months_limit {
        let limit = u32::try_from(months).unwrap_or(u32::MAX);
        let earliest = now
            .checked_sub_months(Months::new(limit))
            .ok_or(AppError::Forbidden)?;
        if placed_at < earliest {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

/// 订单详情的履约只读派生段（契约 `Order.delivery` / `documents` / `after_sale_deadline_at`）。
#[derive(Debug, Clone)]
pub struct OrderDetailExtra {
    pub delivery: Option<Value>,
    pub documents: Value,
    pub after_sale_deadline_at: Option<chrono::DateTime<Utc>>,
    /// 签收实收数量（`order_item_id → qty_received`）；未签收为空（M3-14 差异标记）。
    pub received_qty: std::collections::HashMap<i64, i64>,
    /// 发票申请摘要（B-05：最新一张申请 + 已开发票信息；无申请为 null）。
    pub invoice: Value,
}

impl Default for OrderDetailExtra {
    fn default() -> Self {
        Self {
            delivery: None,
            documents: json!({
                "note_no": Value::Null,
                "version_no": Value::Null,
                "print_status": Value::Null,
                "receipt_status": Value::Null,
                "collection_status": Value::Null,
            }),
            after_sale_deadline_at: None,
            received_qty: std::collections::HashMap::new(),
            invoice: Value::Null,
        }
    }
}

/// 详情 JSON（契约 `Order`）；取消响应用同一份，避免两套格式。
#[must_use]
pub fn order_detail_json(detail: &OrderDetailView, extra: &OrderDetailExtra) -> Value {
    json!({
        "order_no": detail.order_no,
        "status": detail.status,
        "customer_status": detail.customer_status,
        "channel": detail.channel,
        "company_name": detail.company_name,
        "payment_method": detail.payment_method,
        "warehouse_id": detail.warehouse_id.get(),
        "goods_amount_cent": detail.goods_amount_cent,
        "discount_cent": detail.discount_cent,
        "payable_cent": detail.payable_cent,
        "paid_cent": detail.paid_cent,
        "refunded_cent": detail.refunded_cent,
        "recovery_cent": detail.recovery_cent,
        "remark": detail.remark,
        "items": detail.items.iter().map(|item| json!({
            "order_item_id": item.order_item_id,
            "product_name": item.product_name,
            "spec_text": item.spec_text,
            "unit_name": item.unit_name,
            "factor_to_base": item.factor_to_base,
            "qty": item.qty,
            "unit_price_cent": item.unit_price_cent,
            "price_source": item.price_source,
            "line_amount_cent": item.line_amount_cent,
            "discount_share_cent": item.discount_share_cent,
            "net_amount_cent": item.net_amount_cent,
            "delivery_fee_cent": item.delivery_fee_cent,
            "returned_qty": item.returned_qty,
            "refunded_cent": item.refunded_cent,
            "qty_received": extra.received_qty.get(&item.order_item_id).copied(),
        })).collect::<Vec<_>>(),
        "coupons": detail.coupons.iter().map(|coupon| json!({
            "coupon_instance_id": coupon.coupon_instance_id,
            "coupon_id": coupon.coupon_id,
            "name": coupon.name,
            "face_cent": coupon.face_cent,
            "discount_cent": coupon.discount_cent,
            "sort_no": coupon.sort_no,
        })).collect::<Vec<_>>(),
        "receiver": {
            "name": detail.receiver.name,
            "phone": detail.receiver.phone,
            "address": detail.receiver.address,
            "delivery_area": detail.receiver.delivery_area,
        },
        "expected_slot": detail.expected_slot,
        "pay_deadline_at": detail.pay_deadline_at,
        "placed_at": detail.placed_at,
        "closed_reason": detail.closed_reason,
        "timeline": detail.timeline.iter().map(|entry| json!({
            "at": entry.at,
            "event": entry.event,
            "operator": entry.operator,
            "result": entry.result,
        })).collect::<Vec<_>>(),
        "delivery": extra.delivery,
        "documents": extra.documents,
        "invoice": extra.invoice,
        "after_sale_deadline_at": extra.after_sale_deadline_at,
        "allowed_actions": allowed_actions_for(&detail.status),
        "version": detail.version,
    })
}

fn list_response(items: &[OrderSummaryView], total: i64, page: i64, page_size: i64) -> Value {
    json!({
        "items": items.iter().map(summary_json).collect::<Vec<_>>(),
        "page": {
            "page": page,
            "page_size": page_size,
            "total": total,
        },
    })
}

pub(crate) fn summary_json(item: &OrderSummaryView) -> Value {
    json!({
        "order_no": item.order_no,
        "status": item.status,
        "customer_status": item.customer_status,
        "channel": item.channel,
        "company_name": item.company_name,
        "customer_id": item.customer_id.get(),
        "salesperson_id": item.salesperson_id.map(b2b_core::IdentityId::get),
        "warehouse_id": item.warehouse_id.get(),
        "warehouse_name": item.warehouse_name,
        "payment_method": item.payment_method,
        "goods_amount_cent": item.goods_amount_cent,
        "discount_cent": item.discount_cent,
        "payable_cent": item.payable_cent,
        "paid_cent": item.paid_cent,
        "cod_overdue": item.cod_overdue,
        "pay_deadline_at": item.pay_deadline_at,
        "placed_at": item.placed_at,
        "item_kind_count": item.item_kind_count,
        "total_qty": item.total_qty,
        "print_status": item.print_status,
        "note_no": item.note_no,
        "version_no": item.version_no,
        "print_count": item.print_count,
        "last_printed_at": item.last_printed_at,
        "items": item.items.iter().map(|line| json!({
            "order_item_id": line.order_item_id,
            "product_name": line.product_name,
            "spec_text": line.spec_text,
            "unit_name": line.unit_name,
            "qty": line.qty,
            "unit_price_cent": line.unit_price_cent,
            "line_amount_cent": line.line_amount_cent,
        })).collect::<Vec<_>>(),
        "allowed_actions": allowed_actions_for(&item.status),
    })
}

pub(crate) fn validate_print_status(print_status: &str) -> Result<(), AppError> {
    const VALUES: [&str; 5] = ["pending", "printed", "failed", "reprint", "void"];
    if VALUES.contains(&print_status) {
        Ok(())
    } else {
        Err(AppError::Validation(vec![FieldError::new(
            "print_status",
            "未知的打印状态筛选值",
        )]))
    }
}

fn clamp_page_size(page_size: i64) -> i64 {
    if page_size <= 0 {
        20
    } else {
        page_size.min(50)
    }
}

/// COD 超期阈值：按店铺时区（Asia/Shanghai）业务日计算「今天 − 6 天」的 00:00，
/// 再换算成 UTC 供 SQL 与读模型比较（复用 M3-10 的 `business_day_start_utc`）。
///
/// 口径（D-11 / U27）：下单日算第 1 天，第 7 天不命中、第 8 天命中；
/// 即业务日 D 的阈值是 `D − 6` 的 00:00，早于该时刻下单的 COD 单才标记超期。
pub(crate) fn cod_overdue_before(
    shop_tz: ShopTimeZone,
    now: chrono::DateTime<Utc>,
) -> Result<chrono::DateTime<Utc>, AppError> {
    let today = shop_tz.business_date(now);
    let threshold = today
        .checked_sub_days(Days::new(6))
        .ok_or_else(|| AppError::Internal("COD 超期业务日下溢".to_owned()))?;
    shop_tz
        .business_day_start_utc(threshold)
        .ok_or_else(|| AppError::Internal("COD 超期业务日无法换算为 UTC".to_owned()))
}

/// 客户侧下单日期区间：业务日（店铺时区）→ UTC 半开区间 `[from_start, to_next_start)`。
type PlacedRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

fn parse_customer_placed_range(
    date_from: Option<&str>,
    date_to: Option<&str>,
    shop_tz: ShopTimeZone,
) -> Result<PlacedRange, AppError> {
    let from_date = date_from
        .map(|raw| parse_business_date(raw, "date_from"))
        .transpose()?;
    let to_date = date_to
        .map(|raw| parse_business_date(raw, "date_to"))
        .transpose()?;
    if let (Some(from), Some(to)) = (from_date, to_date) {
        if to < from {
            return Err(AppError::Validation(vec![FieldError::new(
                "date_to",
                "date_to 不能早于 date_from",
            )]));
        }
    }
    let placed_from = from_date
        .map(|date| {
            shop_tz
                .business_day_start_utc(date)
                .ok_or_else(|| AppError::Internal("下单日期下界换算失败".to_owned()))
        })
        .transpose()?;
    let placed_to_exclusive = to_date
        .map(|date| {
            let next = date.checked_add_days(Days::new(1)).ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("date_to", "日期超出可表示范围")])
            })?;
            shop_tz
                .business_day_start_utc(next)
                .ok_or_else(|| AppError::Internal("下单日期上界换算失败".to_owned()))
        })
        .transpose()?;
    Ok((placed_from, placed_to_exclusive))
}

fn parse_business_date(raw: &str, field: &str) -> Result<NaiveDate, AppError> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::Validation(vec![FieldError::new(field, "日期格式须为 YYYY-MM-DD")]))
}

fn normalize_order_keyword(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if trimmed.chars().count() > 50 {
        return Err(AppError::Validation(vec![FieldError::new(
            "keyword",
            "关键词不超过 50 字",
        )]));
    }
    Ok(Some(trimmed.to_owned()))
}

fn validate_cancel(request: &CancelOrderRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.order_no.trim().is_empty() {
        errors.push(FieldError::new("order_no", "订单号不能为空"));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "取消原因不能为空"));
    }
    if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "取消原因不能超过 200 字"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn cancel_request_hash(order_no: &str, reason: &str) -> String {
    quote_version_hash(&json!({"order_no": order_no, "reason": reason}))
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
                warn!(error = %rollback_err, "订单查询回滚失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    fn utc(raw: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(raw)
            .expect("合法时间")
            .with_timezone(&Utc)
    }

    /// 固定时钟：边界用例不依赖真实时间。
    #[derive(Debug)]
    struct FixedClock(DateTime<Utc>);

    impl Clock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }

    #[test]
    fn parse_customer_placed_range_uses_shop_timezone_half_open() {
        let tz = ShopTimeZone::default_cn();
        // 2026-12-18 业务日（UTC+8）→ [2026-12-17T16:00Z, 2026-12-18T16:00Z)
        let (from, to) = parse_customer_placed_range(Some("2026-12-18"), Some("2026-12-18"), tz)
            .expect("合法日期");
        assert_eq!(from, Some(utc("2026-12-17T16:00:00Z")));
        assert_eq!(to, Some(utc("2026-12-18T16:00:00Z")));

        // 仅下界 / 仅上界。
        let (from, to) = parse_customer_placed_range(Some("2026-12-18"), None, tz).unwrap();
        assert_eq!(from, Some(utc("2026-12-17T16:00:00Z")));
        assert_eq!(to, None);
        let (from, to) = parse_customer_placed_range(None, Some("2026-12-18"), tz).unwrap();
        assert_eq!(from, None);
        assert_eq!(to, Some(utc("2026-12-18T16:00:00Z")));

        // 两端都空。
        assert_eq!(
            parse_customer_placed_range(None, None, tz).unwrap(),
            (None, None)
        );
    }

    #[test]
    fn parse_customer_placed_range_rejects_bad_dates_and_reversed_range() {
        let tz = ShopTimeZone::default_cn();
        let err = parse_customer_placed_range(Some("2026-13-01"), None, tz).unwrap_err();
        assert_eq!(err.code(), "VALIDATION_FAILED");
        let AppError::Validation(fields) = err else {
            panic!("应为校验错误");
        };
        assert_eq!(fields[0].field, "date_from");

        let err =
            parse_customer_placed_range(Some("2026-12-20"), Some("2026-12-18"), tz).unwrap_err();
        let AppError::Validation(fields) = err else {
            panic!("应为校验错误");
        };
        assert_eq!(fields[0].field, "date_to");
    }

    #[test]
    fn normalize_order_keyword_trims_and_limits() {
        assert_eq!(normalize_order_keyword(None).unwrap(), None);
        assert_eq!(normalize_order_keyword(Some("   ")).unwrap(), None);
        assert_eq!(
            normalize_order_keyword(Some("  张三  ")).unwrap(),
            Some("张三".to_owned())
        );
        let long = "x".repeat(51);
        let err = normalize_order_keyword(Some(&long)).unwrap_err();
        assert_eq!(err.code(), "VALIDATION_FAILED");
    }

    #[test]
    fn cod_overdue_cutoff_uses_shop_business_day() {
        let tz = ShopTimeZone::default_cn();
        // UTC 2026-12-18 16:30 = 上海 2026-12-19 00:30：阈值 = 上海 12-13 00:00 = UTC 12-12 16:00。
        assert_eq!(
            cod_overdue_before(tz, utc("2026-12-18T16:30:00Z")).unwrap(),
            utc("2026-12-12T16:00:00Z")
        );
        // UTC 2026-12-19 15:59 = 上海 2026-12-19 23:59：仍是同一业务日，阈值不变。
        assert_eq!(
            cod_overdue_before(tz, utc("2026-12-19T15:59:00Z")).unwrap(),
            utc("2026-12-12T16:00:00Z")
        );
        // UTC 2026-12-19 16:00 = 上海 2026-12-20 00:00：业务日推进，阈值 = UTC 12-13 16:00。
        assert_eq!(
            cod_overdue_before(tz, utc("2026-12-19T16:00:00Z")).unwrap(),
            utc("2026-12-13T16:00:00Z")
        );
    }

    #[test]
    fn cod_overdue_boundary_day7_misses_and_day8_hits() {
        let tz = ShopTimeZone::default_cn();
        // 固定时钟：上海 2026-12-19 10:00。
        let now = FixedClock(utc("2026-12-19T02:00:00Z")).now();
        let cutoff = cod_overdue_before(tz, now).unwrap();

        // 第 8 天（下单日 12-12 算第 1 天）：上海 12-12 23:59:59 < 阈值 → 命中。
        let day8 = utc("2026-12-12T15:59:59Z");
        assert!(day8 < cutoff, "第 8 天必须命中");

        // 第 7 天（下单日 12-13 算第 1 天）：上海 12-13 00:00 不早于阈值 → 不命中。
        let day7 = utc("2026-12-12T16:00:00Z");
        assert!(day7 >= cutoff, "第 7 天不得命中");
    }

    #[test]
    fn cod_overdue_cutoff_handles_month_end_year_cross_and_leap_february() {
        let tz = ShopTimeZone::default_cn();
        // 月末：上海 2026-03-01 00:30 → 阈值 = 上海 2026-02-23 00:00 = UTC 02-22 16:00。
        assert_eq!(
            cod_overdue_before(tz, utc("2026-02-28T16:30:00Z")).unwrap(),
            utc("2026-02-22T16:00:00Z")
        );
        // 跨年：上海 2026-01-01 00:30 → 阈值 = 上海 2025-12-26 00:00 = UTC 12-25 16:00。
        assert_eq!(
            cod_overdue_before(tz, utc("2025-12-31T16:30:00Z")).unwrap(),
            utc("2025-12-25T16:00:00Z")
        );
        // 闰年 2 月：上海 2024-03-01 00:30 → 阈值 = 上海 2024-02-24 00:00 = UTC 02-23 16:00。
        assert_eq!(
            cod_overdue_before(tz, utc("2024-02-29T16:30:00Z")).unwrap(),
            utc("2024-02-23T16:00:00Z")
        );
    }
}
