-- =============================================================================
-- B2B 采购商城 · 迁移 0015：财务（M4-05 引入；发票 / 结算 / 代收台账）
--
-- 编号声明（2026-12-20）：
--   非主链设计 `0011_finance.sql`（原设计 `0006_finance.sql` / `0014_finance.sql`）
--   按 M4-05 任务卡以 `0015_finance` 引入；`0013_purchase` / `0014_stock_ops`
--   仍保留给采购/库存作业切片（后续合入时按序号先后执行，本文件不依赖它们）。
--
-- 范围（M4-05）：
--   1) invoice_titles：客户发票抬头（合同要求；抬头校验与申请快照同口径）
--   2) invoice_applications / invoices / invoice_red_flushes：C20 发票额度与红冲
--   3) v_order_invoice_quota / v_customer_settlement / v_courier_cash_outstanding
--   4) 财务其余不依赖供应商表的表：提成结算、配送费结算、代收台账（供 M4-06 使用）
--   说明：设计中的 supplier_settlements 依赖 suppliers（0013_purchase 尚未引入），
--   待采购切片建表后再以增量迁移补齐；本文件不建依赖缺失外键的对象。
--
-- 明确不含：
--   - 不改 0001–0012 任何迁移本体；不新增依赖采购/库存作业切片的对象。
--   - 金额一律 bigint 分；恒等式与只追加约束在库层兜底。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 客户发票抬头
-- -----------------------------------------------------------------------------
CREATE TABLE invoice_titles (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id   bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  title_type    text NOT NULL CHECK (title_type IN ('personal','company')),
  title_name    text NOT NULL CHECK (btrim(title_name) <> ''),
  tax_no        text,
  contact_phone text NOT NULL DEFAULT '',
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_it_company_tax CHECK (
    title_type <> 'company' OR (tax_no IS NOT NULL AND tax_no ~ '^[0-9A-Z]{15,20}$')),
  CONSTRAINT ck_it_personal_tax CHECK (title_type <> 'personal' OR tax_no IS NULL)
);
CREATE INDEX ix_it_customer ON invoice_titles (customer_id, id);

COMMENT ON TABLE invoice_titles IS
  '客户发票抬头（M4-05）：company 必须带 15-20 位大写税号，personal 不得带税号';

-- -----------------------------------------------------------------------------
-- 2. 发票申请（FP）
--    可开额度 = 已收款（在线 succeeded + COD 已代收）− 成功退款
--               − 已开票净额（amount − red_flushed）− 申请中（submitted/accepted）
-- -----------------------------------------------------------------------------
CREATE TABLE invoice_applications (
  id                    bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  application_no        text NOT NULL UNIQUE,
  customer_id           bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  order_id              bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  title_type            text NOT NULL CHECK (title_type IN ('personal','company')),
  title_name            text NOT NULL CHECK (btrim(title_name) <> ''),
  tax_no                text,
  amount_requested_cent bigint NOT NULL CHECK (amount_requested_cent > 0),
  status                text NOT NULL DEFAULT 'submitted' CHECK (status IN (
                          'submitted','accepted','rejected','issued')),
  reject_reason         text,
  reviewed_by           bigint REFERENCES users(id) ON DELETE SET NULL,
  reviewed_at           timestamptz,
  created_by            bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  updated_at            timestamptz NOT NULL DEFAULT now(),
  version               bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_ia_company_tax CHECK (
    title_type <> 'company' OR (tax_no IS NOT NULL AND tax_no ~ '^[0-9A-Z]{15,20}$')),
  CONSTRAINT ck_ia_personal_tax CHECK (title_type <> 'personal' OR tax_no IS NULL),
  CONSTRAINT ck_ia_rejected CHECK (status <> 'rejected'
    OR btrim(COALESCE(reject_reason, '')) <> ''),
  CONSTRAINT ck_ia_reviewed CHECK (status NOT IN ('rejected', 'accepted')
    OR (reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL))
);
CREATE INDEX ix_ia_order ON invoice_applications (order_id, status);
CREATE INDEX ix_ia_status ON invoice_applications (status, created_at);

