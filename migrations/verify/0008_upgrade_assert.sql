-- =============================================================================
-- 0008 升级路径断言（0007 升级库只应用 0008）
--
-- 用法（在**已从 0007 升级到 0008** 的库上执行）：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0008_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0008 UPGRADE ASSERTIONS PASSED。
--
-- 与 0008_notification_nodes_assert.sql 的分工：
--   本文件只验证「升级路径没有重放历史迁移、也没有漏掉 0008」，
--   约束行为由 0008_notification_nodes_assert.sql 覆盖。
-- 注意：断言只读，不开事务写数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
  v_eight    bigint;
  v_order    boolean;
  v_check    text;
BEGIN
  -- 1) 行数与版本闭集
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 8 THEN
    RAISE EXCEPTION '0008 升级断言失败：schema_migrations 应为 8 行，实际 %', v_count;
  END IF;

  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions
    FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8' THEN
    RAISE EXCEPTION '0008 升级断言失败：版本应连续为 1..8，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- 2) 0008 只登记一次，且不早于历史版本
  SELECT count(*) INTO v_eight FROM schema_migrations WHERE version = 8;
  IF v_eight <> 1 THEN
    RAISE EXCEPTION '0008 升级断言失败：版本 8 应恰好登记 1 次，实际 %', v_eight;
  END IF;

  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 8)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 8)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0008 升级断言失败：版本 8 的登记时间早于历史版本，疑似绕过执行器';
  END IF;

  -- 3) 版本号与结构对得上：旧内联 CHECK 已移除 + 具名约束含新旧节点 + 注释
  IF EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'notifications'::regclass
       AND conname = 'notifications_node_check'
  ) THEN
    RAISE EXCEPTION '0008 升级断言失败：旧 notifications_node_check 仍存在';
  END IF;

  SELECT pg_get_constraintdef(oid) INTO v_check
    FROM pg_constraint
   WHERE conrelid = 'notifications'::regclass
     AND conname = 'ck_notifications_node';
  IF v_check IS NULL
     OR v_check NOT ILIKE '%order_submitted%'
     OR v_check NOT ILIKE '%payment_succeeded%'
     OR v_check NOT ILIKE '%outbound_created%'
     OR v_check NOT ILIKE '%delivery_started%'
     OR v_check NOT ILIKE '%order_signed%' THEN
    RAISE EXCEPTION '0008 升级断言失败：ck_notifications_node 缺失或闭集不完整';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_description d
     WHERE d.objoid = 'notifications'::regclass
       AND d.objsubid = (SELECT attnum FROM pg_attribute
                          WHERE attrelid = 'notifications'::regclass
                            AND attname = 'node')
       AND d.description LIKE '%delivery_started%'
       AND d.description LIKE '%order_signed%'
  ) THEN
    RAISE EXCEPTION '0008 升级断言失败：notifications.node 注释缺失或不含节点 5/6';
  END IF;

  -- 4) 旧值兼容：升级前的历史通知行必须仍落在新闭集内
  IF EXISTS (
    SELECT 1 FROM notifications
     WHERE node NOT IN (
       'order_submitted','payment_succeeded','outbound_created',
       'delivery_started','order_signed')
  ) THEN
    RAISE EXCEPTION '0008 升级断言失败：notifications 存在闭集外的 node';
  END IF;
END $$;

\echo ALL 0008 UPGRADE ASSERTIONS PASSED
