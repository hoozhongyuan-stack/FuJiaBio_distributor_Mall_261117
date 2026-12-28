-- =============================================================================
-- 0025 行为断言（后台设置扩列 / app_secrets 只存密文 / 约束 / 权限 / 不回填）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0025_admin_settings_and_secrets_assert.sql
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

-- 1) shop_settings 扩列齐全 + 默认值（单行 id = 1）
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'shop_settings'
      AND column_name IN ('logo_key', 'address', 'business_hours', 'notice',
                          'auto_confirm_days', 'wechat_mch_id', 'notify_url',
                          'miniprogram_app_id')) = 8,
  '0025 shop_settings 新增列齐全'
);
SELECT pg_temp.expect_true(
  (SELECT logo_key = '' AND address = '' AND business_hours = '' AND notice = ''
          AND auto_confirm_days = 7 AND wechat_mch_id = '' AND notify_url = ''
          AND miniprogram_app_id = ''
     FROM shop_settings WHERE id = 1),
  '0025 shop_settings 新增列默认值'
);
-- 关单时长复用既有列，不新建同义列
SELECT pg_temp.expect_true(
  NOT EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'public' AND table_name = 'shop_settings'
                 AND column_name IN ('close_timeout_minutes', 'pay_timeout_minutes_new',
                                     'order_timeout_minutes')),
  '0025 关单时长复用 pay_timeout_minutes，不建同义列'
);

-- 2) app_secrets：表结构精确、密文字段为 bytea、无任何明文列
SELECT pg_temp.expect_true(
  to_regclass('public.app_secrets') IS NOT NULL,
  '0025 app_secrets 表存在'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secrets'
      AND column_name IN ('name', 'cipher_text', 'nonce', 'key_version',
                          'updated_by', 'updated_at')) = 6,
  '0025 app_secrets 列齐全'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secrets') = 6,
  '0025 app_secrets 不得有额外明文列'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secrets'
      AND data_type IN ('text', 'character varying', 'character')
      AND column_name <> 'name') = 0,
  '0025 app_secrets 除 name 外不得存在文本明文列'
);
SELECT pg_temp.expect_true(
  (SELECT data_type FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secrets'
      AND column_name = 'cipher_text') = 'bytea'
  AND (SELECT data_type FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'app_secrets'
      AND column_name = 'nonce') = 'bytea',
  '0025 app_secrets cipher_text / nonce 必须为 bytea'
);
SELECT pg_temp.expect_true(
  NOT EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'public' AND table_name = 'shop_settings'
                 AND column_name IN ('miniprogram_app_secret', 'amap_key',
                                     'amap_security_code', 'wechatpay_api_v3_key')),
  '0025 shop_settings 不得存任何凭据明文列'
);

-- 3) app_secrets 约束：密文长度 / nonce 长度 / key_version / 名称闭集 / 主键唯一
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
    VALUES ('amap_key', ''::bytea, decode('000102030405060708090a0b', 'hex'), 1)$$,
  '0025 空密文被 CHECK 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
    VALUES ('amap_key', decode(repeat('ab', 20), 'hex'),
            decode('000102030405060708090a', 'hex'), 1)$$,
  '0025 nonce 非 12 字节被 CHECK 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
    VALUES ('amap_key', decode(repeat('ab', 20), 'hex'),
            decode('000102030405060708090a0b', 'hex'), 0)$$,
  '0025 key_version 必须为正'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
    VALUES ('unknown_secret', decode(repeat('ab', 20), 'hex'),
            decode('000102030405060708090a0b', 'hex'), 1)$$,
  '0025 凭据名称闭集'
);

INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
VALUES ('amap_key', decode(repeat('ab', 20), 'hex'),
        decode('000102030405060708090a0b', 'hex'), 1);
SELECT pg_temp.expect_true(
  (SELECT octet_length(cipher_text) > 16 AND octet_length(nonce) = 12
          AND key_version = 1 AND updated_at IS NOT NULL
     FROM app_secrets WHERE name = 'amap_key'),
  '0025 合法密文行可写入且仅保存密文/nonce/版本'
);
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO app_secrets (name, cipher_text, nonce, key_version)
    VALUES ('amap_key', decode(repeat('cd', 20), 'hex'),
            decode('101112131415161718191a1b', 'hex'), 1)$$,
  '0025 同一凭据名称主键唯一'
);

