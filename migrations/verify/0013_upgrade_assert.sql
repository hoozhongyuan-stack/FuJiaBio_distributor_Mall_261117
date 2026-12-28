-- =============================================================================
-- 0013 升级路径断言（0012 + 0015 升级库只补应用 0013）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0013_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0013 UPGRADE ASSERTIONS PASSED。
-- 说明：本步版本表为 1..12 + 13 + 15（共 14 行）；0013 在 0015 之后补应用。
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
  IF v_count <> 14 THEN
    RAISE EXCEPTION '0013 升级断言失败：schema_migrations 应为 14 行（1..12 + 13 + 15），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,15' THEN
    RAISE EXCEPTION '0013 升级断言失败：版本应为 1..12 + 13 + 15，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  -- 0013 在 0015 之后补应用（0015 已存在时执行器按版本号补齐缺失版本）。
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 13)
         >= (SELECT applied_at FROM schema_migrations WHERE version = 15)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0013 升级断言失败：版本 13 登记时间早于版本 15';
  END IF;

  IF to_regclass('public.doc_status_logs') IS NULL
     OR to_regclass('public.suppliers') IS NULL
     OR to_regclass('public.purchase_orders') IS NULL
     OR to_regclass('public.purchase_order_items') IS NULL
     OR to_regclass('public.purchase_receipts') IS NULL
     OR to_regclass('public.purchase_receipt_items') IS NULL
     OR to_regclass('public.purchase_returns') IS NULL
     OR to_regclass('public.purchase_return_items') IS NULL
     OR to_regclass('public.supplier_payments') IS NULL
     OR to_regclass('public.supplier_ledger_entries') IS NULL
     OR to_regclass('public.v_supplier_balance') IS NULL
     OR to_regclass('public.v_purchase_order_progress') IS NULL THEN
    RAISE EXCEPTION '0013 升级断言失败：缺少采购/供应商对象或视图';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'supplier_ledger_entries'::regclass AND conname = 'ck_sle_sign'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'supplier_ledger_entries'::regclass AND conname = 'ux_sle_source'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'purchase_order_items'::regclass AND conname = 'ck_poi_progress'
  ) THEN
    RAISE EXCEPTION '0013 升级断言失败：缺少往来符号/来源唯一/采购进度约束';
  END IF;

  -- 只追加：运行角色不得 UPDATE / DELETE 往来与单据状态流水。
  IF has_table_privilege('b2b_app', 'supplier_ledger_entries', 'UPDATE')
     OR has_table_privilege('b2b_app', 'supplier_ledger_entries', 'DELETE')
     OR has_table_privilege('b2b_app', 'doc_status_logs', 'UPDATE')
     OR has_table_privilege('b2b_app', 'doc_status_logs', 'DELETE') THEN
    RAISE EXCEPTION '0013 升级断言失败：只追加表的 UPDATE/DELETE 权限未收回';
  END IF;

  -- 0015 已建对象不受影响（发票与结算仍在）。
  IF to_regclass('public.invoices') IS NULL
     OR to_regclass('public.commission_settlements') IS NULL THEN
    RAISE EXCEPTION '0013 升级断言失败：0015 已有对象丢失';
  END IF;
END $$;

\echo ALL 0013 UPGRADE ASSERTIONS PASSED
