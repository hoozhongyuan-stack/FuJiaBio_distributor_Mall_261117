-- =============================================================================
-- B2B 采购商城 V1.1 · 初始化迁移 0001
-- 目标库：PostgreSQL 18（ADR-001 基线；17 为等价回退）
-- 范围：仅主链（§7 交易主链 §8 履约 §9.1 售后 §11.1 券） + 支撑表（权限/编号/幂等/outbox/审计/文件）
-- 非主链模块在文件末尾以分批清单登记，不建空表。
--
-- 业务依据锚点：PRD-V1.1 §x.y；《待确认项建议方案》Cxx
-- 金额口径：一律 bigint 分（_cent）；成本 numeric(28,8) 单位元（ADR-001 D6）
-- 数量口径：一律 bigint 基础单位（PRD §6.2「数量按基础单位记录」）
--
-- 执行方式：本文件自带事务包裹（S2），
--   1) 迁移执行器：b2b-migrate（执行并登记 schema_migrations 的版本与校验和，重复执行自动跳过；
--      执行前 SET ROLE b2b_migrator，对象属主归迁移角色）
--   2) 手工排障：psql -v ON_ERROR_STOP=1 -f migrations/0001_init.sql（不登记版本）
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 0. 角色（ADR-001 D4：迁移 / 运行 / 只读三权分立；NOLOGIN，口令由部署注入）
-- -----------------------------------------------------------------------------
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_migrator') THEN
    CREATE ROLE b2b_migrator NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    CREATE ROLE b2b_app NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    CREATE ROLE b2b_ro NOLOGIN;
  END IF;
  -- 幂等兜底：部署侧（10_bootstrap_roles.sh）已预建；此处保证 psql 手工路径也可用
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_login') THEN
    CREATE ROLE b2b_login NOLOGIN;
  END IF;
END $$;

-- -----------------------------------------------------------------------------
-- 1. 单号与档案编号（PRD §2.3 / C22 / C23）
--    流水保持 4 位，超过 9999 自然扩展为 5 位，不截断、不回绕（C23）
-- -----------------------------------------------------------------------------
CREATE TABLE document_sequence (
  prefix        text NOT NULL CHECK (prefix ~ '^[A-Z]{2}$'),
  business_date date NOT NULL,
  last_serial   integer NOT NULL DEFAULT 0 CHECK (last_serial >= 0),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (prefix, business_date)
);

-- 取号：与单据创建同事务（C23「取号失败不回收复用」由调用方保证不捕获后复用）
-- 返回示例：XS202612150001 / 第 10000 笔 → XS2026121510000
CREATE OR REPLACE FUNCTION next_document_no(p_prefix text, p_business_date date, p_min_width integer DEFAULT 4)
RETURNS text
LANGUAGE plpgsql
AS $$
DECLARE
  v_serial integer;
  v_width  integer;
BEGIN
  INSERT INTO document_sequence (prefix, business_date, last_serial)
  VALUES (p_prefix, p_business_date, 1)
  ON CONFLICT (prefix, business_date)
  DO UPDATE SET last_serial = document_sequence.last_serial + 1,
                updated_at  = now()
  RETURNING last_serial INTO v_serial;

  IF v_serial > 999999 THEN
    RAISE EXCEPTION 'document_sequence overflow: prefix=% date=% serial=%',
      p_prefix, p_business_date, v_serial USING ERRCODE = 'check_violation';
  END IF;

  v_width := GREATEST(p_min_width, length(v_serial::text));
  RETURN p_prefix || to_char(p_business_date, 'YYYYMMDD') || lpad(v_serial::text, v_width, '0');
END $$;

-- -----------------------------------------------------------------------------
-- 2. 店铺设置（§13.1 交易设置 / 支付设置）
-- -----------------------------------------------------------------------------
CREATE TABLE shop_settings (
  id                  smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
  shop_name           text NOT NULL DEFAULT '',
  service_phone       text NOT NULL DEFAULT '',
  service_note        text NOT NULL DEFAULT '',
  min_order_cent      bigint NOT NULL DEFAULT 0 CHECK (min_order_cent >= 0),   -- 整单起送额，0=不限
  pay_timeout_minutes integer NOT NULL DEFAULT 30 CHECK (pay_timeout_minutes > 0),
  after_sale_days     integer NOT NULL DEFAULT 7 CHECK (after_sale_days >= 0),
  cod_reminder_days   integer NOT NULL DEFAULT 7 CHECK (cod_reminder_days > 0), -- C06 长期未出库提醒
  cod_enabled         boolean NOT NULL DEFAULT true,
  online_pay_enabled  boolean NOT NULL DEFAULT false,
  updated_at          timestamptz NOT NULL DEFAULT now()
);
INSERT INTO shop_settings (id) VALUES (1);

