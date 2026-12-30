-- =============================================================================
-- EVID-03 真角色攻击矩阵（独立会话执行，非终态 verify 文件；允许并必须 SET LOCAL ROLE）
-- 用法（superuser 管理连接）：
--   psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" -f scripts/ci/settings_role_attacks.sql
-- 说明：
--   - 全部夹具与攻击语句均在单个事务内执行，末尾 RESET ROLE + ROLLBACK，重复执行幂等、零残留。
--   - SET LOCAL ROLE 在内层异常捕获子事务之外执行：内层块回滚只回滚 SQL 副作用，不会撤销角色切换。
-- =============================================================================

\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

SET client_min_messages = notice;

BEGIN;
SET LOCAL lock_timeout = '3s';
SET LOCAL statement_timeout = '120s';

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text, p_sql text, p_label text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  v_state    text;
  v_sqlerrm  text := '';
BEGIN
  BEGIN
    EXECUTE p_sql;
  EXCEPTION WHEN OTHERS THEN
    GET STACKED DIAGNOSTICS v_state = RETURNED_SQLSTATE, v_sqlerrm = MESSAGE_TEXT;
  END;
  v_state := COALESCE(v_state, '00000');
  IF v_state <> p_expected THEN
    RAISE EXCEPTION 'FAIL [%] %: 期望 SQLSTATE %，实际 % (%)；SQL=%',
      current_user, p_label, p_expected, v_state, v_sqlerrm, left(p_sql, 240);
  END IF;
  RAISE NOTICE 'OK [%] % -> %', current_user, p_label, v_state;
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(p_actual boolean, p_label text)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL 断言失败（current_user=%）：%', current_user, p_label;
  END IF;
  RETURN true;
END $$;

SELECT pg_temp.expect_true(
  (SELECT rolsuper FROM pg_roles WHERE rolname = session_user),
  'EVID-03 会话 session_user 为 superuser'
);
DO $$
BEGIN
  RAISE NOTICE 'OK EVID-03 会话角色基线 session_user=% current_user=%', session_user, current_user;
END $$;

-- -----------------------------------------------------------------------------
-- a) b2b_ro 攻击矩阵（SET LOCAL ROLE 在内层捕获子事务之外）
-- -----------------------------------------------------------------------------
SET LOCAL ROLE b2b_ro;

DO $$
BEGIN
  IF current_user <> 'b2b_ro' THEN
    RAISE EXCEPTION 'FAIL SET LOCAL ROLE b2b_ro 未生效，current_user=%', current_user;
  END IF;
END $$;

-- app_secrets：基表四权全拒 42501
SELECT pg_temp.expect_sqlstate(
  '42501', 'SELECT * FROM app_secrets',
  'b2b_ro app_secrets SELECT * 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '42501',
  $$INSERT INTO app_secrets(name,cipher_text,nonce,key_version) VALUES ('amap_key', decode('00112233445566778899aabbccdd','hex'), decode('00112233445566778899aabb','hex'), 1)$$,
  'b2b_ro app_secrets INSERT 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '42501', 'UPDATE app_secrets SET key_version=99',
  'b2b_ro app_secrets UPDATE 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '42501', 'DELETE FROM app_secrets',
  'b2b_ro app_secrets DELETE 拒绝'
);

-- app_secrets_meta：三列元数据可读、无密文列、不可写
SELECT pg_temp.expect_sqlstate(
  '00000', 'SELECT name,key_version,updated_at FROM app_secrets_meta',
  'b2b_ro app_secrets_meta 三列 SELECT 成功'
);
SELECT pg_temp.expect_sqlstate(
  '00000', 'SELECT * FROM app_secrets_meta',
  'b2b_ro app_secrets_meta SELECT * 成功'
);
SELECT pg_temp.expect_sqlstate(
  '42703', 'SELECT cipher_text FROM app_secrets_meta',
  'b2b_ro app_secrets_meta 无 cipher_text 列 42703'
);
SELECT pg_temp.expect_sqlstate(
  '42501', $$INSERT INTO app_secrets_meta(name) VALUES ('amap_key')$$,
  'b2b_ro app_secrets_meta INSERT 权限拒绝 42501'
);

