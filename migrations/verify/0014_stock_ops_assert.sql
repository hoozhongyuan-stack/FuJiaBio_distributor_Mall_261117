-- =============================================================================
-- 0014 行为断言（M4-08 库存作业护栏）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0014_stock_ops_assert.sql
-- 判定：看退出码；只比对 SQLSTATE / 布尔事实。
-- 说明：全程在事务内，最后 ROLLBACK，不留残留数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text,
  p_sql      text,
  p_label    text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  v_state text;
BEGIN
  BEGIN
    EXECUTE p_sql;
  EXCEPTION WHEN OTHERS THEN
    GET STACKED DIAGNOSTICS v_state = RETURNED_SQLSTATE;
  END;
  v_state := COALESCE(v_state, '00000');
  IF v_state <> p_expected THEN
    RAISE EXCEPTION 'FAIL %: 期望 %, 实际 %', p_label, p_expected, v_state;
  END IF;
  RAISE NOTICE 'PASS % (%)', p_label, v_state;
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(p_actual boolean, p_label text)
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RAISE NOTICE 'PASS %', p_label;
END $$;

-- 最小种子（操作员 / 商品 / 规格 / 两个仓库）
INSERT INTO users (openid) VALUES ('o_0014_operator');
INSERT INTO categories (name) VALUES ('0014断言分类');
INSERT INTO products (code, name, category_id, status)
SELECT 'P0014', '0014断言商品', id, 'on' FROM categories WHERE name = '0014断言分类';
INSERT INTO skus (product_id, code, spec_text, base_unit)
SELECT id, 'S0014', '330ml*12', '瓶' FROM products WHERE code = 'P0014';
INSERT INTO warehouses (code, name) VALUES ('W0014A', '0014断言仓甲'), ('W0014B', '0014断言仓乙');

-- ---------- 0) doc_type 闭集扩充（0013 六类 + 0014 四类） ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO doc_status_logs (doc_type, doc_id, to_status, event)
  VALUES ('stock_count', 1, 'counting', 'start')
$sql$, '0014_doc_type_stock_count_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO doc_status_logs (doc_type, doc_id, to_status, event)
  VALUES ('stock_outbound', 1, 'confirmed', 'confirm')
$sql$, '0014_doc_type_stock_outbound_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO doc_status_logs (doc_type, doc_id, to_status, event)
  VALUES ('stock_unknown', 1, 'draft', 'create')
$sql$, '0014_doc_type_closed_set');

-- ---------- 1) 盘点单四态与快照护栏 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_counts (count_no, warehouse_id, scope, status)
  SELECT 'PD001499', id, 'all', 'paused' FROM warehouses WHERE code = 'W0014A'
$sql$, '0014_count_status_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_counts (count_no, warehouse_id, scope, status)
  SELECT 'PD001498', id, 'all', 'counting' FROM warehouses WHERE code = 'W0014A'
$sql$, '0014_count_snapshot_required');

INSERT INTO stock_counts (count_no, warehouse_id, scope, status, snapshot_at, started_at)
SELECT 'PD001401', id, 'all', 'counting', now(), now() FROM warehouses WHERE code = 'W0014A';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE stock_counts SET status = 'confirmed' WHERE count_no = 'PD001401'
$sql$, '0014_count_confirmed_at_required');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE stock_counts SET status = 'confirmed', confirmed_at = now() WHERE count_no = 'PD001401'
$sql$, '0014_count_confirmed_ok');

-- ---------- 2) 盘点明细：处置闭集 / 换仓仓必填 / 一单一行 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_count_items (count_id, sku_id, book_qty, disposition)
  SELECT c.id, k.id, 100, 'auto_cancel'
  FROM stock_counts c CROSS JOIN skus k WHERE c.count_no = 'PD001401' AND k.code = 'S0014'
$sql$, '0014_sci_disposition_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_count_items (count_id, sku_id, book_qty, disposition)
  SELECT c.id, k.id, 100, 'transfer'
  FROM stock_counts c CROSS JOIN skus k WHERE c.count_no = 'PD001401' AND k.code = 'S0014'
$sql$, '0014_sci_transfer_warehouse_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_count_items (count_id, sku_id, book_qty, counted_qty)
  SELECT c.id, k.id, 100, -1
  FROM stock_counts c CROSS JOIN skus k WHERE c.count_no = 'PD001401' AND k.code = 'S0014'
$sql$, '0014_sci_counted_non_negative');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_count_items (count_id, sku_id, book_qty, counted_qty, unit_cost)
  SELECT c.id, k.id, 0, 10, 0
  FROM stock_counts c CROSS JOIN skus k WHERE c.count_no = 'PD001401' AND k.code = 'S0014'
$sql$, '0014_sci_unit_cost_positive');

INSERT INTO stock_count_items (count_id, sku_id, book_qty, reserved_qty_snapshot, counted_qty)
SELECT c.id, k.id, 100, 30, 20
FROM stock_counts c CROSS JOIN skus k WHERE c.count_no = 'PD001401' AND k.code = 'S0014';

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO stock_count_items (count_id, sku_id, book_qty)
  SELECT c.id, k.id, 100
  FROM stock_counts c CROSS JOIN skus k WHERE c.count_no = 'PD001401' AND k.code = 'S0014'
