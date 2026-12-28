-- =============================================================================
-- 0001 行为断言（PG 18 / 17 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0001_init_assert.sql
-- 判定：**看退出码**。全部通过时退出码 0 并打印 ALL ASSERTIONS PASSED；
--       任何一条与预期 SQLSTATE 不符，立即 RAISE EXCEPTION，psql 退出码非 0（通常为 3）。
-- 口径：只比对 SQLSTATE，不匹配错误文案（locale / 语言环境不同会失效）。
--
-- 覆盖：部分唯一索引、复合外键、编号扩位、CHECK 约束、只追加表权限、授权版本失效、
--       出库单来源约束（销售必须绑单 / 非销售不得绑单 / 一单一出库单）、流水类型与报损原因、
--       预留→订单延迟外键（T19/T20）、应用登录角色无 DDL（T21）。
-- 注意：断言在事务内执行，结束时整体 ROLLBACK，不留任何测试数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

-- 断言助手：执行 p_sql，比对 SQLSTATE；不符即失败。
-- 每个 EXECUTE 处于自己的子事务中，失败只回滚该语句，不影响后续断言。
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

-- ---------- 种子 ----------
INSERT INTO users (openid, phone) VALUES ('o_t1', '13000000001');
INSERT INTO identities (user_id, kind, code) SELECT id, 'customer', 'KH000001' FROM users WHERE openid = 'o_t1';
INSERT INTO customer_levels (name, discount_bps) VALUES ('测试等级', 1000);
INSERT INTO customers (identity_id, level_id, company_name, phone, status, first_approved_at)
SELECT i.id, l.id, '测试客户甲', '13000000001', 'approved', now()
FROM identities i CROSS JOIN customer_levels l WHERE i.code = 'KH000001' AND l.name = '测试等级';
INSERT INTO categories (name) VALUES ('测试分类');
INSERT INTO products (code, name, category_id, status)
SELECT 'P0001', '测试商品', id, 'on' FROM categories WHERE name = '测试分类';
INSERT INTO skus (product_id, code, base_unit, weight_kg)
SELECT id, 'S0001', '瓶', 0.5 FROM products WHERE code = 'P0001';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
SELECT id, '箱', 12, 6000 FROM skus WHERE code = 'S0001';
INSERT INTO warehouses (code, name, is_default) VALUES ('CK01', '测试仓', true);
INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
SELECT w.id, s.id, 100, 0, 325.00000000 FROM warehouses w CROSS JOIN skus s WHERE w.code = 'CK01' AND s.code = 'S0001';
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 6000, 6000, now() + interval '30 min'
FROM customers c CROSS JOIN warehouses w WHERE c.company_name = '测试客户甲' AND w.code = 'CK01';
INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                    payment_method, status, goods_amount_cent, payable_cent,
                    receiver, receiver_phone, receiver_address)
SELECT 'XS202612150001', q.id, c.id, u.id, 'self', w.id, 'cod', 'pending_assign', 6000, 6000,
       '张三', '13000000001', '测试地址1号'
FROM quotes q CROSS JOIN customers c CROSS JOIN users u CROSS JOIN warehouses w
WHERE c.company_name = '测试客户甲' AND u.openid = 'o_t1' AND w.code = 'CK01';
INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                         factor_to_base, qty, base_qty, unit_price_cent, price_source,
                         line_amount_cent, net_amount_cent)
SELECT o.id, s.id, su.id, '测试商品', '500ml', '箱', 12, 1, 12, 6000, 'base', 6000, 6000
FROM orders o CROSS JOIN skus s CROSS JOIN sku_units su
WHERE o.order_no = 'XS202612150001' AND s.code = 'S0001' AND su.unit_name = '箱';

-- ---------- T1 部分唯一索引：同一订单同一 SKU 只能一条 active 预留 ----------
-- 第一条 active 必须成功，否则后面的唯一性断言无从谈起
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
  SELECT o.id, w.id, s.id, 1, 'active' FROM orders o, warehouses w, skus s
  WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001'
$sql$, 'T1a_reservation_first_active');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
  SELECT o.id, w.id, s.id, 2, 'active' FROM orders o, warehouses w, skus s
  WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001'
