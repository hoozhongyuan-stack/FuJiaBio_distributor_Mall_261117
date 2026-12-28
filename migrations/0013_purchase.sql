-- =============================================================================
-- B2B 采购商城 · 迁移 0013：采购与供应商（M4-07 引入）
--
-- 编号声明（2026-12-20）：
--   非主链设计 `0012_purchase.sql`（原设计 `0009_purchase.sql` / `0002_purchase.sql`）
--   按 M4-07 任务卡以 `0013_purchase` 引入；`0014_stock_ops` 仍保留给库存作业切片。
--   本文件在 `0015_finance` 之前执行（空库按序号升序），对已存在 `0015` 的库由执行器
--   按版本表补齐（0013 未登记即执行）。
--
-- 范围（M4-07，10 表 + 2 视图）：
--   1) doc_status_logs：采购/供应商单据状态流水（只追加）
--   2) suppliers：供应商档案
--   3) purchase_orders / 4) purchase_order_items：采购单与明细
--   5) purchase_receipts / 6) purchase_receipt_items：采购入库单与明细
--   7) purchase_returns / 8) purchase_return_items：采购退货单与明细
--   9) supplier_payments：供应商付款 / 收回退款
--   10) supplier_ledger_entries：供应商往来台账（只追加、带符号）
--   视图：v_supplier_balance（往来汇总）、v_purchase_order_progress（采购单进度）
--
-- 明确不含：
--   - `supplier_settlements`（0015 因依赖 `suppliers` 未建，由 `0016_supplier_settlements` 增量补齐）；
--   - 不改 0001–0012 / 0015 任何迁移本体；
--   - 金额一律 bigint 分；成本 `numeric(28,8)` 元；数量一律基础单位。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 单据状态流水（只追加；采购 / 库存作业 / 供应商单据共用）
-- -----------------------------------------------------------------------------
CREATE TABLE doc_status_logs (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  doc_type    text NOT NULL CHECK (doc_type IN (
                'supplier','purchase_order','purchase_receipt','purchase_return',
                'supplier_payment','supplier_settlement')),
  doc_id      bigint NOT NULL,
  from_status text,
  to_status   text NOT NULL,
  event       text NOT NULL,
  operator_id bigint REFERENCES users(id) ON DELETE SET NULL,
  reason      text,
  request_id  text,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_doc_status_logs_doc ON doc_status_logs (doc_type, doc_id, created_at);

COMMENT ON TABLE doc_status_logs IS
  '非主链单据状态流水（只追加）：供应商启停/采购单/入库单/退货单/供应商付款/供应商对账单的状态迁移';

-- -----------------------------------------------------------------------------
-- 2. 供应商档案
-- -----------------------------------------------------------------------------
CREATE TABLE suppliers (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  code         text NOT NULL UNIQUE,
  name         text NOT NULL CHECK (btrim(name) <> ''),
  contact_name text NOT NULL DEFAULT '',
  phone        text NOT NULL DEFAULT '',
  address      text NOT NULL DEFAULT '',
  status       text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled')),
  note         text NOT NULL DEFAULT '',
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  version      bigint NOT NULL DEFAULT 1
);
CREATE INDEX ix_suppliers_status ON suppliers (status, id);

COMMENT ON TABLE suppliers IS '供应商档案（M4-07）：停用后不得新建采购单/入库/退货/付款';

-- -----------------------------------------------------------------------------
-- 3. 采购单（6 态：draft / submitted / partially_received / completed / closed / cancelled）
-- -----------------------------------------------------------------------------
CREATE TABLE purchase_orders (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  po_no             text NOT NULL UNIQUE,
  supplier_id       bigint NOT NULL REFERENCES suppliers(id) ON DELETE RESTRICT,
  warehouse_id      bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  business_date     date NOT NULL,
  operator_id       bigint REFERENCES users(id) ON DELETE SET NULL,
  status            text NOT NULL DEFAULT 'draft' CHECK (status IN (
                      'draft','submitted','partially_received','completed','closed','cancelled')),
  total_amount_cent bigint NOT NULL DEFAULT 0 CHECK (total_amount_cent >= 0),
  remark            text NOT NULL DEFAULT '',
  close_reason      text,
  closed_at         timestamptz,
  cancelled_at      timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  version           bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_po_close_reason CHECK (
    status <> 'closed' OR btrim(COALESCE(close_reason, '')) <> ''),
  CONSTRAINT ck_po_cancelled_at CHECK (status <> 'cancelled' OR cancelled_at IS NOT NULL)
);
CREATE INDEX ix_po_supplier ON purchase_orders (supplier_id, business_date DESC);
CREATE INDEX ix_po_warehouse_status ON purchase_orders (warehouse_id, status);

-- -----------------------------------------------------------------------------
-- 4. 采购明细（采购单位下单，基础单位记进度）
-- -----------------------------------------------------------------------------
CREATE TABLE purchase_order_items (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  po_id             bigint NOT NULL REFERENCES purchase_orders(id) ON DELETE CASCADE,
  line_no           integer NOT NULL CHECK (line_no > 0),
  sku_id            bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  sku_unit_id       bigint NOT NULL REFERENCES sku_units(id) ON DELETE RESTRICT,
  qty_ordered       bigint NOT NULL CHECK (qty_ordered > 0),
  factor_snapshot   integer NOT NULL CHECK (factor_snapshot > 0),
  qty_base_ordered  bigint NOT NULL CHECK (qty_base_ordered > 0),
  unit_price_cent   bigint NOT NULL CHECK (unit_price_cent >= 0),
  amount_cent       bigint NOT NULL CHECK (amount_cent >= 0),
  qty_received_base bigint NOT NULL DEFAULT 0 CHECK (qty_received_base >= 0),
  qty_closed_base   bigint NOT NULL DEFAULT 0 CHECK (qty_closed_base >= 0),
  CONSTRAINT ck_poi_base CHECK (qty_base_ordered = qty_ordered * factor_snapshot),
  CONSTRAINT ck_poi_amount CHECK (amount_cent = qty_ordered * unit_price_cent),
  CONSTRAINT ck_poi_progress CHECK (qty_received_base + qty_closed_base <= qty_base_ordered),
  UNIQUE (po_id, line_no),
  UNIQUE (po_id, sku_unit_id)
);
CREATE INDEX ix_poi_po ON purchase_order_items (po_id, id);

-- -----------------------------------------------------------------------------
-- 5. 采购入库单（2 态：draft / confirmed）
-- -----------------------------------------------------------------------------
CREATE TABLE purchase_receipts (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  receipt_no        text NOT NULL UNIQUE,
  po_id             bigint NOT NULL REFERENCES purchase_orders(id) ON DELETE RESTRICT,
  supplier_id       bigint NOT NULL REFERENCES suppliers(id) ON DELETE RESTRICT,
  warehouse_id      bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  business_date     date NOT NULL,
  status            text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed')),
  total_qty_base    bigint NOT NULL DEFAULT 0 CHECK (total_qty_base >= 0),
  total_amount_cent bigint NOT NULL DEFAULT 0 CHECK (total_amount_cent >= 0),
  operator_id       bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at      timestamptz,
  remark            text NOT NULL DEFAULT '',
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  version           bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_pr_confirmed CHECK (
    status <> 'confirmed' OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL))
);
CREATE INDEX ix_pr_po ON purchase_receipts (po_id, status);
CREATE INDEX ix_pr_warehouse ON purchase_receipts (warehouse_id, business_date DESC);

