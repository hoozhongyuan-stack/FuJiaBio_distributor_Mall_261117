-- =============================================================================
-- 0019 通知中心与订阅（M5-03，D-M5-11/12）
--
-- 1) notifications 扩展为 9 节点闭集，并增加 read_at（通知中心已读状态）；
-- 2) notification_templates：节点级模板（title / body_template，支持 {{payload字段}}）；
-- 3) notification_settings：站内/订阅开关与本地网关模式（success/failure/disabled，不接真微信）；
-- 4) customer_subscription_preferences：客户订阅意向与授权留痕；
-- 5) notification_send_attempts：订阅发送尝试/结果记录（sent/failed/untouched，去重键唯一）。
-- 复用既有 outbox / notifications / notification_untouched，不新建第二套队列。
-- =============================================================================
BEGIN;

-- 1. 通知节点扩展为 9 节点全量闭集（M5-03 冻结）
ALTER TABLE notifications DROP CONSTRAINT IF EXISTS ck_notifications_node;
ALTER TABLE notifications DROP CONSTRAINT IF EXISTS notifications_node_check;
ALTER TABLE notifications ADD CONSTRAINT ck_notifications_node CHECK (
  node IN (
    'order_submitted', 'payment_succeeded', 'outbound_created',
    'delivery_assigned', 'delivery_started', 'order_signed',
    'after_sale_updated', 'refund_result', 'coupon_arrived'
  )
);
ALTER TABLE notifications ADD COLUMN IF NOT EXISTS read_at timestamptz;
CREATE INDEX IF NOT EXISTS ix_notifications_customer_page
  ON notifications (customer_id, created_at DESC, id DESC);

ALTER TABLE notification_untouched DROP CONSTRAINT IF EXISTS ck_notification_untouched_node;
ALTER TABLE notification_untouched ADD CONSTRAINT ck_notification_untouched_node CHECK (
  node IN (
    'order_submitted', 'payment_succeeded', 'outbound_created',
    'delivery_assigned', 'delivery_started', 'order_signed',
    'after_sale_updated', 'refund_result', 'coupon_arrived'
  )
);

-- 2. 通知模板（未配置时使用内置默认模板；配置后按 {{key}} 用事件 payload 渲染）
CREATE TABLE notification_templates (
  node          text PRIMARY KEY CHECK (
                  node IN (
                    'order_submitted', 'payment_succeeded', 'outbound_created',
                    'delivery_assigned', 'delivery_started', 'order_signed',
                    'after_sale_updated', 'refund_result', 'coupon_arrived'
                  )
                ),
  title         text NOT NULL CHECK (char_length(btrim(title)) BETWEEN 1 AND 100),
  body_template text NOT NULL CHECK (char_length(btrim(body_template)) BETWEEN 1 AND 500),
  updated_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now()
);

-- 3. 通知开关与本地网关模式（单例行 id=1）
CREATE TABLE notification_settings (
  id                smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
  inapp_enabled     boolean NOT NULL DEFAULT true,
  subscribe_enabled boolean NOT NULL DEFAULT true,
  gateway_mode      text NOT NULL DEFAULT 'success'
                    CHECK (gateway_mode IN ('success', 'failure', 'disabled')),
  updated_by        bigint REFERENCES users(id) ON DELETE SET NULL,
  updated_at        timestamptz NOT NULL DEFAULT now()
);
INSERT INTO notification_settings (id) VALUES (1) ON CONFLICT (id) DO NOTHING;

-- 4. 客户订阅意向/授权留痕（按客户+节点唯一）
CREATE TABLE customer_subscription_preferences (
  customer_id   bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  node          text NOT NULL CHECK (
                  node IN (
                    'order_submitted', 'payment_succeeded', 'outbound_created',
                    'delivery_assigned', 'delivery_started', 'order_signed',
                    'after_sale_updated', 'refund_result', 'coupon_arrived'
                  )
                ),
  subscribed    boolean NOT NULL DEFAULT false,
  authorized_at timestamptz,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (customer_id, node)
);

-- 5. 订阅发送尝试/结果记录（发送记录 + 失败重试 + 未触达留痕）
CREATE TABLE notification_send_attempts (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  notification_id bigint REFERENCES notifications(id) ON DELETE SET NULL,
  customer_id     bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  node            text NOT NULL CHECK (
                    node IN (
                      'order_submitted', 'payment_succeeded', 'outbound_created',
                      'delivery_assigned', 'delivery_started', 'order_signed',
                      'after_sale_updated', 'refund_result', 'coupon_arrived'
                    )
                  ),
  order_id        bigint REFERENCES orders(id) ON DELETE SET NULL,
  channel         text NOT NULL DEFAULT 'subscribe' CHECK (channel IN ('inapp', 'subscribe')),
  gateway         text NOT NULL DEFAULT 'local' CHECK (char_length(btrim(gateway)) > 0),
  status          text NOT NULL CHECK (status IN ('pending', 'sent', 'failed', 'untouched')),
  reason          text NOT NULL DEFAULT '',
  dedupe_key      text NOT NULL UNIQUE,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_notification_send_attempts_notification
  ON notification_send_attempts (notification_id, id);

COMMENT ON TABLE notification_templates IS '通知模板（节点级，覆盖内置默认文案；{{key}} 取事件 payload）';
COMMENT ON TABLE notification_settings IS '通知开关与本地订阅网关模式（success/failure/disabled；真实微信网关归 V4）';
COMMENT ON TABLE customer_subscription_preferences IS '客户订阅意向与授权留痕（客户+节点唯一）';
COMMENT ON TABLE notification_send_attempts IS '订阅发送记录（成功/失败/未触达 + 原因 + 去重键）';

-- 应用角色读写授权（与 0017/0018 同口径）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON
      notification_templates, notification_settings,
      customer_subscription_preferences, notification_send_attempts
      TO b2b_app;
    GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON
      notification_templates, notification_settings,
      customer_subscription_preferences, notification_send_attempts
      TO b2b_ro;
    GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;
  END IF;
END $$;

COMMIT;
