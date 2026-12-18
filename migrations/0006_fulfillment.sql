-- =============================================================================
-- B2B 采购商城 · 迁移 0006：M3 履约底座（表结构六项缺口）
--
-- 编号声明（LEO 2026-12-18 修正，不做全量重排）：
--   0005 已被 M2 的 `0005_quotes_expiry_index.sql`（报价过期索引）占用，M3 不得复用；
--   M3 履约本迁移用 `0006`；非主链 `0007_purchase` / `0008_stock_ops` / `0009_finance` 不动。
--   `0001_init.sql` 尾注的模块序号（0004 财务 / 0005 营销装修 / 0006 通知报表 / 0007 导入）
--   已过时，但 0001 已合并，按 AGENTS.md §5 不得修改；实际序列以本注释为准。
--
-- 为什么新增而不是改 0001–0005：
--   已合并迁移冻结（AGENTS.md §5），本轮只做增量演进；本文件序号 0006。
--
-- 内容（恰好六项，只加列/约束/索引，不改旧对象语义）：
--   1) `return_inbounds.source` 增加 'delivery_rejected'（拒收退回，O14 / D-M3-04）：
--      该来源必须带 `delivery_task_id` 且不得带 `cancellation_id`；
--      同一配送任务最多一张拒收退回单（部分唯一索引）。
--   2) `delivery_note_versions` 增加内容快照 `snapshot` 与页数 `page_total`：
--      换仓/改址作废旧版后旧版仍可重现（C16 / D-M3-02）。
--   3) `delivery_notes` 增加 `outbound_id`：送货单与销售出库单一一对应，
--      一出一送（部分唯一索引）。
--   4) `shop_settings` 增加打印参数（单页行数 / 页边距 / 页脚）：C16 版式校准的载体。
--   5) `order_items.delivery_fee_cent` 定为单位费（D-M3-07）：只补注释与非负约束，
--      行合计 = 单位 × 数量由读取端派生，不落冗余列；列缺失时补建（`DEFAULT 0`）。
--   6) `paper_receipts` 增加 `note_version_id`：回单按送货单聚合与 Q13 应交页数重算的依据。
--
-- 明确不含（LEO 2026-12-18 已否决 / 移出）：
--   - `delivery_tasks.handover_note`：交接要求复用订单内部备注，独立列无消费方；
--   - `print_jobs.void_reason`：作废原因已落 `delivery_note_versions.void_reason`，
--     重复列会导致双写不一致。
--
-- 回滚与兼容：
--   - 无 down 迁移，回滚 = 恢复执行前快照（演练记录随 M3-01 交付）；
--   - 新增列一律带默认值或可空，旧行不需要回填，旧代码不读新列即可运行；
--     查询必须显式列名，不依赖 `SELECT *`；
--   - `ADD COLUMN` 带默认值在 PG11+ 是元数据级操作，不重写表；
--     `ADD CONSTRAINT CHECK` 会全表扫描，生产大表按「先 NOT VALID → 回填 → VALIDATE」拆两步。
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚；幂等靠 schema_migrations 去重）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1) return_inbounds：新增「拒收退回」来源
--    0001 的列内联 CHECK 由 PG 自动命名为 `return_inbounds_source_check`，
--    先按该名移除，再用带名约束重建为三值闭集，后续迁移可按名定位。
-- -----------------------------------------------------------------------------
ALTER TABLE return_inbounds DROP CONSTRAINT IF EXISTS return_inbounds_source_check;
ALTER TABLE return_inbounds
  ADD CONSTRAINT ck_return_inbound_source_values CHECK (
    source IN ('cancel_after_outbound', 'delivery_shortage', 'delivery_rejected')
  );

-- 来源与关联字段成对出现：拒收退回与少货共用 delivery_task_id，但不得同时挂取消单
ALTER TABLE return_inbounds DROP CONSTRAINT IF EXISTS ck_return_inbound_source;
ALTER TABLE return_inbounds
  ADD CONSTRAINT ck_return_inbound_source CHECK (
    (source = 'cancel_after_outbound' AND cancellation_id IS NOT NULL AND delivery_task_id IS NULL) OR
    (source = 'delivery_shortage'      AND delivery_task_id IS NOT NULL AND cancellation_id IS NULL) OR
    (source = 'delivery_rejected'      AND delivery_task_id IS NOT NULL AND cancellation_id IS NULL)
  );

-- 同一配送任务最多一张拒收退回单（少货单已有 ux_return_inbounds_task，两者按来源隔离）
CREATE UNIQUE INDEX IF NOT EXISTS ux_return_inbounds_rejected
  ON return_inbounds (delivery_task_id)
  WHERE source = 'delivery_rejected';

