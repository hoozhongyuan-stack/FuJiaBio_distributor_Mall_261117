-- =============================================================================
-- B2B 采购商城 · 迁移 0022：四项契约阻塞（首页公告条槽位）
--
-- 范围（1 表）：
--   notices：首页公告条运营位（与 0018 的 banners / nav_items / popup_ads 同形态：
--   上下线状态 + 生效时间窗 + 排序 + 可选公开图片/链接）。
--   `title` 即公告正文（纯文本 1–100 字），按 `sort_no, id` 升序返回；旧数据无公告时
--   `/home-layout` 返回空数组 `notices: []`，不报错、不改旧表。
--
-- 明确不含：不修改 0001–0021 本体；不新增授权项（沿用 marketing.decorate）；
--   不改动 orders 既有索引（客户订单筛选始终按 customer_id 收窄，已有
--   ix_orders_customer_time (customer_id, placed_at DESC) 覆盖日期区间与排序）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 首页公告条（字段形态与 banners / nav_items / popup_ads 保持一致）
CREATE TABLE notices (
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

-- 应用角色读写授权（与 0018 同口径：b2b_app DML、b2b_ro 只读、序列使用）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON notices TO b2b_app;
    GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON notices TO b2b_ro;
    GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;
  END IF;
END $$;

COMMIT;
