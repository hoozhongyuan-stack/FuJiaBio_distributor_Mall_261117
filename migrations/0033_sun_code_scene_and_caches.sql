-- =============================================================================
-- 迁移 0033：salesperson_invites.scene_key（DEFAULT + 回填 + CHECK + 唯一索引）与微信缓存表
--
-- 依据：配置中心规格 v4.0 R2.3（RN-09 / RN-10 / SRE-T1）
--   - 不回改 0003 或 0003_catalog_pricing_assert.sql；DEFAULT 与回填同一公式使省略 scene_key 的
--     旧式 INSERT 在 DB 34 上仍 00000 成功并得到合法 22 字符 base64url 键。
--   - wx_token_cache 只存密文（恰 8 列）；wx_sun_code_cache 为正缓存（固定 30 天 TTL 由代码常量写）。
-- =============================================================================

BEGIN;

SET LOCAL lock_timeout = '3s';
SET LOCAL statement_timeout = '60s';
SET client_min_messages = warning;

-- 1) 加列（DEFAULT 与回填公式逐字节相同：内置 16 随机字节 -> base64 去 '=' -> 替换 +/ 为 -_，恰 22 字符；
--    用 pg_catalog.uuid_send(gen_random_uuid()) 而非 pgcrypto.gen_random_bytes，避免 b2b_migrator 无库级
--    CREATE 权限安装扩展导致迁移 42501 失败，同时满足 22 字符 base64url 与 DEFAULT 同公式契约）
ALTER TABLE salesperson_invites
  ADD COLUMN scene_key text
  DEFAULT replace(replace(rtrim(encode(pg_catalog.uuid_send(pg_catalog.gen_random_uuid()), 'base64'), '='), '+', '-'), '/', '_');

-- 2) 回填既有行（ADD COLUMN 因易失 DEFAULT 已重写填值，此处兜底 0 行）
UPDATE salesperson_invites
   SET scene_key = replace(replace(rtrim(encode(pg_catalog.uuid_send(pg_catalog.gen_random_uuid()), 'base64'), '='), '+', '-'), '/', '_')
 WHERE scene_key IS NULL;

-- 3) 回填后断言：无 NULL、无长度异常、无非法字符、无重复
DO $$
DECLARE
  v_null_cnt    bigint;
  v_len_bad     bigint;
  v_regex_bad   bigint;
  v_dup_cnt     bigint;
BEGIN
  SELECT count(*) FILTER (WHERE scene_key IS NULL),
         count(*) FILTER (WHERE char_length(scene_key) <> 22),
         count(*) FILTER (WHERE scene_key !~ '^[A-Za-z0-9_-]{22}$'),
         count(*) - count(DISTINCT scene_key)
    INTO v_null_cnt, v_len_bad, v_regex_bad, v_dup_cnt
    FROM salesperson_invites;
  IF v_null_cnt <> 0 OR v_len_bad <> 0 OR v_regex_bad <> 0 OR v_dup_cnt <> 0 THEN
    RAISE EXCEPTION '0033 scene_key 回填异常：null=% len_bad=% regex_bad=% dup=%',
      v_null_cnt, v_len_bad, v_regex_bad, v_dup_cnt;
  END IF;
END $$;

-- 4) 非空与具名 CHECK
ALTER TABLE salesperson_invites ALTER COLUMN scene_key SET NOT NULL;
ALTER TABLE salesperson_invites
  ADD CONSTRAINT ck_salesperson_invites_scene_key
  CHECK (char_length(scene_key) = 22 AND scene_key ~ '^[A-Za-z0-9_-]{22}$');

-- 5) 唯一索引
CREATE UNIQUE INDEX uq_salesperson_invites_scene_key ON salesperson_invites(scene_key);

-- 6) wx_token_cache（可丢弃令牌密文表，恰 8 列）
CREATE TABLE wx_token_cache (
  app_id                text PRIMARY KEY,
  secret_fingerprint    char(64) NOT NULL,
  cipher_text           bytea NOT NULL CHECK (octet_length(cipher_text) > 16),
  nonce                 bytea NOT NULL CHECK (octet_length(nonce) = 12),
  key_version           smallint NOT NULL CHECK (key_version > 0),
  expires_at            timestamptz NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  updated_at            timestamptz NOT NULL DEFAULT now()
);

-- 7) wx_sun_code_cache（太阳码正缓存）
CREATE TABLE wx_sun_code_cache (
  cache_key       char(64) PRIMARY KEY,
  scene_key_hash  char(64) NOT NULL,
  content_type    text NOT NULL CHECK (content_type IN ('image/png','image/jpeg')),
  image_bytes     bytea NOT NULL CHECK (octet_length(image_bytes) > 0),
  expires_at      timestamptz NOT NULL,
  hit_count       bigint NOT NULL DEFAULT 0,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_wx_sun_code_cache_scene ON wx_sun_code_cache(scene_key_hash);

-- 8) 角色授权：两缓存表对 b2b_ro 零特权；b2b_app 可读写删。
--    salesperson_invites 既有权限不额外授予/收回（scene_key 随表既有权限生效）。
REVOKE ALL ON wx_token_cache FROM PUBLIC, b2b_app, b2b_ro;
REVOKE ALL ON wx_sun_code_cache FROM PUBLIC, b2b_app, b2b_ro;
GRANT SELECT, INSERT, UPDATE, DELETE ON wx_token_cache TO b2b_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON wx_sun_code_cache TO b2b_app;

COMMIT;