-- 5 张新表：b2b_ro SELECT/INSERT/UPDATE/DELETE 全 42501
DO $$
DECLARE
  v_tbl text;
  v_upd text;
  v_cases text[][] := ARRAY[
    ['settings_drafts',       'UPDATE settings_drafts SET payload = payload'],
    ['app_secret_drafts',     'UPDATE app_secret_drafts SET key_version = key_version'],
    ['settings_group_state',  'UPDATE settings_group_state SET draft_revision = draft_revision'],
    ['settings_revisions',    'UPDATE settings_revisions SET change_summary = change_summary'],
    ['wechat_platform_keys',  'UPDATE wechat_platform_keys SET status = status']
  ];
  v_cache_cases constant text[][] := ARRAY[
    ['wx_token_cache',       'UPDATE wx_token_cache SET key_version = key_version'],
    ['wx_sun_code_cache',    'UPDATE wx_sun_code_cache SET hit_count = hit_count'],
    ['wechat_user_bindings', 'UPDATE wechat_user_bindings SET last_login_at = last_login_at']
  ];
  v_row text[];
BEGIN
  FOREACH v_row SLICE 1 IN ARRAY v_cases LOOP
    v_tbl := v_row[1];
    v_upd := v_row[2];
    PERFORM pg_temp.expect_sqlstate('42501', format('SELECT * FROM %I', v_tbl),
      format('b2b_ro %s SELECT * 拒绝', v_tbl));
    PERFORM pg_temp.expect_sqlstate('42501', format('INSERT INTO %I DEFAULT VALUES', v_tbl),
      format('b2b_ro %s INSERT DEFAULT VALUES 拒绝', v_tbl));
    PERFORM pg_temp.expect_sqlstate('42501', v_upd,
      format('b2b_ro %s UPDATE 拒绝', v_tbl));
    PERFORM pg_temp.expect_sqlstate('42501', format('DELETE FROM %I', v_tbl),
      format('b2b_ro %s DELETE 拒绝', v_tbl));
  END LOOP;

  -- 微信缓存表与用户绑定表：b2b_ro SELECT/INSERT/UPDATE/DELETE 全 42501
  FOREACH v_row SLICE 1 IN ARRAY v_cache_cases LOOP
    v_tbl := v_row[1];
    v_upd := v_row[2];
    PERFORM pg_temp.expect_sqlstate('42501', format('SELECT * FROM %I', v_tbl),
      format('b2b_ro %s SELECT 拒绝', v_tbl));
    PERFORM pg_temp.expect_sqlstate('42501', format('INSERT INTO %I DEFAULT VALUES', v_tbl),
      format('b2b_ro %s INSERT 拒绝', v_tbl));
    PERFORM pg_temp.expect_sqlstate('42501', v_upd,
      format('b2b_ro %s UPDATE 拒绝', v_tbl));
    PERFORM pg_temp.expect_sqlstate('42501', format('DELETE FROM %I', v_tbl),
      format('b2b_ro %s DELETE 拒绝', v_tbl));
  END LOOP;
END $$;

-- salesperson_invites：b2b_ro 只读（含 scene_key），写操作全 42501
SELECT pg_temp.expect_sqlstate(
  '00000', 'SELECT * FROM salesperson_invites',
  'b2b_ro salesperson_invites SELECT * 成功'
);
SELECT pg_temp.expect_sqlstate(
  '00000', 'SELECT id, scene_key FROM salesperson_invites LIMIT 1',
  'b2b_ro salesperson_invites SELECT id, scene_key 成功'
);
SELECT pg_temp.expect_sqlstate(
  '42501',
  $$INSERT INTO salesperson_invites(token, salesperson_identity_id, scene_key) VALUES ('role-attack-token', 1, 'ABCDEFGHIJKLMNOPQRSTUV')$$,
  'b2b_ro salesperson_invites INSERT 权限先于 FK 拒绝 42501'
);
SELECT pg_temp.expect_sqlstate(
  '42501', $$UPDATE salesperson_invites SET scene_key='ABCDEFGHIJKLMNOPQRSTUV'$$,
  'b2b_ro salesperson_invites UPDATE scene_key 拒绝 42501'
);
SELECT pg_temp.expect_sqlstate(
  '42501', 'DELETE FROM salesperson_invites',
  'b2b_ro salesperson_invites DELETE 拒绝 42501'
);

RESET ROLE;

DO $$
BEGIN
  IF current_user <> session_user THEN
    RAISE EXCEPTION 'FAIL RESET ROLE 后 current_user(%) <> session_user(%)', current_user, session_user;
  END IF;
  RAISE NOTICE 'OK RESET ROLE 恢复管理角色 current_user=%', current_user;
END $$;

-- -----------------------------------------------------------------------------
-- 事务内测试夹具（仅 superuser 准备，事务末随 ROLLBACK 全部回滚）
-- -----------------------------------------------------------------------------
INSERT INTO users (openid) VALUES ('evid03-role-attack-user') ON CONFLICT (openid) DO NOTHING;
INSERT INTO identities (user_id, kind)
SELECT id, 'customer' FROM users WHERE openid = 'evid03-role-attack-user'
ON CONFLICT (user_id, kind) DO NOTHING;

