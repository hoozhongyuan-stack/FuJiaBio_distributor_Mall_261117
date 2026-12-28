-- =============================================================================
-- B2B 采购商城 · 迁移 0009：M4 主链底座（售后 / 退款 / 券回退 / 回补幂等）
--
-- 编号声明（M4-00，2026-12-20，R5）：
--   主链已止于 `0008_notification_nodes.sql`，本迁移占用主链 `0009`；
--   非主链整体后移一位：原设计 `0009_purchase` → `0010_purchase`、
--   `0010_stock_ops` → `0011_stock_ops`、`0011_finance` → `0012_finance`（内容不动，
--   随各自切片引入，引用映射见 `docs/M2-方案与验收用例.md` §7.4 与
--   `docs/M4-方案与验收用例.md` §5.4）。
--   已合并迁移 0001–0008 冻结不改；0008 头部“非主链 0009–0011”为历史原文，不改以免校验和漂移。
--
-- 为什么新增而不是改 0001–0008：
--   已合并迁移冻结（AGENTS.md §5），本轮只做增量演进。
--
-- 内容（恰好 7 项，只加列/约束/索引/表，不改旧对象语义）：
--   1) after_sales 增量：售后说明、发起渠道/客诉代发起标记、收货仓库/收货人/实收不符、
--      发票待核对标记、取消/关闭时间及一致性 CHECK；
--   2) after_sale_items 增量：提成冲减快照、回库成本/金额快照；
--   3) refunds 增量：尝试序号/上一单（失败重试保留旧单）、发起人、线下退款人/收款方/凭证/
--      线下日期、备注、确认人与时间、更新时间；线下必填、成功必有完成时间、同售后单同 attempt
--      唯一、同售后单同时最多一笔活跃退款（pending/processing/unknown）；
--   4) refund_notifications：微信退款结果回调幂等（notification_key 唯一）；
--   5) after_sale_status_logs：售后状态流水（只追加，收回 UPDATE/DELETE）；
--   6) order_coupons 增量：累计已回退券额/状态/时间（部分退款多次回退不超分摊额与面额）；
--   7) 售后回补幂等索引：ux_movements_after_sale_item(ref_id, sku_id)，
--      同一条 after_sale_item 的 return_in 只回补一次。
--
-- 明确不含：
--   - 不改 orders / order_items / coupon_instances 既有列语义；
--   - 不改 stock_movements.kind 闭集（售后回库复用 return_in）；
--   - 不落非主链表（采购/库存作业/财务在 0010–0012 各自切片引入）；
--   - 不改 M3-09 已落下的 `refunds(pending, after_sale_id NULL)` 待办行。
--
-- 回滚与兼容：
--   - 无 down 迁移，回滚 = 恢复执行前快照；
--   - 新增列一律带默认值或可空；after_sales 回填 initiated_channel 后再加配对 CHECK；
--   - 旧行（如有）默认：customer→miniprogram、staff→admin，其余标记 false/0；
--   - 查询必须显式列名，不依赖 SELECT *。
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚；幂等靠 schema_migrations 去重）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1) after_sales：售后说明、发起渠道/客诉标记、收货信息、发票核对、取消/关闭时间
-- -----------------------------------------------------------------------------
ALTER TABLE after_sales
  ADD COLUMN description text NOT NULL DEFAULT '',
  ADD COLUMN initiated_channel text NOT NULL DEFAULT 'miniprogram',
  ADD COLUMN is_complaint boolean NOT NULL DEFAULT false,
  ADD COLUMN warehouse_id bigint REFERENCES warehouses(id) ON DELETE RESTRICT,
  ADD COLUMN received_by bigint REFERENCES users(id) ON DELETE RESTRICT,
  ADD COLUMN received_remark text NOT NULL DEFAULT '',
  ADD COLUMN received_mismatch boolean NOT NULL DEFAULT false,
  ADD COLUMN invoice_check_required boolean NOT NULL DEFAULT false,
  ADD COLUMN cancelled_at timestamptz,
  ADD COLUMN closed_at timestamptz;

