//! manual_stock_in 模块：手工入库单（B3/S13，无采购来源）。
//!
//! - 单据头 `manual_stock_in_orders` + 明细 `manual_stock_in_items` 的唯一写入口；
//! - 成本单价必填且 > 0（库层 CHECK + 接口 422）；金额一律 bigint 分；
//! - 成本字段（`total_cost_cent` / `unit_cost_cent` / `amount_cent`）在响应里按
//!   `cost_visible()` 双条件裁剪（缺一置 null），由调用方传入布尔值；
//! - 本模块不触碰库存表，库存过账经 `InventoryFacade`（R1/R2）。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

/// 单行基础单位数量上限（工程保守默认值，业务确认后可改常量）：
/// 1 亿基础单位；按 200 行估算单行金额 ≤ 1e16 分，留足 i64 安全余量。
pub const MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE: i64 = 100_000_000;
/// 单行成本单价上限（分/基础单位）：100 万元/基础单位。
pub const MAX_MANUAL_STOCK_IN_UNIT_COST_CENT: i64 = 100_000_000;
/// 单个「仓库 × SKU」库存数量上限（过账事务内保护）：1 万亿基础单位。
pub const MAX_STOCK_ON_HAND_PER_WAREHOUSE_SKU: i64 = 1_000_000_000_000;

/// 手工入库单号格式预检（`SG` + 8 位业务日 + 4~6 位序号；
/// `next_document_no` 最小宽度 4、上限 999999，故数字位为 12~14 位）。
/// 非法格式直接 404，不落 SQL（与 0026 闭集预检同基线）。
#[must_use]
pub fn is_valid_manual_stock_in_doc_no(doc_no: &str) -> bool {
    let Some(rest) = doc_no.strip_prefix("SG") else {
        return false;
    };
    (12..=14).contains(&rest.len()) && rest.bytes().all(|byte| byte.is_ascii_digit())
}

/// 手工入库明细记录（契约 `ManualStockInItem`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualStockInItemRecord {
    pub id: i64,
    pub order_id: i64,
    pub sku_unit_id: i64,
    pub sku_id: i64,
    pub sku_code: String,
    pub unit_name: String,
    pub qty_base: i64,
    /// 成本单价（分/基础单位，> 0）。
    pub unit_cost_cent: i64,
    /// 行成本金额（分）= qty_base × unit_cost_cent。
    pub amount_cent: i64,
}

/// 手工入库单记录（契约 `ManualStockIn`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualStockInOrderRecord {
    pub id: i64,
    pub doc_no: String,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub status: String,
    pub total_qty_base: i64,
    pub total_cost_cent: i64,
    pub remark: String,
    pub operator_id: Option<i64>,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i64,
    pub items: Vec<ManualStockInItemRecord>,
}

/// 新建手工入库单入参。
#[derive(Debug, Clone)]
pub struct NewManualStockInOrder<'a> {
    pub doc_no: &'a str,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub operator_id: Option<i64>,
    pub remark: &'a str,
    pub total_qty_base: i64,
    pub total_cost_cent: i64,
}

/// 新建手工入库明细入参。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewManualStockInItem {
    pub sku_unit_id: i64,
    pub qty_base: i64,
    pub unit_cost_cent: i64,
    pub amount_cent: i64,
}

/// 手工入库单列表过滤。
#[derive(Debug, Clone, Default)]
pub struct ManualStockInFilter {
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub page: i64,
    pub page_size: i64,
}

/// manual_stock_in 数据入口。
pub trait ManualStockInRepository: Send + Sync + std::fmt::Debug {
    fn insert_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order: &'a NewManualStockInOrder<'a>,
        _items: &'a [NewManualStockInItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("manual_stock_in::insert_order")) })
    }

    fn find_order_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _doc_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ManualStockInOrderRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "manual_stock_in::find_order_by_no",
            ))
        })
    }

    fn lock_order_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _doc_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ManualStockInOrderRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "manual_stock_in::lock_order_by_no",
            ))
        })
    }

    fn list_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ManualStockInFilter,
    ) -> BoxFuture<'a, Result<(Vec<ManualStockInOrderRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("manual_stock_in::list_orders")) })
    }

    fn mark_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: i64,
        _confirmed_by: i64,
        _confirmed_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("manual_stock_in::mark_confirmed")) })
    }
}