CREATE TEMP TABLE _evid03_ids ON COMMIT DROP AS
SELECT u.id AS user_id, i.id AS identity_id
FROM users u
JOIN identities i ON i.user_id = u.id AND i.kind = 'customer'
WHERE u.openid = 'evid03-role-attack-user';

DELETE FROM app_secret_drafts
 WHERE ("group", field) IN (('map', 'amap_security_code'), ('miniprogram', 'app_secret'));
DELETE FROM wechat_platform_keys WHERE key_id IN ('test-key', 'test-key-b2b-insert');
DELETE FROM wechat_user_bindings WHERE app_id = 'wx-evid03-attack';
DELETE FROM wx_token_cache WHERE app_id = 'wx-evid03-attack';
DELETE FROM wx_sun_code_cache WHERE cache_key = repeat('d', 64);
DELETE FROM app_secrets WHERE name = 'amap_security_code';
DELETE FROM settings_group_state WHERE "group" = 'sun_code';

INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
VALUES ('amap_key', decode(repeat('ab', 20), 'hex'),
        decode('00112233445566778899aabb', 'hex'), 1)
ON CONFLICT (name) DO UPDATE
  SET cipher_text = EXCLUDED.cipher_text, nonce = EXCLUDED.nonce, key_version = EXCLUDED.key_version;

INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, not_before)
VALUES ('test-key', 'pem-fixture', repeat('a', 64), now());

INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id)
SELECT 'wx-evid03-attack', 'openid-seed', user_id, identity_id FROM _evid03_ids;

CREATE TEMP TABLE _evid03_rev_base ON COMMIT DROP AS
SELECT (GREATEST(COALESCE(max(config_version), 0), COALESCE(max(revision_no), 0)) + 100000)::bigint AS rev_no
FROM settings_revisions;

-- -----------------------------------------------------------------------------
-- b) b2b_app 授权矩阵
-- -----------------------------------------------------------------------------
DO $b2b_app$
DECLARE
  v_user_id     bigint;
  v_identity_id bigint;
  v_rev_no      bigint;
