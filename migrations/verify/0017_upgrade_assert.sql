-- =============================================================================
-- 0017 升级路径断言（0016 库只补应用 0017：台账扩列 + 历史回填 + 结算付款记录）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0017_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0017 UPGRADE ASSERTIONS PASSED。
-- 前置：CI 在应用 0017 之前已按 ci.yml 的「0017 升级前夹具」种入
--       XS0017UP / PS0017UP / ZF0017UP / TK0017UP / JS0017UP。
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
  IF v_count <> 17 THEN
    RAISE EXCEPTION '0017 升级断言失败：schema_migrations 应为 17 行（1..17），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17' THEN
    RAISE EXCEPTION '0017 升级断言失败：版本应为 1..17，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 17)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 17)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0017 升级断言失败：版本 17 登记时间早于历史版本';
  END IF;

  IF to_regclass('public.settlement_payments') IS NULL
     OR to_regclass('public.cash_ledger_coverage') IS NULL THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少 settlement_payments / cash_ledger_coverage';
  END IF;

  -- 台账扩列与具名约束（复用 0015 已建表，不重建）。
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_name = 'cash_ledger_entries' AND column_name = 'business_date'
  ) OR EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_name = 'cash_ledger_entries' AND column_name = 'entry_date'
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：业务日列未统一为 business_date';
  END IF;

  IF (SELECT count(*) FROM pg_constraint
        WHERE conrelid = 'cash_ledger_entries'::regclass
          AND conname IN ('ck_cle_kind','ck_cle_sign','ck_cle_direction','ck_cle_subject')) <> 4 THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少台账具名约束';
  END IF;

  IF (SELECT count(*) FROM pg_indexes
        WHERE tablename = 'cash_ledger_entries'
          AND indexname IN ('ux_cle_collected_task','ux_cle_event_key')) <> 2 THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少台账唯一索引';
  END IF;

  IF (SELECT count(*) FROM cash_ledger_coverage) <> 1 THEN
    RAISE EXCEPTION '0017 升级断言失败：覆盖起点应恰好一行';
  END IF;

  -- 历史回填可追溯到源单据（source_type / source_id / source_no）。
  IF NOT EXISTS (
    SELECT 1 FROM cash_ledger_entries
     WHERE kind = 'collected' AND backfilled AND source_type = 'cash_collection'
       AND source_no = 'PS0017UP' AND amount_cent = 52000
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少签收代收回填行（PS0017UP）';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM cash_ledger_entries
     WHERE kind = 'remitted' AND backfilled AND source_type = 'cash_collection'
       AND source_no = 'PS0017UP' AND amount_cent = -30000
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少交款回填行（按 confirmed_cent 汇总）';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM cash_ledger_entries
     WHERE kind = 'payment' AND backfilled AND source_type = 'payment'
       AND source_no = 'ZF0017UP' AND amount_cent = 9000
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少在线收款回填行（ZF0017UP）';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM cash_ledger_entries
     WHERE kind = 'refund_offset' AND backfilled AND source_type = 'refund'
       AND source_no = 'TK0017UP' AND amount_cent = -2000
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少退款回填行（TK0017UP）';
  END IF;

  -- 未成功的退款不得进台账（0009 升级夹具里的 pending 退款）。
  IF EXISTS (
    SELECT 1 FROM cash_ledger_entries WHERE source_no = 'TK0009UP'
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：未成功退款被回填进台账';
  END IF;

  -- 历史已付结算回填一条 legacy 汇总行。
  IF NOT EXISTS (
    SELECT 1 FROM settlement_payments
     WHERE payment_no = 'LEGACY-JS0017UP' AND method = 'legacy'
       AND object_type = 'commission_settlement' AND amount_cent = 3000
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少历史已付结算的 legacy 回填行';
  END IF;

  -- 复评 P2：付款记录必须外键到结算单（ON DELETE RESTRICT）且金额 > 0。
  IF (SELECT count(*) FROM pg_constraint
        WHERE conrelid = 'settlement_payments'::regclass
          AND contype = 'f'
          AND confrelid IN ('commission_settlements'::regclass, 'delivery_fee_settlements'::regclass)) <> 2 THEN
    RAISE EXCEPTION '0017 升级断言失败：settlement_payments 缺少结算单外键';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'settlement_payments'::regclass AND conname = 'ck_sp_object'
  ) THEN
    RAISE EXCEPTION '0017 升级断言失败：缺少 ck_sp_object 互斥绑定约束';
  END IF;

  -- 只追加权限。
  IF has_table_privilege('b2b_app', 'cash_ledger_entries', 'UPDATE')
     OR has_table_privilege('b2b_app', 'cash_ledger_entries', 'DELETE')
     OR has_table_privilege('b2b_app', 'settlement_payments', 'UPDATE')
     OR has_table_privilege('b2b_app', 'settlement_payments', 'DELETE') THEN
    RAISE EXCEPTION '0017 升级断言失败：台账/付款记录未收回 UPDATE/DELETE';
  END IF;
END $$;

\echo ALL 0017 UPGRADE ASSERTIONS PASSED