$sql$, '0014_sci_one_line_per_sku');

-- ---------- 3) 缺货工单六态 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_shortage_tickets (order_id, warehouse_id, sku_id, shortage_qty, status)
  SELECT 1, w.id, k.id, 10, 'pending'
  FROM warehouses w CROSS JOIN skus k WHERE w.code = 'W0014A' AND k.code = 'S0014'
$sql$, '0014_sst_status_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_shortage_tickets (order_id, warehouse_id, sku_id, shortage_qty)
  SELECT 1, w.id, k.id, 0
  FROM warehouses w CROSS JOIN skus k WHERE w.code = 'W0014A' AND k.code = 'S0014'
$sql$, '0014_sst_qty_positive');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO stock_shortage_tickets (order_id, warehouse_id, sku_id, shortage_qty)
  SELECT 999999999, w.id, k.id, 10
  FROM warehouses w CROSS JOIN skus k WHERE w.code = 'W0014A' AND k.code = 'S0014'
$sql$, '0014_sst_order_fk');

SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'stock_shortage_tickets'::regclass
             AND conname = 'ck_sst_resolved'),
  '0014_sst_resolved_constraint_present');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_shortage_tickets (order_id, warehouse_id, sku_id, shortage_qty, status)
  SELECT 1, w.id, k.id, 10, 'resolved_reduce'
  FROM warehouses w CROSS JOIN skus k WHERE w.code = 'W0014A' AND k.code = 'S0014'
$sql$, '0014_sst_resolved_requires_resolved_at');

-- ---------- 4) 调拨单五态与在途护栏 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfers (transfer_no, from_warehouse_id, to_warehouse_id, business_date)
  SELECT 'DB001499', a.id, a.id, DATE '2026-12-21'
  FROM warehouses a WHERE a.code = 'W0014A'
$sql$, '0014_transfer_same_warehouse');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfers (transfer_no, from_warehouse_id, to_warehouse_id, business_date, status)
  SELECT 'DB001498', a.id, b.id, DATE '2026-12-21', 'shipping'
  FROM warehouses a CROSS JOIN warehouses b WHERE a.code = 'W0014A' AND b.code = 'W0014B'
$sql$, '0014_transfer_status_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfers (transfer_no, from_warehouse_id, to_warehouse_id, business_date, status)
  SELECT 'DB001497', a.id, b.id, DATE '2026-12-21', 'in_transit'
  FROM warehouses a CROSS JOIN warehouses b WHERE a.code = 'W0014A' AND b.code = 'W0014B'
$sql$, '0014_transfer_out_confirmed_required');

INSERT INTO transfers (transfer_no, from_warehouse_id, to_warehouse_id, business_date, status,
                       out_confirmed_at)
SELECT 'DB001401', a.id, b.id, DATE '2026-12-21', 'in_transit', now()
FROM warehouses a CROSS JOIN warehouses b WHERE a.code = 'W0014A' AND b.code = 'W0014B';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE transfers SET status = 'closed' WHERE transfer_no = 'DB001401'
$sql$, '0014_transfer_closed_requires_variance');

-- ---------- 5) 调拨明细：进度不超调出量 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfer_items (transfer_id, line_no, sku_id, qty)
  SELECT t.id, 1, k.id, 0
  FROM transfers t CROSS JOIN skus k WHERE t.transfer_no = 'DB001401' AND k.code = 'S0014'
$sql$, '0014_transfer_item_qty_positive');

INSERT INTO transfer_items (transfer_id, line_no, sku_id, qty, unit_cost, amount)
SELECT t.id, 1, k.id, 120, 3.25, 390.00
FROM transfers t CROSS JOIN skus k WHERE t.transfer_no = 'DB001401' AND k.code = 'S0014';

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO transfer_items (transfer_id, line_no, sku_id, qty)
  SELECT t.id, 2, k.id, 12
  FROM transfers t CROSS JOIN skus k WHERE t.transfer_no = 'DB001401' AND k.code = 'S0014'
$sql$, '0014_transfer_item_one_line_per_sku');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE transfer_items SET qty_received = 100, qty_variance = 30
  WHERE transfer_id = (SELECT id FROM transfers WHERE transfer_no = 'DB001401')
$sql$, '0014_transfer_item_progress');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE transfer_items SET qty_received = 100
  WHERE transfer_id = (SELECT id FROM transfers WHERE transfer_no = 'DB001401')
$sql$, '0014_transfer_item_partial_receive');

-- ---------- 6) 差异核销形状（loss 必须挂报损单，return 必须挂反向调拨） ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfer_variances (transfer_id, transfer_item_id, kind, qty)
  SELECT t.id, i.id, 'write_off', 20
  FROM transfers t JOIN transfer_items i ON i.transfer_id = t.id
  WHERE t.transfer_no = 'DB001401'
