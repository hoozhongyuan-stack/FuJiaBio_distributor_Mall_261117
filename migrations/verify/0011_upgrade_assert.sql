-- =============================================================================
-- 0011 升级路径断言（0010 升级库只应用 0011）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0011_upgrade_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0011 UPGRADE ASSERTIONS PASSED。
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
  IF v_count <> 11 THEN
    RAISE EXCEPTION '0011 升级断言失败：schema_migrations 应为 11 行，实际 %', v_count;
  END IF;
  SELECT string_agg(version::text, ',' ORDER BY version) INTO v_versions FROM schema_migrations;
  IF v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11' THEN
    RAISE EXCEPTION '0011 升级断言失败：版本应连续为 1..11，实际 %', COALESCE(v_versions, '<空>');
  END IF;
  SELECT (SELECT applied_at FROM schema_migrations WHERE version = 11)
         >= (SELECT max(applied_at) FROM schema_migrations WHERE version < 11)
    INTO v_order;
  IF v_order IS DISTINCT FROM true THEN
    RAISE EXCEPTION '0011 升级断言失败：版本 11 登记时间早于历史版本';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sales'::regclass
       AND conname = 'ck_after_sale_return_received'
  ) THEN
    RAISE EXCEPTION '0011 升级断言失败：缺少售后退货收货约束';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'after_sale_items'::regclass
       AND conname = 'ck_asi_restock_cost_required'
  ) THEN
    RAISE EXCEPTION '0011 升级断言失败：缺少售后回库成本约束';
  END IF;

  -- 兼容核对：历史数据不得违反新约束（否则需要先人工处理）
  SELECT count(*) INTO v_count
    FROM after_sales
   WHERE kind = 'return_refund'
     AND status IN ('refund_pending', 'refunding', 'refunded', 'closed')
     AND (received_at IS NULL OR received_by IS NULL OR warehouse_id IS NULL);
  IF v_count > 0 THEN
    RAISE EXCEPTION '0011 升级兼容失败：% 行退货退款已进入退款态但缺收货信息', v_count;
  END IF;

  SELECT count(*) INTO v_count
    FROM after_sale_items
   WHERE restock_qty > 0
     AND (restock_unit_cost IS NULL OR restock_value <= 0);
  IF v_count > 0 THEN
    RAISE EXCEPTION '0011 升级兼容失败：% 行可回库明细缺成本单价/回库金额', v_count;
  END IF;
END $$;

\echo ALL 0011 UPGRADE ASSERTIONS PASSED
