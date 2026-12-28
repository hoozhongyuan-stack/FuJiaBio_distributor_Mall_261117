-- =============================================================================
-- 0016 行为断言（M4-07 供应商期间对账单护栏）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0016_supplier_settlements_assert.sql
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

INSERT INTO users (openid) VALUES ('o_0016_finance');
INSERT INTO suppliers (code, name) VALUES ('SUP0016', '0016断言供应商');

-- 0) 恒等式：期末 = 期初 + 入库 − 退货 − 付款 + 收回退款 + 其他
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO supplier_settlements (supplier_id, period_start, period_end,
                                   opening_balance_cent, receipt_cent, return_cent,
                                   payment_cent, supplier_refund_cent, adjustment_cent,
                                   closing_balance_cent)
  SELECT s.id, DATE '2026-12-01', DATE '2026-12-31', 0, 360000, 36000, 200000, 0, 0, 124000
  FROM suppliers s WHERE s.code = 'SUP0016'
$sql$, '0016_settlement_identity_valid');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_settlements (supplier_id, period_start, period_end,
                                   opening_balance_cent, receipt_cent, return_cent,
                                   payment_cent, supplier_refund_cent, adjustment_cent,
                                   closing_balance_cent)
  SELECT s.id, DATE '2026-11-01', DATE '2026-11-30', 0, 360000, 36000, 200000, 0, 0, 124001
  FROM suppliers s WHERE s.code = 'SUP0016'
$sql$, '0016_settlement_identity_broken');

-- 1) 期间倒置拒绝
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_settlements (supplier_id, period_start, period_end, closing_balance_cent)
  SELECT s.id, DATE '2026-12-31', DATE '2026-12-01', 0
  FROM suppliers s WHERE s.code = 'SUP0016'
$sql$, '0016_settlement_period_order');

-- 2) 同期唯一
SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO supplier_settlements (supplier_id, period_start, period_end, closing_balance_cent)
  SELECT s.id, DATE '2026-12-01', DATE '2026-12-31', 0
  FROM suppliers s WHERE s.code = 'SUP0016'
$sql$, '0016_settlement_period_unique');

-- 3) 状态闭集与确认形状
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE supplier_settlements SET status = 'paid'
  WHERE supplier_id = (SELECT id FROM suppliers WHERE code = 'SUP0016')
$sql$, '0016_settlement_status_enum');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE supplier_settlements SET status = 'confirmed'
  WHERE supplier_id = (SELECT id FROM suppliers WHERE code = 'SUP0016')
$sql$, '0016_settlement_confirmed_shape');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE supplier_settlements
     SET status = 'confirmed',
         confirmed_by = (SELECT id FROM users WHERE openid = 'o_0016_finance'),
         confirmed_at = now()
   WHERE supplier_id = (SELECT id FROM suppliers WHERE code = 'SUP0016')
$sql$, '0016_settlement_confirm_valid');

-- 4) 分项不得为负
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO supplier_settlements (supplier_id, period_start, period_end, receipt_cent, closing_balance_cent)
  SELECT s.id, DATE '2026-10-01', DATE '2026-10-31', -1, -1
  FROM suppliers s WHERE s.code = 'SUP0016'
$sql$, '0016_settlement_bucket_non_negative');

ROLLBACK;
\echo ALL 0016 ASSERTIONS PASSED
