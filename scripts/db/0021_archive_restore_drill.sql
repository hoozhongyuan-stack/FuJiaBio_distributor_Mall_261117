-- =============================================================================
-- 0021 归档恢复演练（M5-05 / D-M5-15 / G5-6）
--
-- 口径：归档只追加冷表与批次，**不物理删除热表数据**；恢复/回滚只做演练脚本与断言，
-- 不做自动删除。本脚本只读校验「冷表快照 ↔ 热表现状」一致性与可恢复性，不执行任何
-- DELETE / UPDATE / INSERT 到业务表，可在任意时点重复执行。
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f scripts/db/0021_archive_restore_drill.sql
-- =============================================================================
\set ON_ERROR_STOP on

DO $$
DECLARE
  v_orders_archived bigint;
  v_orders_missing  bigint;
  v_orders_mismatch bigint;
  v_orders_paid_archived bigint;
  v_orders_paid_hot bigint;
  v_stock_archived bigint;
  v_stock_missing  bigint;
  v_stock_mismatch bigint;
  v_stock_amount_archived numeric(28,8);
  v_stock_amount_hot numeric(28,8);
BEGIN
  SELECT count(*) INTO v_orders_archived FROM archived_orders;
  SELECT count(*) INTO v_orders_missing
    FROM archived_orders a LEFT JOIN orders o ON o.id = a.order_id
   WHERE o.id IS NULL;
  SELECT count(*) INTO v_orders_mismatch
    FROM archived_orders a
    JOIN orders o ON o.id = a.order_id
    LEFT JOIN customers c ON c.id = o.customer_id
    LEFT JOIN warehouses w ON w.id = o.warehouse_id
   WHERE a.order_no <> o.order_no
      OR a.customer_id <> o.customer_id
      OR a.customer_name <> COALESCE(c.company_name, '')
      OR a.salesperson_id IS DISTINCT FROM o.salesperson_id
      OR a.warehouse_id <> o.warehouse_id
      OR a.warehouse_code <> COALESCE(w.code, '')
      OR a.warehouse_name <> COALESCE(w.name, '')
      OR a.status <> o.status
      OR a.payment_method <> o.payment_method
      OR a.goods_amount_cent <> o.goods_amount_cent
      OR a.discount_cent <> o.discount_cent
      OR a.payable_cent <> o.payable_cent
      OR a.paid_cent <> o.paid_cent
      OR a.collected_cent <> o.collected_cent
      OR a.refunded_cent <> o.refunded_cent
      OR a.placed_at <> o.placed_at
      OR a.closed_reason IS DISTINCT FROM o.closed_reason;
  SELECT COALESCE(SUM(a.paid_cent), 0) INTO v_orders_paid_archived FROM archived_orders a;
  SELECT COALESCE(SUM(o.paid_cent), 0) INTO v_orders_paid_hot
    FROM archived_orders a JOIN orders o ON o.id = a.order_id;

  IF v_orders_missing <> 0 THEN
    RAISE EXCEPTION '恢复演练失败：% 条订单冷表行在热表不存在（恢复目标缺失）', v_orders_missing;
  END IF;
  IF v_orders_mismatch <> 0 THEN
    RAISE EXCEPTION '恢复演练失败：% 条订单冷表与热表逐字段不一致', v_orders_mismatch;
  END IF;
  IF v_orders_paid_archived <> v_orders_paid_hot THEN
    RAISE EXCEPTION '恢复演练失败：订单实付合计不一致（冷 % / 热 %）',
      v_orders_paid_archived, v_orders_paid_hot;
  END IF;

  SELECT count(*) INTO v_stock_archived FROM archived_stock_movements;
  SELECT count(*) INTO v_stock_missing
    FROM archived_stock_movements a LEFT JOIN stock_movements m ON m.id = a.movement_id
   WHERE m.id IS NULL;
  SELECT count(*) INTO v_stock_mismatch
    FROM archived_stock_movements a
    JOIN stock_movements m ON m.id = a.movement_id
    LEFT JOIN warehouses w ON w.id = m.warehouse_id
    LEFT JOIN skus s ON s.id = m.sku_id
    LEFT JOIN products p ON p.id = s.product_id
   WHERE a.warehouse_id <> m.warehouse_id
      OR a.warehouse_code <> COALESCE(w.code, '')
      OR a.warehouse_name <> COALESCE(w.name, '')
      OR a.sku_id <> m.sku_id
      OR a.sku_code <> COALESCE(s.code, '')
      OR a.product_name <> COALESCE(p.name, '')
      OR a.kind <> m.kind
      OR a.qty_delta <> m.qty_delta
      OR a.reserved_delta <> m.reserved_delta
      OR a.unit_cost IS DISTINCT FROM m.unit_cost
      OR a.amount_delta IS DISTINCT FROM m.amount_delta
      OR a.ref_type IS DISTINCT FROM m.ref_type
      OR a.ref_id IS DISTINCT FROM m.ref_id
      OR a.ref_no IS DISTINCT FROM m.ref_no
      OR a.reason IS DISTINCT FROM m.reason
      OR a.created_at <> m.created_at;
  SELECT COALESCE(SUM(a.amount_delta), 0) INTO v_stock_amount_archived FROM archived_stock_movements a;
  SELECT COALESCE(SUM(m.amount_delta), 0) INTO v_stock_amount_hot
    FROM archived_stock_movements a JOIN stock_movements m ON m.id = a.movement_id;

  IF v_stock_missing <> 0 THEN
    RAISE EXCEPTION '恢复演练失败：% 条库存流水冷表行在热表不存在（恢复目标缺失）', v_stock_missing;
  END IF;
  IF v_stock_mismatch <> 0 THEN
    RAISE EXCEPTION '恢复演练失败：% 条库存流水冷表与热表逐字段不一致', v_stock_mismatch;
  END IF;
  IF v_stock_amount_archived <> v_stock_amount_hot THEN
    RAISE EXCEPTION '恢复演练失败：库存流水金额合计不一致（冷 % / 热 %）',
      v_stock_amount_archived, v_stock_amount_hot;
  END IF;

  RAISE NOTICE '归档恢复演练通过：订单冷表 % 行（实付合计 % 分）、库存流水冷表 % 行（金额合计 %）均与热表一致；热表数据未被删除，未执行任何恢复/删除写入。',
    v_orders_archived, v_orders_paid_archived, v_stock_archived, v_stock_amount_archived;
END $$;
