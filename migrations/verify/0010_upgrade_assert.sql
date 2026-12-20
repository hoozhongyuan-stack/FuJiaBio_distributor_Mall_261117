-- =============================================================================
-- 0010 升级路径断言（0009 升级库只应用 0010）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0010_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0010 UPGRADE ASSERTIONS PASSED。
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
  IF v_count <> 10 THEN
    RAISE EXCEPTION '0010 升级断言失败：schema_migrations 应为 10 行，实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10' THEN
    RAISE EXCEPTION '0010 升级断言失败：版本应连续为 1..10，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 10)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 10)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0010 升级断言失败：版本 10 登记时间早于历史版本';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_reviewed_pair'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_reviewed_status'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_rejected_reason'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_review_clears_pending'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_complaint_initiator'
  ) THEN
    RAISE EXCEPTION '0010 升级断言失败：缺少售后审核约束';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ix_after_sales_customer_created'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ix_after_sale_items_order_item'
  ) THEN
    RAISE EXCEPTION '0010 升级断言失败：缺少售后列表/占用索引';
  END IF;

  -- P2-3 兼容核对：历史已审核/驳回行必须成对具备审核人与时间
  SELECT count(*) INTO v_count
    FROM after_sales
   WHERE status IN ('approved', 'awaiting_goods', 'rejected')
     AND (reviewed_by IS NULL OR reviewed_at IS NULL);
  IF v_count > 0 THEN
    RAISE EXCEPTION '0010 升级兼容失败：% 行已审核售后缺审核人/时间', v_count;
  END IF;

  -- 旧 M4-02 种子行（如有）不应被 0010 改写
  IF EXISTS (
    SELECT 1 FROM after_sales
     WHERE after_sale_no = 'AS0009UP'
       AND (initiated_channel <> 'admin'
            OR status <> 'pending_review'
            OR reason <> '升级回填测试')
  ) THEN
    RAISE EXCEPTION '0010 升级断言失败：旧种子行 AS0009UP 被改写';
  END IF;
END $$;

\echo ALL 0010 UPGRADE ASSERTIONS PASSED
