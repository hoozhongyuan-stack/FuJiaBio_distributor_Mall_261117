-- =============================================================================
-- 0027 行为断言（materials.kind 扩 video / material_groups / group_id + 索引 /
-- 约束 / 删组只解绑 / 角色最小权限 / 不回填 material.manage）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0027_material_video_groups_assert.sql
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
  to_regclass('public.materials') IS NOT NULL
  AND to_regclass('public.material_groups') IS NOT NULL,
  '0027 materials / material_groups 表存在'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'material_groups'
      AND column_name IN ('id', 'name', 'sort_no', 'created_by', 'created_at')) = 5
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'material_groups') = 5,
  '0027 material_groups 列齐全且无多余列'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'materials'
      AND column_name IN ('id', 'file_id', 'name', 'kind', 'created_by', 'created_at', 'group_id')) = 7
  AND (SELECT count(*) FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'materials') = 7,
  '0027 materials 列齐全（新增 group_id）且无多余列'
);
SELECT pg_temp.expect_true(
  (SELECT is_nullable FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'materials'
      AND column_name = 'group_id') = 'YES',
  '0027 materials.group_id 可空（存量未分组）'
);

-- 2) kind 闭集扩为 image / video / file（非法值 23514）
INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
VALUES ('0027/file-image', 'public', 'image/png', 1, repeat('a', 64)),
       ('0027/file-video', 'public', 'video/mp4', 1, repeat('b', 64)),
       ('0027/file-video-2', 'public', 'video/mp4', 1, repeat('d', 64)),
       ('0027/file-file', 'public', 'application/pdf', 1, repeat('c', 64));
INSERT INTO materials (file_id, name, kind)
SELECT id, '0027-图片', 'image' FROM files WHERE storage_key = '0027/file-image';
INSERT INTO materials (file_id, name, kind)
SELECT id, '0027-视频', 'video' FROM files WHERE storage_key = '0027/file-video';
INSERT INTO materials (file_id, name, kind)
SELECT id, '0027-文件', 'file' FROM files WHERE storage_key = '0027/file-file';
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO materials (file_id, name, kind)
    SELECT id, '0027-非法', 'audio' FROM files WHERE storage_key = '0027/file-image'$$,
  '0027 materials.kind 闭集拒绝非法值'
);
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM materials WHERE kind IN ('image', 'video', 'file')) = 3,
  '0027 materials.kind 接受 image/video/file'
);

-- 3) material_groups 约束：name 唯一、非空白、sort_no 非负
INSERT INTO material_groups (name, sort_no) VALUES ('0027-分组A', 1);
SELECT pg_temp.expect_sqlstate(
  '23505',
  $$INSERT INTO material_groups (name) VALUES ('0027-分组A')$$,
  '0027 分组 name 唯一'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO material_groups (name) VALUES ('   ')$$,
  '0027 分组 name 不得为空白'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO material_groups (name, sort_no) VALUES ('0027-负排序', -1)$$,
  '0027 分组 sort_no 不得为负'
);

-- 4) 分组筛选索引存在
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM pg_indexes
           WHERE schemaname = 'public' AND tablename = 'materials'
             AND indexname = 'ix_materials_group_created'
             AND indexdef LIKE '%(group_id, created_at DESC)%'),
  '0027 索引 ix_materials_group_created (group_id, created_at DESC) 存在'
);

-- 5) 删除分组只解绑：素材仍在、group_id 归 NULL
INSERT INTO materials (file_id, name, kind, group_id)
SELECT id, '0027-入组素材', 'video',
       (SELECT id FROM material_groups WHERE name = '0027-分组A')
  FROM files WHERE storage_key = '0027/file-video-2';
SELECT pg_temp.expect_true(
  (SELECT group_id IS NOT NULL FROM materials WHERE name = '0027-入组素材'),
  '0027 素材可入组'
);
DELETE FROM material_groups WHERE name = '0027-分组A';
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM materials WHERE name = '0027-入组素材') = 1
  AND (SELECT group_id IS NULL FROM materials WHERE name = '0027-入组素材'),
  '0027 删除分组后素材仍在且 group_id 归 NULL（ON DELETE SET NULL）'
);

-- 6) 角色最小权限：b2b_app 读写删、b2b_ro 只读
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_app', 'materials', 'SELECT')
  AND has_table_privilege('b2b_app', 'materials', 'INSERT')
  AND has_table_privilege('b2b_app', 'materials', 'UPDATE')
  AND has_table_privilege('b2b_app', 'materials', 'DELETE')
  AND has_table_privilege('b2b_app', 'material_groups', 'SELECT')
  AND has_table_privilege('b2b_app', 'material_groups', 'INSERT')
  AND has_table_privilege('b2b_app', 'material_groups', 'UPDATE')
  AND has_table_privilege('b2b_app', 'material_groups', 'DELETE')
  AND has_sequence_privilege('b2b_app', 'material_groups_id_seq', 'USAGE')
  AND has_sequence_privilege('b2b_app', 'material_groups_id_seq', 'SELECT'),
  '0027 b2b_app 对 materials / material_groups 具备 DML 与序列权限'
);
SELECT pg_temp.expect_true(
  has_table_privilege('b2b_ro', 'materials', 'SELECT')
  AND has_table_privilege('b2b_ro', 'material_groups', 'SELECT')
  AND has_sequence_privilege('b2b_ro', 'material_groups_id_seq', 'SELECT')
  AND NOT has_table_privilege('b2b_ro', 'materials', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'materials', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'materials', 'DELETE')
  AND NOT has_table_privilege('b2b_ro', 'material_groups', 'INSERT')
  AND NOT has_table_privilege('b2b_ro', 'material_groups', 'UPDATE')
  AND NOT has_table_privilege('b2b_ro', 'material_groups', 'DELETE'),
  '0027 b2b_ro 仅只读 materials / material_groups'
);

-- 7) 迁移不回填 material.manage
INSERT INTO permission_groups (name, permissions)
VALUES ('0027 普通组', ARRAY['order.view']);
SELECT pg_temp.expect_true(
  (SELECT permissions = ARRAY['order.view'] FROM permission_groups WHERE name = '0027 普通组'),
  '0027 普通权限组不被自动追加 material.manage'
);

ROLLBACK;
