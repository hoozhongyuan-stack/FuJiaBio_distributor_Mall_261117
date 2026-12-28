-- M3 §5.9 账实核对（八条，全库口径）
-- 用法：psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f docs/m3/账实核对-§5.9.sql
-- 判定：任一查询返回行即 RAISE EXCEPTION，psql 退出码非 0（不平即失败，评审 N12）。
--
-- 口径修订（评审 N1/N2，已同步回写 M3-方案与验收用例.md §5.9）：
-- - #4 退货入库实现为「每 SKU 一条回补流水」（reservations.rs restock_return，
--   AGENTS.md M3-08 口径），原 SQL「已验收恰好 1 条」在多 SKU 退货单会误报；
--   改为按「退货单 + SKU」逐行核对：仅 qty_restock > 0 的 SKU 应有流水
--   （未验收 0 条、已验收每 SKU 1 条；全破损 qty_restock=0 允许 0 条），
--   且已验收单回补流水总数 = 该单 qty_restock > 0 的去重 SKU 数；
-- - #8 仍查询 order_status_logs，采用更宽不变量：已完成订单在 signed 之后不得再有
--   任何 order_status_logs，且状态日志不得出现 receipt / collection 类事件
--   （背景：真实回单/交款事件写 audit_logs；交款/回单前后日志条数不变由用例断言兜底）。

DO $m3_reconcile$
DECLARE
  v_rows bigint;
