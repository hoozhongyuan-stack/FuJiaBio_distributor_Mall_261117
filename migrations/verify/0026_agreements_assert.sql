-- =============================================================================
-- 0026 行为断言（协议主档 / 版本表 / 部分唯一索引 / 约束 / 权限 / 不回填）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0026_agreements_assert.sql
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
  to_regclass('public.agreements') IS NOT NULL
  AND to_regclass('public.agreement_versions') IS NOT NULL,
  '0026 agreements / agreement_versions 表存在'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'agreements'
      AND column_name IN ('id', 'code', 'name', 'created_at')) = 4
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'agreements') = 4,
  '0026 agreements 列齐全且无多余列'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'agreement_versions'
      AND column_name IN ('id', 'agreement_id', 'version_no', 'title', 'content_html',
                          'status', 'published_at', 'created_by', 'created_at')) = 9
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'agreement_versions') = 9,
  '0026 agreement_versions 列齐全且无多余列'
);
SELECT pg_temp.expect_true(
  (SELECT data_type FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'agreement_versions'
      AND column_name = 'content_html') = 'text',
  '0026 正文列 content_html 为 text 富文本'
);

-- 2) 预置协议主档（register / privacy）
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM agreements WHERE code IN ('register', 'privacy')) = 2
  AND (SELECT count(*) FROM agreements) = 2,
  '0026 迁移预置 register / privacy 两条协议主档'
);

-- 3) 约束：code 闭集 / version_no > 0 / 唯一(agreement_id, version_no) / 草稿与生效时间互斥
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreements (code, name) VALUES ('unknown', '非法协议')$$,
  '0026 协议 code 闭集'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
    SELECT id, 0, '非法版本', '<p>x</p>' FROM agreements WHERE code = 'register'$$,
  '0026 version_no 必须为正'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
    SELECT id, 1, '  ', '<p>x</p>' FROM agreements WHERE code = 'register'$$,
  '0026 标题不得为空白'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
    SELECT id, 1, '空正文', '' FROM agreements WHERE code = 'register'$$,
  '0026 正文不得为空'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreement_versions (agreement_id, version_no, title, content_html, status)
    SELECT id, 1, '非法状态', '<p>x</p>', 'offline' FROM agreements WHERE code = 'register'$$,
  '0026 状态闭集 draft/published/archived'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreement_versions (agreement_id, version_no, title, content_html, status)
    SELECT id, 1, '已发布缺生效时间', '<p>x</p>', 'published' FROM agreements WHERE code = 'register'$$,
  '0026 published 必须带 published_at'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO agreement_versions
      (agreement_id, version_no, title, content_html, status, published_at)
    SELECT id, 1, '草稿带生效时间', '<p>x</p>', 'draft', now()
      FROM agreements WHERE code = 'register'$$,
  '0026 草稿不得带 published_at'
);

-- 4) 版本号协议内唯一 + 同一协议最多一版 published（部分唯一索引）
INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
SELECT id, 1, '注册协议 v1', '<p>第一版</p>' FROM agreements WHERE code = 'register';
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
    SELECT id, 1, '重复版本号', '<p>dup</p>' FROM agreements WHERE code = 'register'$$,
  '0026 同协议版本号唯一'
);
-- 不同协议可用相同版本号
INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
SELECT id, 1, '隐私政策 v1', '<p>隐私第一版</p>' FROM agreements WHERE code = 'privacy';
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM agreement_versions WHERE version_no = 1) = 2,
  '0026 不同协议版本号互不冲突'
);

-- 发布 v1 后再发布同协议另一版必须撞部分唯一索引（23505）
UPDATE agreement_versions
   SET status = 'published', published_at = now()
 WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
   AND version_no = 1;
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO agreement_versions
      (agreement_id, version_no, title, content_html, status, published_at)
    SELECT id, 2, '并发第二版', '<p>v2</p>', 'published', now()
      FROM agreements WHERE code = 'register'$$,
  '0026 同协议最多一版 published（部分唯一索引 23505）'
);
-- 已发布版本可条件归档（状态迁移），发布新版后仅新版 published
UPDATE agreement_versions
   SET status = 'archived'
 WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
   AND version_no = 1;