-- -----------------------------------------------------------------------------
-- 6. 入库明细（退货按入库明细核销未退量）
-- -----------------------------------------------------------------------------
CREATE TABLE purchase_receipt_items (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  receipt_id        bigint NOT NULL REFERENCES purchase_receipts(id) ON DELETE CASCADE,
  po_item_id        bigint NOT NULL REFERENCES purchase_order_items(id) ON DELETE RESTRICT,
  sku_id            bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  qty_base          bigint NOT NULL CHECK (qty_base > 0),
  unit_price_cent   bigint NOT NULL CHECK (unit_price_cent >= 0),
  amount_cent       bigint NOT NULL CHECK (amount_cent >= 0),
  qty_returned_base bigint NOT NULL DEFAULT 0 CHECK (qty_returned_base >= 0),
  CONSTRAINT ck_pri_amount CHECK (amount_cent = qty_base * unit_price_cent),
  CONSTRAINT ck_pri_returned CHECK (qty_returned_base <= qty_base),
  UNIQUE (receipt_id, po_item_id)
);
CREATE INDEX ix_pri_receipt ON purchase_receipt_items (receipt_id, id);

-- -----------------------------------------------------------------------------
-- 7. 采购退货单（2 态：draft / confirmed；确认时落价差快照）
-- -----------------------------------------------------------------------------
CREATE TABLE purchase_returns (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  return_no         text NOT NULL UNIQUE,
  receipt_id        bigint NOT NULL REFERENCES purchase_receipts(id) ON DELETE RESTRICT,
  supplier_id       bigint NOT NULL REFERENCES suppliers(id) ON DELETE RESTRICT,
  warehouse_id      bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  business_date     date NOT NULL,
  status            text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed')),
  total_qty_base    bigint NOT NULL DEFAULT 0 CHECK (total_qty_base >= 0),
  total_amount_cent bigint NOT NULL DEFAULT 0 CHECK (total_amount_cent >= 0),
  total_cost_value  numeric(28,8) NOT NULL DEFAULT 0 CHECK (total_cost_value >= 0),
  price_diff_cent   bigint NOT NULL DEFAULT 0,
  reason            text NOT NULL CHECK (btrim(reason) <> ''),
  evidence_file_id  bigint REFERENCES files(id) ON DELETE SET NULL,
  operator_id       bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at      timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  version           bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_pret_confirmed CHECK (
    status <> 'confirmed' OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL))
);
CREATE INDEX ix_pret_receipt ON purchase_returns (receipt_id, status);
CREATE INDEX ix_pret_warehouse ON purchase_returns (warehouse_id, business_date DESC);

