-- =============================================================================
-- B2B 采购商城 · 迁移 0007：拒收退回专用库存流水（M3-08）
--
-- 编号声明（M3-08，2026-12-19）：
--   `0006_fulfillment.sql` 已随 M3-07 并入 main；本迁移占用主链 `0007`。
--   非主链随之后移：`0008_purchase` / `0009_stock_ops` / `0010_finance`（内容不动）。
--
-- 背景（M3 §3.6 / O14 / D-M3-04）：
--   整单拒收退回与「出库后取消」「部分签收少货」共用 `return_inbounds`，
--   但库存回补流水必须按来源区分，不得混用（0001 只有 cancel/shortage 两个回补 kind）。
--
-- 内容（恰好两项）：
--   1) `stock_movements.kind` 新增 `delivery_rejected_in`（整单拒收验收回补专用）；
--      0001 的列内联 CHECK 由 PG 自动命名为 `stock_movements_kind_check`，先按该名移除，
--      再用带名约束重建为完整闭集，后续迁移可按名定位。
--   2) `ux_movements_return_in` 由 `(ref_id)` 改为 `(ref_id, sku_id)`：
--      语义从「一张入库单一条回补流水」收紧为「一张入库单每个 SKU 只回补一次」，
--      支持多 SKU 订单整单退回时按 SKU 逐行回补；同 SKU 重复回补仍由唯一索引挡住。
--      旧索引已保证 ref_id 唯一，新索引是放宽，不会与历史数据冲突。
--
-- 明确不含：
--   - 不改 `return_inbounds` / `return_inbound_items` 结构与来源闭集（0006 已定）；
--   - 不改 `cancel_return_in` / `shortage_return_in` 的既有语义与历史流水。
--
-- 回滚与兼容：
--   - 无 down 迁移，回滚 = 恢复执行前快照；
--   - 新增 kind 只是放宽 CHECK，旧代码不写新值即可继续运行；
--   - 索引替换在同一事务内完成，期间 `return_inbound` 回补写会被短时阻塞。
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚；幂等靠 schema_migrations 去重）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1) 库存流水 kind：新增整单拒收退回回补
-- -----------------------------------------------------------------------------
ALTER TABLE stock_movements DROP CONSTRAINT IF EXISTS stock_movements_kind_check;
ALTER TABLE stock_movements
  ADD CONSTRAINT ck_stock_movements_kind CHECK (kind IN (
    'purchase_in','opening','sale_out','return_in','adjust_in','adjust_out',
    'purchase_return_out','loss_out',
    'cancel_return_in','shortage_return_in','delivery_rejected_in',
    'reserve','release','consume','count_gain','count_loss','transfer_out','transfer_in'));

COMMENT ON COLUMN stock_movements.kind IS
  '库存流水类型；回补类按来源区分：cancel_return_in（出库后取消）/ shortage_return_in（签收少货）/ delivery_rejected_in（整单拒收退回），三者不得混用（M3 §3.6）';

-- -----------------------------------------------------------------------------
-- 2) 回补唯一性：一张入库单 × 一个 SKU 只回补一次（支持多 SKU 逐行回补）
-- -----------------------------------------------------------------------------
DROP INDEX IF EXISTS ux_movements_return_in;
CREATE UNIQUE INDEX ux_movements_return_in
  ON stock_movements (ref_id, sku_id)
  WHERE ref_type = 'return_inbound'
    AND kind IN ('cancel_return_in','shortage_return_in','delivery_rejected_in');

COMMENT ON INDEX ux_movements_return_in IS
  '同一退货入库单的同一 SKU 最多回补一次；多 SKU 整单退回按 SKU 各一条流水（M3-08）';

COMMIT;
