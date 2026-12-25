-- =============================================================================
-- 0029 未来迁移护栏断言（模拟未来新增迁移 0030 占位升级后，0029 导出类型扩集
-- 与 0028 手工入库结构/数据不变；0030 占位只允许在 CI 临时目录生成，
-- 不得进入仓库 migrations/）
--
-- 用法：在 0029 升级断言之后，用占位 0030 迁移升级到 30 后再执行本脚本：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0029_future_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：「0029升级普通组」、0029 后新增的
-- `order_selected` 任务 EX202612250003、升级前快照表 _0029_future_snapshot(name, value)
-- （export_jobs / permission_groups）。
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
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 30 THEN
    RAISE EXCEPTION '0029 未来升级断言失败：schema_migrations 应为 30 行（1..30），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30' THEN
    RAISE EXCEPTION '0029 未来升级断言失败：版本应为 1..30，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- export_jobs 列 / 9 类闭集 / 索引 / 授权未被后续迁移改动
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'export_jobs') <> 16 THEN
    RAISE EXCEPTION '0029 未来升级断言失败：export_jobs 列结构被改动';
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
    RAISE EXCEPTION '0029 未来升级断言失败：export_jobs 导出类型闭集应精确等于 9 类，实际 %',
      COALESCE(v_types::text, '<空>');
  END IF;
  IF NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND tablename = 'export_jobs'
       AND indexname = 'ix_export_jobs_type_status'
       AND indexdef LIKE '%(export_type, status, created_at DESC)%'
  ) THEN
    RAISE EXCEPTION '0029 未来升级断言失败：ix_export_jobs_type_status 被删除或改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'export_jobs', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'export_jobs', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'export_jobs', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'export_jobs', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'export_jobs', 'SELECT')
     OR has_table_privilege('b2b_ro', 'export_jobs', 'INSERT')
     OR has_table_privilege('b2b_ro', 'export_jobs', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'export_jobs', 'DELETE') THEN
    RAISE EXCEPTION '0029 未来升级断言失败：export_jobs 角色授权被改动';
  END IF;

  -- 0028 手工入库表未被后续迁移改坏
  IF to_regclass('public.manual_stock_in_orders') IS NULL
     OR to_regclass('public.manual_stock_in_items') IS NULL
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'manual_stock_in_orders') <> 14
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items') <> 6 THEN
    RAISE EXCEPTION '0029 未来升级断言失败：0028 手工入库表结构被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM manual_stock_in_orders
                  WHERE doc_no = 'SG202612250001'
                    AND status = 'draft'
                    AND total_qty_base = 6
                    AND total_cost_cent = 1200) THEN
    RAISE EXCEPTION '0029 未来升级断言失败：0028 手工入库夹具数据被后续迁移改动';
  END IF;

  -- 真快照对比：0029 后新增任务与权限组不被后续迁移改写
  IF to_regclass('public._0029_future_snapshot') IS NULL THEN
    RAISE EXCEPTION '0029 未来升级断言失败：缺少快照表 _0029_future_snapshot';
  END IF;
  SELECT count(*) INTO v_expected FROM _0029_future_snapshot;
  IF v_expected <> 2 THEN
    RAISE EXCEPTION '0029 未来升级断言失败：快照表应有 2 行，实际 %', v_expected;
  END IF;
  FOR r IN SELECT name, value FROM _0029_future_snapshot ORDER BY name LOOP
    v_current := NULL;
    IF r.name = 'export_jobs' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM export_jobs t;
    ELSIF r.name = 'permission_groups' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM permission_groups t;
    ELSE
      RAISE EXCEPTION '0029 未来升级断言失败：快照表出现未知表 %', r.name;
    END IF;
    IF v_current IS DISTINCT FROM r.value THEN
      RAISE EXCEPTION '0029 未来升级断言失败：表 % 数据被后续迁移改动（原 %，现 %）',
        r.name, r.value, v_current;
    END IF;
  END LOOP;

  -- 权限组不被后续迁移自动回填授权项
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0029升级普通组';
  IF v_perms IS NULL OR v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0029 未来升级断言失败：存量权限组被扩权，实际 %', COALESCE(v_perms::text, '<空>');
  END IF;
END $$;
