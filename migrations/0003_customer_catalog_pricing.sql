-- =============================================================================
-- B2B 采购商城 · 迁移 0003：M1 目录、客户与定价
--
-- 为什么新增而不是改 0001/0002：
--   已合并迁移冻结（AGENTS.md §5），本轮只做增量演进；本文件序号 0003。
--   另有 non-main-chain 的 `0002_purchase.sql` 与主链 0002 撞号，已上报等定夺，
--   本迁移**不**改动任何既有序号，也不引用非主链表。
--
-- 内容（对应 PRD §3 / §4 / §5 / §13.1 数据导入、U02/U18/U24/U32/U39）：
--   1) 客户等级：排序与启停（§3.2「名称、默认折扣、排序、启停、关联人数」）
--   2) 商品详情图与主图（§5.1 商品编辑：多张主图、图文详情）
--   3) 客户归属变更记录（U02「转移有记录」）
--   4) 业务员邀请（太阳码；不落数字/字母邀请码，扫码不改归属）
--   5) 拜访打卡（仅现场拍照：库层 source 只允许 camera，拒绝相册/文件导入）
--   6) 跟进记录（1–500 字非空文字；与打卡互不设前置条件）
--   7) 期初导入批次与行（整批事务、失败行可下载）+ 期初库存流水幂等
--   8) 客户期初应收应付（存量账务「期初余额 + 说明」承接，C29）
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 客户等级：排序与启停
-- -----------------------------------------------------------------------------
ALTER TABLE customer_levels
  ADD COLUMN sort_no integer NOT NULL DEFAULT 0;
ALTER TABLE customer_levels
  ADD COLUMN status text NOT NULL DEFAULT 'active'
    CHECK (status IN ('active', 'disabled'));

COMMENT ON COLUMN customer_levels.status IS
  'disabled 的等级不得再分配给新审核客户；既有客户保留原等级（PRD §3.2）';

-- -----------------------------------------------------------------------------
-- 2. 商品详情与主图（素材键由文件存储接口解析，不落公开 URL）
-- -----------------------------------------------------------------------------
ALTER TABLE products
  ADD COLUMN detail_html text NOT NULL DEFAULT '';
ALTER TABLE products
  ADD COLUMN image_keys text[] NOT NULL DEFAULT '{}';

COMMENT ON COLUMN products.image_keys IS
  '主图素材键，顺序即轮播顺序，首张为列表封面；对外渲染走文件存储服务（C26）';

-- -----------------------------------------------------------------------------
-- 3. 客户归属变更记录（只追加；U02：扫码不改归属，后台转移必须有记录）
-- -----------------------------------------------------------------------------
CREATE TABLE customer_ownership_changes (
  id                  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id         bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  from_salesperson_id bigint REFERENCES identities(id) ON DELETE SET NULL, -- NULL = 原未分配
  to_salesperson_id   bigint NOT NULL REFERENCES identities(id) ON DELETE RESTRICT,
  reason              text NOT NULL DEFAULT '',
  changed_by_user_id  bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_ownership_change_actual_change
    CHECK (from_salesperson_id IS NULL OR from_salesperson_id <> to_salesperson_id)
);
CREATE INDEX ix_ownership_changes_customer
  ON customer_ownership_changes (customer_id, created_at DESC);

