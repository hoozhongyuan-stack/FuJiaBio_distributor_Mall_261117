//! M3 §5.9 八条账实核对共享助手（按仓库 + 订单前缀隔离，供各 M3-15 套件收尾调用）。
//!
//! 口径修订（评审 N1/N2）：
//! - #4 退货入库按「退货单 + SKU」逐行核对：仅 qty_restock > 0 的 SKU 应有回补流水
//!   （未验收 0 条、已验收恰好 1 条；全破损 qty_restock=0 允许 0 条），
//!   且已验收单回补流水总数 = 该单 qty_restock > 0 的去重 SKU 数；
//! - #8 使用更宽不变量：已完成订单在 `signed` 之后不得再有任何 `order_status_logs`，
//!   且订单状态日志不得出现 receipt / collection 类事件（真实事件在 `audit_logs`，
//!   回单/交款前后日志条数不变由用例断言兜底）。

use sqlx::PgPool;

pub async fn assert_reconciliation_clean(
    pool: &PgPool,
    warehouse_id: i64,
    order_like: &str,
    label: &str,
) {
    // 1) 库存余额与流水恒等（数量、锁定、金额三项）。
    let q1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT b.warehouse_id, b.sku_id, b.on_hand, b.reserved, b.cost_value,
                  COALESCE(SUM(m.qty_delta), 0)      AS qty_sum,
                  COALESCE(SUM(m.reserved_delta), 0) AS reserved_sum,
                  COALESCE(SUM(m.amount_delta), 0)   AS amount_sum
             FROM stock_balances b
             LEFT JOIN stock_movements m
                    ON m.warehouse_id = b.warehouse_id AND m.sku_id = b.sku_id
            WHERE b.warehouse_id = $1
            GROUP BY 1,2,3,4,5
           HAVING b.on_hand <> COALESCE(SUM(m.qty_delta), 0)
               OR b.reserved <> COALESCE(SUM(m.reserved_delta), 0)
               OR b.cost_value <> COALESCE(SUM(m.amount_delta), 0)
         ) t",
    )
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("核对 1");
    println!("§5.9 [{label}] #1 库存余额 vs 流水：{q1} 行");
    assert_eq!(q1, 0, "§5.9 [{label}] #1 失败：库存余额与流水不恒等");

    // 2) 锁定与活动预留一致。
    let q2: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT b.warehouse_id, b.sku_id, b.reserved,
                  COALESCE(SUM(r.qty), 0) AS active_sum
             FROM stock_balances b
             LEFT JOIN reservations r
                    ON r.warehouse_id = b.warehouse_id AND r.sku_id = b.sku_id
                   AND r.status = 'active'
            WHERE b.warehouse_id = $1
            GROUP BY 1,2,3
           HAVING b.reserved <> COALESCE(SUM(r.qty), 0)
         ) t",
    )
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("核对 2");
    println!("§5.9 [{label}] #2 锁定 vs 活动预留：{q2} 行");
    assert_eq!(q2, 0, "§5.9 [{label}] #2 失败：锁定余额与活动预留不一致");

    // 3) 出库单金额 = 明细合计；每单仅一张销售出库单。
    let q3a: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT o.outbound_no, o.total_cost, COALESCE(SUM(i.amount), 0) AS item_sum
             FROM outbounds o
             LEFT JOIN outbound_items i ON i.outbound_id = o.id
            WHERE o.warehouse_id = $1
            GROUP BY 1,2
           HAVING o.total_cost <> COALESCE(SUM(i.amount), 0)
         ) t",
    )
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("核对 3a");
    println!("§5.9 [{label}] #3a 出库单金额 vs 明细：{q3a} 行");
    assert_eq!(q3a, 0, "§5.9 [{label}] #3a 失败：出库单金额与明细不符");

    let q3b: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT ob.order_id, count(*)
             FROM outbounds ob
             JOIN orders o ON o.id = ob.order_id
            WHERE ob.kind = 'sale' AND o.order_no LIKE $1
            GROUP BY 1
           HAVING count(*) > 1
         ) t",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 3b");
    println!("§5.9 [{label}] #3b 每单仅一张销售出库单：{q3b} 行");
    assert_eq!(
        q3b, 0,
        "§5.9 [{label}] #3b 失败：同一订单存在多张销售出库单"
    );

    // 4a) 退货入库单按「退货单 + SKU」逐行核对回补流水：
    //     仅 qty_restock > 0 的 SKU 才应有回补流水（全破损 SKU 允许 0 条）。
    let q4a: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT s.id, s.status, s.sku_id, s.moves, s.qty_restock
             FROM (
               SELECT r.id, r.status, oi.sku_id,
                      COALESCE(SUM(ri.qty_restock), 0) AS qty_restock,
                      (SELECT count(*) FROM stock_movements m
                        WHERE m.ref_type = 'return_inbound' AND m.ref_id = r.id
                          AND m.sku_id = oi.sku_id) AS moves
                 FROM return_inbounds r
                 JOIN orders o ON o.id = r.order_id
                 JOIN return_inbound_items ri ON ri.inbound_id = r.id
                 JOIN order_items oi ON oi.id = ri.order_item_id
                WHERE o.order_no LIKE $1
                GROUP BY r.id, r.status, oi.sku_id
             ) s
            WHERE (s.status <> 'accepted' AND s.moves > 0)
               OR (s.status = 'accepted' AND s.qty_restock > 0 AND s.moves <> 1)
               OR (s.status = 'accepted' AND s.qty_restock = 0 AND s.moves > 0)
         ) t",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 4a");
    println!("§5.9 [{label}] #4a 退货入库单逐 SKU 回补流水：{q4a} 行");
    assert_eq!(
        q4a, 0,
        "§5.9 [{label}] #4a 失败：退货入库单逐 SKU 回补流水不一致"
    );

    // 4b) 已验收退货单的回补流水总数 = 该单 qty_restock > 0 的去重 SKU 数。
    let q4b: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT r.id,
                  (SELECT count(DISTINCT oi.sku_id)
                     FROM return_inbound_items ri
                     JOIN order_items oi ON oi.id = ri.order_item_id
                    WHERE ri.inbound_id = r.id AND ri.qty_restock > 0) AS sku_count,
                  (SELECT count(*) FROM stock_movements m
                    WHERE m.ref_type = 'return_inbound' AND m.ref_id = r.id) AS moves
             FROM return_inbounds r
             JOIN orders o ON o.id = r.order_id
            WHERE o.order_no LIKE $1 AND r.status = 'accepted'
         ) s
         WHERE s.moves <> s.sku_count",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 4b");
    println!("§5.9 [{label}] #4b 已验收退货单流水数 = 回补 SKU 数：{q4b} 行");
    assert_eq!(
        q4b, 0,
        "§5.9 [{label}] #4b 失败：已验收退货单回补流水数不等于回补 SKU 数"
    );

    // 5) 配送费 = Σ(实收 × 单位配送费快照)，且只对已签收任务。
    let q5: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT t.task_no, t.delivery_fee_cent,
                  COALESCE(SUM(si.qty_received * oi.delivery_fee_cent), 0) AS calc
             FROM delivery_tasks t
             JOIN orders o ON o.id = t.order_id
             JOIN sign_records s ON s.task_id = t.id
             JOIN sign_items si  ON si.sign_id = s.id
             JOIN order_items oi ON oi.id = si.order_item_id
            WHERE o.order_no LIKE $1
            GROUP BY 1,2
           HAVING t.delivery_fee_cent <> COALESCE(SUM(si.qty_received * oi.delivery_fee_cent), 0)
         ) t",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 5");
    println!("§5.9 [{label}] #5 配送费 = Σ(实收 × 单位费快照)：{q5} 行");
    assert_eq!(q5, 0, "§5.9 [{label}] #5 失败：配送费与签收明细不一致");

    // 6) 代收：确认额不超过应收；订单已收 = 代收应收。
    let q6a: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_collections c
           JOIN delivery_tasks t ON t.id = c.task_id
           JOIN orders o ON o.id = t.order_id
          WHERE o.order_no LIKE $1 AND c.confirmed_cent > c.receivable_cent",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 6a");
    println!("§5.9 [{label}] #6a 代收确认额不超过应收：{q6a} 行");
    assert_eq!(q6a, 0, "§5.9 [{label}] #6a 失败：代收确认额超过应收");

    let q6b: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delivery_tasks t
           JOIN orders o ON o.id = t.order_id
           LEFT JOIN cash_collections c ON c.task_id = t.id
          WHERE o.order_no LIKE $1 AND t.status = 'completed'
            AND t.collected_cent <> COALESCE(c.receivable_cent, 0)",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 6b");
    println!("§5.9 [{label}] #6b 订单已收 = 代收应收：{q6b} 行");
    assert_eq!(q6b, 0, "§5.9 [{label}] #6b 失败：订单已收与代收应收不一致");

    // 7) 一个送货单仅一个 active 版本；一个任务仅一条 pending 转单。
    let q7a: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT n.id
             FROM delivery_note_versions v
             JOIN delivery_notes n ON n.id = v.note_id
             JOIN orders o ON o.id = n.order_id
            WHERE o.order_no LIKE $1 AND v.status = 'active'
            GROUP BY 1
           HAVING count(*) > 1
         ) t",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 7a");
    println!("§5.9 [{label}] #7a 一个送货单仅一个 active 版本：{q7a} 行");
    assert_eq!(q7a, 0, "§5.9 [{label}] #7a 失败：存在多个 active 版本");

    let q7b: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT r.task_id
             FROM transfer_requests r
             JOIN delivery_tasks t ON t.id = r.task_id
             JOIN orders o ON o.id = t.order_id
            WHERE o.order_no LIKE $1 AND r.status = 'pending'
            GROUP BY 1
           HAVING count(*) > 1
         ) t",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 7b");
    println!("§5.9 [{label}] #7b 一个任务仅一条 pending 转单：{q7b} 行");
    assert_eq!(q7b, 0, "§5.9 [{label}] #7b 失败：存在多条 pending 转单");

    // 8) 三轴不回写：已完成订单 signed 之后不得再有状态日志，且不得出现
    //    receipt / collection 类事件（真实事件写 audit_logs，用例另有日志条数断言）。
    let q8: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orders o
           JOIN order_status_logs l ON l.order_id = o.id
          WHERE o.status = 'completed'
            AND o.order_no LIKE $1
            AND (
              (EXISTS (
                 SELECT 1 FROM order_status_logs s
                  WHERE s.order_id = o.id AND s.event = 'signed'
               )
               AND l.created_at > (
                 SELECT max(s.created_at) FROM order_status_logs s
                  WHERE s.order_id = o.id AND s.event = 'signed'
               )
               AND l.event <> 'signed')
              OR l.event LIKE '%receipt%'
              OR l.event LIKE '%collection%'
            )",
    )
    .bind(order_like)
    .fetch_one(pool)
    .await
    .expect("核对 8");
    println!("§5.9 [{label}] #8 三轴不回写订单状态日志：{q8} 行");
    assert_eq!(
        q8, 0,
        "§5.9 [{label}] #8 失败：signed 后仍有状态日志或出现回单/交款事件"
    );
}