INSERT INTO agreement_versions (agreement_id, version_no, title, content_html)
SELECT id, 2, '注册协议 v2', '<p>第二版</p>' FROM agreements WHERE code = 'register';
UPDATE agreement_versions
   SET status = 'published', published_at = now()
 WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
   AND version_no = 2;
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM agreement_versions
    WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
      AND status = 'published') = 1
  AND (SELECT status FROM agreement_versions
        WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
          AND version_no = 1) = 'archived'
  AND (SELECT published_at IS NOT NULL FROM agreement_versions
        WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
          AND version_no = 1),
  '0026 发布新版后旧版 archived 且保留生效时间，仅新版 published'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE schemaname = 'public' AND tablename = 'agreement_versions'
             AND indexname = 'ux_agreement_published'
             AND indexdef LIKE '%WHERE (status = ''published''::text)%'),
  '0026 部分唯一索引 ux_agreement_published 存在'
);

-- 5) 角色授权（agreements 只读；agreement_versions 无表级 UPDATE/DELETE，
--    仅列级 UPDATE(status, published_at)；正文与标题库层不可改）
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'agreements', 'SELECT')
  AND NOT has_table_privilege('b2b_app', 'agreements', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'agreements', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'agreements', 'DELETE')
  AND has_table_privilege('b2b_app', 'agreement_versions', 'SELECT')
  AND has_table_privilege('b2b_app', 'agreement_versions', 'INSERT')
  AND NOT has_table_privilege('b2b_app', 'agreement_versions', 'UPDATE')
  AND NOT has_table_privilege('b2b_app', 'agreement_versions', 'DELETE')
  AND NOT has_table_privilege('b2b_login', 'agreement_versions', 'UPDATE')
  AND NOT has_table_privilege('b2b_login', 'agreement_versions', 'DELETE'),
  '0026 b2b_app 对 agreements 只读、对 agreement_versions 无表级 UPDATE/DELETE'
);
SELECT pg_temp.expect_true(
  has_column_privilege('b2b_app', 'agreement_versions', 'status', 'UPDATE')
  AND has_column_privilege('b2b_app', 'agreement_versions', 'published_at', 'UPDATE')
  AND has_column_privilege('b2b_login', 'agreement_versions', 'status', 'UPDATE')
  AND has_column_privilege('b2b_login', 'agreement_versions', 'published_at', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'agreement_versions', 'title', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'agreement_versions', 'content_html', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'agreement_versions', 'version_no', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'agreement_versions', 'agreement_id', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'agreement_versions', 'created_by', 'UPDATE')
  AND NOT has_column_privilege('b2b_app', 'agreement_versions', 'created_at', 'UPDATE'),
  '0026 b2b_app 仅可列级更新 status/published_at（正文/标题等其它列不可写）'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'agreements', 'SELECT')
  AND has_table_privilege('b2b_ro', 'agreement_versions', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'agreements', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'agreement_versions', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'agreement_versions', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'agreement_versions', 'DELETE'),
  '0026 b2b_ro 只读协议与版本'
);

-- 5b) 直接以 b2b_app 角色尝试更新其它列必须被库层拒绝（42501）
SET LOCAL ROLE b2b_app;
SELECT pg_temp.expect_sqlstate(
  '42501',
  $$UPDATE agreement_versions SET title = '被篡改标题'
     WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
       AND version_no = 1$$,
  '0026 b2b_app 更新 title 被拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '42501',
  $$UPDATE agreement_versions SET content_html = '<p>被篡改正文</p>'
     WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
       AND version_no = 1$$,
  '0026 b2b_app 更新 content_html 被拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '42501',
  $$UPDATE agreement_versions SET version_no = 99
     WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
       AND version_no = 1$$,
  '0026 b2b_app 更新 version_no 被拒绝'
);
SELECT pg_temp.expect_sqlstate(
  '42501',
  $$DELETE FROM agreement_versions
     WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
       AND version_no = 1$$,
  '0026 b2b_app 删除版本被拒绝'
);
RESET ROLE;

-- 6) 迁移不回填 agreement.manage
INSERT INTO permission_groups (name, permissions)
VALUES ('0026 普通组', ARRAY['order.view']);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0026 普通组'),
  '0026 普通权限组不被自动追加 agreement.manage'
);

ROLLBACK;
