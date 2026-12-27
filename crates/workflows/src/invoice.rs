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
use chrono::{DateTime, Months, NaiveDate, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::collection::{ensure_finance_scope_with_order, finance_scope_of};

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

/// 上传限频（P2-R2）：按身份固定窗口 60s 内 10 次（沿用 M0 口径）。
pub(crate) const UPLOAD_RATE_ACTION: &str = "file.upload";
pub(crate) const UPLOAD_WINDOW_SECONDS: u64 = 60;
pub(crate) const UPLOAD_RATE_LIMIT: i32 = 10;

/// 上传配额（P2-R2）：按上传人 24h 内最多 200 个文件 / 200 MiB。
pub(crate) const UPLOAD_DAILY_MAX_FILES: i64 = 200;
pub(crate) const UPLOAD_DAILY_MAX_BYTES: i64 = 200 * 1024 * 1024;

/// 允许上传的类型（声明 mime → 存储扩展名）；内容魔数必须与声明一致。
///
/// B3/S9：素材库支持视频后，白名单加入常见视频类型（全部 `video/*`）；
/// 仅存储原始文件与元数据，不做服务端转码/截帧。
pub(crate) const ALLOWED_UPLOAD_MIMES: [(&str, &str); 11] = [
    ("application/pdf", "pdf"),
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("video/mp4", "mp4"),
    ("video/webm", "webm"),
    ("video/quicktime", "mov"),
    ("video/ogg", "ogv"),
    ("video/x-msvideo", "avi"),
    ("video/mpeg", "mpg"),
    ("video/x-matroska", "mkv"),
    ("video/3gpp", "3gp"),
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

    /// 我的发票申请列表（客户本人；支持按订单号筛选）。
    pub async fn list_my_applications(
        &self,
        session: Option<&SessionView>,
        request: &ListInvoiceRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let order_no = normalize_order_no(request.order_no.as_deref())?;
        let status = normalize_application_status(request.status.as_deref())?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.customer_id(&mut *tx, session).await?;
            let (items, total) = self
                .invoices
                .list_applications_customer(
                    &mut *tx,
                    customer_id,
                    status.as_deref(),
                    order_no.as_deref(),
                    page,
                    page_size,
                )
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
            scope_order_salesperson: scope.order_salesperson,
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
            ensure_finance_scope_with_order(
                session,
                "invoice.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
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
            ensure_finance_scope_with_order(
                session,
                "invoice.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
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
            let customer_user_id = self
                .customer_user_id(&mut *tx, locked.customer_id, "发票")
                .await?;
            ensure_claimable_file(
                &file,
                "发票",
                session.session.user_id.get(),
                customer_user_id,
            )?;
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
            scope_order_salesperson: scope.order_salesperson,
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
            ensure_finance_scope_with_order(
                session,
                "invoice.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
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
            let customer_user_id = self
                .customer_user_id(&mut *tx, locked.customer_id, "红字发票")
                .await?;
            ensure_claimable_file(
                &file,
                "红字发票",
                session.session.user_id.get(),
                customer_user_id,
            )?;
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
    ///
    /// P2-R1：先写临时文件 → 入库 → rename 到最终 key，任一步失败都清理磁盘文件；
    /// 上传前顺带清理历史孤儿（过期临时文件、无库行的落盘文件）。
    /// P2-R2：员工需 `file.upload` 授权项；按身份限频（60s 10 次）与 24h 配额。
    pub async fn upload_file(
        &self,
        session: Option<&SessionView>,
        content_type: Option<&str>,
        bytes: &[u8],
        idempotency_key: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_upload_permission(session)?;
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
                "只允许 application/pdf、image/png、image/jpeg、video/mp4、video/webm、video/quicktime、video/ogg、video/x-msvideo、video/mpeg、video/x-matroska、video/3gpp",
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

        // P2-R2：限频——按身份维度固定窗口 60s 10 次（沿用 M0 口径）。
        let subject = format!("upload:{}", session.session.identity_id.get());
        let outcome = self
            .platform
            .hit_rate_limit(
                &subject,
                UPLOAD_RATE_ACTION,
                UPLOAD_WINDOW_SECONDS,
                UPLOAD_RATE_LIMIT,
            )
            .await?;
        if !outcome.allowed {
            return Err(AppError::RateLimited {
                retry_after_seconds: outcome.retry_after_seconds,
            });
        }

        // P2-R1：上传前清理历史孤儿（失败只告警，不阻断本次上传）。
        self.sweep_orphan_uploads().await;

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
        let temp_key = format!("upload/tmp/{}.tmp", &unique[..32]);

        let mut tx = self.uow.begin().await?;
        // P3：begin 成功后再落临时文件，begin 失败不会遗留 upload/tmp/*.tmp。
        write_stored_file(&temp_key, bytes)?;
        let result = async {
            // M4-09：上传幂等键——同键同参重放首次结果（不重复落库/落盘），同键异参 409。
            if let Some(key) = idempotency_key {
                let hash = b2b_core::quote::quote_version_hash(&json!({
                    "sha256": sha256,
                    "size_bytes": size,
                    "mime": mime,
                }));
                match self
                    .platform
                    .claim_idempotency(
                        &mut *tx,
                        session.session.identity_id,
                        UPLOAD_IDEMPOTENCY_SCOPE,
                        key,
                        &hash,
                    )
                    .await?
                {
                    IdempotencyOutcome::Replay { response_body, .. } => {
                        remove_stored_file(&temp_key);
                        return Ok(response_body);
                    }
                    IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                    IdempotencyOutcome::Proceed => {}
                }
            }
            // M4-09：配额并发——先对上传人加事务级咨询锁，再读配额，避免并发超额。
            self.invoices
                .lock_upload_quota(&mut *tx, session.session.user_id.get())
                .await?;
            // P2-R2：按上传人 24h 配额（条数 + 字节）。
            let (count, used_bytes) = self
                .invoices
                .upload_usage(
                    &mut *tx,
                    session.session.user_id.get(),
                    now - chrono::Duration::hours(24),
                )
                .await?;
            if count + 1 > UPLOAD_DAILY_MAX_FILES || used_bytes + size > UPLOAD_DAILY_MAX_BYTES {
                return Err(AppError::Validation(vec![FieldError::new(
                    "file",
                    "上传配额已用尽，请稍后再试",
                )]));
            }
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
            // 提交前把临时文件提升为最终 key：已提交的库行必定有对应文件。
            promote_stored_file(&temp_key, &storage_key)?;
            let response = json!({
                "id": file_id,
                "mime": mime,
                "size_bytes": size,
                "sha256": sha256,
                "visibility": "private",
                "created_by": session.session.user_id.get(),
            });
            if let Some(key) = idempotency_key {
                self.platform
                    .save_idempotent_response(
                        &mut *tx,
                        session.session.identity_id,
                        UPLOAD_IDEMPOTENCY_SCOPE,
                        key,
                        201,
                        &response,
                    )
                    .await?;
            }
            Ok(response)
        }
        .await;

        finalize_upload(
            tx,
            storage_root().as_deref(),
            &storage_key,
            &temp_key,
            result,
        )
        .await
    }

    /// P2-R1：清理历史孤儿——`upload/tmp/*.tmp` 超过 1 小时、`upload/**` 下无库行且
    /// 超过 24 小时的落盘文件。只删过期文件，失败只告警，不阻断上传。
    async fn sweep_orphan_uploads(&self) {
        let Some(root) = storage_root() else {
            return;
        };
        let upload_root = root.join("upload");
        let Ok(entries) = std::fs::read_dir(&upload_root) else {
            return;
        };
        let now = std::time::SystemTime::now();
        let mut expired: Vec<(std::path::PathBuf, String, bool)> = Vec::new();
        let mut collect = |path: std::path::PathBuf| {
            let Ok(meta) = std::fs::metadata(&path) else {
                return;
            };
            if !meta.is_file() {
                return;
            }
            let Ok(modified) = meta.modified() else {
                return;
            };
            let Ok(age) = now.duration_since(modified) else {
                return;
            };
            let Some(key) = storage_key_of(&root, &path) else {
                return;
            };
            let is_temp = key.starts_with("upload/tmp/");
            let limit = if is_temp {
                std::time::Duration::from_secs(3600)
            } else {
                std::time::Duration::from_secs(24 * 3600)
            };
            if age > limit {
                expired.push((path, key, is_temp));
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Ok(children) = std::fs::read_dir(&path) {
                    for child in children.flatten() {
                        collect(child.path());
                    }
                }
            } else {
                collect(path);
            }
        }
        if expired.is_empty() {
            return;
        }
        if !expired.iter().any(|(_, _, is_temp)| !*is_temp) {
            for (path, _, _) in expired {
                remove_path(&path);
            }
            return;
        }
        let Ok(mut tx) = self.uow.begin().await else {
            warn!("孤儿清理：开启事务失败，跳过");
            return;
        };
        for (path, key, is_temp) in expired {
            if !is_temp {
                match self.invoices.storage_key_exists(&mut *tx, &key).await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(err) => {
                        warn!(error = %err, key = %key, "孤儿清理查询失败，跳过");
                        continue;
                    }
                }
            }
            remove_path(&path);
        }
        if let Err(err) = tx.commit().await {
            warn!(error = %err, "孤儿清理事务提交失败");
        }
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
        let is_customer = session.session.identity_kind == IdentityKind::Customer;
        // 是否具备任意文件下载相关权限（用于权限前置判定；客户由本人归属判定）。
        let has_any_file_permission = !is_customer && has_any_file_permission(session);
        let mut tx = self.uow.begin().await?;
        let record = match self.invoices.find_file_for_auth(&mut *tx, file_id).await {
            Ok(Some(record)) => record,
            Ok(None) => {
                let _ = tx.rollback().await;
                // 完全无文件权限的会话统一 403（与存在对象同口径，避免探测存在性）；
                // 其余已认证会话按不存在 404。
                return Err(if is_customer || has_any_file_permission {
                    AppError::NotFound
                } else {
                    AppError::Forbidden
                });
            }
            Err(error) => {
                let _ = tx.rollback().await;
                return Err(error);
            }
        };
        let export_job_id = record.export_job_id;
        let export_job_no = record.export_job_no.clone();
        let auth_result: Result<(), AppError> = async {
            if let (Some(_invoice_id), Some(customer_id), Some(warehouse_id)) = (
                record.invoice_id,
                record.invoice_customer_id,
                record.invoice_warehouse_id,
            ) {
                // 发票附件（V2-B-08 契约）：仅发票所属客户本人；员工须 invoice.manage
                // 且通过现有财务四维数据范围。不存在/非本人/超范围统一 404（不泄露存在性）；
                // 完全缺文件权限的会话 403。
                if is_customer {
                    let own = self.customer_id(&mut *tx, session).await?;
                    if own != customer_id {
                        return Err(AppError::NotFound);
                    }
                } else if !session.group.has_permission("invoice.manage") {
                    return Err(if has_any_file_permission {
                        AppError::NotFound
                    } else {
                        AppError::Forbidden
                    });
                } else {
                    let Some(placed_at) = record.invoice_placed_at else {
                        return Err(AppError::NotFound);
                    };
                    if ensure_finance_scope_with_order(
                        session,
                        "invoice.manage",
                        warehouse_id.get(),
                        record.invoice_customer_salesperson_id,
                        record.invoice_salesperson_id,
                        Some(placed_at),
                        now,
                    )
                    .is_err()
                    {
                        return Err(AppError::NotFound);
                    }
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
                    ensure_finance_scope_with_order(
                        session,
                        permission,
                        warehouse_id.get(),
                        record.after_sale_customer_salesperson_id,
                        record.after_sale_salesperson_id,
                        Some(placed_at),
                        now,
                    )?;
                }
            } else if let Some(created_by) = record.export_job_created_by {
                // M5-04：导出产物（私有文件）仅任务创建人且具备 export.execute 可下载。
                if session.session.identity_kind == IdentityKind::Customer
                    || !session.group.has_permission("export.execute")
                    || session.session.user_id.get() != created_by
                {
                    return Err(AppError::Forbidden);
                }
            } else if record.visit_ref_count > 0 {
                // 拜访打卡照片：必须唯一绑定一条拜访（安全评审 B1，不能只看 visit_id 存在）；
                // 上传者本人可下载；员工须具备 sales.edit 且命中拜访查询范围
                // （与 `GET /sales/visits` 的 salesperson_scope + months_limit 同口径）；
                // 其他业务员/客户 fail-closed 403。
                if record.visit_ref_count != 1 || record.visit_id.is_none() {
                    return Err(AppError::Forbidden);
                }
                let uploader = record.created_by == Some(session.session.user_id.get());
                if !uploader {
                    let staff_allowed = session.session.identity_kind == IdentityKind::Staff
                        && session.group.has_permission("sales.edit")
                        && visit_photo_scope_ok(session, &record, now);
                    if !staff_allowed {
                        return Err(AppError::Forbidden);
                    }
                }
            } else if record.visibility == "public" {
                // M5-02：公开营销素材（未绑定单据主体、visibility='public'）——
                // 任意已认证主体可读（仍要求登录，不匿名）；私有文件未识别主体继续 fail-closed。
            } else {
                // 其它主体（如签收凭证）按资源类型由对应模块处理；未识别主体 fail-closed 403。
                return Err(AppError::Forbidden);
            }
            Ok(())
        }
        .await;
        if let Err(error) = auth_result {
            if let Some(job_no) = export_job_no.as_deref() {
                if let Err(audit_error) = self
                    .append_export_download_audit(
                        &mut *tx,
                        session,
                        export_job_id,
                        job_no,
                        file_id,
                        false,
                    )
                    .await
                {
                    warn!(error = %audit_error, "导出下载失败审计写入失败");
                }
                if let Err(commit_error) = tx.commit().await {
                    warn!(error = %commit_error, "导出下载失败审计提交失败");
                }
            } else {
                let _ = tx.rollback().await;
            }
            return Err(error);
        }
        tx.commit().await?;
        // 鉴权事务已提交，再做磁盘 IO：读失败映射 404/500，不返回空字节。
        let bytes = match read_stored_file(&record.storage_key) {
            Ok(bytes) => bytes,
            Err(error) => {
                if let Some(job_no) = export_job_no.as_deref() {
                    if let Err(audit_error) = self
                        .record_export_download(session, export_job_id, job_no, file_id, false)
                        .await
                    {
                        warn!(error = %audit_error, "导出下载失败审计写入失败");
                    }
                }
                return Err(error);
            }
        };
        if let Some(job_no) = export_job_no.as_deref() {
            self.record_export_download(session, export_job_id, job_no, file_id, true)
                .await?;
        }
        Ok(FileDownload {
            file_id: record.file_id,
            mime: response_mime(&record.mime),
            bytes,
        })
    }

    /// 导出产物下载审计（`export.downloaded`）：成功与失败都留痕；只记任务号/文件 id/操作者/结果。
    #[allow(clippy::too_many_arguments)]
    async fn append_export_download_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        job_id: Option<i64>,
        job_no: &str,
        file_id: i64,
        success: bool,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok("export.downloaded", "export_job", job_id);
        entry.actor_user_id = Some(session.session.user_id);
        entry.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        entry.after_data = Some(json!({
            "job_no": job_no,
            "file_id": file_id,
            "result": if success { "ok" } else { "failed" },
        }));
        entry.result = if success {
            AuditResult::Ok
        } else {
            AuditResult::Failed
        };
        self.platform.append_audit(tx, &entry).await
    }

    async fn record_export_download(
        &self,
        session: &SessionView,
        job_id: Option<i64>,
        job_no: &str,
        file_id: i64,
        success: bool,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .append_export_download_audit(&mut *tx, session, job_id, job_no, file_id, success)
            .await;
        match result {
            Ok(()) => tx.commit().await,
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    async fn customer_user_id(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        customer_id: CustomerId,
        subject: &str,
    ) -> Result<i64, AppError> {
        let profile = self
            .customers
            .find_by_id(tx, customer_id)
            .await?
            .ok_or_else(|| AppError::InvoiceAttachmentRequired {
                details: vec![FieldError::new(
                    "file_id",
                    format!("{subject}所属客户不存在，无法校验附件归属"),
                )],
            })?;
        let identity = self
            .customers
            .identity_profile(tx, profile.identity_id)
            .await?
            .ok_or_else(|| AppError::InvoiceAttachmentRequired {
                details: vec![FieldError::new(
                    "file_id",
                    format!("{subject}所属客户账号不存在，无法校验附件归属"),
                )],
            })?;
        Ok(identity.user_id.get())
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
        ensure_finance_scope_with_order(
            session,
            "invoice.manage",
            record.warehouse_id.get(),
            record.customer_salesperson_id,
            record.order_salesperson_id,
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
        ensure_finance_scope_with_order(
            session,
            "invoice.manage",
            record.warehouse_id.get(),
            record.customer_salesperson_id,
            record.order_salesperson_id,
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

/// 员工下载拜访照片的范围判定：与 `sales.rs::record_scope` 同口径
/// （`salesperson_scope=self/assigned` 同时要求拜访业务员与客户当前归属均为本人；
/// `all` 不限业务员；`months_limit` 按打卡时间窗口）。
fn visit_photo_scope_ok(
    session: &SessionView,
    record: &FileAuthRecord,
    now: DateTime<Utc>,
) -> bool {
    let data = &session.group.data;
    if let Some(months) = data.months_limit {
        let limit = u32::try_from(months).unwrap_or(u32::MAX);
        let Some(earliest) = now.checked_sub_months(Months::new(limit)) else {
            return false;
        };
        match record.visit_checked_in_at {
            Some(checked_in_at) if checked_in_at >= earliest => {}
            _ => return false,
        }
    }
    match data.salesperson_scope {
        b2b_modules::SalespersonScope::All => true,
        b2b_modules::SalespersonScope::SelfOnly | b2b_modules::SalespersonScope::Assigned => {
            let viewer = Some(session.session.identity_id);
            record.visit_salesperson_id == viewer && record.visit_customer_salesperson_id == viewer
        }
    }
}

/// 会话是否具备任一文件下载相关权限（V2-B-08 下载鉴权的前置能力判定）。
fn has_any_file_permission(session: &SessionView) -> bool {
    [
        "invoice.manage",
        "after_sale.view",
        "after_sale.manage",
        "after_sale.receive",
        "export.execute",
    ]
    .into_iter()
    .any(|code| session.group.has_permission(code))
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

/// 发票申请状态闭集（B-05：`status` 参数必须下推过滤，非法值 422）。
fn normalize_application_status(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !matches!(trimmed, "submitted" | "accepted" | "rejected" | "issued") {
        return Err(AppError::Validation(vec![FieldError::new(
            "status",
            "status 只支持 submitted / accepted / rejected / issued",
        )]));
    }
    Ok(Some(trimmed.to_owned()))
}

/// 我的发票按订单筛选：空串忽略；超长/控制字符 422（参数化查询，不落 SQL 拼接）。
fn normalize_order_no(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
        return Err(AppError::Validation(vec![FieldError::new(
            "order_no",
            "order_no 最长 64 字符且不得包含控制字符",
        )]));
    }
    Ok(Some(trimmed.to_owned()))
}

fn normalize_page(page: i64, page_size: i64) -> (i64, i64) {
    b2b_core::pagination::normalize_page(page, page_size)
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

pub(crate) fn write_stored_file(storage_key: &str, bytes: &[u8]) -> Result<(), AppError> {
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

/// 上传幂等作用域（M4-09）。
const UPLOAD_IDEMPOTENCY_SCOPE: &str = "file.upload";

/// 上传收尾：提交成功才算成功；提交失败或业务失败都要清掉磁盘文件
/// （临时文件 + 已提升的最终文件），保证「已提交库行必有文件、无库行不留孤儿」。
pub(crate) async fn finalize_upload(
    tx: Box<dyn b2b_core::TransactionHandle>,
    root: Option<&std::path::Path>,
    storage_key: &str,
    temp_key: &str,
    result: Result<Value, AppError>,
) -> Result<Value, AppError> {
    match result {
        Ok(value) => {
            if let Err(err) = tx.commit().await {
                remove_stored_file_at(root, storage_key);
                remove_stored_file_at(root, temp_key);
                return Err(err);
            }
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "上传失败后回滚也失败");
            }
            remove_stored_file_at(root, temp_key);
            remove_stored_file_at(root, storage_key);
            Err(err)
        }
    }
}

/// P2-R1：把临时文件提升为最终存储键（提交前完成，保证已提交库行必有文件）。
pub(crate) fn promote_stored_file(temp_key: &str, storage_key: &str) -> Result<(), AppError> {
    let Some(dir) = std::env::var_os("FILE_STORAGE_DIR") else {
        return Err(AppError::Internal("文件存储目录未配置".to_owned()));
    };
    let root = std::path::Path::new(&dir);
    let target = root.join(storage_key);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| AppError::Internal(format!("创建存储目录失败：{:?}", err.kind())))?;
    }
    std::fs::rename(root.join(temp_key), &target)
        .map_err(|err| AppError::Internal(format!("附件落盘失败：{:?}", err.kind())))
}

/// P2-R1：失败路径清理磁盘文件（不存在不算错）。
pub(crate) fn remove_stored_file(storage_key: &str) {
    remove_stored_file_at(storage_root().as_deref(), storage_key);
}

/// 按给定根目录清理磁盘文件（不存在不算错）；根目录缺省时不做任何事。
fn remove_stored_file_at(root: Option<&std::path::Path>, storage_key: &str) {
    let Some(root) = root else {
        return;
    };
    remove_path(&root.join(storage_key));
}

fn remove_path(path: &std::path::Path) {
    if let Err(err) = std::fs::remove_file(path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            warn!(error = %err, path = %path.display(), "清理上传文件失败");
        }
    }
}

pub(crate) fn storage_root() -> Option<std::path::PathBuf> {
    std::env::var_os("FILE_STORAGE_DIR").map(std::path::PathBuf::from)
}

/// 磁盘路径 → 存储键（相对存储根、`/` 分隔）。
fn storage_key_of(root: &std::path::Path, path: &std::path::Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut key = String::new();
    for part in relative.components() {
        let text = part.as_os_str().to_str()?;
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(text);
    }
    Some(key)
}

/// P2-R2：客户与配送员自助上传（售后举证 / 签收凭证）；业务员与后台员工需 `file.upload`。
fn ensure_upload_permission(session: &SessionView) -> Result<(), AppError> {
    match session.session.identity_kind {
        IdentityKind::Customer | IdentityKind::Courier => Ok(()),
        IdentityKind::Salesperson | IdentityKind::Staff => {
            if session.group.has_permission("file.upload") {
                Ok(())
            } else {
                Err(AppError::Forbidden)
            }
        }
    }
}

/// B1（V2-B-08 安全评审）：附件认领前校验——私有、未占用、未被其它业务表引用，
/// 且上传人必须是当前操作者或该发票所属客户；任一不满足即拒绝，绝不覆盖既有归属。
fn ensure_claimable_file(
    file: &FileBasicRecord,
    subject: &str,
    operator_user_id: i64,
    customer_user_id: i64,
) -> Result<(), AppError> {
    if file.visibility != "private" {
        return Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new(
                "file_id",
                format!("{subject}附件必须是私有文件"),
            )],
        });
    }
    if file.owner_type.is_some() || file.owner_id.is_some() {
        return Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new(
                "file_id",
                "该附件已被其它单据占用，不得复用",
            )],
        });
    }
    if file.referenced_elsewhere {
        return Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new(
                "file_id",
                "该附件已被其它业务单据引用，不得认领为发票附件",
            )],
        });
    }
    match file.created_by {
        Some(created_by) if created_by == operator_user_id || created_by == customer_user_id => {
            Ok(())
        }
        _ => Err(AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new(
                "file_id",
                "附件必须由当前操作者或该发票所属客户上传",
            )],
        }),
    }
}

