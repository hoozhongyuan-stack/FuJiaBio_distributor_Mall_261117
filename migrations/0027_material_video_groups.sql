-- =============================================================================
-- B2B 采购商城 · 迁移 0027：视频素材与素材分组（B3/S9）
--
-- 范围：
--   1) materials.kind 闭集扩为 ('image', 'video', 'file')（原为 image / file）；
--      存量行 kind='image' 保持不变。
--   2) material_groups(id, name UNIQUE, sort_no, created_by, created_at)：
--      素材分组（名称 1..100 字唯一、sort_no >= 0、创建人可空）。
--   3) materials.group_id bigint NULL REFERENCES material_groups(id)
--      ON DELETE SET NULL：删除分组只解绑，不删素材；存量行 group_id 保持 NULL
--      （默认「未分组」）；索引 (group_id, created_at DESC) 供分组筛选与计数。
--   4) 应用角色最小权限：
--      - b2b_app：materials / material_groups 均 SELECT/INSERT/UPDATE/DELETE
--        （两者都有删除端点：素材删除、分组删除仅解绑）；序列 USAGE/SELECT；
--      - b2b_ro：仅 SELECT（表与序列）。
--      本迁移不新增/不回填任何授权项。
--
-- 授权口径：**迁移不回填** `material.manage`——不给任何存量权限组追加该授权项；
--   该授权项由 `PERMISSION_CODES` 维护，并同时纳入 `SENSITIVE_PERMISSIONS` 与
--   `BOOTSTRAP_GRANTABLE_PERMISSIONS`，由同时持有 `admin.identity` + `admin.permission`
--   的引导账号经 `PUT /admin/permission-groups/{group_id}/permissions` 向**仅含 Staff 身份**
--   的目标组受控授予（普通持有者不得转授；含非 Staff 身份的目标组 403）。
--   `marketing.decorate` 保留为装修引用侧权限，不再用于素材写操作。
--
-- 明确不含：不修改 0001–0026 本体；不做服务端转码/截帧（只存原始文件与元数据）；
--   不新增素材/分组删除以外的物理删除路径；不给 b2b_ro 写权限。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 1) materials.kind 闭集扩为 image / video / file（存量行不变）
ALTER TABLE materials DROP CONSTRAINT IF EXISTS materials_kind_check;
ALTER TABLE materials
  ADD CONSTRAINT materials_kind_check CHECK (kind IN ('image', 'video', 'file'));

-- 2) 素材分组
CREATE TABLE material_groups (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name       text NOT NULL UNIQUE CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
  sort_no    integer NOT NULL DEFAULT 0 CHECK (sort_no >= 0),
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE material_groups IS
  '素材分组（S9）：删除分组仅解绑素材（materials.group_id ON DELETE SET NULL），不删除素材';
COMMENT ON COLUMN material_groups.name IS
  '分组名称（去首尾空白后 1–100 字，全表唯一）';
COMMENT ON COLUMN material_groups.sort_no IS
  '排序号（非负整数，列表按 sort_no, id 升序）';
COMMENT ON COLUMN material_groups.created_by IS
  '创建该分组的后台用户（users.id）；系统写入为空';

-- 3) materials.group_id + 索引（存量行保持 NULL，即默认「未分组」）
ALTER TABLE materials
  ADD COLUMN group_id bigint REFERENCES material_groups(id) ON DELETE SET NULL;

CREATE INDEX ix_materials_group_created
  ON materials (group_id, created_at DESC);

COMMENT ON COLUMN materials.group_id IS
  '所属素材分组（material_groups.id）；NULL 表示未分组；删除分组时自动置 NULL';
COMMENT ON COLUMN materials.kind IS
  '素材类型闭集：image（图片）/ video（视频，仅存原始文件与元数据，不转码截帧）/ file（文件）';

-- 4) 应用角色最小权限（两者均有删除端点，故授予 DELETE；b2b_ro 只读）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON materials, material_groups TO b2b_app;
    GRANT USAGE, SELECT ON SEQUENCE material_groups_id_seq TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON materials, material_groups TO b2b_ro;
    GRANT SELECT ON SEQUENCE material_groups_id_seq TO b2b_ro;
  END IF;
END $$;

COMMIT;
