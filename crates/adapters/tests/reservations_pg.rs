//! 预留写路径的真库验证（评审阻断项：M2-04 零测试覆盖）。
//!
//! 覆盖：
//! 1. 并发 `reserve` 同一 sku：成功数不超过可用量，`on_hand - reserved >= 0` 恒成立；
//! 2. 整单锁定失败：422 且 `details` 覆盖**每一行**缺口，回滚后成功行不留预留；
//! 3. `release` 写 `status='released'` + 一条 `reserved_delta=-qty` 流水；
//!    余额被改小（账实不符）时 release 必须 500，不静默放过。
//!
//! 需要真实数据库，`B2B_TEST_DATABASE_URL` 未设置时整条跳过。

mod common;

use std::sync::Arc;

use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::PgReservations;
use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, OrderId, Quantity, SkuId, WarehouseId};
use b2b_modules::{ReservationLine, ReservationRepository};
use sqlx::PgPool;

fn line(sku_id: i64, qty: i64) -> ReservationLine {
    ReservationLine {
        sku_id: SkuId::new(sku_id),
        qty: Quantity::new(qty),
    }
}

/// 1) 20 个并发事务抢 10 件库存：恰好 10 单成功，余额与预留不越界。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_reserve_never_oversells() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = Arc::new(PgAdapter::connect(&url, 24).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let seeds = common::seed_base(&pool).await;
    let sku_id = common::seed_sku(&pool, seeds.category_id, &seeds.tag, "A").await;
    common::seed_balance(&pool, seeds.warehouse_id, sku_id, 10).await;
    let orders = common::seed_orders(
        &pool,
        seeds.customer_id,
        seeds.user_id,
        seeds.warehouse_id,
        &seeds.tag,
        "RSA",
        20,
    )
    .await;
    assert_eq!(orders.len(), 20, "并发用例先要 20 张订单承载预留外键");

    let mut handles = Vec::with_capacity(orders.len());
    for order_id in &orders {
        let adapter = Arc::clone(&adapter);
        let order_id = *order_id;
        let warehouse_id = seeds.warehouse_id;
        handles.push(tokio::spawn(async move {
            let uow = adapter.unit_of_work();
            let repo = PgReservations;
            let mut tx = uow.begin().await.map_err(|err| err.http_status())?;
            let lines = [line(sku_id, 1)];
            match repo
                .reserve(
                    &mut *tx,
                    OrderId::new(order_id),
                    WarehouseId::new(warehouse_id),
                    &lines,
                )
                .await
            {
                Ok(()) => tx.commit().await.map_err(|err| err.http_status()),
                Err(err) => {
                    let status = err.http_status();
                    let _ = tx.rollback().await;
                    Err(status)
                }
            }
        }));
    }

    let mut succeeded = 0_usize;
    let mut insufficient = 0_usize;
    for handle in handles {
        match handle.await.expect("并发任务不得 panic") {
            Ok(()) => succeeded += 1,
            Err(status) => {
                assert_eq!(status, 422, "并发失败只允许库存不足（422）");
                insufficient += 1;
            }
        }
    }

    assert_eq!(
        succeeded, 10,
        "可用 10 件时只能成功 10 单，实际 {succeeded}"
    );
    assert_eq!(insufficient, 20 - 10, "其余单必须明确失败，不得静默降量");

    let (on_hand, reserved): (i64, i64) = sqlx::query_as(
        "SELECT on_hand, reserved FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(seeds.warehouse_id)
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("读余额");
    assert_eq!((on_hand, reserved), (10, 10), "预留必须等于成功单数");
    assert!(on_hand - reserved >= 0, "on_hand - reserved 不得为负");

    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations
          WHERE warehouse_id = $1 AND sku_id = $2 AND status = 'active'",
    )
    .bind(seeds.warehouse_id)
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("读预留行");
    assert_eq!(active, 10, "active 预留行数必须等于成功单数");

    let (movements, delta): (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(SUM(reserved_delta), 0)::bigint
           FROM stock_movements
          WHERE warehouse_id = $1 AND sku_id = $2 AND kind = 'reserve'",
    )
    .bind(seeds.warehouse_id)
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("读预留流水");
    assert_eq!(movements, 10, "每笔成功预留必须各记一条 reserve 流水");
    assert_eq!(
        delta, 10,
        "reserve 流水 reserved_delta 合计必须等于锁定总量"
    );

    let negative: i64 =
        sqlx::query_scalar("SELECT count(*) FROM stock_balances WHERE on_hand - reserved < 0")
            .fetch_one(&pool)
            .await
            .expect("全库自查");
    assert_eq!(negative, 0, "任何余额行都不得出现负可用（超卖）");

    pool.close().await;
}

