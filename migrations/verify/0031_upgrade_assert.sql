-- =============================================================================
-- 0031 升级路径断言（0030 库只补应用 0031；新列与唯一索引建立；版本表闭集 1..31；
-- 0030 的拜访照片唯一索引仍存在）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0031_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：升级前快照表 _0031_upgrade_snapshot(name, value)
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
  -- 版本表闭集 1..31
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 31 THEN
    RAISE EXCEPTION '0031 升级断言失败：schema_migrations 应为 31 行（1..31），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31' THEN
    RAISE EXCEPTION '0031 升级断言失败：版本应为 1..31，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- A) 0031 新列与部分唯一索引
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'transfer_requests'
       AND column_name = 'proof_file_id' AND is_nullable = 'YES'
  ) THEN
    RAISE EXCEPTION '0031 升级断言失败：transfer_requests.proof_file_id 缺失或不可空';
  END IF;
  IF NOT EXISTS (
    SELECT 1
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'public'
       AND c.relname = 'ux_transfer_request_proof_file'
       AND i.indisunique
       AND i.indrelid = 'transfer_requests'::regclass
       AND pg_get_indexdef(i.indexrelid) LIKE '%(proof_file_id)%'
       AND pg_get_expr(i.indpred, i.indrelid) = '(proof_file_id IS NOT NULL)'
  ) THEN
    RAISE EXCEPTION '0031 升级断言失败：ux_transfer_request_proof_file 缺失或定义不符';
  END IF;

  -- B) 0030 拜访照片唯一索引未被 0031 改坏
  IF NOT EXISTS (
    SELECT 1
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
     WHERE c.relname = 'ux_visit_checkins_photo_file' AND i.indisunique
  ) THEN
    RAISE EXCEPTION '0031 升级断言失败：0030 ux_visit_checkins_photo_file 被改动';
  END IF;

  -- C) 存量转单申请数据守恒（升级前快照）
  IF to_regclass('public._0031_upgrade_snapshot') IS NULL THEN
    RAISE EXCEPTION '0031 升级断言失败：缺少升级前快照表 _0031_upgrade_snapshot';
  END IF;
  SELECT count(*) INTO v_expected FROM _0031_upgrade_snapshot;
  IF v_expected <> 1 THEN
    RAISE EXCEPTION '0031 升级断言失败：快照表应有 1 行，实际 %', v_expected;
  END IF;
  FOR r IN SELECT name, value FROM _0031_upgrade_snapshot ORDER BY name LOOP
    v_current := NULL;
    IF r.name = 'transfer_requests' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM transfer_requests t;
    ELSE
      RAISE EXCEPTION '0031 升级断言失败：快照表出现未知表 %', r.name;
    END IF;
    IF v_current IS DISTINCT FROM r.value THEN
      RAISE EXCEPTION '0031 升级断言失败：表 % 数据被 0031 改动（升级前 %，升级后 %）',
        r.name, r.value, v_current;
    END IF;
  END LOOP;
END $$;
