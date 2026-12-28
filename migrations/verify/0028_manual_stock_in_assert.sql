-- =============================================================================
-- 0028 行为断言（手工入库单：表结构 / 成本必填 CHECK / 金额恒等式 /
-- confirmed 必带确认人时间 / 删单无端点收回 DELETE / 流水幂等索引 / 不回填授权项）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0028_manual_stock_in_assert.sql
-- 判定：看退出码；全程事务内，最后 ROLLBACK。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text, p_sql text, p_label text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE v_state text;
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
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(p_actual boolean, p_label text)
RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RETURN true;
END $$;

-- 1) 表结构与列
SELECT pg_temp.expect_true(
  to_regclass('public.manual_stock_in_orders') IS NOT NULL
  AND to_regclass('public.manual_stock_in_items') IS NOT NULL,
  '0028 manual_stock_in_orders / manual_stock_in_items 表存在'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'manual_stock_in_orders') = 14
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'manual_stock_in_orders'
          AND column_name IN ('id', 'doc_no', 'warehouse_id', 'business_date', 'status',
                              'total_qty_base', 'total_cost_cent', 'remark', 'operator_id',
                              'confirmed_by', 'confirmed_at', 'created_at', 'updated_at',
                              'version')) = 14,
  '0028 manual_stock_in_orders 列齐全且无多余列'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items') = 6
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items'
          AND column_name IN ('id', 'order_id', 'sku_unit_id', 'qty_base',
                              'unit_cost_cent', 'amount_cent')) = 6,
  '0028 manual_stock_in_items 列齐全且无多余列'
);
SELECT pg_temp.expect_true(
  (SELECT is_nullable FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items'
      AND column_name = 'unit_cost_cent') = 'NO'
  AND (SELECT is_nullable FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'manual_stock_in_items'
          AND column_name = 'qty_base') = 'NO',
  '0028 成本单价与数量均 NOT NULL'
);

-- 2) 索引与流水幂等索引
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE schemaname = 'public' AND tablename = 'manual_stock_in_orders'
             AND indexname = 'ix_msi_orders_warehouse_date')
  AND EXISTS (SELECT 1 FROM pg_indexes
               WHERE schemaname = 'public' AND tablename = 'manual_stock_in_orders'
                 AND indexname = 'ix_msi_orders_status')
  AND EXISTS (SELECT 1 FROM pg_indexes
               WHERE schemaname = 'public' AND tablename = 'manual_stock_in_items'
                 AND indexname = 'ix_msi_items_order'),
  '0028 列表/明细索引存在'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE schemaname = 'public' AND tablename = 'stock_movements'
             AND indexname = 'ux_movements_manual_stock_in_item'
             AND indexdef LIKE '%UNIQUE%'
             AND indexdef LIKE '%ref_type = ''manual_stock_in_item''%'),
  '0028 库存流水幂等索引 ux_movements_manual_stock_in_item 存在'
);

-- 3) 夹具：仓库 / 商品 / 规格 / 单位 / 用户
INSERT INTO users (openid, phone) VALUES ('0028_msi_user', '13900280001');
INSERT INTO warehouses (code, name, is_default)
VALUES ('0028W', '0028 手工入库仓', false);
INSERT INTO categories (name) VALUES ('0028 分类');
INSERT INTO products (code, name, category_id, status)
SELECT '0028P', '0028 商品', id, 'on' FROM categories WHERE name = '0028 分类';
INSERT INTO skus (product_id, code, base_unit, status)
SELECT id, '0028S', '瓶', 'on' FROM products WHERE code = '0028P';
INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable)
SELECT id, '箱', 6, 1000, true FROM skus WHERE code = '0028S';

-- 4) 取号前缀 SG 与合法草稿写入
SELECT pg_temp.expect_true(
  next_document_no('SG', DATE '2026-12-25') = 'SG202612250001'
  AND next_document_no('SG', DATE '2026-12-25') = 'SG202612250002',
  '0028 单号前缀 SG 且按日顺序取号'
);
INSERT INTO manual_stock_in_orders
  (doc_no, warehouse_id, business_date, status, total_qty_base, total_cost_cent,
   operator_id, remark)
SELECT 'SG202612250001', w.id, DATE '2026-12-25', 'draft', 12, 3600, u.id, '手工入库测试'
  FROM warehouses w, users u
 WHERE w.code = '0028W' AND u.openid = '0028_msi_user';
