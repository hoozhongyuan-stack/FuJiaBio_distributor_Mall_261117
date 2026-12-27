//! 转单申请的并发插入兜底（`ux_transfer_pending` → 23505 → `Ok(None)`）。
//!
//! 用例层会先锁任务行再插申请，正常 HTTP 并发在任务锁上就排队了；
//! 因此「唯一索引兜底」这条分支只能在本层直接验证：
//! 事务 A 写入 pending 不提交，事务 B 的 `INSERT ... WHERE NOT EXISTS`
//! 读不到 A 的未提交行、却在唯一索引上排队，A 提交后必须拿到 23505，
//! 由适配器映射为 `Ok(None)`（用例层据此返回 409），而不是 500。
//!
//! 需要真实数据库，`B2B_TEST_DATABASE_URL` 未设置时整条跳过。

mod common;

use std::sync::Arc;
use std::time::Duration;

use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::PgTransferRequests;
use b2b_core::ports::UnitOfWork;
use b2b_modules::TransferRequestRepository;
use chrono::Utc;
use sqlx::PgPool;

/// 造两个在用配送员（身份 + 档案），返回 `(from_courier_id, to_courier_id)`。
async fn seed_couriers(pool: &PgPool, tag: &str) -> (i64, i64) {
    let mut ids = Vec::with_capacity(2);
    for suffix in ["A", "B"] {
        let user_id: i64 =
            sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
                .bind(format!("adp_tr_{tag}_{suffix}"))
                .bind(format!("1390004{tag:0>4}{suffix}"))
                .fetch_one(pool)
                .await
                .expect("造配送员用户");
        let identity_id: i64 = sqlx::query_scalar(
            "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
        )
        .bind(user_id)
        .bind(format!("ADPC{tag}{suffix}"))
        .fetch_one(pool)
        .await
        .expect("造配送员身份");
        let courier_id: i64 = sqlx::query_scalar(
            "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(identity_id)
        .bind(format!("ADP 配送员{tag}{suffix}"))
        .bind(format!("1390004{tag:0>4}{suffix}"))
        .fetch_one(pool)
        .await
        .expect("造配送员档案");
        ids.push(courier_id);
    }
    (ids[0], ids[1])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_pending_insert_is_mapped_to_none() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let seeds = common::seed_base(&pool).await;
    let order_id = common::seed_orders(
        &pool,
        seeds.customer_id,
        seeds.user_id,
        seeds.warehouse_id,
        &seeds.tag,
        "TRQ",
        1,
    )
    .await[0];
    let (from_courier, to_courier) = seed_couriers(&pool, &seeds.tag).await;
    let task_no = format!("PS2026TR{}", seeds.tag);
    let task_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id)
         VALUES ($1, $2, $3, 'pending_delivery', $4) RETURNING id",
    )
    .bind(&task_no)
    .bind(order_id)
    .bind(seeds.warehouse_id)
    .bind(from_courier)
    .fetch_one(&pool)
    .await
    .expect("造配送任务");

    let repo = PgTransferRequests;
    let uow = adapter.unit_of_work();
    let mut tx_a = uow.begin().await.expect("开事务 A");
    let first = repo
        .create_pending(
            &mut *tx_a,
            task_id,
            &task_no,
            from_courier,
            to_courier,
            "courier",
            "并发 A",
            None,
            Utc::now(),
        )
        .await
        .expect("A 插入");
    assert!(first.is_some(), "首个申请必须写入");

    // 事务 B：`WHERE NOT EXISTS` 看不到 A 的未提交行，只能在唯一索引上等 A 提交。
    let adapter_b = Arc::clone(&adapter);
    let task_no_b = task_no.clone();
    let mut second = tokio::spawn(async move {
        let repo = PgTransferRequests;
        let uow = adapter_b.unit_of_work();
        let mut tx = uow.begin().await.expect("开事务 B");
        let mapped = repo
            .create_pending(
                &mut *tx,
                task_id,
                &task_no_b,
                from_courier,
                to_courier,
                "courier",
                "并发 B",
                None,
                Utc::now(),
            )
            .await
            .expect("23505 必须映射为 Ok(None)，不得冒成 500");
        tx.commit().await.expect("提交事务 B");
        mapped.is_some()
    });

    let early = tokio::time::timeout(Duration::from_millis(300), &mut second).await;
    assert!(
        early.is_err(),
        "第二条 pending 必须阻塞在 ux_transfer_pending 上，实际已返回"
    );
    tx_a.commit().await.expect("提交事务 A");

    let inserted = second.await.expect("并发任务不得 panic");
    assert!(!inserted, "唯一索引冲突必须映射为 Ok(None)（用例层翻 409）");

    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM transfer_requests WHERE task_id = $1 AND status = 'pending'",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("读 pending 数");
    assert_eq!(pending, 1, "同一任务只能留一条 pending");
}
