-- =============================================================================
-- 迁移 0034：小程序微信用户绑定表 wechat_user_bindings
--
-- 依据：配置中心规格 v4.0 R2.4（Z-08）
--   - UNIQUE (app_id, openid) 为并发首次登录 23505 恢复的赢家键。
--   - b2b_app：SELECT, INSERT + 列级 UPDATE (last_login_at, unionid)；无 DELETE、无 openid UPDATE。
--   - b2b_ro：无任何特权（含 SELECT）。
-- =============================================================================

BEGIN;

SET LOCAL lock_timeout = '3s';
SET LOCAL statement_timeout = '60s';
SET client_min_messages = warning;

CREATE TABLE wechat_user_bindings (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  app_id        text NOT NULL CHECK (char_length(app_id) BETWEEN 1 AND 64),
  openid        text NOT NULL CHECK (char_length(openid) BETWEEN 1 AND 128),
  unionid       text CHECK (unionid IS NULL OR char_length(unionid) BETWEEN 1 AND 128),
  user_id       bigint NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
  identity_id   bigint NOT NULL REFERENCES identities(id) ON DELETE RESTRICT,
  last_login_at timestamptz NOT NULL DEFAULT now(),
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (app_id, openid)
);
CREATE INDEX ix_wechat_bindings_user ON wechat_user_bindings(user_id);

COMMENT ON COLUMN wechat_user_bindings.unionid IS
  '微信 unionid（可空；冲突恢复与最近登录时按白名单列更新）';

REVOKE ALL ON wechat_user_bindings FROM PUBLIC, b2b_app, b2b_ro;
GRANT SELECT, INSERT ON wechat_user_bindings TO b2b_app;
GRANT UPDATE (last_login_at, unionid) ON wechat_user_bindings TO b2b_app;

REVOKE ALL ON SEQUENCE wechat_user_bindings_id_seq FROM PUBLIC, b2b_ro;

COMMIT;
