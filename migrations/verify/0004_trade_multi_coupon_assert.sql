-- =============================================================================
-- 0004 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0004_trade_multi_coupon_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0004 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE 或布尔事实，不匹配错误文案（locale 不同会失效）。
--
-- 覆盖：quotes.version_hash、payments 一单在途唯一、notifications 去重键与节点闭集、
--       notification_untouched 唯一键、order_coupons 多券/同活动券唯一/顺序唯一/金额约束、
--       0001 单券唯一索引已替换为非唯一部分索引、运行账号权限。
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

-- ---------- 种子：客户 / 仓库 / 报价 / 订单 / 券 ----------
INSERT INTO users (openid) VALUES ('o_0004_customer');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH000401' FROM users WHERE openid = 'o_0004_customer';

INSERT INTO customer_levels (name) VALUES ('0004断言等级');

INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status, online_pay_enabled)
SELECT i.id, l.id, '0004断言公司', '李四', '13900000404', 'approved', true
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH000401' AND l.name = '0004断言等级';

INSERT INTO warehouses (code, name) VALUES ('M2W', 'M2断言仓')
ON CONFLICT (code) DO NOTHING;

INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at, version_hash)
SELECT c.id, 'self', w.id, 100000, 100000, now() + interval '30 minutes', 'hash-0004-1'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0004断言公司' AND w.code = 'M2W';

INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at, version_hash)
SELECT c.id, 'self', w.id, 120000, 120000, now() + interval '30 minutes', 'hash-0004-2'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0004断言公司' AND w.code = 'M2W';

INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent,
   receiver, receiver_phone, receiver_address)
SELECT 'XS000401', q.id, c.id, u.id, 'self', q.warehouse_id,
       'online', 'pending_payment', q.goods_amount_cent, q.payable_cent,
       '李四', '13900000404', '深圳市南山区'
FROM quotes q
JOIN customers c ON c.company_name = '0004断言公司'
JOIN users u ON u.openid = 'o_0004_customer'
WHERE q.version_hash = 'hash-0004-1';

INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent,
   receiver, receiver_phone, receiver_address)
SELECT 'XS000402', q.id, c.id, u.id, 'self', q.warehouse_id,
       'online', 'pending_payment', q.goods_amount_cent, q.payable_cent,
       '李四', '13900000404', '深圳市南山区'
FROM quotes q
JOIN customers c ON c.company_name = '0004断言公司'
JOIN users u ON u.openid = 'o_0004_customer'
WHERE q.version_hash = 'hash-0004-2';

INSERT INTO coupons (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, valid_from, valid_to, status)
VALUES
  ('0004满减券', 'threshold', 1000, 5000, 10, 8, now() - interval '1 day', now() + interval '10 days', 'active'),
  ('0004无门槛券', 'no_threshold', 500, 0, 10, 9, now() - interval '1 day', now() + interval '10 days', 'active');

-- 同一活动券两张实例（多券下允许；同一订单仍只许用一张）
INSERT INTO coupon_instances (coupon_id, customer_id, source, expires_at)
SELECT cp.id, c.id, 'self', now() + interval '10 days'
FROM coupons cp CROSS JOIN customers c
WHERE cp.name = '0004满减券' AND c.company_name = '0004断言公司';
INSERT INTO coupon_instances (coupon_id, customer_id, source, expires_at)
SELECT cp.id, c.id, 'self', now() + interval '10 days'
FROM coupons cp CROSS JOIN customers c
WHERE cp.name = '0004满减券' AND c.company_name = '0004断言公司';
INSERT INTO coupon_instances (coupon_id, customer_id, source, expires_at)
SELECT cp.id, c.id, 'self', now() + interval '10 days'
FROM coupons cp CROSS JOIN customers c
WHERE cp.name = '0004无门槛券' AND c.company_name = '0004断言公司';

-- ---------- T1 报价版本摘要 ----------
SELECT pg_temp.expect_true(
  (SELECT is_nullable = 'NO'
     FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'quotes' AND column_name = 'version_hash'),
  'T1a_quotes_version_hash_not_null'
);

SELECT pg_temp.expect_true(
  (SELECT count(*) = 2 FROM quotes WHERE version_hash LIKE 'hash-0004-%'),
  'T1b_quotes_version_hash_written'
);

-- ---------- T2 一单最多一笔在途支付 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no)
  SELECT 'PAY000401', id, 'wechat', 100000, 'created', 'B2B000401'
  FROM orders WHERE order_no = 'XS000401'
$sql$, 'T2a_first_inflight_payment_allowed');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no)
  SELECT 'PAY000402', id, 'wechat', 100000, 'pending', 'B2B000402'
  FROM orders WHERE order_no = 'XS000401'
$sql$, 'T2b_second_inflight_payment_rejected');

-- 失败单不占在途名额，允许并存（前端可重新发起）
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no)
  SELECT 'PAY000403', id, 'wechat', 100000, 'failed', 'B2B000403'
  FROM orders WHERE order_no = 'XS000401'
$sql$, 'T2c_failed_payment_does_not_hold_inflight_slot');

SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ux_payments_inflight'
       AND indexdef ILIKE '%UNIQUE INDEX%' AND indexdef ILIKE '%WHERE (status%'
  ),
  'T2d_inflight_index_is_partial_unique'
);

-- ---------- T3 通知：去重键与节点闭集 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notifications (customer_id, user_id, node, order_id, channel, title, dedupe_key)
  SELECT c.id, u.id, 'order_submitted', o.id, 'inapp', '订单已提交', 'order_submitted:XS000401'
  FROM customers c CROSS JOIN users u CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND u.openid = 'o_0004_customer' AND o.order_no = 'XS000401'
