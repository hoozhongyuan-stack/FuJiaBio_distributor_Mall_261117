-- =============================================================================
-- B2B 采购商城 · 迁移 0025：后台设置（店铺/交易/支付/小程序/地图）与加密凭据（B3/S6、S7）
--
-- 范围：
--   1) shop_settings 扩列（全店单行 id = 1，沿用既有风格，不另建键值表）：
--      - 店铺信息：logo_key / address / business_hours / notice；
--      - 交易设置：复用既有 pay_timeout_minutes（关单时长）与 min_order_cent，
--        补 auto_confirm_days（自动确认收货天数）；不新建同义列；
--      - 支付设置：复用既有 cod_enabled / online_pay_enabled，补 wechat_mch_id / notify_url
--        等非密钥项；支付密钥入 app_secrets 加密存储（见 2）；
--      - 小程序非密钥项：miniprogram_app_id（明文，非密钥；与 S7 口径一致）。
--      新增文本列均带长度 CHECK，默认空串，无需回填。
--   2) app_secrets：按「一密一行」存服务端加密凭据（miniprogram_app_secret / amap_key /
--      amap_security_code / wechatpay_api_v3_key）。**只存密文与随机 nonce，不存明文**：
--      表内无任何明文列；cipher_text 为 AEAD 密文（含 16 字节认证标签），nonce 固定 12 字节，
--      key_version 记录加密主密钥版本，供密钥轮换时多版本共存解密。
--      主密钥只来自部署侧环境变量（APP_SECRETS_MASTER_KEY 等），不入库、不入仓、不入日志/响应。
--   3) 角色授权：b2b_app 对 shop_settings 可读写（显式收回默认 DELETE，与 0024 同口径）、
--      对 app_secrets 可读写删（凭据清除走 DELETE；UPDATE 收窄为列级，只允许改密文字段，
--      不允许改主键 name）；b2b_ro 只读；不改变 0001–0024 已有对象。
--
-- 授权口径：**迁移不回填** `settings.manage`——不给任何存量权限组追加该授权项；
--   该授权项由 `PERMISSION_CODES` 维护，由同时持有 `admin.identity` + `admin.permission`
--   的引导账号经 `PUT /admin/permission-groups/{group_id}/permissions` 向**仅含 Staff 身份**
--   的目标组受控授予（普通持有者不得转授；含非 Staff 身份的目标组 403）。
--
-- 订单口径：改关单时长（shop_settings.pay_timeout_minutes）只影响此后新单；
--   既有订单的 orders.pay_deadline_at 为下单时快照（0001_init.sql:486），本迁移不回写。
--
-- 明确不含：不修改 0001–0024 本体；不建小程序/地图独立配置表；不把明文密钥放进任何列。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 1) 店铺 / 交易 / 支付 / 小程序 非密钥设置（单行 id = 1）
ALTER TABLE shop_settings
  ADD COLUMN logo_key text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_logo_key_len CHECK (char_length(logo_key) <= 255),
  ADD COLUMN address text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_address_len CHECK (char_length(address) <= 200),
  ADD COLUMN business_hours text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_business_hours_len CHECK (char_length(business_hours) <= 100),
  ADD COLUMN notice text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_notice_len CHECK (char_length(notice) <= 1000),
  ADD COLUMN auto_confirm_days integer NOT NULL DEFAULT 7
    CONSTRAINT ck_shop_settings_auto_confirm_days CHECK (auto_confirm_days BETWEEN 0 AND 365),
  ADD COLUMN wechat_mch_id text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_wechat_mch_id_len CHECK (char_length(wechat_mch_id) <= 64),
  ADD COLUMN notify_url text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_notify_url_len CHECK (char_length(notify_url) <= 500),
  ADD COLUMN miniprogram_app_id text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_miniprogram_app_id_len
      CHECK (char_length(miniprogram_app_id) <= 64);