/// manual_stock_in 门面。
#[derive(Debug, Clone)]
pub struct ManualStockInFacade {
    repo: Arc<dyn ManualStockInRepository>,
}

impl ManualStockInFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn ManualStockInRepository>) -> Self {
        Self { repo }
    }

    pub async fn insert_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order: &NewManualStockInOrder<'_>,
        items: &[NewManualStockInItem],
    ) -> Result<i64, AppError> {
        self.repo.insert_order(tx, order, items).await
    }

    pub async fn find_order_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        doc_no: &str,
    ) -> Result<Option<ManualStockInOrderRecord>, AppError> {
        self.repo.find_order_by_no(tx, doc_no).await
    }

    pub async fn lock_order_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        doc_no: &str,
    ) -> Result<Option<ManualStockInOrderRecord>, AppError> {
        self.repo.lock_order_by_no(tx, doc_no).await
    }

    pub async fn list_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ManualStockInFilter,
    ) -> Result<(Vec<ManualStockInOrderRecord>, i64), AppError> {
        self.repo.list_orders(tx, filter).await
    }

    pub async fn mark_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: i64,
        confirmed_by: i64,
        confirmed_at: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_confirmed(tx, order_id, confirmed_by, confirmed_at)
            .await
    }
}

/// 手工入库明细响应（契约 `ManualStockInItem`；成本字段按 `cost_visible` 双条件裁剪）。
#[must_use]
pub fn manual_stock_in_item_json(item: &ManualStockInItemRecord, cost_visible: bool) -> Value {
    json!({
        "id": item.id,
        "sku_unit_id": item.sku_unit_id,
        "sku_id": item.sku_id,
        "sku_code": item.sku_code,
        "unit_name": item.unit_name,
        "qty_base": item.qty_base,
        "unit_cost_cent": if cost_visible { Some(item.unit_cost_cent) } else { None },
        "amount_cent": if cost_visible { Some(item.amount_cent) } else { None },
    })
}

/// 手工入库单响应（契约 `ManualStockIn`；成本字段按 `cost_visible` 双条件裁剪）。
#[must_use]
pub fn manual_stock_in_json(record: &ManualStockInOrderRecord, cost_visible: bool) -> Value {
    json!({
        "id": record.id,
        "doc_no": record.doc_no,
        "warehouse_id": record.warehouse_id,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "total_qty_base": record.total_qty_base,
        "total_cost_cent": if cost_visible { Some(record.total_cost_cent) } else { None },
        "remark": record.remark,
        "operator_id": record.operator_id,
        "confirmed_by": record.confirmed_by,
        "confirmed_at": record.confirmed_at,
        "created_at": record.created_at,
        "updated_at": record.updated_at,
        "version": record.version,
        "items": record
            .items
            .iter()
            .map(|item| manual_stock_in_item_json(item, cost_visible))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ManualStockInOrderRecord {
        ManualStockInOrderRecord {
            id: 1,
            doc_no: "SG202612250001".to_owned(),
            warehouse_id: 2,
            business_date: NaiveDate::from_ymd_opt(2026, 12, 25).expect("日期"),
            status: "draft".to_owned(),
            total_qty_base: 12,
            total_cost_cent: 3600,
            remark: "手工入库".to_owned(),
            operator_id: Some(3),
            confirmed_by: None,
            confirmed_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            version: 1,
            items: vec![ManualStockInItemRecord {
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
    fn cost_fields_are_hidden_unless_cost_visible() {
        let record = sample();
        let hidden = manual_stock_in_json(&record, false);
        assert!(hidden["total_cost_cent"].is_null());
        assert!(hidden["items"][0]["unit_cost_cent"].is_null());
        assert!(hidden["items"][0]["amount_cent"].is_null());
        assert_eq!(hidden["total_qty_base"], 12);
        assert_eq!(hidden["items"][0]["qty_base"], 12);

        let visible = manual_stock_in_json(&record, true);
        assert_eq!(visible["total_cost_cent"], 3600);
        assert_eq!(visible["items"][0]["unit_cost_cent"], 300);
        assert_eq!(visible["items"][0]["amount_cent"], 3600);
    }
}
