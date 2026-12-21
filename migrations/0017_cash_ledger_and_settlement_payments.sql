-- =============================================================================
-- B2B 采购商城 · 迁移 0017：资金台账接入 + 结算付款记录（M4-09 B1 收口 G1/G2/G3）
--
-- 编号声明（2026-12-21）：
--   主链取 `0017`（M4-09 收口片）；非主链财务若再引入，顺延为 `0018_finance`
--   （`docs/M4-方案与验收用例.md` §5.4 与 `docs/M2-方案与验收用例.md` §7.4 已同步）。
--
-- 范围：
--   1) G3：`cash_ledger_entries` 真正接入。表已存在（0015_finance）则复用并扩列，
--      不存在则按新形状建；补 `business_date` / `direction` / 主体 / 关联单据 / 事件键，
--      并把 kind 闭集扩为 `payment`、`settlement_paid`。
--   2) G1：历史回填——从 `cash_collections`（签收代收 + 已确认交款）、`payments`
--      （在线成功）、`refunds`（成功退款）生成可追溯到源单据的台账行；逐次部分交款的
--      事件不可精确还原，按 `cash_collections.confirmed_cent` 汇总成一条并明确标注，
--      同时写 `cash_ledger_coverage` 覆盖起点（对账响应据此说明，不假装全历史可复现）。
--   3) G2：`settlement_payments`（只追加）：结算单、金额、方式、账户、凭证、付款时间、
--      操作人、幂等键；历史已付结算回填一条 `method='legacy'` 汇总行。
--   4) P1-3：`file.upload` 存量权限组补授权（幂等；只补不删）。
--
-- 明确不含：
--   - 不改 0001–0016 任何迁移本体；不改 `cash_collections` / `payments` / `refunds` 口径；
--   - 不删除历史台账行（只追加表一律收回 UPDATE/DELETE）。
--
-- 回填时区：业务日按 `current_setting('b2b.shop_tz', true)`（缺省 `Asia/Shanghai`，
-- 与 `ShopTimeZone::default_cn()` 一致）换算；非默认时区的部署可在执行前
-- `SET LOCAL b2b.shop_tz = '<IANA 名称>'` 覆盖。`occurred_at` 保留源事件时刻，
-- 业务日可随时按店铺时区重算。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 资金台账（复用 0015 已建表；不存在则按新形状建）
--    一行 = 一次资金动作：谁（主体）、什么时候（business_date / occurred_at）、
--    方向（direction + 带符号金额）、关联哪张单据（source_type/source_id/source_no）。
--    主体列为对账维度：配送员对账按 courier_id，客户对账按 customer_id。
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS cash_ledger_entries (
  id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  subject_type   text NOT NULL DEFAULT 'courier',
  courier_id     bigint REFERENCES couriers(id) ON DELETE RESTRICT,
  customer_id    bigint REFERENCES customers(id) ON DELETE RESTRICT,
  salesperson_id bigint REFERENCES identities(id) ON DELETE RESTRICT,
  order_id       bigint REFERENCES orders(id) ON DELETE RESTRICT,
  task_id        bigint REFERENCES delivery_tasks(id) ON DELETE SET NULL,
  warehouse_id   bigint REFERENCES warehouses(id) ON DELETE RESTRICT,
  business_date  date NOT NULL,
  occurred_at    timestamptz NOT NULL DEFAULT now(),
  kind           text NOT NULL,
  direction      text NOT NULL,
  amount_cent    bigint NOT NULL CHECK (amount_cent <> 0),
  source_type    text NOT NULL DEFAULT 'manual',
  source_id      bigint,
  source_no      text,
  event_key      text,
  backfilled     boolean NOT NULL DEFAULT false,
  note           text NOT NULL DEFAULT '',
  created_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at     timestamptz NOT NULL DEFAULT now()
);

