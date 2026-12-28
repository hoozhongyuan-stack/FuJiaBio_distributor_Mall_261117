-- =============================================================================
-- B2B 采购商城 · 迁移 0018：营销装修（M5-01）
--
-- 范围（7 表）：
--   1) pages / page_versions / page_components：微页面与不可变版本、结构化组件；
--      同一页最多一版 published（部分唯一索引），版本号页内唯一。
--   2) banners / nav_items / popup_ads：首页运营位（上下线状态 + 生效时间窗 + 排序）。
--   3) materials：素材登记（file_id 唯一，不复制字节，读取沿用 /files/{id} 鉴权）。
--
-- 明确不含：不修改 0001–0017 本体；不建附件字节副本；不新增授权项（marketing.decorate 在应用层登记）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 1) 微页面
CREATE TABLE pages (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  slug       text NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,63}$'),
  title      text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  status     text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'published', 'offline')),
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- 2) 微页面版本（已发布/归档/下线版本内容只读，只追加新版本或切换状态）
CREATE TABLE page_versions (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  page_id      bigint NOT NULL REFERENCES pages(id) ON DELETE RESTRICT,
  version_no   integer NOT NULL CHECK (version_no > 0),
  status       text NOT NULL DEFAULT 'draft'
               CHECK (status IN ('draft', 'published', 'archived', 'offline')),
  title        text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  remark       text NOT NULL DEFAULT '' CHECK (char_length(remark) <= 500),
  created_by   bigint REFERENCES users(id) ON DELETE SET NULL,
  published_at timestamptz,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (page_id, version_no)
);
-- 同一微页面最多一版 published
CREATE UNIQUE INDEX ux_page_versions_published ON page_versions (page_id) WHERE status = 'published';

-- 3) 页面组件（版本内容；sort_no 版本内唯一且 > 0）
CREATE TABLE page_components (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  version_id     bigint NOT NULL REFERENCES page_versions(id) ON DELETE CASCADE,
  component_type text NOT NULL
                 CHECK (component_type IN ('banner', 'notice', 'product_grid', 'category_grid',
                                           'coupon_grid', 'rich_text', 'image')),
  sort_no        integer NOT NULL CHECK (sort_no > 0),
  title          text NOT NULL DEFAULT '' CHECK (char_length(title) <= 100),
  config         jsonb NOT NULL DEFAULT '{}'::jsonb
                 CHECK (jsonb_typeof(config) = 'object' AND pg_column_size(config) <= 65536),
  ref_ids        bigint[] NOT NULL DEFAULT '{}',
  created_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (version_id, sort_no)
);

-- 4) 首页 Banner / 导航 / 弹窗广告（上下线状态 + 生效时间窗 + 排序）
CREATE TABLE banners (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  title         text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  image_file_id bigint REFERENCES files(id) ON DELETE RESTRICT,
  link_type     text NOT NULL DEFAULT 'none'
                CHECK (link_type IN ('none', 'page', 'product', 'category', 'coupon', 'url')),
  link_ref      text NOT NULL DEFAULT '' CHECK (char_length(link_ref) <= 500),
  sort_no       integer NOT NULL DEFAULT 0 CHECK (sort_no >= 0),
  status        text NOT NULL DEFAULT 'disabled' CHECK (status IN ('enabled', 'disabled')),
  start_at      timestamptz,
  end_at        timestamptz,
  created_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (start_at IS NULL OR end_at IS NULL OR end_at > start_at),
  CHECK (link_type <> 'url' OR link_ref <> '')
);

CREATE TABLE nav_items (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  title         text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  image_file_id bigint REFERENCES files(id) ON DELETE RESTRICT,
  link_type     text NOT NULL DEFAULT 'none'
                CHECK (link_type IN ('none', 'page', 'product', 'category', 'coupon', 'url')),
  link_ref      text NOT NULL DEFAULT '' CHECK (char_length(link_ref) <= 500),
  sort_no       integer NOT NULL DEFAULT 0 CHECK (sort_no >= 0),
  status        text NOT NULL DEFAULT 'disabled' CHECK (status IN ('enabled', 'disabled')),
  start_at      timestamptz,
  end_at        timestamptz,
  created_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (start_at IS NULL OR end_at IS NULL OR end_at > start_at),
  CHECK (link_type <> 'url' OR link_ref <> '')
);

CREATE TABLE popup_ads (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  title         text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  image_file_id bigint REFERENCES files(id) ON DELETE RESTRICT,
  link_type     text NOT NULL DEFAULT 'none'
                CHECK (link_type IN ('none', 'page', 'product', 'category', 'coupon', 'url')),
  link_ref      text NOT NULL DEFAULT '' CHECK (char_length(link_ref) <= 500),
  sort_no       integer NOT NULL DEFAULT 0 CHECK (sort_no >= 0),
  status        text NOT NULL DEFAULT 'disabled' CHECK (status IN ('enabled', 'disabled')),
  start_at      timestamptz,
  end_at        timestamptz,
  created_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (start_at IS NULL OR end_at IS NULL OR end_at > start_at),
  CHECK (link_type <> 'url' OR link_ref <> '')
);

-- 5) 素材登记（仅业务归属；字节存于文件存储，file_id 唯一）
CREATE TABLE materials (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  file_id    bigint NOT NULL UNIQUE REFERENCES files(id) ON DELETE RESTRICT,
  name       text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
  kind       text NOT NULL DEFAULT 'image' CHECK (kind IN ('image', 'file')),
  created_by bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);

-- 应用角色读写授权（与 0017 同口径：b2b_app DML、b2b_ro 只读、序列使用）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON
      pages, page_versions, page_components, banners, nav_items, popup_ads, materials
      TO b2b_app;
    GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON
      pages, page_versions, page_components, banners, nav_items, popup_ads, materials
      TO b2b_ro;
    GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;
  END IF;
END $$;

COMMIT;
