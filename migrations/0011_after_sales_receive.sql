-- =============================================================================
-- B2B 采购商城 · 迁移 0011：M4-03 售后收货与退货回库护栏
--
-- 编号声明（2026-12-20，R6）：
--   主链已推进到 0010（0009 售后/退款底座、0010 售后审核护栏），本迁移占用主链
--   `0011`；非主链再次整体后移一位：
--   原设计 `0009_purchase` → `0012_purchase`、`0010_stock_ops` → `0013_stock_ops`、
--   `0011_finance` → `0014_finance`（内容不动，随各自切片引入；引用映射见
--   `docs/M2-方案与验收用例.md` §7.4 与 `docs/M4-方案与验收用例.md` §5.4）。
--   已合并/冻结的 `0009`、`0010` 头部历史编号不改；实际序列以本文件与文档为准。
--
-- 为什么新增：
--   M4-03 收货登记（A6：awaiting_goods → refund_pending）与退货回库成本快照复用
--   0009 的列与 `ux_movements_after_sale_item` 唯一索引；本迁移补两条库层护栏：
--   1) ck_after_sale_return_received：退货退款进入 refund_pending/refunding/refunded/closed
--      之前必须已登记实收（received_at + received_by + warehouse_id），防止绕过收货直接退款；
--   2) ck_asi_restock_cost_required：restock_qty > 0 时必须同时落原出库成本单价与回库金额
--      （数量与金额同进、破损不计；D-M4-08/D-M4-09；零成本赠品允许单价与金额为 0）。
--
-- 明确不含：
--   - 不改 0001–0010 任何迁移本体；
--   - 不改 after_sales_items 既有列语义，不新增业务列；
--   - 不新增库存流水 kind：售后回库复用 `kind='return_in'`、`ref_type='after_sale_item'`。
--
-- 兼容：0010 及之前无售后收货写入入口；历史/演示库若存在 kind='return_refund' 且
--   已进入退款态却缺收货信息的行，须先人工核对回填，否则本迁移会整体回滚。
--
-- 锁序（AGENTS.md R3，M4-03 登记）：
--   收货 = 订单（orders FOR UPDATE）→ 售后单（after_sales FOR UPDATE）→
--   库存行（stock_balances sku_id 升序）→ 售后明细/流水/状态流水追加。
--
-- 执行方式：b2b-migrate（文件自带事务包裹）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

ALTER TABLE after_sales
  ADD CONSTRAINT ck_after_sale_return_received CHECK (
    kind <> 'return_refund'
    OR status NOT IN ('refund_pending', 'refunding', 'refunded', 'closed')
    OR (received_at IS NOT NULL AND received_by IS NOT NULL AND warehouse_id IS NOT NULL)
  );

ALTER TABLE after_sale_items
  ADD CONSTRAINT ck_asi_restock_cost_required CHECK (
    restock_qty = 0 OR (restock_unit_cost IS NOT NULL AND restock_value >= 0)
  );

COMMENT ON CONSTRAINT ck_after_sale_return_received ON after_sales IS
  '退货退款进入 refund_pending 及之后状态前必须登记实收（received_at/received_by/warehouse_id，M4-03 A6）';
COMMENT ON CONSTRAINT ck_asi_restock_cost_required ON after_sale_items IS
  '可回库数量 > 0 时必须同时落原出库成本单价与回库金额（C05，破损不计，零成本允许 0，M4-03）';

COMMIT;
