-- =============================================================================
-- 0017 行为断言（M4-09 B1：资金台账接入 + 结算付款记录）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0017_cash_ledger_and_settlement_payments_assert.sql
-- 判定：看退出码；只比对 SQLSTATE / 布尔事实。全程事务内，最后 ROLLBACK。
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

-- 夹具：客户 / 配送员 / 业务员 / 仓库 / 订单 / 配送任务。
INSERT INTO users (openid) VALUES ('o_0017_staff'), ('o_0017_cust'), ('o_0017_courier');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'staff', 'KH0017S' FROM users WHERE openid = 'o_0017_staff'
UNION ALL SELECT id, 'customer', 'KH0017C' FROM users WHERE openid = 'o_0017_cust'
UNION ALL SELECT id, 'courier', 'KH0017K' FROM users WHERE openid = 'o_0017_courier';
INSERT INTO customer_levels (name) VALUES ('0017断言等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0017断言公司', '断言', '13900000017', 'approved'
  FROM identities i CROSS JOIN customer_levels l
 WHERE i.code = 'KH0017C' AND l.name = '0017断言等级';
INSERT INTO couriers (identity_id, name, phone)
SELECT id, '0017断言配送员', '13900000018' FROM identities WHERE code = 'KH0017K';
INSERT INTO warehouses (code, name) VALUES ('W0017', '0017断言仓');
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 52000, 52000, now() + interval '1 day'
  FROM customers c CROSS JOIN warehouses w
 WHERE c.company_name = '0017断言公司' AND w.code = 'W0017';
INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                    payment_method, status, goods_amount_cent, payable_cent,
                    receiver, receiver_phone, receiver_address)
SELECT 'XS0017A', q.id, q.customer_id, u.id, 'self', q.warehouse_id, 'cod', 'completed',
       52000, 52000, '断言', '13900000017', '断言地址'
  FROM quotes q JOIN users u ON u.openid = 'o_0017_cust';
INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id, signed_at,
                            delivery_fee_cent, collected_cent)
SELECT 'PS0017A', o.id, o.warehouse_id, 'completed', c.id, now(), 3000, 52000
  FROM orders o CROSS JOIN couriers c
 WHERE o.order_no = 'XS0017A' AND c.name = '0017断言配送员';

-- 结算单夹具（付款记录外键指向它）。
INSERT INTO commission_settlements
  (settlement_no, salesperson_id, period_start, period_end, status, accrual_cent, closing_unpaid_cent)
SELECT 'JS0017A', i.id, DATE '2026-11-01', DATE '2026-11-30', 'draft', 5000, 5000
  FROM identities i WHERE i.code = 'KH0017S';

-- 0) 结构：扩列、具名约束、唯一索引、覆盖起点单行。
SELECT pg_temp.expect_true(
  (SELECT count(*) = 4 FROM pg_constraint
    WHERE conrelid = 'cash_ledger_entries'::regclass
      AND conname IN ('ck_cle_kind','ck_cle_sign','ck_cle_direction','ck_cle_subject')),
  '0017_ledger_constraints_present');
SELECT pg_temp.expect_true(
  (SELECT count(*) = 2 FROM pg_indexes
    WHERE tablename = 'cash_ledger_entries'
      AND indexname IN ('ux_cle_collected_task','ux_cle_event_key')),
  '0017_ledger_unique_indexes_present');
SELECT pg_temp.expect_true(
  (SELECT count(*) = 1 FROM cash_ledger_coverage),
  '0017_coverage_single_row');

-- 1) 正常追加：签收代收（in / 正数 / 主体=配送员）。
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO cash_ledger_entries
    (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
     business_date, occurred_at, kind, direction, amount_cent,
     source_type, source_id, source_no, event_key)
  SELECT 'courier', c.id, o.customer_id, o.id, t.id, o.warehouse_id,
         DATE '2026-12-20', now(), 'collected', 'in', 52000,
         'cash_collection', 1, t.task_no, 'assert:collected:1'
    FROM orders o JOIN delivery_tasks t ON t.order_id = o.id CROSS JOIN couriers c
   WHERE o.order_no = 'XS0017A' AND c.name = '0017断言配送员'
$sql$, '0017_ledger_collected_valid');

-- 2) 一个任务只允许一条签收代收。
SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO cash_ledger_entries
    (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
     business_date, occurred_at, kind, direction, amount_cent, source_type, event_key)
  SELECT 'courier', c.id, o.customer_id, o.id, t.id, o.warehouse_id,
         DATE '2026-12-20', now(), 'collected', 'in', 1, 'cash_collection', 'assert:collected:2'
    FROM orders o JOIN delivery_tasks t ON t.order_id = o.id CROSS JOIN couriers c
   WHERE o.order_no = 'XS0017A' AND c.name = '0017断言配送员'
