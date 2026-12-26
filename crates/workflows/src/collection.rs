//! 代收交款用例（M3-10，§8.3.3 / U82 / U98 / U118 / U123）。
//!
//! - 后台财务按任务号登记交款：金额累加且 ≤ 应收，全额置 `cleared`，否则 `partial`；
//!   累计超应收 422 `COLLECTION_EXCEEDS_RECEIVABLE`（`details[field=amount_cent]` 含应收与已确认）；
//! - 交款确认**必须**走 `UnitOfWork::begin_funds()`（D-M3-06），资金事务统一在 `funds.rs` 开；
//! - 幂等：`collection.confirm` 摘要 `task_no + amount_cent + voucher_file_id`，同键重放不重复累加；
//! - 三轴隔离：不写 `orders`、不新增 `payments` / 状态流水（U123）。
//!
//! 锁序（AGENTS.md R3）：代收行（`FOR UPDATE`）→ 配送任务（读）→ 审计（INSERT）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, IdentityId, ShopTimeZone};
use b2b_modules::{
    CashCollectionFilter, CashCollectionRecord, CashLedgerFacade, FinanceLiteFacade, IdentityKind,
    PlatformFacade, SessionView,
};
use chrono::{DateTime, Months, NaiveDate, Utc};
use serde_json::{Value, json};

use crate::funds::{CollectionDeps, confirm_collection};

/// 代收交款幂等作用域（与契约一致）。
pub const COLLECTION_CONFIRM_SCOPE: &str = "collection.confirm";

/// 登记交款请求（`POST /cash-collections/{task_no}/confirm`）。
#[derive(Debug, Clone)]
pub struct ConfirmCollectionRequest {
    pub task_no: String,
    pub amount_cent: i64,
    pub voucher_file_id: Option<i64>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 代收交款列表请求（`GET /admin/cash-collections`）。
#[derive(Debug, Clone)]
pub struct ListCashCollectionsRequest {
    pub courier_id: Option<i64>,
    pub status: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 代收交款用例。
#[derive(Clone)]
pub struct CollectionWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    finance: Arc<FinanceLiteFacade>,
    platform: Arc<PlatformFacade>,
    /// M4-09 G3：交款确认同事务追加台账。
    ledger: Arc<CashLedgerFacade>,
}

impl CollectionWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        finance: Arc<FinanceLiteFacade>,
        platform: Arc<PlatformFacade>,
        ledger: Arc<CashLedgerFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            finance,
            platform,
            ledger,
        }
    }

    /// 登记代收交款（财务确认）。
    pub async fn confirm(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmCollectionRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_confirm(request)?;
        ensure_finance_permission(session, "collection.confirm")?;
        let now = self.clock.now();
        let (_, response) = confirm_collection(
            self.uow.as_ref(),
            CollectionDeps {
                finance: self.finance.as_ref(),
                platform: self.platform.as_ref(),
                ledger: self.ledger.as_ref(),
                shop_tz: self.shop_tz,
            },
            session,
            &request.task_no,
            request.amount_cent,
            request.voucher_file_id,
            &request.idempotency_key,
            now,
            request.request_id.as_deref(),
        )
        .await?;
        Ok(response)
    }

    /// 代收交款列表（含筛选范围内待上交合计）。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &ListCashCollectionsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "collection.confirm")?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        if let Some(status) = &request.status {
            if !matches!(status.as_str(), "pending" | "partial" | "cleared") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "交款状态只能是 pending / partial / cleared",
                )]));
            }
        }
        let from = parse_date(request.from.as_deref(), "from")?;
        let to = parse_date(request.to.as_deref(), "to")?;
        if let (Some(from), Some(to)) = (from, to) {
            if from > to {
                return Err(AppError::Validation(vec![FieldError::new(
                    "to",
                    "结束日期不能早于开始日期",
                )]));
            }
        }
        // 日期筛选按店铺时区业务日换算成 UTC 半开区间 [from_start, to_next_start)，
        // 不依赖数据库会话时区（评审 P2 #4）。
        let signed_from = match from {
            Some(date) => Some(self.shop_tz.business_day_start_utc(date).ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("from", "开始日期无法换算为业务日")])
            })?),
            None => None,
        };
        let signed_to_exclusive = match to {
            Some(date) => {
                let next = date.succ_opt().ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("to", "结束日期无法换算为业务日")])
                })?;
                Some(self.shop_tz.business_day_start_utc(next).ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("to", "结束日期无法换算为业务日")])
                })?)
            }
            None => None,
        };

        // 财务四维数据范围：仓库 / 客户归属 / 时间；空仓库集合 fail-closed 返回空页。
        let scope = finance_scope_of(session, self.clock.now())?;
        if scope.empty_warehouses {
            return Ok(json!({
                "items": [],
                "outstanding_total_cent": 0,
                "meta": { "page": page, "page_size": page_size, "total": 0 },
            }));
        }
        let filter = CashCollectionFilter {
            courier_id: request.courier_id,
            status: request.status.clone(),
            signed_from,
            signed_to_exclusive,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_signed_after: scope.months_after,
            page,
            page_size,
        };

        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total, outstanding_total_cent) =
                self.finance.list_collections(&mut *tx, &filter).await?;
            Ok(json!({
                "items": items.iter().map(collection_summary_json).collect::<Vec<_>>(),
                "outstanding_total_cent": outstanding_total_cent,
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        match result {
            Ok(body) => {
                tx.commit().await?;
                Ok(body)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "代收列表失败后回滚也失败");
                }
                Err(err)
            }
        }
    }
}

