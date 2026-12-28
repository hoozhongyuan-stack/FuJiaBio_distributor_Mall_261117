-- =============================================================================
-- 0024 行为断言（业务员档案：salespeople 表 / 唯一约束 / 闭集 / 权限 / 停用不清归属）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0024_salespeople_profile_assert.sql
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

-- 1) 表结构
SELECT pg_temp.expect_true(
  to_regclass('public.salespeople') IS NOT NULL,
  '0024 salespeople 表存在'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'salespeople'
      AND column_name IN ('id','identity_id','name','phone','region_text','remark',
                          'status','created_at','updated_at')) = 9,
  '0024 salespeople 列齐全'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'salespeople'::regclass
             AND contype = 'f'
             AND pg_get_constraintdef(oid) LIKE 'FOREIGN KEY (identity_id)%identities(id)%'),
  '0024 salespeople.identity_id 外键到 identities'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = 'salespeople'::regclass
             AND contype = 'u'
             AND pg_get_constraintdef(oid) LIKE 'UNIQUE (identity_id)%'),
  '0024 salespeople.identity_id 唯一约束存在'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE schemaname = 'public' AND tablename = 'salespeople'
             AND indexname = 'ix_salespeople_status'
             AND indexdef LIKE '%(status, id)%'),
  '0024 ix_salespeople_status (status, id) 复合索引存在'
);

-- 2) 角色授权（无删除端点：对齐 0022，显式收回默认 DELETE）
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'salespeople', 'SELECT')
  AND has_table_privilege('b2b_app', 'salespeople', 'INSERT')
  AND has_table_privilege('b2b_app', 'salespeople', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'salespeople', 'DELETE'),
  '0024 b2b_app 可读写业务员档案但无 DELETE'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_login', 'salespeople', 'SELECT')
  AND has_table_privilege('b2b_login', 'salespeople', 'INSERT')
  AND has_table_privilege('b2b_login', 'salespeople', 'UPDATE')
  AND NOT has_table_privilege('b2b_login', 'salespeople', 'DELETE'),
  '0024 b2b_login 继承读写且无 DELETE'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'salespeople', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'salespeople', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'salespeople', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'salespeople', 'DELETE'),
  '0024 b2b_ro 只读业务员档案'
);
SELECT pg_temp.expect_true(
  has_sequence_privilege('b2b_app', 'salespeople_id_seq', 'USAGE')
  AND has_sequence_privilege('b2b_ro', 'salespeople_id_seq', 'SELECT'),
  '0024 序列权限按需授予'
);

-- 3) 合法档案可写；默认 active
INSERT INTO users (openid, phone) VALUES ('0024_sp_user', '13900240001');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'salesperson', '0024YWY' FROM users WHERE openid = '0024_sp_user';
INSERT INTO salespeople (identity_id, name, phone, region_text, remark)
SELECT id, '0024 业务员', '13900240001', '华南', '初始备注'
  FROM identities WHERE code = '0024YWY';
SELECT pg_temp.expect_true(
  (SELECT s.status FROM salespeople s
     JOIN identities i ON i.id = s.identity_id
    WHERE i.code = '0024YWY') = 'active',
  '0024 业务员档案默认 active'
);

-- 同一 identity_id 不可重复建档
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO salespeople (identity_id, name, phone)
    SELECT id, '重复', '13900240001' FROM identities WHERE code = '0024YWY'$$,
  '0024 同一业务员身份重复建档 23505'
);

-- 4) 闭集与长度约束
INSERT INTO users (openid, phone) VALUES ('0024_sp_bad', '13900240002');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'salesperson', '0024BAD' FROM users WHERE openid = '0024_sp_bad';
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO salespeople (identity_id, name, phone, status)
    SELECT id, '状态非法', '13900240002', 'unknown' FROM identities WHERE code = '0024BAD'$$,
  '0024 业务员状态闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO salespeople (identity_id, name, phone)
    SELECT id, '   ', '13900240001' FROM identities WHERE code = '0024YWY'$$,
  '0024 姓名不可为空白'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE salespeople SET remark = repeat('字', 501)
     WHERE identity_id = (SELECT id FROM identities WHERE code = '0024YWY')$$,
  '0024 备注不超过 500 字'
);

-- 5) 停用不清历史客户归属
INSERT INTO users (openid, phone) VALUES ('0024_cust_user', '13900240003');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', '0024KH' FROM users WHERE openid = '0024_cust_user';
INSERT INTO customers (identity_id, salesperson_id, company_name, contact_name, phone, status)
SELECT ci.id, si.id, '0024 归属客户', '客户', '13900240003', 'approved'
  FROM identities ci CROSS JOIN identities si
 WHERE ci.code = '0024KH' AND si.code = '0024YWY';
UPDATE salespeople SET status = 'disabled'
 WHERE identity_id = (SELECT id FROM identities WHERE code = '0024YWY');
SELECT pg_temp.expect_true(
  (SELECT c.salesperson_id = i.id
     FROM customers c
     JOIN identities i ON i.id = c.salesperson_id
    WHERE c.company_name = '0024 归属客户' AND i.code = '0024YWY'),
  '0024 业务员停用后既有客户归属保留'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM customer_ownership_changes c
     JOIN customers cu ON cu.id = c.customer_id
    WHERE cu.company_name = '0024 归属客户') = 0,
  '0024 档案停用不写客户归属变更'
);

-- 6) 迁移不回填 salesman.manage（权限组不会被自动扩权）
INSERT INTO permission_groups (name, permissions)
VALUES ('0024 普通组', ARRAY['order.view']);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0024 普通组'),
  '0024 普通权限组不被自动追加 salesman.manage'
);

ROLLBACK;
