-- =============================================================================
-- 0028 未来迁移护栏断言（模拟未来新增迁移 0029 占位升级后，0028 手工入库表
-- 结构与数据不变；0029 占位只允许在 CI 临时目录生成，不得进入仓库 migrations/）
--
-- 用法：在 0028 升级断言之后，用占位 0029 迁移升级到 29 后再执行本脚本：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0028_future_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：「0028升级普通组」、手工入库单 SG202612250001 与明细、
-- 以及升级前快照表 _0028_future_snapshot(name, value)（2 行：订单头/明细）。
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
  r          record;
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 29 THEN
    RAISE EXCEPTION '0028 未来升级断言失败：schema_migrations 应为 29 行（1..29），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29' THEN
    RAISE EXCEPTION '0028 未来升级断言失败：版本应为 1..29，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- 0028 表结构 / 约束 / 索引未被后续迁移改动
  IF to_regclass('public.manual_stock_in_orders') IS NULL
     OR to_regclass('public.manual_stock_in_items') IS NULL THEN
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库表消失';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'manual_stock_in_orders') <> 14
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items') <> 6 THEN
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库表列结构被改动';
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
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库约束被改动';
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
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库索引/流水幂等索引被改动';
  END IF;

  -- 角色授权未被扩大或收窄
  IF NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'UPDATE')
     OR has_table_privilege('b2b_app', 'manual_stock_in_orders', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'INSERT')
     OR has_table_privilege('b2b_app', 'manual_stock_in_items', 'UPDATE')
     OR has_table_privilege('b2b_app', 'manual_stock_in_items', 'DELETE')
     OR NOT has_sequence_privilege('b2b_app', 'manual_stock_in_orders_id_seq', 'USAGE')
     OR NOT has_sequence_privilege('b2b_app', 'manual_stock_in_items_id_seq', 'USAGE')
     OR NOT has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'manual_stock_in_items', 'SELECT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'INSERT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'DELETE')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_items', 'INSERT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_items', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_items', 'DELETE') THEN
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库角色授权被改动';
  END IF;

  -- 0028 夹具数据未被后续迁移改写
  IF NOT EXISTS (SELECT 1 FROM manual_stock_in_orders
                  WHERE doc_no = 'SG202612250001'
                    AND status = 'draft'
                    AND total_qty_base = 6
                    AND total_cost_cent = 1200) THEN
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库单夹具数据被后续迁移改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM manual_stock_in_items i
                   JOIN manual_stock_in_orders o ON o.id = i.order_id
                  WHERE o.doc_no = 'SG202612250001'
                    AND i.qty_base = 6
                    AND i.unit_cost_cent = 200
                    AND i.amount_cent = 1200) THEN
    RAISE EXCEPTION '0028 未来升级断言失败：手工入库明细夹具数据被后续迁移改动';
  END IF;

  IF to_regclass('public._0028_future_snapshot') IS NULL THEN
    RAISE EXCEPTION '0028 未来升级断言失败：缺少快照表 _0028_future_snapshot';
  END IF;
  SELECT count(*) INTO v_expected FROM _0028_future_snapshot;
  IF v_expected <> 2 THEN
    RAISE EXCEPTION '0028 未来升级断言失败：快照表应有 2 行，实际 %', v_expected;
  END IF;
  FOR r IN SELECT name, value FROM _0028_future_snapshot ORDER BY name LOOP
    IF r.name = 'manual_stock_in_orders' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM manual_stock_in_orders t;
    ELSIF r.name = 'manual_stock_in_items' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM manual_stock_in_items t;
    ELSE
      RAISE EXCEPTION '0028 未来升级断言失败：快照表出现未知表 %', r.name;
    END IF;
    IF v_current IS DISTINCT FROM r.value THEN
      RAISE EXCEPTION '0028 未来升级断言失败：表 % 数据被后续迁移改动（原 %，现 %）',
        r.name, r.value, v_current;
    END IF;
  END LOOP;

  -- 权限组不被后续迁移自动回填授权项
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0028升级普通组';
  IF v_perms IS NULL OR v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0028 未来升级断言失败：存量权限组被扩权，实际 %', COALESCE(v_perms::text, '<空>');
  END IF;
END $$;
