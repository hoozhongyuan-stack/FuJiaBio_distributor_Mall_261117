-- =============================================================================
-- 0015 行为断言（M4-05 财务/发票护栏）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0015_finance_assert.sql
-- 判定：看退出码；只比对 SQLSTATE / 布尔事实。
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

-- 最小种子（客户/订单/支付/退款/文件）
INSERT INTO users (openid) VALUES ('o_0015_customer');
INSERT INTO users (openid) VALUES ('o_0015_staff');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH001501' FROM users WHERE openid = 'o_0015_customer';
INSERT INTO customer_levels (name) VALUES ('0015断言等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0015断言公司', '联系人', '13900001515', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH001501' AND l.name = '0015断言等级';
INSERT INTO warehouses (code, name) VALUES ('W0015', '0015断言仓');
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 9000, 9000, now() + interval '30 minutes'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0015断言公司' AND w.code = 'W0015';
INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent, paid_cent,
   receiver, receiver_phone, receiver_address)
SELECT 'XS001501', q.id, q.customer_id, u.id, 'self', q.warehouse_id, 'online', 'completed',
       9000, 9000, 9000, '联系人', '13900001515', '0015地址'
FROM quotes q
JOIN customers c ON c.id = q.customer_id
JOIN users u ON u.openid = 'o_0015_customer'
WHERE c.company_name = '0015断言公司';
INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no, paid_at)
SELECT 'ZF001501', o.id, 'wechat', 9000, 'succeeded', 'B2BZF001501', now()
FROM orders o WHERE o.order_no = 'XS001501';
INSERT INTO refunds (refund_no, order_id, amount_cent, channel, status, out_refund_no, finished_at)
SELECT 'TK001501', o.id, 500, 'wechat', 'succeeded', 'B2BTK001501', now()
FROM orders o WHERE o.order_no = 'XS001501';
INSERT INTO files (storage_key, visibility, owner_type, mime, size_bytes, sha256)
VALUES ('invoice/0015/test.pdf', 'private', 'invoice', 'application/pdf', 256, repeat('c', 64));

-- 0) 抬头表：企业缺税号 / 个人带税号 拒绝；合法写入通过
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoice_titles (customer_id, title_type, title_name)
  SELECT id, 'company', '缺税号公司' FROM customers WHERE company_name = '0015断言公司'
$sql$, '0015_title_company_tax_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoice_titles (customer_id, title_type, title_name, tax_no)
  SELECT id, 'personal', '个人', '91310000MA1FL0XX9K' FROM customers WHERE company_name = '0015断言公司'
$sql$, '0015_title_personal_no_tax');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO invoice_titles (customer_id, title_type, title_name, tax_no, contact_phone)
  SELECT id, 'company', '0015断言公司', '91310000MA1FL0XX9K', '13900001515'
  FROM customers WHERE company_name = '0015断言公司'
$sql$, '0015_title_valid');

-- 1) 申请：企业缺税号 / 个人带税号 / 退回缺原因 / 退回缺审核人 拒绝
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoice_applications (application_no, customer_id, order_id, title_type, title_name, amount_requested_cent)
  SELECT 'FP001599', c.id, o.id, 'company', '缺税号公司', 100
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0015断言公司' AND o.order_no = 'XS001501'
$sql$, '0015_app_company_tax_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoice_applications (application_no, customer_id, order_id, title_type, title_name, tax_no, amount_requested_cent)
  SELECT 'FP001598', c.id, o.id, 'personal', '个人', '91310000MA1FL0XX9K', 100
  FROM customers c CROSS JOIN orders o
  WHERE c.company_name = '0015断言公司' AND o.order_no = 'XS001501'
$sql$, '0015_app_personal_no_tax');

-- 种子：已开 3000、申请中 1000 → available = 9000 - 500 - 3000 - 1000 = 4500
INSERT INTO invoice_applications (application_no, customer_id, order_id, title_type, title_name,
                                  tax_no, amount_requested_cent, status, created_by)
SELECT 'FP001501', c.id, o.id, 'company', '0015断言公司',
       '91310000MA1FL0XX9K', 3000, 'submitted', u.id
FROM customers c CROSS JOIN orders o CROSS JOIN users u
WHERE c.company_name = '0015断言公司' AND o.order_no = 'XS001501' AND u.openid = 'o_0015_staff';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE invoice_applications SET status = 'rejected', reject_reason = NULL,
         reviewed_by = (SELECT id FROM users WHERE openid = 'o_0015_staff'), reviewed_at = now()
  WHERE application_no = 'FP001501'
$sql$, '0015_app_reject_reason_required');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE invoice_applications SET status = 'rejected', reject_reason = '抬头有误',
         reviewed_by = NULL, reviewed_at = NULL
  WHERE application_no = 'FP001501'
$sql$, '0015_app_reject_reviewer_required');

UPDATE invoice_applications
   SET status = 'accepted',
       reviewed_by = (SELECT id FROM users WHERE openid = 'o_0015_staff'),
       reviewed_at = now()
 WHERE application_no = 'FP001501';
INSERT INTO invoice_applications (application_no, customer_id, order_id, title_type, title_name,
                                  amount_requested_cent, status, created_by)
