-- =============================================================================
-- 0033 阶段升级断言（仅在升级 job 刚迁移到 0033 后执行）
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
  (SELECT max(version) = 33 AND count(*) = 33 FROM schema_migrations)
  AND NOT EXISTS (SELECT 1 FROM salesperson_invites WHERE scene_key !~ '^[A-Za-z0-9_-]{22}$')
  AND to_regclass('public.wx_token_cache') IS NOT NULL
  AND to_regclass('public.wx_sun_code_cache') IS NOT NULL
  AND EXISTS (SELECT 1 FROM pg_constraint
               WHERE conname = 'ck_salesperson_invites_scene_key' AND contype = 'c')
  AND EXISTS (SELECT 1 FROM pg_indexes
               WHERE tablename = 'salesperson_invites' AND indexname = 'uq_salesperson_invites_scene_key'),
  '0033_upgrade 版本 1..33、存量 scene_key 回填合法、约束索引与缓存表存在'
);

-- 0033 后升级库仍接受省略 scene_key 的旧式 INSERT（列 DEFAULT 生效）
CREATE TEMP TABLE _0033_upg_id ON COMMIT DROP AS
WITH u AS (
  INSERT INTO users (openid) VALUES ('0033-upg-user-' || pg_backend_pid())
  ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid
  RETURNING id
),
i AS (
  INSERT INTO identities (user_id, kind, code)
  SELECT u.id, 'salesperson', 'SP0033U' || (pg_backend_pid() % 100000)::text FROM u
  ON CONFLICT (user_id, kind) DO UPDATE SET status = 'active'
  RETURNING id
)
SELECT i.id AS identity_id FROM i;

INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target)
SELECT '0033-upg-legacy-' || pg_backend_pid(), identity_id, 'home' FROM _0033_upg_id;
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM salesperson_invites
           WHERE token = '0033-upg-legacy-' || pg_backend_pid()
             AND scene_key ~ '^[A-Za-z0-9_-]{22}$'),
  '0033_upgrade 升级后省略 scene_key 的 INSERT 成功且生成合法键'
);

SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
    SELECT '0033-upg-len21', identity_id, repeat('a', 21) FROM _0033_upg_id$$,
  '0033_upgrade scene_key 21 字符 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wx_sun_code_cache (cache_key, scene_key_hash, content_type, image_bytes, expires_at)
    VALUES (repeat('a', 64), repeat('b', 64), 'image/webp', decode('aabbcc', 'hex'), now())$$,
  '0033_upgrade wx_sun_code_cache content_type 闭集 23514'
);

SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_ro', 'wx_token_cache', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'wx_sun_code_cache', 'SELECT')
  AND has_table_privilege('b2b_ro', 'salesperson_invites', 'SELECT')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'SELECT')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'INSERT')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'UPDATE')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'DELETE')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'SELECT')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'INSERT')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'UPDATE')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'DELETE'),
  '0033_upgrade b2b_ro / b2b_app 授权矩阵精确'
);

ROLLBACK;