/// 2) 整单锁定：缺口逐行返回；回滚后成功行不留预留、不留流水。
#[tokio::test]
async fn insufficient_lists_every_line_gap_and_rollback_restores_reserved() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let uow = adapter.unit_of_work();
    let repo = PgReservations;

    let seeds = common::seed_base(&pool).await;
    let enough = common::seed_sku(&pool, seeds.category_id, &seeds.tag, "B").await;
    let short = common::seed_sku(&pool, seeds.category_id, &seeds.tag, "C").await;
    let missing = common::seed_sku(&pool, seeds.category_id, &seeds.tag, "D").await;
    common::seed_balance(&pool, seeds.warehouse_id, enough, 5).await;
    common::seed_balance(&pool, seeds.warehouse_id, short, 2).await;
    // missing 故意不建余额行：可用按 0 计，缺口等于整行数量。
    let orders = common::seed_orders(
        &pool,
        seeds.customer_id,
        seeds.user_id,
        seeds.warehouse_id,
        &seeds.tag,
        "RSB",
        1,
    )
    .await;
    let order_id = OrderId::new(orders[0]);

    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .reserve(
            &mut *tx,
            order_id,
            WarehouseId::new(seeds.warehouse_id),
            &[line(enough, 3), line(short, 5), line(missing, 4)],
        )
        .await
        .expect_err("短缺行必须让整单失败");
    assert_eq!(err.http_status(), 422, "库存不足是 422");
    match &err {
        AppError::StockInsufficient(details) => {
            assert_eq!(details.len(), 2, "两行不足就要两条缺口：{details:?}");
            assert!(
                details.iter().all(|detail| detail.field == "sku_id"),
                "缺口字段必须是 sku_id：{details:?}"
            );
            let reasons = details
                .iter()
                .map(|detail| detail.reason.as_str())
                .collect::<Vec<_>>();
            assert!(
                reasons.iter().any(|reason| reason.contains("缺 3")),
                "有余额但不够的行要报缺 3：{reasons:?}"
            );
            assert!(
                reasons.iter().any(|reason| reason.contains("缺 4")),
                "无余额行的缺口按整行数量报缺 4：{reasons:?}"
            );
        }
        other => panic!("必须是 StockInsufficient，实际 {other:?}"),
    }
    tx.rollback().await.expect("回滚整单");

    // 回滚后：成功行（enough，已 UPDATE + 插预留 + 插流水）必须一并消失。
    for (label, sku_id, expected_on_hand) in [("足够行", enough, 5_i64), ("不足行", short, 2)]
    {
        let (on_hand, reserved): (i64, i64) = sqlx::query_as(
            "SELECT on_hand, reserved FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(seeds.warehouse_id)
        .bind(sku_id)
        .fetch_one(&pool)
        .await
        .expect("读余额");
        assert_eq!(on_hand, expected_on_hand, "{label} 的 on_hand 不得变化");
        assert_eq!(reserved, 0, "{label} 回滚后 reserved 必须复原");
    }

    // 无余额行的那一行本就没有余额，回滚后同样不得凭空出现。
    let missing_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(seeds.warehouse_id)
    .bind(missing)
    .fetch_one(&pool)
    .await
    .expect("读无余额行");
    assert_eq!(missing_rows, 0, "无余额行不得因失败锁定而被建出来");

    let reservations: i64 =
        sqlx::query_scalar("SELECT count(*) FROM reservations WHERE order_id = $1")
            .bind(order_id.get())
            .fetch_one(&pool)
            .await
            .expect("读预留行");
    assert_eq!(reservations, 0, "回滚后不得留下任何预留行");

    let movements: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stock_movements
          WHERE ref_type = 'order' AND ref_id = $1 AND kind IN ('reserve', 'release')",
    )
    .bind(order_id.get())
    .fetch_one(&pool)
    .await
    .expect("读流水");
    assert_eq!(movements, 0, "回滚后不得留下预留/释放流水");

    pool.close().await;
}