SELECT 'FP001502', c.id, o.id, 'personal', '个人', 1000, 'submitted', u.id
FROM customers c CROSS JOIN orders o CROSS JOIN users u
WHERE c.company_name = '0015断言公司' AND o.order_no = 'XS001501' AND u.openid = 'o_0015_staff';

-- 2) 发票：金额正数 / 状态与红冲一致 / 附件必填 / 一个申请一票
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoices (invoice_no, application_id, customer_id, order_id, invoice_type,
                        amount_cent, issued_date, file_id)
  SELECT 'INV001599', a.id, a.customer_id, a.order_id, 'normal', 0, DATE '2026-12-20', f.id
  FROM invoice_applications a CROSS JOIN files f
  WHERE a.application_no = 'FP001501' AND f.storage_key = 'invoice/0015/test.pdf'
$sql$, '0015_invoice_amount_positive');

SELECT pg_temp.expect_sqlstate('23502', $sql$
  INSERT INTO invoices (invoice_no, application_id, customer_id, order_id, invoice_type,
                        amount_cent, issued_date)
  SELECT 'INV001598', a.id, a.customer_id, a.order_id, 'normal', 100, DATE '2026-12-20'
  FROM invoice_applications a WHERE a.application_no = 'FP001502'
$sql$, '0015_invoice_file_required');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO invoices (invoice_no, application_id, customer_id, order_id, invoice_type,
                        amount_cent, issued_date, file_id)
  SELECT 'INV001501', a.id, a.customer_id, a.order_id, 'normal', 3000, DATE '2026-12-20', f.id
  FROM invoice_applications a CROSS JOIN files f
  WHERE a.application_no = 'FP001501' AND f.storage_key = 'invoice/0015/test.pdf'
$sql$, '0015_invoice_valid');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO invoices (invoice_no, application_id, customer_id, order_id, invoice_type,
                        amount_cent, issued_date, file_id)
  SELECT 'INV001502', a.id, a.customer_id, a.order_id, 'normal', 100, DATE '2026-12-20', f.id
  FROM invoice_applications a CROSS JOIN files f
  WHERE a.application_no = 'FP001501' AND f.storage_key = 'invoice/0015/test.pdf'
$sql$, '0015_invoice_one_per_application');

UPDATE invoice_applications SET status = 'issued' WHERE application_no = 'FP001501';

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE invoices SET status = 'partially_red_flushed' WHERE invoice_no = 'INV001501'
$sql$, '0015_invoice_status_red_shape');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE invoices SET red_flushed_cent = amount_cent + 1 WHERE invoice_no = 'INV001501'
$sql$, '0015_invoice_red_le_amount');

-- 3) 红冲：正数、原因必填、只追加
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoice_red_flushes (red_invoice_no, invoice_id, amount_cent, reason, file_id)
  SELECT 'HX001599', i.id, 0, '测试', f.id
  FROM invoices i CROSS JOIN files f
  WHERE i.invoice_no = 'INV001501' AND f.storage_key = 'invoice/0015/test.pdf'
$sql$, '0015_red_flush_amount_positive');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO invoice_red_flushes (red_invoice_no, invoice_id, amount_cent, reason, file_id)
  SELECT 'HX001598', i.id, 100, '   ', f.id
  FROM invoices i CROSS JOIN files f
  WHERE i.invoice_no = 'INV001501' AND f.storage_key = 'invoice/0015/test.pdf'
$sql$, '0015_red_flush_reason_required');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO invoice_red_flushes (red_invoice_no, invoice_id, amount_cent, reason, file_id)
  SELECT 'HX001501', i.id, 500, '部分红冲', f.id
  FROM invoices i CROSS JOIN files f
  WHERE i.invoice_no = 'INV001501' AND f.storage_key = 'invoice/0015/test.pdf'
$sql$, '0015_red_flush_valid');

SET ROLE b2b_app;
SAVEPOINT append_only;
SELECT pg_temp.expect_sqlstate('42501', $sql$
  UPDATE invoice_red_flushes SET reason = 'tampered' WHERE red_invoice_no = 'HX001501'
$sql$, '0015_red_flush_append_only');
ROLLBACK TO append_only;
RESET ROLE;

-- 4) 额度视图：available = 9000 - 500 - 3000 - 1000 = 4500
SELECT pg_temp.expect_true(
  (SELECT available_cent FROM v_order_invoice_quota WHERE order_no = 'XS001501') = 4500,
  '0015_quota_identity');

-- 5) 财务其余表与视图存在（M4-06 基线）
SELECT pg_temp.expect_true(
  to_regclass('public.commission_settlements') IS NOT NULL
  AND to_regclass('public.delivery_fee_settlements') IS NOT NULL
  AND to_regclass('public.cash_ledger_entries') IS NOT NULL
  AND to_regclass('public.v_customer_settlement') IS NOT NULL
  AND to_regclass('public.v_courier_cash_outstanding') IS NOT NULL,
  '0015_finance_tables_and_views_exist');

ROLLBACK;
\echo ALL 0015 ASSERTIONS PASSED
