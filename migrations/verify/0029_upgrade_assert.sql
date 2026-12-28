-- =============================================================================
-- 0029 升级路径断言（0028 库只补应用 0029，且不得改坏 0028 的表结构/约束/
-- 索引/授权/数据；既有 export_jobs 数据行逐行快照守恒）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0029_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：
--   - 0028：手工入库单 SG202612250001 与明细、权限组「0028升级普通组」
--   - 0029：权限组「0029升级普通组」、旧类型 export_jobs 行 EX202612250001/2
--   - 升级前快照表 _0029_upgrade_snapshot(name, value)（export_jobs /
--     manual_stock_in_orders / manual_stock_in_items / permission_groups）
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_expected bigint;
  v_versions text;
  v_perms    text[];
  v_current  text;
  v_types    text[];
  v_expected_types text[];
  r          record;
BEGIN
  -- 版本表闭集 1..29
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 29 THEN
    RAISE EXCEPTION '0029 升级断言失败：schema_migrations 应为 29 行（1..29），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29' THEN
    RAISE EXCEPTION '0029 升级断言失败：版本应为 1..29，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- ---------------------------------------------------------------------------
  -- A) 0029 自身：export_jobs 约束 / 索引 / 列 / 授权
  -- ---------------------------------------------------------------------------
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'export_jobs') <> 16 THEN
    RAISE EXCEPTION '0029 升级断言失败：export_jobs 列数被改动（应保持 16 列）';
  END IF;
  SELECT array_agg(lit ORDER BY lit) INTO v_types
    FROM (
      SELECT (regexp_matches(c.def, '''([^'']+)''(::text)?', 'g'))[1] AS lit
        FROM (
          SELECT pg_get_constraintdef(oid) AS def
            FROM pg_constraint
           WHERE conrelid = 'export_jobs'::regclass
             AND conname = 'export_jobs_export_type_check'
             AND contype = 'c'
        ) c
    ) s;
  v_expected_types := ARRAY(
    SELECT v
      FROM unnest(ARRAY[
        'daily_orders', 'daily_stock', 'order', 'order_selected',
        'reconciliation_customers', 'reconciliation_suppliers',
        'variance_register', 'sales_receipts', 'recovery_records'
      ]) AS t(v)
     ORDER BY v
  );
  IF v_types IS DISTINCT FROM v_expected_types THEN
    RAISE EXCEPTION '0029 升级断言失败：export_jobs_export_type_check 取值集合应精确等于 9 类闭集，实际 %',
      COALESCE(v_types::text, '<空>');
  END IF;
  IF NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND tablename = 'export_jobs'
       AND indexname = 'ix_export_jobs_type_status'
       AND indexdef LIKE '%(export_type, status, created_at DESC)%'
  ) THEN
    RAISE EXCEPTION '0029 升级断言失败：ix_export_jobs_type_status 缺失或列序不符';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'export_jobs', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'export_jobs', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'export_jobs', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'export_jobs', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'export_jobs', 'SELECT')
     OR has_table_privilege('b2b_ro', 'export_jobs', 'INSERT')
     OR has_table_privilege('b2b_ro', 'export_jobs', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'export_jobs', 'DELETE') THEN
    RAISE EXCEPTION '0029 升级断言失败：export_jobs 角色授权被改动';
  END IF;

  -- ---------------------------------------------------------------------------
  -- B) 0028 manual_stock_in_orders / manual_stock_in_items 不变
  -- ---------------------------------------------------------------------------
  IF to_regclass('public.manual_stock_in_orders') IS NULL
     OR to_regclass('public.manual_stock_in_items') IS NULL THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库表消失';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'manual_stock_in_orders') <> 14
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items') <> 6 THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库表列结构被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conrelid = 'manual_stock_in_items'::regclass
                    AND conname = 'ck_msi_item_amount')
     OR NOT EXISTS (SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'manual_stock_in_items'::regclass
                       AND pg_get_constraintdef(oid) LIKE '%unit_cost_cent > 0%')
     OR NOT EXISTS (SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'manual_stock_in_orders'::regclass
                       AND conname = 'ck_msi_confirmed') THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库约束被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'manual_stock_in_orders'
                    AND indexname = 'ix_msi_orders_warehouse_date')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'manual_stock_in_orders'
                       AND indexname = 'ix_msi_orders_status')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'manual_stock_in_items'
                       AND indexname = 'ix_msi_items_order')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'stock_movements'
                       AND indexname = 'ux_movements_manual_stock_in_item') THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库索引/流水幂等索引被改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'UPDATE')
     OR has_table_privilege('b2b_app', 'manual_stock_in_orders', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'INSERT')
     OR has_table_privilege('b2b_app', 'manual_stock_in_items', 'UPDATE')
     OR has_table_privilege('b2b_app', 'manual_stock_in_items', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'manual_stock_in_items', 'SELECT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'INSERT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'DELETE') THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库角色授权被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM manual_stock_in_orders
                  WHERE doc_no = 'SG202612250001'
                    AND status = 'draft'
                    AND total_qty_base = 6
                    AND total_cost_cent = 1200) THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库单夹具数据被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM manual_stock_in_items i
                   JOIN manual_stock_in_orders o ON o.id = i.order_id
                  WHERE o.doc_no = 'SG202612250001'
                    AND i.qty_base = 6
                    AND i.unit_cost_cent = 200
                    AND i.amount_cent = 1200) THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 手工入库明细夹具数据被改动';
  END IF;

  -- ---------------------------------------------------------------------------
  -- C) 数据快照守恒（export_jobs / 0028 两张表 / permission_groups 逐行内容）
  -- ---------------------------------------------------------------------------
  IF to_regclass('public._0029_upgrade_snapshot') IS NULL THEN
    RAISE EXCEPTION '0029 升级断言失败：缺少升级前快照表 _0029_upgrade_snapshot';
  END IF;
  SELECT count(*) INTO v_expected FROM _0029_upgrade_snapshot;
  IF v_expected <> 4 THEN
    RAISE EXCEPTION '0029 升级断言失败：快照表应有 4 行，实际 %', v_expected;
  END IF;
  FOR r IN SELECT name, value FROM _0029_upgrade_snapshot ORDER BY name LOOP
    v_current := NULL;
    IF r.name = 'export_jobs' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM export_jobs t;
    ELSIF r.name = 'manual_stock_in_orders' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM manual_stock_in_orders t;
    ELSIF r.name = 'manual_stock_in_items' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM manual_stock_in_items t;
    ELSIF r.name = 'permission_groups' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM permission_groups t;
    ELSE
      RAISE EXCEPTION '0029 升级断言失败：快照表出现未知表 %', r.name;
    END IF;
    IF v_current IS DISTINCT FROM r.value THEN
      RAISE EXCEPTION '0029 升级断言失败：表 % 数据被 0029 改动（升级前 %，升级后 %）',
        r.name, r.value, v_current;
    END IF;
  END LOOP;

  -- ---------------------------------------------------------------------------
  -- D) 迁移不回填授权项（存量权限组保持原值）
  -- ---------------------------------------------------------------------------
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0029升级普通组';
  IF v_perms IS NULL OR v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0029 升级断言失败：0029 升级夹具权限组被改动，实际 %', COALESCE(v_perms::text, '<空>');
  END IF;
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0028升级普通组';
  IF v_perms IS NULL OR v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0029 升级断言失败：0028 升级夹具权限组被扩权，实际 %', COALESCE(v_perms::text, '<空>');
  END IF;
END $$;