COMMENT ON COLUMN shop_settings.logo_key IS
  '店铺 Logo 文件键（非密钥，空串表示未设置）';
COMMENT ON COLUMN shop_settings.address IS
  '店铺地址（非密钥，最长 200 字）';
COMMENT ON COLUMN shop_settings.business_hours IS
  '营业时间文本（非密钥，最长 100 字）';
COMMENT ON COLUMN shop_settings.notice IS
  '店铺公告（非密钥，最长 1000 字）';
COMMENT ON COLUMN shop_settings.auto_confirm_days IS
  '自动确认收货天数（0–365；交易设置，不回溯修改进行中订单）';
COMMENT ON COLUMN shop_settings.wechat_mch_id IS
  '微信支付商户号（非密钥项；支付密钥存 app_secrets 加密列）';
COMMENT ON COLUMN shop_settings.notify_url IS
  '支付/退款回调地址（非密钥项，最长 500 字）';
COMMENT ON COLUMN shop_settings.miniprogram_app_id IS
  '小程序 AppID（明文非密钥项；AppSecret 存 app_secrets 加密列）';

-- 2) 服务端加密凭据（一密一行；只存密文、nonce 与主密钥版本）
CREATE TABLE app_secrets (
  name        text PRIMARY KEY
    CHECK (name IN ('miniprogram_app_secret', 'amap_key', 'amap_security_code',
                    'wechatpay_api_v3_key')),
  cipher_text bytea NOT NULL
    CONSTRAINT ck_app_secrets_cipher_len CHECK (octet_length(cipher_text) > 16),
  nonce       bytea NOT NULL
    CONSTRAINT ck_app_secrets_nonce_len CHECK (octet_length(nonce) = 12),
  key_version smallint NOT NULL
    CONSTRAINT ck_app_secrets_key_version CHECK (key_version > 0),
  updated_by  bigint REFERENCES users(id) ON DELETE SET NULL,
  updated_at  timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE app_secrets IS
  '服务端加密凭据（S7）：一密一行；只存 AEAD 密文/nonce/主密钥版本，无明文列';
COMMENT ON COLUMN app_secrets.name IS
  '凭据字段名闭集：miniprogram_app_secret / amap_key / amap_security_code / wechatpay_api_v3_key';
COMMENT ON COLUMN app_secrets.cipher_text IS
  'AEAD 密文（AES-256-GCM，含 16 字节认证标签）；明文永不落库';
COMMENT ON COLUMN app_secrets.nonce IS
  '每次加密随机生成的 12 字节 nonce（同一主密钥下不复用）';
COMMENT ON COLUMN app_secrets.key_version IS
  '加密主密钥版本（来自环境变量注入的密钥环）；轮换时按版本选择解密密钥';
COMMENT ON COLUMN app_secrets.updated_by IS
  '最近写入/替换/清除该凭据的后台用户（users.id）；迁移/系统写入为空';
COMMENT ON COLUMN app_secrets.updated_at IS
  '最近写入/替换/清除时间';

-- 3) 应用角色授权（b2b_app 可写可清除凭据；b2b_ro 只读；不改变既有对象）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    -- 全店单行设置不允许删除（与 0024 salespeople 同口径，显式收回默认 DELETE）。
    REVOKE DELETE ON shop_settings FROM b2b_app;
    GRANT SELECT, INSERT, UPDATE ON shop_settings TO b2b_app;
    -- app_secrets：UPDATE 收窄为列级（只允许密文字段，不允许改主键 name）。
    REVOKE UPDATE ON app_secrets FROM b2b_app;
    GRANT SELECT, INSERT, DELETE ON app_secrets TO b2b_app;
    GRANT UPDATE (cipher_text, nonce, key_version, updated_by, updated_at)
      ON app_secrets TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON shop_settings TO b2b_ro;
    GRANT SELECT ON app_secrets TO b2b_ro;
  END IF;
END $$;

COMMIT;