-- -----------------------------------------------------------------------------
-- 3. 账号与身份（C01 / C21 / §2.1）
-- -----------------------------------------------------------------------------
CREATE TABLE users (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  openid      text NOT NULL UNIQUE,
  unionid     text,
  phone       text UNIQUE,                       -- C01：手机号在账号维度唯一
  created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE identities (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id    bigint NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
  kind       text NOT NULL CHECK (kind IN ('customer','salesperson','courier','staff')),
  status     text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled')),
  code       text UNIQUE,                        -- C22 档案编号（GYS/YWY/CK/SP 风格）
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (user_id, kind)                         -- 同一人同类身份只有一条
);

-- 后台登录凭据（§13.1 子账号）
CREATE TABLE staff_credentials (
  identity_id   bigint PRIMARY KEY REFERENCES identities(id) ON DELETE CASCADE,
  login_name    text NOT NULL UNIQUE,
  password_hash text NOT NULL,                   -- Argon2id
  group_id      bigint,
  last_login_at timestamptz
);

CREATE TABLE permission_groups (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name          text NOT NULL UNIQUE,
  -- C21 四维数据范围（缺一不可）
  warehouse_ids bigint[] NOT NULL DEFAULT '{}',  -- 空数组 + scope_all_warehouses=false 表示无仓库
  all_warehouses boolean NOT NULL DEFAULT false,
  salesperson_scope text NOT NULL DEFAULT 'self' CHECK (salesperson_scope IN ('self','assigned','all')),
  customer_scope    text NOT NULL DEFAULT 'own'  CHECK (customer_scope IN ('own','all')),
  months_limit      integer CHECK (months_limit IS NULL OR months_limit > 0), -- NULL=不限
  can_view_cost     boolean NOT NULL DEFAULT false,
  created_at        timestamptz NOT NULL DEFAULT now()
);

-- 会话（PC 后台：HttpOnly Cookie + CSRF；小程序：Bearer 不透明令牌）
CREATE TABLE sessions (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id           bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  token_hash        bytea NOT NULL UNIQUE,        -- 只存摘要
  channel           text NOT NULL CHECK (channel IN ('pc','mini')),
  active_identity_id bigint REFERENCES identities(id) ON DELETE SET NULL,
  csrf_token_hash   bytea,
  expires_at        timestamptz NOT NULL,
  revoked_at        timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_sessions_user ON sessions (user_id) WHERE revoked_at IS NULL;

-- 身份授权版本（ADR-003 D7：每身份一行，权限/状态变更必须同事务 +1）
-- 会话快照缓存 30s，每个请求比对 `auth_version`；版本不相等即判定旧会话失效，
-- 无需逐条撤销会话。漏 bump 视为缺陷（变更权限却未失效旧会话）。
CREATE TABLE principal_auth_version (
  identity_id  bigint PRIMARY KEY REFERENCES identities(id) ON DELETE CASCADE,
  auth_version bigint NOT NULL DEFAULT 1 CHECK (auth_version > 0),
  updated_at   timestamptz NOT NULL DEFAULT now()
);

-- -----------------------------------------------------------------------------
-- 4. 客户（§3 / C02 / C31）
-- -----------------------------------------------------------------------------
CREATE TABLE customer_levels (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name         text NOT NULL UNIQUE,
  discount_bps integer NOT NULL DEFAULT 1000 CHECK (discount_bps > 0 AND discount_bps <= 1000) -- 10 折=1000，9.5 折=950
);

CREATE TABLE customers (
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  identity_id        bigint NOT NULL UNIQUE REFERENCES identities(id) ON DELETE RESTRICT,
  level_id           bigint REFERENCES customer_levels(id) ON DELETE RESTRICT,
  company_name       text NOT NULL,
  store_short_name   text NOT NULL DEFAULT '',    -- C02：公司名称 + 门店简称
  group_name         text NOT NULL DEFAULT '',    -- C02：纯检索字段，不参与权限/价格/对账/业绩
  contact_name       text NOT NULL DEFAULT '',
  phone              text NOT NULL,
  status             text NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending','approved','rejected','disabled')),
  salesperson_id     bigint REFERENCES identities(id) ON DELETE SET NULL,  -- 归属业务员
  cod_enabled        boolean NOT NULL DEFAULT false,
  online_pay_enabled boolean NOT NULL DEFAULT false,
  approved_at        timestamptz,
  first_approved_at  timestamptz,                 -- C33 首次通过审核时间
  reject_reason      text,
  created_at         timestamptz NOT NULL DEFAULT now(),
  version            bigint NOT NULL DEFAULT 1
);
CREATE INDEX ix_customers_status ON customers (status, created_at DESC);
CREATE INDEX ix_customers_salesperson ON customers (salesperson_id);
CREATE INDEX ix_customers_group ON customers (group_name);

CREATE TABLE delivery_areas (                      -- C15 配送区域（区县或自定义片区）
  id   bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name text NOT NULL UNIQUE
);
CREATE TABLE warehouse_areas (                     -- C15 片区与仓库对应
  warehouse_id bigint NOT NULL,
  area_id      bigint NOT NULL REFERENCES delivery_areas(id) ON DELETE CASCADE,
  PRIMARY KEY (warehouse_id, area_id)
);

CREATE TABLE customer_addresses (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id     bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  receiver        text NOT NULL,
  phone           text NOT NULL,
  province        text NOT NULL,
  city            text NOT NULL,
  district        text NOT NULL,
  detail          text NOT NULL,
  area_id         bigint REFERENCES delivery_areas(id) ON DELETE SET NULL,
  is_default      boolean NOT NULL DEFAULT false,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX ux_customer_addresses_default ON customer_addresses (customer_id) WHERE is_default;

-- -----------------------------------------------------------------------------
-- 5. 商品、规格、单位与价格（§5 / C30 / C11 / C12 / C14 / C15）
-- -----------------------------------------------------------------------------
CREATE TABLE categories (
  id        bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  parent_id bigint REFERENCES categories(id) ON DELETE RESTRICT,  -- 仅二级（§5.1）
  name      text NOT NULL,
  icon_key  text,
  sort_no   integer NOT NULL DEFAULT 0,
  hidden    boolean NOT NULL DEFAULT false,
  UNIQUE (parent_id, name)
);

CREATE TABLE products (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  code        text NOT NULL UNIQUE,               -- C22 自动生成可改一次
  name        text NOT NULL,
  category_id bigint NOT NULL REFERENCES categories(id) ON DELETE RESTRICT,
  status      text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','on','off')),
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_products_category ON products (category_id, status);

CREATE TABLE skus (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  product_id  bigint NOT NULL REFERENCES products(id) ON DELETE RESTRICT,
  code        text NOT NULL UNIQUE,
  spec_text   text NOT NULL DEFAULT '',
  base_unit   text NOT NULL,                      -- 库存基础单位，如「瓶」
  weight_kg   numeric(10,3) CHECK (weight_kg IS NULL OR weight_kg > 0), -- C15 估重，未配置为 NULL
  status      text NOT NULL DEFAULT 'on' CHECK (status IN ('on','off')),
  created_at  timestamptz NOT NULL DEFAULT now(),
  version     bigint NOT NULL DEFAULT 1
);

CREATE TABLE sku_units (                          -- 销售单位；采购复用同一套（C30）
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  sku_id         bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  unit_name      text NOT NULL,
  factor_to_base integer NOT NULL CHECK (factor_to_base > 0),   -- 1 提=6 瓶 → 6
  base_price_cent bigint NOT NULL CHECK (base_price_cent > 0),
  min_order_qty  integer NOT NULL DEFAULT 1 CHECK (min_order_qty > 0), -- 起订量按单位（§7.1）
  sellable       boolean NOT NULL DEFAULT true,   -- false = 仅采购用（C30）
  status         text NOT NULL DEFAULT 'on' CHECK (status IN ('on','off')),
  UNIQUE (sku_id, unit_name),
  UNIQUE (sku_id, factor_to_base)                 -- 同一规格换算倍数不可重复（§5.1）
);

CREATE TABLE sku_level_prices (                    -- 等级价：NULL=按等级折扣自动计算（§5.2 取价顺序）
  sku_unit_id     bigint NOT NULL REFERENCES sku_units(id) ON DELETE CASCADE,
  level_id        bigint NOT NULL REFERENCES customer_levels(id) ON DELETE CASCADE,
  amount_cent     bigint CHECK (amount_cent IS NULL OR amount_cent > 0),
  coupon_allowed  boolean NOT NULL DEFAULT true,   -- C12 价格来源用券开关
  PRIMARY KEY (sku_unit_id, level_id)
);

CREATE TABLE customer_prices (                     -- 一客一价（§5.3 / C11）
  customer_id     bigint NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  sku_unit_id     bigint NOT NULL REFERENCES sku_units(id) ON DELETE CASCADE,
  amount_cent     bigint NOT NULL CHECK (amount_cent > 0),
  coupon_allowed  boolean NOT NULL DEFAULT true,
  updated_by      bigint REFERENCES users(id),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (customer_id, sku_unit_id)
);

CREATE TABLE commission_rules (                    -- §4.4 / C14：按销售单位独立配置
  sku_unit_id bigint PRIMARY KEY REFERENCES sku_units(id) ON DELETE CASCADE,
  kind        text NOT NULL CHECK (kind IN ('none','fixed','ratio')),
  amount_cent bigint CHECK (amount_cent IS NULL OR amount_cent >= 0),
  ratio_bps   integer CHECK (ratio_bps IS NULL OR (ratio_bps >= 0 AND ratio_bps <= 10000)),
  CONSTRAINT ck_commission_shape CHECK (
    (kind = 'none'  AND amount_cent IS NULL AND ratio_bps IS NULL) OR
    (kind = 'fixed' AND amount_cent IS NOT NULL AND ratio_bps IS NULL) OR
    (kind = 'ratio' AND ratio_bps IS NOT NULL AND amount_cent IS NULL)
  )
);

CREATE TABLE delivery_fee_rules (                  -- §8.2 / C14 / C18：内部计件工资，不进客户应付（C32）
  sku_unit_id bigint PRIMARY KEY REFERENCES sku_units(id) ON DELETE CASCADE,
  amount_cent bigint CHECK (amount_cent IS NULL OR amount_cent >= 0)
);

-- -----------------------------------------------------------------------------
-- 6. 仓库与库存（§6.2 / 4.7 已验证 DDL 形态）
-- -----------------------------------------------------------------------------
CREATE TABLE warehouses (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  code       text NOT NULL UNIQUE,
  name       text NOT NULL,
  address    text NOT NULL DEFAULT '',
  manager    text NOT NULL DEFAULT '',
  phone      text NOT NULL DEFAULT '',
  status     text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled')),
  is_default boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX ux_warehouses_single_default ON warehouses (is_default) WHERE is_default; -- 同一时间仅一个默认仓

ALTER TABLE warehouse_areas
  ADD CONSTRAINT fk_warehouse_areas_warehouse FOREIGN KEY (warehouse_id) REFERENCES warehouses(id) ON DELETE CASCADE;

CREATE TABLE stock_balances (                      -- 可用 = on_hand - reserved（§6.2）
  warehouse_id bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  sku_id       bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  on_hand      bigint NOT NULL DEFAULT 0 CHECK (on_hand >= 0),
  reserved     bigint NOT NULL DEFAULT 0 CHECK (reserved >= 0),
  cost_value   numeric(28,8) NOT NULL DEFAULT 0 CHECK (cost_value >= 0),
  version      bigint NOT NULL DEFAULT 0,
  updated_at   timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (warehouse_id, sku_id),
  CONSTRAINT ck_stock_reserved_le_onhand CHECK (reserved <= on_hand),
  CONSTRAINT ck_stock_zero_balance_zero_value CHECK ((on_hand = 0) = (cost_value = 0))  -- §6.4 验收 5
);

CREATE TABLE stock_movements (                     -- §6.3 库存流水（只追加）
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  warehouse_id   bigint NOT NULL,
  sku_id         bigint NOT NULL,
  kind           text NOT NULL CHECK (kind IN (
                   'purchase_in','opening','sale_out','return_in','adjust_in','adjust_out',
                   'purchase_return_out','loss_out',
                   'cancel_return_in','shortage_return_in',
                   'reserve','release','consume','count_gain','count_loss','transfer_out','transfer_in')),
                   -- cancel_return_in：出库后取消的客户退回回补（Q01，2026-12-16）
                   -- shortage_return_in：部分签收少货回补（Q12，2026-12-16；与售后 return_in 区分）
                   -- purchase_return_out：采购退货出库（C08）；loss_out：报损出库（C08，不再借 adjust_out）
  qty_delta      bigint NOT NULL DEFAULT 0,
  reserved_delta bigint NOT NULL DEFAULT 0,
  unit_cost      numeric(28,8),
  amount_delta   numeric(28,8),
  ref_type       text,
  ref_id         bigint,
  ref_no         text,
  reason         text,                              -- 出库/调整原因；见 ck_movements_reason_required
  created_by     bigint REFERENCES users(id),
  created_at     timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT fk_movements_balance FOREIGN KEY (warehouse_id, sku_id)
    REFERENCES stock_balances (warehouse_id, sku_id) ON DELETE RESTRICT,
  -- 报损出库、人工调整出库必须可追溯原因；其余类型可空
  CONSTRAINT ck_movements_reason_required CHECK (
    kind NOT IN ('loss_out','adjust_out') OR btrim(COALESCE(reason, '')) <> '')
);
CREATE INDEX ix_movements_trace ON stock_movements (warehouse_id, sku_id, created_at DESC);
CREATE INDEX ix_movements_ref ON stock_movements (ref_type, ref_id);

-- 过账幂等（PRD §6.3）：同一来源明细同一过账动作最多一条流水，重复确认不得二次影响库存。
-- 采购入库/退货、盘点、统一出库、调拨出/入各一条；调拨同一明细有两笔（出、入），按 kind 拆分。
CREATE UNIQUE INDEX ux_movements_purchase_receipt_item ON stock_movements (ref_id)
  WHERE ref_type = 'purchase_receipt_item';
CREATE UNIQUE INDEX ux_movements_purchase_return_item ON stock_movements (ref_id)
  WHERE ref_type = 'purchase_return_item';
CREATE UNIQUE INDEX ux_movements_stock_count_item ON stock_movements (ref_id)
  WHERE ref_type = 'stock_count_item';
CREATE UNIQUE INDEX ux_movements_outbound_item ON stock_movements (ref_id)
  WHERE ref_type = 'outbound_item';
CREATE UNIQUE INDEX ux_movements_transfer_out_item ON stock_movements (ref_id)
  WHERE ref_type = 'transfer_item' AND kind = 'transfer_out';
CREATE UNIQUE INDEX ux_movements_transfer_in_item ON stock_movements (ref_id)
  WHERE ref_type = 'transfer_item' AND kind = 'transfer_in';

-- 订单锁定（ADR-001 已验证：部分唯一索引 + 复合外键 + 条件扣减）
CREATE TABLE reservations (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_id     bigint NOT NULL,
  warehouse_id bigint NOT NULL,
  sku_id       bigint NOT NULL,
  qty          bigint NOT NULL CHECK (qty > 0),
  status       text NOT NULL DEFAULT 'active' CHECK (status IN ('active','released','consumed')),
  created_at   timestamptz NOT NULL DEFAULT now(),
  closed_at    timestamptz,
  CONSTRAINT fk_reservations_balance FOREIGN KEY (warehouse_id, sku_id)
    REFERENCES stock_balances (warehouse_id, sku_id) ON DELETE RESTRICT
);
CREATE UNIQUE INDEX ux_reservations_active ON reservations (order_id, sku_id) WHERE status = 'active';

-- -----------------------------------------------------------------------------
-- 7. 购物车与报价（§7.1 / C11 / C12）
-- -----------------------------------------------------------------------------
CREATE TABLE carts (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  owner_user_id     bigint NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  acting_customer_id bigint REFERENCES customers(id) ON DELETE CASCADE,  -- NULL=本人购物车；代客按业务员+客户隔离（§7.1）
  created_at        timestamptz NOT NULL DEFAULT now(),
  UNIQUE (owner_user_id, acting_customer_id)
);

CREATE TABLE cart_items (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  cart_id     bigint NOT NULL REFERENCES carts(id) ON DELETE CASCADE,
  sku_unit_id bigint NOT NULL REFERENCES sku_units(id) ON DELETE CASCADE,
  qty         bigint NOT NULL CHECK (qty > 0),
  added_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (cart_id, sku_unit_id)                    -- 同一规格同一单位合并
);

CREATE TABLE quotes (                              -- 报价：只算不占（架构方案 6.1 两段式）
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  customer_id        bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  acting_user_id     bigint REFERENCES users(id),
  channel            text NOT NULL CHECK (channel IN ('self','assisted')),
  warehouse_id       bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  address_id         bigint REFERENCES customer_addresses(id) ON DELETE SET NULL,
  goods_amount_cent  bigint NOT NULL CHECK (goods_amount_cent >= 0),
  discount_cent      bigint NOT NULL DEFAULT 0 CHECK (discount_cent >= 0),
  payable_cent       bigint NOT NULL CHECK (payable_cent >= 0),
  coupon_instance_id bigint,
  expected_slot      text CHECK (expected_slot IS NULL OR expected_slot IN ('am','pm')),
  price_snapshot     jsonb NOT NULL DEFAULT '{}'::jsonb,   -- 取价版本（价格/等级/支付权限/地址）
  status             text NOT NULL DEFAULT 'open' CHECK (status IN ('open','consumed','expired')),
  expires_at         timestamptz NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_quotes_customer ON quotes (customer_id, created_at DESC);

CREATE TABLE quote_items (
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  quote_id           bigint NOT NULL REFERENCES quotes(id) ON DELETE CASCADE,
  sku_id             bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  sku_unit_id        bigint NOT NULL REFERENCES sku_units(id) ON DELETE RESTRICT,
  qty                bigint NOT NULL CHECK (qty > 0),
  base_qty           bigint NOT NULL CHECK (base_qty > 0),   -- qty × factor_to_base
  unit_price_cent    bigint NOT NULL CHECK (unit_price_cent >= 0),
  price_source       text NOT NULL CHECK (price_source IN ('customer','level_fixed','level_discount','base')),
  coupon_allowed     boolean NOT NULL DEFAULT true,
  line_amount_cent   bigint NOT NULL CHECK (line_amount_cent >= 0),
  discount_share_cent bigint NOT NULL DEFAULT 0 CHECK (discount_share_cent >= 0),
  UNIQUE (quote_id, sku_unit_id),
  CONSTRAINT ck_quote_item_share CHECK (discount_share_cent <= line_amount_cent)
);

-- -----------------------------------------------------------------------------
-- 8. 销售订单（§7.2 / C03 / C06）
-- -----------------------------------------------------------------------------
CREATE TABLE orders (
  -- id 为 GENERATED ALWAYS AS IDENTITY；预分配 id 落单时必须
  -- INSERT ... OVERRIDING SYSTEM VALUE，否则报 428C9。
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_no           text NOT NULL UNIQUE,
  quote_id           bigint NOT NULL UNIQUE REFERENCES quotes(id) ON DELETE RESTRICT,  -- 单据级幂等
  customer_id        bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  placed_by_user_id  bigint NOT NULL REFERENCES users(id),
  channel            text NOT NULL CHECK (channel IN ('self','assisted')),
  salesperson_id     bigint REFERENCES identities(id),        -- 下单时归属快照（§4.3）
  warehouse_id       bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  payment_method     text NOT NULL CHECK (payment_method IN ('cod','online')),
  status             text NOT NULL CHECK (status IN (
                       'pending_payment','pending_print','pending_outbound',
                       'pending_assign','pending_grab','pending_delivery',
                       'delivering','completed','cancelled','closed')),
  goods_amount_cent  bigint NOT NULL CHECK (goods_amount_cent >= 0),
  discount_cent      bigint NOT NULL DEFAULT 0 CHECK (discount_cent >= 0),
  payable_cent       bigint NOT NULL CHECK (payable_cent >= 0),
  paid_cent          bigint NOT NULL DEFAULT 0 CHECK (paid_cent >= 0),
  collected_cent     bigint NOT NULL DEFAULT 0 CHECK (collected_cent >= 0),
  refunded_cent      bigint NOT NULL DEFAULT 0 CHECK (refunded_cent >= 0),
  recovery_cent      bigint NOT NULL DEFAULT 0 CHECK (recovery_cent >= 0),  -- 回收抵扣（§8.2.1）
  coupon_instance_id bigint,
  remark             text NOT NULL DEFAULT '',
  expected_slot      text CHECK (expected_slot IS NULL OR expected_slot IN ('am','pm')),
  receiver           text NOT NULL,
  receiver_phone     text NOT NULL,
  receiver_address   text NOT NULL,
  delivery_area_id   bigint REFERENCES delivery_areas(id) ON DELETE SET NULL,
  pay_deadline_at    timestamptz,                              -- 在线支付截止（§7.2）
  placed_at          timestamptz NOT NULL DEFAULT now(),
  closed_reason      text,                                     -- 取消/关闭原因（C03 要求标注）
  version            bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_order_amount CHECK (payable_cent = goods_amount_cent - discount_cent),
  CONSTRAINT ck_order_paid_le_payable CHECK (paid_cent <= payable_cent)
);
CREATE INDEX ix_orders_wh_status_time ON orders (warehouse_id, status, placed_at DESC);
CREATE INDEX ix_orders_customer_time ON orders (customer_id, placed_at DESC);
CREATE INDEX ix_orders_pay_expires ON orders (pay_deadline_at) WHERE status = 'pending_payment';  -- 关单扫描
CREATE INDEX ix_orders_status_time ON orders (status, placed_at DESC);

CREATE TABLE order_items (
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_id           bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  sku_id             bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  sku_unit_id        bigint NOT NULL REFERENCES sku_units(id) ON DELETE RESTRICT,
  product_name       text NOT NULL,                            -- 下单快照（§5.1 已生成订单保留原名称）
  spec_text          text NOT NULL,
  unit_name          text NOT NULL,
  factor_to_base     integer NOT NULL CHECK (factor_to_base > 0),
  qty                bigint NOT NULL CHECK (qty > 0),
  base_qty           bigint NOT NULL CHECK (base_qty > 0),
  unit_price_cent    bigint NOT NULL CHECK (unit_price_cent >= 0),
  price_source       text NOT NULL CHECK (price_source IN ('customer','level_fixed','level_discount','base')),
  line_amount_cent   bigint NOT NULL CHECK (line_amount_cent >= 0),
  discount_share_cent bigint NOT NULL DEFAULT 0 CHECK (discount_share_cent >= 0),
  net_amount_cent    bigint NOT NULL CHECK (net_amount_cent >= 0),
  returned_qty       bigint NOT NULL DEFAULT 0 CHECK (returned_qty >= 0),
  refunded_cent      bigint NOT NULL DEFAULT 0 CHECK (refunded_cent >= 0),
  -- 提成与配送费快照（§4.4「提交订单时保存归属与提成配置」，C14 按实际下单单位）
  commission_kind    text NOT NULL DEFAULT 'none' CHECK (commission_kind IN ('none','fixed','ratio')),
  commission_amount_cent bigint CHECK (commission_amount_cent IS NULL OR commission_amount_cent >= 0),
  commission_ratio_bps   integer CHECK (commission_ratio_bps IS NULL OR (commission_ratio_bps BETWEEN 0 AND 10000)),
  commission_cent    bigint NOT NULL DEFAULT 0,
  delivery_fee_cent  bigint NOT NULL DEFAULT 0,
  UNIQUE (order_id, sku_unit_id),
  CONSTRAINT ck_order_item_share CHECK (discount_share_cent <= line_amount_cent),
  CONSTRAINT ck_order_item_net CHECK (net_amount_cent = line_amount_cent - discount_share_cent),
  CONSTRAINT ck_order_item_returned CHECK (returned_qty <= qty)
);
CREATE INDEX ix_order_items_sku ON order_items (sku_id);

CREATE TABLE order_status_logs (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_id    bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  from_status text,
  to_status   text NOT NULL,
  event       text NOT NULL,
  operator_id bigint REFERENCES users(id),
  reason      text,
  request_id  text,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_order_logs_order ON order_status_logs (order_id, created_at);

-- 客户侧 5 态派生（C03：由主状态派生，前端不得自行拼装）
CREATE VIEW v_order_customer_status AS
SELECT o.id AS order_id,
       CASE o.status
         WHEN 'pending_payment'  THEN 'pending_payment'
         WHEN 'pending_print'    THEN 'pending_shipment'
         WHEN 'pending_outbound' THEN 'pending_shipment'
         WHEN 'pending_assign'   THEN 'shipping'
         WHEN 'pending_grab'     THEN 'shipping'
         WHEN 'pending_delivery' THEN 'shipping'
         WHEN 'delivering'       THEN 'shipping'
         WHEN 'completed'        THEN 'completed'
         WHEN 'cancelled'        THEN 'cancelled'
         WHEN 'closed'           THEN 'cancelled'
       END AS customer_status,
       o.closed_reason
FROM orders o;

-- -----------------------------------------------------------------------------
-- 9. 支付与退款（§7.2 / 微信支付公钥模式 ADR-004）
-- -----------------------------------------------------------------------------
CREATE TABLE payments (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  payment_no     text NOT NULL UNIQUE,
  order_id       bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  channel        text NOT NULL CHECK (channel IN ('wechat','cod')),
  amount_cent    bigint NOT NULL CHECK (amount_cent > 0),
  status         text NOT NULL CHECK (status IN ('created','pending','succeeded','failed','unknown','closed')),
  out_trade_no   text NOT NULL UNIQUE,             -- 商户单号（带业务前缀，ADR-004 K5）
  transaction_id text UNIQUE,                      -- 渠道交易号
  paid_at        timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_payments_order ON payments (order_id);

CREATE TABLE payment_notifications (
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  notification_key text NOT NULL UNIQUE,           -- 渠道通知唯一标识（幂等第一道）
  payment_id       bigint REFERENCES payments(id) ON DELETE SET NULL,
  out_trade_no     text NOT NULL,
  verified         boolean NOT NULL DEFAULT false,
  payload_sha256   text NOT NULL,
  result           text NOT NULL DEFAULT 'received' CHECK (result IN ('received','applied','duplicate','anomaly','rejected')),
  received_at      timestamptz NOT NULL DEFAULT now(),
  processed_at     timestamptz
);

CREATE TABLE refunds (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  refund_no     text NOT NULL UNIQUE,
  order_id      bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  after_sale_id bigint,
  amount_cent   bigint NOT NULL CHECK (amount_cent > 0),
  channel       text NOT NULL CHECK (channel IN ('wechat','offline')),
  status        text NOT NULL CHECK (status IN ('pending','processing','succeeded','failed','unknown')),
  out_refund_no text NOT NULL UNIQUE,
  refund_id     text UNIQUE,                       -- 渠道退款单号
  fail_reason   text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  finished_at   timestamptz
);
CREATE INDEX ix_refunds_order ON refunds (order_id);

-- -----------------------------------------------------------------------------
-- 10. 出库（§6.3 / C08）
-- -----------------------------------------------------------------------------
CREATE TABLE outbounds (
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  outbound_no  text NOT NULL UNIQUE,
  order_id     bigint REFERENCES orders(id) ON DELETE RESTRICT,  -- 仅销售出库绑定订单（C08）
  warehouse_id bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  kind         text NOT NULL DEFAULT 'sale' CHECK (kind IN ('sale','purchase_return','transfer','loss','other')), -- C08 五项枚举
  status       text NOT NULL DEFAULT 'confirmed' CHECK (status IN ('draft','confirmed')),
  total_cost   numeric(28,8) NOT NULL DEFAULT 0 CHECK (total_cost >= 0),
  confirmed_by bigint REFERENCES users(id),
  confirmed_at timestamptz,
  created_at   timestamptz NOT NULL DEFAULT now(),
  -- 销售出库必须绑定订单；采购退货/调拨/报损/其他不得绑定订单
  CONSTRAINT ck_outbounds_sale_order CHECK ((kind = 'sale') = (order_id IS NOT NULL))
);
-- 销售出库一单一出库单；非销售出库按 kind 区分，不占用订单唯一性
CREATE UNIQUE INDEX ux_outbounds_sale_order ON outbounds (order_id) WHERE kind = 'sale';

CREATE TABLE outbound_items (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  outbound_id bigint NOT NULL REFERENCES outbounds(id) ON DELETE CASCADE,
  sku_id      bigint NOT NULL REFERENCES skus(id) ON DELETE RESTRICT,
  qty         bigint NOT NULL CHECK (qty > 0),
  unit_cost   numeric(28,8) NOT NULL CHECK (unit_cost >= 0),
  amount      numeric(28,8) NOT NULL CHECK (amount >= 0),
  UNIQUE (outbound_id, sku_id)
);

-- -----------------------------------------------------------------------------
-- 10.1 出库后取消：取消单 + 退货入库单（Q01 决策 2026-12-16）
--      不变式：创建取消单/退货入库单不改 orders.status、不动库存；
--              唯一回补点在 return_inbounds 验收（accept），同事务置订单 closed。
--      单号前缀：QX 取消单、RT 退货入库单（PRD §2.3 两位大写前缀规则）
-- -----------------------------------------------------------------------------
CREATE TABLE cancellations (
  id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  cancel_no          text NOT NULL UNIQUE,
  order_id           bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  status             text NOT NULL CHECK (status IN ('awaiting_return','completed','cancelled')),
  reason             text NOT NULL,
  collected_handling text CHECK (collected_handling IN ('none','refund_to_customer','keep')),
  initiated_by       bigint REFERENCES users(id),
  created_at         timestamptz NOT NULL DEFAULT now(),
  completed_at       timestamptz,
  withdrawn_at       timestamptz,
  version            bigint NOT NULL DEFAULT 1
);
-- 一张订单同时只允许一张有效取消单（撤回后可重新申请）
CREATE UNIQUE INDEX ux_cancellations_active ON cancellations (order_id) WHERE status <> 'cancelled';
CREATE INDEX ix_cancellations_status ON cancellations (status, created_at);

CREATE TABLE return_inbounds (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  inbound_no      text NOT NULL UNIQUE,
  source          text NOT NULL CHECK (source IN ('cancel_after_outbound','delivery_shortage')),
  -- 两种来源共用一张单据（Q12 不新建单据类型）；关联字段成对出现，见 ck_return_inbound_source
  cancellation_id bigint REFERENCES cancellations(id) ON DELETE RESTRICT,
  delivery_task_id bigint,                          -- 外键在 §15.1 补：delivery_tasks 建表在本节之后
  order_id        bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  warehouse_id    bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  status          text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','accepted','cancelled')),
  accepted_by     bigint REFERENCES users(id),
  accepted_at     timestamptz,
  remark          text,
  created_at      timestamptz NOT NULL DEFAULT now(),
  version         bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_return_inbound_accepted CHECK ((status = 'accepted') = (accepted_at IS NOT NULL)),
  CONSTRAINT ck_return_inbound_source CHECK (
    (source = 'cancel_after_outbound' AND cancellation_id IS NOT NULL AND delivery_task_id IS NULL) OR
    (source = 'delivery_shortage'      AND delivery_task_id IS NOT NULL AND cancellation_id IS NULL)
  )
);
CREATE INDEX ix_return_inbounds_status ON return_inbounds (status, created_at);
CREATE INDEX ix_return_inbounds_order ON return_inbounds (order_id);
-- 一张取消单最多一张入库单；一个配送任务最多一张少货入库单
CREATE UNIQUE INDEX ux_return_inbounds_cancel ON return_inbounds (cancellation_id)
  WHERE source = 'cancel_after_outbound';
CREATE UNIQUE INDEX ux_return_inbounds_task ON return_inbounds (delivery_task_id)
  WHERE source = 'delivery_shortage';

CREATE TABLE return_inbound_items (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  inbound_id     bigint NOT NULL REFERENCES return_inbounds(id) ON DELETE CASCADE,
  order_item_id  bigint NOT NULL REFERENCES order_items(id) ON DELETE RESTRICT,
  qty_expected   bigint NOT NULL CHECK (qty_expected > 0),
  qty_received   bigint NOT NULL DEFAULT 0 CHECK (qty_received >= 0),
  qty_restock    bigint NOT NULL DEFAULT 0 CHECK (qty_restock >= 0),
  qty_damaged    bigint NOT NULL DEFAULT 0 CHECK (qty_damaged >= 0),
  UNIQUE (inbound_id, order_item_id),
  -- 破损与可回库合计不得超过实收；实收不得超过应退
  CONSTRAINT ck_return_qty CHECK (qty_restock + qty_damaged <= qty_received),
  CONSTRAINT ck_return_received_le_expected CHECK (qty_received <= qty_expected)
);

-- 回补只能发生一次：同一退货入库单最多一条回补流水（来源不同则 kind 不同）
CREATE UNIQUE INDEX ux_movements_return_in ON stock_movements (ref_id)
  WHERE ref_type = 'return_inbound' AND kind IN ('cancel_return_in','shortage_return_in');

-- -----------------------------------------------------------------------------
-- 11. 送货单、打印、纸质回单、代收（§8.3 / C04 / C16 / C17）
--     三轴均为独立状态，任何一轴变化不得回写 orders.status（C04）
-- -----------------------------------------------------------------------------
CREATE TABLE delivery_notes (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  note_no    text NOT NULL UNIQUE,
  order_id   bigint NOT NULL UNIQUE REFERENCES orders(id) ON DELETE RESTRICT,  -- 一单一送货单
  status     text NOT NULL DEFAULT 'active' CHECK (status IN ('active','void')),
  created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE delivery_note_versions (              -- 换仓/改址后旧版作废，禁止并存两份有效版本（§8.3.4）
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  note_id       bigint NOT NULL REFERENCES delivery_notes(id) ON DELETE CASCADE,
  version_no    integer NOT NULL CHECK (version_no > 0),
  status        text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','active','void')),
  void_reason   text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (note_id, version_no)
);
CREATE UNIQUE INDEX ux_note_version_active ON delivery_note_versions (note_id) WHERE status = 'active';

CREATE TABLE print_jobs (                          -- 打印轴：仅「人工确认出纸」才算已打印（C16）
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  note_version_id  bigint NOT NULL REFERENCES delivery_note_versions(id) ON DELETE CASCADE,
  status           text NOT NULL DEFAULT 'pending'
                   CHECK (status IN ('pending','printed','failed','void')),  -- pending=待核实出纸
  pages            integer NOT NULL DEFAULT 1 CHECK (pages > 0),
  attempt_no       integer NOT NULL DEFAULT 1 CHECK (attempt_no > 0),
  is_reprint       boolean NOT NULL DEFAULT false,
  reprint_reason   text,
  printed_by       bigint REFERENCES users(id),
  printed_at       timestamptz,
  created_at       timestamptz NOT NULL DEFAULT now()
);
-- 同一送货单只允许一个进行中的打印任务（§8.3.4）
CREATE UNIQUE INDEX ux_print_jobs_inflight ON print_jobs (note_version_id) WHERE status = 'pending';

CREATE TABLE paper_receipts (                      -- 回单轴：按联次+页码登记；客户联不计应交（§8.3.3）
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  note_id          bigint NOT NULL REFERENCES delivery_notes(id) ON DELETE CASCADE,
  copy_kind        text NOT NULL CHECK (copy_kind IN ('finance','returned','customer')),
  page_no          integer NOT NULL CHECK (page_no > 0),
  status           text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','received','missing')),
  received_by      bigint REFERENCES users(id),
  received_at      timestamptz,
  archived_location text,
  remark           text,
  UNIQUE (note_id, copy_kind, page_no)
);
CREATE INDEX ix_paper_receipts_pending ON paper_receipts (status) WHERE status <> 'received';

-- -----------------------------------------------------------------------------
-- 12. 配送任务、抢单、转单、签收、回收抵扣、代收交款（§8.1 / §8.2）
-- -----------------------------------------------------------------------------
CREATE TABLE couriers (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  identity_id bigint NOT NULL UNIQUE REFERENCES identities(id) ON DELETE RESTRICT,
  name        text NOT NULL,
  phone       text NOT NULL,
  status      text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled')),
  created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE delivery_tasks (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  task_no        text NOT NULL UNIQUE,
  order_id       bigint NOT NULL UNIQUE REFERENCES orders(id) ON DELETE RESTRICT,
  warehouse_id   bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  status         text NOT NULL CHECK (status IN (
                   'pending_assign','pending_grab','pending_delivery','delivering','completed','cancelled')),
  courier_id     bigint REFERENCES couriers(id) ON DELETE RESTRICT,
  assigned_by    bigint REFERENCES users(id),
  assigned_at    timestamptz,
  grab_published_at timestamptz,
  started_at     timestamptz,
  signed_at      timestamptz,
  delivery_fee_cent bigint NOT NULL DEFAULT 0 CHECK (delivery_fee_cent >= 0),
  collected_cent bigint NOT NULL DEFAULT 0 CHECK (collected_cent >= 0),
  recovery_cent  bigint NOT NULL DEFAULT 0 CHECK (recovery_cent >= 0),
  abnormal_reason text,
  version        bigint NOT NULL DEFAULT 1,
  CONSTRAINT ck_task_courier_required CHECK (status IN ('pending_assign','pending_grab','cancelled') OR courier_id IS NOT NULL)
);
CREATE INDEX ix_delivery_tasks_pool ON delivery_tasks (grab_published_at) WHERE status = 'pending_grab';
CREATE INDEX ix_delivery_tasks_courier ON delivery_tasks (courier_id, status);

CREATE TABLE transfer_requests (                   -- §8.1：同一任务最多一条待确认申请
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  task_id        bigint NOT NULL REFERENCES delivery_tasks(id) ON DELETE CASCADE,
  from_courier_id bigint NOT NULL REFERENCES couriers(id) ON DELETE RESTRICT,
  to_courier_id  bigint NOT NULL REFERENCES couriers(id) ON DELETE RESTRICT,
  initiated_by   text NOT NULL CHECK (initiated_by IN ('courier','staff')),
  status         text NOT NULL DEFAULT 'pending'
                 CHECK (status IN ('pending','accepted','rejected','withdrawn','expired')),
  reason         text NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  decided_at     timestamptz,
  CONSTRAINT ck_transfer_distinct CHECK (from_courier_id <> to_courier_id)
);
CREATE UNIQUE INDEX ux_transfer_pending ON transfer_requests (task_id) WHERE status = 'pending';

CREATE TABLE recovery_products (                   -- §8.2.1 回收商品
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name            text NOT NULL UNIQUE,
  unit_name       text NOT NULL,
  unit_price_cent bigint NOT NULL CHECK (unit_price_cent > 0),
  status          text NOT NULL DEFAULT 'on' CHECK (status IN ('on','off'))
);

CREATE TABLE sign_records (                         -- 签收（含 COD 收款与回收抵扣）
  id                  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  task_id             bigint NOT NULL UNIQUE REFERENCES delivery_tasks(id) ON DELETE RESTRICT,
  signer_name         text NOT NULL,
  courier_id          bigint NOT NULL REFERENCES couriers(id),
  pay_channel         text CHECK (pay_channel IN ('cash','wechat','bank')),
  actual_collected_cent bigint NOT NULL DEFAULT 0 CHECK (actual_collected_cent >= 0),
  proof_file_id       bigint,
  signed_at           timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_sign_pay_channel CHECK (actual_collected_cent = 0 OR pay_channel IS NOT NULL)
);

CREATE TABLE sign_items (                           -- C18 按实收数量计提配送费
  sign_id       bigint NOT NULL REFERENCES sign_records(id) ON DELETE CASCADE,
  order_item_id bigint NOT NULL REFERENCES order_items(id) ON DELETE RESTRICT,
  qty_received  bigint NOT NULL CHECK (qty_received >= 0),
  PRIMARY KEY (sign_id, order_item_id)
);

CREATE TABLE recovery_items (                       -- 回收抵扣明细（单价为签收时快照）
  id                  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  sign_id             bigint NOT NULL REFERENCES sign_records(id) ON DELETE CASCADE,
  recovery_product_id bigint NOT NULL REFERENCES recovery_products(id) ON DELETE RESTRICT,
  product_name        text NOT NULL,
  unit_price_cent     bigint NOT NULL CHECK (unit_price_cent > 0),
  qty                 bigint NOT NULL CHECK (qty > 0),
  amount_cent         bigint NOT NULL CHECK (amount_cent > 0),
  UNIQUE (sign_id, recovery_product_id),
  CONSTRAINT ck_recovery_amount CHECK (amount_cent = unit_price_cent * qty)
);

CREATE TABLE cash_collections (                     -- 代收轴（§8.3.3）
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  task_id        bigint NOT NULL UNIQUE REFERENCES delivery_tasks(id) ON DELETE RESTRICT,
  receivable_cent bigint NOT NULL CHECK (receivable_cent >= 0),   -- 实际代收额
  confirmed_cent bigint NOT NULL DEFAULT 0 CHECK (confirmed_cent >= 0),
  status         text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','partial','cleared')),
  confirmed_by   bigint REFERENCES users(id),
  confirmed_at   timestamptz,
  CONSTRAINT ck_cash_collection_le CHECK (confirmed_cent <= receivable_cent)
);

-- -----------------------------------------------------------------------------
-- 13. 优惠券（§11.1 / C12 / C13）
-- -----------------------------------------------------------------------------
CREATE TABLE coupons (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name           text NOT NULL,
  kind           text NOT NULL CHECK (kind IN ('threshold','no_threshold')),
  face_cent      bigint NOT NULL CHECK (face_cent > 0),
  threshold_cent bigint NOT NULL DEFAULT 0 CHECK (threshold_cent >= 0),
  total_qty      integer NOT NULL CHECK (total_qty >= 0),         -- 配置总量（C13：发放即扣减可发余量）
  remaining_qty  integer NOT NULL CHECK (remaining_qty >= 0),      -- 可发余量（撤回按 C13 回补）
  issued_qty     integer NOT NULL DEFAULT 0 CHECK (issued_qty >= 0), -- 已发放（生成实例数）
  per_user_limit integer NOT NULL DEFAULT 1 CHECK (per_user_limit > 0),
  claim_start_at timestamptz,
  claim_end_at   timestamptz,
  valid_from     timestamptz NOT NULL,
  valid_to       timestamptz NOT NULL,
  status         text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','active','paused','ended')),
  created_at     timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_coupon_window CHECK (valid_to > valid_from),
  CONSTRAINT ck_coupon_claim_window CHECK (claim_end_at IS NULL OR claim_start_at IS NULL OR claim_end_at > claim_start_at),
  CONSTRAINT ck_coupon_qty_sum CHECK (issued_qty + remaining_qty <= total_qty)
);
CREATE INDEX ix_coupons_status ON coupons (status, valid_to);

CREATE TABLE coupon_levels (                        -- C12：券的适用等级（交集的第一半）
  coupon_id bigint NOT NULL REFERENCES coupons(id) ON DELETE CASCADE,
  level_id  bigint NOT NULL REFERENCES customer_levels(id) ON DELETE CASCADE,
  PRIMARY KEY (coupon_id, level_id)
);

CREATE TABLE coupon_scopes (                        -- 适用商品/分类
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  coupon_id   bigint NOT NULL REFERENCES coupons(id) ON DELETE CASCADE,
  category_id bigint REFERENCES categories(id) ON DELETE CASCADE,
  sku_id      bigint REFERENCES skus(id) ON DELETE CASCADE,
  CONSTRAINT ck_coupon_scope_one CHECK ((category_id IS NULL) <> (sku_id IS NULL))
);

CREATE TABLE coupon_batches (                       -- C13 定向发放批次台账
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  batch_no      text NOT NULL UNIQUE,
  coupon_id     bigint NOT NULL REFERENCES coupons(id) ON DELETE RESTRICT,
  target_type   text NOT NULL CHECK (target_type IN ('customers','level','group')),
  target_ref    text NOT NULL DEFAULT '',          -- 等级 id / 分组名（customers 时为空）
  target_count  integer NOT NULL CHECK (target_count >= 0),
  deducted_qty  integer NOT NULL CHECK (deducted_qty >= 0),   -- 发放时按整批预留扣减的总量（= target_count）
  success_count integer NOT NULL DEFAULT 0 CHECK (success_count >= 0),
  fail_count    integer NOT NULL DEFAULT 0 CHECK (fail_count >= 0),
  -- 撤回台账（Q08：只有「发放失败的名额」回补总量）
  restored_qty      integer NOT NULL DEFAULT 0 CHECK (restored_qty >= 0),
  voided_instances  integer NOT NULL DEFAULT 0 CHECK (voided_instances >= 0),
  occupied_skipped  integer NOT NULL DEFAULT 0 CHECK (occupied_skipped >= 0),
  used_untouched    integer NOT NULL DEFAULT 0 CHECK (used_untouched >= 0),
  withdrawn_at  timestamptz,
  issued_by     bigint NOT NULL REFERENCES users(id),
  created_at    timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_batch_counts CHECK (success_count + fail_count = target_count),
  CONSTRAINT ck_batch_deducted CHECK (deducted_qty = target_count),
  CONSTRAINT ck_batch_restore_le_fail CHECK (restored_qty <= fail_count),
  CONSTRAINT ck_batch_withdraw_shape CHECK (
    (withdrawn_at IS NULL AND restored_qty = 0 AND voided_instances = 0)
    OR withdrawn_at IS NOT NULL
  )
);

CREATE TABLE coupon_instances (
  id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  coupon_id         bigint NOT NULL REFERENCES coupons(id) ON DELETE RESTRICT,
  customer_id       bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  status            text NOT NULL DEFAULT 'available'
                    CHECK (status IN ('available','occupied','used','void','expired')),
  source            text NOT NULL CHECK (source IN ('self','directed')),   -- C13 来源可追溯
  batch_id          bigint REFERENCES coupon_batches(id) ON DELETE SET NULL,
  claimed_at        timestamptz NOT NULL DEFAULT now(),
  expires_at        timestamptz NOT NULL,
  occupied_order_id bigint REFERENCES orders(id) ON DELETE SET NULL,
  used_order_id     bigint REFERENCES orders(id) ON DELETE SET NULL,
  used_at           timestamptz,
  void_reason       text,                          -- 撤回/作废原因
  CONSTRAINT ck_coupon_instance_source CHECK ((source = 'self' AND batch_id IS NULL) OR (source = 'directed' AND batch_id IS NOT NULL))
);
CREATE INDEX ix_coupon_instances_customer ON coupon_instances (customer_id, status);
-- 同一订单不可占两张券（每单最多一张，§11.1）
CREATE UNIQUE INDEX ux_coupon_instance_occupied_order ON coupon_instances (occupied_order_id)
  WHERE occupied_order_id IS NOT NULL;
CREATE UNIQUE INDEX ux_coupon_instance_used_order ON coupon_instances (used_order_id)
  WHERE used_order_id IS NOT NULL;

ALTER TABLE quotes ADD CONSTRAINT fk_quotes_coupon FOREIGN KEY (coupon_instance_id) REFERENCES coupon_instances(id) ON DELETE SET NULL;
ALTER TABLE orders ADD CONSTRAINT fk_orders_coupon FOREIGN KEY (coupon_instance_id) REFERENCES coupon_instances(id) ON DELETE SET NULL;

-- -----------------------------------------------------------------------------
-- 14. 售后（§9.1 / C19）
-- -----------------------------------------------------------------------------
CREATE TABLE after_sales (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  after_sale_no text NOT NULL UNIQUE,
  order_id      bigint NOT NULL REFERENCES orders(id) ON DELETE RESTRICT,
  customer_id   bigint NOT NULL REFERENCES customers(id) ON DELETE RESTRICT,
  kind          text NOT NULL CHECK (kind IN ('refund_only','return_refund')),
  status        text NOT NULL CHECK (status IN (
                  'pending_review','approved','rejected','awaiting_goods',
                  'refund_pending','refunding','refunded','cancelled','closed')),
  initiated_by  text NOT NULL CHECK (initiated_by IN ('customer','staff')),   -- C19 代客发起
  initiator_id  bigint REFERENCES users(id),
  reason        text NOT NULL,
  reject_reason text,
  reviewed_by   bigint REFERENCES users(id),
  reviewed_at   timestamptz,
  received_at   timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  version       bigint NOT NULL DEFAULT 1
);
CREATE INDEX ix_after_sales_order ON after_sales (order_id);
CREATE INDEX ix_after_sales_status ON after_sales (status, created_at);

CREATE TABLE after_sale_items (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  after_sale_id bigint NOT NULL REFERENCES after_sales(id) ON DELETE CASCADE,
  order_item_id bigint NOT NULL REFERENCES order_items(id) ON DELETE RESTRICT,
  qty           bigint NOT NULL CHECK (qty > 0),
  refund_cent   bigint NOT NULL CHECK (refund_cent >= 0),
  received_qty  bigint NOT NULL DEFAULT 0 CHECK (received_qty >= 0),
  restock_qty   bigint NOT NULL DEFAULT 0 CHECK (restock_qty >= 0),
  damage_qty    bigint NOT NULL DEFAULT 0 CHECK (damage_qty >= 0),
  UNIQUE (after_sale_id, order_item_id),
  CONSTRAINT ck_after_sale_receive CHECK (received_qty <= qty AND restock_qty + damage_qty <= received_qty)
);

ALTER TABLE refunds ADD CONSTRAINT fk_refunds_after_sale
  FOREIGN KEY (after_sale_id) REFERENCES after_sales(id) ON DELETE SET NULL;

-- -----------------------------------------------------------------------------
-- 15. 支撑表：幂等、outbox、审计、文件（架构方案 6.2 / 9.2）
-- -----------------------------------------------------------------------------
CREATE TABLE idempotency_keys (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  scope         text NOT NULL,                     -- 命令名，如 order.submit
  key           text NOT NULL,
  request_hash  text NOT NULL,                     -- 规范化参数摘要
  response_code integer,
  response_body jsonb,
  created_at    timestamptz NOT NULL DEFAULT now(),
  expires_at    timestamptz NOT NULL DEFAULT now() + interval '7 days',
  UNIQUE (scope, key)
);

CREATE TABLE outbox_events (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  event_type     text NOT NULL,
  aggregate_type text NOT NULL,
  aggregate_id   bigint NOT NULL,
  payload        jsonb NOT NULL DEFAULT '{}'::jsonb,
  dedupe_key     text UNIQUE,
  status         text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','processing','done','failed')),
  attempts       integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  available_at   timestamptz NOT NULL DEFAULT now(),
  lease_owner    text,
  lease_until    timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now(),
  processed_at   timestamptz
);
CREATE INDEX ix_outbox_events_claim ON outbox_events (available_at, id) WHERE status IN ('pending','processing');

CREATE TABLE audit_logs (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  actor_user_id  bigint REFERENCES users(id),
  actor_identity text,
  action         text NOT NULL,
  object_type    text NOT NULL,
  object_id      bigint,
  before_data    jsonb,
  after_data     jsonb,
  result         text NOT NULL DEFAULT 'ok' CHECK (result IN ('ok','failed')),
  request_id     text,
  created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_audit_object ON audit_logs (object_type, object_id, created_at DESC);

CREATE TABLE files (                               -- 统一文件存储接口（C26）
  id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  storage_key  text NOT NULL UNIQUE,
  visibility   text NOT NULL CHECK (visibility IN ('public','private')),
  owner_type   text,                               -- sign_proof / after_sale_proof / invoice ...
  owner_id     bigint,
  mime         text NOT NULL,
  size_bytes   bigint NOT NULL CHECK (size_bytes > 0),
  sha256       text NOT NULL,
  created_by   bigint REFERENCES users(id),
  created_at   timestamptz NOT NULL DEFAULT now()
);

-- -----------------------------------------------------------------------------
-- 15.1 前向引用补外键（建表顺序受业务依赖约束，集中在此补齐）
-- -----------------------------------------------------------------------------
ALTER TABLE staff_credentials
  ADD CONSTRAINT fk_staff_group FOREIGN KEY (group_id) REFERENCES permission_groups(id) ON DELETE RESTRICT;
-- 同一事务内允许先写预留、后写订单，提交时校验（M2：allocate_order_id → reserve → 落单）
ALTER TABLE reservations
  ADD CONSTRAINT fk_reservations_order FOREIGN KEY (order_id) REFERENCES orders(id)
  ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE sign_records
  ADD CONSTRAINT fk_sign_proof FOREIGN KEY (proof_file_id) REFERENCES files(id) ON DELETE SET NULL;
ALTER TABLE return_inbounds
  ADD CONSTRAINT fk_return_inbound_task FOREIGN KEY (delivery_task_id) REFERENCES delivery_tasks(id) ON DELETE RESTRICT;

-- -----------------------------------------------------------------------------
-- 16. 权限授予（ADR-001 D4：运行账号无 DDL；只读账号只读）
-- -----------------------------------------------------------------------------
GRANT USAGE ON SCHEMA public TO b2b_app, b2b_ro;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO b2b_ro;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;
GRANT EXECUTE ON FUNCTION next_document_no(text, date, integer) TO b2b_app, b2b_ro;

ALTER DEFAULT PRIVILEGES FOR ROLE b2b_migrator IN SCHEMA public
  GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO b2b_app;
ALTER DEFAULT PRIVILEGES FOR ROLE b2b_migrator IN SCHEMA public
  GRANT SELECT ON TABLES TO b2b_ro;
-- 后续迁移新建的序列（自增/编号）同样自动可用：否则运行账号取号会 42501（N2）
ALTER DEFAULT PRIVILEGES FOR ROLE b2b_migrator IN SCHEMA public
  GRANT USAGE, SELECT ON SEQUENCES TO b2b_app;
ALTER DEFAULT PRIVILEGES FOR ROLE b2b_migrator IN SCHEMA public
  GRANT SELECT ON SEQUENCES TO b2b_ro;

-- 运行账号不得建表/改表（等价于 REVOKE CREATE ON SCHEMA）
REVOKE CREATE ON SCHEMA public FROM b2b_app, b2b_ro;

-- 应用登录角色：只授予 b2b_app；口令由部署注入（deploy/postgres/10_bootstrap_roles.sh），
-- 仓库里不出现任何口令。应用连接串必须用它，不得用 POSTGRES_USER（超级用户）。
-- 执行者需要 b2b_app 的 ADMIN OPTION（bootstrap 脚本已把该权限给 b2b_migrator）。
GRANT b2b_app TO b2b_login;

-- 只追加表：历史流水与审计不得被修改或删除（PRD §2.2「只追加流水」、架构 9.2「审计只追加」）
-- 仅在 0001 授予后立即收回，避免运行账号误用 UPDATE/DELETE 篡改既有事实
REVOKE UPDATE, DELETE ON audit_logs FROM b2b_app;
REVOKE UPDATE, DELETE ON stock_movements FROM b2b_app;
REVOKE UPDATE, DELETE ON order_status_logs FROM b2b_app;

-- -----------------------------------------------------------------------------
-- 17. 非主链模块（不在 0001 建表，按里程碑分批；此处仅登记，避免空表）
--   0002：采购与供应商（doc_status_logs / suppliers / purchase_orders /
--         purchase_order_items / purchase_receipts / purchase_receipt_items /
--         purchase_returns / purchase_return_items / supplier_payments /
--         supplier_ledger_entries）
--   0003：库存作业（stock_counts / stock_count_items / stock_shortage_tickets /
--         transfers / transfer_items / transfer_variances；报损/其他出库写
--         outbounds(kind='loss'|'other')，采购退货/调拨以各自单据明细过账，
--         需要独立出库单时统一写 outbounds，不再另建出库表）
--   0004：财务（invoice_applications / invoices / invoice_red_flushes /
--         commission_settlements / commission_settlement_items /
--         delivery_fee_settlements / delivery_fee_settlement_items /
--         supplier_settlements / cash_ledger_entries）
--   0005：营销装修（pages / page_versions / page_components / banners /
--         materials / popup_ads / nav_items）
--   0006：通知与报表（notifications / notification_untouched / report_daily_orders /
--         report_daily_stock / report_snapshots / archived_* 冷表）
--   0007：导入（import_batches / import_rows）
-- -----------------------------------------------------------------------------

COMMIT;
