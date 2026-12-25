-- =============================================================================
-- B2B 采购商城 · 迁移 0026：协议与版本（B3/S10）
--
-- 范围：
--   1) agreements：协议主档（code 闭集 register / privacy，迁移预置两条，
--      供后台直接按 code 新建版本；本迁移不开放新增协议类型）。
--   2) agreement_versions：协议不可变版本（draft / published / archived）。
--      - 同一协议多版本，`UNIQUE (agreement_id, version_no)` 版本号协议内唯一；
--      - 部分唯一索引 `ux_agreement_published ON agreement_versions(agreement_id)
--        WHERE status = 'published'`：同一协议最多一版生效（与 0018
--        `ux_page_versions_published` 同构）；
--      - 正文为富文本 HTML（`content_html`），写侧统一经既有 `sanitize_detail_html`
--        白名单清洗后落库（不另造清洗器），库层限制 1..50000 字符；
--      - `published_at` 为生效时间：草稿为空，发布时写入；归档/下线保留原生效时间；
--      - 仅 `status`/`published_at` 可写，正文与标题不可改（要改只能新建版本）；
--        库层对 b2b_app 收回表级 UPDATE，只授列级 `UPDATE (status, published_at)`。
--   3) 应用角色授权：b2b_app 对 agreements 只读（预置主档，不允许改/删），
--      对 agreement_versions 可读/新增且仅 `status`/`published_at` 可写（显式收回表级
--      UPDATE 与 DELETE，只授列级 UPDATE）；b2b_ro 只读。
--      同协议串行化由事务级 advisory lock（按 code）承担，不依赖 agreements 行锁。
--
-- 授权口径：**迁移不回填** `agreement.manage`——不给任何存量权限组追加该授权项；
--   该授权项由 `PERMISSION_CODES` 维护，由同时持有 `admin.identity` + `admin.permission`
--   的引导账号经 `PUT /admin/permission-groups/{group_id}/permissions` 向**仅含 Staff 身份**
--   的目标组受控授予（普通持有者不得转授；含非 Staff 身份的目标组 403）。
--
-- 明确不含：不修改 0001–0025 本体；不新建独立协议类型表；不做协议富文本附件上传；
--   不提供删除协议/版本端点（历史可追溯，下线 = published → archived）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 1) 协议主档（code 闭集；迁移预置 register / privacy）
CREATE TABLE agreements (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  code       text NOT NULL UNIQUE CHECK (code IN ('register', 'privacy')),
  name       text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 50),
  created_at timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE agreements IS
  '协议主档（S10）：code 闭集 register / privacy，迁移预置两条，后台按 code 新建版本';
COMMENT ON COLUMN agreements.code IS
  '协议类型闭集：register（注册协议）/ privacy（隐私政策）';
COMMENT ON COLUMN agreements.name IS
  '协议展示名（1–50 字）';

INSERT INTO agreements (code, name)
VALUES ('register', '注册协议'), ('privacy', '隐私政策')
ON CONFLICT (code) DO NOTHING;

-- 2) 协议版本（不可变内容；同协议最多一版 published）
CREATE TABLE agreement_versions (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  agreement_id bigint NOT NULL REFERENCES agreements(id) ON DELETE RESTRICT,
  version_no   integer NOT NULL CHECK (version_no > 0),
  title        text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  content_html text NOT NULL CHECK (char_length(content_html) BETWEEN 1 AND 50000),
  status       text NOT NULL DEFAULT 'draft'
               CHECK (status IN ('draft', 'published', 'archived')),
  published_at timestamptz,
  created_by   bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (agreement_id, version_no),
  -- 草稿无生效时间；published / archived 均保留首次发布时间（归档不抹掉生效时间）
  CHECK ((status = 'draft') = (published_at IS NULL))
);

-- 同一协议最多一版 published（并发发布兜底：23505 由用例层映射为 409）
CREATE UNIQUE INDEX ux_agreement_published
  ON agreement_versions (agreement_id) WHERE status = 'published';

COMMENT ON TABLE agreement_versions IS
  '协议版本（S10）：draft/published/archived；仅 status/published_at 可写，正文与标题不可改（只能发新版本或下线）';
COMMENT ON COLUMN agreement_versions.version_no IS
  '协议内版本号（从 1 递增，同一协议唯一）';
COMMENT ON COLUMN agreement_versions.content_html IS
  '协议正文富文本（HTML 白名单清洗后落库，1–50000 字符；原文不存）';
COMMENT ON COLUMN agreement_versions.status IS
  'draft（草稿）/ published（当前生效，同协议最多一版）/ archived（历史或已下线）';
COMMENT ON COLUMN agreement_versions.published_at IS
  '生效时间（首次发布时间）：草稿为空，发布时写入，归档/下线保留';
COMMENT ON COLUMN agreement_versions.created_by IS
  '新建该版本的后台用户（users.id）；系统写入为空';

-- 3) 应用角色授权（agreements 只读；agreement_versions 可读/新增，仅 status/published_at 可写）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    REVOKE INSERT, UPDATE, DELETE ON agreements FROM b2b_app;
    GRANT SELECT ON agreements TO b2b_app;
    -- 收回表级 UPDATE/DELETE，只授列级 UPDATE（status, published_at）：
    -- 库层保证正文与标题不可改（其它列 UPDATE 42501）。
    REVOKE UPDATE, DELETE ON agreement_versions FROM b2b_app;
    GRANT SELECT, INSERT ON agreement_versions TO b2b_app;
    GRANT UPDATE (status, published_at) ON agreement_versions TO b2b_app;
    GRANT USAGE, SELECT ON SEQUENCE agreements_id_seq, agreement_versions_id_seq TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON agreements, agreement_versions TO b2b_ro;
    GRANT SELECT ON SEQUENCE agreements_id_seq, agreement_versions_id_seq TO b2b_ro;
  END IF;
END $$;

COMMIT;
