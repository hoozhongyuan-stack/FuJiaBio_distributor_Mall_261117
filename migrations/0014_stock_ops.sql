-- =============================================================================
-- B2B 采购商城 · 迁移 0014：库存作业（M4-08 引入）
--
-- 编号声明（2026-12-21）：
--   非主链设计 `0013_stock_ops.sql`（原设计 `0010_stock_ops.sql`）按 M4-08 任务卡
--   以 `0014_stock_ops` 引入；`0001` §17 登记的库存作业六表在本迁移落地。
--   本文件在 `0013_purchase` 之后执行（依赖 `doc_status_logs`）；对已存在 `0015`/`0016`
--   的库由执行器按版本表补齐（0014 未登记即执行）。
--
-- 范围（M4-08，6 表 + 3 视图 + outbounds 扩展）：
--   1) stock_counts：盘点单（4 态 draft / counting / pending_disposition / confirmed）
--   2) stock_count_items：盘点明细（账面快照 + 实盘 + 处置方式）
--   3) stock_shortage_tickets：缺货工单（6 态）
--   4) transfers：调拨单（5 态 draft / in_transit / partially_received / received / closed）
--   5) transfer_items：调拨明细（在途 = qty − qty_received − qty_variance）
--   6) transfer_variances：调拨差异核销（只追加；loss / return 两种）
--   视图：v_stock_in_transit（在途与超期）、v_transfer_progress（调拨进度）、
--         v_stock_loss_docs（报损单明细，损耗指标单列）
--   outbounds 扩展：reason / source_type / source_id（报损与其他出库、差异核销报损单）
--
-- 口径（不另建出库表，`0001` §17）：
--   - 报损 / 其他出库写既有 `outbounds(kind='loss'|'other')`；
--   - 采购退货 / 调拨以各自单据明细过账，**永不进 `outbounds`**（M4-07 N2 对齐结论）；
--   - 在途只存在于调拨明细（`qty − qty_received − qty_variance`），不建虚拟仓，
--     因此「总数量 / 总成本守恒」= 各仓余额 + 在途；
--   - 差异核销 `loss` 生成报损出库单冲减在途（**不动任何仓余额**，货在调出确认时已扣；
--     但补一条**零数量** `loss_out` 流水（`ref_type='outbound_item'`），保证「报损单 ↔ 流水」
--     可 1:1 勾稽，`ux_movements_outbound_item` 兜底不重复）；
--     `return` 生成反向调拨把在途退回原调出仓（`transfer_in` 流水）；
--   - 金额一律 bigint 分；成本 `numeric(28,8)` 元；数量一律基础单位。
--
-- 明确不含：
--   - 不改 0001–0013 / 0015 / 0016 任何迁移本体（`outbounds` / `doc_status_logs` 只做加列与闭集扩充）；
--   - 不建「接收记录」表：同一调拨明细只允许一次接收（`ux_movements_transfer_in_item` 兜底），
--     剩余在途只能经差异核销关闭（多次部分接收登记为后续项）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 0. 前置：doc_status_logs（0013）必须已存在；扩充 doc_type 闭集
-- -----------------------------------------------------------------------------
DO $$
DECLARE
  v_constraint text;
BEGIN
  IF to_regclass('public.doc_status_logs') IS NULL THEN
    RAISE EXCEPTION '0014_stock_ops 需要先应用 0013_purchase（doc_status_logs 未建）';
  END IF;
  SELECT conname INTO v_constraint
    FROM pg_constraint
   WHERE conrelid = 'public.doc_status_logs'::regclass
     AND contype = 'c'
     AND pg_get_constraintdef(oid) ILIKE '%doc_type%';
  IF v_constraint IS NOT NULL THEN
    EXECUTE format('ALTER TABLE doc_status_logs DROP CONSTRAINT %I', v_constraint);
  END IF;
END $$;

