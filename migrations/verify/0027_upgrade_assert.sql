-- =============================================================================
-- 0027 升级路径断言（0026 库只补应用 0027：materials.kind 扩 video +
-- material_groups + materials.group_id/索引 + 授权；不回填 material.manage，
-- 存量素材 kind/group_id 不变）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0027_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：「0027升级普通组」「0027升级存量素材」
-- 「0027升级存量文件素材」与升级前快照表「_0027_upgrade_counts」。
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
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 27 THEN
    RAISE EXCEPTION '0027 升级断言失败：schema_migrations 应为 27 行（1..27），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27' THEN
    RAISE EXCEPTION '0027 升级断言失败：版本应为 1..27，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  IF to_regclass('public.material_groups') IS NULL THEN
    RAISE EXCEPTION '0027 升级断言失败：缺少 material_groups 表';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'material_groups') <> 5 THEN
    RAISE EXCEPTION '0027 升级断言失败：material_groups 列数异常';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'materials') <> 7
     OR NOT EXISTS (SELECT 1 FROM information_schema.columns
                     WHERE table_schema = 'public' AND table_name = 'materials'
                       AND column_name = 'group_id' AND is_nullable = 'YES') THEN
    RAISE EXCEPTION '0027 升级断言失败：materials.group_id 列缺失或不可空';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'materials'
                    AND indexname = 'ix_materials_group_created') THEN
    RAISE EXCEPTION '0027 升级断言失败：缺少索引 ix_materials_group_created';
  END IF;

  -- 存量素材升级后 kind 不变、group_id 保持 NULL（默认未分组）
  IF NOT EXISTS (SELECT 1 FROM materials
                  WHERE name = '0027升级存量素材'
                    AND kind = 'image'
                    AND group_id IS NULL) THEN
    RAISE EXCEPTION '0027 升级断言失败：存量 image 素材 kind/group_id 被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM materials
                  WHERE name = '0027升级存量文件素材'
                    AND kind = 'file'
                    AND group_id IS NULL) THEN
    RAISE EXCEPTION '0027 升级断言失败：存量 file 素材 kind/group_id 被改动';
  END IF;

  -- 升级前后 materials 总行数与 group_id IS NULL 行数守恒（存量行均未分组）
  IF to_regclass('public._0027_upgrade_counts') IS NULL THEN
    RAISE EXCEPTION '0027 升级断言失败：缺少升级前快照表 _0027_upgrade_counts';
  END IF;
  SELECT total_rows INTO v_expected FROM _0027_upgrade_counts LIMIT 1;
  IF v_expected IS NULL THEN
    RAISE EXCEPTION '0027 升级断言失败：升级前快照表为空';
  END IF;
  SELECT count(*) INTO v_count FROM materials;
  IF v_count <> v_expected THEN
    RAISE EXCEPTION '0027 升级断言失败：materials 总行数不守恒（升级前 %，升级后 %）',
      v_expected, v_count;
  END IF;
  SELECT count(*) INTO v_count FROM materials WHERE group_id IS NULL;
  IF v_count <> v_expected THEN
    RAISE EXCEPTION '0027 升级断言失败：materials 未分组行数不守恒（升级前 %，升级后 group_id IS NULL %）',
      v_expected, v_count;
  END IF;

  -- 升级后 kind 闭集应已允许 video
  IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conrelid = 'materials'::regclass
                    AND conname = 'materials_kind_check'
                    AND pg_get_constraintdef(oid) LIKE '%video%') THEN
    RAISE EXCEPTION '0027 升级断言失败：materials.kind 约束未扩入 video';
  END IF;

  -- 角色最小权限
  IF NOT has_table_privilege('b2b_app', 'materials', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'materials', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'materials', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'materials', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'DELETE')
     OR NOT has_sequence_privilege('b2b_app', 'material_groups_id_seq', 'USAGE')
     OR NOT has_table_privilege('b2b_ro', 'materials', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'material_groups', 'SELECT')
     OR has_table_privilege('b2b_ro', 'material_groups', 'INSERT')
     OR has_table_privilege('b2b_ro', 'material_groups', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'material_groups', 'DELETE') THEN
    RAISE EXCEPTION '0027 升级断言失败：materials / material_groups 角色授权不齐或过宽';
  END IF;

  -- 升级前夹具权限组不得被自动追加 material.manage（迁移不回填）
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0027升级普通组';
  IF v_perms IS NULL THEN
    RAISE EXCEPTION '0027 升级断言失败：缺少升级夹具「0027升级普通组」';
  END IF;
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0027 升级断言失败：存量权限组被扩权，实际 %', v_perms;
  END IF;
END $$;