/// 财务权限判定：必须是非客户身份且持有指定授权项。
pub(crate) fn ensure_finance_permission(
    session: &SessionView,
    permission: &str,
) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 财务列表的四维数据范围（仓库 / 客户归属 / 近 N 月）。
pub(crate) struct FinanceListScope {
    pub warehouse_ids: Option<Vec<i64>>,
    pub owner_salesperson: Option<i64>,
    /// `salesperson_scope=self/assigned` 时同时约束订单快照 `orders.salesperson_id`。
    pub order_salesperson: Option<i64>,
    pub months_after: Option<DateTime<Utc>>,
    pub empty_warehouses: bool,
}

/// 从会话取财务列表范围（调用方已判授权项）。
pub(crate) fn finance_scope_of(
    session: &SessionView,
    now: DateTime<Utc>,
) -> Result<FinanceListScope, AppError> {
    let data = &session.group.data;
    let warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
    let empty_warehouses = warehouse_ids.as_ref().is_some_and(Vec::is_empty);
    let months_after = match data.months_limit {
        Some(months) => {
            let limit = u32::try_from(months).unwrap_or(u32::MAX);
            now.checked_sub_months(Months::new(limit))
        }
        None => None,
    };
    // 与订单/详情单条判定同口径（V2-B-08 安全评审 B2）：
    // `salesperson_scope=self/assigned` 同时约束客户当前归属与订单快照，
    // 即使 `customer_scope=all` 也不得跨业务员读取他人客户/订单。
    let salesperson_limited = !matches!(data.salesperson_scope, b2b_modules::SalespersonScope::All);
    let owner_salesperson =
        if salesperson_limited || matches!(data.customer_scope, b2b_modules::CustomerScope::Own) {
            Some(session.session.identity_id.get())
        } else {
            data.customer_owner_filter(session.session.identity_id)
                .map(IdentityId::get)
        };
    let order_salesperson = if salesperson_limited {
        Some(session.session.identity_id.get())
    } else {
        None
    };
    Ok(FinanceListScope {
        warehouse_ids,
        owner_salesperson,
        order_salesperson,
        months_after,
        empty_warehouses,
    })
}

/// 财务单条对象的四维范围判定：
/// 授权项 + 仓库（空集合 fail-closed 403）+ 客户归属（`customer_scope`）+
/// 业务员范围（`salesperson_scope` 同时约束客户当前归属与订单快照 `o.salesperson_id`，
/// NULL 快照 fail-closed）+ 时间。
#[allow(clippy::too_many_arguments)]
pub(crate) fn ensure_finance_scope_with_order(
    session: &SessionView,
    permission: &str,
    warehouse_id: i64,
    customer_salesperson_id: Option<IdentityId>,
    order_salesperson_id: Option<IdentityId>,
    event_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    let data = &session.group.data;
    if let Some(ids) = data.visible_warehouses() {
        if ids.is_empty() || !ids.contains(&warehouse_id) {
            return Err(AppError::Forbidden);
        }
    }
    let viewer = Some(session.session.identity_id);
    if data.customer_scope == b2b_modules::CustomerScope::Own && customer_salesperson_id != viewer {
        return Err(AppError::Forbidden);
    }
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
        let Some(at) = event_at else {
            return Err(AppError::Forbidden);
        };
        if at < earliest {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

/// 交款确认响应（契约 `CashCollection`）。
#[must_use]
pub fn collection_json(record: &CashCollectionRecord) -> Value {
    json!({
        "task_no": record.task_no,
        "receivable_cent": record.receivable_cent,
        "confirmed_cent": record.confirmed_cent,
        "status": record.status,
    })
}

/// 列表行（契约 `CashCollectionSummary`）。
#[must_use]
pub fn collection_summary_json(record: &CashCollectionRecord) -> Value {
    json!({
        "task_no": record.task_no,
        "order_no": record.order_no,
        "courier_name": record.courier_name.as_deref(),
        "signed_at": record.signed_at,
        "receivable_cent": record.receivable_cent,
        "confirmed_cent": record.confirmed_cent,
        "outstanding_cent": record.outstanding_cent(),
        "status": record.status,
    })
}

fn validate_confirm(request: &ConfirmCollectionRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.task_no.trim().is_empty() {
        errors.push(FieldError::new("task_no", "任务号不能为空"));
    }
    if request.amount_cent < 1 {
        errors.push(FieldError::new("amount_cent", "交款金额必须大于 0"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "登记交款必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

pub(crate) fn normalize_page(page: i64, page_size: i64) -> (i64, i64) {
    b2b_core::pagination::normalize_page(page, page_size)
}

pub(crate) fn parse_date(value: Option<&str>, field: &str) -> Result<Option<NaiveDate>, AppError> {
    let Some(text) = value.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| {
            AppError::Validation(vec![FieldError::new(field, "日期格式必须为 YYYY-MM-DD")])
        })
}
