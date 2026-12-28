-- =============================================================================
-- 0021 归档恢复演练（M5-05 / D-M5-15 / G5-6；P3-3 库名双守卫 + 显式确认）
--
-- 口径：归档只追加冷表与批次，**不物理删除热表数据**；恢复/回滚只做演练脚本与断言，
-- 不做自动删除。本脚本只读校验已完成归档批次的冷表行数/金额与批次台账一致、
-- 冷表行自包含且可恢复，不执行任何 DELETE / UPDATE / INSERT / TRUNCATE。
--
-- 守卫（与 0009 回滚演练同口径）：
--   1) 当前库名必须匹配 `b2b_drill*`（仅一次性演练库）；
--   2) 当前库名不得含 prod / b2b_dev / b2b_ci / business；
--   3) 必须显式传入 `-v DRILL_CONFIRM=1`；任一不满足即报错退出，不触碰任何数据。
--
-- 用法：
--   psql "$DRILL_DATABASE_URL" -v ON_ERROR_STOP=1 -v DRILL_CONFIRM=1 \
--     -f scripts/db/0021_archive_restore_drill.sql
-- =============================================================================
\set ON_ERROR_STOP on

\if :{?DRILL_CONFIRM}
  \set drill_confirm :DRILL_CONFIRM
\else
  \set drill_confirm ''
\endif
-- psql 不会在 DO 的 dollar-quoted 块内做变量替换，先经 set_config 传入会话参数再在 DO 内读取。
SELECT set_config('b2b.drill_confirm', :'drill_confirm', false) AS drill_confirm_set \gset

DO $$
DECLARE
  v_db      text := current_database();
  v_confirm text := current_setting('b2b.drill_confirm', true);
BEGIN
  IF v_db IS NULL OR btrim(v_db) = '' THEN
    RAISE EXCEPTION '拒绝：无法获取当前库名，禁止执行恢复演练';
  END IF;
  IF v_db !~ '^b2b_drill' THEN
    RAISE EXCEPTION '拒绝：恢复演练只允许在 b2b_drill* 一次性演练库执行，当前库：%', v_db;
  END IF;
  IF v_db ~* '(prod|b2b_dev|b2b_ci|business)' THEN
    RAISE EXCEPTION '拒绝：当前库名疑似业务/CI 库，禁止演练：%', v_db;
  END IF;
  IF v_confirm IS DISTINCT FROM '1' THEN
    RAISE EXCEPTION '拒绝：需显式设置 DRILL_CONFIRM=1（psql -v DRILL_CONFIRM=1）确认在一次性演练库执行';
  END IF;
  RAISE NOTICE '恢复演练守卫通过（库=%s，已显式确认；只读校验，不做删除/恢复写入）', v_db;
END $$;

DO $$
DECLARE
  v_orders_batches bigint;
  v_orders_bad     bigint;
  v_orders_rows    bigint;
  v_orders_paid    bigint;
  v_stock_batches  bigint;
  v_stock_bad      bigint;
  v_stock_rows     bigint;
  v_stock_qty      bigint;
  v_stock_amount   numeric(28,8);
BEGIN
  SELECT count(*) INTO v_orders_batches FROM archive_batches WHERE archive_type = 'orders' AND status = 'completed';
  SELECT count(*) INTO v_orders_bad
    FROM archive_batches b
    LEFT JOIN (
      SELECT batch_id, count(*)::bigint AS cnt, COALESCE(SUM(paid_cent), 0)::bigint AS paid
        FROM archived_orders GROUP BY batch_id
    ) a ON a.batch_id = b.id
   WHERE b.archive_type = 'orders' AND b.status = 'completed'
     AND (b.finished_at IS NULL
          OR COALESCE(a.cnt, 0) <> b.row_count
          OR COALESCE(a.paid, 0) <> b.amount_cent);
  IF v_orders_bad <> 0 THEN
    RAISE EXCEPTION '恢复演练失败：% 个已完成订单批次的冷表行数/实付合计与批次台账不一致', v_orders_bad;
  END IF;
  SELECT count(*)::bigint, COALESCE(SUM(a.paid_cent), 0)::bigint
    INTO v_orders_rows, v_orders_paid
    FROM archived_orders a JOIN archive_batches b ON b.id = a.batch_id
   WHERE b.archive_type = 'orders' AND b.status = 'completed';

  SELECT count(*) INTO v_stock_batches FROM archive_batches WHERE archive_type = 'stock' AND status = 'completed';
  SELECT count(*) INTO v_stock_bad
    FROM archive_batches b
    LEFT JOIN (
      SELECT batch_id, count(*)::bigint AS cnt, COALESCE(SUM(qty_delta), 0)::bigint AS qty,
             COALESCE(SUM(amount_delta), 0)::numeric(28,8) AS amt
        FROM archived_stock_movements GROUP BY batch_id
    ) a ON a.batch_id = b.id
   WHERE b.archive_type = 'stock' AND b.status = 'completed'
     AND (b.finished_at IS NULL
          OR COALESCE(a.cnt, 0) <> b.row_count
          OR COALESCE(a.qty, 0) <> b.qty_total
          OR COALESCE(a.amt, 0) <> b.cost_total);
  IF v_stock_bad <> 0 THEN
    RAISE EXCEPTION '恢复演练失败：% 个已完成库存流水批次的冷表行数/数量/金额与批次台账不一致', v_stock_bad;
  END IF;
  SELECT count(*)::bigint, COALESCE(SUM(a.qty_delta), 0)::bigint, COALESCE(SUM(a.amount_delta), 0)::numeric(28,8)
    INTO v_stock_rows, v_stock_qty, v_stock_amount
    FROM archived_stock_movements a JOIN archive_batches b ON b.id = a.batch_id
   WHERE b.archive_type = 'stock' AND b.status = 'completed';

  -- 恢复演练（只读核对，不执行恢复/删除）：
  -- 冷表行按主键可写回热表；若需人工恢复，应以冷表中自包含快照字段与 `INSERT ... ON CONFLICT DO NOTHING`
  -- 在审批后另行执行，本脚本不自动执行任何写入或删除。
  RAISE NOTICE '归档恢复演练通过：已完成订单批次 % 个（冷表 % 行 / 实付合计 % 分），已完成库存流水批次 % 个（冷表 % 行 / 数量 % 件 / 金额 % 元）；冷表与批次台账一致，热表未被删除，未执行任何恢复/删除写入。',
    v_orders_batches, v_orders_rows, v_orders_paid, v_stock_batches, v_stock_rows, v_stock_qty, v_stock_amount;
END $$;
