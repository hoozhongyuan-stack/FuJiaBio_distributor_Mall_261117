-- =============================================================================
-- 0023 升级路径断言（0022 库只补应用 0023：审核留痕列 + 等级索引 + 管理组权限回填）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0023_upgrade_assert.sql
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
  IF v_count <> 23 THEN
    RAISE EXCEPTION '0023 升级断言失败：schema_migrations 应为 23 行（1..23），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23' THEN
    RAISE EXCEPTION '0023 升级断言失败：版本应为 1..23，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'customers'
         AND column_name IN ('reviewed_by', 'reviewed_at')) <> 2 THEN
    RAISE EXCEPTION '0023 升级断言失败：customers 缺少 reviewed_by / reviewed_at';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'customers'
                    AND indexname = 'ix_customers_level') THEN
    RAISE EXCEPTION '0023 升级断言失败：缺少 ix_customers_level';
  END IF;
  -- 历史已通过客户按 approved_at 回填 reviewed_at
  IF EXISTS (SELECT 1 FROM customers
              WHERE status = 'approved' AND approved_at IS NOT NULL AND reviewed_at IS NULL) THEN
    RAISE EXCEPTION '0023 升级断言失败：历史已通过客户 reviewed_at 未回填';
  END IF;
  IF EXISTS (SELECT 1 FROM customers
              WHERE company_name = '0023升级公司'
                AND reviewed_at IS DISTINCT FROM approved_at) THEN
    RAISE EXCEPTION '0023 升级断言失败：升级前已通过客户的 reviewed_at 与 approved_at 不一致';
  END IF;
  -- 管理类权限组补齐客户模块授权项（若存在）
  IF EXISTS (SELECT 1 FROM permission_groups
              WHERE (permissions && ARRAY['admin.identity', 'admin.permission'])
                AND NOT (permissions @> ARRAY['customer.view', 'customer.approve', 'customer.edit'])) THEN
    RAISE EXCEPTION '0023 升级断言失败：管理类权限组缺少客户模块授权项';
  END IF;
  IF EXISTS (SELECT 1 FROM permission_groups WHERE name = '0023升级超管组')
     AND NOT EXISTS (SELECT 1 FROM permission_groups
                      WHERE name = '0023升级超管组'
                        AND permissions @> ARRAY['customer.view', 'customer.approve', 'customer.edit']) THEN
    RAISE EXCEPTION '0023 升级断言失败：升级前超管组未补齐客户模块授权项';
  END IF;
  -- 不新增「一客一价」表（customer_prices 保持 0001 原状）
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'customer_prices') <> 6 THEN
    RAISE EXCEPTION '0023 升级断言失败：customer_prices 结构被改动';
  END IF;
END $$;
