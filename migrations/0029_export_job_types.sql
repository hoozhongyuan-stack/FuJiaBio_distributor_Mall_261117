-- =============================================================================
-- B2B 采购商城 · 迁移 0029：导出类型扩集（B3/S17、S15）
--
-- 范围：
--   1) `export_jobs.export_type` 闭集由 2 类扩为 9 类：
--        daily_orders | daily_stock | order | order_selected |
--        reconciliation_customers | reconciliation_suppliers |
--        variance_register | sales_receipts | recovery_records
--      （保持既有约束名 `export_jobs_export_type_check`，未知类型仍 23514）。
--   2) 新增索引 `ix_export_jobs_type_status (export_type, status, created_at DESC)`，
--      供 `GET /admin/export-jobs` 按类型 + 状态筛选与排序。
--   3) 复用既有 `cost_visible` 列（建任务时按 `can_view_cost && cost.view` 双条件
--      固化，worker 生成阶段只读该固化值裁剪成本列），本迁移不新增列。
--
-- 授权口径：
--   - 不新增、不回填任何授权项，不改任何存量权限组；
--   - 建任务仍要求 `export.execute`，并按来源端点域权限追加校验：
--       daily_orders / daily_stock                         → `report.view`
--       order / order_selected                             → `order.view`
--       reconciliation_customers / reconciliation_suppliers /
--       variance_register / sales_receipts / recovery_records → `finance.reconcile`
--     worker 无会话，不重判权限，只按创建者数据范围与任务固化 `cost_visible` 生成。
--
-- 明确不含：
--   - 不修改 0001–0028 本体；不删除三个旧同步导出端点
--     （`GET /admin/orders/export`、`GET /admin/reconciliations/customers/export`、
--      `GET /admin/reconciliations/suppliers/export`），旧路径下线按批次分界归 B6
--      （与 0029 同一发布窗口）；
--   - 不改变 `export_jobs` 既有列/约束语义与角色授权（b2b_app 读写、b2b_ro 只读）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 兼容内联 CHECK 的自动命名：先按定义识别并删除所有引用 export_type 的 CHECK，再建具名闭集。
DO $$
DECLARE
  v_name text;
BEGIN
  FOR v_name IN
    SELECT conname
      FROM pg_constraint
     WHERE conrelid = 'export_jobs'::regclass
       AND contype = 'c'
       AND pg_get_constraintdef(oid) ILIKE '%export_type%'
  LOOP
    EXECUTE format('ALTER TABLE export_jobs DROP CONSTRAINT %I', v_name);
  END LOOP;
END $$;

ALTER TABLE export_jobs
  ADD CONSTRAINT export_jobs_export_type_check CHECK (export_type IN (
    'daily_orders',
    'daily_stock',
    'order',
    'order_selected',
    'reconciliation_customers',
    'reconciliation_suppliers',
    'variance_register',
    'sales_receipts',
    'recovery_records'
  ));

CREATE INDEX ix_export_jobs_type_status
  ON export_jobs (export_type, status, created_at DESC);

COMMENT ON CONSTRAINT export_jobs_export_type_check ON export_jobs IS
  '导出类型闭集（S17）：daily_orders/daily_stock/order/order_selected/reconciliation_customers/reconciliation_suppliers/variance_register/sales_receipts/recovery_records';
COMMENT ON INDEX ix_export_jobs_type_status IS
  '导出任务列表按 export_type + status 筛选、created_at 倒序（S17）';

COMMIT;
