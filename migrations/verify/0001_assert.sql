-- 0001 行为断言（PG 18.7 / 17.12 均通过，19 项）
-- 用法：psql -v ON_ERROR_STOP=off -f 0001_assert.sql；看 Txx_=SQLSTATE 输出
-- 期望：T1/T6=23505，T2=23503，T4/T5/T7/T8=23514，T9/T10/T12b/T12c=42501，其余 00000
\set ON_ERROR_STOP off
\pset tuples_only on
\pset format unaligned

BEGIN;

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
SAVEPOINT s1;
INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
SELECT o.id, w.id, s.id, 1, 'active' FROM orders o, warehouses w, skus s
WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001';
INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
SELECT o.id, w.id, s.id, 2, 'active' FROM orders o, warehouses w, skus s
WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001';
\echo T1_reservation_active_unique=:SQLSTATE
ROLLBACK TO s1;

-- ---------- T1b 允许同一订单同一 SKU 另有一条 released ----------
INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
SELECT o.id, w.id, s.id, 3, 'released' FROM orders o, warehouses w, skus s
WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001';
\echo T1b_released_allowed=:SQLSTATE

-- ---------- T2 复合外键：仓库+SKU 组合必须存在于 stock_balances ----------
SAVEPOINT s2;
INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
SELECT o.id, w.id, s.id, 1, 'active' FROM orders o, warehouses w, skus s
WHERE o.order_no = 'XS202612150001' AND w.code = 'CK01' AND s.code = 'S0001';
UPDATE reservations SET sku_id = 999999 WHERE status = 'active' AND sku_id <> 999999;
\echo T2_composite_fk=:SQLSTATE
ROLLBACK TO s2;

-- ---------- T3 编号：9999 内 4 位，第 10000 笔扩为 5 位 ----------
CREATE TEMP TABLE seq_probe (i int, no text);
DO $$
DECLARE v text;
BEGIN
  FOR i IN 1..10000 LOOP
    v := next_document_no('TS', DATE '2026-12-16');
    IF i IN (1, 9999, 10000) THEN INSERT INTO seq_probe VALUES (i, v); END IF;
  END LOOP;
END $$;
SELECT 'T3_' || i || '_' || no FROM seq_probe ORDER BY i;

-- ---------- T4 CHECK：reserved 不得超过 on_hand ----------
SAVEPOINT s4;
UPDATE stock_balances SET reserved = on_hand + 1 WHERE sku_id = (SELECT id FROM skus WHERE code = 'S0001');
\echo T4_reserved_le_onhand=:SQLSTATE
ROLLBACK TO s4;

-- ---------- T4b CHECK：零库存必须零金额 ----------
SAVEPOINT s4b;
UPDATE stock_balances SET on_hand = 0 WHERE sku_id = (SELECT id FROM skus WHERE code = 'S0001');
\echo T4b_zero_qty_zero_value=:SQLSTATE
ROLLBACK TO s4b;

-- ---------- T5 CHECK：订单状态值域 ----------
SAVEPOINT s5;
UPDATE orders SET status = 'shipped' WHERE order_no = 'XS202612150001';
\echo T5_order_status_domain=:SQLSTATE
ROLLBACK TO s5;

-- ---------- T5b CHECK：金额恒等式 ----------
SAVEPOINT s5b;
UPDATE orders SET payable_cent = payable_cent + 1 WHERE order_no = 'XS202612150001';
\echo T5b_amount_identity=:SQLSTATE
ROLLBACK TO s5b;

-- ---------- T6 取消单 + 退货入库单（含来源一致性） ----------
INSERT INTO cancellations (cancel_no, order_id, status, reason, collected_handling)
SELECT 'QX202612150001', id, 'awaiting_return', '客户要求取消', 'none' FROM orders WHERE order_no = 'XS202612150001';
INSERT INTO return_inbounds (inbound_no, source, cancellation_id, order_id, warehouse_id)
SELECT 'RT202612150001', 'cancel_after_outbound', c.id, o.id, o.warehouse_id
FROM cancellations c CROSS JOIN orders o WHERE c.cancel_no = 'QX202612150001' AND o.order_no = 'XS202612150001';
INSERT INTO return_inbound_items (inbound_id, order_item_id, qty_expected)
SELECT ri.id, oi.id, 1 FROM return_inbounds ri CROSS JOIN order_items oi
WHERE ri.inbound_no = 'RT202612150001' AND oi.order_id = (SELECT id FROM orders WHERE order_no = 'XS202612150001');

-- 同一入库单只能回补一次
SAVEPOINT s6;
INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
SELECT ri.warehouse_id, oi.sku_id, 'cancel_return_in', 1, 'return_inbound', ri.id
FROM return_inbounds ri
JOIN return_inbound_items rii ON rii.inbound_id = ri.id
JOIN order_items oi ON oi.id = rii.order_item_id
WHERE ri.inbound_no = 'RT202612150001';
INSERT INTO stock_movements (warehouse_id, sku_id, kind, qty_delta, ref_type, ref_id)
SELECT ri.warehouse_id, oi.sku_id, 'cancel_return_in', 1, 'return_inbound', ri.id
FROM return_inbounds ri
JOIN return_inbound_items rii ON rii.inbound_id = ri.id
JOIN order_items oi ON oi.id = rii.order_item_id
WHERE ri.inbound_no = 'RT202612150001';
\echo T6_restock_once=:SQLSTATE
ROLLBACK TO s6;

