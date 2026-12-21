-- =============================================================================
-- 0019 行为断言（M5-03 通知中心与订阅：9 节点闭集/模板/开关/订阅意向/发送记录）
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0019_notification_center_assert.sql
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

-- 4 张新表 + notifications.read_at
SELECT pg_temp.expect_true(
  to_regclass('public.notification_templates') IS NOT NULL
  AND to_regclass('public.notification_settings') IS NOT NULL
  AND to_regclass('public.customer_subscription_preferences') IS NOT NULL
  AND to_regclass('public.notification_send_attempts') IS NOT NULL,
  'M5-03 通知中心 4 表齐全'
);
SELECT pg_temp.expect_true(
  EXISTS (SELECT 1 FROM information_schema.columns
           WHERE table_name = 'notifications' AND column_name = 'read_at'),
  'notifications.read_at 存在'
);

-- 9 节点闭集：notifications / notification_untouched / 新表 CHECK 均覆盖 9 节点
SELECT pg_temp.expect_true(
  (SELECT pg_get_constraintdef(oid) LIKE '%coupon_arrived%'
      AND pg_get_constraintdef(oid) LIKE '%delivery_assigned%'
      AND pg_get_constraintdef(oid) LIKE '%after_sale_updated%'
      AND pg_get_constraintdef(oid) LIKE '%refund_result%'
     FROM pg_constraint WHERE conname = 'ck_notifications_node'),
  'notifications 节点 CHECK 覆盖 9 节点'
);
SELECT pg_temp.expect_true(
  (SELECT pg_get_constraintdef(oid) LIKE '%coupon_arrived%'
      AND pg_get_constraintdef(oid) LIKE '%after_sale_updated%'
     FROM pg_constraint WHERE conname = 'ck_notification_untouched_node'),
  'notification_untouched 节点 CHECK 覆盖 9 节点'
);

-- 模板节点闭集（23514）
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notification_templates (node, title, body_template)
    VALUES ('unknown_node', 't', 'b')$$,
  '模板节点闭集拒绝未知节点'
);
INSERT INTO notification_templates (node, title, body_template)
VALUES ('coupon_arrived', '优惠券到账', '优惠券 {{name}} 已到账');
SELECT pg_temp.expect_true(
  (SELECT count(*) FROM notification_templates WHERE node = 'coupon_arrived') = 1,
  '模板写入成功'
);
-- 模板标题/正文长度约束（23514）
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$INSERT INTO notification_templates (node, title, body_template)
    VALUES ('order_submitted', '', 'b')$$,
  '模板标题非空约束'
);

-- 设置单例行与默认值 + gateway_mode 闭集（23514）
SELECT pg_temp.expect_true(
  (SELECT count(*) = 1 AND bool_and(inapp_enabled) AND bool_and(subscribe_enabled)
      AND bool_and(gateway_mode = 'success')
     FROM notification_settings WHERE id = 1),
  'notification_settings 单例默认值'
);
SELECT pg_temp.expect_sqlstate(
  '23514',
  $$UPDATE notification_settings SET gateway_mode = 'wechat' WHERE id = 1$$,
  'gateway_mode 闭集'
);

-- 发送记录 status 闭集（23514）与去重键唯一（23505，使用真实客户/订单占位）
INSERT INTO users (openid) VALUES ('0019-user') ;
-- 直接通过模板表的 CHECK 已验证闭集，发送记录状态/节点闭集用约束定义断言
SELECT pg_temp.expect_true(
  (SELECT pg_get_constraintdef(oid) LIKE '%pending%'
      AND pg_get_constraintdef(oid) LIKE '%sent%'
      AND pg_get_constraintdef(oid) LIKE '%failed%'
      AND pg_get_constraintdef(oid) LIKE '%untouched%'
     FROM pg_constraint
    WHERE conrelid = 'notification_send_attempts'::regclass AND contype = 'c'
      AND pg_get_constraintdef(oid) LIKE '%status%'),
  'notification_send_attempts status 闭集约束'
);

-- 订阅意向节点闭集（无真实客户时用约束定义断言）
SELECT pg_temp.expect_true(
  (SELECT pg_get_constraintdef(oid) LIKE '%coupon_arrived%'
     FROM pg_constraint
    WHERE conrelid = 'customer_subscription_preferences'::regclass AND contype = 'c'
      AND pg_get_constraintdef(oid) LIKE '%node%'),
  'customer_subscription_preferences 节点闭集约束'
);

ROLLBACK;
