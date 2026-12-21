-- =============================================================================
-- 0018 升级路径断言（0017 库只补应用 0018：新增 7 表，不改历史数据）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0018_upgrade_assert.sql
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 18 THEN
    RAISE EXCEPTION '0018 升级断言失败：schema_migrations 应为 18 行（1..18），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18' THEN
    RAISE EXCEPTION '0018 升级断言失败：版本应为 1..18，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  IF (SELECT count(*) FROM information_schema.tables
       WHERE table_schema = 'public'
         AND table_name IN ('pages','page_versions','page_components','banners','nav_items','popup_ads','materials')) <> 7 THEN
    RAISE EXCEPTION '0018 升级断言失败：装修 7 表不齐';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes WHERE tablename = 'page_versions' AND indexname = 'ux_page_versions_published') THEN
    RAISE EXCEPTION '0018 升级断言失败：缺少 ux_page_versions_published';
  END IF;
  IF (SELECT count(*) FROM pg_constraint
       WHERE conrelid IN ('pages'::regclass,'page_versions'::regclass,'page_components'::regclass,
                          'banners'::regclass,'nav_items'::regclass,'popup_ads'::regclass,'materials'::regclass)
         AND contype = 'c') < 12 THEN
    RAISE EXCEPTION '0018 升级断言失败：装修表 CHECK 约束缺失';
  END IF;
END $$;