-- 历史行（如有）按发起人回填渠道，避免升级时配对 CHECK 阻塞
UPDATE after_sales
   SET initiated_channel = CASE WHEN initiated_by = 'staff' THEN 'admin' ELSE 'miniprogram' END
 WHERE initiated_channel = 'miniprogram' AND initiated_by = 'staff';

ALTER TABLE after_sales
  ADD CONSTRAINT ck_after_sale_channel_values CHECK (
    initiated_channel IN ('miniprogram', 'admin')
  ),
  ADD CONSTRAINT ck_after_sale_channel_pair CHECK (
    (initiated_by = 'customer' AND initiated_channel = 'miniprogram') OR
    (initiated_by = 'staff' AND initiated_channel = 'admin')
  ),
  ADD CONSTRAINT ck_after_sale_complaint CHECK (
    NOT is_complaint OR initiated_by = 'staff'
  ),
  ADD CONSTRAINT ck_after_sale_received CHECK (
    received_at IS NULL OR (received_by IS NOT NULL AND warehouse_id IS NOT NULL)
  ),
  ADD CONSTRAINT ck_after_sale_cancelled CHECK (
    status <> 'cancelled' OR cancelled_at IS NOT NULL
  ),
  ADD CONSTRAINT ck_after_sale_closed CHECK (
    status <> 'closed' OR closed_at IS NOT NULL
  );

COMMENT ON COLUMN after_sales.description IS
  '售后问题说明（与 reason 原因分开；C19 提交必填文本说明，图片走 files(owner_type=after_sale_proof)）';
COMMENT ON COLUMN after_sales.initiated_channel IS
  '发起渠道：miniprogram=客户自助、admin=后台代客发起；与 initiated_by 配对（customer↔miniprogram、staff↔admin）';
COMMENT ON COLUMN after_sales.is_complaint IS
  '客诉代发起标记：仅 initiated_by=staff 可为 true；详情页据此标注「客诉代发起」';
COMMENT ON COLUMN after_sales.warehouse_id IS
  '退货收货仓库（需退货售后登记实收时必填；refund_only 可空）';
COMMENT ON COLUMN after_sales.received_mismatch IS
  '实收与申请不符转人工核对标记：实收<申请量或可回库+破损<实收时置 true，不自动退款';
COMMENT ON COLUMN after_sales.invoice_check_required IS
  '已开票订单退货退款后的待核对标记（原发票保留，提示财务核对/红冲）';

-- -----------------------------------------------------------------------------
-- 2) after_sale_items：提成冲减与回库成本快照
-- -----------------------------------------------------------------------------
ALTER TABLE after_sale_items
  ADD COLUMN commission_reversal_cent bigint NOT NULL DEFAULT 0,
  ADD COLUMN restock_unit_cost numeric(28,8),
  ADD COLUMN restock_value numeric(28,8) NOT NULL DEFAULT 0;

ALTER TABLE after_sale_items
  ADD CONSTRAINT ck_asi_commission_reversal_nonneg CHECK (commission_reversal_cent >= 0),
  ADD CONSTRAINT ck_asi_restock_unit_cost_nonneg CHECK (
    restock_unit_cost IS NULL OR restock_unit_cost >= 0
  ),
  ADD CONSTRAINT ck_asi_restock_value_nonneg CHECK (restock_value >= 0),
  ADD CONSTRAINT ck_asi_restock_shape CHECK (
    restock_qty > 0 OR (restock_value = 0 AND restock_unit_cost IS NULL)
  );

COMMENT ON COLUMN after_sale_items.commission_reversal_cent IS
  '本行退款触发的提成冲减额（分，正数表示应冲减额）；固定按退回数量、比例按实际退回货款，结算以负向明细入账（§4.4）';
COMMENT ON COLUMN after_sale_items.restock_unit_cost IS
  '回库成本单价快照（元/基础单位，取原销售出库成本；破损/不可回库不记）';
