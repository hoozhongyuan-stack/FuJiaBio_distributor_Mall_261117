-- =============================================================================
-- B2B 采购商城 · 迁移 0028：手工入库单（B3/S13）
--
-- 范围：
--   1) manual_stock_in_orders：手工入库单单据头（无采购来源）。
--      - `doc_no` 唯一，取号走既有 `next_document_no('SG', business_date)`，
--        与单据创建同事务（取号失败不回收复用）；
--      - 状态闭集 draft / confirmed；confirmed 必须带 confirmed_by 与 confirmed_at
--        （同 0013 `ck_pr_confirmed` 写法）；
--      - 金额一律 bigint 分，数量一律基础单位；
--      - `total_qty_base` / `total_cost_cent` 由明细汇总落库。
--   2) manual_stock_in_items：手工入库明细（`sku_unit_id` 引用销售/采购单位，
--      `qty_base` 为基础单位数量，`unit_cost_cent NOT NULL CHECK (> 0)` 成本必填，
--      `amount_cent = qty_base * unit_cost_cent` 由库层 CHECK 兜底）。
--   3) 库存流水幂等索引：`ux_movements_manual_stock_in_item (ref_id)
--      WHERE ref_type = 'manual_stock_in_item'`，确认时按明细写一条 `adjust_in`
--      入库流水（不新增 stock_movements.kind，避免改 0001/0007 既有闭集），
--      同明细重复确认由唯一索引兜底不二次入库。
--   4) 应用角色最小权限（本迁移没有删除端点，参照 0022/0024 显式收回 DELETE）：
--      - b2b_app：manual_stock_in_orders SELECT/INSERT/UPDATE（REVOKE DELETE）；
--        manual_stock_in_items SELECT/INSERT（REVOKE UPDATE, DELETE；明细只随建单写入，
--        无改单/删单端点）；两个 identity 序列 USAGE/SELECT；
--      - b2b_ro：仅 SELECT（表与序列）。
--      本迁移不新增/不回填任何授权项。
--
-- 授权口径：S13 明确**不新增授权项**——执行（建单/确认）复用 `stock.operate`
--   （影响库存），查询（列表/详情）复用 `purchase.view`；两者已在 `PERMISSION_CODES`
--   中，迁移不回填、不改任何存量权限组。
--
-- 成本红线：`unit_cost_cent` 必填且 > 0（库层 CHECK + 接口 422 字段级）；
--   确认入库同事务写 `stock_movements`（成本按录入单价）与 `stock_balances`，
--   响应成本字段按 `cost_visible()`（`can_view_cost` 且 `cost.view`）双条件下发。
--   手工入库不生成 `purchase_receipts`、不进供应商往来与应付。
--
-- 明确不含：不修改 0001–0027 本体；不放开 `purchase_receipts.po_id NOT NULL`；
--   不新增作废/冲销端点（S13 只定义 draft / confirmed 与重复确认 409）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 1) 手工入库单头（无采购来源）
CREATE TABLE manual_stock_in_orders (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  doc_no          text NOT NULL UNIQUE,
  warehouse_id    bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  business_date   date NOT NULL,
  status          text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'confirmed')),
  total_qty_base  bigint NOT NULL DEFAULT 0 CHECK (total_qty_base >= 0),
  total_cost_cent bigint NOT NULL DEFAULT 0 CHECK (total_cost_cent >= 0),
  remark          text NOT NULL DEFAULT '' CHECK (char_length(remark) <= 500),
  operator_id     bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at    timestamptz,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  version         bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_msi_confirmed CHECK (
    status <> 'confirmed' OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL))
);

CREATE INDEX ix_msi_orders_warehouse_date
  ON manual_stock_in_orders (warehouse_id, business_date DESC, id DESC);
CREATE INDEX ix_msi_orders_status
  ON manual_stock_in_orders (status, id DESC);

COMMENT ON TABLE manual_stock_in_orders IS
  '手工入库单（S13）：无采购来源，不生成 purchase_receipts、不进供应商往来；确认时同事务写库存流水与余额';
