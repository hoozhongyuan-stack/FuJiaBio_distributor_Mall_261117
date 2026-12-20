//! 发票用例（M4-05，C20 / U147–U154 / U139 / U185–U186）。
//!
//! - 额度口径（D-M4-10）：`available = 已收款 − 成功退款 − 已开净额 − 申请中`；
//!   申请与登记都在订单锁内复核，不足返回 422 `INVOICE_QUOTA_EXCEEDED`；
//! - 红冲（D-M4-11）：只追加 `invoice_red_flushes`，原票不删不改金额不改附件；
//! - 附件（D-M4-12）：`/files/{file_id}` 按发票/售后主体 + 四维范围鉴权，未授权 403；
//! - 锁序（AGENTS.md R3）：订单（`FOR UPDATE`）→ 发票申请/发票行（`FOR UPDATE`）→ 写发票/红字票。

use std::sync::Arc;

use b2b_core::auth::sha256_hex;
use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, CustomerId, FieldError, ShopTimeZone};
use b2b_modules::{
    AuditEntry, AuditResult, CustomerFacade, FileAuthRecord, FileBasicRecord, IdempotencyOutcome,
    IdentityKind, InvoiceApplicationRecord, InvoiceFacade, InvoiceListFilter, InvoiceRecord,
    NewInvoice, NewInvoiceApplication, NewRedFlush, PlatformFacade, SessionView, TradeFacade,
    invoice_application_allowed_actions, invoice_application_json, invoice_json,
    invoice_title_json,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::collection::{ensure_finance_scope, finance_scope_of};

pub const INVOICE_APPLY_SCOPE: &str = "invoice.apply";
pub const INVOICE_REVIEW_SCOPE: &str = "invoice.review";
pub const INVOICE_ISSUE_SCOPE: &str = "invoice.issue";
pub const INVOICE_RED_FLUSH_SCOPE: &str = "invoice.red_flush";
pub const INVOICE_PREFIX: &str = "FP";

#[derive(Debug, Clone)]
pub struct CreateInvoiceTitleRequest {
    pub title_type: String,
    pub title_name: String,
    pub tax_no: Option<String>,
    pub contact_phone: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateInvoiceTitleRequest {
    pub title_type: String,
    pub title_name: String,
    pub tax_no: Option<String>,
    pub contact_phone: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CreateInvoiceApplicationRequest {
    pub order_no: String,
    pub title_id: i64,
    pub amount_cent: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ListInvoiceRequest {
    pub status: Option<String>,
    pub order_no: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone)]
pub struct ReviewInvoiceApplicationRequest {
    pub application_no: String,
    pub decision: String,
    pub reject_reason: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct IssueInvoiceRequest {
    pub application_no: String,
    pub invoice_no: String,
    pub invoice_type: String,
    pub amount_cent: i64,
    pub issued_date: String,
    pub file_id: Option<i64>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RedFlushInvoiceRequest {
    pub invoice_no: String,
    pub red_invoice_no: String,
    pub amount_cent: i64,
    pub reason: String,
    pub file_id: Option<i64>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InvoiceResult {
    pub replayed: bool,
    pub response: Value,
}

#[derive(Debug, Clone)]
pub struct FileDownload {
    pub file_id: i64,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// 附件上传大小上限（字节，C26 统一文件接口）。
pub const UPLOAD_MAX_BYTES: i64 = 5 * 1024 * 1024;

/// 允许上传的类型（声明 mime → 存储扩展名）；内容魔数必须与声明一致。
const ALLOWED_UPLOAD_MIMES: [(&str, &str); 3] = [
    ("application/pdf", "pdf"),
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
];

#[derive(Clone)]
pub struct InvoiceWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    customers: Arc<CustomerFacade>,
    invoices: Arc<InvoiceFacade>,
}

impl InvoiceWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        customers: Arc<CustomerFacade>,
        invoices: Arc<InvoiceFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            customers,
            invoices,
        }
    }

    /// 抬头列表（客户本人）。
    pub async fn list_titles(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let items = self.invoices.list_titles(&mut *tx, customer_id).await?;
            let total = i64::try_from(items.len()).unwrap_or(0);
            Ok(json!({
                "items": items.iter().map(invoice_title_json).collect::<Vec<_>>(),
                "page": {"page": 1, "page_size": total.max(1), "total": total},
            }))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 新增抬头（U154：企业必填税号 / 个人不得带税号）。
    pub async fn create_title(
        &self,
        session: Option<&SessionView>,
        request: &CreateInvoiceTitleRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let (title_type, title_name, tax_no) = normalize_title(
            &request.title_type,
            &request.title_name,
            request.tax_no.as_deref(),
        )?;
        let contact_phone = request
            .contact_phone
            .clone()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let id = self
                .invoices
                .insert_title(
                    &mut *tx,
                    customer_id,
                    &title_type,
                    &title_name,
                    tax_no.as_deref(),
                    &contact_phone,
                )
                .await?;
            let record = self
                .invoices
                .find_title(&mut *tx, id)
                .await?
                .ok_or_else(|| AppError::Internal("发票抬头落库后读不到".to_owned()))?;
            Ok(invoice_title_json(&record))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 修改抬头（只能改本人抬头；他人/不存在统一 404）。
    pub async fn update_title(
        &self,
        session: Option<&SessionView>,
        title_id: i64,
        request: &UpdateInvoiceTitleRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let (title_type, title_name, tax_no) = normalize_title(
            &request.title_type,
            &request.title_name,
            request.tax_no.as_deref(),
        )?;
        let contact_phone = request
            .contact_phone
            .clone()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let Some(existing) = self.invoices.find_title(&mut *tx, title_id).await? else {
                return Err(AppError::NotFound);
            };
            if existing.customer_id != customer_id {
                return Err(AppError::NotFound);
            }
            if !self
                .invoices
                .update_title(
                    &mut *tx,
                    title_id,
                    &title_type,
                    &title_name,
                    tax_no.as_deref(),
                    &contact_phone,
                )
                .await?
            {
                return Err(AppError::NotFound);
            }
            let record = self
                .invoices
                .find_title(&mut *tx, title_id)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(invoice_title_json(&record))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 删除抬头（只能删本人抬头）。
    pub async fn delete_title(
        &self,
        session: Option<&SessionView>,
        title_id: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let Some(existing) = self.invoices.find_title(&mut *tx, title_id).await? else {
                return Err(AppError::NotFound);
            };
            if existing.customer_id != customer_id {
                return Err(AppError::NotFound);
            }
            if !self.invoices.delete_title(&mut *tx, title_id).await? {
                return Err(AppError::NotFound);
            }
            Ok(json!({"deleted": true, "id": title_id}))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 申请开票（U147/U148/U149；客户本人）。
    pub async fn create_application(
        &self,
        session: Option<&SessionView>,
        request: &CreateInvoiceApplicationRequest,
    ) -> Result<InvoiceResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_idempotency_key(&request.idempotency_key, "申请开票")?;
        if request.order_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "order_no",
                "订单号不能为空",
            )]));
        }
        validate_positive(request.amount_cent, "amount_cent", "申请金额必须大于 0")?;
        if request.title_id <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "title_id",
                "抬头 id 必须为正数",
            )]));
        }
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let hash = quote_version_hash(&json!({
            "order_no": request.order_no,
            "title_id": request.title_id,
            "amount_cent": request.amount_cent,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_APPLY_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(InvoiceResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if order.customer_id != customer_id {
                return Err(AppError::Forbidden);
            }
            let Some(title) = self.invoices.find_title(&mut *tx, request.title_id).await? else {
                return Err(AppError::NotFound);
            };
            if title.customer_id != customer_id {
                return Err(AppError::NotFound);
            }
            let quota = self.invoices.order_quota(&mut *tx, order.order_id).await?;
            if request.amount_cent > quota.available_cent {
                return Err(AppError::InvoiceQuotaExceeded {
                    details: vec![FieldError::new(
                        "amount_cent",
                        format!(
                            "可开票额度不足：可用 {} 分，申请 {} 分",
                            quota.available_cent, request.amount_cent
                        ),
                    )],
                });
            }
            let application_no = self
                .platform
                .next_document_no(&mut *tx, INVOICE_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let application_id = self
                .invoices
                .insert_application(
                    &mut *tx,
                    &NewInvoiceApplication {
                        application_no: &application_no,
                        customer_id,
                        order_id: order.order_id,
                        title_type: &title.title_type,
                        title_name: &title.title_name,
                        tax_no: title.tax_no.as_deref(),
                        amount_requested_cent: request.amount_cent,
                        created_by: Some(session.session.user_id.get()),
                    },
                    now,
                )
                .await?;
            let record = self
                .invoices
                .find_application_by_no(&mut *tx, &application_no)
                .await?
                .ok_or_else(|| AppError::Internal("发票申请落库后读不到".to_owned()))?;
            let response = invoice_application_json(&record);
            self.append_audit(
                &mut *tx,
                session,
                "invoice.applied",
                "invoice_application",
                Some(application_id),
                json!({
                    "application_no": application_no,
                    "order_no": order.order_no,
                    "amount_requested_cent": request.amount_cent,
                    "title_id": request.title_id,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_APPLY_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(InvoiceResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result, now).await
    }

    /// 我的发票申请列表（客户本人）。
    pub async fn list_my_applications(
        &self,
        session: Option<&SessionView>,
        request: &ListInvoiceRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let (items, total) = self
                .invoices
                .list_applications_customer(&mut *tx, customer_id, page, page_size)
                .await?;
            Ok(page_response(
                items.iter().map(invoice_application_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 后台发票申请列表（`invoice.manage` + 四维范围）。
    pub async fn list_admin_applications(
        &self,
        session: Option<&SessionView>,
        request: &ListInvoiceRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_invoice_staff(session)?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        if let Some(status) = &request.status {
            if !matches!(
                status.as_str(),
                "submitted" | "accepted" | "rejected" | "issued"
            ) {
                return Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "申请状态非法",
                )]));
            }
        }
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = InvoiceListFilter {
            status: request.status.clone(),
            order_no: request.order_no.clone(),
            customer_id: None,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_placed_after: scope.months_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .invoices
                .list_applications_admin(&mut *tx, &filter)
                .await?;
            Ok(page_response(
                items.iter().map(invoice_application_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 发票申请详情（客户本人或后台 `invoice.manage` + 四维范围）。
    pub async fn application_detail(
        &self,
        session: Option<&SessionView>,
        application_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if application_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "application_no",
                "申请号不能为空",
            )]));
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .invoices
                .find_application_by_no(&mut *tx, application_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.check_application_access(&mut *tx, session, &record, now)
                .await?;
            Ok(invoice_application_json(&record))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 受理/退回发票申请（`invoice.manage` + 四维范围；条件更新）。
    pub async fn review_application(
        &self,
        session: Option<&SessionView>,
        request: &ReviewInvoiceApplicationRequest,
    ) -> Result<InvoiceResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_invoice_staff(session)?;
        validate_idempotency_key(&request.idempotency_key, "审核发票申请")?;
        let to_status = match request.decision.as_str() {
            "accept" => "accepted",
            "reject" => "rejected",
            other => {
                return Err(AppError::Validation(vec![FieldError::new(
                    "decision",
                    format!("decision 只能是 accept / reject，实际 {other}"),
                )]));
            }
        };
        let reject_reason = request
            .reject_reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(str::to_owned);
        if to_status == "rejected" && reject_reason.is_none() {
            return Err(AppError::Validation(vec![FieldError::new(
                "reject_reason",
                "退回必须填写原因",
            )]));
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "application_no": request.application_no,
            "decision": request.decision,
            "reject_reason": reject_reason,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_REVIEW_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(InvoiceResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let probe = self
                .invoices
                .find_application_by_no(&mut *tx, &request.application_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .lock_order_by_id(&mut *tx, probe.order_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_finance_scope(
                session,
                "invoice.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                Some(order.placed_at),
                now,
            )?;
            let locked = self
                .invoices
                .lock_application_by_no(&mut *tx, &request.application_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked.status != "submitted" {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: invoice_application_allowed_actions(&locked.status),
                });
            }
            if !self
                .invoices
                .mark_application_review(
                    &mut *tx,
                    locked.application_id,
                    to_status,
                    if to_status == "rejected" {
                        reject_reason.as_deref()
                    } else {
                        None
                    },
                    session.session.user_id.get(),
                    now,
                )
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: invoice_application_allowed_actions(&locked.status),
                });
            }
            let fresh = self
                .invoices
                .find_application_by_no(&mut *tx, &request.application_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = invoice_application_json(&fresh);
            self.append_audit(
                &mut *tx,
                session,
                "invoice.reviewed",
                "invoice_application",
                Some(locked.application_id),
                json!({
                    "application_no": locked.application_no,
                    "from": locked.status,
                    "to": to_status,
                    "reject_reason": reject_reason,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_REVIEW_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(InvoiceResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result, now).await
    }

    /// 登记实际发票（U147/U149/U152；附件必填 + 额度复核）。
    pub async fn issue_invoice(
        &self,
        session: Option<&SessionView>,
        request: &IssueInvoiceRequest,
    ) -> Result<InvoiceResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_invoice_staff(session)?;
        validate_idempotency_key(&request.idempotency_key, "登记发票")?;
        let invoice_no = request.invoice_no.trim().to_owned();
        if invoice_no.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "invoice_no",
                "发票号不能为空",
            )]));
        }
        if !matches!(request.invoice_type.as_str(), "normal" | "special") {
            return Err(AppError::Validation(vec![FieldError::new(
                "invoice_type",
                "发票类型只能是 normal / special",
            )]));
        }
        validate_positive(request.amount_cent, "amount_cent", "开票金额必须大于 0")?;
        let issued_date = parse_date(&request.issued_date, "issued_date")?;
        let Some(file_id) = request.file_id.filter(|id| *id > 0) else {
            return Err(AppError::InvoiceAttachmentRequired {
                details: vec![FieldError::new("file_id", "登记发票必须上传附件")],
            });
        };
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "application_no": request.application_no,
            "invoice_no": invoice_no,
            "invoice_type": request.invoice_type,
            "amount_cent": request.amount_cent,
            "issued_date": issued_date.format("%Y-%m-%d").to_string(),
            "file_id": file_id,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_ISSUE_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(InvoiceResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let probe = self
                .invoices
                .find_application_by_no(&mut *tx, &request.application_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .lock_order_by_id(&mut *tx, probe.order_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_finance_scope(
                session,
                "invoice.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                Some(order.placed_at),
                now,
            )?;
            let locked = self
                .invoices
                .lock_application_by_no(&mut *tx, &request.application_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked.status == "issued" {
                return Err(AppError::InvoiceAlreadyIssued {
                    current_status: locked.status.clone(),
                    allowed_actions: invoice_application_allowed_actions(&locked.status),
                });
            }
            if locked.status != "accepted" {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: invoice_application_allowed_actions(&locked.status),
                });
            }
            let Some(file) = self.invoices.find_file_basic(&mut *tx, file_id).await? else {
                return Err(AppError::InvoiceAttachmentRequired {
                    details: vec![FieldError::new("file_id", "发票附件不存在或上传失败")],
                });
            };
            ensure_claimable_file(&file, "发票")?;
            // 额度复核：申请中已包含本申请，登记时将其替换为实际发票金额。
            let quota = self.invoices.order_quota(&mut *tx, order.order_id).await?;
            let available_excluding_self = quota
                .available_cent
                .saturating_add(locked.amount_requested_cent);
            if request.amount_cent > available_excluding_self {
                return Err(AppError::InvoiceQuotaExceeded {
                    details: vec![FieldError::new(
                        "amount_cent",
                        format!(
                            "开票金额超过可开票额度：可用 {} 分，开票 {} 分",
                            available_excluding_self, request.amount_cent
                        ),
                    )],
                });
            }
            if self
                .invoices
                .find_invoice_by_no(&mut *tx, &invoice_no)
                .await?
                .is_some()
            {
                return Err(AppError::Validation(vec![FieldError::new(
                    "invoice_no",
                    "发票号已存在",
                )]));
            }
            if !self
                .invoices
                .mark_application_issued(&mut *tx, locked.application_id, now)
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: invoice_application_allowed_actions(&locked.status),
                });
            }
            let invoice_id = self
                .invoices
                .insert_invoice(
                    &mut *tx,
                    &NewInvoice {
                        invoice_no: &invoice_no,
                        application_id: locked.application_id,
                        customer_id: locked.customer_id,
                        order_id: locked.order_id,
                        invoice_type: &request.invoice_type,
                        amount_cent: request.amount_cent,
                        issued_date,
                        file_id,
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
            if !self
                .invoices
                .claim_file(&mut *tx, file_id, invoice_id)
                .await?
            {
                return Err(AppError::InvoiceAttachmentRequired {
                    details: vec![FieldError::new("file_id", "发票附件绑定失败")],
                });
            }
            let fresh = self
                .invoices
                .find_invoice_by_no(&mut *tx, &invoice_no)
                .await?
                .ok_or_else(|| AppError::Internal("发票落库后读不到".to_owned()))?;
            let response = invoice_json(&fresh);
            self.append_audit(
                &mut *tx,
                session,
                "invoice.issued",
                "invoice",
                Some(invoice_id),
                json!({
                    "invoice_no": invoice_no,
                    "application_no": locked.application_no,
                    "order_no": locked.order_no,
                    "amount_cent": request.amount_cent,
                    "file_id": file_id,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_ISSUE_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(InvoiceResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result, now).await
    }

    /// 发票详情（客户本人或后台 `invoice.manage` + 四维范围）。
    pub async fn invoice_detail(
        &self,
        session: Option<&SessionView>,
        invoice_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if invoice_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "invoice_no",
                "发票号不能为空",
            )]));
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .invoices
                .find_invoice_by_no(&mut *tx, invoice_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if session.session.identity_kind == IdentityKind::Customer {
                let own = self.customer_id(&mut *tx, session).await?;
                if own != record.customer_id {
                    return Err(AppError::Forbidden);
                }
            } else {
                self.check_invoice_access(session, &record, now)?;
            }
            Ok(invoice_json(&record))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 后台发票列表（`invoice.manage` + 四维范围）。
    pub async fn list_admin_invoices(
        &self,
        session: Option<&SessionView>,
        request: &ListInvoiceRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_invoice_staff(session)?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        if let Some(status) = &request.status {
            if !matches!(
                status.as_str(),
                "issued" | "partially_red_flushed" | "fully_red_flushed"
            ) {
                return Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "发票状态非法",
                )]));
            }
        }
        let scope = finance_scope_of(session, now)?;
        if scope.empty_warehouses {
            return Ok(page_response(Vec::new(), page, page_size, 0));
        }
        let filter = InvoiceListFilter {
            status: request.status.clone(),
            order_no: request.order_no.clone(),
            customer_id: None,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_placed_after: scope.months_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.invoices.list_invoices_admin(&mut *tx, &filter).await?;
            Ok(page_response(
                items.iter().map(invoice_json).collect(),
                page,
                page_size,
                total,
            ))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 红冲登记（U150/U151；只追加红字票，原票金额/号码/附件保留）。
    pub async fn red_flush_invoice(
        &self,
        session: Option<&SessionView>,
        request: &RedFlushInvoiceRequest,
    ) -> Result<InvoiceResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_invoice_staff(session)?;
        validate_idempotency_key(&request.idempotency_key, "登记红字发票")?;
        let red_invoice_no = request.red_invoice_no.trim().to_owned();
        if red_invoice_no.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "red_invoice_no",
                "红字发票号不能为空",
            )]));
        }
        validate_positive(request.amount_cent, "amount_cent", "红冲金额必须大于 0")?;
        let reason = request.reason.trim().to_owned();
        if reason.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "reason",
                "红冲原因不能为空",
            )]));
        }
        let Some(file_id) = request.file_id.filter(|id| *id > 0) else {
            return Err(AppError::InvoiceAttachmentRequired {
                details: vec![FieldError::new("file_id", "红冲必须上传红字发票附件")],
            });
        };
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({
            "invoice_no": request.invoice_no,
            "red_invoice_no": red_invoice_no,
            "amount_cent": request.amount_cent,
            "reason": reason,
            "file_id": file_id,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_RED_FLUSH_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(InvoiceResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let probe = self
                .invoices
                .find_invoice_by_no(&mut *tx, &request.invoice_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .lock_order_by_id(&mut *tx, probe.order_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_finance_scope(
                session,
                "invoice.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                Some(order.placed_at),
                now,
            )?;
            let locked = self
                .invoices
                .lock_invoice_by_no(&mut *tx, &request.invoice_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if self
                .invoices
                .find_red_flush_by_no(&mut *tx, &red_invoice_no)
                .await?
            {
                return Err(AppError::Validation(vec![FieldError::new(
                    "red_invoice_no",
                    "红字发票号已存在",
                )]));
            }
            let Some(file) = self.invoices.find_file_basic(&mut *tx, file_id).await? else {
                return Err(AppError::InvoiceAttachmentRequired {
                    details: vec![FieldError::new("file_id", "红字发票附件不存在")],
                });
            };
            ensure_claimable_file(&file, "红字发票")?;
            let remaining = locked.amount_cent - locked.red_flushed_cent;
            if request.amount_cent > remaining
                || !self
                    .invoices
                    .apply_red_flush(&mut *tx, locked.invoice_id, request.amount_cent, now)
                    .await?
            {
                return Err(AppError::InvoiceRedFlushExceeded {
                    details: vec![FieldError::new(
                        "amount_cent",
                        format!(
                            "红冲金额超过原票可红冲余额：余额 {} 分，申请 {} 分",
                            remaining, request.amount_cent
                        ),
                    )],
                });
            }
            let flush_id = self
                .invoices
                .insert_red_flush(
                    &mut *tx,
                    &NewRedFlush {
                        red_invoice_no: &red_invoice_no,
                        invoice_id: locked.invoice_id,
                        amount_cent: request.amount_cent,
                        reason: &reason,
                        file_id,
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
            if !self
                .invoices
                .claim_file(&mut *tx, file_id, locked.invoice_id)
                .await?
            {
                return Err(AppError::InvoiceAttachmentRequired {
                    details: vec![FieldError::new("file_id", "红字发票附件绑定失败")],
                });
            }
            let fresh = self
                .invoices
                .find_invoice_by_no(&mut *tx, &request.invoice_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = invoice_json(&fresh);
            self.append_audit(
                &mut *tx,
                session,
                "invoice.red_flushed",
                "invoice",
                Some(locked.invoice_id),
                json!({
                    "invoice_no": locked.invoice_no,
                    "red_flush_id": flush_id,
                    "red_invoice_no": red_invoice_no,
                    "amount_cent": request.amount_cent,
                    "status": fresh.status,
                }),
                request.request_id.as_deref(),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    INVOICE_RED_FLUSH_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(InvoiceResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result, now).await
    }

    /// 附件上传（C26 统一文件接口）：类型/大小/魔数校验，固定 `private`，归属上传人。
    pub async fn upload_file(
        &self,
        session: Option<&SessionView>,
        content_type: Option<&str>,
        bytes: &[u8],
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let mime = content_type
            .and_then(|raw| raw.split(';').next())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("Content-Type", "必须声明文件类型")])
            })?;
        let Some((_, ext)) = ALLOWED_UPLOAD_MIMES
            .iter()
            .find(|(allowed, _)| *allowed == mime.as_str())
        else {
            return Err(AppError::Validation(vec![FieldError::new(
                "Content-Type",
                "只允许 application/pdf、image/png、image/jpeg",
            )]));
        };
        let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
        if size == 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "file",
                "文件内容不能为空",
            )]));
        }
        if size > UPLOAD_MAX_BYTES {
            return Err(AppError::Validation(vec![FieldError::new(
                "file",
                format!("文件大小超过上限 {UPLOAD_MAX_BYTES} 字节"),
            )]));
        }
        if !magic_matches(&mime, bytes) {
            return Err(AppError::Validation(vec![FieldError::new(
                "file",
                "文件内容与声明类型不符",
            )]));
        }
        let now = self.clock.now();
        let sha256 = sha256_hex(bytes);
        let unique = sha256_hex(
            format!(
                "{sha256}:{}:{}",
                session.session.user_id.get(),
                now.timestamp_nanos_opt().unwrap_or_default()
            )
            .as_bytes(),
        );
        let storage_key = format!("upload/{}/{}.{ext}", now.format("%Y%m%d"), &unique[..32]);
        write_stored_file(&storage_key, bytes)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let file_id = self
                .invoices
                .insert_file(
                    &mut *tx,
                    &storage_key,
                    &mime,
                    size,
                    &sha256,
                    session.session.user_id.get(),
                )
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                "file.uploaded",
                "file",
                Some(file_id),
                json!({
                    "mime": mime,
                    "size_bytes": size,
                    "sha256": sha256,
                    "visibility": "private",
                }),
                request_id,
            )
            .await?;
            Ok(json!({
                "id": file_id,
                "mime": mime,
                "size_bytes": size,
                "sha256": sha256,
                "visibility": "private",
                "created_by": session.session.user_id.get(),
            }))
        }
        .await;
        finish(tx, result, now).await
    }

    /// 私有附件下载（U153 / U104：按发票/售后主体与四维范围鉴权）。
    ///
    /// P2-2：`public` 也不放行，附件一律按主体鉴权，未识别主体 fail-closed 403；
    /// P2-3：读文件失败返回 404/500，不得返回空字节 200。
    pub async fn download_file(
        &self,
        session: Option<&SessionView>,
        file_id: i64,
    ) -> Result<FileDownload, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .invoices
                .find_file_for_auth(&mut *tx, file_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if let (Some(_invoice_id), Some(customer_id), Some(warehouse_id)) = (
                record.invoice_id,
                record.invoice_customer_id,
                record.invoice_warehouse_id,
            ) {
                if session.session.identity_kind == IdentityKind::Customer {
                    let own = self.customer_id(&mut *tx, session).await?;
                    if own != customer_id {
                        return Err(AppError::Forbidden);
                    }
                } else {
                    ensure_invoice_staff(session)?;
                    let Some(placed_at) = record.invoice_placed_at else {
                        return Err(AppError::Forbidden);
                    };
                    ensure_finance_scope(
                        session,
                        "invoice.manage",
                        warehouse_id.get(),
                        record.invoice_salesperson_id,
                        Some(placed_at),
                        now,
                    )?;
                }
            } else if let Some(customer_id) = record.after_sale_customer_id {
                if session.session.identity_kind == IdentityKind::Customer {
                    let own = self.customer_id(&mut *tx, session).await?;
                    if own != customer_id {
                        return Err(AppError::Forbidden);
                    }
                } else {
                    let permission = ["after_sale.view", "after_sale.manage", "after_sale.receive"]
                        .into_iter()
                        .find(|code| session.group.has_permission(code))
                        .ok_or(AppError::Forbidden)?;
                    let Some(warehouse_id) = record.after_sale_warehouse_id else {
                        return Err(AppError::Forbidden);
                    };
                    let Some(placed_at) = record.after_sale_placed_at else {
                        return Err(AppError::Forbidden);
                    };
                    ensure_finance_scope(
                        session,
                        permission,
                        warehouse_id.get(),
                        record.after_sale_salesperson_id,
                        Some(placed_at),
                        now,
                    )?;
                }
            } else {
                // 其它主体（如签收凭证）按资源类型由对应模块处理；未识别主体 fail-closed。
                return Err(AppError::Forbidden);
            }
            Ok::<FileAuthRecord, AppError>(record)
        }
        .await;
        let record = finish(tx, result, now).await?;
        // 鉴权事务已提交，再做磁盘 IO：读失败映射 404/500，不返回空字节。
        let bytes = read_stored_file(&record.storage_key)?;
        Ok(FileDownload {
            file_id: record.file_id,
            mime: response_mime(&record.mime),
            bytes,
        })
    }

    async fn customer_id(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
    ) -> Result<CustomerId, AppError> {
        if session.session.identity_kind != IdentityKind::Customer {
            return Err(AppError::Forbidden);
        }
        self.customers
            .find_by_identity(tx, session.session.identity_id)
            .await?
            .map(|profile| profile.customer_id)
            .ok_or(AppError::Forbidden)
    }

    async fn check_application_access(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        record: &InvoiceApplicationRecord,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        if session.session.identity_kind == IdentityKind::Customer {
            let own = self.customer_id(tx, session).await?;
            if own != record.customer_id {
                return Err(AppError::Forbidden);
            }
            return Ok(());
        }
        ensure_invoice_staff(session)?;
        ensure_finance_scope(
            session,
            "invoice.manage",
            record.warehouse_id.get(),
            record.customer_salesperson_id,
            Some(record.order_placed_at),
            now,
        )
    }

    fn check_invoice_access(
        &self,
        session: &SessionView,
        record: &InvoiceRecord,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        if session.session.identity_kind == IdentityKind::Customer {
            // 客户本人校验在调用方用 customer_id 比对（此分支仅由后台调用）。
            return Err(AppError::Forbidden);
        }
        ensure_invoice_staff(session)?;
        ensure_finance_scope(
            session,
            "invoice.manage",
            record.warehouse_id.get(),
            record.customer_salesperson_id,
            Some(record.order_placed_at),
            now,
        )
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

fn ensure_invoice_staff(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("invoice.manage")
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn normalize_title(
    title_type: &str,
    title_name: &str,
    tax_no: Option<&str>,
) -> Result<(String, String, Option<String>), AppError> {
    let title_type = title_type.trim().to_owned();
    let title_name = title_name.trim().to_owned();
    let tax_raw = tax_no.map(str::trim).filter(|value| !value.is_empty());
    if !matches!(title_type.as_str(), "personal" | "company") {
        return Err(AppError::InvoiceTitleInvalid {
            details: vec![FieldError::new(
                "title_type",
                "抬头类型只能是 personal / company",
            )],
        });
    }
    if title_name.is_empty() {
        return Err(AppError::InvoiceTitleInvalid {
            details: vec![FieldError::new("title_name", "抬头名称不能为空")],
        });
    }
    let normalized_tax = match title_type.as_str() {
        "company" => {
            let Some(tax) = tax_raw else {
                return Err(AppError::InvoiceTitleInvalid {
                    details: vec![FieldError::new("tax_no", "企业抬头必须填写税号")],
                });
            };
            let upper = tax.to_ascii_uppercase();
            let valid_len = (15..=20).contains(&upper.len());
            let valid_chars = upper
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch.is_ascii_uppercase());
            if !valid_len || !valid_chars {
                return Err(AppError::InvoiceTitleInvalid {
                    details: vec![FieldError::new(
                        "tax_no",
                        "企业税号必须为 15-20 位数字或大写字母",
                    )],
                });
            }
            Some(upper)
        }
        _ => {
            if tax_raw.is_some() {
                return Err(AppError::InvoiceTitleInvalid {
                    details: vec![FieldError::new("tax_no", "个人抬头不得填写税号")],
                });
            }
            None
        }
    };
    Ok((title_type, title_name, normalized_tax))
}

fn validate_positive(value: i64, field: &str, message: &str) -> Result<(), AppError> {
    if value <= 0 {
        return Err(AppError::Validation(vec![FieldError::new(field, message)]));
    }
    Ok(())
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

fn parse_date(raw: &str, field: &str) -> Result<NaiveDate, AppError> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::Validation(vec![FieldError::new(field, "日期格式须为 YYYY-MM-DD")]))
}

