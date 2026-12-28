-- =============================================================================
-- 0032 阶段升级断言（仅在升级 job 刚迁移到 0032 后执行）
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
  (SELECT max(version) = 32 AND count(*) = 32 FROM schema_migrations)
  AND to_regclass('public.settings_drafts') IS NOT NULL
  AND to_regclass('public.app_secret_drafts') IS NOT NULL
  AND to_regclass('public.settings_group_state') IS NOT NULL
  AND to_regclass('public.settings_revisions') IS NOT NULL
  AND to_regclass('public.wechat_platform_keys') IS NOT NULL
  AND (SELECT count(*) FROM settings_drafts) = 4
  AND (SELECT count(*) FROM settings_group_state) = 4
  AND NOT EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'public' AND table_name = 'wechat_platform_keys'
                     AND column_name = 'serial'),
  '0032_upgrade 版本台账 1..32、五张新表与四组种子行存在、无 serial 列'
);

SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET payment_source_mode = 'bad' WHERE id = 1$$,
  '0032_upgrade 非法 payment_source_mode 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
    VALUES ('sun_code', 'app_secret', decode(repeat('ab', 20), 'hex'),
            decode('000102030405060708090a0b', 'hex'), 1, 1)$$,
  '0032_upgrade app_secret_drafts 第 6 组合 23514'
);

SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_ro', 'settings_drafts', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'app_secret_drafts', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'settings_group_state', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'settings_revisions', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'wechat_platform_keys', 'SELECT')
  AND has_table_privilege('b2b_app', 'settings_revisions', 'SELECT')
  AND has_table_privilege('b2b_app', 'settings_revisions', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'settings_revisions', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'settings_revisions', 'DELETE')
  AND NOT has_table_privilege('b2b_app', 'settings_group_state', 'DELETE')
  AND has_column_privilege('b2b_app', 'wechat_platform_keys', 'status', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_platform_keys', 'rotated_at', 'UPDATE'),
  '0032_upgrade b2b_ro / b2b_app 授权矩阵精确'
);

ROLLBACK;
