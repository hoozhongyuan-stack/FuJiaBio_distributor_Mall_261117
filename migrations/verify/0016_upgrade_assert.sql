-- =============================================================================
-- 0016 升级路径断言（0013 + 0015 升级库只补应用 0016）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0016_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0016 UPGRADE ASSERTIONS PASSED。
-- 说明：本步版本表为 1..12 + 13 + 15 + 16（共 15 行）。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
  v_order    boolean;
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 15 THEN
    RAISE EXCEPTION '0016 升级断言失败：schema_migrations 应为 15 行（1..12 + 13 + 15 + 16），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,15,16' THEN
    RAISE EXCEPTION '0016 升级断言失败：版本应为 1..12 + 13 + 15 + 16，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 16)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 16)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0016 升级断言失败：版本 16 登记时间早于历史版本';
  END IF;

  IF to_regclass('public.supplier_settlements') IS NULL THEN
    RAISE EXCEPTION '0016 升级断言失败：缺少 supplier_settlements';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'supplier_settlements'::regclass AND conname = 'ck_ss_identity'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'supplier_settlements'::regclass AND conname = 'ux_ss_period'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'supplier_settlements'::regclass AND conname = 'ck_ss_confirmed'
  ) THEN
    RAISE EXCEPTION '0016 升级断言失败：缺少恒等式/同期唯一/确认形状约束';
  END IF;

  -- 外键指向 0013 的 suppliers：采购切片落地后本表才可建。
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'supplier_settlements'::regclass
       AND contype = 'f'
       AND confrelid = 'suppliers'::regclass
  ) THEN
    RAISE EXCEPTION '0016 升级断言失败：supplier_settlements 未外键到 suppliers';
  END IF;
END $$;

\echo ALL 0016 UPGRADE ASSERTIONS PASSED