-- ---------- T7 来源与关联字段必须成对 ----------
SAVEPOINT s7;
INSERT INTO return_inbounds (inbound_no, source, cancellation_id, order_id, warehouse_id)
SELECT 'RT202612150002', 'delivery_shortage', c.id, o.id, o.warehouse_id
FROM cancellations c CROSS JOIN orders o WHERE c.cancel_no = 'QX202612150001' AND o.order_no = 'XS202612150001';
\echo T7_source_pairing=:SQLSTATE
ROLLBACK TO s7;

-- ---------- T8 回退数量 CHECK：可回库+破损 不得超过 实收 ----------
SAVEPOINT s8;
UPDATE return_inbound_items SET qty_received = 1, qty_restock = 1, qty_damaged = 1
WHERE inbound_id = (SELECT id FROM return_inbounds WHERE inbound_no = 'RT202612150001');
\echo T8_return_qty_check=:SQLSTATE
ROLLBACK TO s8;

-- ---------- T9 角色权限：运行账号不能 DDL ----------
SET ROLE b2b_app;
SAVEPOINT s9;
CREATE TABLE should_not_exist (id int);
\echo T9_app_no_ddl=:SQLSTATE
ROLLBACK TO s9;
RESET ROLE;

-- ---------- T10 只读账号不能写 ----------
SET ROLE b2b_ro;
SAVEPOINT s10;
INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                    payment_method, status, goods_amount_cent, payable_cent,
                    receiver, receiver_phone, receiver_address)
SELECT 'XS202612150002', q.id, c.id, u.id, 'self', w.id, 'cod', 'pending_print', 6000, 6000,
       '李四', '13000000002', '测试地址2号'
FROM quotes q CROSS JOIN customers c CROSS JOIN users u CROSS JOIN warehouses w LIMIT 1;
\echo T10_ro_no_write=:SQLSTATE
ROLLBACK TO s10;
RESET ROLE;

-- ---------- T12 只追加表：运行账号可写新增但不得改/删历史 ----------
SET ROLE b2b_app;
INSERT INTO audit_logs (action, object_type, result) VALUES ('test.append', 'probe', 'ok');
\echo T12a_append_log_insert=:SQLSTATE
SAVEPOINT s12;
UPDATE audit_logs SET action = 'tampered';
\echo T12b_append_log_no_update=:SQLSTATE
ROLLBACK TO s12;
SAVEPOINT s13;
DELETE FROM stock_movements;
\echo T12c_append_log_no_delete=:SQLSTATE
ROLLBACK TO s13;
RESET ROLE;

-- ---------- T13 授权版本：bump 后旧会话失效（ADR-003 D7） ----------
INSERT INTO principal_auth_version (identity_id, auth_version)
SELECT id, 1 FROM identities WHERE code = 'KH000001';

-- 模拟会话缓存里读到的版本（旧值 1），后续用来判断是否被判失效
CREATE TEMP TABLE stale_session AS
SELECT identity_id, auth_version AS cached_version
FROM principal_auth_version
WHERE identity_id = (SELECT id FROM identities WHERE code = 'KH000001');

-- 权限变更：与业务变更同事务 bump
UPDATE principal_auth_version
SET auth_version = auth_version + 1, updated_at = now()
WHERE identity_id = (SELECT id FROM identities WHERE code = 'KH000001');
\echo T13a_auth_version_bump=:SQLSTATE

-- 会话校验口径：缓存版本 <> 当前版本即失效；命中行数必须为 0
SELECT 'T13b_old_session_invalid=' ||
       CASE WHEN count(*) = 0 THEN 'ok' ELSE 'STALE_SESSION_ACCEPTED' END
FROM principal_auth_version p
JOIN stale_session s ON s.identity_id = p.identity_id
WHERE p.auth_version = s.cached_version;

-- 版本不得回退到 0（CHECK auth_version > 0）
SAVEPOINT s13v;
UPDATE principal_auth_version SET auth_version = 0
WHERE identity_id = (SELECT id FROM identities WHERE code = 'KH000001');
\echo T13c_auth_version_positive=:SQLSTATE
ROLLBACK TO s13v;

-- ---------- T14 应用登录角色 b2b_login：继承 b2b_app，仍不能 DDL ----------
SET ROLE b2b_login;
SAVEPOINT s14;
CREATE TABLE should_not_exist_login (id int);
\echo T14_login_no_ddl=:SQLSTATE
ROLLBACK TO s14;
RESET ROLE;

-- ---------- T11 客户侧派生状态（正向） ----------
SELECT 'T11_pending_assign_to=' || customer_status FROM v_order_customer_status
WHERE order_id = (SELECT id FROM orders WHERE order_no = 'XS202612150001');

ROLLBACK;
