-- =============================================================================
-- 0025 升级路径断言（0024 库只补应用 0025：设置扩列 + app_secrets + 授权；不回填权限组）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0025_upgrade_assert.sql
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
  v_perms    text[];
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 25 THEN
    RAISE EXCEPTION '0025 升级断言失败：schema_migrations 应为 25 行（1..25），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25' THEN
    RAISE EXCEPTION '0025 升级断言失败：版本应为 1..25，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'shop_settings'
         AND column_name IN ('logo_key', 'address', 'business_hours', 'notice',
                             'auto_confirm_days', 'wechat_mch_id', 'notify_url',
                             'miniprogram_app_id')) <> 8 THEN
    RAISE EXCEPTION '0025 升级断言失败：shop_settings 扩列不齐';
  END IF;
  IF to_regclass('public.app_secrets') IS NULL THEN
    RAISE EXCEPTION '0025 升级断言失败：缺少 app_secrets 表';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'app_secrets') <> 6 THEN
    RAISE EXCEPTION '0025 升级断言失败：app_secrets 列数异常';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'app_secrets'
         AND data_type IN ('text', 'character varying', 'character')
         AND column_name <> 'name') <> 0 THEN
    RAISE EXCEPTION '0025 升级断言失败：app_secrets 出现文本明文列';
  END IF;
  IF (SELECT data_type FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'app_secrets'
         AND column_name = 'cipher_text') IS DISTINCT FROM 'bytea'
     OR (SELECT data_type FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'app_secrets'
         AND column_name = 'nonce') IS DISTINCT FROM 'bytea' THEN
    RAISE EXCEPTION '0025 升级断言失败：cipher_text / nonce 必须为 bytea';
  END IF;

  -- 升级前既有设置值必须保留；新增列使用默认值
  IF NOT EXISTS (SELECT 1 FROM shop_settings
                  WHERE id = 1
                    AND shop_name = '0025升级店'
                    AND service_phone = '021-00000025'
                    AND min_order_cent = 12345
                    AND pay_timeout_minutes = 45
                    AND after_sale_days = 10
                    AND cod_reminder_days = 9
                    AND cod_enabled = false
                    AND online_pay_enabled = true) THEN
    RAISE EXCEPTION '0025 升级断言失败：升级前 shop_settings 既有值被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM shop_settings
                  WHERE id = 1
                    AND logo_key = ''
                    AND address = ''
                    AND business_hours = ''
                    AND notice = ''
                    AND auto_confirm_days = 7
                    AND wechat_mch_id = ''
                    AND notify_url = ''
                    AND miniprogram_app_id = '') THEN
    RAISE EXCEPTION '0025 升级断言失败：shop_settings 新增列默认值不符';
  END IF;

  -- 角色授权
  IF NOT has_table_privilege('b2b_app', 'app_secrets', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'app_secrets', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'app_secrets', 'DELETE')
     OR has_table_privilege('b2b_app', 'app_secrets', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'app_secrets', 'cipher_text', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'app_secrets', 'nonce', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'app_secrets', 'key_version', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'app_secrets', 'updated_by', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'app_secrets', 'updated_at', 'UPDATE')
     OR has_column_privilege('b2b_app', 'app_secrets', 'name', 'UPDATE')
     OR NOT has_table_privilege('b2b_login', 'app_secrets', 'SELECT')
     OR NOT has_table_privilege('b2b_login', 'app_secrets', 'DELETE')
     OR NOT has_column_privilege('b2b_login', 'app_secrets', 'cipher_text', 'UPDATE')
     OR NOT has_table_privilege('b2b_ro', 'app_secrets', 'SELECT')
     OR has_table_privilege('b2b_ro', 'app_secrets', 'UPDATE')
     OR has_table_privilege('b2b_app', 'shop_settings', 'DELETE')
     OR has_table_privilege('b2b_login', 'shop_settings', 'DELETE') THEN
    RAISE EXCEPTION '0025 升级断言失败：app_secrets/shop_settings 角色授权不齐或过宽';
  END IF;

  -- 升级前夹具权限组不得被自动追加 settings.manage（迁移不回填）
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0025升级普通组';
  IF v_perms IS NULL THEN
    RAISE EXCEPTION '0025 升级断言失败：缺少升级夹具「0025升级普通组」';
  END IF;
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0025 升级断言失败：存量权限组被扩权，实际 %', v_perms;
  END IF;
END $$;
