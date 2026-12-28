-- =============================================================================
-- 0033 终态断言（scene_key DEFAULT/回填/具名 CHECK/唯一索引、两缓存表与授权矩阵）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0033_sun_code_scene_and_caches_assert.sql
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

CREATE TEMP TABLE _0033_fixture ON COMMIT DROP AS
WITH u AS (
  INSERT INTO users (openid) VALUES ('0033-assert-user-' || pg_backend_pid())
  ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid
  RETURNING id
),
i AS (
  INSERT INTO identities (user_id, kind, code)
  SELECT u.id, 'salesperson', 'SP0033A' || (pg_backend_pid() % 100000)::text
    FROM u
  ON CONFLICT (user_id, kind) DO UPDATE SET status = 'active'
  RETURNING id
)
SELECT i.id AS identity_id FROM i;

SELECT pg_temp.expect_true(
  (SELECT identity_id > 0 FROM _0033_fixture),
  '0033 夹具身份存在'
);

-- 1) scene_key NOT NULL / DEFAULT / 具名 CHECK / 唯一索引
SELECT pg_temp.expect_true(
  (SELECT is_nullable = 'NO' FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'salesperson_invites' AND column_name = 'scene_key')
  AND EXISTS (SELECT 1 FROM pg_attrdef d
               WHERE d.adrelid = 'salesperson_invites'::regclass
                 AND d.adnum = (SELECT attnum FROM pg_attribute
                                 WHERE attrelid = 'salesperson_invites'::regclass
                                   AND attname = 'scene_key' AND NOT attisdropped)
                 AND pg_get_expr(d.adbin, d.adrelid) LIKE '%gen_random%')
  AND EXISTS (SELECT 1 FROM pg_constraint
               WHERE conrelid = 'salesperson_invites'::regclass
                 AND conname = 'ck_salesperson_invites_scene_key' AND contype = 'c')
  AND EXISTS (SELECT 1 FROM pg_index x JOIN pg_class c ON c.oid = x.indexrelid
               WHERE x.indrelid = 'salesperson_invites'::regclass
                 AND c.relname = 'uq_salesperson_invites_scene_key' AND x.indisunique),
  '0033 scene_key NOT NULL + pg_attrdef 默认表达式 + 具名 CHECK + 唯一索引'
);

-- 既有行全部已回填为合法 22 字符键
SELECT pg_temp.expect_true(
  NOT EXISTS (SELECT 1 FROM salesperson_invites
               WHERE scene_key IS NULL OR scene_key !~ '^[A-Za-z0-9_-]{22}$'),
  '0033 全部存量邀请 scene_key 已回填且为 22 字符 base64url'
);

-- SRE-T1 ①：省略 scene_key 的旧式 INSERT → 00000 且自动生成合法键
INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target)
SELECT '0033-legacy-omit-' || pg_backend_pid(), identity_id, 'home'
  FROM _0033_fixture;
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM salesperson_invites
           WHERE token = '0033-legacy-omit-' || pg_backend_pid()
             AND scene_key ~ '^[A-Za-z0-9_-]{22}$'),
  '0033 省略 scene_key 的旧式 INSERT 00000 且生成 22 字符合法键'
);

-- ② 21 / 23 字符与非法字符 → 23514
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
    SELECT '0033-len21', identity_id, repeat('a', 21) FROM _0033_fixture$$,
  '0033 scene_key 21 字符 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
    SELECT '0033-len23', identity_id, repeat('a', 23) FROM _0033_fixture$$,
  '0033 scene_key 23 字符 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
    SELECT '0033-badchar', identity_id, repeat('a', 21) || '+' FROM _0033_fixture$$,
  '0033 scene_key 含非 base64url 字符 23514'
);

-- ③ 显式 NULL → 23502
SELECT pg_temp.expect_sqlstate(
  '23502',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
    SELECT '0033-null-scene', identity_id, NULL FROM _0033_fixture$$,
  '0033 scene_key 显式 NULL 23502'
);

