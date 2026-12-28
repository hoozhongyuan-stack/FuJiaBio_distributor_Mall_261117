-- =============================================================================
-- 0018 行为断言（M5-01 营销装修：7 表 / 版本唯一 published / 组件闭集 / 时间窗）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0018_marketing_decoration_assert.sql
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
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
END $$;

-- 7 张表存在
SELECT pg_temp.expect_true(
  to_regclass('public.pages') IS NOT NULL AND to_regclass('public.page_versions') IS NOT NULL
  AND to_regclass('public.page_components') IS NOT NULL AND to_regclass('public.banners') IS NOT NULL
  AND to_regclass('public.nav_items') IS NOT NULL AND to_regclass('public.popup_ads') IS NOT NULL
  AND to_regclass('public.materials') IS NOT NULL,
  'M5-01 装修 7 表齐全'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes WHERE tablename = 'page_versions' AND indexname = 'ux_page_versions_published'),
  '同页唯一 published 部分唯一索引存在'
);

-- 同页最多一版 published（23505）
INSERT INTO pages (slug, title) VALUES ('home-0018', '0018 首页');
INSERT INTO page_versions (page_id, version_no, status, title)
SELECT id, 1, 'published', 'v1' FROM pages WHERE slug = 'home-0018';
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO page_versions (page_id, version_no, status, title)
    SELECT id, 2, 'published', 'v2' FROM pages WHERE slug = 'home-0018'$$,
  '同页第二版 published 被拒'
);
-- 版本号页内唯一（23505）
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO page_versions (page_id, version_no, status, title)
    SELECT id, 1, 'draft', 'dup' FROM pages WHERE slug = 'home-0018'$$,
  '同页版本号重复被拒'
);
-- 组件类型闭集（23514）
INSERT INTO page_versions (page_id, version_no, status, title)
SELECT id, 2, 'draft', 'v2draft' FROM pages WHERE slug = 'home-0018';
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO page_components (version_id, component_type, sort_no)
    SELECT v.id, 'video_live', 1 FROM page_versions v JOIN pages p ON p.id = v.page_id
     WHERE p.slug = 'home-0018' AND v.version_no = 2$$,
  '组件类型闭集拒绝非法值'
);
-- 组件排序版本内唯一（23505）
INSERT INTO page_components (version_id, component_type, sort_no)
SELECT v.id, 'notice', 1 FROM page_versions v JOIN pages p ON p.id = v.page_id
 WHERE p.slug = 'home-0018' AND v.version_no = 2;
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO page_components (version_id, component_type, sort_no)
    SELECT v.id, 'rich_text', 1 FROM page_versions v JOIN pages p ON p.id = v.page_id
     WHERE p.slug = 'home-0018' AND v.version_no = 2$$,
  '组件排序同版本唯一'
);
-- 组件 config 大小上限（64 KiB，23514）
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO page_components (version_id, component_type, sort_no, title, config)
    SELECT v.id, 'rich_text', 2, 'oversize', jsonb_build_object('text', repeat('a', 70000))
      FROM page_versions v JOIN pages p ON p.id = v.page_id
     WHERE p.slug = 'home-0018' AND v.version_no = 2$$,
  '组件 config 超过 64 KiB 被拒'
);
-- 时间窗校验（23514）
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO banners (title, start_at, end_at)
    VALUES ('时间窗非法', now(), now() - interval '1 hour')$$,
  'Banner 结束时间必须晚于开始时间'
);
-- materials.file_id 唯一（23505）
INSERT INTO users (openid) VALUES ('o_0018_material');
INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
SELECT '0018/key-a', 'private', 'image/png', 10, repeat('a', 64), id FROM users WHERE openid = 'o_0018_material';
INSERT INTO materials (file_id, name, kind)
SELECT id, '素材A', 'image' FROM files WHERE storage_key = '0018/key-a';
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO materials (file_id, name, kind)
    SELECT id, '素材重复', 'image' FROM files WHERE storage_key = '0018/key-a'$$,
  'materials.file_id 唯一'
);

ROLLBACK;