/// 声明类型与内容魔数必须一致（防内容嗅探伪造）。
pub(crate) fn magic_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "application/pdf" => bytes.starts_with(b"%PDF-"),
        "image/png" => bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        // ISO Base Media（MP4 / MOV）：第 4..8 字节为 ftyp 盒；MOV 也可能以 moov/wide/free 开头。
        "video/mp4" => iso_media_magic(bytes, b"ftyp"),
        "video/quicktime" => {
            iso_media_magic(bytes, b"ftyp")
                || iso_media_magic(bytes, b"moov")
                || iso_media_magic(bytes, b"wide")
                || iso_media_magic(bytes, b"free")
        }
        // WebM（Matroska 家族）EBML 头。
        "video/webm" | "video/x-matroska" => bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]),
        "video/3gpp" => iso_media_magic(bytes, b"ftyp"),
        "video/ogg" => bytes.starts_with(b"OggS"),
        "video/x-msvideo" => {
            bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"AVI "
        }
        // MPEG-PS / MPEG-1/2 视频起始码。
        "video/mpeg" => {
            bytes.starts_with(&[0x00, 0x00, 0x01, 0xBA])
                || bytes.starts_with(&[0x00, 0x00, 0x01, 0xB3])
        }
        _ => false,
    }
}

/// ISO Base Media 魔数：字节 4..8 为指定盒类型（MP4/MOV 常见 `ftyp` 等）。
fn iso_media_magic(bytes: &[u8], box_type: &[u8; 4]) -> bool {
    bytes.len() >= 8 && &bytes[4..8] == box_type
}

