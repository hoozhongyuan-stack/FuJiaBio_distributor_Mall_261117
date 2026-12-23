-- =============================================================================
-- B2B 采购商城 · 迁移 0023：PC 后台客户模块（审核留痕 + 客户等级归属索引）
--
-- 范围（对应 PC 后台「客户管理 / 注册审核 / 客户等级」三页；「一客一价」后置不建）：
--   1) customers.reviewed_by / reviewed_at：注册审核记录审核时间与操作人（users.id）。
--      历史已通过客户按 approved_at 回填 reviewed_at；reviewed_by 无可追溯来源保持 NULL。
--   2) ix_customers_level：按客户等级统计已通过客户数（客户等级页「已通过客户数」）与
--      按等级筛选客户列表。
--   3) 权限回填（安全返工收敛）：只给同时具备 `admin.identity` 与 `admin.permission` 的
--      存量管理组补 `customer.view`；**不补** `customer.approve` / `customer.edit`，避免仅
--      持有 `admin.identity` 的业务组被悄悄扩权。批量授予与 `update_permissions` 同口径：
--      同一事务内 bump 组内成员 `auth_version`、写 `permission.change` 审计并入队
--      `permission.changed` outbox 事件。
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

-- 3) 存量管理类权限组仅补齐 customer.view（只作用于同时持有 admin.identity + admin.permission 的组）
--    先固化命中组的前后快照，供权限更新、审计、outbox 共用。
CREATE TEMP TABLE _0023_customer_view_targets ON COMMIT DROP AS
SELECT g.id,
       g.name,
       g.permissions AS before_permissions,
       array_append(g.permissions, 'customer.view') AS after_permissions,
       g.warehouse_ids,
       g.all_warehouses,
       g.salesperson_scope,
       g.customer_scope,
       g.months_limit,
       g.can_view_cost
  FROM permission_groups g
 WHERE g.permissions @> ARRAY['admin.identity', 'admin.permission']
   AND NOT ('customer.view' = ANY (g.permissions));

UPDATE permission_groups g
   SET permissions = t.after_permissions
  FROM _0023_customer_view_targets t
 WHERE g.id = t.id;

-- 同事务 bump 目标组内每个身份的 auth_version（与 update_permissions 口径一致）。
INSERT INTO principal_auth_version (identity_id, auth_version)
SELECT sc.identity_id, 2
  FROM staff_credentials sc
  JOIN _0023_customer_view_targets t ON t.id = sc.group_id
ON CONFLICT (identity_id) DO UPDATE
   SET auth_version = principal_auth_version.auth_version + 1,
       updated_at = now();

-- 权限变更审计（每个命中组一条，含前后权限与数据范围快照）。
INSERT INTO audit_logs
  (actor_identity, action, object_type, object_id, before_data, after_data, result, request_id)
SELECT 'system:migration:0023',
       'permission.change',
       'permission_group',
       t.id,
       jsonb_build_object(
         'name', t.name,
         'permissions', to_jsonb(t.before_permissions),
         'data_scope', jsonb_build_object(
           'warehouse_ids', to_jsonb(t.warehouse_ids),
           'all_warehouses', t.all_warehouses,
           'salesperson_scope', t.salesperson_scope,
           'customer_scope', t.customer_scope,
           'months_limit', t.months_limit
         ),
         'can_view_cost', t.can_view_cost
       ),
       jsonb_build_object(
         'name', t.name,
         'permissions', to_jsonb(t.after_permissions),
         'data_scope', jsonb_build_object(
           'warehouse_ids', to_jsonb(t.warehouse_ids),
           'all_warehouses', t.all_warehouses,
           'salesperson_scope', t.salesperson_scope,
           'customer_scope', t.customer_scope,
           'months_limit', t.months_limit
         ),
         'can_view_cost', t.can_view_cost
       ),
       'ok',
       NULL
  FROM _0023_customer_view_targets t;

-- 入队 permission.changed（去重键按组固定，重复执行不会产生第二个事件）。
INSERT INTO outbox_events
  (event_type, aggregate_type, aggregate_id, payload, dedupe_key)
SELECT 'permission.changed',
       'permission_group',
       t.id,
       jsonb_build_object(
         'group_id', t.id,
         'permissions', to_jsonb(t.after_permissions),
         'affected_identities', (
           SELECT count(*) FROM staff_credentials sc WHERE sc.group_id = t.id
         )
       ),
       'permission.changed:' || t.id || ':0023-customer-view'
  FROM _0023_customer_view_targets t
ON CONFLICT (dedupe_key) DO NOTHING;

COMMIT;
