-- =============================================================================
-- 迁移 0032：草稿/发布组状态/只增修订/平台公钥模型、shop_settings 支付版本与身份锁定列、
--           payments.config_version 诊断列
--
-- 依据：配置中心规格 v4.0 R2.2（Z-04 / Z-05 / Z-06 / Z-07）
--   - 唯一全局 config_version = shop_settings.version（CHECK >= 1，初始 1）。
--   - payment_source_mode 默认 'env'（保护升级前 PAYMENT_* 环境变量装配）。
--   - draft_revision / draft_dirty 唯一真源在 settings_group_state（settings_drafts 不存这两列）。
--   - settings_revisions 只增（b2b_app 仅 SELECT/INSERT），不存秘密明文/密文。
--   - wechat_platform_keys 无 serial 列，retired_after 非空且默认有限哨兵 '9999-12-31 23:59:59+00'。
--   - 所有新表先 REVOKE ALL（抵消 0001 默认权限），再按 R2.5 精确授权。
-- =============================================================================

BEGIN;

SET LOCAL lock_timeout = '3s';
SET LOCAL statement_timeout = '60s';
SET client_min_messages = warning;

-- 1) shop_settings 新列（既有列不删不改）
ALTER TABLE shop_settings
  ADD COLUMN version              bigint NOT NULL DEFAULT 1
    CONSTRAINT ck_shop_settings_version_pos CHECK (version >= 1),
  ADD COLUMN payment_source_mode  text NOT NULL DEFAULT 'env'
    CONSTRAINT ck_shop_settings_source_mode CHECK (payment_source_mode IN ('env','db')),
  ADD COLUMN wechat_pay_app_id     text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_pay_appid_len CHECK (char_length(wechat_pay_app_id) <= 64),
  ADD COLUMN wechat_mch_serial_no  text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_mch_serial_len CHECK (char_length(wechat_mch_serial_no) <= 128),
  ADD COLUMN refund_notify_url     text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_refund_url_len CHECK (char_length(refund_notify_url) <= 500),
  ADD COLUMN payment_identity_locked boolean NOT NULL DEFAULT false,
  ADD COLUMN locked_mch_id         text NOT NULL DEFAULT '',
  ADD COLUMN locked_effective_appid text NOT NULL DEFAULT '',
  ADD COLUMN locked_config_version bigint,
  ADD COLUMN locked_at             timestamptz,
  ADD COLUMN locked_by             bigint REFERENCES users(id) ON DELETE SET NULL,
  ADD COLUMN apiv3_previous_expires_at timestamptz,
  ADD CONSTRAINT ck_payment_identity_lock_shape CHECK (
    payment_identity_locked = false OR (
      locked_mch_id <> '' AND locked_effective_appid <> ''
      AND locked_config_version IS NOT NULL AND locked_at IS NOT NULL));

-- 2) 草稿主表与草稿密文表（秘密闭集恰 5 个 (group, field) 组合）
CREATE TABLE settings_drafts (
  "group"        text PRIMARY KEY
    CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  payload        jsonb NOT NULL DEFAULT '{}'::jsonb,
  created_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  updated_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE app_secret_drafts (
  "group"      text NOT NULL,
  field        text NOT NULL,
  cipher_text  bytea NOT NULL CONSTRAINT ck_asd_cipher_len CHECK (octet_length(cipher_text) > 16),
  nonce        bytea NOT NULL CONSTRAINT ck_asd_nonce_len CHECK (octet_length(nonce) = 12),
  key_version  smallint NOT NULL CONSTRAINT ck_asd_key_ver CHECK (key_version > 0),
  updated_by   bigint NOT NULL REFERENCES users(id),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY ("group", field),
  CONSTRAINT fk_asd_draft_group FOREIGN KEY ("group")
    REFERENCES settings_drafts("group") ON DELETE CASCADE,
  CONSTRAINT ck_asd_group_field CHECK (
    ("group" = 'payment'    AND field IN ('api_v3_key','mch_private_key'))
    OR ("group" = 'miniprogram' AND field = 'app_secret')
    OR ("group" = 'map'        AND field IN ('amap_key','amap_security_code')))
);

INSERT INTO settings_drafts ("group") VALUES ('payment'),('miniprogram'),('sun_code'),('map');

-- 3) 组指针表与只增修订表
CREATE TABLE settings_group_state (
  "group"                   text PRIMARY KEY CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  active_revision           bigint NOT NULL DEFAULT 0 CHECK (active_revision >= 0),
  draft_revision            bigint NOT NULL DEFAULT 1,
  draft_dirty               boolean NOT NULL DEFAULT false,
  last_published_config_version bigint,
  updated_at                timestamptz NOT NULL DEFAULT now()
);
INSERT INTO settings_group_state ("group") VALUES ('payment'),('miniprogram'),('sun_code'),('map');

CREATE TABLE settings_revisions (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  config_version  bigint NOT NULL CHECK (config_version >= 1),
  "group"         text NOT NULL CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  revision_no     bigint NOT NULL CHECK (revision_no >= 1),
  payload         jsonb NOT NULL,
  attestations    jsonb NOT NULL DEFAULT '[]'::jsonb,
  change_summary  text NOT NULL DEFAULT '' CHECK (char_length(change_summary) <= 500),
  created_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  UNIQUE ("group", revision_no),
  UNIQUE (config_version, "group")
);

-- 4) 微信平台公钥表
CREATE TABLE wechat_platform_keys (
  key_id          text PRIMARY KEY CHECK (char_length(key_id) BETWEEN 1 AND 128),
  public_key_pem  text NOT NULL,
  fingerprint     char(64) NOT NULL,
  status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active','retired')),
  not_before      timestamptz NOT NULL,
  rotated_at      timestamptz NOT NULL DEFAULT now(),
  retired_after   timestamptz NOT NULL DEFAULT '9999-12-31 23:59:59+00',
  emergency_retired boolean NOT NULL DEFAULT false,
  created_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_wpk_window CHECK (
    status = 'retired' OR emergency_retired = true OR retired_after >= not_before
  )
);

-- 5) payments 诊断列（无 FK、非身份列）
ALTER TABLE payments ADD COLUMN config_version bigint;

-- 6) 角色授权（先收默认权限，再按 R2.5 精确授予）
REVOKE ALL ON settings_drafts FROM PUBLIC, b2b_app, b2b_ro;
REVOKE ALL ON app_secret_drafts FROM PUBLIC, b2b_app, b2b_ro;
REVOKE ALL ON settings_group_state FROM PUBLIC, b2b_app, b2b_ro;
REVOKE ALL ON settings_revisions FROM PUBLIC, b2b_app, b2b_ro;
REVOKE ALL ON wechat_platform_keys FROM PUBLIC, b2b_app, b2b_ro;

GRANT SELECT, INSERT, UPDATE, DELETE ON settings_drafts TO b2b_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON app_secret_drafts TO b2b_app;
GRANT SELECT, INSERT, UPDATE ON settings_group_state TO b2b_app;
GRANT SELECT, INSERT ON settings_revisions TO b2b_app;
GRANT SELECT, INSERT ON wechat_platform_keys TO b2b_app;
GRANT UPDATE (status, retired_after, emergency_retired)
  ON wechat_platform_keys TO b2b_app;

REVOKE ALL ON SEQUENCE settings_revisions_id_seq FROM PUBLIC, b2b_ro;

COMMIT;
