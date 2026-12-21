-- =============================================================================
-- 0020 经营报表与异步导出（M5-04，D-M5-13/14）
--
-- 1) report_daily_orders：按店铺时区业务日 + 仓库的订单日聚合（净收款/销售成本/毛利）；
-- 2) report_daily_stock：按店铺时区业务日 + 仓库的库存流水日聚合（入/出/净/期末数量与成本金额）；
-- 3) report_snapshots：报表快照（只追加；同一报表类型 + 期间唯一确认，已确认期间不可变）；
-- 4) export_jobs：异步导出任务（pending → running → succeeded | failed；产物落 files 私有文件）。
-- =============================================================================
BEGIN;

CREATE TABLE report_daily_orders (
  id                  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  business_date       date NOT NULL,
  warehouse_id        bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  order_count         bigint NOT NULL CHECK (order_count >= 0),
  gross_amount_cent   bigint NOT NULL CHECK (gross_amount_cent >= 0),
  discount_cent       bigint NOT NULL CHECK (discount_cent >= 0),
  net_received_cent   bigint NOT NULL,
  refund_cent         bigint NOT NULL DEFAULT 0 CHECK (refund_cent >= 0),
  sale_cost           numeric(28,8) NOT NULL DEFAULT 0 CHECK (sale_cost >= 0),
  gross_profit        numeric(28,8) NOT NULL DEFAULT 0,
  rebuilt_at          timestamptz NOT NULL DEFAULT now(),
  UNIQUE (business_date, warehouse_id)
);
CREATE INDEX ix_report_daily_orders_date ON report_daily_orders (business_date DESC, warehouse_id);

CREATE TABLE report_daily_stock (
  id                  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  business_date       date NOT NULL,
  warehouse_id        bigint NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
  in_qty              bigint NOT NULL DEFAULT 0 CHECK (in_qty >= 0),
  out_qty             bigint NOT NULL DEFAULT 0 CHECK (out_qty >= 0),
  net_qty             bigint NOT NULL DEFAULT 0,
  closing_qty         bigint NOT NULL DEFAULT 0,
  closing_cost_value  numeric(28,8) NOT NULL DEFAULT 0 CHECK (closing_cost_value >= 0),
  rebuilt_at          timestamptz NOT NULL DEFAULT now(),
  UNIQUE (business_date, warehouse_id)
);
CREATE INDEX ix_report_daily_stock_date ON report_daily_stock (business_date DESC, warehouse_id);

CREATE TABLE report_snapshots (
  id                       bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  report_type              text NOT NULL CHECK (report_type IN ('daily_orders', 'daily_stock')),
  period_start             date NOT NULL,
  period_end               date NOT NULL,
  warehouse_id             bigint REFERENCES warehouses(id) ON DELETE RESTRICT,
  row_count                bigint NOT NULL CHECK (row_count >= 0),
  total_net_received_cent  bigint NOT NULL DEFAULT 0,
  total_sale_cost          numeric(28,8) NOT NULL DEFAULT 0,
  total_gross_profit       numeric(28,8) NOT NULL DEFAULT 0,
  payload                  jsonb NOT NULL,
  confirmed_by             bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  CHECK (period_end >= period_start)
);
-- 同一报表类型 + 期间（可含仓库）仅允许确认一次（已确认期间不可变）。
CREATE UNIQUE INDEX ux_report_snapshots_period
  ON report_snapshots (report_type, period_start, period_end, (COALESCE(warehouse_id, 0)));
CREATE INDEX ix_report_snapshots_created ON report_snapshots (report_type, created_at DESC);

CREATE TABLE export_jobs (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  job_no        text NOT NULL UNIQUE,
  export_type   text NOT NULL CHECK (export_type IN ('daily_orders', 'daily_stock')),
  filters       jsonb NOT NULL DEFAULT '{}'::jsonb,
  cost_visible  boolean NOT NULL DEFAULT false,
  status        text NOT NULL DEFAULT 'pending'
                CHECK (status IN ('pending', 'running', 'succeeded', 'failed')),
  file_id       bigint REFERENCES files(id) ON DELETE SET NULL,
  row_count     bigint NOT NULL DEFAULT 0 CHECK (row_count >= 0),
  error         text,
  attempts      integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  created_by    bigint REFERENCES users(id) ON DELETE SET NULL,
  started_at    timestamptz,
  processing_at timestamptz,                       -- 本次处理心跳/认领时间（running 超时回收判据，M5-04 复评 P2-3）
  finished_at   timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_export_jobs_failed_error CHECK (status <> 'failed' OR btrim(COALESCE(error, '')) <> '')
);
CREATE INDEX ix_export_jobs_creator ON export_jobs (created_by, created_at DESC);
CREATE INDEX ix_export_jobs_status ON export_jobs (status, created_at);
CREATE INDEX ix_export_jobs_running ON export_jobs (processing_at) WHERE status = 'running';
CREATE INDEX ix_export_jobs_file ON export_jobs (file_id) WHERE file_id IS NOT NULL;

COMMENT ON TABLE report_daily_orders IS '经营报表：日订单聚合（店铺时区业务日；净收款=实付+代收-已退，毛利=净收款-销售成本）';
COMMENT ON TABLE report_daily_stock IS '经营报表：日库存聚合（店铺时区业务日；期末数量/成本金额按流水累计）';
COMMENT ON TABLE report_snapshots IS '报表快照（只追加；同报表类型+期间唯一确认，已确认期间不可变）';
COMMENT ON TABLE export_jobs IS '异步导出任务（pending→running→succeeded|failed；产物为私有文件，按本人+export.execute 下载）';

-- 应用角色读写授权（与 0017–0019 同口径）
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON
      report_daily_orders, report_daily_stock, report_snapshots, export_jobs
      TO b2b_app;
    GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    GRANT SELECT ON
      report_daily_orders, report_daily_stock, report_snapshots, export_jobs
      TO b2b_ro;
    GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;
  END IF;
END $$;

-- 报表快照只追加（已确认期间不可变）：运行账号不得 UPDATE / DELETE
REVOKE UPDATE, DELETE ON report_snapshots FROM b2b_app;

COMMIT;
