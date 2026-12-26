//! 送货单用例（M3-03）：建单 / 版本历史 / 打印视图 / 有效变更升版次。
//!
//! 规则（M3 §3.2 / §6.2 M3-03）：
//! - 首次建单取 `SH` 单号（`PlatformFacade::next_document_no`），第 1 版即 `active`；
//! - 版本快照在**建单时定格**：收货信息、明细、金额、每联页数；之后改价/改址不影响已建版本；
//! - 有效变更（`reissue`）走「旧版 `void` + `version_no+1`」，单号不变；
//! - 打印视图只从快照取字段：成本、等级、提成、配送工资、内部备注在快照里就没有（R12）。
//!
//! 锁序（AGENTS.md R3，已登记）：订单（`FOR UPDATE`）→ 送货单 → 版本。
//! 并发建单先在订单行上排队，后到者读到已存在的有效版本直接返回（U71 并发变体）。
//!
//! 幂等（R7）：`note.ensure` / `note.reissue` 请求级幂等键按操作者隔离；
//! 单据级兜底是 `delivery_notes.order_id` 唯一与 `ux_note_version_active`。
//!
//! 本层不出现表名与 SQL（R1/R2）：读写全部经 `TradeFacade` 与 `DocumentFacade`。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    DeliveryNoteLine, DeliveryNoteRecord, DeliveryNoteSnapshot, DeliveryNoteVersionRecord,
    DocumentFacade, IdempotencyOutcome, NewDeliveryNote, OrderDetailView, PlatformFacade,
    PrintContext, SessionView, TradeFacade, page_total_for,
};
use serde_json::{Value, json};
use tracing::warn;

use crate::order::{ensure_print_permission, ensure_staff_scope};

/// 幂等作用域（与契约 `note.ensure` 一致）。
pub const ENSURE_NOTE_SCOPE: &str = "note.ensure";
/// 幂等作用域（与契约 `note.reissue` 一致）。
pub const REISSUE_NOTE_SCOPE: &str = "note.reissue";
/// 送货单前缀（PRD §2.3）。
pub const DELIVERY_NOTE_PREFIX: &str = "SH";

/// 建单请求（`POST /orders/{order_no}/delivery-note`）。
#[derive(Debug, Clone)]
pub struct EnsureDeliveryNoteRequest {
    pub order_no: String,
    pub idempotency_key: String,
}

/// 升版次请求（`POST /delivery-notes/{note_no}/reissue`）。
#[derive(Debug, Clone)]
pub struct ReissueDeliveryNoteRequest {
    pub note_no: String,
    pub reason: String,
    /// 触发重建的字段名（如 `receiver_address`），只进幂等摘要与作废原因，不解释语义。
    pub changes: Vec<String>,
    pub idempotency_key: String,
}

/// 用例结果：`created` 决定 201/200，`replayed` 表示同键重放。
#[derive(Debug, Clone)]
pub struct DeliveryNoteResult {
    pub replayed: bool,
    pub created: bool,
    pub response: Value,
}

/// 送货单用例。
#[derive(Clone)]
pub struct DeliveryNoteWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    documents: Arc<DocumentFacade>,
}

