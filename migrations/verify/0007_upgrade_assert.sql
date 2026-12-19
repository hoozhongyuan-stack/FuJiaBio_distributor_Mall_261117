-- =============================================================================
-- 0007 升级路径断言（0006 升级库只应用 0007）
--
-- 用法（在**已从 0006 升级到 0007** 的库上执行）：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0007_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0007 UPGRADE ASSERTIONS PASSED。
--
-- 与 0007_return_rejection_assert.sql 的分工：
--   本文件只验证「升级路径没有重放历史迁移、也没有漏掉 0007」，
--   约束行为由 0007_return_rejection_assert.sql 覆盖。
-- 注意：断言只读，不开事务写数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
  v_seven    bigint;
  v_order    boolean;
  v_index    text;
  v_check    text;
BEGIN
  -- 1) 行数与版本闭集
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 7 THEN
    RAISE EXCEPTION '0007 升级断言失败：schema_migrations 应为 7 行，实际 %', v_count;
  END IF;

  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions
    FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7' THEN
    RAISE EXCEPTION '0007 升级断言失败：版本应连续为 1..7，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- 2) 0007 只登记一次，且不早于历史版本
  SELECT count(*) INTO v_seven FROM schema_migrations WHERE version = 7;
  IF v_seven <> 1 THEN
    RAISE EXCEPTION '0007 升级断言失败：版本 7 应恰好登记 1 次，实际 %', v_seven;
  END IF;

  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 7)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 7)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0007 升级断言失败：版本 7 的登记时间早于历史版本，疑似绕过执行器';
  END IF;

  -- 3) 版本号与结构对得上：索引列序 + CHECK 含新 kind + 注释
  SELECT pg_get_indexdef('ux_movements_return_in'::regclass) INTO v_index;
  IF v_index NOT ILIKE '%(ref_id, sku_id)%' OR v_index NOT ILIKE '%delivery_rejected_in%' THEN
    RAISE EXCEPTION '0007 升级断言失败：ux_movements_return_in 定义不符：%', v_index;
  END IF;

  SELECT pg_get_constraintdef(oid) INTO v_check
    FROM pg_constraint
   WHERE conrelid = 'stock_movements'::regclass
     AND conname = 'ck_stock_movements_kind';
  IF v_check IS NULL OR v_check NOT ILIKE '%delivery_rejected_in%' THEN
    RAISE EXCEPTION '0007 升级断言失败：ck_stock_movements_kind 缺失或未含新 kind';
  END IF;

  -- 旧列内联 CHECK（PG 自动名）必须已被移除，只保留具名约束
  IF EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'stock_movements'::regclass
       AND conname = 'stock_movements_kind_check'
  ) THEN
    RAISE EXCEPTION '0007 升级断言失败：旧 stock_movements_kind_check 仍存在';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_description d
     WHERE d.objoid = 'stock_movements'::regclass
       AND d.objsubid = (SELECT attnum FROM pg_attribute
                          WHERE attrelid = 'stock_movements'::regclass
                            AND attname = 'kind')
       AND d.description LIKE '%三者不得混用%'
  ) THEN
    RAISE EXCEPTION '0007 升级断言失败：stock_movements.kind 注释缺失';
  END IF;

  -- 4) 历史流水兼容：不得存在新闭集之外的 kind
  IF EXISTS (
    SELECT 1 FROM stock_movements
     WHERE kind NOT IN (
       'purchase_in','opening','sale_out','return_in','adjust_in','adjust_out',
       'purchase_return_out','loss_out',
       'cancel_return_in','shortage_return_in','delivery_rejected_in',
       'reserve','release','consume','count_gain','count_loss','transfer_out','transfer_in')
  ) THEN
    RAISE EXCEPTION '0007 升级断言失败：stock_movements 存在闭集外的 kind';
  END IF;
END $$;

\echo ALL 0007 UPGRADE ASSERTIONS PASSED