COMMENT ON COLUMN manual_stock_in_orders.doc_no IS
  '单据编号：next_document_no(''SG'', business_date) 与建单同事务取号，唯一';
COMMENT ON COLUMN manual_stock_in_orders.status IS
  'draft / confirmed；confirmed 必带 confirmed_by 与 confirmed_at';
COMMENT ON COLUMN manual_stock_in_orders.total_qty_base IS
  '明细基础单位数量合计（bigint）';
COMMENT ON COLUMN manual_stock_in_orders.total_cost_cent IS
  '明细成本金额合计（分）= Σ qty_base × unit_cost_cent；成本字段，响应按 cost_visible() 双条件下发';
COMMENT ON COLUMN manual_stock_in_orders.confirmed_by IS
  '确认入库的后台用户（users.id）；draft 为空';
COMMENT ON COLUMN manual_stock_in_orders.confirmed_at IS
  '确认入库时间；draft 为空，confirmed 必填（ck_msi_confirmed）';

-- 2) 手工入库明细（成本必填；金额 = 数量 × 单价）
CREATE TABLE manual_stock_in_items (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_id       bigint NOT NULL REFERENCES manual_stock_in_orders(id) ON DELETE CASCADE,
  sku_unit_id    bigint NOT NULL REFERENCES sku_units(id) ON DELETE RESTRICT,
  qty_base       bigint NOT NULL CHECK (qty_base > 0),
  unit_cost_cent bigint NOT NULL CHECK (unit_cost_cent > 0),
  amount_cent    bigint NOT NULL CHECK (amount_cent >= 0),
  CONSTRAINT ck_msi_item_amount CHECK (amount_cent = qty_base * unit_cost_cent),
  UNIQUE (order_id, sku_unit_id)
);

CREATE INDEX ix_msi_items_order ON manual_stock_in_items (order_id, id);

COMMENT ON TABLE manual_stock_in_items IS
  '手工入库明细（S13）：成本单价必填且 > 0，金额（分）= 基础单位数量 × 成本单价';
COMMENT ON COLUMN manual_stock_in_items.sku_unit_id IS
  '销售/采购单位（sku_units.id）；确认过账时解析为 sku_id 并按基础单位数量入库';
COMMENT ON COLUMN manual_stock_in_items.qty_base IS
  '入库数量（基础单位，> 0）';
COMMENT ON COLUMN manual_stock_in_items.unit_cost_cent IS
  '成本单价（分/基础单位，必填且 > 0；库层 CHECK + 接口 422 字段级）';
COMMENT ON COLUMN manual_stock_in_items.amount_cent IS
  '行成本金额（分）= qty_base × unit_cost_cent（库层 CHECK 兜底）；成本字段，响应按 cost_visible() 双条件下发';

-- 3) 库存流水幂等：同一手工入库明细只过账一次
CREATE UNIQUE INDEX ux_movements_manual_stock_in_item
  ON stock_movements (ref_id)
  WHERE ref_type = 'manual_stock_in_item';

COMMENT ON INDEX ux_movements_manual_stock_in_item IS
  '同一手工入库明细（ref_type=''manual_stock_in_item''）只允许一条库存流水，防重复确认二次入库';

-- 4) 应用角色最小权限（无删除端点：显式收回 DELETE；明细不可改不可删）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    REVOKE DELETE ON manual_stock_in_orders FROM b2b_app;
    GRANT SELECT, INSERT, UPDATE ON manual_stock_in_orders TO b2b_app;
    REVOKE UPDATE, DELETE ON manual_stock_in_items FROM b2b_app;
    GRANT SELECT, INSERT ON manual_stock_in_items TO b2b_app;
    GRANT USAGE, SELECT ON SEQUENCE
      manual_stock_in_orders_id_seq, manual_stock_in_items_id_seq TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON manual_stock_in_orders, manual_stock_in_items TO b2b_ro;
    GRANT SELECT ON SEQUENCE
      manual_stock_in_orders_id_seq, manual_stock_in_items_id_seq TO b2b_ro;
  END IF;
END $$;

COMMIT;
