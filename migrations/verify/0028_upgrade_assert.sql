-- =============================================================================
-- 0028 升级路径断言（0027 库只补应用 0028，且不得改坏 0024–0027 的表结构/
-- 约束/索引/授权/数据）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0028_upgrade_assert.sql
-- 依赖 CI 升级步骤预种的夹具：
--   - 0024：身份 0028UPGSP + salespeople 档案「0028升级业务员」
--   - 0025：shop_settings 升级值 + app_secrets('amap_key') 密文行
--   - 0026：agreement_versions 草稿「0028升级协议」+ privacy 已发布行
--   - 0027：「0027升级普通组」「0027升级分组」「0027升级入组素材」
--   - 0028：「0028升级普通组」
--   - 升级前快照表 _0028_upgrade_snapshot(name, value)
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_expected bigint;
  v_versions text;
  v_perms    text[];
  v_current  text;
  r          record;
BEGIN
  -- 版本表闭集 1..28
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 28 THEN
    RAISE EXCEPTION '0028 升级断言失败：schema_migrations 应为 28 行（1..28），实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM
     '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28' THEN
    RAISE EXCEPTION '0028 升级断言失败：版本应为 1..28，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- ---------------------------------------------------------------------------
  -- A) 0028 新表结构 / 约束 / 索引 / 授权
  -- ---------------------------------------------------------------------------
  IF to_regclass('public.manual_stock_in_orders') IS NULL
     OR to_regclass('public.manual_stock_in_items') IS NULL THEN
    RAISE EXCEPTION '0028 升级断言失败：缺少 manual_stock_in_orders / manual_stock_in_items';
  END IF;
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'manual_stock_in_orders') <> 14
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items') <> 6 THEN
    RAISE EXCEPTION '0028 升级断言失败：手工入库表列数异常';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conrelid = 'manual_stock_in_items'::regclass
                    AND conname = 'ck_msi_item_amount')
     OR NOT EXISTS (SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'manual_stock_in_items'::regclass
                       AND pg_get_constraintdef(oid) LIKE '%unit_cost_cent > 0%')
     OR NOT EXISTS (SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'manual_stock_in_orders'::regclass
                       AND conname = 'ck_msi_confirmed') THEN
    RAISE EXCEPTION '0028 升级断言失败：成本必填/金额恒等式/confirmed 约束缺失';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'manual_stock_in_orders'
                    AND indexname = 'ix_msi_orders_warehouse_date')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'manual_stock_in_orders'
                       AND indexname = 'ix_msi_orders_status')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'manual_stock_in_items'
                       AND indexname = 'ix_msi_items_order')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'stock_movements'
                       AND indexname = 'ux_movements_manual_stock_in_item') THEN
    RAISE EXCEPTION '0028 升级断言失败：手工入库索引或流水幂等索引缺失';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'UPDATE')
     OR has_table_privilege('b2b_app', 'manual_stock_in_orders', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'INSERT')
     OR has_table_privilege('b2b_app', 'manual_stock_in_items', 'UPDATE')
     OR has_table_privilege('b2b_app', 'manual_stock_in_items', 'DELETE')
     OR NOT has_sequence_privilege('b2b_app', 'manual_stock_in_orders_id_seq', 'USAGE')
     OR NOT has_sequence_privilege('b2b_app', 'manual_stock_in_items_id_seq', 'USAGE')
     OR NOT has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'manual_stock_in_items', 'SELECT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'INSERT')
     OR has_table_privilege('b2b_ro', 'manual_stock_in_items', 'INSERT') THEN
    RAISE EXCEPTION '0028 升级断言失败：手工入库角色授权不齐或过宽';
  END IF;

  -- ---------------------------------------------------------------------------
  -- B) 0024 salespeople 结构 / 约束 / 索引 / 授权 / 数据不变
  -- ---------------------------------------------------------------------------
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'salespeople') <> 9 THEN
    RAISE EXCEPTION '0028 升级断言失败：0024 salespeople 列结构被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conrelid = 'salespeople'::regclass AND contype = 'u'
                    AND pg_get_constraintdef(oid) LIKE 'UNIQUE (identity_id)%')
     OR NOT EXISTS (SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'salespeople'::regclass AND contype = 'f'
                       AND pg_get_constraintdef(oid) LIKE 'FOREIGN KEY (identity_id)%identities(id)%')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'salespeople'
                       AND indexname = 'ix_salespeople_status') THEN
    RAISE EXCEPTION '0028 升级断言失败：0024 salespeople 约束/索引被改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'salespeople', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'salespeople', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'salespeople', 'UPDATE')
     OR has_table_privilege('b2b_app', 'salespeople', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'salespeople', 'SELECT')
     OR has_table_privilege('b2b_ro', 'salespeople', 'INSERT')
     OR has_table_privilege('b2b_ro', 'salespeople', 'UPDATE')
     OR has_table_privilege('b2b_ro', 'salespeople', 'DELETE') THEN
    RAISE EXCEPTION '0028 升级断言失败：0024 salespeople 角色授权被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM salespeople s
                   JOIN identities i ON i.id = s.identity_id
                  WHERE i.code = '0028UPGSP'
                    AND s.name = '0028升级业务员'
                    AND s.status = 'active'
                    AND s.region_text = '华东'
                    AND s.remark = '升级夹具') THEN
    RAISE EXCEPTION '0028 升级断言失败：0024 salespeople 夹具数据被改动';
  END IF;

  -- ---------------------------------------------------------------------------
  -- C) 0025 shop_settings / app_secrets 不变
  -- ---------------------------------------------------------------------------
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'shop_settings') <> 22
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'app_secrets') <> 6 THEN
    RAISE EXCEPTION '0028 升级断言失败：0025 shop_settings / app_secrets 列结构被改动';
  END IF;
  IF (SELECT data_type FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'app_secrets'
         AND column_name = 'cipher_text') <> 'bytea'
     OR (SELECT data_type FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'app_secrets'
            AND column_name = 'nonce') <> 'bytea' THEN
    RAISE EXCEPTION '0028 升级断言失败：0025 app_secrets 密文/nonce 类型被改动';
  END IF;
  IF (SELECT shop_name = '0028升级店铺' AND address = '升级地址'
          AND notice = '升级公告' AND auto_confirm_days = 10
     FROM shop_settings WHERE id = 1) IS NOT TRUE THEN
    RAISE EXCEPTION '0028 升级断言失败：0025 shop_settings 夹具数据被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM app_secrets
                  WHERE name = 'amap_key' AND key_version = 1
                    AND octet_length(nonce) = 12
                    AND octet_length(cipher_text) > 16) THEN
    RAISE EXCEPTION '0028 升级断言失败：0025 app_secrets 夹具数据被改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'shop_settings', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'shop_settings', 'UPDATE')
     OR has_table_privilege('b2b_app', 'shop_settings', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'shop_settings', 'SELECT')
     OR has_table_privilege('b2b_ro', 'shop_settings', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'app_secrets', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'app_secrets', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'app_secrets', 'DELETE')
     OR has_table_privilege('b2b_app', 'app_secrets', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'app_secrets', 'cipher_text', 'UPDATE')
     OR has_column_privilege('b2b_app', 'app_secrets', 'name', 'UPDATE')
     OR NOT has_table_privilege('b2b_ro', 'app_secrets', 'SELECT')
     OR has_table_privilege('b2b_ro', 'app_secrets', 'INSERT') THEN
    RAISE EXCEPTION '0028 升级断言失败：0025 shop_settings / app_secrets 角色授权被改动';
  END IF;

  -- ---------------------------------------------------------------------------
  -- D) 0026 agreements / agreement_versions 不变
  -- ---------------------------------------------------------------------------
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'agreements') <> 4
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'agreement_versions') <> 9 THEN
    RAISE EXCEPTION '0028 升级断言失败：0026 agreements / agreement_versions 列结构被改动';
  END IF;
  IF (SELECT count(*) FROM agreements WHERE code IN ('register', 'privacy')) <> 2 THEN
    RAISE EXCEPTION '0028 升级断言失败：0026 agreements 预置主档被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM agreement_versions v
                   JOIN agreements a ON a.id = v.agreement_id
                  WHERE a.code = 'register' AND v.version_no = 1
                    AND v.title = '0028升级协议' AND v.status = 'draft')
     OR NOT EXISTS (SELECT 1 FROM agreement_versions v
                     JOIN agreements a ON a.id = v.agreement_id
                    WHERE a.code = 'privacy' AND v.version_no = 1
                      AND v.status = 'published' AND v.published_at IS NOT NULL) THEN
    RAISE EXCEPTION '0028 升级断言失败：0026 agreement_versions 夹具数据被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_indexes
                  WHERE schemaname = 'public' AND tablename = 'agreement_versions'
                    AND indexname = 'ux_agreement_published'
                    AND indexdef LIKE '%WHERE (status = ''published''::text)%') THEN
    RAISE EXCEPTION '0028 升级断言失败：0026 ux_agreement_published 被改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'agreements', 'SELECT')
     OR has_table_privilege('b2b_app', 'agreements', 'INSERT')
     OR has_table_privilege('b2b_app', 'agreements', 'UPDATE')
     OR has_table_privilege('b2b_app', 'agreements', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'agreement_versions', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'agreement_versions', 'INSERT')
     OR has_table_privilege('b2b_app', 'agreement_versions', 'UPDATE')
     OR has_table_privilege('b2b_app', 'agreement_versions', 'DELETE')
     OR NOT has_column_privilege('b2b_app', 'agreement_versions', 'status', 'UPDATE')
     OR NOT has_column_privilege('b2b_app', 'agreement_versions', 'published_at', 'UPDATE')
     OR has_column_privilege('b2b_app', 'agreement_versions', 'title', 'UPDATE')
     OR has_column_privilege('b2b_app', 'agreement_versions', 'content_html', 'UPDATE')
     OR NOT has_table_privilege('b2b_ro', 'agreements', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'agreement_versions', 'SELECT')
     OR has_table_privilege('b2b_ro', 'agreement_versions', 'INSERT') THEN
    RAISE EXCEPTION '0028 升级断言失败：0026 协议表角色授权被改动';
  END IF;

  -- ---------------------------------------------------------------------------
  -- E) 0027 materials / material_groups 不变
  -- ---------------------------------------------------------------------------
  IF (SELECT count(*) FROM information_schema.columns
       WHERE table_schema = 'public' AND table_name = 'materials') <> 7
     OR (SELECT count(*) FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'material_groups') <> 5 THEN
    RAISE EXCEPTION '0028 升级断言失败：0027 materials / material_groups 列结构被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conrelid = 'materials'::regclass
                    AND conname = 'materials_kind_check'
                    AND pg_get_constraintdef(oid) LIKE '%video%')
     OR NOT EXISTS (SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'materials'::regclass
                       AND conname = 'materials_group_id_fkey'
                       AND pg_get_constraintdef(oid) LIKE '%ON DELETE SET NULL%')
     OR NOT EXISTS (SELECT 1 FROM pg_indexes
                     WHERE schemaname = 'public' AND tablename = 'materials'
                       AND indexname = 'ix_materials_group_created') THEN
    RAISE EXCEPTION '0028 升级断言失败：0027 materials 约束/索引被改动';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM materials m
                   JOIN material_groups g ON g.id = m.group_id
                  WHERE m.name = '0027升级入组素材' AND m.kind = 'video'
                    AND g.name = '0027升级分组') THEN
    RAISE EXCEPTION '0028 升级断言失败：0027 素材/分组夹具数据被改动';
  END IF;
  IF NOT has_table_privilege('b2b_app', 'materials', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'materials', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'materials', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'materials', 'DELETE')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'SELECT')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'INSERT')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'UPDATE')
     OR NOT has_table_privilege('b2b_app', 'material_groups', 'DELETE')
     OR NOT has_table_privilege('b2b_ro', 'materials', 'SELECT')
     OR NOT has_table_privilege('b2b_ro', 'material_groups', 'SELECT')
     OR has_table_privilege('b2b_ro', 'materials', 'INSERT')
     OR has_table_privilege('b2b_ro', 'material_groups', 'DELETE') THEN
    RAISE EXCEPTION '0028 升级断言失败：0027 素材/分组角色授权被改动';
  END IF;

  -- ---------------------------------------------------------------------------
  -- F) 数据快照守恒（0024–0027 八张表逐行内容不得被 0028 改写）
  -- ---------------------------------------------------------------------------
  IF to_regclass('public._0028_upgrade_snapshot') IS NULL THEN
    RAISE EXCEPTION '0028 升级断言失败：缺少升级前快照表 _0028_upgrade_snapshot';
  END IF;
  SELECT count(*) INTO v_expected FROM _0028_upgrade_snapshot;
  IF v_expected <> 7 THEN
    RAISE EXCEPTION '0028 升级断言失败：快照表应有 7 行（0024–0027 七张表），实际 %', v_expected;
  END IF;
  FOR r IN SELECT name, value FROM _0028_upgrade_snapshot ORDER BY name LOOP
    v_current := NULL;
    IF r.name = 'salespeople' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM salespeople t;
    ELSIF r.name = 'shop_settings' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM shop_settings t;
    ELSIF r.name = 'app_secrets' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.name)), '')
        INTO v_current FROM app_secrets t;
    ELSIF r.name = 'agreements' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM agreements t;
    ELSIF r.name = 'agreement_versions' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM agreement_versions t;
    ELSIF r.name = 'materials' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM materials t;
    ELSIF r.name = 'material_groups' THEN
      SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
        INTO v_current FROM material_groups t;
    ELSE
      RAISE EXCEPTION '0028 升级断言失败：快照表出现未知表 %', r.name;
    END IF;
    IF v_current IS DISTINCT FROM r.value THEN
      RAISE EXCEPTION '0028 升级断言失败：表 % 数据被 0028 改动（升级前 %，升级后 %）',
        r.name, r.value, v_current;
    END IF;
  END LOOP;

  -- ---------------------------------------------------------------------------
  -- G) 迁移不回填授权项（0024–0027 普通组与 0028 升级普通组均保持原值）
  -- ---------------------------------------------------------------------------
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0028升级普通组';
  IF v_perms IS NULL THEN
    RAISE EXCEPTION '0028 升级断言失败：缺少升级夹具「0028升级普通组」';
  END IF;
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0028 升级断言失败：存量权限组被扩权，实际 %', v_perms;
  END IF;
  SELECT permissions INTO v_perms FROM permission_groups WHERE name = '0027升级普通组';
  IF v_perms IS DISTINCT FROM ARRAY['order.view'] THEN
    RAISE EXCEPTION '0028 升级断言失败：0027 升级夹具权限组被改动，实际 %', v_perms;
  END IF;
END $$;
