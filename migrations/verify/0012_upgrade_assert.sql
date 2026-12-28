-- =============================================================================
-- 0012 升级路径断言（0011 升级库只应用 0012）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0012_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0012 UPGRADE ASSERTIONS PASSED。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

DO $$
DECLARE
  v_count    bigint;
  v_versions text;
  v_order    boolean;
BEGIN
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 12 THEN
    RAISE EXCEPTION '0012 升级断言失败：schema_migrations 应为 12 行，实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12' THEN
    RAISE EXCEPTION '0012 升级断言失败：版本应连续为 1..12，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 12)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 12)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0012 升级断言失败：版本 12 登记时间早于历史版本';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'refunds'::regclass
       AND conname = 'ck_refunds_fail_reason_not_blank'
  ) THEN
    RAISE EXCEPTION '0012 升级断言失败：缺少退款失败原因非空约束';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'refund_notifications'::regclass
       AND conname = 'ck_refund_notifications_processed_shape'
  ) THEN
    RAISE EXCEPTION '0012 升级断言失败：缺少退款通知处理形状约束';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ix_refunds_order_created'
  ) THEN
    RAISE EXCEPTION '0012 升级断言失败：缺少退款按订单查询索引';
  END IF;

  -- 兼容核对：历史数据不得违反新约束（否则需要先人工处理）
  SELECT count(*) INTO v_count
    FROM refunds
   WHERE fail_reason IS NOT NULL AND btrim(fail_reason) = '';
  IF v_count > 0 THEN
    RAISE EXCEPTION '0012 升级兼容失败：% 行退款失败原因为空白', v_count;
  END IF;

  SELECT count(*) INTO v_count
    FROM refund_notifications
   WHERE (result = 'received') <> (processed_at IS NULL);
  IF v_count > 0 THEN
    RAISE EXCEPTION '0012 升级兼容失败：% 行退款通知处理形状不一致', v_count;
  END IF;
END $$;

\echo ALL 0012 UPGRADE ASSERTIONS PASSED