-- 复用 0015 形状时的扩列（存在即跳过）。
ALTER TABLE cash_ledger_entries ALTER COLUMN courier_id DROP NOT NULL;
ALTER TABLE cash_ledger_entries
  ADD COLUMN IF NOT EXISTS subject_type   text NOT NULL DEFAULT 'courier',
  ADD COLUMN IF NOT EXISTS customer_id    bigint REFERENCES customers(id) ON DELETE RESTRICT,
  ADD COLUMN IF NOT EXISTS salesperson_id bigint REFERENCES identities(id) ON DELETE RESTRICT,
  ADD COLUMN IF NOT EXISTS order_id       bigint REFERENCES orders(id) ON DELETE RESTRICT,
  ADD COLUMN IF NOT EXISTS warehouse_id   bigint REFERENCES warehouses(id) ON DELETE RESTRICT,
  ADD COLUMN IF NOT EXISTS occurred_at    timestamptz NOT NULL DEFAULT now(),
  ADD COLUMN IF NOT EXISTS direction      text,
  ADD COLUMN IF NOT EXISTS source_no      text,
  ADD COLUMN IF NOT EXISTS event_key      text,
  ADD COLUMN IF NOT EXISTS backfilled     boolean NOT NULL DEFAULT false;

-- 0015 的业务日列名为 `entry_date`：统一改名为 `business_date`（表已改过则跳过）。
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'cash_ledger_entries'
       AND column_name = 'entry_date'
  ) AND NOT EXISTS (
    SELECT 1 FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'cash_ledger_entries'
       AND column_name = 'business_date'
  ) THEN
    ALTER TABLE cash_ledger_entries RENAME COLUMN entry_date TO business_date;
  END IF;
END $$;

ALTER TABLE cash_ledger_entries ADD COLUMN IF NOT EXISTS business_date date;

-- 既有行（0015 形状）补方向：正数=in，负数=out。
UPDATE cash_ledger_entries
   SET direction = CASE WHEN amount_cent > 0 THEN 'in' ELSE 'out' END
 WHERE direction IS NULL;

ALTER TABLE cash_ledger_entries ALTER COLUMN direction SET NOT NULL;
ALTER TABLE cash_ledger_entries ALTER COLUMN business_date SET NOT NULL;

-- 0015 的 kind CHECK 是内联约束（自动命名），按定义识别后全部删除再重建为具名闭集
-- （含 kind 的既有 CHECK 只有内联 kind 闭集与 ck_cle_sign，二者下面都会重建）。
DO $$
DECLARE
  v_name text;
BEGIN
  FOR v_name IN
    SELECT conname
      FROM pg_constraint
     WHERE conrelid = 'public.cash_ledger_entries'::regclass
       AND contype = 'c'
       AND pg_get_constraintdef(oid) ILIKE '%kind%'
  LOOP
    EXECUTE format('ALTER TABLE cash_ledger_entries DROP CONSTRAINT %I', v_name);
  END LOOP;
END $$;

ALTER TABLE cash_ledger_entries
  DROP CONSTRAINT IF EXISTS ck_cle_sign,
  DROP CONSTRAINT IF EXISTS ck_cle_kind,
  DROP CONSTRAINT IF EXISTS ck_cle_direction,
  DROP CONSTRAINT IF EXISTS ck_cle_subject;

ALTER TABLE cash_ledger_entries
  ADD CONSTRAINT ck_cle_kind CHECK (kind IN (
        'opening','collected','remitted','refund_offset','adjustment','payment','settlement_paid')),
  ADD CONSTRAINT ck_cle_direction CHECK (
        (direction = 'in'  AND amount_cent > 0) OR
        (direction = 'out' AND amount_cent < 0)),
  ADD CONSTRAINT ck_cle_sign CHECK (
        (kind IN ('collected','payment') AND amount_cent > 0) OR
        (kind IN ('remitted','refund_offset','settlement_paid') AND amount_cent < 0) OR
        (kind IN ('opening','adjustment'))),
  ADD CONSTRAINT ck_cle_subject CHECK (
        (subject_type = 'courier'     AND courier_id     IS NOT NULL) OR
        (subject_type = 'customer'    AND customer_id    IS NOT NULL) OR
        (subject_type = 'salesperson' AND salesperson_id IS NOT NULL));

DROP INDEX IF EXISTS ix_cle_courier_date;
CREATE INDEX ix_cle_courier_date  ON cash_ledger_entries (courier_id, business_date);
CREATE INDEX IF NOT EXISTS ix_cle_customer_date ON cash_ledger_entries (customer_id, business_date);
CREATE INDEX IF NOT EXISTS ix_cle_order         ON cash_ledger_entries (order_id, business_date);
CREATE INDEX IF NOT EXISTS ix_cle_subject_date  ON cash_ledger_entries (subject_type, business_date);