ALTER TABLE doc_status_logs
  ADD CONSTRAINT ck_doc_status_logs_doc_type CHECK (doc_type IN (
    'supplier','purchase_order','purchase_receipt','purchase_return','supplier_payment',
    'supplier_settlement','stock_count','stock_shortage_ticket','transfer','stock_outbound'));

COMMENT ON CONSTRAINT ck_doc_status_logs_doc_type ON doc_status_logs IS
  '非主链单据类型闭集：0013 采购/供应商六类 + 0014 库存作业四类';

-- -----------------------------------------------------------------------------
-- 1. 盘点单（4 态：draft → counting → pending_disposition → confirmed）
--    - `start` 取账面快照（book_qty / reserved_qty_snapshot），可重取快照复核；
--    - 实存 < 锁定量且未选处置时停在 `pending_disposition`，确认即 422（C07 / D-M4-15）。
-- -----------------------------------------------------------------------------
CREATE TABLE stock_counts (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  count_no     text NOT NULL UNIQUE,
  warehouse_id bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  scope        text NOT NULL CHECK (scope IN ('all','category','sku')),
  scope_ref    text NOT NULL DEFAULT '',
  status       text NOT NULL DEFAULT 'draft' CHECK (status IN (
                 'draft','counting','pending_disposition','confirmed')),
  remark       text NOT NULL DEFAULT '',
  operator_id  bigint REFERENCES users(id) ON DELETE SET NULL,
  snapshot_at  timestamptz,
  started_at   timestamptz,
  confirmed_at timestamptz,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  version      bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_stock_counts_snapshot CHECK (status = 'draft' OR snapshot_at IS NOT NULL),
  CONSTRAINT ck_stock_counts_confirmed CHECK (status <> 'confirmed' OR confirmed_at IS NOT NULL)
);
CREATE INDEX ix_stock_counts_warehouse ON stock_counts (warehouse_id, status, id DESC);

COMMENT ON TABLE stock_counts IS
  '盘点单（M4-08）：确认时复核账面快照，账面已变返回 409 STOCK_COUNT_BOOK_CHANGED';

-- -----------------------------------------------------------------------------
-- 2. 盘点明细（账面快照 + 实盘 + 处置）
--    - `counted_qty IS NULL` = 尚未录入；`unit_cost` 仅在盘盈且仓库无可用成本时必填；
--    - `disposition`：none / transfer（换仓，释放并重建预留）/ shortage_ticket（缺货工单）。
-- -----------------------------------------------------------------------------
CREATE TABLE stock_count_items (
  id                       bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  count_id                 bigint NOT NULL REFERENCES stock_counts(id) ON DELETE CASCADE,
  sku_id                   bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  book_qty                 bigint NOT NULL CHECK (book_qty >= 0),
  reserved_qty_snapshot    bigint NOT NULL DEFAULT 0 CHECK (reserved_qty_snapshot >= 0),
  counted_qty              bigint CHECK (counted_qty IS NULL OR counted_qty >= 0),
  unit_cost                numeric(28,8) CHECK (unit_cost IS NULL OR unit_cost > 0),
  reason                   text NOT NULL DEFAULT '',
  disposition              text NOT NULL DEFAULT 'none' CHECK (disposition IN (
                             'none','transfer','shortage_ticket')),
  disposition_warehouse_id bigint REFERENCES warehouses(id) ON DELETE RESTRICT,
  disposition_ref          text,
  created_at               timestamptz NOT NULL DEFAULT now(),
  updated_at               timestamptz NOT NULL DEFAULT now(),
  UNIQUE (count_id, sku_id),
  CONSTRAINT ck_sci_transfer_warehouse CHECK (
    disposition <> 'transfer' OR disposition_warehouse_id IS NOT NULL)
);
CREATE INDEX ix_stock_count_items_count ON stock_count_items (count_id, id);

COMMENT ON TABLE stock_count_items IS
  '盘点明细：book_qty / reserved_qty_snapshot 为 start 时的账面快照，confirm 时逐行复核';