-- ④ 重复合法 scene_key → 23505；重复 token 仍为 23505
INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
SELECT '0033-dup-scene-1', identity_id, 'ABCDEFGHIJKLMNOPQRSTUV' FROM _0033_fixture;
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, scene_key)
    SELECT '0033-dup-scene-2', identity_id, 'ABCDEFGHIJKLMNOPQRSTUV' FROM _0033_fixture$$,
  '0033 重复 scene_key 23505'
);
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target)
    SELECT '0033-dup-scene-1', identity_id, 'home' FROM _0033_fixture$$,
  '0033 重复 token 仍 23505（T4b 兼容）'
);

-- 2) wx_token_cache（恰 8 列，无明文列）与 wx_sun_code_cache CHECK
SELECT pg_temp.expect_true(
  to_regclass('public.wx_token_cache') IS NOT NULL
  AND to_regclass('public.wx_sun_code_cache') IS NOT NULL
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'wx_token_cache') = 8
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'wx_token_cache'
          AND column_name IN ('app_id', 'secret_fingerprint', 'cipher_text', 'nonce',
                             'key_version', 'expires_at', 'created_at', 'updated_at')) = 8
  AND EXISTS (SELECT 1 FROM pg_indexes
               WHERE schemaname = 'public' AND tablename = 'wx_sun_code_cache'
                 AND indexname = 'ix_wx_sun_code_cache_scene'),
  '0033 wx_token_cache 恰 8 列且 wx_sun_code_cache 索引存在'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wx_token_cache (app_id, secret_fingerprint, cipher_text, nonce, key_version, expires_at)
    VALUES ('wx-bad-cipher', repeat('a', 64), decode('aabb', 'hex'),
            decode('000102030405060708090a0b', 'hex'), 1, now() + interval '1 hour')$$,
  '0033 wx_token_cache cipher_text 过短 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wx_token_cache (app_id, secret_fingerprint, cipher_text, nonce, key_version, expires_at)
    VALUES ('wx-bad-nonce', repeat('a', 64), decode(repeat('ab', 20), 'hex'),
            decode('0001020304', 'hex'), 1, now() + interval '1 hour')$$,
  '0033 wx_token_cache nonce 非 12 字节 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wx_sun_code_cache (cache_key, scene_key_hash, content_type, image_bytes, expires_at)
    VALUES (repeat('a', 64), repeat('b', 64), 'image/gif', decode('aabbcc', 'hex'), now())$$,
  '0033 wx_sun_code_cache 非法 content_type 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wx_sun_code_cache (cache_key, scene_key_hash, content_type, image_bytes, expires_at)
    VALUES (repeat('c', 64), repeat('b', 64), 'image/png', ''::bytea, now())$$,
  '0033 wx_sun_code_cache 空 image_bytes 23514'
);

-- 3) 授权事实（V32-03-B）
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'salesperson_invites', 'SELECT')
  AND has_column_privilege('b2b_ro', 'salesperson_invites', 'scene_key', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'salesperson_invites', 'UPDATE')
  AND NOT has_column_privilege('b2b_ro', 'salesperson_invites', 'scene_key', 'UPDATE')
  AND has_table_privilege('b2b_app', 'salesperson_invites', 'SELECT')
  AND has_table_privilege('b2b_app', 'salesperson_invites', 'INSERT')
  AND has_table_privilege('b2b_app', 'salesperson_invites', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'wx_token_cache', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'wx_token_cache', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'wx_token_cache', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'wx_token_cache', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'wx_sun_code_cache', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'wx_sun_code_cache', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'wx_sun_code_cache', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'wx_sun_code_cache', 'DELETE')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'SELECT')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'INSERT')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'UPDATE')
  AND has_table_privilege('b2b_app', 'wx_token_cache', 'DELETE')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'SELECT')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'INSERT')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'UPDATE')
  AND has_table_privilege('b2b_app', 'wx_sun_code_cache', 'DELETE'),
  '0033 salesperson_invites 与两缓存表角色授权矩阵精确'
);

ROLLBACK;
