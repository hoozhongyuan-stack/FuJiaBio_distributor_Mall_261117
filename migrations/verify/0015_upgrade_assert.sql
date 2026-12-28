-- =============================================================================
-- 0015 升级路径断言（0012 升级库只应用 0015）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0015_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0015 UPGRADE ASSERTIONS PASSED。
-- 说明：0013/0014 保留给采购/库存作业切片，本步版本表为 1..12 + 15（共 13 行）。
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
  IF v_count <> 13 THEN
    RAISE EXCEPTION '0015 升级断言失败：schema_migrations 应为 13 行（1..12 + 15），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,15' THEN
    RAISE EXCEPTION '0015 升级断言失败：版本应为 1..12 + 15，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 15)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 15)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0015 升级断言失败：版本 15 登记时间早于历史版本';
  END IF;

  IF to_regclass('public.invoice_titles') IS NULL
     OR to_regclass('public.invoice_applications') IS NULL
     OR to_regclass('public.invoices') IS NULL
     OR to_regclass('public.invoice_red_flushes') IS NULL
     OR to_regclass('public.v_order_invoice_quota') IS NULL THEN
    RAISE EXCEPTION '0015 升级断言失败：缺少发票对象或额度视图';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'invoices'::regclass AND conname = 'ck_inv_status_red'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'invoice_applications'::regclass AND conname = 'ck_ia_reviewed'
  ) THEN
    RAISE EXCEPTION '0015 升级断言失败：缺少发票状态/审核约束';
  END IF;

  IF to_regclass('public.commission_settlements') IS NULL
     OR to_regclass('public.delivery_fee_settlements') IS NULL
     OR to_regclass('public.cash_ledger_entries') IS NULL
     OR to_regclass('public.v_customer_settlement') IS NULL
     OR to_regclass('public.v_courier_cash_outstanding') IS NULL THEN
    RAISE EXCEPTION '0015 升级断言失败：缺少财务结算/代收对象';
  END IF;
END $$;

\echo ALL 0015 UPGRADE ASSERTIONS PASSED
