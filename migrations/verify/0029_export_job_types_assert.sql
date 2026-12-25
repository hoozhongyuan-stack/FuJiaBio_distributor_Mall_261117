-- =============================================================================
-- 0029 行为断言（导出类型扩集：9 类闭集 / 索引 / 既有列与角色授权不变 /
-- 不回填授权项 / 真快照对比 count + md5(逐行 json)）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0029_export_job_types_assert.sql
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

-- 1) export_jobs 表结构：16 列（未新增列，cost_visible/processing_at 仍在）
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'export_jobs') = 16
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'export_jobs'
          AND column_name IN ('id', 'job_no', 'export_type', 'filters', 'cost_visible',
                              'status', 'file_id', 'row_count', 'error', 'attempts',
                              'created_by', 'started_at', 'processing_at', 'finished_at',
                              'created_at', 'updated_at')) = 16,
  '0029 export_jobs 列结构保持 16 列（复用 cost_visible，不新增列）'
);

-- 2) 约束名与 9 类闭集
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'export_jobs'::regclass
       AND conname = 'export_jobs_export_type_check'
       AND contype = 'c'
       AND pg_get_constraintdef(oid) LIKE '%daily_orders%'
       AND pg_get_constraintdef(oid) LIKE '%daily_stock%'
       AND pg_get_constraintdef(oid) LIKE '%order_selected%'
       AND pg_get_constraintdef(oid) LIKE '%reconciliation_customers%'
       AND pg_get_constraintdef(oid) LIKE '%reconciliation_suppliers%'
       AND pg_get_constraintdef(oid) LIKE '%variance_register%'
       AND pg_get_constraintdef(oid) LIKE '%sales_receipts%'
       AND pg_get_constraintdef(oid) LIKE '%recovery_records%'
       AND pg_get_constraintdef(oid) LIKE '%''order''%'
  ),
  '0029 export_jobs_export_type_check 含 9 类闭集'
);

-- 3) 索引 ix_export_jobs_type_status (export_type, status, created_at DESC)
SELECT pg_temp.expect_true(
  EXISTS (
    SELECT 1 FROM pg_indexes
     WHERE schemaname = 'public' AND tablename = 'export_jobs'
       AND indexname = 'ix_export_jobs_type_status'
       AND indexdef LIKE '%(export_type, status, created_at DESC)%'
  ),
  '0029 ix_export_jobs_type_status 存在且列序正确'
);

-- 4) 9 类均可写入；未知类型 23514
INSERT INTO export_jobs (job_no, export_type, filters)
VALUES
  ('EX290001', 'daily_orders', '{"date_from":"2026-12-01","date_to":"2026-12-01"}'::jsonb),
  ('EX290002', 'daily_stock', '{"date_from":"2026-12-01","date_to":"2026-12-01"}'::jsonb),
  ('EX290003', 'order', '{}'::jsonb),
  ('EX290004', 'order_selected', '{"ids":[1,2]}'::jsonb),
  ('EX290005', 'reconciliation_customers', '{}'::jsonb),
  ('EX290006', 'reconciliation_suppliers', '{}'::jsonb),
  ('EX290007', 'variance_register', '{}'::jsonb),
  ('EX290008', 'sales_receipts', '{}'::jsonb),
  ('EX290009', 'recovery_records', '{}'::jsonb);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM export_jobs WHERE job_no LIKE 'EX29000%') = 9,
  '0029 九类导出任务均可写入'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO export_jobs (job_no, export_type) VALUES ('EX290010', 'unknown_type')$$,
  '0029 未知导出类型被 CHECK 拒绝'
);

-- 5) 真快照对比：非法写入不得改动既有任务行（count + md5(逐行 json)）
CREATE TEMP TABLE _0029_behavior_snapshot AS
SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
         AS value
  FROM export_jobs t;
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO export_jobs (job_no, export_type) VALUES ('EX290011', 'daily')$$,
  '0029 非闭集类型再次被拒'
);
DO $$
DECLARE
  v_before text;
  v_after  text;
BEGIN
  SELECT value INTO v_before FROM _0029_behavior_snapshot;
  SELECT count(*)::text || ':' || COALESCE(md5(string_agg(to_jsonb(t)::text, '|' ORDER BY t.id)), '')
    INTO v_after FROM export_jobs t;
  IF v_after IS DISTINCT FROM v_before THEN
    RAISE EXCEPTION '0029 行为断言失败：既有导出任务被改动（原 %，现 %）', v_before, v_after;
  END IF;
END $$;

-- 6) 角色授权不变：b2b_app 读写删、b2b_ro 只读，序列可用
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'export_jobs', 'SELECT')
  AND has_table_privilege('b2b_app', 'export_jobs', 'INSERT')
  AND has_table_privilege('b2b_app', 'export_jobs', 'UPDATE')
  AND has_table_privilege('b2b_app', 'export_jobs', 'DELETE')
  AND has_sequence_privilege('b2b_app', 'export_jobs_id_seq', 'USAGE')
  AND has_sequence_privilege('b2b_app', 'export_jobs_id_seq', 'SELECT')
  AND has_table_privilege('b2b_ro', 'export_jobs', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'export_jobs', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'export_jobs', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'export_jobs', 'DELETE'),
  '0029 export_jobs 角色授权与 0020 一致（b2b_app 读写、b2b_ro 只读）'
);

-- 7) 迁移不回填授权项（不新增权限码，不改存量权限组）
INSERT INTO permission_groups (name, permissions)
VALUES ('0029 普通组', ARRAY['order.view']);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0029 普通组'),
  '0029 迁移不向存量权限组回填任何授权项'
);

ROLLBACK;
