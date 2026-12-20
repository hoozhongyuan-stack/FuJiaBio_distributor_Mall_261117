-- =============================================================================
-- 0013 行为断言（M4-07 采购与供应商护栏）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0013_purchase_assert.sql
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

-- 最小种子（操作员 / 商品 / 仓库 / 供应商）
INSERT INTO users (openid) VALUES ('o_0013_buyer');
INSERT INTO categories (name) VALUES ('0013断言分类');
INSERT INTO products (code, name, category_id, status)
SELECT 'P0013', '0013断言商品', id, 'on' FROM categories WHERE name = '0013断言分类';
INSERT INTO skus (product_id, code, spec_text, base_unit)
SELECT id, 'S0013', '330ml*12', '瓶' FROM products WHERE code = 'P0013';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
SELECT id, '箱', 12, 5200 FROM skus WHERE code = 'S0013';
INSERT INTO warehouses (code, name) VALUES ('W0013', '0013断言仓');
INSERT INTO suppliers (code, name) VALUES ('SUP0013', '0013断言供应商');

-- 0) 供应商状态闭集
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE suppliers SET status = 'paused' WHERE code = 'SUP0013'
$sql$, '0013_supplier_status_enum');

-- 1) 采购单：100 箱 × 36 元 = 360000 分（1 箱 = 12 瓶）
INSERT INTO purchase_orders (po_no, supplier_id, warehouse_id, business_date, status, total_amount_cent)
SELECT 'CG001301', s.id, w.id, DATE '2026-12-20', 'submitted', 360000
FROM suppliers s CROSS JOIN warehouses w
WHERE s.code = 'SUP0013' AND w.code = 'W0013';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO purchase_order_items (po_id, line_no, sku_id, sku_unit_id, qty_ordered,
                                    factor_snapshot, qty_base_ordered, unit_price_cent, amount_cent)
  SELECT p.id, 1, k.id, u.id, 100, 12, 999, 3600, 360000
  FROM purchase_orders p CROSS JOIN skus k CROSS JOIN sku_units u
  WHERE p.po_no = 'CG001301' AND k.code = 'S0013' AND u.sku_id = k.id
$sql$, '0013_poi_base_identity');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO purchase_order_items (po_id, line_no, sku_id, sku_unit_id, qty_ordered,
                                    factor_snapshot, qty_base_ordered, unit_price_cent, amount_cent)
  SELECT p.id, 1, k.id, u.id, 100, 12, 1200, 3600, 359999
  FROM purchase_orders p CROSS JOIN skus k CROSS JOIN sku_units u
  WHERE p.po_no = 'CG001301' AND k.code = 'S0013' AND u.sku_id = k.id
$sql$, '0013_poi_amount_identity');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO purchase_order_items (po_id, line_no, sku_id, sku_unit_id, qty_ordered,
                                    factor_snapshot, qty_base_ordered, unit_price_cent, amount_cent,
                                    qty_received_base)
  SELECT p.id, 1, k.id, u.id, 100, 12, 1200, 3600, 360000, 1300
  FROM purchase_orders p CROSS JOIN skus k CROSS JOIN sku_units u
  WHERE p.po_no = 'CG001301' AND k.code = 'S0013' AND u.sku_id = k.id
$sql$, '0013_poi_progress_over_receipt');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO purchase_order_items (po_id, line_no, sku_id, sku_unit_id, qty_ordered,
                                    factor_snapshot, qty_base_ordered, unit_price_cent, amount_cent)
  SELECT p.id, 1, k.id, u.id, 100, 12, 1200, 3600, 360000
  FROM purchase_orders p CROSS JOIN skus k CROSS JOIN sku_units u
  WHERE p.po_no = 'CG001301' AND k.code = 'S0013' AND u.sku_id = k.id
$sql$, '0013_poi_valid');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO purchase_order_items (po_id, line_no, sku_id, sku_unit_id, qty_ordered,
                                    factor_snapshot, qty_base_ordered, unit_price_cent, amount_cent)
  SELECT p.id, 2, k.id, u.id, 1, 12, 12, 3600, 3600
  FROM purchase_orders p CROSS JOIN skus k CROSS JOIN sku_units u
  WHERE p.po_no = 'CG001301' AND k.code = 'S0013' AND u.sku_id = k.id