/// 下载响应类型只回白名单，其余降级为二进制流（配合 nosniff）。
fn response_mime(mime: &str) -> String {
    // M5-04：导出产物 CSV 直接返回文本类型（其余未知类型仍按二进制下载，防嗅探）。
    if mime == "text/csv" {
        return "text/csv; charset=utf-8".to_owned();
    }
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

#[cfg(test)]
mod upload_finalize_tests {
    //! 上传收尾的失败分支（P2-R1 补测）：提交失败与业务失败都必须清掉磁盘文件，
    //! 保证「已提交库行必有文件、无库行不留孤儿」。
    use super::*;
    use b2b_core::ports::BoxFuture;
    use std::any::Any;

    #[derive(Debug)]
    struct FakeTx {
        commit_fails: bool,
    }

    impl b2b_core::TransactionHandle for FakeTx {
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }

        fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
            Box::pin(async move {
                if self.commit_fails {
                    Err(AppError::Internal("提交失败".to_owned()))
                } else {
                    Ok(())
                }
            })
        }

        fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn seed_files(dir: &std::path::Path, temp_key: &str, storage_key: &str) {
        std::fs::create_dir_all(dir.join("upload/tmp")).expect("建临时目录");
        std::fs::create_dir_all(dir.join("upload/20261221")).expect("建最终目录");
        std::fs::write(dir.join(temp_key), b"tmp").expect("写临时文件");
        std::fs::write(dir.join(storage_key), b"final").expect("写最终文件");
    }

    #[tokio::test]
    async fn commit_failure_removes_temp_and_final_files() {
        let dir = std::env::temp_dir().join("b2b-upload-finalize-commit");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建根目录");
        let (temp_key, storage_key) = ("upload/tmp/a.tmp", "upload/20261221/a.pdf");
        seed_files(&dir, temp_key, storage_key);

        let tx: Box<dyn b2b_core::TransactionHandle> = Box::new(FakeTx { commit_fails: true });
        let err = finalize_upload(
            tx,
            Some(&dir),
            storage_key,
            temp_key,
            Ok(json!({ "id": 1 })),
        )
        .await
        .expect_err("提交失败必须报错");
        assert!(matches!(err, AppError::Internal(_)));
        assert!(!dir.join(temp_key).exists(), "临时文件必须清理");
        assert!(!dir.join(storage_key).exists(), "最终文件必须清理");
    }

    #[tokio::test]
    async fn business_failure_removes_temp_and_final_files() {
        let dir = std::env::temp_dir().join("b2b-upload-finalize-business");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建根目录");
        let (temp_key, storage_key) = ("upload/tmp/b.tmp", "upload/20261221/b.pdf");
        seed_files(&dir, temp_key, storage_key);

        let tx: Box<dyn b2b_core::TransactionHandle> = Box::new(FakeTx {
            commit_fails: false,
        });
        let err = finalize_upload(
            tx,
            Some(&dir),
            storage_key,
            temp_key,
            Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "file",
                "模拟 rename 失败后的业务错误",
            )])),
        )
        .await
        .expect_err("业务失败必须报错");
        assert!(matches!(err, AppError::Validation(_)));
        assert!(!dir.join(temp_key).exists(), "临时文件必须清理");
        assert!(!dir.join(storage_key).exists(), "最终文件必须清理");
    }

    #[tokio::test]
    async fn success_keeps_final_file() {
        let dir = std::env::temp_dir().join("b2b-upload-finalize-ok");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建根目录");
        let (temp_key, storage_key) = ("upload/tmp/c.tmp", "upload/20261221/c.pdf");
        seed_files(&dir, temp_key, storage_key);

        let tx: Box<dyn b2b_core::TransactionHandle> = Box::new(FakeTx {
            commit_fails: false,
        });
        let value = finalize_upload(
            tx,
            Some(&dir),
            storage_key,
            temp_key,
            Ok(json!({ "id": 7 })),
        )
        .await
        .expect("提交成功");
        assert_eq!(value["id"], 7);
        assert!(dir.join(storage_key).exists(), "提交成功后最终文件必须保留");
    }
}