COMMENT ON COLUMN after_sale_items.restock_value IS
  '回库金额快照（元）= 回库基础数量 × restock_unit_cost（C05 数量与金额同进）';

-- -----------------------------------------------------------------------------
-- 3) refunds：重试链、线下退款信息与活跃互斥
-- -----------------------------------------------------------------------------
ALTER TABLE refunds
  ADD COLUMN attempt_no integer NOT NULL DEFAULT 1,
  ADD COLUMN previous_refund_id bigint REFERENCES refunds(id) ON DELETE RESTRICT,
  ADD COLUMN initiated_by bigint REFERENCES users(id) ON DELETE SET NULL,
  ADD COLUMN refund_person text,
  ADD COLUMN payee text,
  ADD COLUMN voucher_file_id bigint REFERENCES files(id) ON DELETE SET NULL,
  ADD COLUMN offline_paid_date date,
  ADD COLUMN remark text NOT NULL DEFAULT '',
  ADD COLUMN confirmed_by bigint REFERENCES users(id) ON DELETE SET NULL,
  ADD COLUMN confirmed_at timestamptz,
  ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();

ALTER TABLE refunds
  ADD CONSTRAINT ck_refunds_attempt_positive CHECK (attempt_no > 0),
  ADD CONSTRAINT ck_refunds_offline_target CHECK (
    channel <> 'offline'
    OR status = 'pending'
    OR (btrim(COALESCE(refund_person, '')) <> '' AND btrim(COALESCE(payee, '')) <> '')
  ),
  ADD CONSTRAINT ck_refunds_succeeded_finished CHECK (
    status <> 'succeeded' OR finished_at IS NOT NULL
  ),
  ADD CONSTRAINT ck_refunds_previous_not_self CHECK (
    previous_refund_id IS NULL OR previous_refund_id <> id
  ),
  ADD CONSTRAINT ck_refunds_confirmed_pair CHECK (
    confirmed_at IS NULL OR confirmed_by IS NOT NULL
  );

CREATE UNIQUE INDEX IF NOT EXISTS ux_refunds_after_sale_attempt
  ON refunds (after_sale_id, attempt_no)
  WHERE after_sale_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS ux_refunds_active_after_sale
  ON refunds (after_sale_id)
  WHERE after_sale_id IS NOT NULL
    AND status IN ('pending', 'processing', 'unknown');

CREATE INDEX IF NOT EXISTS ix_refunds_status
  ON refunds (status, created_at);

COMMENT ON COLUMN refunds.attempt_no IS
  '同售后单退款尝试序号（从 1 起）；失败核实后重试生成新单 attempt_no+1、新 out_refund_no，旧单保留';
COMMENT ON COLUMN refunds.previous_refund_id IS
  '失败重试链：指向被重试的旧退款单（旧单不覆盖、不删除）';
COMMENT ON COLUMN refunds.refund_person IS
  '线下退款实际退款人（channel=offline 且已进入处理/成功时必填）';
COMMENT ON COLUMN refunds.payee IS
  '线下退款收款方（channel=offline 且已进入处理/成功时必填）';
COMMENT ON COLUMN refunds.voucher_file_id IS
  '线下退款凭证文件（files.id，私有附件按售后/退款主体鉴权）';
COMMENT ON INDEX ux_refunds_active_after_sale IS
  '同一售后单同时最多一笔活跃退款（pending/processing/unknown），unknown 禁止重复发起';
COMMENT ON INDEX ux_refunds_after_sale_attempt IS
  '同一售后单每次重试尝试序号唯一，旧失败单保留';

-- M3-09 已落下的退款待办行：after_sale_id 为空、status=pending，不受上述部分唯一索引约束