$sql$, '0013_poi_same_unit_once');

-- 关闭必须填原因；取消必须落 cancelled_at
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE purchase_orders SET status = 'closed', close_reason = '  ' WHERE po_no = 'CG001301'
$sql$, '0013_po_close_reason_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE purchase_orders SET status = 'cancelled' WHERE po_no = 'CG001301'
$sql$, '0013_po_cancelled_at_required');

-- 2) 入库单与明细
INSERT INTO purchase_receipts (receipt_no, po_id, supplier_id, warehouse_id, business_date,
                               status, total_qty_base, total_amount_cent)
SELECT 'RK001301', p.id, p.supplier_id, p.warehouse_id, DATE '2026-12-20', 'draft', 360, 108000
FROM purchase_orders p WHERE p.po_no = 'CG001301';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO purchase_receipt_items (receipt_id, po_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
  SELECT r.id, i.id, i.sku_id, 360, 300, 108001
  FROM purchase_receipts r CROSS JOIN purchase_order_items i
  WHERE r.receipt_no = 'RK001301' AND i.po_id = r.po_id
$sql$, '0013_pri_amount_identity');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO purchase_receipt_items (receipt_id, po_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
  SELECT r.id, i.id, i.sku_id, 360, 300, 108000
  FROM purchase_receipts r CROSS JOIN purchase_order_items i
  WHERE r.receipt_no = 'RK001301' AND i.po_id = r.po_id
$sql$, '0013_pri_valid');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO purchase_receipt_items (receipt_id, po_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
  SELECT r.id, i.id, i.sku_id, 12, 300, 3600
  FROM purchase_receipts r CROSS JOIN purchase_order_items i
  WHERE r.receipt_no = 'RK001301' AND i.po_id = r.po_id
$sql$, '0013_pri_one_line_per_po_item');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE purchase_receipts SET status = 'confirmed' WHERE receipt_no = 'RK001301'
$sql$, '0013_receipt_confirmed_shape');

-- 3) 退货单与明细
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO purchase_returns (return_no, receipt_id, supplier_id, warehouse_id, business_date, reason)
  SELECT 'TH001399', r.id, r.supplier_id, r.warehouse_id, DATE '2026-12-20', '   '
  FROM purchase_receipts r WHERE r.receipt_no = 'RK001301'
$sql$, '0013_return_reason_required');

INSERT INTO purchase_returns (return_no, receipt_id, supplier_id, warehouse_id, business_date,
                              status, total_qty_base, total_amount_cent, reason)
SELECT 'TH001301', r.id, r.supplier_id, r.warehouse_id, DATE '2026-12-20', 'draft', 12, 3600, '质量问题'
FROM purchase_receipts r WHERE r.receipt_no = 'RK001301';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO purchase_return_items (return_id, receipt_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
  SELECT t.id, ri.id, ri.sku_id, 12, 300, 3599
  FROM purchase_returns t CROSS JOIN purchase_receipt_items ri
  WHERE t.return_no = 'TH001301' AND ri.receipt_id = t.receipt_id
$sql$, '0013_preti_amount_identity');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO purchase_return_items (return_id, receipt_item_id, sku_id, qty_base, unit_price_cent, amount_cent)
  SELECT t.id, ri.id, ri.sku_id, 12, 300, 3600
  FROM purchase_returns t CROSS JOIN purchase_receipt_items ri
  WHERE t.return_no = 'TH001301' AND ri.receipt_id = t.receipt_id
$sql$, '0013_preti_valid');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE purchase_receipt_items SET qty_returned_base = qty_base + 1
  WHERE receipt_id = (SELECT id FROM purchase_receipts WHERE receipt_no = 'RK001301')
$sql$, '0013_pri_returned_le_qty');

-- 4) 供应商付款 / 收回退款
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_payments (payment_no, supplier_id, kind, amount_cent, business_date, method)
  SELECT 'FK001399', s.id, 'payment', 0, DATE '2026-12-20', 'bank'
  FROM suppliers s WHERE s.code = 'SUP0013'
