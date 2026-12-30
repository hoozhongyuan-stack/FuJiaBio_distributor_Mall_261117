-- =============================================================================
-- 0034 阶段升级断言（仅在升级 job 刚迁移到 0034 后执行）
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text, p_sql text, p_label text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE v_state text;
BEGIN
  BEGIN
    EXECUTE p_sql;
  EXCEPTION WHEN OTHERS THEN
    GET STACKED DIAGNOSTICS v_state = RETURNED_SQLSTATE;
  END;
  v_state := COALESCE(v_state, '00000');
  IF v_state <> p_expected THEN
    RAISE EXCEPTION 'FAIL %: 期望 %, 实际 %', p_label, p_expected, v_state;
  END IF;
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(p_actual boolean, p_label text)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RETURN true;
END $$;

SELECT pg_temp.expect_true(
  (SELECT max(version) = 34 AND count(*) = 34 FROM schema_migrations)
  AND to_regclass('public.wechat_user_bindings') IS NOT NULL
  AND NOT has_table_privilege('b2b_ro', 'wechat_user_bindings', 'SELECT')
  AND has_table_privilege('b2b_app', 'wechat_user_bindings', 'SELECT')
  AND has_table_privilege('b2b_app', 'wechat_user_bindings', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'wechat_user_bindings', 'DELETE')
  AND has_column_privilege('b2b_app', 'wechat_user_bindings', 'last_login_at', 'UPDATE')
  AND has_column_privilege('b2b_app', 'wechat_user_bindings', 'unionid', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_user_bindings', 'openid', 'UPDATE'),
  '0034_upgrade 版本台账 1..34 完整且 wechat_user_bindings 授权精确'
);

ROLLBACK;
