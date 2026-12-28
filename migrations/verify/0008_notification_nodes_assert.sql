-- =============================================================================
-- 0008 行为断言（PG 17 / 18 均通过）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0008_notification_nodes_assert.sql
-- 判定：看退出码。全部通过打印 ALL 0008 ASSERTIONS PASSED；失败退出码非 0。
-- 口径：只比对 SQLSTATE（23514 / 23505）或布尔事实，不匹配错误文案。
--
-- 覆盖（对应 `0008_notification_nodes.sql` 一项）：
--   T1 节点闭集：原 3 个节点继续可写；节点 5/6 新值可写；未知值拒绝（23514）
--   T2 旧内联 CHECK 已移除，只保留具名 ck_notifications_node
--   T3 列注释含节点 5/6 口径
--   T4 dedupe_key 唯一与 channel 闭集未受影响
--
-- 注意：断言在事务内执行，结束整体 ROLLBACK，不留测试数据。
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on
\pset tuples_only on
\pset format unaligned

BEGIN;

CREATE OR REPLACE FUNCTION pg_temp.expect_sqlstate(
  p_expected text,
  p_sql      text,
  p_label    text
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  v_state text;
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
  RAISE NOTICE 'PASS % (%)', p_label, v_state;
END $$;

CREATE OR REPLACE FUNCTION pg_temp.expect_true(
  p_actual boolean,
  p_label  text
) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF p_actual IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'FAIL %: 期望 true，实际 %', p_label, p_actual;
  END IF;
  RAISE NOTICE 'PASS %', p_label;
END $$;

-- ---------- 种子：最小客户（通知只依赖 customers.id） ----------
INSERT INTO users (openid) VALUES ('o_0008_customer');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH000801' FROM users WHERE openid = 'o_0008_customer';
INSERT INTO customer_levels (name) VALUES ('0008断言等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0008断言公司', '王五', '13900000808', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH000801' AND l.name = '0008断言等级';

-- ---------- T1 节点闭集：旧值兼容 + 新值可写 + 未知值拒绝 ----------
SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'order_submitted', 'inapp', '订单已提交', '0008:order_submitted'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T1a_legacy_order_submitted_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'payment_succeeded', 'inapp', '支付成功', '0008:payment_succeeded'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T1b_legacy_payment_succeeded_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'outbound_created', 'inapp', '订单已出库', '0008:outbound_created'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T1c_legacy_outbound_created_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'delivery_started', 'inapp', '订单开始配送', '0008:delivery_started'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T1d_delivery_started_allowed');

SELECT pg_temp.expect_sqlstate('00000', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'order_signed', 'inapp', '订单已签收', '0008:order_signed'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T1e_order_signed_allowed');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'delivery_unknown_node', 'inapp', '未知节点', '0008:unknown_node'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T1f_unknown_node_rejected');

-- ---------- T2 约束名：旧内联 CHECK 已移除，仅保留具名约束 ----------
SELECT pg_temp.expect_true(
  NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'notifications'::regclass
       AND conname = 'notifications_node_check'
  ),
  'T2a_legacy_node_check_removed'
);

SELECT pg_temp.expect_true(
  (SELECT count(*) = 1 FROM pg_constraint
    WHERE conrelid = 'notifications'::regclass
      AND contype = 'c'
      AND pg_get_constraintdef(oid) ILIKE '%node%'
      AND conname IN ('notifications_node_check', 'ck_notifications_node')),
  'T2b_only_named_node_check_remains'
);

SELECT pg_temp.expect_true(
  (SELECT pg_get_constraintdef(oid) ILIKE '%delivery_started%'
      AND pg_get_constraintdef(oid) ILIKE '%order_signed%'
      AND pg_get_constraintdef(oid) ILIKE '%outbound_created%'
     FROM pg_constraint
    WHERE conrelid = 'notifications'::regclass
      AND conname = 'ck_notifications_node'),
  'T2c_named_node_check_contains_old_and_new_nodes'
);

-- ---------- T3 注释 ----------
SELECT pg_temp.expect_true(
  (SELECT col_description('notifications'::regclass,
                          (SELECT attnum FROM pg_attribute
                            WHERE attrelid = 'notifications'::regclass
                              AND attname = 'node')) LIKE '%delivery_started%'
      AND col_description('notifications'::regclass,
                          (SELECT attnum FROM pg_attribute
                            WHERE attrelid = 'notifications'::regclass
                              AND attname = 'node')) LIKE '%order_signed%'),
  'T3a_node_comment_documents_new_nodes'
);

-- ---------- T4 dedupe_key 与 channel 口径未受影响 ----------
SELECT pg_temp.expect_sqlstate('23505', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'delivery_started', 'inapp', '重复', '0008:delivery_started'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T4a_dedupe_key_unique_unchanged');

SELECT pg_temp.expect_sqlstate('23514', $sql$
  INSERT INTO notifications (customer_id, node, channel, title, dedupe_key)
  SELECT id, 'order_signed', 'sms', '渠道非法', '0008:bad_channel'
  FROM customers WHERE company_name = '0008断言公司'
$sql$, 'T4b_channel_closed_set_unchanged');

ROLLBACK;

\echo ALL 0008 ASSERTIONS PASSED
