-- =============================================================================
-- B2B 采购商城 · 迁移 0024：PC 后台业务员档案（B3/S3）
--
-- 范围：
--   1) salespeople：复用员工/身份体系（`identities.kind = 'salesperson'`），不建独立
--      账号体系；档案字段含姓名、手机号、区域、备注与启停状态。`identity_id` 唯一，
--      同一业务员身份不可重复建档（23505 由用例层映射为 409）。
--   2) ix_salespeople_status：后台列表按启停状态筛选。
--   3) 应用角色授权：b2b_app 可读写（DML），b2b_ro 只读；序列按需授予。
--
-- 授权口径：**迁移不回填**——不给任何存量权限组追加 `salesman.manage`；该授权项由
--   `PERMISSION_CODES` 维护，由管理组在权限组配置页显式授予。
-- 停用口径：`salespeople.status = 'disabled'` 后不得再被指派新客户；既有客户归属
--   （`customers.salesperson_id`）与历史单据保持不变，不写 `customer_ownership_changes`。
--
-- 明确不含：不修改 0001–0023 本体；不改 `next_document_no` / `document_sequence`；
--   不新增独立登录凭据（业务员登录仍走既有身份与权限组体系）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

CREATE TABLE salespeople (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  identity_id bigint NOT NULL UNIQUE REFERENCES identities(id) ON DELETE RESTRICT,
  name        text NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 50),
  phone       text NOT NULL CHECK (char_length(btrim(phone)) BETWEEN 1 AND 20),
  region_text text NOT NULL DEFAULT '' CHECK (char_length(region_text) <= 100),
  remark      text NOT NULL DEFAULT '' CHECK (char_length(remark) <= 500),
  status      text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX ix_salespeople_status ON salespeople (status);

COMMENT ON TABLE salespeople IS
  '业务员档案（S3）：复用 identities.kind=salesperson，一身份一档案；停用不清历史客户归属';
COMMENT ON COLUMN salespeople.identity_id IS
  '绑定的业务员身份（identities.kind=salesperson）；唯一约束防重复建档（23505 → 409）';
COMMENT ON COLUMN salespeople.region_text IS
  '负责区域文本描述（可选，最长 100 字）';
COMMENT ON COLUMN salespeople.remark IS
  '备注（可选，最长 500 字）';
COMMENT ON COLUMN salespeople.status IS
  'active / disabled；disabled 不得再被指派新客户，既有客户归属保留';
COMMENT ON COLUMN salespeople.updated_at IS
  '档案资料或状态最近一次更新时间';

-- 应用角色授权（与 0018/0022 同口径：b2b_app DML、b2b_ro 只读、序列使用）。
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON salespeople TO b2b_app;
    GRANT USAGE, SELECT ON SEQUENCE salespeople_id_seq TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON salespeople TO b2b_ro;
    GRANT SELECT ON SEQUENCE salespeople_id_seq TO b2b_ro;
  END IF;
END $$;

COMMIT;