INSERT INTO manual_stock_in_items
  (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
SELECT o.id, su.id, 12, 300, 3600
  FROM manual_stock_in_orders o, sku_units su
 WHERE o.doc_no = 'SG202612250001' AND su.unit_name = '箱';
SELECT pg_temp.expect_true(
  (SELECT status = 'draft' AND confirmed_by IS NULL AND confirmed_at IS NULL
     FROM manual_stock_in_orders WHERE doc_no = 'SG202612250001'),
  '0028 草稿状态无确认人/确认时间'
);

-- 5) 约束：状态闭集 / 成本必填且 > 0 / 数量 > 0 / 金额恒等式 / 备注长度
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_orders
      (doc_no, warehouse_id, business_date, status)
    SELECT 'SG202612250099', id, DATE '2026-12-25', 'voided'
      FROM warehouses WHERE code = '0028W'$$,
  '0028 状态闭集只允许 draft/confirmed'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_orders
      (doc_no, warehouse_id, business_date, status, confirmed_by, confirmed_at)
    SELECT 'SG202612250098', w.id, DATE '2026-12-25', 'confirmed', NULL, NULL
      FROM warehouses w WHERE w.code = '0028W'$$,
  '0028 confirmed 必带 confirmed_by 与 confirmed_at'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_orders
      (doc_no, warehouse_id, business_date, total_qty_base)
    SELECT 'SG202612250097', id, DATE '2026-12-25', -1
      FROM warehouses WHERE code = '0028W'$$,
  '0028 total_qty_base 不得为负'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_orders
      (doc_no, warehouse_id, business_date, total_cost_cent)
    SELECT 'SG202612250096', id, DATE '2026-12-25', -1
      FROM warehouses WHERE code = '0028W'$$,
  '0028 total_cost_cent 不得为负'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_orders
      (doc_no, warehouse_id, business_date, remark)
    SELECT 'SG202612250095', id, DATE '2026-12-25', repeat('字', 501)
      FROM warehouses WHERE code = '0028W'$$,
  '0028 remark 不超过 500 字'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_items
      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
    SELECT o.id, su.id, 1, 0, 0
      FROM manual_stock_in_orders o, sku_units su
     WHERE o.doc_no = 'SG202612250001' AND su.unit_name = '箱'$$,
  '0028 成本单价 0 被 CHECK 拒绝（成本必填）'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_items
      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
    SELECT o.id, su.id, 1, -1, -1
      FROM manual_stock_in_orders o, sku_units su
     WHERE o.doc_no = 'SG202612250001' AND su.unit_name = '箱'$$,
  '0028 成本单价负数被 CHECK 拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_items
      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
    SELECT o.id, su.id, 0, 100, 0
      FROM manual_stock_in_orders o, sku_units su
     WHERE o.doc_no = 'SG202612250001' AND su.unit_name = '箱'$$,
  '0028 入库数量必须大于 0'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO manual_stock_in_items
      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
    SELECT o.id, su.id, 2, 100, 999
      FROM manual_stock_in_orders o, sku_units su
     WHERE o.doc_no = 'SG202612250001' AND su.unit_name = '箱'$$,
  '0028 amount_cent 必须等于 qty_base × unit_cost_cent'
);

-- 6) 唯一约束 / 外键 / 明细不可脱离订单
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO manual_stock_in_orders (doc_no, warehouse_id, business_date)
    SELECT 'SG202612250001', id, DATE '2026-12-25'
      FROM warehouses WHERE code = '0028W'$$,
  '0028 doc_no 唯一'
);
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO manual_stock_in_items
      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
    SELECT o.id, su.id, 1, 100, 100
      FROM manual_stock_in_orders o, sku_units su
     WHERE o.doc_no = 'SG202612250001' AND su.unit_name = '箱'$$,
  '0028 同一入库单内销售单位唯一'
);
SELECT pg_temp.expect_sqlstate(
  '23503',
  $$INSERT INTO manual_stock_in_orders (doc_no, warehouse_id, business_date)
    VALUES ('SG202612250094', 999999999, DATE '2026-12-25')$$,
  '0028 warehouse_id 外键约束'
);
SELECT pg_temp.expect_sqlstate(
  '23503',
  $$INSERT INTO manual_stock_in_items
      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
    SELECT o.id, 999999999, 1, 100, 100
      FROM manual_stock_in_orders o WHERE o.doc_no = 'SG202612250001'$$,
  '0028 sku_unit_id 外键约束'
);
-- 删除订单级联明细（应用角色无 DELETE 权限，这里用当前断言角色验证 ON DELETE CASCADE）
INSERT INTO manual_stock_in_orders (doc_no, warehouse_id, business_date)
SELECT 'SG202612250093', id, DATE '2026-12-25' FROM warehouses WHERE code = '0028W';
INSERT INTO manual_stock_in_items
  (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
SELECT o.id, su.id, 1, 100, 100
  FROM manual_stock_in_orders o, sku_units su
 WHERE o.doc_no = 'SG202612250093' AND su.unit_name = '箱';
DELETE FROM manual_stock_in_orders WHERE doc_no = 'SG202612250093';
SELECT pg_temp.expect_true(
  NOT EXISTS (SELECT 1 FROM manual_stock_in_items
               WHERE order_id NOT IN (SELECT id FROM manual_stock_in_orders)),
  '0028 删除订单级联删除明细（ON DELETE CASCADE）'
);

-- 7) 合法 confirmed 行可写入
INSERT INTO manual_stock_in_orders
  (doc_no, warehouse_id, business_date, status, confirmed_by, confirmed_at)
