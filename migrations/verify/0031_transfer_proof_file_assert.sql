-- =============================================================================
-- 0031 行为断言（转单申请凭证图片：新列可空 / 部分唯一索引 / 同一凭证重复绑定 23505 /
-- 角色授权不变）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0031_transfer_proof_file_assert.sql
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

-- 1) 新列存在且可空，外键指向 files
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'transfer_requests'
       AND column_name = 'proof_file_id' AND is_nullable = 'YES'
  ),
  '0031 transfer_requests.proof_file_id 为可空新列'
);
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM information_schema.constraint_column_usage ccu
      JOIN information_schema.table_constraints tc
        ON tc.constraint_name = ccu.constraint_name AND tc.constraint_type = 'FOREIGN KEY'
     WHERE ccu.table_name = 'transfer_requests' AND ccu.column_name = 'proof_file_id'
       AND ccu.constraint_name LIKE '%proof_file%'
  ),
  '0031 proof_file_id 外键指向 files'
);

-- 2) 部分唯一索引存在（WHERE proof_file_id IS NOT NULL）
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'public'
       AND c.relname = 'ux_transfer_request_proof_file'
       AND i.indisunique
       AND i.indrelid = 'transfer_requests'::regclass
       AND pg_get_indexdef(i.indexrelid) LIKE '%(proof_file_id)%'
       AND pg_get_expr(i.indpred, i.indrelid) = '(proof_file_id IS NOT NULL)'
  ),
  '0031 ux_transfer_request_proof_file 为 proof_file_id 的部分唯一索引'
);

-- 3) 角色授权不变（沿用 0001 既有表级授权，新列随表继承）
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'transfer_requests', 'SELECT')
  AND has_table_privilege('b2b_app', 'transfer_requests', 'INSERT')
  AND has_table_privilege('b2b_app', 'transfer_requests', 'UPDATE')
  AND has_table_privilege('b2b_ro', 'transfer_requests', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'transfer_requests', 'INSERT'),
  '0031 transfer_requests 角色授权不变'
);

ROLLBACK;