-- 4) shop_settings 业务约束（非法值库层兜底）
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET min_order_cent = -1 WHERE id = 1$$,
  '0025 负起送额被拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET pay_timeout_minutes = 0 WHERE id = 1$$,
  '0025 0 分钟关单时长被拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET auto_confirm_days = -1 WHERE id = 1$$,
  '0025 自动确认天数不得为负'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET auto_confirm_days = 366 WHERE id = 1$$,
  '0025 自动确认天数上限 365'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE shop_settings SET logo_key = repeat('x', 256) WHERE id = 1$$,
  '0025 Logo 键长度上限'
);

-- 5) 角色授权
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'app_secrets', 'SELECT')
  AND has_table_privilege('b2b_app', 'app_secrets', 'INSERT')
  AND has_table_privilege('b2b_app', 'app_secrets', 'DELETE')
  AND NOT has_table_privilege('b2b_app', 'app_secrets', 'UPDATE')
  AND has_column_privilege('b2b_app', 'app_secrets', 'cipher_text', 'UPDATE')
  AND has_column_privilege('b2b_app', 'app_secrets', 'nonce', 'UPDATE')
  AND has_column_privilege('b2b_app', 'app_secrets', 'key_version', 'UPDATE')
  AND has_column_privilege('b2b_app', 'app_secrets', 'updated_by', 'UPDATE')
  AND has_column_privilege('b2b_app', 'app_secrets', 'updated_at', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'app_secrets', 'name', 'UPDATE'),
  '0025 b2b_app 可读写删凭据且 UPDATE 仅列级（不可改 name）'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_login', 'app_secrets', 'SELECT')
  AND has_table_privilege('b2b_login', 'app_secrets', 'INSERT')
  AND has_table_privilege('b2b_login', 'app_secrets', 'DELETE')
  AND NOT has_table_privilege('b2b_login', 'app_secrets', 'UPDATE')
  AND has_column_privilege('b2b_login', 'app_secrets', 'cipher_text', 'UPDATE')
  AND NOT has_column_privilege('b2b_login', 'app_secrets', 'name', 'UPDATE'),
  '0025 b2b_login 继承凭据读写删且 UPDATE 仅列级'
);
-- 终态（DB 34，0031 已执行）：b2b_ro 对 app_secrets 基表零特权，仅可读三列元数据视图 app_secrets_meta。
SELECT pg_temp.expect_true(
  NOT has_table_privilege('b2b_ro', 'app_secrets', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'app_secrets', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'app_secrets', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'app_secrets', 'DELETE'),
  '0025(终态) b2b_ro 对 app_secrets 基表 SELECT/INSERT/UPDATE/DELETE 全 false'
);
SELECT pg_temp.expect_true(
  to_regclass('public.app_secrets_meta') IS NOT NULL
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'app_secrets_meta') = 3
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'app_secrets_meta'
          AND column_name IN ('name', 'key_version', 'updated_at')) = 3
  AND has_table_privilege('b2b_ro', 'app_secrets_meta', 'SELECT')
  AND has_table_privilege('b2b_app', 'app_secrets_meta', 'SELECT'),
  '0025(终态) app_secrets_meta 视图存在、仅三列且 b2b_ro/b2b_app 可读'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'shop_settings', 'SELECT')
  AND has_table_privilege('b2b_app', 'shop_settings', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'shop_settings', 'DELETE')
  AND NOT has_table_privilege('b2b_login', 'shop_settings', 'DELETE')
  AND has_table_privilege('b2b_ro', 'shop_settings', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'shop_settings', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'shop_settings', 'DELETE'),
  '0025 shop_settings 角色授权正确且无 DELETE'
);

-- 6) 迁移不回填 settings.manage（权限组不会被自动扩权）
INSERT INTO permission_groups (name, permissions)
VALUES ('0025 普通组', ARRAY['order.view']);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0025 普通组'),
  '0025 普通权限组不被自动追加 settings.manage'
);

ROLLBACK;
