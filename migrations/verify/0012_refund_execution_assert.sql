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

-- 最小种子（订单/退款单/凭证文件）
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
INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
VALUES ('0012/voucher.bin', 'private', 'application/pdf', 128, repeat('a', 64));
INSERT INTO refunds
  (refund_no, order_id, amount_cent, channel, status, out_refund_no,
   refund_person, payee)
SELECT 'TK001201', o.id, 5200, 'offline', 'pending', 'B2BTK001201', '退款人', '收款方'
FROM orders o WHERE o.order_no = 'XS001201';

-- 1) 线下退款进入非 pending 前必须有凭证文件（0009 已约束退款人/收款方）
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refunds SET status = 'processing' WHERE refund_no = 'TK001201'
$sql$, '0012_offline_processing_requires_voucher');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE refunds
     SET status = 'processing',
         voucher_file_id = (SELECT id FROM files WHERE storage_key = '0012/voucher.bin')
   WHERE refund_no = 'TK001201'
$sql$, '0012_offline_processing_with_voucher_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refunds SET status = 'succeeded', finished_at = now(), voucher_file_id = NULL
   WHERE refund_no = 'TK001201'
$sql$, '0012_offline_succeeded_requires_voucher');

-- 2) failed 必须带失败原因
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refunds SET status = 'failed', fail_reason = NULL
   WHERE refund_no = 'TK001201'
$sql$, '0012_failed_requires_reason');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refunds SET status = 'failed', fail_reason = '   '
   WHERE refund_no = 'TK001201'
$sql$, '0012_failed_blank_reason_rejected');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE refunds SET status = 'failed', fail_reason = 'CLOSED'
   WHERE refund_no = 'TK001201'
$sql$, '0012_failed_with_reason_allowed');

-- 3) 约束存在
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'refunds'::regclass AND conname = 'ck_refunds_offline_voucher')
  AND EXISTS (SELECT 1 FROM pg_constraint
               WHERE conrelid = 'refunds'::regclass AND conname = 'ck_refunds_failed_reason'),
  '0012_constraints_exist'
);

ROLLBACK;

\echo ALL 0012 ASSERTIONS PASSED
