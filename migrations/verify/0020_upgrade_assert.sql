-- =============================================================================
-- 0020 升级路径断言（0019 库只补应用 0020：报表/快照/导出 4 表）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0020_upgrade_assert.sql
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
  IF v_count <> 20 THEN
    RAISE EXCEPTION '0020 升级断言失败：schema_migrations 应为 20 行（1..20），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20' THEN
    RAISE EXCEPTION '0020 升级断言失败：版本应为 1..20，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  IF (SELECT count(*) FROM information_schema.tables
       WHERE table_schema = 'public'
         AND table_name IN ('report_daily_orders','report_daily_stock','report_snapshots','export_jobs')) <> 4 THEN
    RAISE EXCEPTION '0020 升级断言失败：报表/导出 4 表不齐';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'report_snapshots' AND indexname = 'ux_report_snapshots_period') THEN
    RAISE EXCEPTION '0020 升级断言失败：缺少 ux_report_snapshots_period';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'export_jobs' AND indexname = 'ix_export_jobs_status') THEN
    RAISE EXCEPTION '0020 升级断言失败：缺少 ix_export_jobs_status';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'export_jobs' AND indexname = 'ix_export_jobs_running') THEN
    RAISE EXCEPTION '0020 升级断言失败：缺少 ix_export_jobs_running';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                  WHERE table_name = 'export_jobs' AND column_name = 'processing_at') THEN
    RAISE EXCEPTION '0020 升级断言失败：缺少 export_jobs.processing_at';
  END IF;
  IF (SELECT count(*) FROM pg_constraint
       WHERE conrelid IN ('report_daily_orders'::regclass,'report_daily_stock'::regclass,
                          'report_snapshots'::regclass,'export_jobs'::regclass)
         AND contype = 'c') < 10 THEN
    RAISE EXCEPTION '0020 升级断言失败：报表/导出表 CHECK 约束缺失';
  END IF;
END $$;