$sql$, '0014_variance_kind_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfer_variances (transfer_id, transfer_item_id, kind, qty, reverse_transfer_id)
  SELECT t.id, i.id, 'loss', 20, t.id
  FROM transfers t JOIN transfer_items i ON i.transfer_id = t.id
  WHERE t.transfer_no = 'DB001401'
$sql$, '0014_variance_loss_rejects_reverse_transfer');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO transfer_variances (transfer_id, transfer_item_id, kind, qty)
  SELECT t.id, i.id, 'return', 0
  FROM transfers t JOIN transfer_items i ON i.transfer_id = t.id
  WHERE t.transfer_no = 'DB001401'
$sql$, '0014_variance_qty_positive');

-- ---------- 7) outbounds 扩展：原因必填 / 来源成对 / 来源唯一 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO outbounds (outbound_no, warehouse_id, kind, status)
  SELECT 'BS001499', w.id, 'loss', 'draft' FROM warehouses w WHERE w.code = 'W0014A'
$sql$, '0014_outbound_loss_reason_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO outbounds (outbound_no, warehouse_id, kind, status, reason)
  SELECT 'BS001498', w.id, 'other', 'draft', '   ' FROM warehouses w WHERE w.code = 'W0014A'
$sql$, '0014_outbound_other_reason_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO outbounds (outbound_no, warehouse_id, kind, status, reason, source_type)
  SELECT 'BS001497', w.id, 'loss', 'draft', '在途丢失', 'transfer_variance'
  FROM warehouses w WHERE w.code = 'W0014A'
$sql$, '0014_outbound_source_pair');

INSERT INTO outbounds (outbound_no, warehouse_id, kind, status, reason, source_type, source_id)
SELECT 'BS001401', w.id, 'loss', 'confirmed', '在途丢失', 'transfer_variance', 9001
FROM warehouses w WHERE w.code = 'W0014A';

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO outbounds (outbound_no, warehouse_id, kind, status, reason, source_type, source_id)
  SELECT 'BS001402', w.id, 'loss', 'confirmed', '在途丢失', 'transfer_variance', 9001
  FROM warehouses w WHERE w.code = 'W0014A'
$sql$, '0014_outbound_source_unique');

INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
SELECT o.id, k.id, 20, 3.25, 65.00
FROM outbounds o CROSS JOIN skus k WHERE o.outbound_no = 'BS001401' AND k.code = 'S0014';

-- 差异核销行（loss 不挂反向调拨；报损单经 source_type/source_id 反向关联）
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO transfer_variances (transfer_id, transfer_item_id, kind, qty, amount, reason)
  SELECT t.id, i.id, 'loss', 20, 65.00, '在途丢失'
  FROM transfers t
  JOIN transfer_items i ON i.transfer_id = t.id
  WHERE t.transfer_no = 'DB001401'
$sql$, '0014_variance_loss_valid');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO outbounds (outbound_no, warehouse_id, kind, status, reason, source_type, source_id)
  SELECT 'BS001403', w.id, 'other', 'draft', '来源类型只允许报损', 'transfer_variance', 9002
  FROM warehouses w WHERE w.code = 'W0014A'
$sql$, '0014_outbound_source_kind_guard');

-- ---------- 8) 视图口径（在途 / 进度 / 损耗单列） ----------
SELECT pg_temp.expect_true(
  (SELECT in_transit_base FROM v_stock_in_transit
    WHERE transfer_no = 'DB001401' AND sku_id = (SELECT id FROM skus WHERE code = 'S0014')) = 20,
  '0014_view_in_transit_math');

SELECT pg_temp.expect_true(
  (SELECT received_base = 100 AND variance_base = 0 AND in_transit_base = 20
     FROM v_transfer_progress WHERE transfer_no = 'DB001401'),
  '0014_view_transfer_progress');

SELECT pg_temp.expect_true(
  (SELECT count(*) = 1 AND sum(loss_qty_base) = 20 FROM v_stock_loss_docs
    WHERE outbound_no = 'BS001401'),
  '0014_view_loss_docs');

-- ---------- 9) 权限：应用角色可写、差异核销只追加 ----------
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'stock_counts', 'INSERT')
  AND has_table_privilege('b2b_app', 'transfer_items', 'UPDATE')
  AND has_table_privilege('b2b_ro', 'v_stock_in_transit', 'SELECT'),
  '0014_app_write_and_ro_read');

SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_app', 'transfer_variances', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'transfer_variances', 'DELETE')
  AND has_table_privilege('b2b_app', 'transfer_variances', 'INSERT'),
  '0014_variance_append_only');

SET ROLE b2b_app;
SELECT pg_temp.expect_sqlstate('42501',
  'UPDATE transfer_variances SET qty = qty + 1', '0014_variance_no_update');
SELECT pg_temp.expect_sqlstate('42501',
  'DELETE FROM transfer_variances', '0014_variance_no_delete');
RESET ROLE;

ROLLBACK;

\echo 'ALL 0014 STOCK OPS ASSERTIONS PASSED'
