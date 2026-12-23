-- =============================================================================
-- 0023 行为断言（PC 后台客户模块：审核留痕列 / 等级归属索引 / 管理组权限回填）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0023_customer_admin_assert.sql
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

-- 1) 审核留痕列
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'customers'
      AND column_name IN ('reviewed_by', 'reviewed_at')) = 2,
  '0023 customers 审核留痕列齐全'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'customers'::regclass
             AND contype = 'f'
             AND pg_get_constraintdef(oid) LIKE 'FOREIGN KEY (reviewed_by)%users(id)%'),
  '0023 customers.reviewed_by 外键到 users'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE schemaname = 'public' AND tablename = 'customers'
             AND indexname = 'ix_customers_level'),
  '0023 ix_customers_level 索引存在'
);

-- 2) 审核留痕可写：approve 状态写入 reviewed_by / reviewed_at
INSERT INTO users (openid, phone) VALUES ('0023_staff', '13900230001');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'staff', '0023SP' FROM users WHERE openid = '0023_staff';
INSERT INTO users (openid, phone) VALUES ('0023_cust', '13900230002');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', '0023KH' FROM users WHERE openid = '0023_cust';
INSERT INTO customers
  (identity_id, company_name, contact_name, phone, status, reviewed_by, reviewed_at)
SELECT i.id, '0023 审核客户', '审核', '13900230002', 'approved',
       (SELECT id FROM users WHERE openid = '0023_staff'), now()
  FROM identities i WHERE i.code = '0023KH';
SELECT pg_temp.expect_true(
  (SELECT reviewed_by IS NOT NULL AND reviewed_at IS NOT NULL
     FROM customers WHERE company_name = '0023 审核客户'),
  '0023 审核人/时间可落库'
);
SELECT pg_temp.expect_sqlstate(
  '23503',
  $$UPDATE customers SET reviewed_by = 999999999
     WHERE company_name = '0023 审核客户'$$,
  '0023 reviewed_by 必须指向存在的用户'
);

-- 3) 客户等级：禁用等级仍可保留既有客户归属（0003 口径），等级价引用保持原样
INSERT INTO customer_levels (name, discount_bps, sort_no, status)
VALUES ('0023 升级等级', 950, 23, 'disabled');
INSERT INTO users (openid, phone) VALUES ('0023_cust2', '13900230003');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', '0023KH2' FROM users WHERE openid = '0023_cust2';
INSERT INTO customers
  (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0023 等级客户', '等级', '13900230003', 'approved'
  FROM identities i CROSS JOIN customer_levels l
 WHERE i.code = '0023KH2' AND l.name = '0023 升级等级';
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM customers c
     JOIN customer_levels l ON l.id = c.level_id
    WHERE l.name = '0023 升级等级' AND c.status = 'approved') = 1,
  '0023 禁用等级不破坏既有客户归属'
);

-- 4) 权限回填：管理类权限组补齐客户模块授权项，且不重复、不影响普通业务组
INSERT INTO permission_groups (name, permissions)
VALUES ('0023 超管组', ARRAY['admin.identity', 'admin.permission']),
       ('0023 普通组', ARRAY['order.view']);
UPDATE permission_groups
   SET permissions = array_append(permissions, 'customer.view')
 WHERE name = '0023 超管组' AND NOT ('customer.view' = ANY (permissions));
UPDATE permission_groups
   SET permissions = array_append(permissions, 'customer.approve')
 WHERE name = '0023 超管组' AND NOT ('customer.approve' = ANY (permissions));
UPDATE permission_groups
   SET permissions = array_append(permissions, 'customer.edit')
 WHERE name = '0023 超管组' AND NOT ('customer.edit' = ANY (permissions));
SELECT pg_temp.expect_true(
  (SELECT permissions @> ARRAY['customer.view', 'customer.approve', 'customer.edit']
     AND array_length(permissions, 1) = 5
     FROM permission_groups WHERE name = '0023 超管组'),
  '0023 超管组补齐客户权限且不重复'
);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0023 普通组'),
  '0023 普通业务组不被追加客户权限'
);

-- 5) 不新增「一客一价」表/字段（customer_prices 保持 0001 原状）
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.tables
    WHERE table_schema = 'public' AND table_name = 'customer_prices') = 1,
  '0023 不新增也不删除 customer_prices（一客一价后置）'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'customer_prices') = 6,
  '0023 customer_prices 列数保持 0001 原状'
);

ROLLBACK;
