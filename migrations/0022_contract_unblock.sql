-- =============================================================================
-- B2B 采购商城 · 迁移 0022：四项契约阻塞（首页公告条槽位 + 配送员独立收益字段）
--
-- 范围：
--   1) notices：首页公告条运营位（与 0018 的 banners / nav_items / popup_ads 同形态：
--      上下线状态 + 生效时间窗 + 排序 + 可选公开图片/链接）。
--      `title` 即公告正文（纯文本 1–100 字），按 `sort_no, id` 升序返回；旧数据无公告时
--      `/home-layout` 返回空数组 `notices: []`，不报错、不改旧表。
--   2) delivery_tasks.courier_fee_cent：可空的配送员收益字段（分），默认 NULL=未配置；
--      与成本可见性字段 `delivery_fee_cent` / `estimated_delivery_fee_cent` 分离，
--      出库建任务时按 `delivery_fee_rules` 业务规则快照写入；未配置返回 null 而不是拿成本值顶替。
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

-- 配送员收益字段：可空、默认 NULL（未配置业务规则时不回落成本值）；与成本口径字段分离。
ALTER TABLE delivery_tasks
  ADD COLUMN courier_fee_cent bigint CHECK (courier_fee_cent IS NULL OR courier_fee_cent >= 0);

-- 应用角色授权按表按需收窄：公告无删除端点，不授予 DELETE；序列只授本表 identity 序列。
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    -- 0018 的 ALTER DEFAULT PRIVILEGES 会默认授予 DELETE；公告无删除端点，此处显式收回。
    REVOKE DELETE ON notices FROM b2b_app;
    GRANT SELECT, INSERT, UPDATE ON notices TO b2b_app;
    GRANT USAGE, SELECT ON SEQUENCE notices_id_seq TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON notices TO b2b_ro;
    GRANT SELECT ON SEQUENCE notices_id_seq TO b2b_ro;
  END IF;
END $$;

COMMIT;