-- -----------------------------------------------------------------------------
-- 3. 发票登记（线下开票后按申请登记实际号码）
--    原票保留：红冲只累加 red_flushed_cent，不改 amount_cent、不删除
-- -----------------------------------------------------------------------------
CREATE TABLE invoices (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  invoice_no        text NOT NULL UNIQUE,
  application_id    bigint NOT NULL UNIQUE REFERENCES invoice_applications(id) ON DELETE RESTRICT,
  customer_id       bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  order_id          bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  invoice_type      text NOT NULL CHECK (invoice_type IN ('normal','special')),
  amount_cent       bigint NOT NULL CHECK (amount_cent > 0),
  red_flushed_cent  bigint NOT NULL DEFAULT 0 CHECK (red_flushed_cent >= 0),
  status            text NOT NULL DEFAULT 'issued' CHECK (status IN (
                      'issued','partially_red_flushed','fully_red_flushed')),
  issued_date       date NOT NULL,
  file_id           bigint NOT NULL REFERENCES files(id) ON DELETE RESTRICT,
  file_version      integer NOT NULL DEFAULT 1 CHECK (file_version > 0),
  file_updated_by   bigint REFERENCES users(id) ON DELETE SET NULL,
  file_updated_at   timestamptz,
  created_by        bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_inv_red_le_amount CHECK (red_flushed_cent <= amount_cent),
  CONSTRAINT ck_inv_status_red CHECK (
    (red_flushed_cent = 0                      AND status = 'issued') OR
    (red_flushed_cent > 0 AND red_flushed_cent < amount_cent AND status = 'partially_red_flushed') OR
    (red_flushed_cent = amount_cent            AND status = 'fully_red_flushed'))
);
CREATE INDEX ix_inv_order ON invoices (order_id);
CREATE INDEX ix_inv_customer ON invoices (customer_id);

-- -----------------------------------------------------------------------------
-- 4. 红字发票（只追加）
-- -----------------------------------------------------------------------------
CREATE TABLE invoice_red_flushes (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  red_invoice_no text NOT NULL UNIQUE,
  invoice_id     bigint NOT NULL REFERENCES invoices(id) ON DELETE RESTRICT,
  amount_cent    bigint NOT NULL CHECK (amount_cent > 0),
  reason         text NOT NULL CHECK (btrim(reason) <> ''),
  file_id        bigint NOT NULL REFERENCES files(id) ON DELETE RESTRICT,
  created_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (invoice_id, red_invoice_no)
);
CREATE INDEX ix_irf_invoice ON invoice_red_flushes (invoice_id);

-- -----------------------------------------------------------------------------
-- 5. 业务员提成结算（JS）
-- -----------------------------------------------------------------------------
CREATE TABLE commission_settlements (
  id                   bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  settlement_no        text NOT NULL UNIQUE,
  salesperson_id       bigint NOT NULL REFERENCES identities(id) ON DELETE RESTRICT,
  period_start         date NOT NULL,
  period_end           date NOT NULL,
  status               text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed','paid')),
  accrual_cent         bigint NOT NULL DEFAULT 0 CHECK (accrual_cent >= 0),
  reversal_cent        bigint NOT NULL DEFAULT 0 CHECK (reversal_cent >= 0),
  adjustment_cent      bigint NOT NULL DEFAULT 0,
  paid_cent            bigint NOT NULL DEFAULT 0 CHECK (paid_cent >= 0),
  closing_unpaid_cent  bigint NOT NULL DEFAULT 0,
  confirmed_by         bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at         timestamptz,
  paid_at              timestamptz,
  created_by           bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  version              bigint NOT NULL DEFAULT 1,
  UNIQUE (salesperson_id, period_start, period_end),
  CONSTRAINT ck_cs_period CHECK (period_start <= period_end),
  CONSTRAINT ck_cs_identity CHECK (
    closing_unpaid_cent = accrual_cent - reversal_cent + adjustment_cent - paid_cent),
  CONSTRAINT ck_cs_confirmed CHECK (status = 'draft'
    OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL)),
  CONSTRAINT ck_cs_paid CHECK (status <> 'paid' OR paid_at IS NOT NULL)
);
CREATE INDEX ix_cs_salesperson ON commission_settlements (salesperson_id, period_end DESC);

