-- =============================================================================
-- B2B 采购商城 · 迁移 0012：M4-04 退款执行护栏
--
-- 编号声明（2026-12-20，R6）：
--   主链已推进到 0011（M4-03 售后退货回库护栏），本迁移占用主链 `0012`；
--   非主链再次整体后移一位：
--   原设计 `0012_purchase` → `0013_purchase`、`0013_stock_ops` → `0014_stock_ops`、
--   `0014_finance` → `0015_finance`（内容不动，随各自切片引入；引用映射见
--   `docs/M2-方案与验收用例.md` §7.4 与 `docs/M4-方案与验收用例.md` §5.4）。
--   已合并/冻结的 `0009`、`0010`、`0011` 头部历史编号不改；实际序列以本文件与文档为准。
--
-- 为什么新增：
--   M4-04 退款执行复用 0001/0009 的 `refunds` / `refund_notifications` / `order_coupons`
--   列与唯一索引；本迁移补两条库层护栏与一个查询索引（不改变既有合法行形状）：
--   1) ck_refunds_fail_reason_not_blank：失败原因若填写不得为空白（拒绝 "   " 这类占位）；
--   2) ck_refund_notifications_processed_shape：通知 result='received' 与 processed_at
--      必须成对——未处理时 result=received 且 processed_at 为空，处理完成后必须写 processed_at；
--   3) ix_refunds_order_created：按订单查退款记录（时间倒序）的支撑索引。
--
-- 明确不含：
--   - 不改 0001–0011 任何迁移本体；
--   - 不收紧 0009 既有断言所覆盖的合法形状（failed 允许 null 原因、offline processing
--     允许未填 voucher 的兼容历史行；线下凭证/失败原因由 M4-04 用例与门面强校验）；
--   - 不新增退款状态值；不改变 M3-09 `refunds(pending, after_sale_id NULL)` 待办行语义。
--
-- 锁序（AGENTS.md R3，M4-04 登记）：
--   发起 = 订单（orders FOR UPDATE）→ 售后单（after_sales FOR UPDATE）→ 取号 → refunds INSERT；
--   成功入账/确认/回调 = refunds（FOR UPDATE）→ orders（FOR UPDATE）→ after_sales（FOR UPDATE）
--   → 券实例（coupon_instance_id 升序）→ order_coupons 更新 → 订单行/订单/售后单条件更新。
--
-- 执行方式：b2b-migrate（文件自带事务包裹）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

ALTER TABLE refunds
  ADD CONSTRAINT ck_refunds_fail_reason_not_blank CHECK (
    fail_reason IS NULL OR btrim(fail_reason) <> ''
  );

ALTER TABLE refund_notifications
  ADD CONSTRAINT ck_refund_notifications_processed_shape CHECK (
    (result = 'received') = (processed_at IS NULL)
  );

CREATE INDEX IF NOT EXISTS ix_refunds_order_created
  ON refunds (order_id, created_at DESC, id DESC);

COMMENT ON CONSTRAINT ck_refunds_fail_reason_not_blank ON refunds IS
  '退款失败原因若填写不得为空白（M4-04；失败单保留原因供重试链核对）';
COMMENT ON CONSTRAINT ck_refund_notifications_processed_shape ON refund_notifications IS
  '退款通知处理形状：received 必须未处理（processed_at IS NULL），其余结论必须有 processed_at（M4-04）';
COMMENT ON INDEX ix_refunds_order_created IS
  '按订单查退款记录（时间倒序）的支撑索引（M4-04）';

COMMIT;