-- -----------------------------------------------------------------------------
-- 3. 缺货工单（6 态：open → contacting → resolved_reduce / resolved_cancel /
--    resolved_transfer → closed）
--    - 盘点确认时按被释放的预留生成，**不自动取消订单**（D-M4-15）；
--    - `resolved_transfer` 由人工指定补货仓并重建预留，其余处置只登记结论。
-- -----------------------------------------------------------------------------
CREATE TABLE stock_shortage_tickets (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  count_id      bigint REFERENCES stock_counts(id) ON DELETE RESTRICT,
  count_item_id bigint REFERENCES stock_count_items(id) ON DELETE RESTRICT,
  order_id      bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  order_item_id bigint REFERENCES order_items(id) ON DELETE RESTRICT,
  warehouse_id  bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  sku_id        bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  shortage_qty  bigint NOT NULL CHECK (shortage_qty > 0),
  status        text NOT NULL DEFAULT 'open' CHECK (status IN (
                  'open','contacting','resolved_reduce','resolved_cancel','resolved_transfer','closed')),
  handler_id    bigint REFERENCES users(id) ON DELETE SET NULL,
  result        text,
  resolved_at   timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  version       bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_sst_resolved CHECK (
    status NOT IN ('resolved_reduce','resolved_cancel','resolved_transfer','closed')
    OR resolved_at IS NOT NULL)
);
CREATE INDEX ix_sst_status ON stock_shortage_tickets (status, id DESC);
CREATE INDEX ix_sst_order ON stock_shortage_tickets (order_id, id);

COMMENT ON TABLE stock_shortage_tickets IS
  '缺货工单（M4-08 / C07）：人工确认后才处理订单侧动作，系统不得自动取消已付款订单';

-- -----------------------------------------------------------------------------
-- 4. 调拨单（5 态：draft → in_transit → partially_received / received → closed）
--    - `source_transfer_id` 非空 = 差异核销 `return` 生成的反向调拨（在途退回原调出仓）；
--    - 在途只存在于明细，不建虚拟仓。
-- -----------------------------------------------------------------------------
CREATE TABLE transfers (
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  transfer_no        text NOT NULL UNIQUE,
  from_warehouse_id  bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  to_warehouse_id    bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  business_date      date NOT NULL,
  status             text NOT NULL DEFAULT 'draft' CHECK (status IN (
                       'draft','in_transit','partially_received','received','closed')),
  operator_id        bigint REFERENCES users(id) ON DELETE SET NULL,
  remark             text NOT NULL DEFAULT '',
  source_transfer_id bigint REFERENCES transfers(id) ON DELETE RESTRICT,
  out_confirmed_at   timestamptz,
  received_at        timestamptz,
  variance_closed_at timestamptz,
  created_at         timestamptz NOT NULL DEFAULT now(),
  updated_at         timestamptz NOT NULL DEFAULT now(),
  version            bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_transfers_warehouses CHECK (from_warehouse_id <> to_warehouse_id),
  CONSTRAINT ck_transfers_out CHECK (status = 'draft' OR out_confirmed_at IS NOT NULL),
  CONSTRAINT ck_transfers_closed CHECK (status <> 'closed' OR variance_closed_at IS NOT NULL)
);
CREATE INDEX ix_transfers_status ON transfers (status, id DESC);
CREATE INDEX ix_transfers_from ON transfers (from_warehouse_id, business_date DESC);
CREATE INDEX ix_transfers_to ON transfers (to_warehouse_id, business_date DESC);

COMMENT ON TABLE transfers IS
  '调拨单（M4-08）：确认调出扣调出仓并记在途；接收按调出成本入目标仓；差异只允许 loss / return 核销';

