-- =============================================================================
-- 0024 升级路径断言（0023 库只补应用 0024：salespeople 表 + 状态索引 + 授权；不回填权限组）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0024_upgrade_assert.sql
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
  v_perms    text[];
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 24 THEN
    RAISE EXCEPTION '0024 升级断言失败：schema_migrations 应为 24 行（1..24），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24' THEN
    RAISE EXCEPTION '0024 升级断言失败：版本应为 1..24，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  IF to_regclass('public.salespeople') IS NULL THEN
    RAISE EXCEPTION '0024 升级断言失败：缺少 salespeople 表';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'salespeople'
         AND column_name IN ('id','identity_id','name','phone','region_text','remark',
                             'status','created_at','updated_at')) <> 9 THEN
    RAISE EXCEPTION '0024 升级断言失败：salespeople 列不齐';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'salespeople'
                    AND indexname = 'ix_salespeople_status') THEN
    RAISE EXCEPTION '0024 升级断言失败：缺少 ix_salespeople_status';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'salespeople', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'salespeople', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'salespeople', 'UPDATE')
     OR has_table_privilege('b2b_app', 'salespeople', 'DELETE')
     OR NOT has_table_privilege('b2b_login', 'salespeople', 'SELECT')
     OR NOT has_table_privilege('b2b_login', 'salespeople', 'INSERT')
     OR NOT has_table_privilege('b2b_login', 'salespeople', 'UPDATE')
     OR has_table_privilege('b2b_login', 'salespeople', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'salespeople', 'SELECT')
     OR has_table_privilege('b2b_ro', 'salespeople', 'INSERT')
     OR NOT has_sequence_privilege('b2b_app', 'salespeople_id_seq', 'USAGE') THEN
    RAISE EXCEPTION '0024 升级断言失败：salespeople 角色授权不齐或过宽';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'salespeople'
                    AND indexname = 'ix_salespeople_status'
                    AND indexdef LIKE '%(status, id)%') THEN
    RAISE EXCEPTION '0024 升级断言失败：ix_salespeople_status 不是 (status, id) 复合索引';
  END IF;

  -- 升级前夹具权限组不得被自动追加 salesman.manage（迁移不回填）
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0024升级普通组';
  IF v_perms IS NULL THEN
    RAISE EXCEPTION '0024 升级断言失败：缺少升级夹具「0024升级普通组」';
  END IF;
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0024 升级断言失败：存量权限组被扩权，实际 %', v_perms;
  END IF;

  -- 历史客户归属不被迁移改动（升级夹具须保留原业务员）
  IF NOT EXISTS (SELECT 1 FROM customers
                  WHERE company_name = '0024升级归属客户'
                    AND salesperson_id IS NOT NULL) THEN
    RAISE EXCEPTION '0024 升级断言失败：升级前客户归属缺失或被清空';
  END IF;
END $$;
