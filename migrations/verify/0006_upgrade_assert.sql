-- =============================================================================
-- 0006 升级路径断言（评审建议：0005 升级库只应用 0006）
--
-- 用法（在**已从 0005 升级到 0006** 的库上执行）：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0006_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0006 UPGRADE ASSERTIONS PASSED。
--
-- 与 0006_fulfillment_assert.sql 的分工：
--   本文件不验证约束行为（那是 0006_fulfillment_assert.sql 的职责），
--   只验证「升级路径没有重放历史迁移、也没有漏掉 0006」：
--     1) schema_migrations 恰好 6 行，版本为 1..6 连续且无重复；
--     2) 0006 只登记一次，且登记时间不早于 1..5（证明是本次新增）；
--     3) 0006 的对象确实存在（版本号与结构对得上，不是版本表被手工改过）。
-- 注意：断言只读，不开事务写数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count   bigint;
  v_versions text;
  v_six     bigint;
  v_order   boolean;
BEGIN
  -- 1) 行数与版本闭集
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 6 THEN
    RAISE EXCEPTION '0006 升级断言失败：schema_migrations 应为 6 行，实际 %', v_count;
  END IF;

  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions
    FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6' THEN
    RAISE EXCEPTION '0006 升级断言失败：版本应连续为 1..6，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- 2) 0006 只登记一次，且不早于历史版本（说明是升级时新增，而不是重放）
  SELECT count(*) INTO v_six FROM schema_migrations WHERE version = 6;
  IF v_six <> 1 THEN
    RAISE EXCEPTION '0006 升级断言失败：版本 6 应恰好登记 1 次，实际 %', v_six;
  END IF;

  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 6)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 6)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0006 升级断言失败：版本 6 的登记时间早于历史版本，疑似绕过执行器';
  END IF;

  -- 3) 版本号与结构对得上（抽样 0006 的列/约束/索引各一项）
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'delivery_note_versions'
       AND column_name = 'snapshot'
  ) THEN
    RAISE EXCEPTION '0006 升级断言失败：delivery_note_versions.snapshot 缺失';
  END IF;
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'return_inbounds'::regclass
       AND conname = 'ck_return_inbound_source_values'
  ) THEN
    RAISE EXCEPTION '0006 升级断言失败：ck_return_inbound_source_values 缺失';
  END IF;
  IF to_regclass('public.ux_return_inbounds_rejected') IS NULL THEN
    RAISE EXCEPTION '0006 升级断言失败：ux_return_inbounds_rejected 缺失';
  END IF;

  -- 4) M2 已上线数据的单位费口径兼容：不得有负值（D-M3-07）
  IF EXISTS (SELECT 1 FROM order_items WHERE delivery_fee_cent < 0) THEN
    RAISE EXCEPTION '0006 升级断言失败：order_items.delivery_fee_cent 存在负值';
  END IF;
END $$;

\echo ALL 0006 UPGRADE ASSERTIONS PASSED