-- -----------------------------------------------------------------------------
-- 4. 业务员邀请（太阳码 = 不透明 token；分享首页/商品/微页面）
-- -----------------------------------------------------------------------------
CREATE TABLE salesperson_invites (
  id                     bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  token                  text NOT NULL UNIQUE,          -- 太阳码承载的不透明串，不含数字/字母邀请码
  salesperson_identity_id bigint NOT NULL REFERENCES identities(id) ON DELETE CASCADE,
  share_target           text NOT NULL DEFAULT 'home'
                         CHECK (share_target IN ('home', 'product', 'page')),
  share_ref              text,
  status                 text NOT NULL DEFAULT 'active'
                         CHECK (status IN ('active', 'disabled')),
  expires_at             timestamptz,
  created_at             timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_salesperson_invites_owner
  ON salesperson_invites (salesperson_identity_id, created_at DESC);

-- 扫码命中记录：只记录来源，不建立或改变归属（U02）。
CREATE TABLE salesperson_invite_hits (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  invite_id   bigint NOT NULL REFERENCES salesperson_invites(id) ON DELETE CASCADE,
  user_id     bigint REFERENCES users(id) ON DELETE SET NULL,
  customer_id bigint REFERENCES customers(id) ON DELETE SET NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_invite_hits_invite ON salesperson_invite_hits (invite_id, created_at DESC);

-- -----------------------------------------------------------------------------
-- 5. 拜访打卡（只允许现场拍照；U18）
--    source 只允许 'camera'：库层直接拒绝相册选图/文件导入这两条路径。
-- -----------------------------------------------------------------------------
CREATE TABLE customer_visit_checkins (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id    bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  salesperson_id bigint NOT NULL REFERENCES identities(id) ON DELETE RESTRICT,
  latitude       numeric(9, 6) NOT NULL CHECK (latitude BETWEEN -90 AND 90),
  longitude      numeric(9, 6) NOT NULL CHECK (longitude BETWEEN -180 AND 180),
  address_text   text NOT NULL DEFAULT '',
  photo_file_id  bigint NOT NULL REFERENCES files(id) ON DELETE RESTRICT,
  source         text NOT NULL DEFAULT 'camera' CHECK (source = 'camera'),
  checked_in_at  timestamptz NOT NULL DEFAULT now(),
  created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_visit_checkins_customer
  ON customer_visit_checkins (customer_id, checked_in_at DESC);
CREATE INDEX ix_visit_checkins_salesperson
  ON customer_visit_checkins (salesperson_id, checked_in_at DESC);

COMMENT ON COLUMN customer_visit_checkins.source IS
  '只允许 camera：相册选图与文件导入不是打卡来源（PRD §4.2、U18）';

-- -----------------------------------------------------------------------------
-- 6. 跟进记录（1–500 字非空文字；与打卡彼此独立）
-- -----------------------------------------------------------------------------
CREATE TABLE customer_follow_ups (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id    bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  salesperson_id bigint NOT NULL REFERENCES identities(id) ON DELETE RESTRICT,
  content        text NOT NULL
                 CHECK (char_length(btrim(content)) BETWEEN 1 AND 500),
  created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_follow_ups_customer
  ON customer_follow_ups (customer_id, created_at DESC);
CREATE INDEX ix_follow_ups_salesperson
  ON customer_follow_ups (salesperson_id, created_at DESC);

-- -----------------------------------------------------------------------------
-- 7. 期初导入（C29 / §13.1 / U39）
--    批次与行是导入台账：业务数据在同一事务内整批落库或整批不落；
--    失败行只写台账（status='failed' + 原因），用于下载修正，不改任何业务表。
-- -----------------------------------------------------------------------------
CREATE TABLE import_batches (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  batch_no     text NOT NULL UNIQUE,
  kind         text NOT NULL CHECK (kind IN ('customer', 'product', 'opening_stock', 'receivable')),
  status       text NOT NULL DEFAULT 'pending'
               CHECK (status IN ('pending', 'succeeded', 'failed')),
  total_rows   integer NOT NULL DEFAULT 0 CHECK (total_rows >= 0),
  success_rows integer NOT NULL DEFAULT 0 CHECK (success_rows >= 0),
  failed_rows  integer NOT NULL DEFAULT 0 CHECK (failed_rows >= 0),
  created_by_user_id bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  completed_at timestamptz,
  CONSTRAINT ck_import_row_counts CHECK (success_rows + failed_rows <= total_rows)
);
CREATE INDEX ix_import_batches_kind ON import_batches (kind, created_at DESC);

CREATE TABLE import_rows (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  batch_id     bigint NOT NULL REFERENCES import_batches(id) ON DELETE CASCADE,
  row_no       integer NOT NULL CHECK (row_no > 0),
  payload      jsonb NOT NULL,
  status       text NOT NULL DEFAULT 'pending'
               CHECK (status IN ('pending', 'ok', 'failed')),
  error_reason text,
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (batch_id, row_no),
  CONSTRAINT ck_import_failed_has_reason CHECK (status <> 'failed' OR btrim(COALESCE(error_reason, '')) <> '')
);

-- 期初库存流水：每行只允许过账一次（重复确认不得二次影响库存）。
CREATE UNIQUE INDEX ux_movements_opening_import_row
  ON stock_movements (ref_id) WHERE ref_type = 'opening_import_row';

-- -----------------------------------------------------------------------------
-- 8. 客户期初应收应付（正数=应收，负数=应付；账面承接，不迁移历史订单）
-- -----------------------------------------------------------------------------
CREATE TABLE customer_opening_balances (
  customer_id       bigint PRIMARY KEY REFERENCES customers(id) ON DELETE CASCADE,
  receivable_cent   bigint NOT NULL DEFAULT 0,
  note              text NOT NULL DEFAULT '',
  import_batch_id   bigint REFERENCES import_batches(id) ON DELETE SET NULL,
  updated_at        timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE customer_opening_balances IS
  '存量账务以「期初余额 + 说明」承接（C29）：正数应收、负数应付；不生成历史订单';

-- -----------------------------------------------------------------------------
-- 9. 运行账号权限（默认权限已覆盖新建对象；显式授予便于排障与断言）
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON
  customer_ownership_changes, salesperson_invites, salesperson_invite_hits,
  customer_visit_checkins, customer_follow_ups, import_batches, import_rows,
  customer_opening_balances
TO b2b_app;
GRANT SELECT ON
  customer_ownership_changes, salesperson_invites, salesperson_invite_hits,
  customer_visit_checkins, customer_follow_ups, import_batches, import_rows,
  customer_opening_balances
TO b2b_ro;

-- 拜访照片只允许授权人员读取：文件表仍按 0001 的统一文件存储接口管理，
-- 本迁移不放宽任何公开目录。

COMMIT;