impl DeliveryNoteWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        documents: Arc<DocumentFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            documents,
        }
    }

    /// 建单或取当前有效版本（U71）。
    pub async fn ensure(
        &self,
        session: Option<&SessionView>,
        request: &EnsureDeliveryNoteRequest,
    ) -> Result<DeliveryNoteResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_ensure(request)?;
        // 评审 D：先判 `print.execute`，再开事务取资源（未授权不占订单行锁）。
        ensure_print_permission(session)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            let hash = quote_version_hash(&json!({"order_no": request.order_no}));
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    ENSURE_NOTE_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(DeliveryNoteResult {
                        replayed: true,
                        created: false,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序（R3）：订单 → 送货单 → 版本；并发建单在此串行化。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;

            // 授权：`print.execute` + 仓库/归属/时间四维范围（R12）。
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            // 已有有效版本：直接返回，不重复建单也不升版次（契约 POST 200）。
            if let Some(record) = self
                .documents
                .find_note_by_order(&mut *tx, &request.order_no)
                .await?
            {
                if record.current_version_no.is_none() {
                    return Err(AppError::note_version_void());
                }
                let response = note_json(&record);
                self.platform
                    .save_idempotent_response(
                        &mut *tx,
                        actor,
                        ENSURE_NOTE_SCOPE,
                        &request.idempotency_key,
                        200,
                        &response,
                    )
                    .await?;
                return Ok(DeliveryNoteResult {
                    replayed: false,
                    created: false,
                    response,
                });
            }

            // 首次建单只允许待打印（未进入打印轴之前的订单没有纸单可打）。
            if order.status != "pending_print" {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }

            let detail = self
                .trade
                .find_order_detail(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let context = self
                .documents
                .print_context(&mut *tx, order.warehouse_id)
                .await?;
            let snapshot = build_snapshot(&detail, &context);
            let note_no = self
                .platform
                .next_document_no(&mut *tx, DELIVERY_NOTE_PREFIX, business_date)
                .await?;
            let (record, created) = self
                .documents
                .ensure_note(
                    &mut *tx,
                    &NewDeliveryNote {
                        order_id: order.order_id,
                        order_no: order.order_no.clone(),
                        note_no,
                        snapshot,
                    },
                )
                .await?;
            let response = note_json(&record);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    ENSURE_NOTE_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;

            Ok(DeliveryNoteResult {
                replayed: false,
                created,
                response,
            })
        }
        .await;

        finish(tx, result).await
    }

    /// 打印视图（三联数据）；只返回当前 `active` 版，字段全部来自快照。
    ///
    /// `page` 为空取第 1 页；分页按快照的 `lines_per_page` 切分，返回该页明细，
    /// 续页带固定提示「续页，不单独收款」（评审 F：`page_no` 不再恒为 1）。
    pub async fn print_view(
        &self,
        session: Option<&SessionView>,
        order_no: &str,
        page: Option<i32>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_print_permission(session)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let order = self
                .trade
                .find_order_detail(&mut *tx, order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            let note = self
                .documents
                .find_note_by_order(&mut *tx, order_no)
                .await?
                .ok_or_else(AppError::note_version_void)?;
            let version = note
                .active_version()
                .ok_or_else(AppError::note_version_void)?;
            print_view_json(&note, version, page.unwrap_or(1))
        }
        .await;

        match result {
            Ok(view) => {
                tx.commit().await?;
                Ok(view)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "打印视图失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 版本历史（含作废版，供 C16 追溯）。
    pub async fn history(
        &self,
        session: Option<&SessionView>,
        note_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_print_permission(session)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let note = self
                .documents
                .find_note(&mut *tx, note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .find_order_detail(&mut *tx, &note.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;
            Ok(note_json(&note))
        }
        .await;

        match result {
            Ok(view) => {
                tx.commit().await?;
                Ok(view)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "送货单历史失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 有效变更：旧版 `void` + 升版次（U89）。
    pub async fn reissue(
        &self,
        session: Option<&SessionView>,
        request: &ReissueDeliveryNoteRequest,
    ) -> Result<DeliveryNoteResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_reissue(request)?;
        ensure_print_permission(session)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            let hash = quote_version_hash(&json!({
                "note_no": request.note_no,
                "reason": request.reason,
                "changes": request.changes,
            }));
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    REISSUE_NOTE_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(DeliveryNoteResult {
                        replayed: true,
                        created: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 先读单号拿订单号，再按 R3 顺序先锁订单、后动版本。
            let existing = self
                .documents
                .find_note(&mut *tx, &request.note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &existing.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            // 订单已取消/关闭/完成：纸单不再有效，只能查历史。
            if matches!(order.status.as_str(), "cancelled" | "closed" | "completed") {
                return Err(AppError::note_version_void());
            }
            if existing.status != "active" || existing.current_version_no.is_none() {
                return Err(AppError::note_version_void());
            }

            let detail = self
                .trade
                .find_order_detail(&mut *tx, &existing.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let context = self
                .documents
                .print_context(&mut *tx, order.warehouse_id)
                .await?;
            let snapshot = build_snapshot(&detail, &context);
            let record = self
                .documents
                .reissue(
                    &mut *tx,
                    &request.note_no,
                    &request.reason,
                    &snapshot,
                    snapshot.page_total,
                )
                .await?;

            let response = note_json(&record);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    REISSUE_NOTE_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(DeliveryNoteResult {
                replayed: false,
                created: true,
                response,
            })
        }
        .await;

        finish(tx, result).await
    }
}

/// 统一的提交/回滚收尾。
async fn finish(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<DeliveryNoteResult, AppError>,
) -> Result<DeliveryNoteResult, AppError> {
    match result {
        Ok(outcome) => {
            tx.commit().await?;
            Ok(outcome)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "送货单用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 从订单详情 + 打印上下文组装版本快照（白名单字段，见 `DeliveryNoteSnapshot`）。
pub(crate) fn build_snapshot(
    detail: &OrderDetailView,
    context: &PrintContext,
) -> DeliveryNoteSnapshot {
    let lines: Vec<DeliveryNoteLine> = detail
        .items
        .iter()
        .map(|item| DeliveryNoteLine {
            product_name: item.product_name.clone(),
            spec_text: item.spec_text.clone(),
            packing_text: packing_text(item.factor_to_base, &item.base_unit, &item.unit_name),
            unit_name: item.unit_name.clone(),
            qty: item.qty,
            unit_price_cent: item.unit_price_cent,
            line_amount_cent: item.line_amount_cent,
        })
        .collect();
    let page_total = page_total_for(lines.len(), context.lines_per_page);
    // 本次应收：COD 为应付减已付（不低于 0）；在线/零元不向客户收钱（M3 §3.4）。
    let receivable_cent = if detail.payment_method == "cod" {
        (detail.payable_cent - detail.paid_cent).max(0)
    } else {
        0
    };

    DeliveryNoteSnapshot {
        shop_name: context.shop_name.clone(),
        shop_phone: context.shop_phone.clone(),
        warehouse_name: context.warehouse_name.clone(),
        customer_company: detail.company_name.clone(),
        receiver_name: detail.receiver.name.clone(),
        receiver_phone: detail.receiver.phone.clone(),
        receiver_address: detail.receiver.address.clone(),
        payment_method: detail.payment_method.clone(),
        goods_amount_cent: detail.goods_amount_cent,
        discount_cent: detail.discount_cent,
        payable_cent: detail.payable_cent,
        paid_cent: detail.paid_cent,
        receivable_cent,
        lines_per_page: context.lines_per_page,
        page_total,
        lines,
    }
}

/// 包装说明：「12瓶/箱」；拆零（基础单位 = 销售单位）或未知时留空。
pub(crate) fn packing_text(factor_to_base: i64, base_unit: &str, unit_name: &str) -> String {
    if factor_to_base <= 1 || base_unit.is_empty() || base_unit == unit_name {
        String::new()
    } else {
        format!("{factor_to_base}{base_unit}/{unit_name}")
    }
}

/// 送货单 JSON（契约 `DeliveryNote`）。
fn note_json(note: &DeliveryNoteRecord) -> Value {
    json!({
        "note_no": note.note_no,
        "order_no": note.order_no,
        "outbound_no": note.outbound_no,
        "status": note.status,
        "current_version_no": note.current_version_no,
        "versions": note.versions.iter().map(|version| json!({
            "version_no": version.version_no,
            "status": version.status,
            "page_total": version.page_total,
            "print_count": version.print_count,
            "void_reason": version.void_reason,
            "created_at": version.created_at,
        })).collect::<Vec<_>>(),
    })
}

/// 打印视图 JSON（契约 `PrintView`）：快照字段平铺 + 联次/页码/出纸事实。
///
/// `page` 是**按页展开**的页码（1 起），`lines` 只返回该页明细；续页带固定提示。
/// 整单金额/应收（`goods_amount_cent` / `discount_cent` / `payable_cent` /
/// `paid_cent` / `receivable_cent`）只在末页出现，非末页按契约省略。
/// 页码越界按 422 拒绝（`details[field=page]`），不返回空页冒充有效页。
fn print_view_json(
    note: &DeliveryNoteRecord,
    version: &DeliveryNoteVersionRecord,
    page: i32,
) -> Result<Value, AppError> {
    let page_total = version.page_total.max(1);
    if page < 1 || page > page_total {
        return Err(AppError::Validation(vec![FieldError::new(
            "page",
            format!("页码超出范围：本版共 {page_total} 页"),
        )]));
    }

    let mut view = version.snapshot.as_object().cloned().unwrap_or_default();
    // 快照里的 `lines` 是整版明细；视图按页切片后再放回，前端不再自己分段。
    let all_lines = view
        .get("lines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let lines_per_page = view
        .get("lines_per_page")
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(1)
        .max(1);
    let start = usize::try_from((page - 1) * lines_per_page).unwrap_or(usize::MAX);
    let end = usize::try_from(page * lines_per_page)
        .unwrap_or(usize::MAX)
        .min(all_lines.len());
    let page_lines: Vec<Value> = if start >= all_lines.len() {
        Vec::new()
    } else {
        all_lines[start..end].to_vec()
    };

    view.insert("note_no".to_owned(), json!(note.note_no));
    view.insert("order_no".to_owned(), json!(note.order_no));
    view.insert("outbound_no".to_owned(), json!(note.outbound_no));
    view.insert("version_no".to_owned(), json!(version.version_no));
    view.insert(
        "copies".to_owned(),
        json!([
            {"copy_kind": "finance", "label": "财务联"},
            {"copy_kind": "returned", "label": "回单联"},
            {"copy_kind": "customer", "label": "客户联"},
        ]),
    );
    view.insert("page_no".to_owned(), json!(page));
    view.insert("page_total".to_owned(), json!(page_total));
    view.insert("lines_per_page".to_owned(), json!(lines_per_page));
    view.insert("lines".to_owned(), Value::Array(page_lines));
    view.insert("printed".to_owned(), json!(version.print_count > 0));
    view.insert("printed_at".to_owned(), json!(version.printed_at));
    // 续页固定「续页，不单独收款」；第 1 页不提示。
    view.insert(
        "continuation_note".to_owned(),
        if page > 1 {
            json!("续页，不单独收款")
        } else {
            Value::Null
        },
    );
    // 契约：整单金额/应收只在末页展示，续页不重复打印金额（避免每页都像要收款）。
    if page < page_total {
        for key in [
            "goods_amount_cent",
            "discount_cent",
            "payable_cent",
            "paid_cent",
            "receivable_cent",
        ] {
            view.remove(key);
        }
    }
    Ok(Value::Object(view))
}

fn validate_ensure(request: &EnsureDeliveryNoteRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.order_no.trim().is_empty() {
        errors.push(FieldError::new("order_no", "订单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "建单必须携带幂等键"));
    }
    finish_validation(errors)
}

fn validate_reissue(request: &ReissueDeliveryNoteRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.note_no.trim().is_empty() {
        errors.push(FieldError::new("note_no", "送货单号不能为空"));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "重建原因不能为空"));
    }
    if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "重建原因不得超过 200 字"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "升版次必须携带幂等键"));
    }
    finish_validation(errors)
}

fn finish_validation(errors: Vec<FieldError>) -> Result<(), AppError> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn packing_text_uses_factor_and_units() {
        assert_eq!(packing_text(12, "瓶", "箱"), "12瓶/箱");
        assert_eq!(packing_text(1, "瓶", "瓶"), "");
        assert_eq!(packing_text(6, "瓶", "箱"), "6瓶/箱");
        assert_eq!(packing_text(0, "瓶", "箱"), "");
        assert_eq!(packing_text(12, "", "箱"), "");
    }

    fn sample_note() -> (DeliveryNoteRecord, DeliveryNoteVersionRecord) {
        let version = DeliveryNoteVersionRecord {
            version_id: 1,
            version_no: 1,
            status: "active".to_owned(),
            page_total: 2,
            print_count: 0,
            void_reason: None,
            created_at: Utc::now(),
            printed_at: None,
            snapshot: json!({
                "lines_per_page": 2,
                "page_total": 2,
                "payable_cent": 100,
                "lines": [
                    {"product_name": "A"},
                    {"product_name": "B"},
                    {"product_name": "C"},
                ],
            }),
        };
        let note = DeliveryNoteRecord {
            note_no: "SH0001".to_owned(),
            order_no: "XS0001".to_owned(),
            outbound_no: None,
            status: "active".to_owned(),
            current_version_no: Some(1),
            versions: vec![version.clone()],
        };
        (note, version)
    }

    #[test]
    fn print_view_expands_pages_with_correct_page_no() {
        let (note, version) = sample_note();

        let page1 = print_view_json(&note, &version, 1).expect("第 1 页必须可展开");
        assert_eq!(page1["page_no"], 1, "第 1 页页码必须是 1");
        assert_eq!(page1["page_total"], 2);
        assert_eq!(page1["lines"].as_array().map(Vec::len), Some(2));
        assert_eq!(page1["lines"][0]["product_name"], "A");
        assert!(page1["continuation_note"].is_null(), "首页不带续页提示");
        assert!(
            page1["payable_cent"].is_null(),
            "非末页不展示整单金额（契约：整单应收只在末页）"
        );

        let page2 = print_view_json(&note, &version, 2).expect("第 2 页必须可展开");
        assert_eq!(page2["page_no"], 2, "评审 F：page_no 不能恒为 1");
        assert_eq!(page2["lines"].as_array().map(Vec::len), Some(1));
        assert_eq!(page2["lines"][0]["product_name"], "C");
        assert_eq!(page2["continuation_note"], "续页，不单独收款");
        assert_eq!(page2["payable_cent"], 100, "整单应收只在末页展示");

        let overflow = print_view_json(&note, &version, 3).expect_err("越界页码必须 422");
        assert_eq!(overflow.http_status(), 422);
        assert_eq!(
            overflow.field_errors().unwrap()[0].field,
            "page",
            "越界页码走 details[field=page]"
        );
    }
}
