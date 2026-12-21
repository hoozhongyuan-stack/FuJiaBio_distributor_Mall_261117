-- =============================================================================
-- 0021 升级路径断言（0020 库只补应用 0021：归档批次/冷表 3 表 + 只追加授权）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0021_upgrade_assert.sql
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
  IF v_count <> 21 THEN
    RAISE EXCEPTION '0021 升级断言失败：schema_migrations 应为 21 行（1..21），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21' THEN
    RAISE EXCEPTION '0021 升级断言失败：版本应为 1..21，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  IF (SELECT count(*) FROM information_schema.tables
       WHERE table_schema = 'public'
         AND table_name IN ('archive_batches','archived_orders','archived_stock_movements')) <> 3 THEN
    RAISE EXCEPTION '0021 升级断言失败：归档 3 表不齐';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'archive_batches' AND indexname = 'ux_archive_batches_active') THEN
    RAISE EXCEPTION '0021 升级断言失败：缺少 ux_archive_batches_active';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'archive_batches' AND indexname = 'ix_archive_batches_running') THEN
    RAISE EXCEPTION '0021 升级断言失败：缺少 ix_archive_batches_running';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                  WHERE table_name = 'archive_batches' AND column_name = 'processing_at') THEN
    RAISE EXCEPTION '0021 升级断言失败：缺少 archive_batches.processing_at';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'archived_orders' AND indexname = 'ix_archived_orders_placed') THEN
    RAISE EXCEPTION '0021 升级断言失败：缺少 ix_archived_orders_placed';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE tablename = 'archived_stock_movements' AND indexname = 'ix_archived_stock_created') THEN
    RAISE EXCEPTION '0021 升级断言失败：缺少 ix_archived_stock_created';
  END IF;
  IF (SELECT count(*) FROM pg_constraint
       WHERE conrelid IN ('archive_batches'::regclass, 'archived_orders'::regclass,
                          'archived_stock_movements'::regclass)
         AND contype = 'c') < 11 THEN
    RAISE EXCEPTION '0021 升级断言失败：归档表 CHECK 约束缺失';
  END IF;
  IF has_table_privilege('b2b_app', 'archived_orders', 'UPDATE')
     OR has_table_privilege('b2b_app', 'archived_orders', 'DELETE')
     OR has_table_privilege('b2b_app', 'archive_batches', 'DELETE') THEN
    RAISE EXCEPTION '0021 升级断言失败：冷表/批次权限过宽（应只追加、批次不可删）';
  END IF;
END $$;
