-- =============================================================================
-- 0007 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0007_return_rejection_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0007 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE（23514 / 23505）或布尔事实，不匹配错误文案。
--
-- 覆盖（对应 `0007_return_rejection_kind.sql` 两项）：
--   T1 kind 闭集新增 delivery_rejected_in，未知值仍拒绝
--   T2 回补唯一索引改为 (ref_id, sku_id)：同单同 SKU 重复回补拒绝、同单不同 SKU 允许
--   T3 cancel / shortage 历史 kind 继续可用，且同样受 (ref_id, sku_id) 约束
--   T4 索引定义、列注释与来源区分口径可读
--
-- 注意：断言在事务内执行，结束整体 ROLLBACK，不留测试数据。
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

CREATE OR REPLACE FUNCTION pg_temp.expect_true(
  p_actual boolean,
  p_label  text
) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RAISE NOTICE 'PASS %', p_label;
END $$;

-- ---------- 种子：仓库 / 两个 SKU / 库存行 ----------
INSERT INTO warehouses (code, name, is_default) VALUES ('M3W7', '0007断言仓', false);
INSERT INTO categories (name) VALUES ('0007断言分类');
INSERT INTO products (code, name, category_id)
SELECT 'P000701', '0007断言商品', id FROM categories WHERE name = '0007断言分类';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU000701', '瓶' FROM products WHERE code = 'P000701';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU000702', '瓶' FROM products WHERE code = 'P000701';

INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
SELECT w.id, s.id, 100, 0, 100
FROM warehouses w CROSS JOIN skus s
WHERE w.code = 'M3W7' AND s.code IN ('SKU000701', 'SKU000702');

-- ---------- T1 新增 kind 与闭集 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'delivery_rejected_in', 10, 'return_inbound', 900001
  FROM warehouses w JOIN skus s ON s.code = 'SKU000701'
  WHERE w.code = 'M3W7'
$sql$, 'T1a_delivery_rejected_in_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta)
  SELECT w.id, s.id, 'rejected_return_in', 10
  FROM warehouses w JOIN skus s ON s.code = 'SKU000701'
  WHERE w.code = 'M3W7'
$sql$, 'T1b_unknown_kind_rejected');

-- 0001 的列内联 CHECK（PG 自动名 stock_movements_kind_check）必须已被移除，
-- 只保留具名的 ck_stock_movements_kind，避免双约束并存导致闭集口径漂移。
SELECT pg_temp.expect_true(
  NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'stock_movements'::regclass
       AND conname = 'stock_movements_kind_check'
  ),
  'T1c_legacy_kind_check_removed'
);

SELECT pg_temp.expect_true(
  (SELECT count(*) = 1 FROM pg_constraint
    WHERE conrelid = 'stock_movements'::regclass
      AND contype = 'c'
      AND pg_get_constraintdef(oid) ILIKE '%kind%'
      AND conname IN ('stock_movements_kind_check', 'ck_stock_movements_kind')),
  'T1d_only_named_kind_check_remains'
);

-- ---------- T2 (ref_id, sku_id) 唯一 ----------
SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'delivery_rejected_in', 5, 'return_inbound', 900001
  FROM warehouses w JOIN skus s ON s.code = 'SKU000701'
  WHERE w.code = 'M3W7'
$sql$, 'T2a_same_inbound_same_sku_rejected');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'delivery_rejected_in', 5, 'return_inbound', 900001
  FROM warehouses w JOIN skus s ON s.code = 'SKU000702'
  WHERE w.code = 'M3W7'
$sql$, 'T2b_same_inbound_other_sku_allowed');

SELECT pg_temp.expect_true(
  (SELECT count(*) = 2 FROM stock_movements
    WHERE ref_type = 'return_inbound' AND ref_id = 900001
      AND kind = 'delivery_rejected_in'),
  'T2c_multi_sku_two_rows'
);

-- ---------- T3 历史 kind 继续可用且同受唯一约束 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'cancel_return_in', 3, 'return_inbound', 900002
  FROM warehouses w JOIN skus s ON s.code = 'SKU000701'
  WHERE w.code = 'M3W7'
$sql$, 'T3a_cancel_return_in_still_allowed');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'cancel_return_in', 3, 'return_inbound', 900002
  FROM warehouses w JOIN skus s ON s.code = 'SKU000701'
  WHERE w.code = 'M3W7'
$sql$, 'T3b_cancel_return_in_same_sku_rejected');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'shortage_return_in', 2, 'return_inbound', 900003
  FROM warehouses w JOIN skus s ON s.code = 'SKU000702'
  WHERE w.code = 'M3W7'
$sql$, 'T3c_shortage_return_in_still_allowed');

-- ---------- T4 索引与注释 ----------
SELECT pg_temp.expect_true(
  (SELECT pg_get_indexdef('ux_movements_return_in'::regclass) ILIKE
          '%(ref_id, sku_id)%'
      AND pg_get_indexdef('ux_movements_return_in'::regclass) ILIKE
          '%delivery_rejected_in%'),
  'T4a_index_is_ref_id_sku_id_with_new_kind'
);

SELECT pg_temp.expect_true(
  (SELECT col_description('stock_movements'::regclass,
                          (SELECT attnum FROM pg_attribute
                            WHERE attrelid = 'stock_movements'::regclass
                              AND attname = 'kind')) LIKE '%三者不得混用%'),
  'T4b_kind_comment_distinguishes_sources'
);

ROLLBACK;

\echo ALL 0007 ASSERTIONS PASSED