CREATE TABLE commission_settlement_items (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  settlement_id  bigint NOT NULL REFERENCES commission_settlements(id) ON DELETE CASCADE,
  order_item_id  bigint NOT NULL REFERENCES order_items(id) ON DELETE RESTRICT,
  kind           text NOT NULL CHECK (kind IN ('accrual','refund_reversal','manual_adjustment')),
  amount_cent    bigint NOT NULL CHECK (amount_cent <> 0),
  source_type    text NOT NULL CHECK (source_type IN ('order','after_sale','manual')),
  source_id      bigint,
  note           text NOT NULL DEFAULT '',
  created_at     timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_csi_sign CHECK (
    (kind = 'accrual' AND amount_cent > 0) OR
    (kind = 'refund_reversal' AND amount_cent < 0) OR
    (kind = 'manual_adjustment'))
);
CREATE INDEX ix_csi_settlement ON commission_settlement_items (settlement_id);
CREATE INDEX ix_csi_order_item ON commission_settlement_items (order_item_id);

-- -----------------------------------------------------------------------------
-- 6. 配送费结算（JZ）
-- -----------------------------------------------------------------------------
CREATE TABLE delivery_fee_settlements (
  id                   bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  settlement_no        text NOT NULL UNIQUE,
  courier_id           bigint NOT NULL REFERENCES couriers(id) ON DELETE RESTRICT,
  period_start         date NOT NULL,
  period_end           date NOT NULL,
  status               text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','confirmed','paid')),
  accrual_cent         bigint NOT NULL DEFAULT 0 CHECK (accrual_cent >= 0),
  reversal_cent        bigint NOT NULL DEFAULT 0 CHECK (reversal_cent >= 0),
  adjustment_cent      bigint NOT NULL DEFAULT 0,
  paid_cent            bigint NOT NULL DEFAULT 0 CHECK (paid_cent >= 0),
  closing_unpaid_cent  bigint NOT NULL DEFAULT 0,
  confirmed_by         bigint REFERENCES users(id) ON DELETE SET NULL,
  confirmed_at         timestamptz,
  paid_at              timestamptz,
  created_by           bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  version              bigint NOT NULL DEFAULT 1,
  UNIQUE (courier_id, period_start, period_end),
  CONSTRAINT ck_dfs_period CHECK (period_start <= period_end),
  CONSTRAINT ck_dfs_identity CHECK (
    closing_unpaid_cent = accrual_cent - reversal_cent + adjustment_cent - paid_cent),
  CONSTRAINT ck_dfs_confirmed CHECK (status = 'draft'
    OR (confirmed_at IS NOT NULL AND confirmed_by IS NOT NULL)),
  CONSTRAINT ck_dfs_paid CHECK (status <> 'paid' OR paid_at IS NOT NULL)
);
CREATE INDEX ix_dfs_courier ON delivery_fee_settlements (courier_id, period_end DESC);

CREATE TABLE delivery_fee_settlement_items (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  settlement_id     bigint NOT NULL REFERENCES delivery_fee_settlements(id) ON DELETE CASCADE,
  task_id           bigint NOT NULL REFERENCES delivery_tasks(id) ON DELETE RESTRICT,
  kind              text NOT NULL CHECK (kind IN ('accrual','shortage_reversal','manual_adjustment')),
  amount_cent       bigint NOT NULL CHECK (amount_cent <> 0),
  qty_received_base bigint CHECK (qty_received_base IS NULL OR qty_received_base >= 0),
  note              text NOT NULL DEFAULT '',
  created_at        timestamptz NOT NULL DEFAULT now(),
  UNIQUE (settlement_id, task_id, kind),
  CONSTRAINT ck_dfsi_sign CHECK (
    (kind = 'accrual' AND amount_cent > 0) OR
    (kind = 'shortage_reversal' AND amount_cent < 0) OR
    (kind = 'manual_adjustment'))
);
CREATE INDEX ix_dfsi_settlement ON delivery_fee_settlement_items (settlement_id);

-- -----------------------------------------------------------------------------
-- 7. 配送员代收台账（只追加；带符号）
-- -----------------------------------------------------------------------------
CREATE TABLE cash_ledger_entries (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  courier_id  bigint NOT NULL REFERENCES couriers(id) ON DELETE RESTRICT,
  task_id     bigint REFERENCES delivery_tasks(id) ON DELETE SET NULL,
  entry_date  date NOT NULL,
  kind        text NOT NULL CHECK (kind IN ('opening','collected','remitted','refund_offset','adjustment')),
  amount_cent bigint NOT NULL CHECK (amount_cent <> 0),
  source_type text NOT NULL DEFAULT 'manual',
  source_id   bigint,
  note        text NOT NULL DEFAULT '',
  created_by  bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_cle_sign CHECK (
    (kind = 'collected' AND amount_cent > 0) OR
    (kind IN ('remitted','refund_offset') AND amount_cent < 0) OR
    (kind IN ('opening','adjustment'))
  )
);
CREATE INDEX ix_cle_courier_date ON cash_ledger_entries (courier_id, entry_date);

