-- =============================================================================
-- 0006 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0006_fulfillment_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0006 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE（23514 / 23505 / 23503）或布尔事实，不匹配错误文案
--       （locale 不同会失效）。
--
-- 覆盖（对应 `0006_fulfillment.sql` 六项）：
--   T1 return_inbounds.source 增加 delivery_rejected + 关联字段成对 + 一任务一张
--   T2 delivery_note_versions.snapshot / page_total
--   T3 delivery_notes.outbound_id 外键与一出一送
--   T4 shop_settings 打印参数默认值与上下界
--   T5 order_items.delivery_fee_cent 单位费口径（注释 + 非负）
--   T6 paper_receipts.note_version_id 外键与既有唯一键不被破坏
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

-- ---------- 种子：客户 / 仓库 / 报价 / 订单 / 出库 / 送货单 / 配送任务 ----------
INSERT INTO users (openid) VALUES ('o_0006_customer');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH000601' FROM users WHERE openid = 'o_0006_customer';

INSERT INTO customer_levels (name) VALUES ('0006断言等级');

INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status, online_pay_enabled)
SELECT i.id, l.id, '0006断言公司', '王五', '13900000606', 'approved', true
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH000601' AND l.name = '0006断言等级';

INSERT INTO warehouses (code, name) VALUES ('M3W', 'M3断言仓')
ON CONFLICT (code) DO NOTHING;

INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at, version_hash)
SELECT c.id, 'self', w.id, 100000, 100000, now() + interval '30 minutes', v.hash
FROM customers c CROSS JOIN warehouses w
CROSS JOIN (VALUES ('hash-0006-1'), ('hash-0006-2'), ('hash-0006-3')) AS v(hash)
WHERE c.company_name = '0006断言公司' AND w.code = 'M3W';

INSERT INTO orders
  (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
   payment_method, status, goods_amount_cent, payable_cent,
   receiver, receiver_phone, receiver_address)
SELECT o_no, q.id, c.id, u.id, 'self', q.warehouse_id,
       'cod', 'pending_outbound', q.goods_amount_cent, q.payable_cent,
       '王五', '13900000606', '深圳市南山区0006'
FROM (VALUES ('XS000601', 'hash-0006-1'), ('XS000602', 'hash-0006-2'), ('XS000603', 'hash-0006-3')) AS o(o_no, hash)
JOIN quotes q ON q.version_hash = o.hash
JOIN customers c ON c.company_name = '0006断言公司'
JOIN users u ON u.openid = 'o_0006_customer';

INSERT INTO outbounds (outbound_no, order_id, warehouse_id)
SELECT 'CK000601', o.id, o.warehouse_id FROM orders o WHERE o.order_no = 'XS000601';

INSERT INTO delivery_notes (note_no, order_id)
SELECT 'SH000601', id FROM orders WHERE order_no = 'XS000601';
INSERT INTO delivery_notes (note_no, order_id)
SELECT 'SH000602', id FROM orders WHERE order_no = 'XS000602';
INSERT INTO delivery_notes (note_no, order_id)
SELECT 'SH000603', id FROM orders WHERE order_no = 'XS000603';

INSERT INTO delivery_note_versions (note_id, version_no, status)
SELECT id, 1, 'active' FROM delivery_notes WHERE note_no = 'SH000601';

INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
SELECT 'PS000601', o.id, o.warehouse_id, 'pending_assign' FROM orders o WHERE o.order_no = 'XS000602';
INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
SELECT 'PS000602', o.id, o.warehouse_id, 'pending_assign' FROM orders o WHERE o.order_no = 'XS000603';

INSERT INTO cancellations (cancel_no, order_id, status, reason)
SELECT 'QX000601', id, 'awaiting_return', '0006断言取消' FROM orders WHERE order_no = 'XS000601';

-- 单品行（T5 用）
INSERT INTO categories (name) VALUES ('0006断言分类');
INSERT INTO products (code, name, category_id)
SELECT 'P000601', '0006断言商品', id FROM categories WHERE name = '0006断言分类';
INSERT INTO skus (product_id, code, base_unit)
SELECT id, 'SKU000601', '瓶' FROM products WHERE code = 'P000601';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
SELECT id, '箱', 12, 1200 FROM skus WHERE code = 'SKU000601';

