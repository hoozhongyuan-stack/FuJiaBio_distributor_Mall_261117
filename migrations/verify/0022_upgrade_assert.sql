-- =============================================================================
-- 0022 升级路径断言（0021 库只补应用 0022：notices 表 + 授权 + delivery_tasks.courier_fee_cent，不改历史表）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0022_upgrade_assert.sql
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
  IF v_count <> 22 THEN
    RAISE EXCEPTION '0022 升级断言失败：schema_migrations 应为 22 行（1..22），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22' THEN
    RAISE EXCEPTION '0022 升级断言失败：版本应为 1..22，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  IF to_regclass('public.notices') IS NULL THEN
    RAISE EXCEPTION '0022 升级断言失败：缺少 notices 表';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'notices'
         AND column_name IN ('id','title','image_file_id','link_type','link_ref',
                             'sort_no','status','start_at','end_at',
                             'created_by','created_at','updated_at')) <> 12 THEN
    RAISE EXCEPTION '0022 升级断言失败：notices 列不齐';
  END IF;
  IF (SELECT count(*) FROM pg_constraint
       WHERE conrelid = 'notices'::regclass AND contype = 'c') < 5 THEN
    RAISE EXCEPTION '0022 升级断言失败：notices CHECK 约束缺失';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'notices', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'notices', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'notices', 'UPDATE')
     OR has_table_privilege('b2b_app', 'notices', 'DELETE')
     OR NOT has_table_privilege('b2b_login', 'notices', 'SELECT')
     OR NOT has_table_privilege('b2b_login', 'notices', 'INSERT')
     OR NOT has_table_privilege('b2b_login', 'notices', 'UPDATE')
     OR has_table_privilege('b2b_login', 'notices', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'notices', 'SELECT')
     OR has_table_privilege('b2b_ro', 'notices', 'INSERT')
     OR NOT has_sequence_privilege('b2b_app', 'notices_id_seq', 'USAGE') THEN
    RAISE EXCEPTION '0022 升级断言失败：notices 角色授权不齐或过宽';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                  WHERE table_schema = 'public' AND table_name = 'delivery_tasks'
                    AND column_name = 'courier_fee_cent' AND is_nullable = 'YES') THEN
    RAISE EXCEPTION '0022 升级断言失败：缺少可空 delivery_tasks.courier_fee_cent';
  END IF;
  -- 历史装修表保持原状（不新增/删除）
  IF (SELECT count(*) FROM information_schema.tables
       WHERE table_schema = 'public'
         AND table_name IN ('banners','nav_items','popup_ads','pages','page_versions','page_components','materials')) <> 7 THEN
    RAISE EXCEPTION '0022 升级断言失败：0018 装修 7 表被改动';
  END IF;
END $$;
