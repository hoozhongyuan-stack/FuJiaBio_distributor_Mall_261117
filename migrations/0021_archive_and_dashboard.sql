-- =============================================================================
-- 0021 归档冷表与工作台（M5-05，D-M5-15 / D-M5-16）
--
-- 1) archive_batches：归档批次（pending → running → completed | failed；保留期订单 24 月 / 库存流水 12 月；
--    同一 archive_type 同时仅允许一个活跃批次 pending|running，failed 不占活跃槽位；running 记 processing_at 供超时回收）；
-- 2) archived_orders：订单冷表（只追加，自包含快照；热表 orders 不删除）；
-- 3) archived_stock_movements：库存流水冷表（只追加，自包含快照；热表 stock_movements 不删除）；
-- 4) 工作台（GET /admin/dashboard）只读热表聚合，不新建表/视图（索引复用既有表）。
-- =============================================================================
BEGIN;

CREATE TABLE archive_batches (
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  batch_no         text NOT NULL UNIQUE,
  archive_type     text NOT NULL CHECK (archive_type IN ('orders', 'stock')),
  retention_months integer NOT NULL CHECK (retention_months > 0),
  cutoff_at        timestamptz NOT NULL,
  status           text NOT NULL DEFAULT 'pending'
                   CHECK (status IN ('pending', 'running', 'completed', 'failed')),
  row_count        bigint NOT NULL DEFAULT 0 CHECK (row_count >= 0),
  amount_cent      bigint NOT NULL DEFAULT 0,              -- orders：归档订单实付合计（分）；stock：0
  qty_total        bigint NOT NULL DEFAULT 0,              -- stock：归档流水数量变动合计；orders：0
  cost_total       numeric(28,8) NOT NULL DEFAULT 0,       -- stock：归档流水金额合计（元）；orders：0
  error            text,
  created_by       bigint REFERENCES users(id) ON DELETE SET NULL,
  started_at       timestamptz,
  processing_at    timestamptz,                              -- running 认领时刻；超时回收依据（P2-1）
  finished_at      timestamptz,
  created_at       timestamptz NOT NULL DEFAULT now(),
  updated_at       timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_archive_batches_failed_error
    CHECK (status <> 'failed' OR btrim(COALESCE(error, '')) <> ''),
  CONSTRAINT ck_archive_batches_completed_detail
    CHECK (status <> 'completed' OR (started_at IS NOT NULL AND finished_at IS NOT NULL)),
  CONSTRAINT ck_archive_batches_running_processing
    CHECK (status <> 'running' OR processing_at IS NOT NULL)
);
-- 同一归档类型同时只允许一个活跃批次（pending / running）；failed 不占活跃槽位
CREATE UNIQUE INDEX ux_archive_batches_active
  ON archive_batches (archive_type) WHERE status IN ('pending', 'running');
CREATE INDEX ix_archive_batches_status ON archive_batches (status, created_at);
CREATE INDEX ix_archive_batches_creator ON archive_batches (created_by, created_at DESC);
CREATE INDEX ix_archive_batches_running ON archive_batches (processing_at) WHERE status = 'running';

CREATE TABLE archived_orders (
  order_id          bigint PRIMARY KEY,
  order_no          text NOT NULL,
  customer_id       bigint NOT NULL,
  customer_name     text NOT NULL DEFAULT '',
  salesperson_id    bigint,
  warehouse_id      bigint NOT NULL,
  warehouse_code    text NOT NULL DEFAULT '',
  warehouse_name    text NOT NULL DEFAULT '',
  status            text NOT NULL,
  payment_method    text NOT NULL,
  goods_amount_cent bigint NOT NULL CHECK (goods_amount_cent >= 0),
  discount_cent     bigint NOT NULL CHECK (discount_cent >= 0),
  payable_cent      bigint NOT NULL CHECK (payable_cent >= 0),
  paid_cent         bigint NOT NULL CHECK (paid_cent >= 0),
  collected_cent    bigint NOT NULL CHECK (collected_cent >= 0),
  refunded_cent     bigint NOT NULL CHECK (refunded_cent >= 0),
  placed_at         timestamptz NOT NULL,
  closed_reason     text,
  batch_id          bigint NOT NULL REFERENCES archive_batches(id) ON DELETE RESTRICT,
  archived_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_archived_orders_placed ON archived_orders (placed_at DESC, order_id DESC);
CREATE INDEX ix_archived_orders_warehouse_placed
  ON archived_orders (warehouse_id, placed_at DESC, order_id DESC);
CREATE INDEX ix_archived_orders_batch ON archived_orders (batch_id);

CREATE TABLE archived_stock_movements (
  movement_id   bigint PRIMARY KEY,
  warehouse_id  bigint NOT NULL,
  warehouse_code text NOT NULL DEFAULT '',
  warehouse_name text NOT NULL DEFAULT '',
  sku_id        bigint NOT NULL,
  sku_code      text NOT NULL DEFAULT '',
  product_name  text NOT NULL DEFAULT '',
  kind          text NOT NULL,
  qty_delta     bigint NOT NULL,
  reserved_delta bigint NOT NULL DEFAULT 0,
  unit_cost     numeric(28,8),
  amount_delta  numeric(28,8),
  ref_type      text,
  ref_id        bigint,
  ref_no        text,
  reason        text,
  created_at    timestamptz NOT NULL,
  batch_id      bigint NOT NULL REFERENCES archive_batches(id) ON DELETE RESTRICT,
  archived_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_archived_stock_created
  ON archived_stock_movements (created_at DESC, movement_id DESC);
CREATE INDEX ix_archived_stock_warehouse_created
  ON archived_stock_movements (warehouse_id, created_at DESC, movement_id DESC);
CREATE INDEX ix_archived_stock_batch ON archived_stock_movements (batch_id);

COMMENT ON TABLE archive_batches IS '归档批次（M5-05：orders 保留 24 月 / stock 保留 12 月；pending→running→completed|failed）';
COMMENT ON TABLE archived_orders IS '订单冷表（只追加；自包含快照；热表 orders 不删除）';
COMMENT ON TABLE archived_stock_movements IS '库存流水冷表（只追加；自包含快照；热表 stock_movements 不删除）';

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE ON archive_batches TO b2b_app;
    GRANT SELECT, INSERT ON archived_orders, archived_stock_movements TO b2b_app;
    GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON archive_batches, archived_orders, archived_stock_movements TO b2b_ro;
    GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;
  END IF;
END $$;

-- 批次不可删除；冷表只追加（运行账号不得 UPDATE / DELETE）
REVOKE DELETE ON archive_batches FROM b2b_app;
REVOKE UPDATE, DELETE ON archived_orders, archived_stock_movements FROM b2b_app;

COMMIT;