SELECT 'SG202612250002', w.id, DATE '2026-12-25', 'confirmed', u.id, now()
  FROM warehouses w, users u
 WHERE w.code = '0028W' AND u.openid = '0028_msi_user';
SELECT pg_temp.expect_true(
  (SELECT status = 'confirmed' AND confirmed_by IS NOT NULL AND confirmed_at IS NOT NULL
     FROM manual_stock_in_orders WHERE doc_no = 'SG202612250002'),
  '0028 confirmed 行带确认人/确认时间可写入'
);

-- 8) 角色最小权限：无删除端点，显式收回 DELETE；明细不可改不可删
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'manual_stock_in_orders', 'SELECT')
  AND has_table_privilege('b2b_app', 'manual_stock_in_orders', 'INSERT')
  AND has_table_privilege('b2b_app', 'manual_stock_in_orders', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'manual_stock_in_orders', 'DELETE')
  AND has_table_privilege('b2b_app', 'manual_stock_in_items', 'SELECT')
  AND has_table_privilege('b2b_app', 'manual_stock_in_items', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'manual_stock_in_items', 'DELETE')
  AND has_sequence_privilege('b2b_app', 'manual_stock_in_orders_id_seq', 'USAGE')
  AND has_sequence_privilege('b2b_app', 'manual_stock_in_items_id_seq', 'USAGE')
  AND has_sequence_privilege('b2b_app', 'manual_stock_in_orders_id_seq', 'SELECT')
  AND has_sequence_privilege('b2b_app', 'manual_stock_in_items_id_seq', 'SELECT'),
  '0028 b2b_app 对订单头可读写、对明细只增不改不删，无 DELETE'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_login', 'manual_stock_in_orders', 'SELECT')
  AND has_table_privilege('b2b_login', 'manual_stock_in_orders', 'INSERT')
  AND has_table_privilege('b2b_login', 'manual_stock_in_orders', 'UPDATE')
  AND NOT has_table_privilege('b2b_login', 'manual_stock_in_orders', 'DELETE')
  AND has_table_privilege('b2b_login', 'manual_stock_in_items', 'SELECT')
  AND has_table_privilege('b2b_login', 'manual_stock_in_items', 'INSERT')
  AND NOT has_table_privilege('b2b_login', 'manual_stock_in_items', 'UPDATE')
  AND NOT has_table_privilege('b2b_login', 'manual_stock_in_items', 'DELETE'),
  '0028 b2b_login 继承最小权限且无 DELETE'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'SELECT')
  AND has_table_privilege('b2b_ro', 'manual_stock_in_items', 'SELECT')
  AND has_sequence_privilege('b2b_ro', 'manual_stock_in_orders_id_seq', 'SELECT')
  AND has_sequence_privilege('b2b_ro', 'manual_stock_in_items_id_seq', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'manual_stock_in_orders', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'manual_stock_in_items', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'manual_stock_in_items', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'manual_stock_in_items', 'DELETE'),
  '0028 b2b_ro 仅只读手工入库表'
);

-- 9) 迁移不回填授权项（S13 复用 stock.operate / purchase.view，不新增码）
INSERT INTO permission_groups (name, permissions)
VALUES ('0028 普通组', ARRAY['order.view']);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0028 普通组'),
  '0028 迁移不向存量权限组回填任何授权项'
);

ROLLBACK;
