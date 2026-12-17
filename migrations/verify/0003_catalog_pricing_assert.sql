-- =============================================================================
-- 0003 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0003_catalog_pricing_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0003 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE 或布尔事实，不匹配错误文案（locale 不同会失效）。
--
-- 覆盖：客户等级启停/排序、商品详情列、客户归属变更记录、邀请不透明 token、
--       拜访打卡只接受现场拍照、跟进 1–500 字、期初导入台账与失败原因、
--       期初库存流水按行幂等、客户期初应收应付、运行账号权限。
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

-- ---------- 种子：账号 / 业务员与客户身份 / 等级 / 分类 / 商品 / 规格 / 单位 ----------
INSERT INTO users (openid) VALUES ('o_0003_sales');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'salesperson', 'YWY000001' FROM users WHERE openid = 'o_0003_sales';

INSERT INTO users (openid, phone) VALUES ('o_0003_customer', '13900000003');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH000001' FROM users WHERE openid = 'o_0003_customer';

INSERT INTO customer_levels (name, discount_bps, sort_no)
VALUES ('断言等级', 900, 10);

INSERT INTO customers (identity_id, level_id, company_name, group_name, contact_name, phone, status)
SELECT i.id, l.id, '断言公司', '断言集团', '张三', '13900000003', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH000001' AND l.name = '断言等级';

INSERT INTO categories (name) VALUES ('断言分类');
INSERT INTO products (code, name, category_id, status)
SELECT 'M0P000001', '断言商品', id, 'on' FROM categories WHERE name = '断言分类';
INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
SELECT id, 'M0S000001', '500ml', '瓶', 0.500, 'on' FROM products WHERE code = 'M0P000001';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty)
SELECT id, '箱', 12, 5200, 1 FROM skus WHERE code = 'M0S000001';
INSERT INTO warehouses (code, name) VALUES ('MAIN', '主仓')
ON CONFLICT (code) DO NOTHING;

-- ---------- T1 客户等级：排序与启停 ----------
SELECT pg_temp.expect_true(
  (SELECT sort_no = 10 AND status = 'active' FROM customer_levels WHERE name = '断言等级'),
  'T1a_level_sort_and_active_defaults'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE customer_levels SET status = 'frozen' WHERE name = '断言等级'
$sql$, 'T1b_level_status_is_closed_set');

-- ---------- T2 商品详情列 ----------
SELECT pg_temp.expect_true(
  (SELECT detail_html = '' AND image_keys = '{}'::text[]
     FROM products WHERE code = 'M0P000001'),
  'T2a_product_detail_defaults'
);

-- ---------- T3 归属变更记录 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO customer_ownership_changes (customer_id, from_salesperson_id, to_salesperson_id, reason)
  SELECT c.id, NULL, s.id, '审核通过时分配业务员'
  FROM customers c CROSS JOIN identities s
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001'
$sql$, 'T3a_ownership_change_insert');

-- 原归属与目标相同不是一次「变更」，库层直接拒绝。
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO customer_ownership_changes (customer_id, from_salesperson_id, to_salesperson_id, reason)
  SELECT c.id, s.id, s.id, '原地转移'
  FROM customers c CROSS JOIN identities s
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001'
$sql$, 'T3b_no_op_transfer_rejected');

-- ---------- T4 邀请：不透明 token ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target)
  SELECT 'opaque-token-1', id, 'home' FROM identities WHERE code = 'YWY000001'
$sql$, 'T4a_invite_insert');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target)
  SELECT 'opaque-token-1', id, 'home' FROM identities WHERE code = 'YWY000001'
$sql$, 'T4b_invite_token_unique');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target)
  SELECT 'opaque-token-2', id, 'poster' FROM identities WHERE code = 'YWY000001'
$sql$, 'T4c_invite_share_target_closed');

-- ---------- T5 拜访打卡：只允许现场拍照 ----------
INSERT INTO files (storage_key, owner_type, visibility, mime, size_bytes, sha256)
VALUES ('visit/assert.jpg', 'visit_photo', 'private', 'image/jpeg', 1024, 'assert-sha256');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO customer_visit_checkins
    (customer_id, salesperson_id, latitude, longitude, address_text, photo_file_id, source)
  SELECT c.id, s.id, 22.543096, 114.057865, '深圳', f.id, 'camera'
  FROM customers c CROSS JOIN identities s CROSS JOIN files f
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001' AND f.storage_key = 'visit/assert.jpg'
$sql$, 'T5a_camera_checkin_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO customer_visit_checkins
    (customer_id, salesperson_id, latitude, longitude, photo_file_id, source)
  SELECT c.id, s.id, 22.5, 114.0, f.id, 'album'
  FROM customers c CROSS JOIN identities s CROSS JOIN files f
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001' AND f.storage_key = 'visit/assert.jpg'
$sql$, 'T5b_album_source_rejected');

