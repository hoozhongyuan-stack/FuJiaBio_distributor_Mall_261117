-- =============================================================================
-- 0026 升级路径断言（0025 库只补应用 0026：协议主档 + 版本表 + 部分唯一索引 + 授权；
-- 不回填 agreement.manage，不改既有对象）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0026_upgrade_assert.sql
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
  IF v_count <> 26 THEN
    RAISE EXCEPTION '0026 升级断言失败：schema_migrations 应为 26 行（1..26），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26' THEN
    RAISE EXCEPTION '0026 升级断言失败：版本应为 1..26，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  IF to_regclass('public.agreements') IS NULL
     OR to_regclass('public.agreement_versions') IS NULL THEN
    RAISE EXCEPTION '0026 升级断言失败：缺少 agreements / agreement_versions 表';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'agreements') <> 4 THEN
    RAISE EXCEPTION '0026 升级断言失败：agreements 列数异常';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'agreement_versions') <> 9 THEN
    RAISE EXCEPTION '0026 升级断言失败：agreement_versions 列数异常';
  END IF;
  IF (SELECT count(*) FROM agreements WHERE code IN ('register', 'privacy')) <> 2
     OR (SELECT count(*) FROM agreements) <> 2 THEN
    RAISE EXCEPTION '0026 升级断言失败：未预置 register / privacy 协议主档';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'agreement_versions'
                    AND indexname = 'ux_agreement_published') THEN
    RAISE EXCEPTION '0026 升级断言失败：缺少部分唯一索引 ux_agreement_published';
  END IF;

  IF NOT has_table_privilege('b2b_app', 'agreements', 'SELECT')
     OR has_table_privilege('b2b_app', 'agreements', 'INSERT')
     OR has_table_privilege('b2b_app', 'agreements', 'UPDATE')
     OR has_table_privilege('b2b_app', 'agreements', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'agreement_versions', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'agreement_versions', 'INSERT')
     OR has_table_privilege('b2b_app', 'agreement_versions', 'UPDATE')
     OR has_table_privilege('b2b_app', 'agreement_versions', 'DELETE')
     OR NOT has_column_privilege('b2b_app', 'agreement_versions', 'status', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'agreement_versions', 'published_at', 'UPDATE')
     OR has_column_privilege('b2b_app', 'agreement_versions', 'title', 'UPDATE')
     OR has_column_privilege('b2b_app', 'agreement_versions', 'content_html', 'UPDATE')
     OR NOT has_table_privilege('b2b_ro', 'agreements', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'agreement_versions', 'SELECT')
     OR has_table_privilege('b2b_ro', 'agreement_versions', 'INSERT') THEN
    RAISE EXCEPTION '0026 升级断言失败：agreements / agreement_versions 角色授权不齐或过宽';
  END IF;

  -- 升级前夹具权限组不得被自动追加 agreement.manage（迁移不回填）
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0026升级普通组';
  IF v_perms IS NULL THEN
    RAISE EXCEPTION '0026 升级断言失败：缺少升级夹具「0026升级普通组」';
  END IF;
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0026 升级断言失败：存量权限组被扩权，实际 %', v_perms;
  END IF;
END $$;
