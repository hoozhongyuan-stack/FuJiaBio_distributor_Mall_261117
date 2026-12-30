-- =============================================================================
-- 迁移 0031：服务端加密凭据名称闭集扩为 6 名、元数据视图 app_secrets_meta 与只读角色收权
--
-- 依据：配置中心规格 v4.0 R2.1（Z-03 / Z-06 / SRE-T2）
--   1) app_secrets_name_check 扩为恰 6 名：原 4 名 + wechatpay_api_v3_key_previous +
--      wechatpay_mch_private_key；列结构与 updated_by 可空 + ON DELETE SET NULL 保持 0025 不变。
--   2) app_secrets_meta 普通视图（security_invoker=false，属主权限求值）：仅暴露
--      name / key_version / updated_at 三列；授权 b2b_ro、b2b_app SELECT。
--   3) 收回 b2b_ro 对 app_secrets 基表全部特权且不重授；b2b_app 权限按 0025 精确重述。
--   4) 不新建权限目录表、不向任何 permission_groups 回填 settings.credentials.manage。
-- =============================================================================

BEGIN;

SET LOCAL lock_timeout = '3s';
SET LOCAL statement_timeout = '60s';
SET client_min_messages = warning;

-- 1) name CHECK 闭集扩为恰 6 名
ALTER TABLE app_secrets DROP CONSTRAINT IF EXISTS app_secrets_name_check;
ALTER TABLE app_secrets
  ADD CONSTRAINT app_secrets_name_check CHECK (name IN (
    'miniprogram_app_secret', 'amap_key', 'amap_security_code',
    'wechatpay_api_v3_key', 'wechatpay_api_v3_key_previous',
    'wechatpay_mch_private_key'));

COMMENT ON COLUMN app_secrets.name IS
  '凭据字段名闭集（6 名）：miniprogram_app_secret / amap_key / amap_security_code / wechatpay_api_v3_key / wechatpay_api_v3_key_previous / wechatpay_mch_private_key';

-- 2) 元数据视图（仅三列；definer 语义使 b2b_ro 无需基表权限即可读 key_version）
CREATE OR REPLACE VIEW app_secrets_meta AS
  SELECT name, key_version, updated_at FROM app_secrets;
ALTER VIEW app_secrets_meta SET (security_invoker = false);

-- 3) 先收后授（唯一矩阵 R2.5）
REVOKE ALL ON app_secrets_meta FROM PUBLIC, b2b_app, b2b_ro;
GRANT SELECT ON app_secrets_meta TO b2b_ro, b2b_app;

REVOKE ALL ON app_secrets FROM PUBLIC, b2b_ro;
REVOKE UPDATE ON app_secrets FROM b2b_app;
GRANT SELECT, INSERT, DELETE ON app_secrets TO b2b_app;
GRANT UPDATE (cipher_text, nonce, key_version, updated_by, updated_at)
  ON app_secrets TO b2b_app;

COMMIT;
