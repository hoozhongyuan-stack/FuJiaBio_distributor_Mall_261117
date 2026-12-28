-- =============================================================================
-- B2B 采购商城 · 迁移 0004：M2 交易主链（多券、报价版本、在途支付、通知）
--
-- 为什么新增而不是改 0001–0003：
--   已合并迁移冻结（AGENTS.md §5），本轮只做增量演进；本文件序号 0004。
--   非主链设计输入 `0004_purchase` / `0005_stock_ops` / `0006_finance` 已按 D-08
--   顺延为 `0007`–`0009`，与主链不撞号。
--
-- 内容（对应 PRD V1.4 §7 / §11.1、design/state-machines.md §1–§3、
--        docs/M2-方案与验收用例.md §3.3/§3.5/§6.2）：
--   1) quotes.version_hash：报价快照摘要，提交订单时比对版本
--   2) payments 一单最多一笔在途支付单（部分唯一索引，P1/P5）
--   3) notifications / notification_untouched：首批站内通知与未触达留痕
--   4) order_coupons：一单多券（同一活动券每单限一张）+ 抵扣顺序
--   5) 取消 0001 的单券唯一索引，改非唯一部分索引；旧列保留但 M2 起不再写入
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 报价版本摘要（价格/等级/支付权限/地址/券集合）
-- -----------------------------------------------------------------------------
ALTER TABLE quotes
  ADD COLUMN version_hash text NOT NULL DEFAULT '';

COMMENT ON COLUMN quotes.version_hash IS
  '报价快照摘要（SHA-256 十六进制），提交订单时与 quote_version 比对；M2 起必写';

-- -----------------------------------------------------------------------------
-- 2. 一单最多一笔在途支付单
--    失败/关闭后可重新发起；`unknown` 也算在途，禁止换键重付（P5）。
-- -----------------------------------------------------------------------------
CREATE UNIQUE INDEX ux_payments_inflight ON payments (order_id)
  WHERE status IN ('created', 'pending', 'unknown');

COMMENT ON INDEX ux_payments_inflight IS
  '一单最多一笔在途支付单（created/pending/unknown），重复发起由 23505 兜底';

-- -----------------------------------------------------------------------------
-- 3. 首批通知节点（S9）
--    站内实时，订阅消息未触达时落 notification_untouched 留痕（PRD §12.1）。
--    出库节点先建事件位，实际触发在 M3 出库用例。
-- -----------------------------------------------------------------------------
CREATE TABLE notifications (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  user_id     bigint REFERENCES users(id) ON DELETE SET NULL,
  node        text NOT NULL
              CHECK (node IN ('order_submitted', 'payment_succeeded', 'outbound_created')),
  order_id    bigint REFERENCES orders(id) ON DELETE CASCADE,
  channel     text NOT NULL CHECK (channel IN ('inapp', 'subscribe')),
  title       text NOT NULL,
  body        text NOT NULL DEFAULT '',
  payload     jsonb NOT NULL DEFAULT '{}'::jsonb,
  status      text NOT NULL DEFAULT 'pending'
              CHECK (status IN ('pending', 'sent', 'failed')),
  dedupe_key  text NOT NULL UNIQUE,
  created_at  timestamptz NOT NULL DEFAULT now(),
  sent_at     timestamptz
);
CREATE INDEX ix_notifications_customer ON notifications (customer_id, created_at DESC);

CREATE TABLE notification_untouched (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  node        text NOT NULL,
  order_id    bigint REFERENCES orders(id) ON DELETE CASCADE,
  reason      text NOT NULL CHECK (btrim(reason) <> ''),
  created_at  timestamptz NOT NULL DEFAULT now(),
  UNIQUE (customer_id, node, order_id)
);

COMMENT ON TABLE notification_untouched IS
  '订阅消息未触达留痕（未授权/无订阅/发送失败）；唯一键保证同客户同节点同订单只记一次';

-- -----------------------------------------------------------------------------
-- 4. 订单券明细（D-01：一单可叠加多张券，同一活动券每单限一张）
--    sort_no 决定抵扣展示与退款回退顺序；回退按 sort_no 逆序、加锁按 id 升序。
-- -----------------------------------------------------------------------------
CREATE TABLE order_coupons (
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_id           bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  coupon_instance_id bigint NOT NULL UNIQUE REFERENCES coupon_instances(id) ON DELETE RESTRICT,
  coupon_id          bigint NOT NULL REFERENCES coupons(id) ON DELETE RESTRICT,
  face_cent          bigint NOT NULL CHECK (face_cent >= 0),
  discount_cent      bigint NOT NULL CHECK (discount_cent >= 0),
  sort_no            integer NOT NULL CHECK (sort_no > 0),
  created_at         timestamptz NOT NULL DEFAULT now(),
  UNIQUE (order_id, coupon_id),   -- 同一活动券每单限一张
  UNIQUE (order_id, sort_no),     -- 抵扣顺序不重复
  CONSTRAINT ck_order_coupon_discount_le_face CHECK (discount_cent <= face_cent)
);

COMMENT ON TABLE order_coupons IS
  '一单多券的抵扣明细；一张券实例只能落在一张订单上，同一活动券每单限一张';

-- -----------------------------------------------------------------------------
-- 5. 单券唯一索引 → 多券非唯一部分索引
--    0001 的「同一订单不可占两张券」在多券下不再成立；旧列保留兼容历史数据，
--    但 M2 起不再写入（新写入一律走 order_coupons）。
-- -----------------------------------------------------------------------------
DROP INDEX ux_coupon_instance_occupied_order;
DROP INDEX ux_coupon_instance_used_order;

CREATE INDEX ix_coupon_instances_occupied_order ON coupon_instances (occupied_order_id)
  WHERE occupied_order_id IS NOT NULL;
CREATE INDEX ix_coupon_instances_used_order ON coupon_instances (used_order_id)
  WHERE used_order_id IS NOT NULL;

COMMENT ON COLUMN orders.coupon_instance_id IS
  'M2 起不再写入（多券走 order_coupons）；保留列仅为历史数据与回滚兼容';
COMMENT ON COLUMN quotes.coupon_instance_id IS
  'M2 起不再写入（多券走报价 coupons[]）；保留列仅为历史数据与回滚兼容';

-- -----------------------------------------------------------------------------
-- 6. 运行账号权限（默认权限已覆盖新建对象；显式授予便于排障与断言）
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON
  notifications, notification_untouched, order_coupons
TO b2b_app;
GRANT SELECT ON
  notifications, notification_untouched, order_coupons
TO b2b_ro;

COMMIT;