COMMENT ON INDEX ux_return_inbounds_rejected IS
  '同一配送任务最多一张拒收退回单（O14 / D-M3-04）';

-- -----------------------------------------------------------------------------
-- 2) 送货单版本：内容快照与页数
--    旧行默认 `{}` / 1 表示「空快照」，打印时按首次建单重建，**不回填历史**。
-- -----------------------------------------------------------------------------
ALTER TABLE delivery_note_versions
  ADD COLUMN snapshot jsonb NOT NULL DEFAULT '{}'::jsonb,
  ADD COLUMN page_total integer NOT NULL DEFAULT 1
    CONSTRAINT ck_note_version_pages CHECK (page_total > 0);

COMMENT ON COLUMN delivery_note_versions.snapshot IS
  '本版内容快照（收货信息/明细/金额/配送参数），作废版据此重现（C16 / D-M3-02）';
COMMENT ON COLUMN delivery_note_versions.page_total IS
  '每联页数；回单应交页数 = 本列 × 2 联（只算 active 版本，Q13 / D-M3-03）';

-- -----------------------------------------------------------------------------
-- 3) 送货单 ↔ 销售出库单
-- -----------------------------------------------------------------------------
ALTER TABLE delivery_notes
  ADD COLUMN outbound_id bigint REFERENCES outbounds(id) ON DELETE RESTRICT;

CREATE UNIQUE INDEX IF NOT EXISTS ux_delivery_notes_outbound
  ON delivery_notes (outbound_id)
  WHERE outbound_id IS NOT NULL;

COMMENT ON COLUMN delivery_notes.outbound_id IS
  '关联的销售出库单；旧单为 NULL（历史无关联），一出一送';
COMMENT ON INDEX ux_delivery_notes_outbound IS
  '同一出库单最多挂一张送货单（NULL 不占用唯一性）';

-- -----------------------------------------------------------------------------
-- 4) 打印参数（C16 版式校准）
--    单行配置表（id 恒为 1），默认值等于仓库现行版式，无需回填。
-- -----------------------------------------------------------------------------
ALTER TABLE shop_settings
  ADD COLUMN print_lines_per_page integer NOT NULL DEFAULT 12
    CONSTRAINT ck_shop_settings_print_lines CHECK (print_lines_per_page BETWEEN 1 AND 40),
  ADD COLUMN print_margin_mm integer NOT NULL DEFAULT 12
    CONSTRAINT ck_shop_settings_print_margin CHECK (print_margin_mm BETWEEN 0 AND 30),
  ADD COLUMN print_footer_note text NOT NULL DEFAULT '';

COMMENT ON COLUMN shop_settings.print_lines_per_page IS
  'A4 三联单页明细行数上限（1–40），超出分页并在续页标注「不单独收款」';
COMMENT ON COLUMN shop_settings.print_margin_mm IS
  '打印页边距（毫米，0–30），用于版式校准，不切断撕纸线';
COMMENT ON COLUMN shop_settings.print_footer_note IS
  '页脚说明（如退换货提示），空串表示不打印';

-- -----------------------------------------------------------------------------
-- 5) order_items.delivery_fee_cent：单位配送费口径（D-M3-07）
--    M2 基线已建该列；列缺失时先补建，保证本迁移在两种起点上都成立。
-- -----------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1
      FROM information_schema.columns
     WHERE table_schema = 'public'
       AND table_name = 'order_items'
       AND column_name = 'delivery_fee_cent'
  ) THEN
    ALTER TABLE order_items ADD COLUMN delivery_fee_cent bigint NOT NULL DEFAULT 0;
  END IF;
END $$;

ALTER TABLE order_items DROP CONSTRAINT IF EXISTS ck_order_items_delivery_fee_nonneg;
ALTER TABLE order_items
  ADD CONSTRAINT ck_order_items_delivery_fee_nonneg CHECK (delivery_fee_cent >= 0);

COMMENT ON COLUMN order_items.delivery_fee_cent IS
  '单位配送费快照（分/销售单位）：行合计 = 单位 × 数量（读取端派生，不落冗余列）；签收按实收数量重算（C18 / D-M3-07）';

-- -----------------------------------------------------------------------------
-- 6) paper_receipts：版本归属（回单按送货单聚合、Q13 页数重算）
-- -----------------------------------------------------------------------------
ALTER TABLE paper_receipts
  ADD COLUMN note_version_id bigint REFERENCES delivery_note_versions(id);

CREATE INDEX IF NOT EXISTS ix_paper_receipts_note_version
  ON paper_receipts (note_version_id);

COMMENT ON COLUMN paper_receipts.note_version_id IS
  '回单对应的送货单版本；NULL = 版本未知（旧行），核对页显式标注，不参与应按 active 版本重算';

COMMIT;
