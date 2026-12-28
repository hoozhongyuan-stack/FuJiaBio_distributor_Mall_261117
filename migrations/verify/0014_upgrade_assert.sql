-- =============================================================================
-- 0014 升级路径断言（0013 + 0015 + 0016 升级库只补应用 0014）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0014_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0014 UPGRADE ASSERTIONS PASSED。
-- 说明：本步版本表为 1..16（共 16 行）；0014 在 0013/0015/0016 之后补应用。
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
  v_def      text;
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 16 THEN
    RAISE EXCEPTION '0014 升级断言失败：schema_migrations 应为 16 行（1..16），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16' THEN
    RAISE EXCEPTION '0014 升级断言失败：版本应为 1..16，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 14)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version <> 14)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0014 升级断言失败：版本 14 登记时间早于历史版本';
  END IF;

  IF to_regclass('public.stock_counts') IS NULL
     OR to_regclass('public.stock_count_items') IS NULL
     OR to_regclass('public.stock_shortage_tickets') IS NULL
     OR to_regclass('public.transfers') IS NULL
     OR to_regclass('public.transfer_items') IS NULL
     OR to_regclass('public.transfer_variances') IS NULL
     OR to_regclass('public.v_stock_in_transit') IS NULL
     OR to_regclass('public.v_transfer_progress') IS NULL
     OR to_regclass('public.v_stock_loss_docs') IS NULL THEN
    RAISE EXCEPTION '0014 升级断言失败：缺少库存作业对象或视图';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'stock_counts'::regclass AND conname = 'ck_stock_counts_snapshot'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'stock_count_items'::regclass AND conname = 'ck_sci_transfer_warehouse'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'stock_shortage_tickets'::regclass AND conname = 'ck_sst_resolved'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'transfers'::regclass AND conname = 'ck_transfers_warehouses'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'transfer_items'::regclass AND conname = 'ck_transfer_items_progress'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'transfer_variances'::regclass AND conname = 'ck_tv_shape'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'outbounds'::regclass AND conname = 'ck_outbounds_reason'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'outbounds'::regclass AND conname = 'ck_outbounds_source'
  ) THEN
    RAISE EXCEPTION '0014 升级断言失败：缺少盘点/工单/调拨/差异/出库护栏约束';
  END IF;

  -- 0013 的 doc_type 闭集已被替换为含库存作业四类的新约束（历史流水不受影响）。
  SELECT pg_get_constraintdef(oid) INTO v_def
    FROM pg_constraint
   WHERE conrelid = 'doc_status_logs'::regclass AND conname = 'ck_doc_status_logs_doc_type';
  IF v_def IS NULL OR v_def NOT LIKE '%stock_count%' OR v_def NOT LIKE '%transfer%'
     OR v_def NOT LIKE '%supplier_settlement%' THEN
    RAISE EXCEPTION '0014 升级断言失败：doc_type 闭集未同时覆盖采购与库存作业类型（%）',
      COALESCE(v_def, '<缺失>');
  END IF;

  -- outbounds 扩展列存在且历史行可读（销售出库不受影响）。
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_name = 'outbounds' AND column_name = 'reason'
  ) OR NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_name = 'outbounds' AND column_name = 'source_type'
  ) OR NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_name = 'outbounds' AND column_name = 'source_id'
  ) THEN
    RAISE EXCEPTION '0014 升级断言失败：outbounds 扩展列缺失';
  END IF;

  -- 只追加：差异核销不得 UPDATE / DELETE。
  IF has_table_privilege('b2b_app', 'transfer_variances', 'UPDATE')
     OR has_table_privilege('b2b_app', 'transfer_variances', 'DELETE') THEN
    RAISE EXCEPTION '0014 升级断言失败：transfer_variances 的 UPDATE/DELETE 权限未收回';
  END IF;

  -- 0013 / 0015 / 0016 已有对象不受影响。
  IF to_regclass('public.suppliers') IS NULL
     OR to_regclass('public.doc_status_logs') IS NULL
     OR to_regclass('public.invoices') IS NULL
     OR to_regclass('public.supplier_settlements') IS NULL THEN
    RAISE EXCEPTION '0014 升级断言失败：既有采购/财务对象丢失';
  END IF;
END $$;

\echo ALL 0014 UPGRADE ASSERTIONS PASSED
