-- =============================================================================
-- 0005 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0005_quotes_expiry_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0005 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对布尔事实与目录结构，不匹配错误文案（locale 不同会失效）。
--
-- 覆盖：ix_quotes_expiry 存在、列序为 (expires_at, status)、非部分索引、
--       0004 既有索引未被破坏、过期扫描语句命中该索引。
-- 注意：断言在事务内执行，结束整体 ROLLBACK，不留测试数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

DO $$
DECLARE
  v_def  text;
  v_cols text;
BEGIN
  -- 1) 索引存在且列序正确
  SELECT string_agg(a.attname, ',' ORDER BY k.ord)
    INTO v_cols
    FROM pg_index i
    JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(attnum, ord) ON true
    JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum
   WHERE i.indexrelid = to_regclass('public.ix_quotes_expiry');

  IF v_cols IS DISTINCT FROM 'expires_at,status' THEN
    RAISE EXCEPTION '0005 断言失败：ix_quotes_expiry 列序应为 expires_at,status，实际 %',
      COALESCE(v_cols, '<缺失>');
  END IF;

  -- 2) 必须是全量索引（不是部分索引），否则过期扫描不会全量命中
  SELECT pg_get_indexdef(to_regclass('public.ix_quotes_expiry')) INTO v_def;
  IF v_def IS NULL OR position('WHERE' IN v_def) > 0 THEN
    RAISE EXCEPTION '0005 断言失败：ix_quotes_expiry 应为非部分索引，实际 %',
      COALESCE(v_def, '<缺失>');
  END IF;

  -- 3) 0004 既有对象不被牵连（新增迁移不得顺手改动旧对象）
  IF to_regclass('public.ux_payments_inflight') IS NULL THEN
    RAISE EXCEPTION '0005 断言失败：0004 的 ux_payments_inflight 丢失';
  END IF;
  IF (SELECT count(*) FROM pg_constraint
       WHERE conrelid = to_regclass('public.order_coupons') AND contype = 'u') < 2 THEN
    RAISE EXCEPTION '0005 断言失败：order_coupons 的两个唯一键（同活动券/顺序）不完整';
  END IF;
END $$;

-- 4) 过期扫描语句能命中新索引（关掉顺序扫描后再看计划）
DO $$
DECLARE
  v_plan text;
BEGIN
  PERFORM set_config('enable_seqscan', 'off', true);
  EXECUTE 'EXPLAIN (COSTS OFF) SELECT 1 FROM quotes WHERE expires_at <= now() AND status = ''open'''
     INTO v_plan;
  PERFORM set_config('enable_seqscan', 'on', true);
  IF v_plan IS NULL OR position('ix_quotes_expiry' IN v_plan) = 0 THEN
    RAISE EXCEPTION '0005 断言失败：过期扫描未命中 ix_quotes_expiry，计划 %',
      COALESCE(v_plan, '<空>');
  END IF;
END $$;

ROLLBACK;

\echo ALL 0005 ASSERTIONS PASSED