SELECT pg_temp.expect_sqlstate('23502', $sql$
  INSERT INTO customer_visit_checkins
    (customer_id, salesperson_id, latitude, longitude)
  SELECT c.id, s.id, 22.5, 114.0
  FROM customers c CROSS JOIN identities s
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001'
$sql$, 'T5c_photo_is_required');

-- ---------- T6 跟进记录：1–500 字非空 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO customer_follow_ups (customer_id, salesperson_id, content)
  SELECT c.id, s.id, '已加微信，下周寄样'
  FROM customers c CROSS JOIN identities s
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001'
$sql$, 'T6a_follow_up_insert');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO customer_follow_ups (customer_id, salesperson_id, content)
  SELECT c.id, s.id, repeat('字', 501)
  FROM customers c CROSS JOIN identities s
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001'
$sql$, 'T6b_follow_up_max_500');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO customer_follow_ups (customer_id, salesperson_id, content)
  SELECT c.id, s.id, '   '
  FROM customers c CROSS JOIN identities s
  WHERE c.company_name = '断言公司' AND s.code = 'YWY000001'
$sql$, 'T6c_follow_up_not_blank');

-- ---------- T7 期初导入台账 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO import_batches (batch_no, kind, total_rows) VALUES ('IM_ASSERT_1', 'opening_stock', 1)
$sql$, 'T7a_import_batch_insert');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO import_batches (batch_no, kind) VALUES ('IM_ASSERT_BAD', 'unknown')
$sql$, 'T7b_import_kind_closed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO import_rows (batch_id, row_no, payload, status, error_reason)
  SELECT id, 1, '{}'::jsonb, 'failed', NULL FROM import_batches WHERE batch_no = 'IM_ASSERT_1'
$sql$, 'T7c_failed_row_must_have_reason');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO import_rows (batch_id, row_no, payload, status, error_reason)
  SELECT id, 1, '{"sku_code":"M0S000001"}'::jsonb, 'failed', '规格不存在'
  FROM import_batches WHERE batch_no = 'IM_ASSERT_1'
$sql$, 'T7d_failed_row_with_reason');

-- ---------- T8 期初库存流水按导入行幂等 ----------
-- 0001 要求流水的外键必须能找到对应余额行（fk_movements_balance）。
INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value)
SELECT w.id, s.id, 1200, 3900.00000000
FROM warehouses w CROSS JOIN skus s
WHERE w.code = 'MAIN' AND s.code = 'M0S000001';

INSERT INTO stock_movements
  (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, ref_type, ref_id, ref_no)
SELECT w.id, s.id, 'opening', 1200, 3.25, 3900.00000000, 'opening_import_row', 9001, 'IM_ASSERT_1'
FROM warehouses w CROSS JOIN skus s
WHERE w.code = 'MAIN' AND s.code = 'M0S000001';

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO stock_movements
    (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, ref_type, ref_id, ref_no)
  SELECT w.id, s.id, 'opening', 1200, 3.25, 3900.00000000, 'opening_import_row', 9001, 'IM_ASSERT_1'
  FROM warehouses w CROSS JOIN skus s
  WHERE w.code = 'MAIN' AND s.code = 'M0S000001'
$sql$, 'T8a_opening_row_idempotent');

SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE indexname = 'ux_movements_opening_import_row'
       AND indexdef ILIKE '%WHERE (ref_type = %opening_import_row%'
  ),
  'T8b_opening_unique_index_is_partial'
);

-- ---------- T9 客户期初应收应付 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO customer_opening_balances (customer_id, receivable_cent, note)
  SELECT id, 780000, '期初应收' FROM customers WHERE company_name = '断言公司'
$sql$, 'T9a_opening_balance_insert');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO customer_opening_balances (customer_id, receivable_cent)
  SELECT id, 1 FROM customers WHERE company_name = '断言公司'
$sql$, 'T9b_one_balance_per_customer');

-- ---------- T10 运行账号权限 ----------
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'customer_visit_checkins', 'INSERT'),
  'T10a_b2b_app_can_write_visits'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'import_rows', 'INSERT'),
  'T10b_b2b_app_can_write_import_rows'
);
SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_app', 'audit_logs', 'UPDATE'),
  'T10c_audit_logs_remains_append_only'
);

ROLLBACK;

\echo ALL 0003 ASSERTIONS PASSED
