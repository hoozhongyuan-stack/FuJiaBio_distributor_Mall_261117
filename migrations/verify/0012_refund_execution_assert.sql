-- =============================================================================
-- 0012 行为断言（M4-04 退款执行护栏）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0012_refund_execution_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0012 ASSERTIONS PASSED。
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

-- 最小种子（用户/订单/退款单）
INSERT INTO users (openid) VALUES ('o_0012_customer');
INSERT INTO users (openid) VALUES ('o_0012_staff');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH001201' FROM users WHERE openid = 'o_0012_customer';
INSERT INTO customer_levels (name) VALUES ('0012断言等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0012断言公司', '联系人', '13900001212', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH001201' AND l.name = '0012断言等级';
INSERT INTO warehouses (code, name) VALUES ('W0012', '0012断言仓');
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 5200, 5200, now() + interval '30 minutes'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0012断言公司' AND w.code = 'W0012';
INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent, paid_cent,
   receiver, receiver_phone, receiver_address)
SELECT 'XS001201', q.id, q.customer_id, u.id, 'self', q.warehouse_id, 'cod', 'completed',
       5200, 5200, 5200, '联系人', '13900001212', '0012地址'
FROM quotes q
JOIN customers c ON c.id = q.customer_id
JOIN users u ON u.openid = 'o_0012_customer'
WHERE c.company_name = '0012断言公司';
INSERT INTO refunds
  (refund_no, order_id, amount_cent, channel, status, out_refund_no)
SELECT 'TK001201', o.id, 5200, 'wechat', 'pending', 'B2BTK001201'
FROM orders o WHERE o.order_no = 'XS001201';

-- 1) 失败原因不得为空白（NULL 允许，兼容 0009 既有断言与历史行）
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refunds SET status = 'failed', fail_reason = '   ' WHERE refund_no = 'TK001201'
$sql$, '0012_failed_blank_reason_rejected');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE refunds SET status = 'failed', fail_reason = NULL WHERE refund_no = 'TK001201'
$sql$, '0012_failed_null_reason_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE refunds SET status = 'failed', fail_reason = 'CLOSED' WHERE refund_no = 'TK001201'
$sql$, '0012_failed_with_reason_allowed');

-- 2) 退款通知处理形状：received 必须未处理，其余结论必须有 processed_at
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO refund_notifications (notification_key, out_refund_no, payload_sha256)
  VALUES ('RN0012-1', 'B2BTK001201', repeat('a', 64))
$sql$, '0012_notification_received_default_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO refund_notifications
    (notification_key, out_refund_no, payload_sha256, result, processed_at)
  VALUES ('RN0012-2', 'B2BTK001201', repeat('b', 64), 'applied', NULL)
$sql$, '0012_notification_applied_requires_processed_at');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refund_notifications SET result = 'applied' WHERE notification_key = 'RN0012-1'
$sql$, '0012_notification_received_cannot_clear_processed_at');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE refund_notifications SET result = 'applied', processed_at = now()
   WHERE notification_key = 'RN0012-1'
$sql$, '0012_notification_processed_after_finish_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refund_notifications SET result = 'received', processed_at = now()
   WHERE notification_key = 'RN0012-1'
$sql$, '0012_notification_received_with_processed_at_rejected');

-- 3) 索引与约束存在
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'refunds'::regclass
             AND conname = 'ck_refunds_fail_reason_not_blank')
  AND EXISTS (SELECT 1 FROM pg_constraint
               WHERE conrelid = 'refund_notifications'::regclass
                 AND conname = 'ck_refund_notifications_processed_shape')
  AND EXISTS (SELECT 1 FROM pg_indexes
               WHERE schemaname = 'public' AND indexname = 'ix_refunds_order_created'),
  '0012_constraints_and_index_exist'
);

ROLLBACK;

\echo ALL 0012 ASSERTIONS PASSED
