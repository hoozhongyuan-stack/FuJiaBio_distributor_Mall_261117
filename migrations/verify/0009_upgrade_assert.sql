-- =============================================================================
-- 0009 升级路径断言（0008 升级库只应用 0009）
--
-- 用法（在**已从 0008 升级到 0009** 的库上执行）：
--   psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0009_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0009 UPGRADE ASSERTIONS PASSED。
--
-- 与 0009_after_sales_refund_assert.sql 的分工：
--   本文件只验证「升级路径没有重放历史迁移、也没有漏掉 0009」，并核对 0009 的
--   新增列 / 约束 / 索引 / 只追加表存在；约束行为由 0009_after_sales_refund_assert.sql 覆盖。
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
  v_nine     bigint;
  v_order    boolean;
  v_col      bigint;
BEGIN
  -- 1) 行数与版本闭集
  SELECT count(*) INTO v_count FROM schema_migrations;
  IF v_count <> 9 THEN
    RAISE EXCEPTION '0009 升级断言失败：schema_migrations 应为 9 行，实际 %', v_count;
  END IF;

  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions
    FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9' THEN
    RAISE EXCEPTION '0009 升级断言失败：版本应连续为 1..9，实际 %', COALESCE(v_versions, '<空>');
  END IF;

  -- 2) 0009 只登记一次，且不早于历史版本
  SELECT count(*) INTO v_nine FROM schema_migrations WHERE version = 9;
  IF v_nine <> 1 THEN
    RAISE EXCEPTION '0009 升级断言失败：版本 9 应恰好登记 1 次，实际 %', v_nine;
  END IF;

  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 9)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 9)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0009 升级断言失败：版本 9 的登记时间早于历史版本，疑似绕过执行器';
  END IF;

  -- 3) 售后 / 退款 / 券回退 关键列存在
  SELECT count(*) INTO v_col
    FROM information_schema.columns
   WHERE table_schema = 'public'
     AND (table_name, column_name) IN (
       ('after_sales', 'description'),
       ('after_sales', 'initiated_channel'),
       ('after_sales', 'is_complaint'),
       ('after_sales', 'warehouse_id'),
       ('after_sales', 'received_by'),
       ('after_sales', 'received_remark'),
       ('after_sales', 'received_mismatch'),
       ('after_sales', 'invoice_check_required'),
       ('after_sales', 'cancelled_at'),
       ('after_sales', 'closed_at'),
       ('after_sale_items', 'commission_reversal_cent'),
       ('after_sale_items', 'restock_unit_cost'),
       ('after_sale_items', 'restock_value'),
       ('refunds', 'attempt_no'),
       ('refunds', 'previous_refund_id'),
       ('refunds', 'initiated_by'),
       ('refunds', 'refund_person'),
       ('refunds', 'payee'),
       ('refunds', 'voucher_file_id'),
       ('refunds', 'offline_paid_date'),
       ('refunds', 'remark'),
       ('refunds', 'confirmed_by'),
       ('refunds', 'confirmed_at'),
       ('refunds', 'updated_at'),
       ('order_coupons', 'restored_cent'),
       ('order_coupons', 'restored_status'),
       ('order_coupons', 'restored_at')
     );
  IF v_col <> 27 THEN
    RAISE EXCEPTION '0009 升级断言失败：应有 27 个关键新增列，实际 %', v_col;
  END IF;

  -- 3b) 0009 唯一的数据改写：旧 staff 行渠道回填为 admin；其他字段不变
  IF EXISTS (
    SELECT 1 FROM after_sales
     WHERE initiated_by = 'staff' AND initiated_channel <> 'admin'
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：存在 staff 发起但渠道未回填 admin 的售后行';
  END IF;

  IF EXISTS (
    SELECT 1 FROM after_sales
     WHERE after_sale_no = 'AS0009UP'
       AND (initiated_channel <> 'admin'
            OR status <> 'pending_review'
            OR reason <> '升级回填测试')
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：升级种子行 AS0009UP 的渠道回填错误或其它字段被改写';
  END IF;

  -- 3c) M3-09 待办退款行（after_sale_id NULL, pending）升级后保持兼容
  IF EXISTS (
    SELECT 1 FROM refunds
     WHERE refund_no = 'TK0009UP'
       AND (status <> 'pending'
            OR channel <> 'wechat'
            OR attempt_no <> 1
            OR after_sale_id IS NOT NULL)
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：M3-09 待办退款行 TK0009UP 未保持 pending/attempt_no=1 原语义';
  END IF;

  -- 4) 新表存在
  IF to_regclass('public.refund_notifications') IS NULL
     OR to_regclass('public.after_sale_status_logs') IS NULL THEN
    RAISE EXCEPTION '0009 升级断言失败：缺少 refund_notifications 或 after_sale_status_logs';
  END IF;

  -- 5) 关键约束与索引存在
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_channel_pair'
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：缺少 ck_after_sale_channel_pair';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'refunds'::regclass
       AND conname = 'ck_refunds_offline_target'
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：缺少 ck_refunds_offline_target';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'order_coupons'::regclass
       AND conname = 'ck_order_coupon_restored_cap'
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：缺少 ck_order_coupon_restored_cap';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public'
       AND indexname = 'ux_refunds_active_after_sale'
  ) OR NOT EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public'
       AND indexname = 'ux_movements_after_sale_item'
  ) THEN
    RAISE EXCEPTION '0009 升级断言失败：缺少退款活跃互斥索引或售后回补幂等索引';
  END IF;

  -- 6) 只追加表对运行账号不可改删
  IF has_table_privilege('b2b_app', 'after_sale_status_logs', 'UPDATE')
     OR has_table_privilege('b2b_app', 'after_sale_status_logs', 'DELETE') THEN
    RAISE EXCEPTION '0009 升级断言失败：after_sale_status_logs 对 b2b_app 仍可 UPDATE/DELETE';
  END IF;
END $$;

\echo ALL 0009 UPGRADE ASSERTIONS PASSED