$sql$, 'T3a_notification_insert');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO notifications (customer_id, node, order_id, channel, title, dedupe_key)
  SELECT c.id, 'order_submitted', o.id, 'inapp', '订单已提交', 'order_submitted:XS000401'
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND o.order_no = 'XS000401'
$sql$, 'T3b_notification_dedupe_key_unique');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO notifications (customer_id, node, order_id, channel, title, dedupe_key)
  SELECT c.id, 'order_submitted', o.id, 'sms', '订单已提交', 'order_submitted:XS000402'
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND o.order_no = 'XS000402'
$sql$, 'T3c_notification_channel_closed_set');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO notifications (customer_id, node, order_id, channel, title, dedupe_key)
  SELECT c.id, 'refund_succeeded', o.id, 'inapp', '已退款', 'refund:XS000402'
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND o.order_no = 'XS000402'
$sql$, 'T3d_notification_node_closed_set');

-- ---------- T4 未触达留痕 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notification_untouched (customer_id, node, order_id, reason)
  SELECT c.id, 'payment_succeeded', o.id, '用户未订阅'
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND o.order_no = 'XS000401'
$sql$, 'T4a_untouched_insert');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO notification_untouched (customer_id, node, order_id, reason)
  SELECT c.id, 'payment_succeeded', o.id, '重复记录'
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND o.order_no = 'XS000401'
$sql$, 'T4b_untouched_unique_per_customer_node_order');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO notification_untouched (customer_id, node, order_id, reason)
  SELECT c.id, 'payment_succeeded', o.id, '   '
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0004断言公司' AND o.order_no = 'XS000402'
$sql$, 'T4c_untouched_reason_not_blank');

-- ---------- T5 订单券：多券叠加 + 同一活动券限一张 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
  SELECT o.id, ci.id, ci.coupon_id, 1000, 800, 1
  FROM orders o, coupon_instances ci, coupons cp
  WHERE o.order_no = 'XS000401' AND cp.name = '0004满减券' AND ci.coupon_id = cp.id
  ORDER BY ci.id
  LIMIT 1
$sql$, 'T5a_first_coupon_on_order');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
  SELECT o.id, ci.id, ci.coupon_id, 500, 300, 2
  FROM orders o, coupon_instances ci, coupons cp
  WHERE o.order_no = 'XS000401' AND cp.name = '0004无门槛券' AND ci.coupon_id = cp.id
$sql$, 'T5b_multiple_coupons_on_one_order_allowed');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
  SELECT o.id, ci.id, ci.coupon_id, 1000, 900, 3
  FROM orders o, coupon_instances ci, coupons cp
  WHERE o.order_no = 'XS000401' AND cp.name = '0004满减券' AND ci.coupon_id = cp.id
  ORDER BY ci.id
  OFFSET 1
  LIMIT 1
$sql$, 'T5c_same_coupon_twice_on_one_order_rejected');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
  SELECT o.id, ci.id, ci.coupon_id, 1000, 900, 1
  FROM orders o, coupon_instances ci, coupons cp
  WHERE o.order_no = 'XS000401' AND cp.name = '0004满减券' AND ci.coupon_id = cp.id
  ORDER BY ci.id
  LIMIT 1
$sql$, 'T5d_same_sort_no_rejected');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
  SELECT o2.id, oc.coupon_instance_id, oc.coupon_id, oc.face_cent, oc.discount_cent, 1
  FROM orders o2, order_coupons oc
  WHERE o2.order_no = 'XS000402'
    AND oc.order_id = (SELECT id FROM orders WHERE order_no = 'XS000401')
  ORDER BY oc.id
  LIMIT 1
$sql$, 'T5e_coupon_instance_cannot_serve_two_orders');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
  SELECT o.id, ci.id, ci.coupon_id, 1000, 1200, 1
  FROM orders o, coupon_instances ci, coupons cp
  WHERE o.order_no = 'XS000402' AND cp.name = '0004满减券' AND ci.coupon_id = cp.id
  ORDER BY ci.id
  OFFSET 1
  LIMIT 1
$sql$, 'T5f_discount_share_cannot_exceed_face_value');

-- ---------- T6 单券唯一索引已替换 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE coupon_instances
     SET status = 'occupied',
         occupied_order_id = (SELECT id FROM orders WHERE order_no = 'XS000401')
   WHERE id IN (
     SELECT coupon_instance_id FROM order_coupons
      WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000401'))
$sql$, 'T6a_two_instances_may_occupy_same_order');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE coupon_instances
     SET status = 'used',
         used_order_id = (SELECT id FROM orders WHERE order_no = 'XS000401')
   WHERE id IN (
     SELECT coupon_instance_id FROM order_coupons
      WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000401'))
$sql$, 'T6b_two_instances_may_be_used_by_same_order');

SELECT pg_temp.expect_true(
  NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public'
       AND indexname IN ('ux_coupon_instance_occupied_order', 'ux_coupon_instance_used_order')
  ),
  'T6c_old_single_coupon_unique_indexes_dropped'
);

SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ix_coupon_instances_occupied_order'
       AND indexdef NOT ILIKE '%UNIQUE INDEX%'
  ) AND EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ix_coupon_instances_used_order'
       AND indexdef NOT ILIKE '%UNIQUE INDEX%'
  ),
  'T6d_replacement_indexes_are_not_unique'
);

-- ---------- T7 运行账号权限 ----------
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'order_coupons', 'INSERT'),
  'T7a_b2b_app_can_write_order_coupons'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'notifications', 'UPDATE'),
  'T7b_b2b_app_can_update_notification_status'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'notifications', 'SELECT'),
  'T7c_b2b_ro_can_read_notifications'
);
SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_app', 'audit_logs', 'UPDATE'),
  'T7d_audit_logs_remains_append_only'
);

ROLLBACK;

\echo ALL 0004 ASSERTIONS PASSED
