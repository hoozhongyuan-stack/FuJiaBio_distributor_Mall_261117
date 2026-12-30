-- =============================================================================
-- 0031 终态断言（R2.1.4 第 1～3 项持久结构/约束/ACL 不变量）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0031_settings_credentials_closure_assert.sql
-- 说明：不含「无组持码」可变权限状态（在 0031_upgrade_assert.sql），不含 SET ROLE（独立会话执行）。
-- 判定：看退出码；全程事务内，最后 ROLLBACK，可重复执行。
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

-- 1) app_secrets_name_check 恰为 6 名闭集（按约束定义提取字符串字面量排序后精确比对）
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
    RAISE EXCEPTION 'FAIL 0031: app_secrets_name_check 应恰有 1 行约束定义，实际 %', v_cnt;
  END IF;
  SELECT array_agg(s.literal ORDER BY s.literal)
    INTO v_names
    FROM (SELECT (m)[1] AS literal
            FROM regexp_matches(v_def, $re$'([^']+)'$re$, 'g') AS m) AS s;
  IF v_names IS DISTINCT FROM v_expected THEN
    RAISE EXCEPTION 'FAIL 0031: app_secrets_name_check 闭集不符：期望 %，实际 %', v_expected, v_names;
  END IF;
END $$;

SELECT pg_temp.expect_true(
  (SELECT is_nullable = 'YES' FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secrets' AND column_name = 'updated_by')
  AND (SELECT confdeltype = 'n' FROM pg_constraint
        WHERE conrelid = 'app_secrets'::regclass AND confrelid = 'users'::regclass AND contype = 'f'),
  '0031 app_secrets.updated_by 保持可空且 ON DELETE SET NULL'
);

-- 2) b2b_ro 基表零特权、元数据视图可读且仅三列
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'app_secrets', 'SELECT') = false
  AND has_table_privilege('b2b_ro', 'app_secrets', 'INSERT') = false
  AND has_table_privilege('b2b_ro', 'app_secrets', 'UPDATE') = false
  AND has_table_privilege('b2b_ro', 'app_secrets', 'DELETE') = false,
  '0031 b2b_ro 对 app_secrets 基表 SELECT/INSERT/UPDATE/DELETE 全 false'
);

SELECT pg_temp.expect_true(
  to_regclass('public.app_secrets_meta') IS NOT NULL
  AND has_table_privilege('b2b_ro', 'app_secrets_meta', 'SELECT') = true
  AND has_table_privilege('b2b_ro', 'app_secrets_meta', 'INSERT') = false
  AND has_table_privilege('b2b_ro', 'app_secrets_meta', 'UPDATE') = false
  AND has_table_privilege('b2b_ro', 'app_secrets_meta', 'DELETE') = false
  AND has_table_privilege('b2b_app', 'app_secrets_meta', 'SELECT') = true
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'app_secrets_meta') = 3
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'app_secrets_meta'
          AND column_name IN ('name', 'key_version', 'updated_at')) = 3
  AND COALESCE((SELECT array_to_string(c.reloptions, ',') FROM pg_class c
                 WHERE c.oid = 'public.app_secrets_meta'::regclass), '') NOT LIKE '%security_invoker=true%',
  '0031 app_secrets_meta 视图存在、仅三列、security_invoker=false 且 b2b_ro/b2b_app 可读'
);

-- 3) b2b_app 基表精确权限（SELECT/INSERT/DELETE + 列级 UPDATE 白名单）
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
  '0031 b2b_app 对 app_secrets 权限矩阵精确'
);

ROLLBACK;
