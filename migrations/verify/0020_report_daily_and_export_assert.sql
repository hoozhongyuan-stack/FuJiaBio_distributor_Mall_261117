-- =============================================================================
-- 0020 行为断言（M5-04 经营报表与异步导出：4 表 / 快照期间唯一 / 闭集 / 失败错误必填）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0020_report_daily_and_export_assert.sql
-- 判定：看退出码；全程事务内，最后 ROLLBACK。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text, p_sql text, p_label text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE v_state text;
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
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(p_actual boolean, p_label text)
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
END $$;

SELECT pg_temp.expect_true(
  to_regclass('public.report_daily_orders') IS NOT NULL
  AND to_regclass('public.report_daily_stock') IS NOT NULL
  AND to_regclass('public.report_snapshots') IS NOT NULL
  AND to_regclass('public.export_jobs') IS NOT NULL,
  'M5-04 报表/导出 4 表齐全'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes WHERE tablename = 'report_snapshots' AND indexname = 'ux_report_snapshots_period'),
  '快照期间唯一索引存在'
);
-- 快照只追加：b2b_app 可 SELECT/INSERT，不可 UPDATE/DELETE
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'report_snapshots', 'SELECT')
  AND has_table_privilege('b2b_app', 'report_snapshots', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'report_snapshots', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'report_snapshots', 'DELETE'),
  '快照只追加（运行账号无 UPDATE/DELETE）'
);

INSERT INTO warehouses (code, name, is_default) VALUES ('0020W', '0020仓', false);
-- 日订单 upsert 幂等（先插后覆盖无冲突）
INSERT INTO report_daily_orders (business_date, warehouse_id, order_count, gross_amount_cent, discount_cent, net_received_cent, refund_cent, sale_cost, gross_profit)
SELECT DATE '2026-12-20', id, 1, 1000, 0, 1000, 0, 600, 400 FROM warehouses WHERE code = '0020W';
INSERT INTO report_daily_orders (business_date, warehouse_id, order_count, gross_amount_cent, discount_cent, net_received_cent, refund_cent, sale_cost, gross_profit)
SELECT DATE '2026-12-20', id, 2, 2000, 0, 2000, 0, 1200, 800 FROM warehouses WHERE code = '0020W'
ON CONFLICT (business_date, warehouse_id) DO UPDATE SET order_count = EXCLUDED.order_count;
SELECT pg_temp.expect_true(
  (SELECT order_count FROM report_daily_orders WHERE business_date = DATE '2026-12-20') = 2,
  '日订单重建 upsert 幂等'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO report_daily_orders (business_date, warehouse_id, order_count, gross_amount_cent, discount_cent, net_received_cent)
    SELECT DATE '2026-12-20', id, -1, 0, 0, 0 FROM warehouses WHERE code = '0020W'$$,
  '订单数非负约束'
);

-- 日库存 upsert 幂等
INSERT INTO report_daily_stock (business_date, warehouse_id, in_qty, out_qty, net_qty, closing_qty, closing_cost_value)
SELECT DATE '2026-12-20', id, 10, 4, 6, 6, 60 FROM warehouses WHERE code = '0020W';
INSERT INTO report_daily_stock (business_date, warehouse_id, in_qty, out_qty, net_qty, closing_qty, closing_cost_value)
SELECT DATE '2026-12-20', id, 20, 5, 15, 15, 150 FROM warehouses WHERE code = '0020W'
ON CONFLICT (business_date, warehouse_id) DO UPDATE SET closing_qty = EXCLUDED.closing_qty;
SELECT pg_temp.expect_true(
  (SELECT closing_qty FROM report_daily_stock WHERE business_date = DATE '2026-12-20') = 15,
  '日库存重建 upsert 幂等'
);

-- 快照：同报表类型 + 期间唯一（23505）；不同报表类型可各自确认；期间倒置 23514
INSERT INTO report_snapshots (report_type, period_start, period_end, row_count, payload)
VALUES ('daily_orders', DATE '2026-12-01', DATE '2026-12-31', 1, '[]'::jsonb);
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO report_snapshots (report_type, period_start, period_end, row_count, payload)
    VALUES ('daily_orders', DATE '2026-12-01', DATE '2026-12-31', 1, '[]'::jsonb)$$,
  '同报表类型+期间重复确认被拒'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO report_snapshots (report_type, period_start, period_end, row_count, payload)
    VALUES ('daily_orders', DATE '2026-12-31', DATE '2026-12-01', 0, '[]'::jsonb)$$,
  '快照期间倒置被拒'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO report_snapshots (report_type, period_start, period_end, row_count, payload)
    VALUES ('unknown_report', DATE '2026-11-01', DATE '2026-11-30', 0, '[]'::jsonb)$$,
  '快照报表类型闭集'
);

-- 导出任务：状态/类型闭集，failed 必填 error，job_no 唯一，processing_at 列（超时回收判据）
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM information_schema.columns
           WHERE table_name = 'export_jobs' AND column_name = 'processing_at'),
  '导出任务 processing_at 列存在'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE tablename = 'export_jobs' AND indexname = 'ix_export_jobs_running'),
  '导出任务 running 回收索引存在'
);
INSERT INTO export_jobs (job_no, export_type) VALUES ('EX209901010001', 'daily_orders');
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO export_jobs (job_no, export_type) VALUES ('EX209901010001', 'daily_orders')$$,
  '导出任务号唯一'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO export_jobs (job_no, export_type) VALUES ('EX209901010002', 'unknown_type')$$,
  '导出类型闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO export_jobs (job_no, export_type, status) VALUES ('EX209901010003', 'daily_orders', 'queued')$$,
  '导出状态闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO export_jobs (job_no, export_type, status, error) VALUES ('EX209901010004', 'daily_orders', 'failed', '')$$,
  '失败状态必须填写错误原因'
);

ROLLBACK;
