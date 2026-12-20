-- =============================================================================
-- 0009 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0009_after_sales_refund_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0009 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE（23514 / 23505 / 23503）或布尔事实，不匹配错误文案。
--
-- 覆盖（对应 `0009_after_sales_refund.sql` 七项）：
--   T1 after_sales 增量列默认值 / 渠道配对 / 客诉标记 / 收货必填 / 关闭取消时间
--   T2 after_sale_items 提成冲减与回库成本字段约束
--   T3 refunds 线下必填 / 成功完成时间 / attempt 唯一 / 同售后单活跃互斥 / 外键
--   T4 refund_notifications 唯一键 / 结果闭集 / 外键
--   T5 order_coupons restored_cent 上限与三态一致
--   T6 ux_movements_after_sale_item 同一售后明细同 SKU 只回补一次
--   T7 after_sale_status_logs 事件非空 / 外键 / 只追加权限
--
-- 注意：断言在事务内执行，结束整体 ROLLBACK，不留测试数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text,
  p_sql      text,
  p_label    text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  v_state text;
BEGIN
  BEGIN
    EXECUTE p_sql;
  EXCEPTION WHEN OTHERS THEN
    GET STACKED DIAGNOSTICS v_state = RETURNED_SQLSTATE;
  END;

  v_state := COALESCE(v_state, '00000');
  IF v_state <> p_expected THEN
    RAISE EXCEPTION 'FAIL %: 期望 %, 实际 %', p_label, p_expected, v_state;
  END IF;
  RAISE NOTICE 'PASS % (%)', p_label, v_state;
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(
  p_actual boolean,
  p_label  text
) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RAISE NOTICE 'PASS %', p_label;
END $$;

-- ---------- 种子：客户 / 仓 / 规格 / 订单 / 售后 / 券 ----------
INSERT INTO users (openid) VALUES ('o_0009_customer');
INSERT INTO users (openid) VALUES ('o_0009_staff');

INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH000901' FROM users WHERE openid = 'o_0009_customer';

INSERT INTO customer_levels (name) VALUES ('0009断言等级');

INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status, cod_enabled)
SELECT i.id, l.id, '0009断言公司', '王五', '13900000909', 'approved', true
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH000901' AND l.name = '0009断言等级';

INSERT INTO warehouses (code, name) VALUES ('M4W', 'M4断言仓')
ON CONFLICT (code) DO NOTHING;

INSERT INTO categories (name) VALUES ('0009断言分类');
INSERT INTO products (code, name, category_id)
SELECT 'P000901', '0009断言商品', id FROM categories WHERE name = '0009断言分类';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU000901', '瓶' FROM products WHERE code = 'P000901';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU000902', '瓶' FROM products WHERE code = 'P000901';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
SELECT id, '箱', 12, 5200 FROM skus WHERE code = 'SKU000901';

INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
SELECT w.id, s.id, 100, 0, 325.00000000
FROM warehouses w CROSS JOIN skus s
WHERE w.code = 'M4W' AND s.code IN ('SKU000901', 'SKU000902');

INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 52000, 52000, now() + interval '30 minutes'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0009断言公司' AND w.code = 'M4W';

INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent, paid_cent,
   receiver, receiver_phone, receiver_address)
SELECT 'XS000901', q.id, c.id, u.id, 'self', q.warehouse_id,
       'cod', 'completed', 52000, 52000, 52000,
       '王五', '13900000909', '深圳市南山区0009'
FROM quotes q
JOIN customers c ON c.company_name = '0009断言公司'
JOIN users u ON u.openid = 'o_0009_customer'
WHERE q.customer_id = c.id;

INSERT INTO order_items
  (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
   factor_to_base, qty, base_qty, unit_price_cent, price_source,
   line_amount_cent, net_amount_cent)
SELECT o.id, s.id, su.id, '0009断言商品', '330ml*12', '箱',
       12, 10, 120, 5200, 'base', 52000, 52000
FROM orders o, skus s, sku_units su
WHERE o.order_no = 'XS000901' AND s.code = 'SKU000901' AND su.sku_id = s.id;

