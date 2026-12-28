-- =============================================================================
-- 0027 未来迁移护栏断言（模拟未来新增迁移 0028 占位升级后，本表状态不变）
--
-- 目的：防止后续迁移（0028 起）意外收窄 materials.kind、改掉 group_id 外键
-- ON DELETE SET NULL、删除索引、扩大/收窄角色权限、回填权限组或改写本表数据。
-- 用法：在 0027 升级断言之后，用占位 0028 迁移升级到 28 后再执行本脚本：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0027_future_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：「0027升级普通组」「0027升级存量素材」
-- 「0027升级分组」「0027升级入组素材」。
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
  v_kind_def text;
  v_fk_def   text;
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 28 THEN
    RAISE EXCEPTION '0027 未来升级断言失败：schema_migrations 应为 28 行（1..28），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28' THEN
    RAISE EXCEPTION '0027 未来升级断言失败：版本应为 1..28，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- 表结构未被后续迁移改动
  IF to_regclass('public.material_groups') IS NULL THEN
    RAISE EXCEPTION '0027 未来升级断言失败：material_groups 表消失';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'material_groups') <> 5
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'materials') <> 7 THEN
    RAISE EXCEPTION '0027 未来升级断言失败：materials / material_groups 列结构被改动';
  END IF;

  -- kind 闭集仍完整包含 image / video / file
  SELECT pg_get_constraintdef(oid) INTO v_kind_def
    FROM pg_constraint
   WHERE conrelid = 'materials'::regclass
     AND conname = 'materials_kind_check';
  IF v_kind_def IS NULL
     OR v_kind_def NOT LIKE '%image%'
     OR v_kind_def NOT LIKE '%video%'
     OR v_kind_def NOT LIKE '%file%' THEN
    RAISE EXCEPTION '0027 未来升级断言失败：materials.kind 闭集被改动：%', COALESCE(v_kind_def, '<空>');
  END IF;

  -- group_id 外键仍为 ON DELETE SET NULL
  SELECT pg_get_constraintdef(oid) INTO v_fk_def
    FROM pg_constraint
   WHERE conrelid = 'materials'::regclass
     AND contype = 'f'
     AND conname = 'materials_group_id_fkey';
  IF v_fk_def IS NULL OR v_fk_def NOT LIKE '%ON DELETE SET NULL%' THEN
    RAISE EXCEPTION '0027 未来升级断言失败：materials.group_id 外键被改动：%', COALESCE(v_fk_def, '<空>');
  END IF;

  -- 分组筛选索引仍在
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'materials'
                    AND indexname = 'ix_materials_group_created'
                    AND indexdef LIKE '%(group_id, created_at DESC)%') THEN
    RAISE EXCEPTION '0027 未来升级断言失败：索引 ix_materials_group_created 被改动或删除';
  END IF;

  -- 角色权限未被扩大或收窄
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
     OR has_table_privilege('b2b_ro', 'materials', 'INSERT')
     OR has_table_privilege('b2b_ro', 'materials', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'materials', 'DELETE')
     OR has_table_privilege('b2b_ro', 'material_groups', 'INSERT')
     OR has_table_privilege('b2b_ro', 'material_groups', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'material_groups', 'DELETE') THEN
    RAISE EXCEPTION '0027 未来升级断言失败：materials / material_groups 角色授权被改动';
  END IF;

  -- 本表数据未被后续迁移改写：存量素材未分组、入组素材仍归属原分组、分组仍在
  IF NOT EXISTS (SELECT 1 FROM materials
                  WHERE name = '0027升级存量素材'
                    AND kind = 'image'
                    AND group_id IS NULL) THEN
    RAISE EXCEPTION '0027 未来升级断言失败：存量素材 kind/group_id 被后续迁移改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM material_groups WHERE name = '0027升级分组') THEN
    RAISE EXCEPTION '0027 未来升级断言失败：夹具分组「0027升级分组」被后续迁移改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM materials m
                   JOIN material_groups g ON g.id = m.group_id
                  WHERE m.name = '0027升级入组素材'
                    AND m.kind = 'video'
                    AND g.name = '0027升级分组') THEN
    RAISE EXCEPTION '0027 未来升级断言失败：入组素材归属被后续迁移改动';
  END IF;

  -- 权限组不被后续迁移自动回填 material.manage
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0027升级普通组';
  IF v_perms IS NULL OR v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0027 未来升级断言失败：存量权限组被扩权，实际 %', COALESCE(v_perms::text, '<空>');
  END IF;
END $$;
