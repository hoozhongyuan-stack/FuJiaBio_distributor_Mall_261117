-- =============================================================================
-- 0030 升级路径断言（0029 库只补应用 0030；唯一索引建立；存量拜访/文件数据
-- 守恒；重复绑定被拒；0029 导出类型/索引仍存在）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0030_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：
--   - 0030：用户 0030_upg_sp / 0030_upg_cu、身份 0030UPGSP / 0030UPGC、
--     客户「0030升级客户」、文件 0030-upg-visit-photo、拜访「0030升级拜访」
--   - 升级前快照表 _0030_upgrade_snapshot(name, value)（customer_visit_checkins）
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
  v_current  text;
  r          record;
BEGIN
  -- 版本表闭集 1..30
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 30 THEN
    RAISE EXCEPTION '0030 升级断言失败：schema_migrations 应为 30 行（1..30），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30' THEN
    RAISE EXCEPTION '0030 升级断言失败：版本应为 1..30，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- A) 0030 唯一部分索引
  IF NOT EXISTS (
    SELECT 1
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'public'
       AND c.relname = 'ux_visit_checkins_photo_file'
       AND i.indisunique
       AND i.indrelid = 'customer_visit_checkins'::regclass
       AND pg_get_indexdef(i.indexrelid) LIKE '%(photo_file_id)%'
       AND pg_get_expr(i.indpred, i.indrelid) = '(photo_file_id IS NOT NULL)'
  ) THEN
    RAISE EXCEPTION '0030 升级断言失败：ux_visit_checkins_photo_file 缺失或定义不符';
  END IF;

  -- B) 表结构与角色授权不变
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'customer_visit_checkins') <> 10
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'customer_visit_checkins'
            AND column_name = 'photo_file_id' AND is_nullable = 'NO') <> 1 THEN
    RAISE EXCEPTION '0030 升级断言失败：customer_visit_checkins 列结构被改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'customer_visit_checkins', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'customer_visit_checkins', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'customer_visit_checkins', 'UPDATE')
     OR NOT has_table_privilege('b2b_ro', 'customer_visit_checkins', 'SELECT')
     OR has_table_privilege('b2b_ro', 'customer_visit_checkins', 'INSERT') THEN
    RAISE EXCEPTION '0030 升级断言失败：customer_visit_checkins 角色授权被改动';
  END IF;

  -- C) 存量夹具保留：唯一照片绑定仍在，未被迁移改写/删除
  IF NOT EXISTS (
    SELECT 1
      FROM customer_visit_checkins v
      JOIN customers c ON c.id = v.customer_id
      JOIN identities i ON i.id = v.salesperson_id
      JOIN files f ON f.id = v.photo_file_id
     WHERE c.company_name = '0030升级客户'
       AND i.code = '0030UPGSP'
       AND f.storage_key = '0030-upg-visit-photo'
       AND v.address_text = '0030升级拜访'
  ) THEN
    RAISE EXCEPTION '0030 升级断言失败：存量拜访/照片夹具在升级后丢失或被改写';
  END IF;

  -- D) 升级前快照守恒（customer_visit_checkins 逐行内容）
  IF to_regclass('public._0030_upgrade_snapshot') IS NULL THEN
    RAISE EXCEPTION '0030 升级断言失败：缺少升级前快照表 _0030_upgrade_snapshot';
  END IF;
  SELECT count(*) INTO v_expected FROM _0030_upgrade_snapshot;
  IF v_expected <> 1 THEN
    RAISE EXCEPTION '0030 升级断言失败：快照表应有 1 行，实际 %', v_expected;
  END IF;
  FOR r IN SELECT name, value FROM _0030_upgrade_snapshot ORDER BY name LOOP
    v_current := NULL;
    IF r.name = 'customer_visit_checkins' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM customer_visit_checkins t;
    ELSE
      RAISE EXCEPTION '0030 升级断言失败：快照表出现未知表 %', r.name;
    END IF;
    IF v_current IS DISTINCT FROM r.value THEN
      RAISE EXCEPTION '0030 升级断言失败：表 % 数据被 0030 改动（升级前 %，升级后 %）',
        r.name, r.value, v_current;
    END IF;
  END LOOP;

  -- E) 0029 导出类型闭集与索引仍存在（0030 未改坏 0029）
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'export_jobs'::regclass
       AND conname = 'export_jobs_export_type_check'
       AND contype = 'c'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND tablename = 'export_jobs'
       AND indexname = 'ix_export_jobs_type_status'
  ) THEN
    RAISE EXCEPTION '0030 升级断言失败：0029 export_jobs 约束/索引被改动';
  END IF;
END $$;