BEGIN
  -- 1) 库存余额与流水恒等（数量、锁定、金额三项同时核对）
  SELECT count(*) INTO v_rows FROM (
    SELECT b.warehouse_id, b.sku_id, b.on_hand, b.reserved, b.cost_value,
           COALESCE(SUM(m.qty_delta),0)      AS qty_sum,
           COALESCE(SUM(m.reserved_delta),0) AS reserved_sum,
           COALESCE(SUM(m.amount_delta),0)   AS amount_sum
      FROM stock_balances b
      LEFT JOIN stock_movements m
             ON m.warehouse_id = b.warehouse_id AND m.sku_id = b.sku_id
     GROUP BY 1,2,3,4,5
    HAVING b.on_hand <> COALESCE(SUM(m.qty_delta),0)
        OR b.reserved <> COALESCE(SUM(m.reserved_delta),0)
        OR b.cost_value <> COALESCE(SUM(m.amount_delta),0)
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #1 库存余额与流水不恒等：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #1 库存余额 vs 流水：0 行';

  -- 2) 锁定与活动预留一致
  SELECT count(*) INTO v_rows FROM (
    SELECT b.warehouse_id, b.sku_id, b.reserved, COALESCE(SUM(r.qty),0) AS active_sum
      FROM stock_balances b
      LEFT JOIN reservations r
             ON r.warehouse_id=b.warehouse_id AND r.sku_id=b.sku_id AND r.status='active'
     GROUP BY 1,2,3
    HAVING b.reserved <> COALESCE(SUM(r.qty),0)
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #2 锁定余额与活动预留不一致：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #2 锁定 vs 活动预留：0 行';

  -- 3) 出库单金额 = 明细合计；每单仅一张销售出库单
  SELECT count(*) INTO v_rows FROM (
    SELECT o.outbound_no, o.total_cost, COALESCE(SUM(i.amount),0) AS item_sum
      FROM outbounds o LEFT JOIN outbound_items i ON i.outbound_id=o.id
     GROUP BY 1,2
    HAVING o.total_cost <> COALESCE(SUM(i.amount),0)
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #3a 出库单金额与明细不符：% 行', v_rows;
  END IF;
  SELECT count(*) INTO v_rows FROM (
    SELECT order_id, count(*) FROM outbounds WHERE kind='sale' GROUP BY 1 HAVING count(*) > 1
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #3b 同一订单存在多张销售出库单：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #3 出库单金额/唯一性：0 行';

  -- 4a) 退货入库单按「退货单 + SKU」逐行核对回补流水：
  --     仅 qty_restock > 0 的 SKU 才应有回补流水（全破损 SKU 允许 0 条）。
  SELECT count(*) INTO v_rows FROM (
    SELECT s.id, s.status, s.sku_id, s.moves, s.qty_restock
      FROM (
        SELECT r.id, r.status, oi.sku_id,
               COALESCE(SUM(ri.qty_restock), 0) AS qty_restock,
               (SELECT count(*) FROM stock_movements m
                 WHERE m.ref_type = 'return_inbound' AND m.ref_id = r.id
                   AND m.sku_id = oi.sku_id) AS moves
          FROM return_inbounds r
          JOIN return_inbound_items ri ON ri.inbound_id = r.id
          JOIN order_items oi ON oi.id = ri.order_item_id
         GROUP BY r.id, r.status, oi.sku_id
      ) s
     WHERE (s.status <> 'accepted' AND s.moves > 0)
        OR (s.status = 'accepted' AND s.qty_restock > 0 AND s.moves <> 1)
        OR (s.status = 'accepted' AND s.qty_restock = 0 AND s.moves > 0)
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #4a 退货入库单逐 SKU 回补流水不一致：% 行', v_rows;
  END IF;

  -- 4b) 已验收退货单的回补流水总数 = 该单 qty_restock > 0 的去重 SKU 数
  SELECT count(*) INTO v_rows FROM (
    SELECT r.id,
           (SELECT count(DISTINCT oi.sku_id)
              FROM return_inbound_items ri
              JOIN order_items oi ON oi.id = ri.order_item_id
             WHERE ri.inbound_id = r.id AND ri.qty_restock > 0) AS sku_count,
           (SELECT count(*) FROM stock_movements m
             WHERE m.ref_type = 'return_inbound' AND m.ref_id = r.id) AS moves
      FROM return_inbounds r
     WHERE r.status = 'accepted'
  ) s
  WHERE s.moves <> s.sku_count;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #4b 已验收退货单回补流水数不等于回补 SKU 数：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #4 退货入库单逐 SKU 回补：0 行';

  -- 5) 配送费 = Σ(实收 × 单位配送费快照)，且只对已签收任务
  --    口径：order_items.delivery_fee_cent 为单位费（D-M3-07）；行合计 = 单位 × 数量
  SELECT count(*) INTO v_rows FROM (
    SELECT t.task_no, t.delivery_fee_cent,
           COALESCE(SUM(si.qty_received * oi.delivery_fee_cent),0) AS calc
      FROM delivery_tasks t
      JOIN sign_records s ON s.task_id = t.id
      JOIN sign_items si  ON si.sign_id = s.id
      JOIN order_items oi ON oi.id = si.order_item_id
     GROUP BY 1,2
    HAVING t.delivery_fee_cent <> COALESCE(SUM(si.qty_received * oi.delivery_fee_cent),0)
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #5 配送费与签收明细不一致：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #5 配送费 = Σ(实收 × 单位费快照)：0 行';

  -- 6) 代收：确认额不超过应收；订单已收 = 签收实收
  SELECT count(*) INTO v_rows FROM cash_collections
   WHERE confirmed_cent > receivable_cent;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #6a 代收确认额超过应收：% 行', v_rows;
  END IF;
  SELECT count(*) INTO v_rows FROM (
    SELECT t.task_no, t.collected_cent, c.receivable_cent
      FROM delivery_tasks t LEFT JOIN cash_collections c ON c.task_id=t.id
     WHERE t.status='completed' AND t.collected_cent <> COALESCE(c.receivable_cent,0)
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #6b 订单已收与代收应收不一致：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #6 代收确认额/已收口径：0 行';

  -- 7) 一个送货单仅一个 active 版本；一个任务仅一条 pending 转单
  SELECT count(*) INTO v_rows FROM (
    SELECT note_id FROM delivery_note_versions WHERE status='active'
     GROUP BY 1 HAVING count(*)>1
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #7a 存在多个 active 版本：% 行', v_rows;
  END IF;
  SELECT count(*) INTO v_rows FROM (
    SELECT task_id FROM transfer_requests WHERE status='pending'
     GROUP BY 1 HAVING count(*)>1
  ) t;
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #7b 存在多条 pending 转单：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #7 active 版本/pending 转单唯一：0 行';

  -- 8) 三轴不回写：已完成订单 signed 之后不得再有状态日志，且不得出现
  --    receipt / collection 类事件（真实事件写 audit_logs，用例另有日志条数断言）。
  SELECT count(*) INTO v_rows FROM orders o
    JOIN order_status_logs l ON l.order_id=o.id
   WHERE o.status='completed'
     AND (
       (EXISTS (
          SELECT 1 FROM order_status_logs s
           WHERE s.order_id=o.id AND s.event='signed'
        )
        AND l.created_at > (
          SELECT max(s.created_at) FROM order_status_logs s
           WHERE s.order_id=o.id AND s.event='signed'
        )
        AND l.event <> 'signed')
       OR l.event LIKE '%receipt%'
       OR l.event LIKE '%collection%'
     );
  IF v_rows > 0 THEN
    RAISE EXCEPTION 'M3 §5.9 #8 signed 后仍有状态日志或出现回单/交款事件：% 行', v_rows;
  END IF;
  RAISE NOTICE '§5.9 #8 三轴不回写订单状态日志：0 行';

  RAISE NOTICE '§5.9 全库账实核对通过（全部 0 行）';
END
$m3_reconcile$;
