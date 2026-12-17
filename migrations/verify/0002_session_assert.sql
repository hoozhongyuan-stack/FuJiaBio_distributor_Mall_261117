-- =============================================================================
-- 0002 行为断言（PG 18 / 17 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0002_session_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0002 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE 或布尔事实，不匹配错误文案（locale 不同会失效）。
--
-- 覆盖：会话授权版本快照、权限组授权项默认值、登录失败限频表的约束与运行账号权限、
--       幂等键按 actor 隔离（N2：唯一键 (scope,key,actor)、actor 必填、过期列默认值）。
-- 注意：断言在事务内执行，结束整体 ROLLBACK，不留测试数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text,
  p_sql      text,
  p_label    text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  v_state text;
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
  RAISE NOTICE 'PASS % (%)', p_label, v_state;
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(
  p_actual boolean,
  p_label  text
) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RAISE NOTICE 'PASS %', p_label;
END $$;

-- ---------- 种子：账号 / 身份 / 权限组 / 后台凭据 ----------
INSERT INTO users (openid) VALUES ('o_0002');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'staff', 'SP000001' FROM users WHERE openid = 'o_0002';
-- 第二个身份：验证幂等键按 actor 隔离（N2）。
INSERT INTO users (openid) VALUES ('o_0002b');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'staff', 'SP000002' FROM users WHERE openid = 'o_0002b';
INSERT INTO permission_groups (name) VALUES ('断言权限组');
INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
SELECT i.id, 'assert_login', 'placeholder', g.id
FROM identities i CROSS JOIN permission_groups g
WHERE i.code = 'SP000001' AND g.name = '断言权限组';

-- ---------- T1 会话授权版本快照 ----------
INSERT INTO sessions (user_id, token_hash, channel, active_identity_id, expires_at)
SELECT u.id, '\x01'::bytea, 'pc', i.id, now() + interval '1 hour'
FROM users u CROSS JOIN identities i
WHERE u.openid = 'o_0002' AND i.code = 'SP000001';

SELECT pg_temp.expect_true(
  (SELECT auth_version = 1 FROM sessions WHERE token_hash = '\x01'::bytea),
  'T1a_session_auth_version_defaults_to_1'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE sessions SET auth_version = 0 WHERE token_hash = '\x01'::bytea
$sql$, 'T1b_session_auth_version_must_be_positive');

-- ---------- T2 权限组授权项 ----------
SELECT pg_temp.expect_true(
  (SELECT permissions = '{}'::text[] FROM permission_groups WHERE name = '断言权限组'),
  'T2a_permissions_default_to_empty_array'
);

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE permission_groups
     SET permissions = ARRAY['order.view', 'export.execute']
   WHERE name = '断言权限组'
$sql$, 'T2b_permissions_accept_known_codes');

-- ---------- T3 限频计数表 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO rate_limit_counters (subject, action, window_start, hits)
  VALUES ('login:assert_login', 'auth.login', to_timestamp(0), 1)
$sql$, 'T3a_rate_counter_insert');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO rate_limit_counters (subject, action, window_start, hits)
  VALUES ('login:assert_login', 'auth.login', to_timestamp(0), 1)
$sql$, 'T3b_rate_counter_primary_key');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO rate_limit_counters (subject, action, window_start, hits)
  VALUES ('login:assert_login', 'auth.login', to_timestamp(60), 0)
$sql$, 'T3c_rate_counter_hits_must_be_positive');

-- ---------- T4 运行账号权限 ----------
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'rate_limit_counters', 'INSERT'),
  'T4a_b2b_app_can_insert_rate_counters'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'rate_limit_counters', 'SELECT'),
  'T4b_b2b_ro_can_read_rate_counters'
);
SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_app', 'audit_logs', 'UPDATE'),
  'T4c_audit_logs_remains_append_only'
);

-- ---------- T5 幂等键按 actor 隔离（N2） ----------
-- actor 必填：缺列即 23502，不允许匿名幂等行。
SELECT pg_temp.expect_sqlstate('23502', $sql$
  INSERT INTO idempotency_keys (scope, key, request_hash)
  VALUES ('assert.scope', 'k1', 'hash-1')
$sql$, 'T5a_actor_identity_required');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO idempotency_keys (scope, key, actor_identity_id, request_hash)
  SELECT 'assert.scope', 'k1', id, 'hash-1' FROM identities WHERE code = 'SP000001'
$sql$, 'T5b_first_actor_occupies_key');

-- 同 actor 同 key 重复 → 唯一键冲突。
SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO idempotency_keys (scope, key, actor_identity_id, request_hash)
  SELECT 'assert.scope', 'k1', id, 'hash-2' FROM identities WHERE code = 'SP000001'
$sql$, 'T5c_same_actor_duplicate_rejected');

-- 换一个 actor 用同一个 key → 允许，互不影响。
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO idempotency_keys (scope, key, actor_identity_id, request_hash)
  SELECT 'assert.scope', 'k1', id, 'hash-3' FROM identities WHERE code = 'SP000002'
$sql$, 'T5d_other_actor_same_key_allowed');

-- 0001 的 (scope, key) 唯一约束必须已被替换，而不是并存。
SELECT pg_temp.expect_true(
  NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'idempotency_keys_scope_key_key'
  ),
  'T5e_old_scope_key_unique_dropped'
);

SELECT pg_temp.expect_true(
  (SELECT expires_at > now() + interval '6 days'
     FROM idempotency_keys
    WHERE scope = 'assert.scope' AND key = 'k1'
      AND actor_identity_id = (SELECT id FROM identities WHERE code = 'SP000001')),
  'T5f_expires_at_defaults_to_7_days'
);

ROLLBACK;

\echo ALL 0002 ASSERTIONS PASSED
