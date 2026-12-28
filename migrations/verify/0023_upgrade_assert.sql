-- =============================================================================
-- 0023 升级路径断言（0022 库只补应用 0023：审核留痕列 + 等级索引 + 双权限组补 customer.view）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0023_upgrade_assert.sql
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count       bigint;
  v_versions    text;
  v_group_id    bigint;
  v_member_id   bigint;
  v_perms       text[];
  v_audit_count bigint;
  v_outbox_count bigint;
  v_auth_version bigint;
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

  -- 权限回填只作用于同时持有 admin.identity + admin.permission 的组，且只补 customer.view
  SELECT id INTO v_group_id FROM permission_groups WHERE name = '0023升级超管组';
  IF v_group_id IS NULL THEN
    RAISE EXCEPTION '0023 升级断言失败：缺少升级夹具「0023升级超管组」';
  END IF;
  SELECT permissions INTO v_perms FROM permission_groups WHERE id = v_group_id;
  IF v_perms IS DISTINCT FROM ARRAY['admin.identity', 'admin.permission', 'customer.view'] THEN
    RAISE EXCEPTION '0023 升级断言失败：双权限组应只补 customer.view，实际 %', v_perms;
  END IF;
  IF v_perms && ARRAY['customer.approve', 'customer.edit'] THEN
    RAISE EXCEPTION '0023 升级断言失败：不得给存量组批量授予 customer.approve / customer.edit';
  END IF;

  -- 仅持 admin.identity 的组不得被扩权（安全返工第 2 条）
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0023升级仅身份组';
  IF v_perms IS DISTINCT FROM ARRAY['admin.identity'] THEN
    RAISE EXCEPTION '0023 升级断言失败：仅 admin.identity 组被扩权，实际 %', v_perms;
  END IF;

  -- 普通业务组不得被扩权
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0023升级普通组';
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0023 升级断言失败：普通业务组被扩权，实际 %', v_perms;
  END IF;

  -- 同一事务口径：目标组成员 auth_version bump、permission.change 审计、permission.changed 事件
  SELECT sc.identity_id INTO v_member_id
    FROM staff_credentials sc
   WHERE sc.group_id = v_group_id
   ORDER BY sc.identity_id
   LIMIT 1;
  IF v_member_id IS NULL THEN
    RAISE EXCEPTION '0023 升级断言失败：目标组缺少成员夹具（无法验证 auth_version）';
  END IF;
  SELECT auth_version INTO v_auth_version
    FROM principal_auth_version WHERE identity_id = v_member_id;
  IF v_auth_version IS DISTINCT FROM 2 THEN
    RAISE EXCEPTION '0023 升级断言失败：目标组成员 auth_version 应 bump 到 2，实际 %',
      COALESCE(v_auth_version::text, '<无记录>');
  END IF;

  SELECT count(*) INTO v_audit_count
    FROM audit_logs
   WHERE action = 'permission.change'
     AND object_type = 'permission_group'
     AND object_id = v_group_id
     AND actor_identity = 'system:migration:0023'
     AND before_data->'permissions' = '["admin.identity","admin.permission"]'::jsonb
     AND after_data->'permissions' = '["admin.identity","admin.permission","customer.view"]'::jsonb;
  IF v_audit_count <> 1 THEN
    RAISE EXCEPTION '0023 升级断言失败：权限回填缺少 permission.change 前后快照审计（% 条）',
      v_audit_count;
  END IF;

  SELECT count(*) INTO v_outbox_count
    FROM outbox_events
   WHERE event_type = 'permission.changed'
     AND aggregate_type = 'permission_group'
     AND aggregate_id = v_group_id;
  IF v_outbox_count <> 1 THEN
    RAISE EXCEPTION '0023 升级断言失败：权限回填缺少 permission.changed 事件（% 条）',
      v_outbox_count;
  END IF;

  -- 仅身份组与普通组不得产生权限变更审计/事件
  IF EXISTS (
    SELECT 1 FROM audit_logs a
      JOIN permission_groups g ON g.id = a.object_id
     WHERE a.action = 'permission.change'
       AND g.name IN ('0023升级仅身份组', '0023升级普通组')
  ) THEN
    RAISE EXCEPTION '0023 升级断言失败：非目标组不应有 permission.change 审计';
  END IF;

  -- 不新增「一客一价」表（customer_prices 保持 0001 原状）
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'customer_prices') <> 6 THEN
    RAISE EXCEPTION '0023 升级断言失败：customer_prices 结构被改动';
  END IF;
END $$;