$sql$, 'T1b_reservation_active_unique');

-- ---------- T1c 允许同一订单同一 SKU 另有一条 released ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
  SELECT o.id, w.id, s.id, 3, 'released' FROM orders o, warehouses w, skus s
  WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001'
$sql$, 'T1c_released_allowed');

-- ---------- T2 复合外键：仓库+SKU 组合必须存在于 stock_balances ----------
SELECT pg_temp.expect_sqlstate('23503', $sql$
  UPDATE reservations SET sku_id = 999999 WHERE status = 'active' AND sku_id <> 999999
$sql$, 'T2_composite_fk');

-- ---------- T3 编号：9999 内 4 位，第 10000 笔扩为 5 位 ----------
DO $$
DECLARE
  v_no text;
  i    int;
BEGIN
  FOR i IN 1..10000 LOOP
    v_no := next_document_no('TS', DATE '2026-12-16');
    IF i = 1 AND v_no <> 'TS202612160001' THEN
      RAISE EXCEPTION 'FAIL T3_serial_1: %', v_no;
    END IF;
    IF i = 9999 AND v_no <> 'TS202612169999' THEN
      RAISE EXCEPTION 'FAIL T3_serial_9999: %', v_no;
    END IF;
    IF i = 10000 AND v_no <> 'TS2026121610000' THEN
      RAISE EXCEPTION 'FAIL T3_serial_10000: %', v_no;
    END IF;
  END LOOP;
  RAISE NOTICE 'PASS T3_serial_width (%)', v_no;
END $$;

-- ---------- T4 CHECK：reserved 不得超过 on_hand ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE stock_balances SET reserved = on_hand + 1
  WHERE sku_id = (SELECT id FROM skus WHERE code = 'S0001')
$sql$, 'T4_reserved_le_onhand');

-- ---------- T4b CHECK：零库存必须零金额 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE stock_balances SET on_hand = 0
  WHERE sku_id = (SELECT id FROM skus WHERE code = 'S0001')
$sql$, 'T4b_zero_qty_zero_value');

-- ---------- T5 CHECK：订单状态值域 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE orders SET status = 'shipped' WHERE order_no = 'XS202612150001'
$sql$, 'T5_order_status_domain');

-- ---------- T5b CHECK：金额恒等式 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE orders SET payable_cent = payable_cent + 1 WHERE order_no = 'XS202612150001'
$sql$, 'T5b_amount_identity');

-- ---------- T6 取消单 + 退货入库单：同一入库单只能回补一次 ----------
INSERT INTO cancellations (cancel_no, order_id, status, reason, collected_handling)
SELECT 'QX202612150001', id, 'awaiting_return', '客户要求取消', 'none' FROM orders WHERE order_no = 'XS202612150001';
INSERT INTO return_inbounds (inbound_no, source, cancellation_id, order_id, warehouse_id)
SELECT 'RT202612150001', 'cancel_after_outbound', c.id, o.id, o.warehouse_id
FROM cancellations c CROSS JOIN orders o WHERE c.cancel_no = 'QX202612150001' AND o.order_no = 'XS202612150001';
INSERT INTO return_inbound_items (inbound_id, order_item_id, qty_expected)
SELECT ri.id, oi.id, 1 FROM return_inbounds ri CROSS JOIN order_items oi
WHERE ri.inbound_no = 'RT202612150001' AND oi.order_id = (SELECT id FROM orders WHERE order_no = 'XS202612150001');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT ri.warehouse_id, oi.sku_id, 'cancel_return_in', 1, 'return_inbound', ri.id
  FROM return_inbounds ri
  JOIN return_inbound_items rii ON rii.inbound_id = ri.id
  JOIN order_items oi ON oi.id = rii.order_item_id
  WHERE ri.inbound_no = 'RT202612150001'
$sql$, 'T6a_restock_first_in');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT ri.warehouse_id, oi.sku_id, 'cancel_return_in', 1, 'return_inbound', ri.id
  FROM return_inbounds ri
  JOIN return_inbound_items rii ON rii.inbound_id = ri.id
  JOIN order_items oi ON oi.id = rii.order_item_id
  WHERE ri.inbound_no = 'RT202612150001'
