-- =============================================================================
-- 0034 终态断言（wechat_user_bindings 结构、唯一键、CHECK 与授权矩阵）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0034_wechat_user_bindings_assert.sql
-- 判定：看退出码；全程事务内，最后 ROLLBACK。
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

INSERT INTO users (openid) VALUES ('0034-assert-user') ON CONFLICT (openid) DO NOTHING;
INSERT INTO identities (user_id, kind)
SELECT id, 'customer' FROM users WHERE openid = '0034-assert-user'
ON CONFLICT (user_id, kind) DO NOTHING;
CREATE TEMP TABLE _0034_fixture ON COMMIT DROP AS
SELECT u.id AS user_id, i.id AS identity_id
  FROM users u JOIN identities i ON i.user_id = u.id AND i.kind = 'customer'
 WHERE u.openid = '0034-assert-user';

SELECT pg_temp.expect_true(
  to_regclass('public.wechat_user_bindings') IS NOT NULL
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'wechat_user_bindings') = 8
  AND EXISTS (SELECT 1 FROM pg_indexes
               WHERE schemaname = 'public' AND tablename = 'wechat_user_bindings'
                 AND indexname = 'ix_wechat_bindings_user')
  AND (SELECT count(*) FROM pg_constraint
        WHERE conrelid = 'wechat_user_bindings'::regclass AND contype = 'u') >= 1,
  '0034 wechat_user_bindings 存在、恰 8 列、user 索引与唯一约束存在'
);

INSERT INTO wechat_user_bindings (app_id, openid, unionid, user_id, identity_id)
SELECT 'wx-assert-appid', 'openid-assert-1', 'union-1', user_id, identity_id
  FROM _0034_fixture;
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM wechat_user_bindings WHERE app_id = 'wx-assert-appid' AND openid = 'openid-assert-1'),
  '0034 合法绑定行可写入'
);

SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id)
    SELECT 'wx-assert-appid', 'openid-assert-1', user_id, identity_id FROM _0034_fixture$$,
  '0034 重复 (app_id, openid) 23505'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id)
    SELECT '', 'openid-x', user_id, identity_id FROM _0034_fixture$$,
  '0034 空 app_id 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id)
    SELECT 'wx-assert-appid', '', user_id, identity_id FROM _0034_fixture$$,
  '0034 空 openid 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23502',
  $$INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id)
    SELECT 'wx-assert-appid-2', 'openid-x', NULL, identity_id FROM _0034_fixture$$,
  '0034 user_id 为 NULL 23502'
);

-- 白名单列 UPDATE 可写（属主/DBA 或具列权限角色）
UPDATE wechat_user_bindings
   SET last_login_at = now(), unionid = 'union-updated'
 WHERE app_id = 'wx-assert-appid' AND openid = 'openid-assert-1';
SELECT pg_temp.expect_true(
  (SELECT unionid = 'union-updated' FROM wechat_user_bindings
    WHERE app_id = 'wx-assert-appid' AND openid = 'openid-assert-1'),
  '0034 last_login_at / unionid 可更新'
);

SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_ro', 'wechat_user_bindings', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'wechat_user_bindings', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'wechat_user_bindings', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'wechat_user_bindings', 'DELETE')
  AND has_table_privilege('b2b_app', 'wechat_user_bindings', 'SELECT')
  AND has_table_privilege('b2b_app', 'wechat_user_bindings', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'wechat_user_bindings', 'DELETE')
  AND NOT has_table_privilege('b2b_app', 'wechat_user_bindings', 'UPDATE')
  AND has_column_privilege('b2b_app', 'wechat_user_bindings', 'last_login_at', 'UPDATE')
  AND has_column_privilege('b2b_app', 'wechat_user_bindings', 'unionid', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_user_bindings', 'openid', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_user_bindings', 'app_id', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_user_bindings', 'user_id', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_user_bindings', 'identity_id', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_user_bindings', 'created_at', 'UPDATE'),
  '0034 b2b_ro 零特权、b2b_app 仅 SELECT/INSERT 与 (last_login_at,unionid) UPDATE'
);

ROLLBACK;