fn normalize_page(page: i64, page_size: i64) -> (i64, i64) {
    let page = if page > 0 { page } else { 1 };
    let page_size = if page_size > 0 {
        page_size.min(100)
    } else {
        20
    };
    (page, page_size)
}

fn page_response(items: Vec<Value>, page: i64, page_size: i64, total: i64) -> Value {
    json!({
        "items": items,
        "page": {"page": page, "page_size": page_size, "total": total},
    })
}

fn read_stored_file(storage_key: &str) -> Result<Vec<u8>, AppError> {
    let safe = !storage_key.is_empty()
        && !storage_key.starts_with('/')
        && !storage_key.split('/').any(|part| part == "..");
    if !safe {
        return Err(AppError::Internal("文件存储键非法".to_owned()));
    }
    let Some(dir) = std::env::var_os("FILE_STORAGE_DIR") else {
        return Err(AppError::Internal("文件存储目录未配置".to_owned()));
    };
    std::fs::read(std::path::Path::new(&dir).join(storage_key)).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => AppError::NotFound,
        other => AppError::Internal(format!("读取附件失败：{other:?}")),
    })
}

fn write_stored_file(storage_key: &str, bytes: &[u8]) -> Result<(), AppError> {
    let Some(dir) = std::env::var_os("FILE_STORAGE_DIR") else {
        return Err(AppError::Internal("文件存储目录未配置".to_owned()));
    };
    let path = std::path::Path::new(&dir).join(storage_key);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| AppError::Internal(format!("创建存储目录失败：{:?}", err.kind())))?;
    }
    std::fs::write(&path, bytes)
        .map_err(|err| AppError::Internal(format!("写入附件失败：{:?}", err.kind())))
}

