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
--   列与唯一索引；本迁移补两条库层护栏：
--   1) ck_refunds_offline_voucher：线下退款进入非 pending 状态前必须登记凭证文件
--      （U134：退款人/收款方/凭证必填；0009 已约束 refund_person/payee）；
--   2) ck_refunds_failed_reason：退款单置 failed 必须带失败原因（U141 旧单保留原因）。
--
-- 明确不含：
--   - 不改 0001–0011 任何迁移本体；
--   - 不新增退款状态值；不改变 M3-09 `refunds(pending, after_sale_id NULL)` 待办行语义。
--
-- 兼容：0011 及之前无退款执行写入口；历史/演示库若存在 channel='offline' 且已进入
--   processing/succeeded/unknown 但缺凭证，或 failed 但 fail_reason 为空，须先人工回填，
--   否则本迁移会整体回滚。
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
  ADD CONSTRAINT ck_refunds_offline_voucher CHECK (
    channel <> 'offline' OR status = 'pending' OR voucher_file_id IS NOT NULL
  ),
  ADD CONSTRAINT ck_refunds_failed_reason CHECK (
    status <> 'failed' OR btrim(COALESCE(fail_reason, '')) <> ''
  );

COMMENT ON CONSTRAINT ck_refunds_offline_voucher ON refunds IS
  '线下退款进入非 pending 状态前必须登记凭证文件（U134；M4-04）';
COMMENT ON CONSTRAINT ck_refunds_failed_reason ON refunds IS
  '退款单 failed 必须记录失败原因，旧单保留供重试链核对（U141；M4-04）';

COMMIT;
