-- =============================================================================
-- B2B 采购商城 · 迁移 0008：履约通知节点 5/6（M3-12）
--
-- 编号声明（M3-12，2026-12-19）：
--   `0007_return_rejection_kind.sql` 已随 M3-08 并入 main；本迁移占用主链 `0008`。
--   非主链随之后移：`0009_purchase` / `0010_stock_ops` / `0011_finance`（内容不动）。
--   `0006_fulfillment.sql` / `0007_return_rejection_kind.sql` 头部为冻结原文，不改。
--
-- 背景（M3 §6.2 M3-12 / S12 / U73 / U78 / U79）：
--   履约通知节点 4/5/6 = 出库完成 / 开始配送 / 签收完成；`notifications.node`
--   在 0004 的内联 CHECK 只允许前三个节点（order_submitted / payment_succeeded /
--   outbound_created），节点 5/6 无法落库。
--
-- 内容（恰好一项）：
--   1) 放宽 `notifications.node` 闭集：保留原 3 个节点，新增 `delivery_started`
--      （节点 5：开始配送）与 `order_signed`（节点 6：签收完成）。
--      0004 的列内联 CHECK 由 PG 自动命名为 `notifications_node_check`，先按该名移除，
--      再用带名约束 `ck_notifications_node` 重建为完整闭集，后续迁移可按名定位。
--
-- 明确不含：
--   - 不改 `notification_untouched` 结构（无 node CHECK，按客户/节点/订单唯一）；
--   - 不改 `outbox_events` 结构（履约事件类型为自由文本）；
--   - 不改历史通知行与既有节点语义。
--
-- 回滚与兼容：
--   - 无 down 迁移，回滚 = 恢复执行前快照；
--   - 只放宽 CHECK，旧节点值仍合法，历史行不需要回填；旧代码不写新值即可继续运行；
--   - 新增闭集校验会扫描 `notifications` 全表，生产大表按「先 NOT VALID → VALIDATE」拆两步，
--     本迁移表量小，单事务直接 ADD CONSTRAINT。
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚；幂等靠 schema_migrations 去重）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1) 通知节点闭集：原 3 个 + 履约节点 5/6
-- -----------------------------------------------------------------------------
ALTER TABLE notifications DROP CONSTRAINT IF EXISTS notifications_node_check;
ALTER TABLE notifications
  ADD CONSTRAINT ck_notifications_node CHECK (node IN (
    'order_submitted','payment_succeeded','outbound_created',
    'delivery_started','order_signed'));

COMMENT ON COLUMN notifications.node IS
  '通知节点闭集：order_submitted/payment_succeeded/outbound_created/delivery_started/order_signed（M3-12 节点 5/6）';

COMMIT;