-- ---------- T1 拒收退回来源 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO return_inbounds (inbound_no, source, delivery_task_id, order_id, warehouse_id)
  SELECT 'RT000601', 'delivery_rejected', t.id, t.order_id, t.warehouse_id
  FROM delivery_tasks t WHERE t.task_no = 'PS000601'
$sql$, 'T1a_rejected_source_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO return_inbounds (inbound_no, source, order_id, warehouse_id)
  SELECT 'RT000602', 'delivery_rejected', t.order_id, t.warehouse_id
  FROM delivery_tasks t WHERE t.task_no = 'PS000602'
$sql$, 'T1b_rejected_requires_delivery_task');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO return_inbounds (inbound_no, source, cancellation_id, delivery_task_id, order_id, warehouse_id)
  SELECT 'RT000603', 'delivery_rejected', c.id, t.id, t.order_id, t.warehouse_id
  FROM delivery_tasks t CROSS JOIN cancellations c
  WHERE t.task_no = 'PS000602' AND c.cancel_no = 'QX000601'
$sql$, 'T1c_rejected_forbids_cancellation');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO return_inbounds (inbound_no, source, delivery_task_id, order_id, warehouse_id)
  SELECT 'RT000604', 'delivery_rejected', t.id, t.order_id, t.warehouse_id
  FROM delivery_tasks t WHERE t.task_no = 'PS000601'
$sql$, 'T1d_one_rejected_per_task');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO return_inbounds (inbound_no, source, delivery_task_id, order_id, warehouse_id)
  SELECT 'RT000605', 'delivery_shortage', t.id, t.order_id, t.warehouse_id
  FROM delivery_tasks t WHERE t.task_no = 'PS000602'
$sql$, 'T1e_legacy_shortage_source_still_accepted');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO return_inbounds (inbound_no, source, cancellation_id, order_id, warehouse_id)
  SELECT 'RT000606', 'cancel_after_outbound', c.id, c.order_id, o.warehouse_id
  FROM cancellations c JOIN orders o ON o.id = c.order_id
  WHERE c.cancel_no = 'QX000601'
$sql$, 'T1f_legacy_cancel_source_still_accepted');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO return_inbounds (inbound_no, source, order_id, warehouse_id)
  SELECT 'RT000607', 'other', o.id, o.warehouse_id FROM orders o WHERE o.order_no = 'XS000601'
$sql$, 'T1g_source_closed_set');

SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ux_return_inbounds_rejected'
       AND indexdef ILIKE '%UNIQUE INDEX%' AND indexdef ILIKE '%WHERE (source%'
  ),
  'T1h_rejected_index_is_partial_unique'
);