$sql$, 'T6b_restock_once');

-- ---------- T7 来源与关联字段必须成对 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO return_inbounds (inbound_no, source, cancellation_id, order_id, warehouse_id)
  SELECT 'RT202612150002', 'delivery_shortage', c.id, o.id, o.warehouse_id
  FROM cancellations c CROSS JOIN orders o
  WHERE c.cancel_no = 'QX202612150001' AND o.order_no = 'XS202612150001'
$sql$, 'T7_source_pairing');

-- ---------- T8 回退数量 CHECK：可回库+破损 不得超过 实收 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE return_inbound_items SET qty_received = 1, qty_restock = 1, qty_damaged = 1
  WHERE inbound_id = (SELECT id FROM return_inbounds WHERE inbound_no = 'RT202612150001')
$sql$, 'T8_return_qty_check');

-- ---------- T9 角色权限：运行账号不能 DDL ----------
SET ROLE b2b_app;
SELECT pg_temp.expect_sqlstate('42501', 'CREATE TABLE should_not_exist (id int)', 'T9_app_no_ddl');
RESET ROLE;

-- ---------- T10 只读账号不能写 ----------
SET ROLE b2b_ro;
SELECT pg_temp.expect_sqlstate('42501', $sql$
  INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                      payment_method, status, goods_amount_cent, payable_cent,
                      receiver, receiver_phone, receiver_address)
  SELECT 'XS202612150002', q.id, c.id, u.id, 'self', w.id, 'cod', 'pending_print', 6000, 6000,
         '李四', '13000000002', '测试地址2号'
  FROM quotes q CROSS JOIN customers c CROSS JOIN users u CROSS JOIN warehouses w LIMIT 1
$sql$, 'T10_ro_no_write');
RESET ROLE;

-- ---------- T12 只追加表：运行账号可写新增但不得改/删历史 ----------
SET ROLE b2b_app;
SELECT pg_temp.expect_sqlstate('00000',
  $sql$INSERT INTO audit_logs (action, object_type, result) VALUES ('test.append', 'probe', 'ok')$sql$,
  'T12a_append_log_insert');
SELECT pg_temp.expect_sqlstate('42501', $sql$UPDATE audit_logs SET action = 'tampered'$sql$,
  'T12b_append_log_no_update');
SELECT pg_temp.expect_sqlstate('42501', 'DELETE FROM stock_movements', 'T12c_append_log_no_delete');
RESET ROLE;

-- ---------- T13 授权版本：bump 后旧会话失效（ADR-003 D7） ----------
INSERT INTO principal_auth_version (identity_id, auth_version)
SELECT id, 1 FROM identities WHERE code = 'KH000001';

-- 模拟会话缓存里读到的版本（旧值 1），后续用来判断是否被判失效
CREATE TEMP TABLE stale_session AS
SELECT identity_id, auth_version AS cached_version
FROM principal_auth_version
WHERE identity_id = (SELECT id FROM identities WHERE code = 'KH000001');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  UPDATE principal_auth_version
  SET auth_version = auth_version + 1, updated_at = now()
  WHERE identity_id = (SELECT id FROM identities WHERE code = 'KH000001')
$sql$, 'T13a_auth_version_bump');

-- 会话校验口径：缓存版本 = 当前版本即视为旧会话仍有效 → 命中行数必须为 0
DO $$
DECLARE
  v_stale_rows int;
BEGIN
  SELECT count(*) INTO v_stale_rows
  FROM principal_auth_version p
  JOIN stale_session s ON s.identity_id = p.identity_id
  WHERE p.auth_version = s.cached_version;

  IF v_stale_rows <> 0 THEN
    RAISE EXCEPTION 'FAIL T13b_old_session_invalid: 旧会话仍被判定有效（% 行命中）', v_stale_rows;
  END IF;
  RAISE NOTICE 'PASS T13b_old_session_invalid (0 行命中)';
END $$;

-- 版本不得回退到 0（CHECK auth_version > 0）
SELECT pg_temp.expect_sqlstate('23514', $sql$
  UPDATE principal_auth_version SET auth_version = 0
  WHERE identity_id = (SELECT id FROM identities WHERE code = 'KH000001')
$sql$, 'T13c_auth_version_positive');

