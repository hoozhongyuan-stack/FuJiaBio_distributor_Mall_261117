-- =============================================================================
-- 0011 行为断言（M4-03 售后收货与退货回库护栏）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0011_after_sales_receive_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0011 ASSERTIONS PASSED。
-- 口径：只比对 SQLSTATE / 布尔事实。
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

-- 最小种子
INSERT INTO users (openid) VALUES ('o_0011_customer');
INSERT INTO users (openid) VALUES ('o_0011_staff');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH001101' FROM users WHERE openid = 'o_0011_customer';
INSERT INTO customer_levels (name) VALUES ('0011断言等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0011断言公司', '联系人', '13900001111', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH001101' AND l.name = '0011断言等级';
INSERT INTO warehouses (code, name) VALUES ('W0011', '0011断言仓');
INSERT INTO categories (name) VALUES ('0011断言分类');
INSERT INTO products (code, name, category_id)
SELECT 'P001101', '0011断言商品', id FROM categories WHERE name = '0011断言分类';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU001101', '瓶' FROM products WHERE code = 'P001101';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
SELECT id, '箱', 12, 5200 FROM skus WHERE code = 'SKU001101';
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 5200, 5200, now() + interval '30 minutes'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0011断言公司' AND w.code = 'W0011';
INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent, receiver, receiver_phone, receiver_address)
SELECT 'XS001101', q.id, q.customer_id, u.id, 'self', q.warehouse_id, 'cod', 'completed',
       5200, 5200, '联系人', '13900001111', '0011地址'
FROM quotes q
JOIN customers c ON c.id = q.customer_id
JOIN users u ON u.openid = 'o_0011_customer'
WHERE c.company_name = '0011断言公司';
INSERT INTO order_items
  (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
   factor_to_base, qty, base_qty, unit_price_cent, price_source,
   line_amount_cent, net_amount_cent)
SELECT o.id, s.id, su.id, '0011断言商品', '330ml*12', '箱', 12, 1, 12, 5200, 'base', 5200, 5200
FROM orders o, skus s, sku_units su
WHERE o.order_no = 'XS001101' AND s.code = 'SKU001101' AND su.sku_id = s.id;

INSERT INTO after_sales
  (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason,
   reviewed_by, reviewed_at)
SELECT 'AS001101', o.id, o.customer_id, 'return_refund', 'awaiting_goods', 'customer', '退货',
       u.id, now()
FROM orders o CROSS JOIN users u
WHERE o.order_no = 'XS001101' AND u.openid = 'o_0011_staff';
INSERT INTO after_sale_items (after_sale_id, order_item_id, qty, refund_cent)
SELECT a.id, oi.id, 1, 5200
FROM after_sales a JOIN order_items oi ON oi.order_id = a.order_id
WHERE a.after_sale_no = 'AS001101';

-- 1) 退货退款进入 refund_pending 等状态前必须有收货信息
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET status = 'refund_pending' WHERE after_sale_no = 'AS001101'
$sql$, '0011_return_refund_requires_received');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET status = 'refund_pending', received_at = now()
   WHERE after_sale_no = 'AS001101'
$sql$, '0011_refund_pending_received_requires_full_pair');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sales
     SET status = 'refund_pending', received_at = now(),
         received_by = (SELECT id FROM users WHERE openid = 'o_0011_staff'),
         warehouse_id = (SELECT id FROM warehouses WHERE code = 'W0011')
   WHERE after_sale_no = 'AS001101'
$sql$, '0011_return_refund_received_allowed');

-- 2) restock_qty > 0 必须同时有成本单价与回库金额
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sale_items SET received_qty = 1, restock_qty = 1, damage_qty = 0,
         restock_unit_cost = NULL, restock_value = 0
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS001101')
$sql$, '0011_restock_requires_unit_cost_and_value');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sale_items SET received_qty = 1, restock_qty = 1, damage_qty = 0,
         restock_unit_cost = 0, restock_value = 0
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS001101')
$sql$, '0011_restock_zero_cost_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sale_items SET received_qty = 1, restock_qty = 1, damage_qty = 0,
         restock_unit_cost = 3.25, restock_value = 39
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS001101')
$sql$, '0011_restock_with_cost_value_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sale_items SET received_qty = 1, restock_qty = 1, damage_qty = 0,
         restock_unit_cost = 3.25, restock_value = -1
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS001101')
$sql$, '0011_restock_negative_value_rejected');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sale_items SET received_qty = 1, restock_qty = 0, damage_qty = 1,
         restock_unit_cost = NULL, restock_value = 0
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS001101')
$sql$, '0011_damage_only_no_restock_allowed');

-- 3) 约束存在
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'after_sales'::regclass AND conname = 'ck_after_sale_return_received')
  AND EXISTS (SELECT 1 FROM pg_constraint
               WHERE conrelid = 'after_sale_items'::regclass AND conname = 'ck_asi_restock_cost_required'),
  '0011_constraints_exist'
);

ROLLBACK;

\echo ALL 0011 ASSERTIONS PASSED
