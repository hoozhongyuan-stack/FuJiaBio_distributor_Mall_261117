-- =============================================================================
-- B2B 采购商城 · 迁移 0016：供应商期间对账单（M4-07 增量补齐）
--
-- 编号声明（2026-12-20）：
--   非主链设计 `0015_finance.sql` 里的 `supplier_settlements` 依赖 `0013_purchase` 的
--   `suppliers`，M4-05 引入 0015 时按「不建依赖缺失外键的对象」暂未创建；
--   本迁移在 0013 落地后增量补齐，0015 本体不改（AGENTS.md §5「已合并的迁移不得修改」）。
--
-- 范围（1 表）：
--   1) supplier_settlements：供应商期间对账单（draft → confirmed 两态，同期唯一）
--
-- 恒等式（库层 CHECK 兜底，U161 / §6.1）：
--   期末 = 期初 + 入库 − 退货 − 付款 + 收回退款 + 其他（期初/调整）
--   `closing_balance_cent = opening_balance_cent + receipt_cent − return_cent
--                           − payment_cent + supplier_refund_cent + adjustment_cent`
--   其中「其他」= 期间内 kind 为 `opening` / `adjustment` 的往来行；
--   `opening_balance_cent` = 期间开始日之前全部往来行合计（含期初与调整）。
--
-- 明确不含：
--   - 不改 0001–0015 任何迁移本体；不改 0013 已建对象；
--   - 金额一律 bigint 分；状态变更写 `doc_status_logs`（只追加）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 供应商期间对账单
-- -----------------------------------------------------------------------------
CREATE TABLE supplier_settlements (
  id                   bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  supplier_id          bigint NOT NULL REFERENCES suppliers(id) ON DELETE RESTRICT,
  period_start         date NOT NULL,
  period_end           date NOT NULL,
  status               text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed')),
  opening_balance_cent bigint NOT NULL DEFAULT 0,
  receipt_cent         bigint NOT NULL DEFAULT 0 CHECK (receipt_cent >= 0),
  return_cent          bigint NOT NULL DEFAULT 0 CHECK (return_cent >= 0),
  payment_cent         bigint NOT NULL DEFAULT 0 CHECK (payment_cent >= 0),
  supplier_refund_cent bigint NOT NULL DEFAULT 0 CHECK (supplier_refund_cent >= 0),
  adjustment_cent      bigint NOT NULL DEFAULT 0,
  closing_balance_cent bigint NOT NULL DEFAULT 0,
  created_by           bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_by         bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at         timestamptz,
  created_at           timestamptz NOT NULL DEFAULT now(),
  updated_at           timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_ss_period CHECK (period_start <= period_end),
  CONSTRAINT ck_ss_identity CHECK (
    closing_balance_cent = opening_balance_cent + receipt_cent - return_cent
      - payment_cent + supplier_refund_cent + adjustment_cent),
  CONSTRAINT ck_ss_confirmed CHECK (
    status <> 'confirmed' OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL)),
  CONSTRAINT ux_ss_period UNIQUE (supplier_id, period_start, period_end)
);
CREATE INDEX ix_ss_supplier ON supplier_settlements (supplier_id, period_end DESC);
-- 封账判定（按供应商 + 已确认 + 期间覆盖业务日）走本索引；作废前的「期间内已确认付款」计数查 supplier_payments，不用本索引
CREATE INDEX ix_ss_frozen ON supplier_settlements (supplier_id, status, period_start, period_end);

COMMENT ON TABLE supplier_settlements IS
  '供应商期间对账单（M4-07）：draft → confirmed；已确认不可改数，差异走冲正（U162）';
COMMENT ON COLUMN supplier_settlements.adjustment_cent IS
  '期间内 kind 为 opening/adjustment 的往来合计；恒等式的「其他」项，保证期末与台账逐行可勾稽';

-- -----------------------------------------------------------------------------
-- 2. 权限
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON supplier_settlements TO b2b_app;
GRANT SELECT ON supplier_settlements TO b2b_ro;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;

COMMIT;