-- 售后单 1：客户自助，全部走默认值
INSERT INTO after_sales (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason)
SELECT 'AS000901', o.id, o.customer_id, 'return_refund', 'pending_review', 'customer', '破损'
FROM orders o WHERE o.order_no = 'XS000901';

-- 售后单 2：客服代客发起（客诉代发起）
INSERT INTO after_sales
  (after_sale_no, order_id, customer_id, kind, status, initiated_by, initiated_channel,
   is_complaint, reason, initiator_id)
SELECT 'AS000902', o.id, o.customer_id, 'refund_only', 'pending_review', 'staff', 'admin',
       true, '客诉补偿', u.id
FROM orders o CROSS JOIN users u
WHERE o.order_no = 'XS000901' AND u.openid = 'o_0009_staff';

INSERT INTO after_sale_items (after_sale_id, order_item_id, qty, refund_cent)
SELECT a.id, oi.id, 2, 10400
FROM after_sales a JOIN order_items oi ON oi.order_id = a.order_id
WHERE a.after_sale_no = 'AS000901';

-- 券与订单券（T5）
INSERT INTO coupons
  (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, valid_from, valid_to, status)
VALUES ('0009断言券', 'no_threshold', 2000, 0, 10, 9,
        now() - interval '1 day', now() + interval '30 days', 'active');
INSERT INTO coupon_instances (coupon_id, customer_id, status, source, claimed_at, expires_at)
SELECT c.id, cu.id, 'used', 'self', now(), now() + interval '30 days'
FROM coupons c CROSS JOIN customers cu
WHERE c.name = '0009断言券' AND cu.company_name = '0009断言公司';
INSERT INTO order_coupons (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
SELECT o.id, ci.id, ci.coupon_id, 2000, 2000, 1
FROM orders o
CROSS JOIN coupon_instances ci
JOIN coupons c ON c.id = ci.coupon_id
WHERE o.order_no = 'XS000901' AND c.name = '0009断言券';

-- ---------- T1 after_sales ----------
SELECT pg_temp.expect_true(
  (SELECT initiated_channel = 'miniprogram' AND is_complaint = false
          AND description = '' AND received_mismatch = false
          AND invoice_check_required = false AND closed_at IS NULL
     FROM after_sales WHERE after_sale_no = 'AS000901'),
  'T1a_customer_defaults'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO after_sales
    (after_sale_no, order_id, customer_id, kind, status, initiated_by, initiated_channel, reason)
  SELECT 'AS000911', o.id, o.customer_id, 'refund_only', 'pending_review',
         'customer', 'admin', '非法渠道'
  FROM orders o WHERE o.order_no = 'XS000901'
$sql$, 'T1b_customer_admin_channel_rejected');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO after_sales
    (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason)
  SELECT 'AS000912', o.id, o.customer_id, 'refund_only', 'pending_review',
         'staff', '缺渠道'
  FROM orders o WHERE o.order_no = 'XS000901'
$sql$, 'T1c_staff_missing_admin_channel_rejected');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO after_sales
    (after_sale_no, order_id, customer_id, kind, status, initiated_by, is_complaint, reason)
  SELECT 'AS000913', o.id, o.customer_id, 'refund_only', 'pending_review',
         'customer', true, '客户不能标记客诉'
  FROM orders o WHERE o.order_no = 'XS000901'
$sql$, 'T1d_customer_complaint_rejected');

SELECT pg_temp.expect_true(
  (SELECT initiated_channel = 'admin' AND is_complaint = true
     FROM after_sales WHERE after_sale_no = 'AS000902'),
  'T1e_staff_admin_complaint_allowed'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales
     SET received_at = now(), warehouse_id = (SELECT id FROM warehouses WHERE code = 'M4W'),
         received_by = NULL
   WHERE after_sale_no = 'AS000901'
$sql$, 'T1f_received_requires_receiver');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET status = 'closed' WHERE after_sale_no = 'AS000901'
$sql$, 'T1g_closed_requires_closed_at');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sales SET status = 'cancelled' WHERE after_sale_no = 'AS000901'
$sql$, 'T1h_cancelled_requires_cancelled_at');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sales
     SET received_at = now(),
         warehouse_id = (SELECT id FROM warehouses WHERE code = 'M4W'),
         received_by = (SELECT id FROM users WHERE openid = 'o_0009_staff')
   WHERE after_sale_no = 'AS000901'