-- -----------------------------------------------------------------------------
-- 4) refund_notifications：微信退款结果回调幂等（同 payment_notifications 口径）
-- -----------------------------------------------------------------------------
CREATE TABLE refund_notifications (
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  notification_key text NOT NULL UNIQUE,
  refund_id        bigint REFERENCES refunds(id) ON DELETE SET NULL,
  out_refund_no    text NOT NULL,
  verified         boolean NOT NULL DEFAULT false,
  payload_sha256   text NOT NULL,
  result           text NOT NULL DEFAULT 'received'
                   CHECK (result IN ('received', 'applied', 'duplicate', 'anomaly', 'rejected')),
  received_at      timestamptz NOT NULL DEFAULT now(),
  processed_at     timestamptz
);
CREATE INDEX ix_refund_notifications_refund ON refund_notifications (refund_id);

COMMENT ON TABLE refund_notifications IS
  '微信退款结果通知幂等表：notification_key 唯一，同一条通知重复投递只处理一次（M4-04）';

-- -----------------------------------------------------------------------------
-- 5) after_sale_status_logs：售后状态流水（只追加）
-- -----------------------------------------------------------------------------
CREATE TABLE after_sale_status_logs (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  after_sale_id bigint NOT NULL REFERENCES after_sales(id) ON DELETE RESTRICT,
  from_status   text,
  to_status     text NOT NULL,
  event         text NOT NULL CHECK (btrim(event) <> ''),
  operator_id   bigint REFERENCES users(id) ON DELETE SET NULL,
  reason        text,
  request_id    text,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_after_sale_status_logs_after_sale
  ON after_sale_status_logs (after_sale_id, created_at);

COMMENT ON TABLE after_sale_status_logs IS
  '售后状态变更流水（只追加）：每个 A1–A9 迁移一条，含操作者与请求号；更正走新增记录，不 UPDATE/DELETE';

REVOKE UPDATE, DELETE ON after_sale_status_logs FROM b2b_app;

-- -----------------------------------------------------------------------------
-- 6) order_coupons：累计券回退记录（部分退款多次回退不超分摊额/面额）
-- -----------------------------------------------------------------------------
ALTER TABLE order_coupons
  ADD COLUMN restored_cent bigint NOT NULL DEFAULT 0,
  ADD COLUMN restored_status text,
  ADD COLUMN restored_at timestamptz;

ALTER TABLE order_coupons
  ADD CONSTRAINT ck_order_coupon_restored_nonneg CHECK (restored_cent >= 0),
  ADD CONSTRAINT ck_order_coupon_restored_cap CHECK (
    restored_cent <= discount_cent AND restored_cent <= face_cent
  ),
  ADD CONSTRAINT ck_order_coupon_restored_shape CHECK (
    (restored_cent = 0 AND restored_status IS NULL AND restored_at IS NULL) OR
    (restored_cent > 0 AND restored_status IS NOT NULL
                     AND restored_status IN ('available', 'expired')
                     AND restored_at IS NOT NULL)
  );

COMMENT ON COLUMN order_coupons.restored_cent IS
  '已随退款累计回退的优惠额（分）；每次以剩余分摊额调用 plan_coupon_refund，上限 min(face_cent, discount_cent)';
COMMENT ON COLUMN order_coupons.restored_status IS
  '最近一次回退后的券实例状态：available=未过期且活动有效，expired=已过期/活动停用';
COMMENT ON COLUMN order_coupons.restored_at IS
  '最近一次券回退时间';

-- -----------------------------------------------------------------------------
-- 7) 售后回补幂等索引（复用 stock_movements.kind='return_in'）
-- -----------------------------------------------------------------------------
DROP INDEX IF EXISTS ux_movements_after_sale_item;
CREATE UNIQUE INDEX ux_movements_after_sale_item
  ON stock_movements (ref_id, sku_id)
  WHERE ref_type = 'after_sale_item' AND kind = 'return_in';

COMMENT ON INDEX ux_movements_after_sale_item IS
  '同一售后明细（after_sale_items.id）同一 SKU 的 return_in 只能回补一次；重复验收/并发由 23505 兜底';

COMMIT;