-- -----------------------------------------------------------------------------
-- 5. 调拨明细（在途 = qty − qty_received − qty_variance）
--    - `unit_cost` / `amount` 在确认调出时按调出仓当前均价落快照，接收按该成本入账；
--    - 同一明细只允许一次接收（部分或全部），剩余在途只能经差异核销关闭。
-- -----------------------------------------------------------------------------
CREATE TABLE transfer_items (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  transfer_id     bigint NOT NULL REFERENCES transfers(id) ON DELETE CASCADE,
  line_no         integer NOT NULL CHECK (line_no > 0),
  sku_id          bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  qty             bigint NOT NULL CHECK (qty > 0),
  unit_cost       numeric(28,8) NOT NULL DEFAULT 0 CHECK (unit_cost >= 0),
  amount          numeric(28,8) NOT NULL DEFAULT 0 CHECK (amount >= 0),
  qty_received    bigint NOT NULL DEFAULT 0 CHECK (qty_received >= 0),
  qty_variance    bigint NOT NULL DEFAULT 0 CHECK (qty_variance >= 0),
  received_amount numeric(28,8) NOT NULL DEFAULT 0 CHECK (received_amount >= 0),
  UNIQUE (transfer_id, sku_id),
  UNIQUE (transfer_id, line_no),
  CONSTRAINT ck_transfer_items_progress CHECK (qty_received + qty_variance <= qty)
);
CREATE INDEX ix_transfer_items_transfer ON transfer_items (transfer_id, id);

COMMENT ON TABLE transfer_items IS
  '调拨明细：在途 = qty − qty_received − qty_variance；received_amount 为已接收金额快照';

-- -----------------------------------------------------------------------------
-- 6. 调拨差异核销（只追加；C09 / D-M4-16）
--    - `loss`：生成报损出库单（`outbounds.kind='loss'`，`source_type='transfer_variance'`），
--      冲减在途，**不动任何仓余额**（货在调出确认时已扣）；报损单另补一条零数量 `loss_out`
--      流水（余额行不存在时先建零行），使「单据 ↔ 流水」可 1:1 勾稽；
--    - `return`：生成反向调拨把在途退回原调出仓（`transfer_in` 流水）。
-- -----------------------------------------------------------------------------
CREATE TABLE transfer_variances (
  id                  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  transfer_id         bigint NOT NULL REFERENCES transfers(id) ON DELETE RESTRICT,
  transfer_item_id    bigint NOT NULL REFERENCES transfer_items(id) ON DELETE RESTRICT,
  kind                text NOT NULL CHECK (kind IN ('loss','return')),
  qty                 bigint NOT NULL CHECK (qty > 0),
  amount              numeric(28,8) NOT NULL DEFAULT 0 CHECK (amount >= 0),
  reason              text NOT NULL DEFAULT '',
  reverse_transfer_id bigint REFERENCES transfers(id) ON DELETE RESTRICT,
  created_by          bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  -- loss 的报损单经 `outbounds(source_type='transfer_variance', source_id=本表 id)` 反向关联：
  -- 先落核销行再落报损单（同事务），`ux_outbounds_source` 保证一张核销行只挂一张报损单。
  CONSTRAINT ck_tv_shape CHECK (
    (kind = 'loss'   AND reverse_transfer_id IS NULL) OR
    (kind = 'return' AND reverse_transfer_id IS NOT NULL))
);
CREATE INDEX ix_tv_transfer ON transfer_variances (transfer_id, id);
CREATE INDEX ix_tv_item ON transfer_variances (transfer_item_id, id);

COMMENT ON TABLE transfer_variances IS
  '调拨差异核销（只追加）：每种核销只过账一次；重复核销由调拨头锁 + 在途归零判定返回 409';

-- -----------------------------------------------------------------------------
-- 7. outbounds 扩展（报损 / 其他出库与差异核销报损单）
--    - 既有销售出库行不受影响（reason / source_type / source_id 均可空）；
--    - 报损 / 其他出库原因必填（与 `ck_movements_reason_required` 同口径）。
-- -----------------------------------------------------------------------------
ALTER TABLE outbounds ADD COLUMN reason      text;
ALTER TABLE outbounds ADD COLUMN source_type text;
ALTER TABLE outbounds ADD COLUMN source_id   bigint;

