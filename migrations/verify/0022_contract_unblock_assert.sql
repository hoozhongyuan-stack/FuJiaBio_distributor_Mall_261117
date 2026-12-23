-- =============================================================================
-- 0022 行为断言（首页公告条槽位：notices 表 / 闭集 / 时间窗 / 链接 / 权限）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0022_contract_unblock_assert.sql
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

SELECT pg_temp.expect_true(
  to_regclass('public.notices') IS NOT NULL,
  '0022 notices 表存在'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'notices'
      AND column_name IN ('id','title','image_file_id','link_type','link_ref',
                          'sort_no','status','start_at','end_at',
                          'created_by','created_at','updated_at')) = 12,
  '0022 notices 列齐全'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'notices', 'SELECT')
  AND has_table_privilege('b2b_app', 'notices', 'INSERT')
  AND has_table_privilege('b2b_app', 'notices', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'notices', 'DELETE'),
  '0022 b2b_app 可读写公告但无 DELETE（无删除端点）'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_login', 'notices', 'SELECT')
  AND has_table_privilege('b2b_login', 'notices', 'INSERT')
  AND has_table_privilege('b2b_login', 'notices', 'UPDATE')
  AND NOT has_table_privilege('b2b_login', 'notices', 'DELETE'),
  '0022 b2b_login 继承公告读写且无 DELETE'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'notices', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'notices', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'notices', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'notices', 'DELETE'),
  '0022 b2b_ro 只读公告'
);
SELECT pg_temp.expect_true(
  has_sequence_privilege('b2b_app', 'notices_id_seq', 'USAGE')
  AND has_sequence_privilege('b2b_app', 'notices_id_seq', 'SELECT')
  AND has_sequence_privilege('b2b_ro', 'notices_id_seq', 'SELECT'),
  '0022 仅按需授予 notices_id_seq 序列权限'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM information_schema.columns
           WHERE table_schema = 'public' AND table_name = 'delivery_tasks'
             AND column_name = 'courier_fee_cent' AND is_nullable = 'YES'
             AND data_type = 'bigint')
  AND EXISTS (SELECT 1 FROM pg_constraint
               WHERE conrelid = 'delivery_tasks'::regclass
                 AND contype = 'c'
                 AND pg_get_constraintdef(oid) LIKE '%courier_fee_cent%'),
  '0022 delivery_tasks.courier_fee_cent 可空且有非负 CHECK'
);

-- 旧数据兼容：无公告时查询仍为空集（不报错）
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM notices WHERE title = '0022 不存在的公告') = 0,
  '0022 无历史公告数据时返回空集'
);

-- 合法公告可写；默认 disabled，不自动对外。
INSERT INTO notices (title) VALUES ('0022 默认关闭公告');
SELECT pg_temp.expect_true(
  (SELECT status FROM notices WHERE title = '0022 默认关闭公告') = 'disabled',
  '0022 公告默认 disabled'
);

-- 标题空 / 过长被拒
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title) VALUES ('   ')$$,
  '公告标题不可为空白'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title) VALUES (repeat('公', 101))$$,
  '公告标题不超过 100 字'
);

-- 状态 / 链接类型闭集
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title, status) VALUES ('状态非法', 'online')$$,
  '公告状态闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title, link_type) VALUES ('链接非法', 'wechat')$$,
  '公告链接类型闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title, link_type, link_ref) VALUES ('url 缺链接', 'url', '')$$,
  'url 链接必须有 link_ref'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title, sort_no) VALUES ('排序为负', -1)$$,
  '公告排序不能为负'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notices (title, start_at, end_at)
    VALUES ('时间窗倒置', now(), now() - interval '1 hour')$$,
  '公告结束时间必须晚于开始时间'
);

ROLLBACK;