-- 一个任务只允许一条签收代收；同一业务事件（幂等键）只允许追加一次。
CREATE UNIQUE INDEX IF NOT EXISTS ux_cle_collected_task
  ON cash_ledger_entries (task_id) WHERE kind = 'collected' AND task_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS ux_cle_event_key
  ON cash_ledger_entries (event_key) WHERE event_key IS NOT NULL;

COMMENT ON TABLE cash_ledger_entries IS
  '资金台账（只追加，M4-09 G3）：一行一次资金动作；配送员对账按 courier_id，客户对账按 customer_id，'
  '期间一律按 business_date/occurred_at 汇总，历史期间重跑结果稳定';
COMMENT ON COLUMN cash_ledger_entries.event_key IS
  '业务事件唯一键（如 collection:<id>:<幂等键>）；唯一索引兜底「同一事件不二次追加」';
COMMENT ON COLUMN cash_ledger_entries.backfilled IS
  'true = 0017 迁移从源单据回填的历史行（逐次事件不可精确还原的按汇总回填，见 note）';

-- -----------------------------------------------------------------------------
-- 2. 台账覆盖起点（对账响应据此说明「从哪一刻起逐事件可复现」）
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS cash_ledger_coverage (
  id            smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
  covered_from  timestamptz NOT NULL,
  backfilled_at timestamptz NOT NULL DEFAULT now(),
  note          text NOT NULL
);

INSERT INTO cash_ledger_coverage (id, covered_from, note)
VALUES (1, now(),
        '0017 迁移回填：此前的台账行由 cash_collections / payments / refunds 当前状态推导；'
        '部分交款的逐次确认事件不可精确还原，已按 confirmed_cent 汇总成一条并标注 backfilled=true。'
        '此后的资金动作由业务事务逐事件实时追加，历史期间可复现。')
ON CONFLICT (id) DO NOTHING;

-- -----------------------------------------------------------------------------
-- 3. G1 历史回填（只追加；已存在同一 event_key 则跳过）
-- -----------------------------------------------------------------------------
DO $$
DECLARE
  v_tz text := COALESCE(NULLIF(current_setting('b2b.shop_tz', true), ''), 'Asia/Shanghai');