/// B1：附件认领前的归属判重——已被任何发票占用的附件不得复用、不得改写归属。
fn ensure_claimable_file(file: &FileBasicRecord, subject: &str) -> Result<(), AppError> {
    if file.visibility != "private" {
        return Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new(
                "file_id",
                format!("{subject}附件必须是私有文件"),
            )],
        });
    }
    match (file.owner_type.as_deref(), file.owner_id) {
        (None, _) | (Some("invoice"), None) => Ok(()),
        (Some("invoice"), Some(_)) => Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new("file_id", "该附件已绑定其它发票，不得复用")],
        }),
        (Some(_), _) => Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new("file_id", "该附件已被其它单据占用")],
        }),
    }
}

/// 声明类型与内容魔数必须一致（防内容嗅探伪造）。
fn magic_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "application/pdf" => bytes.starts_with(b"%PDF-"),
        "image/png" => bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        _ => false,
    }
}

/// 下载响应类型只回白名单，其余降级为二进制流（配合 nosniff）。
fn response_mime(mime: &str) -> String {
    if ALLOWED_UPLOAD_MIMES
        .iter()
        .any(|(allowed, _)| *allowed == mime)
    {
        mime.to_owned()
    } else {
        "application/octet-stream".to_owned()
    }
}

async fn finish<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
    _now: DateTime<Utc>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "发票用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
