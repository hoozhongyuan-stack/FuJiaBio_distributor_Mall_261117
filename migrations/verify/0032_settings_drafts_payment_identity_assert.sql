-- =============================================================================
-- 0032 终态断言（草稿/组状态/只增修订/平台公钥/支付列与身份锁定形状/授权矩阵）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0032_settings_drafts_payment_identity_assert.sql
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

-- 夹具用户（事务末回滚）
INSERT INTO users (openid) VALUES ('0032-assert-user') ON CONFLICT (openid) DO NOTHING;
CREATE TEMP TABLE _0032_fixture_user ON COMMIT DROP AS
SELECT id AS user_id FROM users WHERE openid = '0032-assert-user';
SELECT pg_temp.expect_true(
  (SELECT user_id IS NOT NULL FROM _0032_fixture_user),
  '0032 夹具 user_id 存在'
);

-- 1) shop_settings 新列存在与默认值
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'shop_settings'
      AND column_name IN ('version', 'payment_source_mode', 'wechat_pay_app_id',
                         'wechat_mch_serial_no', 'refund_notify_url', 'payment_identity_locked',
                         'locked_mch_id', 'locked_effective_appid', 'locked_config_version',
                         'locked_at', 'locked_by', 'apiv3_previous_expires_at')) = 12,
  '0032 shop_settings 12 个新列齐全'
);
SELECT pg_temp.expect_true(
  (SELECT version >= 1 AND payment_source_mode IN ('env','db') AND locked_mch_id IS NOT NULL
          AND locked_effective_appid IS NOT NULL
     FROM shop_settings WHERE id = 1),
  '0032 shop_settings 单行默认值/当前值形态合法'
);

SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET payment_source_mode = 'bogus' WHERE id = 1$$,
  '0032 非法 payment_source_mode 被 23514 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET version = 0 WHERE id = 1$$,
  '0032 version < 1 被 23514 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET payment_identity_locked = true, locked_mch_id = '', locked_effective_appid = '' WHERE id = 1$$,
  '0032 锁定形状缺失字段被 ck_payment_identity_lock_shape 拒绝'
);

-- 2) settings_drafts / settings_group_state 指针唯一真源与种子行
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'settings_drafts') = 6
  AND NOT EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'public' AND table_name = 'settings_drafts'
                     AND column_name IN ('draft_revision', 'draft_dirty'))
  AND (SELECT count(*) FROM settings_drafts) = 4
  AND (SELECT count(*) FROM settings_group_state
        WHERE "group" IN ('payment','miniprogram','sun_code','map')
          AND draft_revision >= 1 AND active_revision >= 0) = 4
  AND (SELECT count(*) FROM settings_group_state) = 4,
  '0032 settings_drafts 无 draft_revision/draft_dirty 列且四组常驻种子行存在'
);

-- 3) app_secret_drafts 5 组合闭集与约束
INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
SELECT v."group", v.field, decode(repeat('ab', 20), 'hex'),
       decode('000102030405060708090a0b', 'hex'), 1,
       (SELECT user_id FROM _0032_fixture_user)
  FROM (VALUES
    ('payment', 'api_v3_key'),
    ('payment', 'mch_private_key'),
    ('miniprogram', 'app_secret'),
    ('map', 'amap_key'),
    ('map', 'amap_security_code')
  ) AS v("group", field);

SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
    SELECT 'sun_code', 'app_secret', decode(repeat('ab', 20), 'hex'),
           decode('000102030405060708090a0b', 'hex'), 1, id FROM users LIMIT 1$$,
  '0032 app_secret_drafts (sun_code, app_secret) 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
    SELECT 'payment', 'previous', decode(repeat('ab', 20), 'hex'),
           decode('000102030405060708090a0b', 'hex'), 1, id FROM users LIMIT 1$$,
  '0032 app_secret_drafts (payment, previous) 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
    SELECT 'map', 'amap_key', decode(repeat('ab', 8), 'hex'),
           decode('000102030405060708090a0b', 'hex'), 1, id FROM users LIMIT 1$$,
  '0032 app_secret_drafts cipher_text 过短 23514'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secret_drafts ("group", field, cipher_text, nonce, key_version, updated_by)
    SELECT 'map', 'amap_key', decode(repeat('ab', 20), 'hex'),
           decode('00010203040506070809', 'hex'), 1, id FROM users LIMIT 1$$,
  '0032 app_secret_drafts nonce 非 12 字节 23514'
);
SELECT pg_temp.expect_true(
  (SELECT is_nullable = 'NO' FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secret_drafts' AND column_name = 'updated_by')
  AND (SELECT confdeltype = 'a' FROM pg_constraint
        WHERE conrelid = 'app_secret_drafts'::regclass AND confrelid = 'users'::regclass
          AND contype = 'f'),
  '0032 app_secret_drafts.updated_by NOT NULL 且无 ON DELETE SET NULL'
);

-- 4) wechat_platform_keys 哨兵、无 serial、窗口 CHECK
SELECT pg_temp.expect_true(
  NOT EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'public' AND table_name = 'wechat_platform_keys'
                 AND column_name = 'serial')
  AND (SELECT column_default IS NOT NULL
             AND column_default NOT ILIKE '%infinity%'
         FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'wechat_platform_keys'
          AND column_name = 'retired_after'),
  '0032 wechat_platform_keys 无 serial 列且 retired_after 默认非 infinity 有限值'
);
SELECT pg_temp.expect_sqlstate(
  '23502',
  $$INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, not_before, retired_after)
    VALUES ('null-retired-after', 'pem', repeat('a', 64), now(), NULL)$$,
  '0032 wechat_platform_keys.retired_after 显式 NULL 被 23502 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, not_before, retired_after)
    VALUES ('bad-window', 'pem', repeat('a', 64), now(), now() - interval '1 hour')$$,
  '0032 active 公钥 retired_after < not_before 被 23514 拒绝'
);
INSERT INTO wechat_platform_keys
  (key_id, public_key_pem, fingerprint, status, not_before, retired_after, emergency_retired)
