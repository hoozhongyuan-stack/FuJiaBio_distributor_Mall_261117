-- =============================================================================
-- 0010 行为断言（M4-02 售后审核约束与索引）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0010_after_sales_review_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0010 ASSERTIONS PASSED。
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

-- 最小种子：客户 / 仓 / 订单 / 售后单 / 明细
INSERT INTO users (openid) VALUES ('o_0010_customer');
INSERT INTO users (openid) VALUES ('o_0010_staff');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH001001' FROM users WHERE openid = 'o_0010_customer';
INSERT INTO customer_levels (name) VALUES ('0010断言等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0010断言公司', '联系人', '13900001010', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH001001' AND l.name = '0010断言等级';
INSERT INTO warehouses (code, name) VALUES ('W0010', '0010断言仓');
INSERT INTO categories (name) VALUES ('0010断言分类');
INSERT INTO products (code, name, category_id)
SELECT 'P001001', '0010断言商品', id FROM categories WHERE name = '0010断言分类';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU001001', '瓶' FROM products WHERE code = 'P001001';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
SELECT id, '箱', 12, 5200 FROM skus WHERE code = 'SKU001001';
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 5200, 5200, now() + interval '30 minutes'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0010断言公司' AND w.code = 'W0010';
INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent, receiver, receiver_phone, receiver_address)
SELECT 'XS001001', q.id, q.customer_id, u.id, 'self', q.warehouse_id, 'cod', 'completed',
       5200, 5200, '联系人', '13900001010', '0010地址'
FROM quotes q
JOIN customers c ON c.id = q.customer_id
JOIN users u ON u.openid = 'o_0010_customer'
WHERE c.company_name = '0010断言公司';
INSERT INTO order_items
  (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
   factor_to_base, qty, base_qty, unit_price_cent, price_source,
   line_amount_cent, net_amount_cent)
SELECT o.id, s.id, su.id, '0010断言商品', '330ml*12', '箱', 12, 1, 12, 5200, 'base', 5200, 5200
FROM orders o, skus s, sku_units su
WHERE o.order_no = 'XS001001' AND s.code = 'SKU001001' AND su.sku_id = s.id;

INSERT INTO after_sales (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason)
SELECT 'AS001001', o.id, o.customer_id, 'return_refund', 'pending_review', 'customer', '原因'
FROM orders o WHERE o.order_no = 'XS001001';

-- 1) reviewed_by / reviewed_at 必须成对出现（双向）
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET reviewed_at = now() WHERE after_sale_no = 'AS001001'
$sql$, '0010_reviewed_at_requires_reviewed_by');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales
     SET reviewed_by = (SELECT id FROM users WHERE openid = 'o_0010_staff')
   WHERE after_sale_no = 'AS001001'
$sql$, '0010_reviewed_by_requires_reviewed_at');

-- 2) pending_review 不得已有审核人/审核时间
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales
     SET reviewed_by = (SELECT id FROM users WHERE openid = 'o_0010_staff'),
         reviewed_at = now()
   WHERE after_sale_no = 'AS001001'
$sql$, '0010_pending_review_cannot_be_reviewed');

-- 3) approved / awaiting_goods / rejected ⇒ reviewed_by + reviewed_at 非空
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET status = 'approved' WHERE after_sale_no = 'AS001001'
$sql$, '0010_approved_requires_reviewer_and_time');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET status = 'awaiting_goods' WHERE after_sale_no = 'AS001001'
$sql$, '0010_awaiting_goods_requires_reviewer_and_time');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales
     SET status = 'rejected', reject_reason = '材料不全'
   WHERE after_sale_no = 'AS001001'
$sql$, '0010_rejected_requires_reviewer_and_time');

-- 3b) rejected 必须有非空理由（审核人/时间已满足时仍校验理由）
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales
     SET status = 'rejected', reject_reason = NULL,
         reviewed_by = (SELECT id FROM users WHERE openid = 'o_0010_staff'),
         reviewed_at = now()
   WHERE after_sale_no = 'AS001001'
$sql$, '0010_rejected_requires_reason');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales
     SET status = 'rejected', reject_reason = '   ',
         reviewed_by = (SELECT id FROM users WHERE openid = 'o_0010_staff'),
         reviewed_at = now()
   WHERE after_sale_no = 'AS001001'
$sql$, '0010_rejected_blank_reason');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sales
     SET status = 'rejected', reject_reason = '材料不全',
         reviewed_by = (SELECT id FROM users WHERE openid = 'o_0010_staff'),
         reviewed_at = now()
   WHERE after_sale_no = 'AS001001'
$sql$, '0010_rejected_with_reason_and_reviewer_allowed');

-- 4) 客诉代发起必须有 initiator_id
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO after_sales
    (after_sale_no, order_id, customer_id, kind, status, initiated_by, initiated_channel,
     is_complaint, reason)
  SELECT 'AS001002', o.id, o.customer_id, 'refund_only', 'pending_review',
         'staff', 'admin', true, '客诉'
  FROM orders o WHERE o.order_no = 'XS001001'
$sql$, '0010_complaint_requires_initiator');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO after_sales
    (after_sale_no, order_id, customer_id, kind, status, initiated_by, initiated_channel,
     is_complaint, reason, initiator_id)
  SELECT 'AS001003', o.id, o.customer_id, 'refund_only', 'pending_review',
         'staff', 'admin', true, '客诉', u.id
  FROM orders o CROSS JOIN users u
  WHERE o.order_no = 'XS001001' AND u.openid = 'o_0010_staff'
$sql$, '0010_complaint_with_initiator_allowed');

-- 5) 索引存在
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes WHERE schemaname = 'public' AND indexname = 'ix_after_sales_customer_created')
  AND EXISTS (SELECT 1 FROM pg_indexes WHERE schemaname = 'public' AND indexname = 'ix_after_sale_items_order_item'),
  '0010_indexes_exist'
);

ROLLBACK;

\echo ALL 0010 ASSERTIONS PASSED