COMMENT ON COLUMN purchase_returns.price_diff_cent IS
  '价差快照（分）= round(总成本×100) − 总退货金额；确认时落库，后续均价变化不重算（D-M4-13）';

-- -----------------------------------------------------------------------------
-- 8. 退货明细（按原退价冲应付，按当前均价出库）
-- -----------------------------------------------------------------------------
CREATE TABLE purchase_return_items (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  return_id       bigint NOT NULL REFERENCES purchase_returns(id) ON DELETE CASCADE,
  receipt_item_id bigint NOT NULL REFERENCES purchase_receipt_items(id) ON DELETE RESTRICT,
  sku_id          bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  qty_base        bigint NOT NULL CHECK (qty_base > 0),
  unit_price_cent bigint NOT NULL CHECK (unit_price_cent >= 0),
  amount_cent     bigint NOT NULL CHECK (amount_cent >= 0),
  cost_value      numeric(28,8) NOT NULL DEFAULT 0 CHECK (cost_value >= 0),
  CONSTRAINT ck_preti_amount CHECK (amount_cent = qty_base * unit_price_cent),
  UNIQUE (return_id, receipt_item_id)
);
CREATE INDEX ix_preti_return ON purchase_return_items (return_id, id);

-- -----------------------------------------------------------------------------
-- 9. 供应商付款 / 收回退款（2 态：draft / confirmed）
-- -----------------------------------------------------------------------------
CREATE TABLE supplier_payments (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  payment_no      text NOT NULL UNIQUE,
  supplier_id     bigint NOT NULL REFERENCES suppliers(id) ON DELETE RESTRICT,
  kind            text NOT NULL CHECK (kind IN ('payment','supplier_refund')),
  amount_cent     bigint NOT NULL CHECK (amount_cent > 0),
  business_date   date NOT NULL,
  method          text NOT NULL CHECK (method IN ('bank','cash','offset')),
  voucher_file_id bigint REFERENCES files(id) ON DELETE SET NULL,
  status          text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed')),
  operator_id     bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at    timestamptz,
  note            text NOT NULL DEFAULT '',
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  version         bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_sp_confirmed CHECK (
    status <> 'confirmed' OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL))
);
CREATE INDEX ix_sp_supplier ON supplier_payments (supplier_id, business_date DESC);