ALTER TABLE outbounds
  ADD CONSTRAINT ck_outbounds_reason CHECK (
    kind NOT IN ('loss','other') OR btrim(COALESCE(reason, '')) <> '');
ALTER TABLE outbounds
  ADD CONSTRAINT ck_outbounds_source CHECK (
    (source_type IS NULL) = (source_id IS NULL)
    AND (source_type IS NULL OR (source_type = 'transfer_variance' AND kind = 'loss')));

-- 同一来源（差异核销）只允许一张出库单：并发重复核销在唯一索引上收敛。
CREATE UNIQUE INDEX ux_outbounds_source ON outbounds (source_type, source_id)
  WHERE source_type IS NOT NULL;
CREATE INDEX ix_outbounds_kind_status ON outbounds (kind, status, id DESC);

COMMENT ON COLUMN outbounds.reason IS '报损 / 其他出库原因（kind 为 loss / other 时必填）';
COMMENT ON COLUMN outbounds.source_type IS '来源类型：transfer_variance = 调拨差异核销报损单';
COMMENT ON COLUMN outbounds.source_id IS '来源单据 id（与 source_type 成对出现）';

-- -----------------------------------------------------------------------------
-- 8. 视图（在途 / 调拨进度 / 损耗明细）
-- -----------------------------------------------------------------------------
CREATE VIEW v_stock_in_transit AS
SELECT t.id AS transfer_id,
       t.transfer_no,
       t.from_warehouse_id,
       t.to_warehouse_id,
       t.business_date,
       t.out_confirmed_at,
       i.id AS transfer_item_id,
       i.sku_id,
       (i.qty - i.qty_received - i.qty_variance)::bigint AS in_transit_base,
       i.unit_cost,
       i.amount
FROM transfers t
JOIN transfer_items i ON i.transfer_id = t.id
WHERE t.status IN ('in_transit','partially_received')
  AND (i.qty - i.qty_received - i.qty_variance) > 0;

CREATE VIEW v_transfer_progress AS
SELECT t.id AS transfer_id,
       t.transfer_no,
       t.status,
       COALESCE(SUM(i.qty), 0)::bigint AS qty_base,
       COALESCE(SUM(i.qty_received), 0)::bigint AS received_base,
       COALESCE(SUM(i.qty_variance), 0)::bigint AS variance_base,
       COALESCE(SUM(i.qty - i.qty_received - i.qty_variance), 0)::bigint AS in_transit_base
FROM transfers t
LEFT JOIN transfer_items i ON i.transfer_id = t.id
GROUP BY t.id, t.transfer_no, t.status;

-- 损耗指标单列（U178）：报损出库单（含差异核销报损单），不进货品毛利。
-- 月度归集由用例层按店铺时区换算（视图只给明细，避免把时区写死在库里）。
CREATE VIEW v_stock_loss_docs AS
SELECT o.id AS outbound_id,
       o.outbound_no,
       o.warehouse_id,
       o.confirmed_at,
       o.source_type,
       i.sku_id,
       i.qty AS loss_qty_base,
       i.amount AS loss_value
FROM outbounds o
JOIN outbound_items i ON i.outbound_id = o.id
WHERE o.kind = 'loss' AND o.status = 'confirmed';

-- -----------------------------------------------------------------------------
-- 9. 权限（只追加表收回 UPDATE/DELETE）
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON
  stock_counts, stock_count_items, stock_shortage_tickets,
  transfers, transfer_items, transfer_variances
TO b2b_app;
GRANT SELECT ON
  stock_counts, stock_count_items, stock_shortage_tickets,
  transfers, transfer_items, transfer_variances,
  v_stock_in_transit, v_transfer_progress, v_stock_loss_docs
TO b2b_ro;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;

REVOKE UPDATE, DELETE ON transfer_variances FROM b2b_app;

COMMIT;