-- ---------- T14 销售出库必须绑定订单 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO outbounds (outbound_no, order_id, warehouse_id, kind)
  SELECT 'CK202612150001', NULL, w.id, 'sale' FROM warehouses w WHERE w.code = 'CK01'
$sql$, 'T14_sale_outbound_order_required');

-- ---------- T15 同一订单只能一张销售出库单（部分唯一） ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO outbounds (outbound_no, order_id, warehouse_id, kind)
  SELECT 'CK202612150002', o.id, o.warehouse_id, 'sale' FROM orders o WHERE o.order_no = 'XS202612150001'
$sql$, 'T15a_first_sale_outbound');

SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO outbounds (outbound_no, order_id, warehouse_id, kind)
  SELECT 'CK202612150003', o.id, o.warehouse_id, 'sale' FROM orders o WHERE o.order_no = 'XS202612150001'
$sql$, 'T15b_sale_outbound_once');

-- ---------- T16 报损流水必须填原因 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
  SELECT b.warehouse_id, b.sku_id, 'loss_out', -1, 'outbound_item', 999999
  FROM stock_balances b
  WHERE b.warehouse_id = (SELECT id FROM warehouses WHERE code = 'CK01')
    AND b.sku_id = (SELECT id FROM skus WHERE code = 'S0001')
$sql$, 'T16_loss_out_reason_required');

-- ---------- T17 库存流水类型值域 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta)
  SELECT b.warehouse_id, b.sku_id, 'unknown_kind', 0
  FROM stock_balances b
  WHERE b.warehouse_id = (SELECT id FROM warehouses WHERE code = 'CK01')
    AND b.sku_id = (SELECT id FROM skus WHERE code = 'S0001')
$sql$, 'T17_movement_kind_domain');

-- ---------- T18 非销售出库不得绑定订单 ----------
SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO outbounds (outbound_no, order_id, warehouse_id, kind)
  SELECT 'CK202612150004', o.id, o.warehouse_id, 'loss'
  FROM orders o WHERE o.order_no = 'XS202612150001'
$sql$, 'T18_nonsale_outbound_no_order');

-- ---------- T19 先写预留、后写订单：延迟外键插入时不校验 ----------
-- fk_reservations_order 是 DEFERRABLE INITIALLY DEFERRED：M2 的
-- allocate_order_id → reserve → 落单 顺序因此成立。
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
  SELECT 999998, w.id, s.id, 1, 'active'
  FROM warehouses w CROSS JOIN skus s
  WHERE w.code = 'CK01' AND s.code = 'S0001'
$sql$, 'T19_reservation_order_deferred_insert');

-- ---------- T20 延迟外键在 SET CONSTRAINTS IMMEDIATE 时立即校验并报 23503 ----------
SELECT pg_temp.expect_sqlstate('23503', $sql$
  INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
  SELECT 999999, w.id, s.id, 1, 'active'
  FROM warehouses w CROSS JOIN skus s
  WHERE w.code = 'CK01' AND s.code = 'S0001';
  SET CONSTRAINTS fk_reservations_order IMMEDIATE
$sql$, 'T20_reservation_order_fk_immediate');

-- ---------- T21 应用登录角色 b2b_login：继承 b2b_app，仍不能 DDL ----------
SET ROLE b2b_login;
SELECT pg_temp.expect_sqlstate('42501', 'CREATE TABLE should_not_exist_login (id int)',
  'T21_login_no_ddl');
RESET ROLE;

-- ---------- T11 客户侧派生状态（正向） ----------
DO $$
DECLARE
  v_status text;
BEGIN
  SELECT customer_status INTO v_status
  FROM v_order_customer_status
  WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS202612150001');

  IF v_status IS DISTINCT FROM 'shipping' THEN
    RAISE EXCEPTION 'FAIL T11_customer_status: 期望 shipping，实际 %', v_status;
  END IF;
  RAISE NOTICE 'PASS T11_customer_status (%)', v_status;
END $$;

ROLLBACK;

\echo 'ALL ASSERTIONS PASSED'