$sql$, '0017_ledger_collected_task_unique');

-- 3) 同一业务事件不二次追加（event_key 唯一）。
SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO cash_ledger_entries
    (subject_type, courier_id, business_date, occurred_at, kind, direction, amount_cent,
     source_type, event_key)
  SELECT 'courier', c.id, DATE '2026-12-20', now(), 'remitted', 'out', -100,
         'cash_collection', 'assert:collected:1'
    FROM couriers c WHERE c.name = '0017断言配送员'
$sql$, '0017_ledger_event_key_unique');

-- 4) 方向与符号必须一致（in 必为正、out 必为负）。
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO cash_ledger_entries
    (subject_type, courier_id, business_date, occurred_at, kind, direction, amount_cent, source_type)
  SELECT 'courier', c.id, DATE '2026-12-20', now(), 'remitted', 'in', -100, 'cash_collection'
    FROM couriers c WHERE c.name = '0017断言配送员'
$sql$, '0017_ledger_direction_sign');

-- 5) kind 闭集（含 payment / settlement_paid，拒绝闭集外值）。
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO cash_ledger_entries
    (subject_type, courier_id, business_date, occurred_at, kind, direction, amount_cent, source_type)
  SELECT 'courier', c.id, DATE '2026-12-20', now(), 'unknown_kind', 'in', 100, 'manual'
    FROM couriers c WHERE c.name = '0017断言配送员'
$sql$, '0017_ledger_kind_enum');

-- 6) 主体必须与 subject_type 对应。
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO cash_ledger_entries
    (subject_type, business_date, occurred_at, kind, direction, amount_cent, source_type)
  VALUES ('courier', DATE '2026-12-20', now(), 'collected', 'in', 100, 'manual')
$sql$, '0017_ledger_subject_required');

-- 7) 结算付款记录：方式闭集、金额非负、单号唯一、幂等键唯一。
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method,
     account, paid_at, idempotency_key, commission_settlement_id)
  VALUES ('JF0017A', 'commission_settlement', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'), 'JS0017A', 1000, 'bank', '6222***0001', now(), 'idem-1', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'))
$sql$, '0017_payment_valid');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method, paid_at,
     idempotency_key, commission_settlement_id)
  VALUES ('JF0017B', 'commission_settlement', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'), 'JS0017A', 1000, 'bank', now(), 'idem-1', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'))
$sql$, '0017_payment_idempotency_unique');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method, paid_at,
     commission_settlement_id)
  VALUES ('JF0017C', 'commission_settlement', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'), 'JS0017A', 1000, 'crypto', now(), (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'))
$sql$, '0017_payment_method_enum');

-- 复评 P2：付款金额必须 > 0（0 元与负数都被库层拒绝）。
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method, paid_at,
     commission_settlement_id)
  VALUES ('JF0017D', 'commission_settlement', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'), 'JS0017A', 0, 'bank', now(), (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'))
$sql$, '0017_payment_amount_zero_rejected');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method, paid_at,
     commission_settlement_id)
  VALUES ('JF0017E', 'commission_settlement', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'), 'JS0017A', -1, 'bank', now(), (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'))
$sql$, '0017_payment_amount_negative_rejected');

-- 复评 P2：结算单外键（ON DELETE RESTRICT）+ object_type 互斥绑定。
SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method, paid_at,
     commission_settlement_id)
  VALUES ('JF0017F', 'commission_settlement', 999999, 'JS0017X', 100, 'bank', now(), 999999)
$sql$, '0017_payment_settlement_fk');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO settlement_payments
    (payment_no, object_type, settlement_id, settlement_no, amount_cent, method, paid_at)
  VALUES ('JF0017G', 'commission_settlement', (SELECT id FROM commission_settlements WHERE settlement_no = 'JS0017A'), 'JS0017A', 100, 'bank', now())
$sql$, '0017_payment_object_binding');

-- 8) 只追加：应用角色不得 UPDATE / DELETE 台账与付款记录。
SELECT pg_temp.expect_true(
  (SELECT NOT has_table_privilege('b2b_app', 'cash_ledger_entries', 'UPDATE')
      AND NOT has_table_privilege('b2b_app', 'cash_ledger_entries', 'DELETE')
      AND NOT has_table_privilege('b2b_app', 'settlement_payments', 'UPDATE')
      AND NOT has_table_privilege('b2b_app', 'settlement_payments', 'DELETE')
      AND has_table_privilege('b2b_app', 'cash_ledger_entries', 'INSERT')
      AND has_table_privilege('b2b_app', 'settlement_payments', 'INSERT')),
  '0017_append_only_privileges');

ROLLBACK;
\echo ALL 0017 ASSERTIONS PASSED