/// 3) 释放：状态与反向流水正确；余额被改小时必须报 500。
#[tokio::test]
async fn release_marks_released_writes_backflow_and_detects_drift() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let uow = adapter.unit_of_work();
    let repo = PgReservations;

    let seeds = common::seed_base(&pool).await;
    let sku_id = common::seed_sku(&pool, seeds.category_id, &seeds.tag, "E").await;
    common::seed_balance(&pool, seeds.warehouse_id, sku_id, 10).await;
    let orders = common::seed_orders(
        &pool,
        seeds.customer_id,
        seeds.user_id,
        seeds.warehouse_id,
        &seeds.tag,
        "RSC",
        2,
    )
    .await;
    let warehouse_id = WarehouseId::new(seeds.warehouse_id);

    // ---------- 正常释放 ----------
    let first = OrderId::new(orders[0]);
    let mut tx = uow.begin().await.expect("开启事务");
    repo.reserve(&mut *tx, first, warehouse_id, &[line(sku_id, 4)])
        .await
        .expect("锁定 4 件");
    tx.commit().await.expect("提交预留");

    let mut tx = uow.begin().await.expect("开启事务");
    repo.release(&mut *tx, first).await.expect("释放预留");
    tx.commit().await.expect("提交释放");

    let (status, closed_at_set): (String, bool) = sqlx::query_as(
        "SELECT status, closed_at IS NOT NULL FROM reservations WHERE order_id = $1",
    )
    .bind(first.get())
    .fetch_one(&pool)
    .await
    .expect("读预留状态");
    assert_eq!(status, "released", "释放必须把状态置为 released");
    assert!(closed_at_set, "释放必须写 closed_at");

    let (movements, delta): (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(SUM(reserved_delta), 0)::bigint
           FROM stock_movements
          WHERE ref_type = 'order' AND ref_id = $1 AND kind = 'release'",
    )
    .bind(first.get())
    .fetch_one(&pool)
    .await
    .expect("读释放流水");
    assert_eq!(movements, 1, "一次释放只写一条 release 流水");
    assert_eq!(delta, -4, "release 流水 reserved_delta 必须是 -qty");

    let reserved: i64 = sqlx::query_scalar(
        "SELECT reserved FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(seeds.warehouse_id)
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("读余额");
    assert_eq!(reserved, 0, "释放后 reserved 必须归零");

    // ---------- 账实不符：先锁定，再把 reserved 手工改小 ----------
    let second = OrderId::new(orders[1]);
    let mut tx = uow.begin().await.expect("开启事务");
    repo.reserve(&mut *tx, second, warehouse_id, &[line(sku_id, 4)])
        .await
        .expect("再次锁定 4 件");
    tx.commit().await.expect("提交预留");

    sqlx::query(
        "UPDATE stock_balances SET reserved = reserved - 4
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(seeds.warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("人为制造账实不符");

    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .release(&mut *tx, second)
        .await
        .expect_err("余额不足时必须显式失败");
    assert_eq!(err.http_status(), 500, "账实不符按内部错误（500）上报");
    tx.rollback().await.expect("回滚");

    let still_active: String =
        sqlx::query_scalar("SELECT status FROM reservations WHERE order_id = $1")
            .bind(second.get())
            .fetch_one(&pool)
            .await
            .expect("读预留状态");
    assert_eq!(
        still_active, "active",
        "失败释放不得把预留置为 released 之外的半成品状态"
    );

    pool.close().await;
}