-- -----------------------------------------------------------------------------
-- 8. 视图（对账口径）
-- -----------------------------------------------------------------------------
CREATE VIEW v_order_invoice_quota AS
SELECT q.*,
       (q.paid_cent - q.refunded_cent - q.invoiced_net_cent - q.pending_cent) AS available_cent
FROM (
  SELECT o.id AS order_id,
         o.order_no,
         o.customer_id,
         (COALESCE((SELECT SUM(p.amount_cent) FROM payments p
                    WHERE p.order_id = o.id AND p.status = 'succeeded'), 0)
          + COALESCE((SELECT SUM(cc.confirmed_cent) FROM cash_collections cc
                      JOIN delivery_tasks dt ON dt.id = cc.task_id
                      WHERE dt.order_id = o.id), 0))::bigint AS paid_cent,
         COALESCE((SELECT SUM(r.amount_cent) FROM refunds r
                   WHERE r.order_id = o.id AND r.status = 'succeeded'), 0)::bigint AS refunded_cent,
         COALESCE((SELECT SUM(i.amount_cent - i.red_flushed_cent) FROM invoices i
                   WHERE i.order_id = o.id), 0)::bigint AS invoiced_net_cent,
         COALESCE((SELECT SUM(a.amount_requested_cent) FROM invoice_applications a
                   WHERE a.order_id = o.id AND a.status IN ('submitted','accepted')), 0)::bigint AS pending_cent
  FROM orders o
) q;

CREATE VIEW v_customer_settlement AS
SELECT q.*,
       (q.paid_cent - q.refunded_cent) AS net_paid_cent
FROM (
  SELECT o.id AS order_id,
         o.order_no,
         o.customer_id,
         (COALESCE((SELECT SUM(p.amount_cent) FROM payments p
                    WHERE p.order_id = o.id AND p.status = 'succeeded'), 0)
          + COALESCE((SELECT SUM(cc.confirmed_cent) FROM cash_collections cc
                      JOIN delivery_tasks dt ON dt.id = cc.task_id
                      WHERE dt.order_id = o.id), 0))::bigint AS paid_cent,
         COALESCE((SELECT SUM(r.amount_cent) FROM refunds r
                   WHERE r.order_id = o.id AND r.status = 'succeeded'), 0)::bigint AS refunded_cent
  FROM orders o
) q;

CREATE VIEW v_courier_cash_outstanding AS
SELECT c.id AS courier_id,
       c.name,
       c.status,
       COALESCE(SUM(e.amount_cent), 0)::bigint AS outstanding_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'collected'), 0)::bigint AS collected_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'remitted'), 0)::bigint AS remitted_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'refund_offset'), 0)::bigint AS refund_offset_cent,
       MAX(e.entry_date) AS last_entry_date
FROM couriers c
LEFT JOIN cash_ledger_entries e ON e.courier_id = c.id
GROUP BY c.id, c.name, c.status;

-- -----------------------------------------------------------------------------
-- 9. 权限（只追加表收回 UPDATE/DELETE）
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON
  invoice_titles, invoice_applications, invoices, invoice_red_flushes,
  commission_settlements, commission_settlement_items,
  delivery_fee_settlements, delivery_fee_settlement_items,
  cash_ledger_entries
TO b2b_app;
GRANT SELECT ON
  invoice_titles, invoice_applications, invoices, invoice_red_flushes,
  commission_settlements, commission_settlement_items,
  delivery_fee_settlements, delivery_fee_settlement_items,
  cash_ledger_entries,
  v_order_invoice_quota, v_customer_settlement, v_courier_cash_outstanding
TO b2b_ro;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;

REVOKE UPDATE, DELETE ON invoice_red_flushes FROM b2b_app;
REVOKE UPDATE, DELETE ON cash_ledger_entries FROM b2b_app;

COMMIT;
