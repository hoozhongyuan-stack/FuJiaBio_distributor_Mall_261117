//! inventory 模块：库存余额、预留、出库扣减、成本与流水（唯一写入主权）。
//!
//! 约束（`design/state-machines.md` §7）：
//! - 热行走条件更新 `WHERE on_hand - reserved >= $qty`，0 行即失败，禁止「先查后写」；
//! - 释放锁定必须走统一释放流程，禁止直接改库存数量；
//! - `stock_movements` 只追加（运行账号无 UPDATE/DELETE 权限），`(kind, ref_type, ref_id)` 唯一兜底重复回补。
//!
//! 库存表只允许本模块经 [`ReservationRepository`] 写入；HTTP 层与 workflow 不得出现表名与 SQL。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, OrderId, Quantity, SkuId, TransactionHandle, WarehouseId};

/// 一条预留行。
#[derive(Debug, Clone)]
pub struct ReservationLine {
    pub sku_id: SkuId,
    pub qty: Quantity,
}

/// 期初库存导入的一行（金额为整行成本，单位：分）。
///
/// 期初只允许 `kind = 'opening'` 流水，并按导入行幂等（C29 / U39）：
/// 同一 `import_row_id` 重复提交不会二次增加库存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningStockLine {
    pub import_row_id: i64,
    pub warehouse_id: WarehouseId,
    pub sku_id: SkuId,
    /// 基础单位数量 = 导入数量 × 换算倍数（由调用方算好，库存层不再折算）。
    pub qty_base: i64,
    /// 整行成本（分）：库存金额与流水金额必须以它为准，保证「库存金额等于导入金额」。
    pub amount_cent: i64,
    pub batch_no: String,
}

/// 库存余额查询结果（只读，供导入后核对）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockBalanceView {
    pub warehouse_id: WarehouseId,
    pub warehouse_name: String,
    pub sku_id: SkuId,
    pub on_hand: i64,
    pub reserved: i64,
    /// `cost_value numeric(28,8)` 元换算为分后的四舍五入值。
    pub cost_value_cent: i64,
}

/// 库存流水查询结果（只读）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockMovementView {
    pub movement_id: i64,
    /// 发生仓库：受限范围的报表按它过滤，不能返回范围外的流水。
    pub warehouse_id: WarehouseId,
    pub kind: String,
    pub qty_delta: i64,
    pub amount_cent: i64,
    pub ref_type: Option<String>,
    pub ref_no: Option<String>,
}

/// 预留仓库端口（库存写入主权的唯一出口）。
pub trait ReservationRepository: Send + Sync + std::fmt::Debug {
    /// 整单锁定；任一行不足则整单失败（`STOCK_INSUFFICIENT`）。
    fn reserve<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 释放该订单的全部 active 预留（取消/关单/换仓转出）。
    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 锁定转消耗：扣减 `on_hand` 并追加 `consume` 流水。
    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// inventory 门面。HTTP 层与交易层都只能通过它改库存。
#[derive(Debug, Clone)]
pub struct InventoryFacade {
    reservations: Arc<dyn ReservationRepository>,
    opening: Arc<dyn OpeningStockRepository>,
}

impl InventoryFacade {
    #[must_use]
    pub fn new(
        reservations: Arc<dyn ReservationRepository>,
        opening: Arc<dyn OpeningStockRepository>,
    ) -> Self {
        Self {
            reservations,
            opening,
        }
    }

    /// 整单锁定：任一行不足则整单失败（返回缺口明细，对应 `STOCK_INSUFFICIENT`）。
    pub async fn reserve(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &[ReservationLine],
    ) -> Result<(), AppError> {
        self.reservations
            .reserve(tx, order_id, warehouse_id, lines)
            .await
    }

    /// 释放锁定（取消/关单/换仓转出），必须与券释放同事务。
    pub async fn release(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<(), AppError> {
        self.reservations.release(tx, order_id).await
    }

    /// 确认出库：锁定转消耗、扣减 `on_hand` 并追加 `consume` 流水。
    pub async fn consume(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<(), AppError> {
        self.reservations.consume(tx, order_id).await
    }

    /// 期初库存过账：只追加 `kind='opening'` 流水，按导入行幂等。
    ///
    /// 必须在用例层的同一事务里逐行调用：任一行失败整批回滚，不出现半截库存。
    pub async fn post_opening_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        line: &OpeningStockLine,
    ) -> Result<(), AppError> {
        if line.qty_base <= 0 {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "qty_base",
                "期初数量必须大于零",
            )]));
        }
        if line.amount_cent < 0 {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "amount_cent",
                "期初金额不能为负",
            )]));
        }
        self.opening.post_opening_stock(tx, line).await
    }

    /// 按规格编码读取库存余额（只读，用于导入后核对）。
    pub async fn balances(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
    ) -> Result<Vec<StockBalanceView>, AppError> {
        self.opening.balances_for_sku(tx, sku_code).await
    }

    /// 按规格编码读取库存流水（只读，默认最近 50 条）。
    pub async fn movements(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
        limit: i64,
    ) -> Result<Vec<StockMovementView>, AppError> {
        self.opening
            .movements_for_sku(tx, sku_code, limit.clamp(1, 200))
            .await
    }

    /// 汇总可用库存 = Σ(on_hand − reserved)，只返回汇总，不暴露分仓明细（PRD §5.2）。
    pub async fn available_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_ids: &[SkuId],
    ) -> Result<Vec<(SkuId, i64)>, AppError> {
        self.opening.available_for_skus(tx, sku_ids).await
    }

    /// 按仓库编码定位仓库（期初库存导入按仓库/供应商分批，C29）。
    pub async fn warehouse_by_code(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<Option<WarehouseId>, AppError> {
        self.opening.warehouse_by_code(tx, code).await
    }
}

/// 期初库存与库存查询端口（`stock_balances` / `stock_movements` 的唯一写读口）。
pub trait OpeningStockRepository: Send + Sync + std::fmt::Debug {
    /// 过账一行期初：`on_hand += qty_base`、`cost_value += amount`，并追加 opening 流水。
    fn post_opening_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        line: &'a OpeningStockLine,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    fn balances_for_sku<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StockBalanceView>, AppError>>;

    fn movements_for_sku<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<StockMovementView>, AppError>>;

    /// 可用库存汇总：`Σ(on_hand − reserved)`，按 `sku_id` 返回。
    fn available_for_skus<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_ids: &'a [SkuId],
    ) -> BoxFuture<'a, Result<Vec<(SkuId, i64)>, AppError>>;

    fn warehouse_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<WarehouseId>, AppError>>;
}