BEGIN
  -- 3.1 签收代收：应收额（签收时刻）。
  EXECUTE format($sql$
    INSERT INTO cash_ledger_entries
      (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
       business_date, occurred_at, kind, direction, amount_cent,
       source_type, source_id, source_no, event_key, backfilled, note)
    SELECT 'courier', dt.courier_id, o.customer_id, o.id, dt.id, dt.warehouse_id,
           (COALESCE(dt.signed_at, o.placed_at) AT TIME ZONE %1$L)::date,
           COALESCE(dt.signed_at, o.placed_at),
           'collected', 'in', cc.receivable_cent,
           'cash_collection', cc.id, dt.task_no,
           'backfill:collected:' || cc.id, true,
           '0017 回填：签收代收（来源 cash_collections.receivable_cent）'
      FROM cash_collections cc
      JOIN delivery_tasks dt ON dt.id = cc.task_id
      JOIN orders o ON o.id = dt.order_id
     WHERE cc.receivable_cent > 0
       AND dt.courier_id IS NOT NULL
    ON CONFLICT DO NOTHING
  $sql$, v_tz);

  -- 3.2 交款：按 confirmed_cent 汇总（逐次部分交款事件不可精确还原）。
  EXECUTE format($sql$
    INSERT INTO cash_ledger_entries
      (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
       business_date, occurred_at, kind, direction, amount_cent,
       source_type, source_id, source_no, event_key, backfilled, note)
    SELECT 'courier', dt.courier_id, o.customer_id, o.id, dt.id, dt.warehouse_id,
           (COALESCE(cc.confirmed_at, dt.signed_at, o.placed_at) AT TIME ZONE %1$L)::date,
           COALESCE(cc.confirmed_at, dt.signed_at, o.placed_at),
           'remitted', 'out', -cc.confirmed_cent,
           'cash_collection', cc.id, dt.task_no,
           'backfill:remitted:' || cc.id, true,
           '0017 回填：已确认交款按 cash_collections.confirmed_cent 汇总（逐次部分交款事件不可精确还原）'
      FROM cash_collections cc
      JOIN delivery_tasks dt ON dt.id = cc.task_id
      JOIN orders o ON o.id = dt.order_id
     WHERE cc.confirmed_cent > 0
       AND dt.courier_id IS NOT NULL
    ON CONFLICT DO NOTHING
  $sql$, v_tz);

  -- 3.3 在线收款：支付单成功。
  EXECUTE format($sql$
    INSERT INTO cash_ledger_entries
      (subject_type, customer_id, order_id, warehouse_id,
       business_date, occurred_at, kind, direction, amount_cent,
       source_type, source_id, source_no, event_key, backfilled, note)
    SELECT 'customer', o.customer_id, o.id, o.warehouse_id,
           (COALESCE(p.paid_at, p.created_at) AT TIME ZONE %1$L)::date,
           COALESCE(p.paid_at, p.created_at),
           'payment', 'in', p.amount_cent,
           'payment', p.id, p.payment_no,
           'backfill:payment:' || p.id, true,
           '0017 回填：在线支付成功（来源 payments）'
      FROM payments p
      JOIN orders o ON o.id = p.order_id
     WHERE p.status = 'succeeded'
    ON CONFLICT DO NOTHING
  $sql$, v_tz);

  -- 3.4 退款：成功退款；COD 已代收的订单同时挂配送员（抵扣待上交）。
  EXECUTE format($sql$
    INSERT INTO cash_ledger_entries
      (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
       business_date, occurred_at, kind, direction, amount_cent,
       source_type, source_id, source_no, event_key, backfilled, note)
    SELECT CASE WHEN cc.id IS NOT NULL THEN 'courier' ELSE 'customer' END,
           CASE WHEN cc.id IS NOT NULL THEN dt.courier_id ELSE NULL END,
           o.customer_id, o.id, dt.id, o.warehouse_id,
           (COALESCE(r.finished_at, r.created_at) AT TIME ZONE %1$L)::date,
           COALESCE(r.finished_at, r.created_at),
           'refund_offset', 'out', -r.amount_cent,
           'refund', r.id, r.refund_no,
           'backfill:refund:' || r.id, true,
           '0017 回填：退款成功（来源 refunds）'
      FROM refunds r
      JOIN orders o ON o.id = r.order_id
      LEFT JOIN delivery_tasks dt ON dt.order_id = o.id
      LEFT JOIN cash_collections cc ON cc.task_id = dt.id
     WHERE r.status = 'succeeded'
    ON CONFLICT DO NOTHING
  $sql$, v_tz);
END $$;

-- -----------------------------------------------------------------------------
-- 4. G2 结算付款记录（只追加）
-- -----------------------------------------------------------------------------
CREATE TABLE settlement_payments (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  payment_no      text NOT NULL UNIQUE,
  object_type     text NOT NULL CHECK (object_type IN ('commission_settlement','delivery_fee_settlement')),
  settlement_id   bigint NOT NULL,
  settlement_no   text NOT NULL,
  -- 复评 P2：付款金额必须 > 0（接口 422 同步）；负向/零待付不支持付款结清。
  amount_cent     bigint NOT NULL CHECK (amount_cent > 0),
  -- 复评 P2：结算单外键（ON DELETE RESTRICT），与 object_type 互斥绑定。
  commission_settlement_id   bigint REFERENCES commission_settlements(id) ON DELETE RESTRICT,
  delivery_fee_settlement_id bigint REFERENCES delivery_fee_settlements(id) ON DELETE RESTRICT,
  method          text NOT NULL CHECK (method IN ('bank','cash','wechat','alipay','other','legacy')),
  account         text NOT NULL DEFAULT '',
  voucher_file_id bigint REFERENCES files(id) ON DELETE SET NULL,
  paid_at         timestamptz NOT NULL,
  paid_by         bigint REFERENCES users(id) ON DELETE SET NULL,
  idempotency_key text,
  note            text NOT NULL DEFAULT '',
  created_at      timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_sp_object CHECK (
    (object_type = 'commission_settlement'
       AND commission_settlement_id IS NOT NULL
       AND delivery_fee_settlement_id IS NULL
       AND settlement_id = commission_settlement_id)
    OR
    (object_type = 'delivery_fee_settlement'
       AND delivery_fee_settlement_id IS NOT NULL
       AND commission_settlement_id IS NULL
       AND settlement_id = delivery_fee_settlement_id))
);
CREATE INDEX ix_sp_settlement ON settlement_payments (object_type, settlement_id, paid_at);
CREATE UNIQUE INDEX ux_sp_idempotency
  ON settlement_payments (object_type, settlement_id, idempotency_key)
  WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE settlement_payments IS
  '结算付款记录（只追加，M4-09 G2）：Σ amount_cent 与结算单 paid_cent 恒等；'
  'method=legacy 为 0017 回填的历史已付汇总行';

