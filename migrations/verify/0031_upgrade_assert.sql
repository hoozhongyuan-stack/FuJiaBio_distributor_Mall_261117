-- =============================================================================
-- 0031 阶段升级断言（仅在升级 job 刚迁移到 0031、尚未授权时执行）
-- 包含：终态第 1～3 项对象/约束/ACL 不变量 + 初始无组持 settings.credentials.manage 检查。
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0031_upgrade_assert.sql
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(p_actual boolean, p_label text)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RETURN true;
END $$;

DO $$
DECLARE
  v_cnt      integer;
  v_def      text;
  v_names    text[];
  v_expected text[] := ARRAY[
    'amap_key', 'amap_security_code', 'miniprogram_app_secret',
    'wechatpay_api_v3_key', 'wechatpay_api_v3_key_previous',
    'wechatpay_mch_private_key'
  ];
BEGIN
  SELECT count(*), max(pg_get_constraintdef(oid))
    INTO v_cnt, v_def
    FROM pg_constraint
   WHERE conrelid = 'app_secrets'::regclass
     AND conname = 'app_secrets_name_check'
     AND contype = 'c';
  IF v_cnt <> 1 THEN
    RAISE EXCEPTION 'FAIL 0031_upgrade: app_secrets_name_check 应恰有 1 行，实际 %', v_cnt;
  END IF;
  SELECT array_agg(s.literal ORDER BY s.literal)
    INTO v_names
    FROM (SELECT (m)[1] AS literal
            FROM regexp_matches(v_def, $re$'([^']+)'$re$, 'g') AS m) AS s;
  IF v_names IS DISTINCT FROM v_expected THEN
    RAISE EXCEPTION 'FAIL 0031_upgrade: 6 名闭集不符：期望 %，实际 %', v_expected, v_names;
  END IF;
END $$;

SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'app_secrets', 'SELECT') = false
  AND has_table_privilege('b2b_ro', 'app_secrets', 'INSERT') = false
  AND has_table_privilege('b2b_ro', 'app_secrets', 'UPDATE') = false
  AND has_table_privilege('b2b_ro', 'app_secrets', 'DELETE') = false
  AND has_table_privilege('b2b_ro', 'app_secrets_meta', 'SELECT') = true
  AND has_table_privilege('b2b_app', 'app_secrets_meta', 'SELECT') = true
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'app_secrets_meta') = 3
  AND to_regclass('public.app_secrets_meta') IS NOT NULL,
  '0031_upgrade b2b_ro 基表无特权、视图三列可读'
);

SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'app_secrets', 'SELECT') = true
  AND has_table_privilege('b2b_app', 'app_secrets', 'INSERT') = true
  AND has_table_privilege('b2b_app', 'app_secrets', 'DELETE') = true
  AND has_table_privilege('b2b_app', 'app_secrets', 'UPDATE') = false
  AND has_column_privilege('b2b_app', 'app_secrets', 'cipher_text', 'UPDATE') = true
  AND has_column_privilege('b2b_app', 'app_secrets', 'nonce', 'UPDATE') = true
  AND has_column_privilege('b2b_app', 'app_secrets', 'key_version', 'UPDATE') = true
  AND has_column_privilege('b2b_app', 'app_secrets', 'updated_by', 'UPDATE') = true
  AND has_column_privilege('b2b_app', 'app_secrets', 'updated_at', 'UPDATE') = true
  AND has_column_privilege('b2b_app', 'app_secrets', 'name', 'UPDATE') = false,
  '0031_upgrade b2b_app 权限矩阵精确'
);

SELECT pg_temp.expect_true(
  (SELECT max(version) = 31 AND count(*) = 31 FROM schema_migrations)
  AND NOT EXISTS (
    SELECT 1 FROM permission_groups
     WHERE 'settings.credentials.manage' = ANY(permissions)
  ),
  '0031_upgrade 初始无组持 settings.credentials.manage 且版本台账恰为 1..31'
);

ROLLBACK;