BEGIN
  SELECT user_id, identity_id INTO v_user_id, v_identity_id FROM _evid03_ids;
  SELECT rev_no INTO v_rev_no FROM _evid03_rev_base;

  SET LOCAL ROLE b2b_app;
  IF current_user <> 'b2b_app' THEN
    RAISE EXCEPTION 'FAIL SET LOCAL ROLE b2b_app 未生效，current_user=%', current_user;
  END IF;
  PERFORM pg_temp.expect_true(current_user = 'b2b_app', 'b2b_app 角色切换生效');

  -- app_secrets：SELECT/INSERT/DELETE 成功；列级 UPDATE 白名单
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM app_secrets',
    'b2b_app app_secrets SELECT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$INSERT INTO app_secrets(name, cipher_text, nonce, key_version) VALUES ('amap_security_code', decode(repeat('cd',20),'hex'), decode('00112233445566778899aabb','hex'), 1)$$,
    'b2b_app app_secrets INSERT 成功');
  PERFORM pg_temp.expect_sqlstate('42501',
    $$UPDATE app_secrets SET name='amap_key' WHERE false$$,
    'b2b_app app_secrets name UPDATE WHERE false 42501');
  PERFORM pg_temp.expect_sqlstate('00000',
    'UPDATE app_secrets SET cipher_text=cipher_text, nonce=nonce, key_version=key_version, updated_at=updated_at',
    'b2b_app app_secrets 白名单列 cipher_text/nonce/key_version/updated_at UPDATE 成功');
  PERFORM pg_temp.expect_sqlstate('00000',
    $$DELETE FROM app_secrets WHERE name = 'amap_security_code'$$,
    'b2b_app app_secrets DELETE 成功');

  -- app_secret_drafts：四权具备（对测试行插入、更新、删除）
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM app_secret_drafts',
    'b2b_app app_secret_drafts SELECT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    format($q$INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
             VALUES ('map', 'amap_security_code', decode(repeat('ab',20),'hex'), decode('00112233445566778899aabb','hex'), 1, %s)$q$, v_user_id),
    'b2b_app app_secret_drafts INSERT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$UPDATE app_secret_drafts SET key_version = key_version + 1 WHERE "group" = 'map' AND field = 'amap_security_code'$$,
    'b2b_app app_secret_drafts UPDATE 测试行成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$DELETE FROM app_secret_drafts WHERE "group" = 'map' AND field = 'amap_security_code'$$,
    'b2b_app app_secret_drafts DELETE 测试行成功');

  -- settings_revisions：只增（SELECT/INSERT 成功，UPDATE/DELETE 42501）
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM settings_revisions',
    'b2b_app settings_revisions SELECT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    format($q$INSERT INTO settings_revisions (config_version, "group", revision_no, payload)
             VALUES (%s, 'map', %s, '{"evid03":true}'::jsonb)$q$, v_rev_no, v_rev_no),
    'b2b_app settings_revisions INSERT 成功');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE settings_revisions SET change_summary='x'$$,
    'b2b_app settings_revisions UPDATE 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', 'DELETE FROM settings_revisions',
    'b2b_app settings_revisions DELETE 拒绝 42501');

  -- settings_group_state：SELECT/INSERT/UPDATE 成功，DELETE 42501
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM settings_group_state',
    'b2b_app settings_group_state SELECT 成功');
  PERFORM pg_temp.expect_sqlstate('00000',
    $$INSERT INTO settings_group_state ("group") VALUES ('sun_code')$$,
    'b2b_app settings_group_state INSERT 成功');
  PERFORM pg_temp.expect_sqlstate('00000',
    $$UPDATE settings_group_state SET draft_dirty = true WHERE "group" = 'sun_code'$$,
    'b2b_app settings_group_state UPDATE 成功');
  PERFORM pg_temp.expect_sqlstate('42501', 'DELETE FROM settings_group_state',
    'b2b_app settings_group_state DELETE 拒绝 42501');

  -- wechat_platform_keys：SELECT/INSERT 成功；仅 status/retired_after/emergency_retired 可 UPDATE
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM wechat_platform_keys',
    'b2b_app wechat_platform_keys SELECT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, not_before)
      VALUES ('test-key-b2b-insert', 'pem-b', repeat('b',64), now())$$,
    'b2b_app wechat_platform_keys INSERT 成功');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_platform_keys SET rotated_at=now()$$,
    'b2b_app wechat_platform_keys UPDATE rotated_at 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_platform_keys SET public_key_pem='x'$$,
    'b2b_app wechat_platform_keys UPDATE public_key_pem 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_platform_keys SET not_before=now()$$,
    'b2b_app wechat_platform_keys UPDATE not_before 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_platform_keys SET key_id='other'$$,
    'b2b_app wechat_platform_keys UPDATE key_id 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$UPDATE wechat_platform_keys SET status='retired', retired_after=now(), emergency_retired=true WHERE key_id='test-key'$$,
    'b2b_app wechat_platform_keys 白名单三列 UPDATE 成功');

  -- wechat_user_bindings：INSERT/SELECT/白名单 UPDATE 成功，身份键 UPDATE 与 DELETE 拒绝
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    format($q$INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id)
             VALUES ('wx-evid03-attack', 'openid-inserted', %s, %s)$q$, v_user_id, v_identity_id),
    'b2b_app wechat_user_bindings INSERT 成功');
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM wechat_user_bindings',
    'b2b_app wechat_user_bindings SELECT 成功');
  PERFORM pg_temp.expect_sqlstate('00000',
    $$UPDATE wechat_user_bindings SET last_login_at=now(), unionid='u'$$,
    'b2b_app wechat_user_bindings UPDATE last_login_at/unionid 成功');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_user_bindings SET openid='evil'$$,
    'b2b_app wechat_user_bindings UPDATE openid 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_user_bindings SET app_id='wxevil'$$,
    'b2b_app wechat_user_bindings UPDATE app_id 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', $$UPDATE wechat_user_bindings SET user_id=999999$$,
    'b2b_app wechat_user_bindings UPDATE user_id 拒绝 42501');
  PERFORM pg_temp.expect_sqlstate('42501', 'DELETE FROM wechat_user_bindings',
    'b2b_app wechat_user_bindings DELETE 拒绝 42501');

  -- wx_token_cache、wx_sun_code_cache：四权全具备
  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM wx_token_cache',
    'b2b_app wx_token_cache SELECT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$INSERT INTO wx_token_cache (app_id, secret_fingerprint, cipher_text, nonce, key_version, expires_at)
      VALUES ('wx-evid03-attack', repeat('c',64), decode(repeat('ab',20),'hex'), decode('00112233445566778899aabb','hex'), 1, now() + interval '1 hour')$$,
    'b2b_app wx_token_cache INSERT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$UPDATE wx_token_cache SET key_version = key_version + 1 WHERE app_id = 'wx-evid03-attack'$$,
    'b2b_app wx_token_cache UPDATE 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000', $$DELETE FROM wx_token_cache WHERE app_id = 'wx-evid03-attack'$$,
    'b2b_app wx_token_cache DELETE 成功');

  PERFORM pg_temp.expect_sqlstate('00000', 'SELECT * FROM wx_sun_code_cache',
    'b2b_app wx_sun_code_cache SELECT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$INSERT INTO wx_sun_code_cache (cache_key, scene_key_hash, content_type, image_bytes, expires_at)
      VALUES (repeat('d',64), repeat('e',64), 'image/png', decode('00112233','hex'), now() + interval '1 day')$$,
    'b2b_app wx_sun_code_cache INSERT 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000',
    $$UPDATE wx_sun_code_cache SET hit_count = hit_count + 1 WHERE cache_key = repeat('d',64)$$,
    'b2b_app wx_sun_code_cache UPDATE 成功');
  PERFORM pg_temp.expect_sqlstate(
    '00000', $$DELETE FROM wx_sun_code_cache WHERE cache_key = repeat('d',64)$$,
    'b2b_app wx_sun_code_cache DELETE 成功');

  RESET ROLE;
  IF current_user <> session_user THEN
    RAISE EXCEPTION 'FAIL b2b_app 测试后 RESET ROLE 未恢复 current_user=%', current_user;
  END IF;