VALUES
  ('emergency-retired', 'pem', repeat('b', 64), 'retired', now(),
   now() - interval '1 hour', true),
  ('sentinel-default-key', 'pem', repeat('c', 64), 'active', now(), DEFAULT, false);
SELECT pg_temp.expect_true(
  (SELECT retired_after = '9999-12-31 23:59:59+00'::timestamptz
     FROM wechat_platform_keys WHERE key_id = 'sentinel-default-key'),
  '0032 紧急退役负窗口可插入且默认上界恰为 9999-12-31 哨兵'
);

-- 5) settings_revisions 列与 payments.config_version
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM information_schema.columns
           WHERE table_schema = 'public' AND table_name = 'payments'
             AND column_name = 'config_version')
  AND NOT EXISTS (SELECT 1 FROM information_schema.columns
                   WHERE table_schema = 'public' AND table_name = 'payments'
                     AND column_name IN ('wechat_mch_id', 'effective_appid', 'serial_no', 'config_revision')),
  '0032 payments 仅有 config_version 诊断列，无身份假列'
);

-- 6) R2.5 授权矩阵（has_table_privilege / has_column_privilege，不含 SET ROLE）
SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_ro', 'settings_drafts', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'settings_drafts', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'settings_drafts', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'settings_drafts', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'app_secret_drafts', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'app_secret_drafts', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'app_secret_drafts', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'app_secret_drafts', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'settings_group_state', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'settings_group_state', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'settings_group_state', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'settings_group_state', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'settings_revisions', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'settings_revisions', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'settings_revisions', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'settings_revisions', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'wechat_platform_keys', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'wechat_platform_keys', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'wechat_platform_keys', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'wechat_platform_keys', 'DELETE'),
  '0032 b2b_ro 对五张新表 SELECT/INSERT/UPDATE/DELETE 全 false'
);

SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'settings_drafts', 'SELECT')
  AND has_table_privilege('b2b_app', 'settings_drafts', 'INSERT')
  AND has_table_privilege('b2b_app', 'settings_drafts', 'UPDATE')
  AND has_table_privilege('b2b_app', 'settings_drafts', 'DELETE')
  AND has_table_privilege('b2b_app', 'app_secret_drafts', 'SELECT')
  AND has_table_privilege('b2b_app', 'app_secret_drafts', 'INSERT')
  AND has_table_privilege('b2b_app', 'app_secret_drafts', 'UPDATE')
  AND has_table_privilege('b2b_app', 'app_secret_drafts', 'DELETE')
  AND has_table_privilege('b2b_app', 'settings_group_state', 'SELECT')
  AND has_table_privilege('b2b_app', 'settings_group_state', 'INSERT')
  AND has_table_privilege('b2b_app', 'settings_group_state', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'settings_group_state', 'DELETE')
  AND has_table_privilege('b2b_app', 'settings_revisions', 'SELECT')
  AND has_table_privilege('b2b_app', 'settings_revisions', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'settings_revisions', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'settings_revisions', 'DELETE'),
  '0032 b2b_app 对草稿/组状态/只增修订表授权精确'
);

SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'wechat_platform_keys', 'SELECT')
  AND has_table_privilege('b2b_app', 'wechat_platform_keys', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'wechat_platform_keys', 'DELETE')
  AND NOT has_table_privilege('b2b_app', 'wechat_platform_keys', 'UPDATE')
  AND has_column_privilege('b2b_app', 'wechat_platform_keys', 'status', 'UPDATE')
  AND has_column_privilege('b2b_app', 'wechat_platform_keys', 'retired_after', 'UPDATE')
  AND has_column_privilege('b2b_app', 'wechat_platform_keys', 'emergency_retired', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_platform_keys', 'key_id', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_platform_keys', 'public_key_pem', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_platform_keys', 'fingerprint', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_platform_keys', 'not_before', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'wechat_platform_keys', 'rotated_at', 'UPDATE'),
  '0032 b2b_app 对 wechat_platform_keys 仅可改 status/retired_after/emergency_retired'
);

ROLLBACK;
