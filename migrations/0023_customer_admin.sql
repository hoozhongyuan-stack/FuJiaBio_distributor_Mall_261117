-- =============================================================================
-- B2B 采购商城 · 迁移 0023：PC 后台客户模块（审核留痕 + 客户等级归属索引）
--
-- 范围（对应 PC 后台「客户管理 / 注册审核 / 客户等级」三页；「一客一价」后置不建）：
--   1) customers.reviewed_by / reviewed_at：注册审核记录审核时间与操作人（users.id）。
--      历史已通过客户按 approved_at 回填 reviewed_at；reviewed_by 无可追溯来源保持 NULL。
--   2) ix_customers_level：按客户等级统计已通过客户数（客户等级页「已通过客户数」）与
--      按等级筛选客户列表。
--   3) 权限回填：给已有管理类权限组（含 admin.identity 或 admin.permission，即超管/管理角色）
--      补齐客户模块授权项 customer.view / customer.approve / customer.edit，避免存量超管
--      升级后看不到客户模块；不新增授权项，沿用既有 RBAC 模型。
--
-- 明确不含：不建「一客一价」表/字段/页面（沿用既有 customer_prices，不扩围）；
--   不修改 0001–0022 本体；不改动商品等级价 sku_level_prices 结构与口径。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 1) 审核时间与操作人
ALTER TABLE customers
  ADD COLUMN reviewed_by bigint REFERENCES users(id) ON DELETE SET NULL,
  ADD COLUMN reviewed_at timestamptz;

COMMENT ON COLUMN customers.reviewed_by IS
  '最近一次注册审核的操作人（users.id）；通过/驳回时写入，历史数据保持 NULL';
COMMENT ON COLUMN customers.reviewed_at IS
  '最近一次注册审核时间；历史已通过客户按 approved_at 回填';

UPDATE customers
   SET reviewed_at = approved_at
 WHERE reviewed_at IS NULL
   AND approved_at IS NOT NULL;

-- 2) 等级归属统计与按等级筛选
CREATE INDEX ix_customers_level ON customers (level_id);

-- 3) 存量管理类权限组补齐客户模块授权项（幂等，逐项追加，不重复）
UPDATE permission_groups
   SET permissions = array_append(permissions, 'customer.view')
 WHERE (permissions && ARRAY['admin.identity', 'admin.permission'])
   AND NOT ('customer.view' = ANY (permissions));

UPDATE permission_groups
   SET permissions = array_append(permissions, 'customer.approve')
 WHERE (permissions && ARRAY['admin.identity', 'admin.permission'])
   AND NOT ('customer.approve' = ANY (permissions));

UPDATE permission_groups
   SET permissions = array_append(permissions, 'customer.edit')
 WHERE (permissions && ARRAY['admin.identity', 'admin.permission'])
   AND NOT ('customer.edit' = ANY (permissions));

COMMIT;