-- 4.1 历史已付结算回填一条 legacy 汇总行（多次部分付款不可精确还原）。
INSERT INTO settlement_payments
  (payment_no, object_type, settlement_id, settlement_no, amount_cent, method,
   paid_at, note, commission_settlement_id)
SELECT 'LEGACY-' || s.settlement_no, 'commission_settlement', s.id, s.settlement_no,
       s.paid_cent, 'legacy', COALESCE(s.paid_at, s.created_at),
       '0017 回填：历史已付结算汇总行（逐次付款方式/凭证不可还原）', s.id
  FROM commission_settlements s
 WHERE s.paid_cent > 0
ON CONFLICT (payment_no) DO NOTHING;

INSERT INTO settlement_payments
  (payment_no, object_type, settlement_id, settlement_no, amount_cent, method,
   paid_at, note, delivery_fee_settlement_id)
SELECT 'LEGACY-' || s.settlement_no, 'delivery_fee_settlement', s.id, s.settlement_no,
       s.paid_cent, 'legacy', COALESCE(s.paid_at, s.created_at),
       '0017 回填：历史已付结算汇总行（逐次付款方式/凭证不可还原）', s.id
  FROM delivery_fee_settlements s
 WHERE s.paid_cent > 0
ON CONFLICT (payment_no) DO NOTHING;

-- -----------------------------------------------------------------------------
-- 5. 视图（对账口径按新列重建）
-- -----------------------------------------------------------------------------
DROP VIEW IF EXISTS v_courier_cash_outstanding;
CREATE VIEW v_courier_cash_outstanding AS
SELECT c.id AS courier_id,
       c.name,
       c.status,
       COALESCE(SUM(e.amount_cent) FILTER (
         WHERE e.kind IN ('collected','remitted','refund_offset','opening','adjustment')), 0)::bigint AS outstanding_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'collected'), 0)::bigint AS collected_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'remitted'), 0)::bigint AS remitted_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'refund_offset'), 0)::bigint AS refund_offset_cent,
       COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'settlement_paid'), 0)::bigint AS settlement_paid_cent,
       MAX(e.business_date) AS last_entry_date
  FROM couriers c
  LEFT JOIN cash_ledger_entries e ON e.courier_id = c.id
 GROUP BY c.id, c.name, c.status;

-- -----------------------------------------------------------------------------
-- 6. P1-3：`file.upload` 存量权限组补授权（幂等；只补不删）
--    口径：已持有任一「需要上传附件」的员工授权项的权限组，补 `file.upload`；
--    客户与配送员自助上传不受此限（既有豁免不变）。
-- -----------------------------------------------------------------------------
UPDATE permission_groups
   SET permissions = array_append(permissions, 'file.upload'::text)
 WHERE NOT ('file.upload' = ANY(permissions))
   AND permissions && ARRAY[
         'invoice.manage','after_sale.manage','after_sale.receive',
         'purchase.manage','purchase.pay','refund.execute','collection.confirm'
       ]::text[];

-- -----------------------------------------------------------------------------
-- 7. 权限（只追加表收回 UPDATE/DELETE）
-- -----------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON
  cash_ledger_entries, settlement_payments, cash_ledger_coverage
TO b2b_app;
GRANT SELECT ON
  cash_ledger_entries, settlement_payments, cash_ledger_coverage,
  v_courier_cash_outstanding
TO b2b_ro;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_app;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO b2b_ro;

REVOKE UPDATE, DELETE ON cash_ledger_entries FROM b2b_app;
REVOKE UPDATE, DELETE ON settlement_payments FROM b2b_app;
REVOKE INSERT, UPDATE, DELETE ON cash_ledger_coverage FROM b2b_app;

COMMIT;