-- ---------- T2 版本快照与页数 ----------
SELECT pg_temp.expect_true(
  (SELECT is_nullable = 'NO' AND column_default LIKE '''{}''::jsonb'
     FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'delivery_note_versions'
      AND column_name = 'snapshot'),
  'T2a_snapshot_not_null_with_empty_default'
);

SELECT pg_temp.expect_true(
  (SELECT is_nullable = 'NO' AND column_default = '1'
     FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'delivery_note_versions'
      AND column_name = 'page_total'),
  'T2b_page_total_default_one'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO delivery_note_versions (note_id, version_no, page_total)
  SELECT id, 1, 0 FROM delivery_notes WHERE note_no = 'SH000602'
$sql$, 'T2c_page_total_must_be_positive');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO delivery_note_versions (note_id, version_no, snapshot, page_total)
  SELECT id, 1, '{"receiver":"王五","lines":2}'::jsonb, 2
  FROM delivery_notes WHERE note_no = 'SH000602'
$sql$, 'T2d_snapshot_write');

SELECT pg_temp.expect_true(
  (SELECT v.snapshot ->> 'receiver' = '王五' AND v.page_total = 2
     FROM delivery_note_versions v JOIN delivery_notes n ON n.id = v.note_id
    WHERE n.note_no = 'SH000602' AND v.version_no = 1),
  'T2e_snapshot_readable'
);

-- ---------- T3 送货单 ↔ 出库单 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE delivery_notes
     SET outbound_id = (SELECT id FROM outbounds WHERE outbound_no = 'CK000601')
   WHERE note_no = 'SH000601'
$sql$, 'T3a_outbound_link');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  UPDATE delivery_notes SET outbound_id = 999999999 WHERE note_no = 'SH000602'
$sql$, 'T3b_outbound_must_exist');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  UPDATE delivery_notes
     SET outbound_id = (SELECT id FROM outbounds WHERE outbound_no = 'CK000601')
   WHERE note_no = 'SH000602'
$sql$, 'T3c_one_note_per_outbound');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE delivery_notes SET outbound_id = NULL WHERE note_no = 'SH000603'
$sql$, 'T3d_null_outbound_allowed');

-- ---------- T4 打印参数 ----------
SELECT pg_temp.expect_true(
  (SELECT print_lines_per_page = 12 AND print_margin_mm = 12 AND print_footer_note = ''
     FROM shop_settings WHERE id = 1),
  'T4a_print_settings_defaults'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE shop_settings SET print_lines_per_page = 0 WHERE id = 1
$sql$, 'T4b_lines_lower_bound');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE shop_settings SET print_lines_per_page = 41 WHERE id = 1
$sql$, 'T4c_lines_upper_bound');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE shop_settings SET print_margin_mm = -1 WHERE id = 1
$sql$, 'T4d_margin_lower_bound');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE shop_settings SET print_margin_mm = 31 WHERE id = 1
$sql$, 'T4e_margin_upper_bound');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE shop_settings
     SET print_lines_per_page = 40, print_margin_mm = 0, print_footer_note = '0006页脚'
   WHERE id = 1
$sql$, 'T4f_bounds_accept_edges');

-- ---------- T5 配送费口径（单位费，D-M3-07） ----------
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_description d
     WHERE d.objoid = 'order_items'::regclass
       AND d.objsubid = (SELECT attnum FROM pg_attribute
                          WHERE attrelid = 'order_items'::regclass
                            AND attname = 'delivery_fee_cent')
       AND d.description LIKE '%单位配送费%'
  ),
  'T5a_unit_fee_comment'
);

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                           factor_to_base, qty, base_qty, unit_price_cent, price_source,
                           line_amount_cent, net_amount_cent, delivery_fee_cent)
  SELECT o.id, s.id, u.id, '0006断言商品', '500ml*12', '箱', 12, 1, 12, 1200, 'base', 1200, 1200, -1
  FROM orders o, skus s, sku_units u
  WHERE o.order_no = 'XS000601' AND s.code = 'SKU000601' AND u.sku_id = s.id
$sql$, 'T5b_delivery_fee_cannot_be_negative');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                           factor_to_base, qty, base_qty, unit_price_cent, price_source,
                           line_amount_cent, net_amount_cent, delivery_fee_cent)
  SELECT o.id, s.id, u.id, '0006断言商品', '500ml*12', '箱', 12, 4, 48, 1200, 'base', 4800, 4800, 250
  FROM orders o, skus s, sku_units u
  WHERE o.order_no = 'XS000601' AND s.code = 'SKU000601' AND u.sku_id = s.id
$sql$, 'T5c_unit_fee_write');

SELECT pg_temp.expect_true(
  (SELECT delivery_fee_cent * qty = 1000
     FROM order_items WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS000601')),
  'T5d_line_total_is_derived_unit_times_qty'
);

-- ---------- T6 回单版本归属 ----------
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'paper_receipts'
       AND column_name = 'note_version_id' AND is_nullable = 'YES'
  ),
  'T6a_note_version_column_nullable'
);

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO paper_receipts (note_id, note_version_id, copy_kind, page_no)
  SELECT n.id, v.id, 'finance', 1
  FROM delivery_notes n JOIN delivery_note_versions v ON v.note_id = n.id
  WHERE n.note_no = 'SH000601'
$sql$, 'T6b_receipt_with_version');

SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO paper_receipts (note_id, note_version_id, copy_kind, page_no)
  SELECT id, 999999999, 'finance', 2 FROM delivery_notes WHERE note_no = 'SH000601'
$sql$, 'T6c_version_must_exist');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO paper_receipts (note_id, note_version_id, copy_kind, page_no)
  SELECT id, NULL, 'returned', 1 FROM delivery_notes WHERE note_no = 'SH000601'
$sql$, 'T6d_null_version_allowed');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO paper_receipts (note_id, note_version_id, copy_kind, page_no)
  SELECT n.id, v.id, 'finance', 1
  FROM delivery_notes n JOIN delivery_note_versions v ON v.note_id = n.id
  WHERE n.note_no = 'SH000601'
$sql$, 'T6e_copy_page_unique_still_enforced');

SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND indexname = 'ix_paper_receipts_note_version'
  ),
  'T6f_note_version_index'
);

ROLLBACK;

\echo ALL 0006 ASSERTIONS PASSED
