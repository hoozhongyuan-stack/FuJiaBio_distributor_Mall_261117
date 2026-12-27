-- =============================================================================
-- 0030 行为断言（拜访照片唯一绑定：部分唯一索引 / 重复插入 23505 / 不同照片可写 /
-- 表结构与角色授权不变）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0030_visit_photo_unique_assert.sql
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

-- 1) 唯一部分索引存在，且允许空值语义（WHERE photo_file_id IS NOT NULL）
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'public'
       AND c.relname = 'ux_visit_checkins_photo_file'
       AND i.indisunique
       AND i.indrelid = 'customer_visit_checkins'::regclass
       AND pg_get_indexdef(i.indexrelid) LIKE '%(photo_file_id)%'
       AND pg_get_expr(i.indpred, i.indrelid) = '(photo_file_id IS NOT NULL)'
  ),
  '0030 ux_visit_checkins_photo_file 为 photo_file_id 的部分唯一索引'
);

-- 2) 表结构与授权未被改动
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'customer_visit_checkins') = 10
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'customer_visit_checkins'
          AND column_name = 'photo_file_id' AND is_nullable = 'NO') = 1,
  '0030 customer_visit_checkins 保持 10 列且 photo_file_id 仍 NOT NULL'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'customer_visit_checkins', 'SELECT')
  AND has_table_privilege('b2b_app', 'customer_visit_checkins', 'INSERT')
  AND has_table_privilege('b2b_ro', 'customer_visit_checkins', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'customer_visit_checkins', 'INSERT'),
  '0030 customer_visit_checkins 角色授权不变'
);

-- 3) 夹具：客户 / 业务员 / 两张私有照片
INSERT INTO users (openid, phone)
VALUES ('0030_assert_sp', '13900300011'), ('0030_assert_cu', '13900300012');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'salesperson', '0030ASSP' FROM users WHERE openid = '0030_assert_sp';
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', '0030ASCU' FROM users WHERE openid = '0030_assert_cu';
INSERT INTO customers (identity_id, company_name, phone, status, approved_at, salesperson_id)
SELECT ci.id, '0030断言客户', '13900300012', 'approved', now(), si.id
  FROM identities ci, identities si
 WHERE ci.code = '0030ASCU' AND si.code = '0030ASSP';
INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
VALUES ('0030-assert-photo-1', 'private', 'image/jpeg', 1024, '0030assertsha1'),
       ('0030-assert-photo-2', 'private', 'image/jpeg', 1024, '0030assertsha2');

-- 4) 同一照片重复绑定被唯一索引拒绝（23505）；不同照片可各绑一条
INSERT INTO customer_visit_checkins
  (customer_id, salesperson_id, latitude, longitude, address_text, photo_file_id, source)
SELECT c.id, i.id, 31.230000, 121.470000, '0030断言拜访1', f.id, 'camera'
  FROM customers c, identities i, files f
 WHERE c.company_name = '0030断言客户' AND i.code = '0030ASSP'
   AND f.storage_key = '0030-assert-photo-1';
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM customer_visit_checkins v
     JOIN customers c ON c.id = v.customer_id
     JOIN files f ON f.id = v.photo_file_id
    WHERE c.company_name = '0030断言客户' AND f.storage_key = '0030-assert-photo-1') = 1,
  '0030 首次绑定成功'
);
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO customer_visit_checkins
      (customer_id, salesperson_id, latitude, longitude, address_text, photo_file_id, source)
    SELECT c.id, i.id, 31.230000, 121.470000, '0030断言重复拜访', f.id, 'camera'
      FROM customers c, identities i, files f
     WHERE c.company_name = '0030断言客户' AND i.code = '0030ASSP'
       AND f.storage_key = '0030-assert-photo-1'$$,
  '0030 同一 photo_file_id 重复绑定被唯一索引拒绝'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM customer_visit_checkins v
     JOIN customers c ON c.id = v.customer_id
     JOIN files f ON f.id = v.photo_file_id
    WHERE c.company_name = '0030断言客户' AND f.storage_key = '0030-assert-photo-1') = 1,
  '0030 重复绑定失败后不新增拜访行'
);
INSERT INTO customer_visit_checkins
  (customer_id, salesperson_id, latitude, longitude, address_text, photo_file_id, source)
SELECT c.id, i.id, 31.230000, 121.470000, '0030断言拜访2', f.id, 'camera'
  FROM customers c, identities i, files f
 WHERE c.company_name = '0030断言客户' AND i.code = '0030ASSP'
   AND f.storage_key = '0030-assert-photo-2';
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM customer_visit_checkins v
     JOIN customers c ON c.id = v.customer_id
    WHERE c.company_name = '0030断言客户') = 2,
  '0030 不同 photo_file_id 可分别绑定'
);

ROLLBACK;