$sql$, '0013_payment_amount_positive');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_payments (payment_no, supplier_id, kind, amount_cent, business_date, method)
  SELECT 'FK001398', s.id, 'transfer', 100, DATE '2026-12-20', 'bank'
  FROM suppliers s WHERE s.code = 'SUP0013'
$sql$, '0013_payment_kind_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_payments (payment_no, supplier_id, kind, amount_cent, business_date, method)
  SELECT 'FK001397', s.id, 'payment', 100, DATE '2026-12-20', 'wechat'
  FROM suppliers s WHERE s.code = 'SUP0013'
$sql$, '0013_payment_method_enum');

INSERT INTO supplier_payments (payment_no, supplier_id, kind, amount_cent, business_date, method, status)
SELECT 'FK001301', s.id, 'payment', 200000, DATE '2026-12-20', 'bank', 'draft'
FROM suppliers s WHERE s.code = 'SUP0013';
INSERT INTO supplier_payments (payment_no, supplier_id, kind, amount_cent, business_date, method, status)
SELECT 'FK001302', s.id, 'supplier_refund', 360, DATE '2026-12-20', 'bank', 'draft'
FROM suppliers s WHERE s.code = 'SUP0013';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE supplier_payments SET status = 'confirmed' WHERE payment_no = 'FK001301'
$sql$, '0013_payment_confirmed_shape');

-- 5) 往来台账：符号约束、唯一来源、只追加
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id)
  SELECT s.id, DATE '2026-12-20', 'receipt', -100, 'purchase_receipt', 999901
  FROM suppliers s WHERE s.code = 'SUP0013'
$sql$, '0013_ledger_receipt_positive');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id)
  SELECT s.id, DATE '2026-12-20', 'payment', 100, 'supplier_payment', 999902
  FROM suppliers s WHERE s.code = 'SUP0013'
$sql$, '0013_ledger_payment_negative');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id)
  SELECT s.id, DATE '2026-12-20', 'adjustment', 0, 'manual', 999903
  FROM suppliers s WHERE s.code = 'SUP0013'
$sql$, '0013_ledger_amount_nonzero');

INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
SELECT s.id, DATE '2026-12-20', 'receipt', 108000, 'purchase_receipt', r.id, r.receipt_no
FROM suppliers s CROSS JOIN purchase_receipts r
WHERE s.code = 'SUP0013' AND r.receipt_no = 'RK001301';
INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
SELECT s.id, DATE '2026-12-20', 'return', -3600, 'purchase_return', t.id, t.return_no
FROM suppliers s CROSS JOIN purchase_returns t
WHERE s.code = 'SUP0013' AND t.return_no = 'TH001301';
INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
SELECT s.id, DATE '2026-12-20', 'payment', -200000, 'supplier_payment', p.id, p.payment_no
FROM suppliers s CROSS JOIN supplier_payments p
WHERE s.code = 'SUP0013' AND p.payment_no = 'FK001301';
INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
SELECT s.id, DATE '2026-12-20', 'supplier_refund', 360, 'supplier_payment', p.id, p.payment_no
FROM suppliers s CROSS JOIN supplier_payments p
WHERE s.code = 'SUP0013' AND p.payment_no = 'FK001302';

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO supplier_ledger_entries (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
  SELECT s.id, DATE '2026-12-20', 'receipt', 108000, 'purchase_receipt', r.id, r.receipt_no
  FROM suppliers s CROSS JOIN purchase_receipts r
  WHERE s.code = 'SUP0013' AND r.receipt_no = 'RK001301'
$sql$, '0013_ledger_source_once');

SET ROLE b2b_app;
SAVEPOINT append_only;
SELECT pg_temp.expect_sqlstate('42501', $sql$
  UPDATE supplier_ledger_entries SET note = 'tampered' WHERE source_no = 'RK001301'
$sql$, '0013_ledger_append_only');
ROLLBACK TO append_only;
RESET ROLE;