$sql$, 'T1i_received_with_receiver_and_warehouse_allowed');

-- ---------- T2 after_sale_items ----------
SELECT pg_temp.expect_true(
  (SELECT commission_reversal_cent = 0 AND restock_unit_cost IS NULL AND restock_value = 0
     FROM after_sale_items WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')),
  'T2a_item_defaults'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sale_items SET commission_reversal_cent = -1
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T2b_commission_reversal_nonneg');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sale_items SET restock_unit_cost = -1
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T2c_restock_unit_cost_nonneg');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sale_items SET restock_value = -1
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T2d_restock_value_nonneg');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE after_sale_items SET restock_qty = 0, restock_unit_cost = 3.25, restock_value = 39
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T2e_restock_shape_zero_qty_no_value');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE after_sale_items
     SET received_qty = 2, restock_qty = 2, restock_unit_cost = 3.25, restock_value = 39,
         commission_reversal_cent = 400
   WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T2f_restock_snapshot_allowed');

-- ---------- T3 refunds ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, attempt_no)
  SELECT 'TK000901', a.order_id, a.id, 5000, 'wechat', 'failed', 'OR000901', 1
  FROM after_sales a WHERE a.after_sale_no = 'AS000901'
$sql$, 'T3a_failed_attempt_one_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no,
     attempt_no, previous_refund_id, refund_person, payee)
  SELECT 'TK000902', a.order_id, a.id, 5000, 'offline', 'processing', 'OR000902',
         2, r.id, '张三', '李四'
  FROM after_sales a
  JOIN refunds r ON r.refund_no = 'TK000901'
  WHERE a.after_sale_no = 'AS000901'
$sql$, 'T3b_offline_processing_with_target_allowed');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, attempt_no)
  SELECT 'TK000903', a.order_id, a.id, 100, 'wechat', 'unknown', 'OR000903', 3
  FROM after_sales a WHERE a.after_sale_no = 'AS000901'
$sql$, 'T3c_active_refund_unique_per_after_sale');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, attempt_no)
  SELECT 'TK000904', a.order_id, a.id, 100, 'wechat', 'failed', 'OR000904', 2
  FROM after_sales a WHERE a.after_sale_no = 'AS000901'
$sql$, 'T3d_attempt_no_unique_after_sale');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, attempt_no)
  SELECT 'TK000905', a.order_id, a.id, 100, 'offline', 'processing', 'OR000905', 1
  FROM after_sales a WHERE a.after_sale_no = 'AS000902'
$sql$, 'T3e_offline_requires_person_and_payee');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, attempt_no)
  SELECT 'TK000906', a.order_id, a.id, 100, 'wechat', 'processing', 'OR000906', 1
  FROM after_sales a WHERE a.after_sale_no = 'AS000902'
$sql$, 'T3f_wechat_processing_without_offline_fields_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE refunds SET status = 'succeeded', finished_at = NULL WHERE refund_no = 'TK000906'
$sql$, 'T3g_succeeded_requires_finished_at');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, attempt_no)
  SELECT 'TK000907', a.order_id, a.id, 100, 'wechat', 'failed', 'OR000907', 0
  FROM after_sales a WHERE a.after_sale_no = 'AS000902'
$sql$, 'T3h_attempt_no_positive');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO refunds
    (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no,
     attempt_no, previous_refund_id)
  SELECT 'TK000908', a.order_id, a.id, 100, 'wechat', 'failed', 'OR000908', 2, 999999999
  FROM after_sales a WHERE a.after_sale_no = 'AS000902'
$sql$, 'T3i_previous_refund_fk');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  UPDATE refunds SET voucher_file_id = 999999999 WHERE refund_no = 'TK000902'
$sql$, 'T3j_voucher_file_fk');

