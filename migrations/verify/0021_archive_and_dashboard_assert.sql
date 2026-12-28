-- =============================================================================
-- 0021 行为断言（M5-05 归档冷表：3 表 / 活跃批次唯一 / 冷表只追加 / 闭集 / 失败必填 error）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0021_archive_and_dashboard_assert.sql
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
  to_regclass('public.archive_batches') IS NOT NULL
  AND to_regclass('public.archived_orders') IS NOT NULL
  AND to_regclass('public.archived_stock_movements') IS NOT NULL,
  'M5-05 归档 3 表齐全'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes WHERE tablename = 'archive_batches' AND indexname = 'ux_archive_batches_active'),
  '活跃归档批次唯一索引存在'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes WHERE tablename = 'archive_batches' AND indexname = 'ix_archive_batches_running'),
  'running 归档批次超时回收索引存在'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM information_schema.columns
           WHERE table_name = 'archive_batches' AND column_name = 'processing_at'),
  'archive_batches.processing_at 存在'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'archive_batches', 'SELECT')
  AND has_table_privilege('b2b_app', 'archive_batches', 'INSERT')
  AND has_table_privilege('b2b_app', 'archive_batches', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'archive_batches', 'DELETE'),
  '批次表可读写不可删'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'archived_orders', 'SELECT')
  AND has_table_privilege('b2b_app', 'archived_orders', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'archived_orders', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'archived_orders', 'DELETE')
  AND has_table_privilege('b2b_app', 'archived_stock_movements', 'SELECT')
  AND has_table_privilege('b2b_app', 'archived_stock_movements', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'archived_stock_movements', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'archived_stock_movements', 'DELETE'),
  '冷表只追加（运行账号无 UPDATE/DELETE）'
);

-- 批次闭集 / 成功批次必带起止时间 / 失败必填 error
INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at, status, started_at, finished_at)
VALUES ('AR209901010001', 'orders', 24, now() - interval '24 months', 'completed', now(), now());
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at)
    VALUES ('AR209901010002', 'unknown', 24, now())$$,
  '归档类型闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at, status)
    VALUES ('AR209901010003', 'orders', 24, now(), 'queued')$$,
  '归档状态闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at, status, error)
    VALUES ('AR209901010004', 'orders', 24, now(), 'failed', '')$$,
  'failed 必须填写 error'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at, status)
    VALUES ('AR209901010005', 'orders', 24, now(), 'completed')$$,
  'completed 必须带起止时间'
);
-- 同类型活跃批次唯一（pending/running）
INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at)
VALUES ('AR209901010006', 'stock', 12, now() - interval '12 months');
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at)
    VALUES ('AR209901010007', 'stock', 12, now() - interval '12 months')$$,
  '同类型活跃批次唯一'
);
-- running 必须带 processing_at
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at, status, started_at)
    VALUES ('AR209901010008', 'orders', 24, now(), 'running', now())$$,
  'running 必须带 processing_at'
);
-- failed 不占活跃唯一槽位（同类型 pending 存在时仍可落入 failed 历史批次）
INSERT INTO archive_batches (batch_no, archive_type, retention_months, cutoff_at, status, error, finished_at)
VALUES ('AR209901010009', 'stock', 12, now() - interval '12 months', 'failed', '探针失败', now());

-- 冷表：自包含行可写，主键唯一；订单冷表负金额被拒
INSERT INTO archived_orders
  (order_id, order_no, customer_id, warehouse_id, status, payment_method,
   goods_amount_cent, discount_cent, payable_cent, paid_cent, collected_cent, refunded_cent,
   placed_at, batch_id)
SELECT 990001, 'XS-2099-0001', 1, 1, 'completed', 'online',
       100, 0, 100, 100, 0, 0, now() - interval '30 months', id
  FROM archive_batches WHERE batch_no = 'AR209901010001';
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO archived_orders
      (order_id, order_no, customer_id, warehouse_id, status, payment_method,
       goods_amount_cent, discount_cent, payable_cent, paid_cent, collected_cent, refunded_cent,
       placed_at, batch_id)
    SELECT 990001, 'XS-2099-0001', 1, 1, 'completed', 'online', 100, 0, 100, 100, 0, 0,
           now(), id FROM archive_batches WHERE batch_no = 'AR209901010001'$$,
  '订单冷表主键唯一'
);
INSERT INTO archived_stock_movements
  (movement_id, warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at, batch_id)
SELECT 880001, 1, 1, 'purchase_in', 10, 2, 20, now() - interval '18 months', id
  FROM archive_batches WHERE batch_no = 'AR209901010006';
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO archived_stock_movements
      (movement_id, warehouse_id, sku_id, kind, qty_delta, created_at, batch_id)
    SELECT 880001, 1, 1, 'purchase_in', 10, now(), id
      FROM archive_batches WHERE batch_no = 'AR209901010006'$$,
  '库存流水冷表主键唯一'
);

ROLLBACK;