-- 6) 单据状态流水：doc_type 闭集 + 只追加
-- 0014_stock_ops 扩充了 doc_type 闭集（新增库存作业四类），本断言按版本分支：
--   - 仅 0013 的库：'stock_count' 必须被拒（23514，保持原断言）；
--   - 已应用 0014 的库：'stock_count' 必须可写（00000），且闭集外类型仍被拒（23514）。
DO $do$
BEGIN
  IF to_regclass('public.stock_counts') IS NOT NULL THEN
    PERFORM pg_temp.expect_sqlstate('00000', $sql$
      INSERT INTO doc_status_logs (doc_type, doc_id, to_status, event)
      VALUES ('stock_count', 1, 'draft', 'created')
    $sql$, '0013_doc_log_type_extended_by_0014');
    PERFORM pg_temp.expect_sqlstate('23514', $sql$
      INSERT INTO doc_status_logs (doc_type, doc_id, to_status, event)
      VALUES ('stock_unknown', 1, 'draft', 'created')
    $sql$, '0013_doc_log_type_closed_set');
  ELSE
    PERFORM pg_temp.expect_sqlstate('23514', $sql$
      INSERT INTO doc_status_logs (doc_type, doc_id, to_status, event)
      VALUES ('stock_count', 1, 'draft', 'created')
    $sql$, '0013_doc_log_type_enum');
  END IF;
END $do$;

-- 供应商启停归属（评审 B1）：doc_type='supplier' 允许，doc_id = suppliers.id
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO doc_status_logs (doc_type, doc_id, from_status, to_status, event)
  SELECT 'supplier', id, 'active', 'disabled', 'supplier_status_changed'
  FROM suppliers WHERE code = 'SUP0013'
$sql$, '0013_doc_log_supplier_type');

INSERT INTO doc_status_logs (doc_type, doc_id, from_status, to_status, event)
SELECT 'purchase_receipt', id, 'draft', 'confirmed', 'confirm' FROM purchase_receipts
WHERE receipt_no = 'RK001301';

SET ROLE b2b_app;
SAVEPOINT append_only_logs;
SELECT pg_temp.expect_sqlstate('42501', $sql$
  UPDATE doc_status_logs SET to_status = 'tampered'
  WHERE doc_type = 'purchase_receipt'
$sql$, '0013_doc_log_append_only');
ROLLBACK TO append_only_logs;
RESET ROLE;

-- 7) 视图口径：应付余额 = 入库 − 退货 − 付款 + 收回退款（+ 其他）；采购单进度 open = ordered − received − closed
SELECT pg_temp.expect_true(
  (SELECT balance_cent = receipt_cent - return_cent - payment_cent + supplier_refund_cent
             AND receipt_cent = 108000 AND return_cent = 3600
             AND payment_cent = 200000 AND supplier_refund_cent = 360
             AND balance_cent = -95240
     FROM v_supplier_balance WHERE code = 'SUP0013'),
  '0013_supplier_balance_identity');

SELECT pg_temp.expect_true(
  (SELECT ordered_base = 1200 AND received_base = 0 AND closed_base = 0 AND open_base = 1200
     FROM v_purchase_order_progress WHERE po_no = 'CG001301'),
  '0013_purchase_progress_identity');

-- 8) 10 表 + 2 视图齐全
SELECT pg_temp.expect_true(
  to_regclass('public.doc_status_logs') IS NOT NULL
  AND to_regclass('public.suppliers') IS NOT NULL
  AND to_regclass('public.purchase_orders') IS NOT NULL
  AND to_regclass('public.purchase_order_items') IS NOT NULL
  AND to_regclass('public.purchase_receipts') IS NOT NULL
  AND to_regclass('public.purchase_receipt_items') IS NOT NULL
  AND to_regclass('public.purchase_returns') IS NOT NULL
  AND to_regclass('public.purchase_return_items') IS NOT NULL
  AND to_regclass('public.supplier_payments') IS NOT NULL
  AND to_regclass('public.supplier_ledger_entries') IS NOT NULL
  AND to_regclass('public.v_supplier_balance') IS NOT NULL
  AND to_regclass('public.v_purchase_order_progress') IS NOT NULL,
  '0013_purchase_tables_and_views_exist');

ROLLBACK;
\echo ALL 0013 ASSERTIONS PASSED
