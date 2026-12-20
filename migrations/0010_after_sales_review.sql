-- =============================================================================
-- B2B 采购商城 · 迁移 0010：M4-02 售后申请与审核护栏（约束 + 列表/占用索引）
--
-- 编号声明（2026-12-20，R6）：
--   主链已推进到 0009，本迁移占用主链 `0010`；非主链整体后移一位：
--   原设计 `0009_purchase` → `0011_purchase`、`0010_stock_ops` → `0012_stock_ops`、
--   `0011_finance` → `0013_finance`（内容不动，随各自切片引入；引用映射见
--   `docs/M2-方案与验收用例.md` §7.4 与 `docs/M4-方案与验收用例.md` §5.4）。
--   0009 头部“非主链 0010–0012”为冻结历史原文，不改；实际序列以本文件与文档为准。
--
-- 为什么新增：
--   M4-02 售后申请/审核只使用 0001+0009 已有表与列，无需新增业务列；本迁移只补
--   审核状态不变量（数据完整性）与列表/占用查询所需索引，避免后续切片再补。
--
-- 内容（只加约束/索引，不改旧数据；历史行如需修复须先人工处理并留审计）：
--   1) ck_after_sale_reviewed_pair：reviewed_by / reviewed_at 必须同时为空或同时非空；
--   2) ck_after_sale_reviewed_status：approved / awaiting_goods / rejected 必须有审核人 + 审核时间；
--   3) ck_after_sale_rejected_reason：rejected 必填非空 reject_reason；
--   4) ck_after_sale_review_clears_pending：pending_review 不得有 reviewed_at；
--   5) ck_after_sale_complaint_initiator：客诉代发起（is_complaint）必须有 initiator_id；
--   6) ix_after_sales_customer_created：客户侧「我的售后」按时间倒序分页；
--   7) ix_after_sale_items_order_item：审核通过时按订单行汇总处理中占用。
--
-- 锁序（AGENTS.md R3，M4-02 登记）：
--   提交/撤回只锁售后单行或只读；审核 = 订单（FOR UPDATE）→ 售后单（FOR UPDATE）
--   → 售后明细聚合读（occupied）→ 售后单条件更新 + 状态流水追加。
--
-- 执行方式：b2b-migrate（文件自带事务包裹）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

ALTER TABLE after_sales
  ADD CONSTRAINT ck_after_sale_reviewed_pair CHECK (
    (reviewed_by IS NULL) = (reviewed_at IS NULL)
  ),
  ADD CONSTRAINT ck_after_sale_reviewed_status CHECK (
    status NOT IN ('approved', 'awaiting_goods', 'rejected')
    OR (reviewed_by IS NOT NULL AND reviewed_at IS NOT NULL)
  ),
  ADD CONSTRAINT ck_after_sale_rejected_reason CHECK (
    status <> 'rejected' OR btrim(COALESCE(reject_reason, '')) <> ''
  ),
  ADD CONSTRAINT ck_after_sale_review_clears_pending CHECK (
    status <> 'pending_review' OR reviewed_at IS NULL
  ),
  ADD CONSTRAINT ck_after_sale_complaint_initiator CHECK (
    NOT is_complaint OR initiator_id IS NOT NULL
  );

COMMENT ON CONSTRAINT ck_after_sale_reviewed_pair ON after_sales IS
  '审核人/审核时间成对出现：要么同时为空，要么同时非空（M4-02）';
COMMENT ON CONSTRAINT ck_after_sale_reviewed_status ON after_sales IS
  '审核通过/待收货/驳回必须同时有审核人与审核时间（M4-02 P2-3）';
COMMENT ON CONSTRAINT ck_after_sale_rejected_reason ON after_sales IS
  '驳回必须带非空理由（U143 展示给客户）';
COMMENT ON CONSTRAINT ck_after_sale_review_clears_pending ON after_sales IS
  '待审核不得已有审核时间（审核只能从 pending_review 条件更新一次）';

CREATE INDEX IF NOT EXISTS ix_after_sales_customer_created
  ON after_sales (customer_id, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS ix_after_sale_items_order_item
  ON after_sale_items (order_item_id);

COMMENT ON INDEX ix_after_sales_customer_created IS
  '客户侧售后列表（按本人 + 时间倒序分页，M4-02）';
COMMENT ON INDEX ix_after_sale_items_order_item IS
  '审核通过时按订单行汇总处理中占用数量/金额（M4-02 D-M4-03）';

COMMIT;