END $b2b_app$;

-- 以 superuser 核对关键正向副作用确实发生（而非空跑）
DO $$
DECLARE v_rev_no bigint;
BEGIN
  SELECT rev_no INTO v_rev_no FROM _evid03_rev_base;
  PERFORM pg_temp.expect_true(
    NOT EXISTS (SELECT 1 FROM app_secrets WHERE name = 'amap_security_code'),
    '副作用核对：b2b_app 插入的 app_secrets 行已被其 DELETE 删除');
  PERFORM pg_temp.expect_true(
    EXISTS (SELECT 1 FROM app_secrets WHERE name = 'amap_key'),
    '副作用核对：b2b_app 非 WHERE false 白名单 UPDATE 未误删既有行');
  PERFORM pg_temp.expect_true(
    NOT EXISTS (SELECT 1 FROM app_secret_drafts WHERE "group"='map' AND field='amap_security_code'),
    '副作用核对：b2b_app 对 app_secret_drafts 测试行 UPDATE 后已 DELETE');
  PERFORM pg_temp.expect_true(
    EXISTS (SELECT 1 FROM settings_revisions WHERE config_version=v_rev_no AND "group"='map' AND revision_no=v_rev_no),
    '副作用核对：b2b_app 插入的 settings_revisions 行因 UPDATE/DELETE 被拒仍在');
  PERFORM pg_temp.expect_true(
    (SELECT count(*) FROM settings_group_state) = 4
    AND (SELECT draft_dirty FROM settings_group_state WHERE "group"='sun_code') = true,
    '副作用核对：b2b_app 补插 sun_code 状态行并更新 draft_dirty，DELETE 被拒');
  PERFORM pg_temp.expect_true(
    EXISTS (SELECT 1 FROM wechat_platform_keys WHERE key_id='test-key' AND status='retired' AND emergency_retired=true)
    AND EXISTS (SELECT 1 FROM wechat_platform_keys WHERE key_id='test-key-b2b-insert'),
    '副作用核对：b2b_app 插入新公钥且仅白名单列退役 test-key 生效');
  PERFORM pg_temp.expect_true(
    (SELECT count(*) FROM wechat_user_bindings WHERE app_id='wx-evid03-attack') = 2
    AND NOT EXISTS (SELECT 1 FROM wechat_user_bindings WHERE openid='evil')
    AND (SELECT count(*) FROM wechat_user_bindings WHERE app_id='wx-evid03-attack' AND unionid='u') = 2,
    '副作用核对：b2b_app 绑定表新行已插入、白名单列已更新、openid/DELETE 未生效');
  PERFORM pg_temp.expect_true(
    NOT EXISTS (SELECT 1 FROM wx_token_cache WHERE app_id='wx-evid03-attack')
    AND NOT EXISTS (SELECT 1 FROM wx_sun_code_cache WHERE cache_key=repeat('d',64)),
    '副作用核对：b2b_app 两张缓存表 INSERT/UPDATE/DELETE 均已执行并删净测试行');
  RAISE NOTICE 'OK 全部 b2b_app 正向副作用与负向拒绝落库结果核对通过（current_user=%）', current_user;
END $$;

RESET ROLE;
ROLLBACK;