-- ---------- T4 refund_notifications ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO refund_notifications (notification_key, refund_id, out_refund_no, payload_sha256)
  SELECT 'RN0009-1', r.id, r.out_refund_no, repeat('a', 64)
  FROM refunds r WHERE r.refund_no = 'TK000901'
$sql$, 'T4a_notification_insert');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO refund_notifications (notification_key, out_refund_no, payload_sha256)
  VALUES ('RN0009-1', 'OR000901', repeat('b', 64))
$sql$, 'T4b_notification_key_unique');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO refund_notifications (notification_key, out_refund_no, payload_sha256, result)
  VALUES ('RN0009-2', 'OR000901', repeat('c', 64), 'ok')
$sql$, 'T4c_notification_result_closed_set');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO refund_notifications (notification_key, refund_id, out_refund_no, payload_sha256)
  VALUES ('RN0009-3', 999999999, 'OR000901', repeat('d', 64))
$sql$, 'T4d_notification_refund_fk');

-- ---------- T5 order_coupons ----------
SELECT pg_temp.expect_true(
  (SELECT restored_cent = 0 AND restored_status IS NULL AND restored_at IS NULL
     FROM order_coupons WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000901')),
  'T5a_order_coupon_defaults'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE order_coupons SET restored_cent = -1
   WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000901')
$sql$, 'T5b_restored_nonneg');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE order_coupons SET restored_cent = 2001
   WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000901')
$sql$, 'T5c_restored_cap');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE order_coupons SET restored_cent = 100, restored_status = 'available', restored_at = now()
   WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000901')
$sql$, 'T5e_restored_full_shape_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE order_coupons SET restored_cent = 0, restored_status = 'available', restored_at = now()
   WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000901')
$sql$, 'T5f_restored_shape_zero_with_status');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE order_coupons SET restored_cent = 100, restored_status = 'void', restored_at = now()
   WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000901')
$sql$, 'T5g_restored_status_closed_set');

-- ---------- T6 ux_movements_after_sale_item ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'return_in', 12, 'after_sale_item', asi.id
  FROM warehouses w CROSS JOIN skus s CROSS JOIN after_sale_items asi
  WHERE w.code = 'M4W' AND s.code = 'SKU000901'
    AND asi.after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T6a_after_sale_return_in_once');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'return_in', 12, 'after_sale_item', asi.id
  FROM warehouses w CROSS JOIN skus s CROSS JOIN after_sale_items asi
  WHERE w.code = 'M4W' AND s.code = 'SKU000901'
    AND asi.after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T6b_after_sale_return_in_duplicate_rejected');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT w.id, s.id, 'return_in', 12, 'after_sale_item', asi.id
  FROM warehouses w CROSS JOIN skus s CROSS JOIN after_sale_items asi
  WHERE w.code = 'M4W' AND s.code = 'SKU000902'
    AND asi.after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = 'AS000901')
$sql$, 'T6c_after_sale_return_in_other_sku_allowed');

-- ---------- T7 after_sale_status_logs ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO after_sale_status_logs (after_sale_id, from_status, to_status, event)
  SELECT id, NULL, 'pending_review', 'submitted'
  FROM after_sales WHERE after_sale_no = 'AS000901'
$sql$, 'T7a_status_log_insert');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO after_sale_status_logs (after_sale_id, to_status, event)
  SELECT id, 'pending_review', '   '
  FROM after_sales WHERE after_sale_no = 'AS000901'
$sql$, 'T7b_status_log_event_non_blank');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO after_sale_status_logs (after_sale_id, to_status, event)
  VALUES (999999999, 'pending_review', 'submitted')
$sql$, 'T7c_status_log_after_sale_fk');

SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'after_sale_status_logs', 'INSERT')
  AND has_table_privilege('b2b_app', 'after_sale_status_logs', 'SELECT')
  AND NOT has_table_privilege('b2b_app', 'after_sale_status_logs', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'after_sale_status_logs', 'DELETE'),
  'T7d_status_log_append_only_for_app'
);

ROLLBACK;

\echo ALL 0009 ASSERTIONS PASSED