-- -----------------------------------------------------------------------------
-- 10. 供应商往来台账（只追加、带符号；应付增加为正）
-- -----------------------------------------------------------------------------
CREATE TABLE supplier_ledger_entries (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  supplier_id bigint NOT NULL REFERENCES suppliers(id) ON DELETE RESTRICT,
  entry_date  date NOT NULL,
  kind        text NOT NULL CHECK (kind IN (
                'opening','receipt','return','payment','supplier_refund','adjustment')),
  amount_cent bigint NOT NULL CHECK (amount_cent <> 0),
  source_type text NOT NULL,
  source_id   bigint,
  source_no   text,
  note        text NOT NULL DEFAULT '',
  created_by  bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_sle_sign CHECK (
    (kind = 'receipt' AND amount_cent > 0) OR
    (kind IN ('return','payment') AND amount_cent < 0) OR
    (kind = 'supplier_refund' AND amount_cent > 0) OR
    (kind IN ('opening','adjustment'))),
  CONSTRAINT ux_sle_source UNIQUE (source_type, source_id, kind)
);
CREATE INDEX ix_sle_supplier_date ON supplier_ledger_entries (supplier_id, entry_date, id);

COMMENT ON TABLE supplier_ledger_entries IS
  '供应商往来台账（只追加）：期末应付 = 期初 + 入库 − 退货 − 付款 + 收回退款（U161 / §6.1）';

-- -----------------------------------------------------------------------------
-- 11. 视图（对账与进度口径）
-- -----------------------------------------------------------------------------
CREATE VIEW v_supplier_balance AS
SELECT s.id AS supplier_id,
       s.code,
       s.name,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'receipt'), 0)::bigint AS receipt_cent,
       COALESCE(-SUM(e.amount_cent) FILTER (WHERE e.kind = 'return'), 0)::bigint AS return_cent,
       COALESCE(-SUM(e.amount_cent) FILTER (WHERE e.kind = 'payment'), 0)::bigint AS payment_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'supplier_refund'), 0)::bigint
         AS supplier_refund_cent,
       COALESCE(SUM(e.amount_cent), 0)::bigint AS balance_cent
FROM suppliers s
LEFT JOIN supplier_ledger_entries e ON e.supplier_id = s.id
GROUP BY s.id, s.code, s.name;

CREATE VIEW v_purchase_order_progress AS
SELECT p.id AS po_id,
       p.po_no,
       COALESCE(SUM(i.qty_base_ordered), 0)::bigint AS ordered_base,
       COALESCE(SUM(i.qty_received_base), 0)::bigint AS received_base,
       COALESCE(SUM(i.qty_closed_base), 0)::bigint AS closed_base,
       COALESCE(SUM(i.qty_base_ordered - i.qty_received_base - i.qty_closed_base), 0)::bigint
         AS open_base
FROM purchase_orders p
LEFT JOIN purchase_order_items i ON i.po_id = p.id
GROUP BY p.id, p.po_no;

-- -----------------------------------------------------------------------------
-- 12. 权限（只追加表收回 UPDATE/DELETE）
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON
  doc_status_logs, suppliers, purchase_orders, purchase_order_items,
  purchase_receipts, purchase_receipt_items, purchase_returns, purchase_return_items,
  supplier_payments, supplier_ledger_entries
TO b2b_app;
GRANT SELECT ON
  doc_status_logs, suppliers, purchase_orders, purchase_order_items,
  purchase_receipts, purchase_receipt_items, purchase_returns, purchase_return_items,
  supplier_payments, supplier_ledger_entries,
  v_supplier_balance, v_purchase_order_progress
TO b2b_ro;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;

REVOKE UPDATE, DELETE ON doc_status_logs FROM b2b_app;
REVOKE UPDATE, DELETE ON supplier_ledger_entries FROM b2b_app;

COMMIT;
