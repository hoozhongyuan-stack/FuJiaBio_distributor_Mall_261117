//! outbox 端口的行为验证（N5）：去重、退避、租约过期重认领、attempts 上限、租约归属校验。
//!
//! 需要真实数据库，`B2B_TEST_DATABASE_URL` 未设置时跳过。
//! 事件用 `test.outbox.` 前缀的 dedupe_key 隔离，跑完清理。

use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::PgOutbox;
use b2b_core::ports::UnitOfWork;
use b2b_modules::{NewOutboxEvent, OutboxRepository};
use serde_json::json;
use sqlx::PgPool;

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

async fn insert_pending(pool: &PgPool, dedupe: &str, attempts: i32) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO outbox_events (event_type, aggregate_type, aggregate_id, payload, dedupe_key, attempts)
         VALUES ('test.event', 'test', 1, '{}'::jsonb, $1, $2) RETURNING id",
    )
    .bind(dedupe)
    .bind(attempts)
    .fetch_one(pool)
    .await
    .expect("插入测试事件")
}

#[tokio::test]
async fn outbox_dedupe_backoff_lease_and_attempt_cap() {
    let Some(url) = database_url() else {
        return;
    };

    let adapter = PgAdapter::connect(&url, 2).await.expect("连接测试库");
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let uow = adapter.unit_of_work();
    let repo = PgOutbox;

    sqlx::query("DELETE FROM outbox_events WHERE dedupe_key LIKE 'test.outbox.%'")
        .execute(&pool)
        .await
        .expect("清理旧测试事件");

    // ---------- 1) 重复 enqueue 只落一行 ----------
    let mut tx = uow.begin().await.expect("开启事务");
    let first = repo
        .enqueue(
            &mut *tx,
            NewOutboxEvent {
                event_type: "test.event",
                aggregate_type: "test",
                aggregate_id: 1,
                payload: json!({"n": 1}),
                dedupe_key: Some("test.outbox.dedupe"),
            },
        )
        .await
        .expect("首次入队");
    tx.commit().await.expect("提交");
    assert!(first.is_some(), "首次入队必须返回事件 id");

    let mut tx = uow.begin().await.expect("开启事务");
    let second = repo
        .enqueue(
            &mut *tx,
            NewOutboxEvent {
                event_type: "test.event",
                aggregate_type: "test",
                aggregate_id: 1,
                payload: json!({"n": 2}),
                dedupe_key: Some("test.outbox.dedupe"),
            },
        )
        .await
        .expect("重复入队");
    tx.commit().await.expect("提交");
    assert!(second.is_none(), "同 dedupe_key 重复入队必须返回 None");

    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE dedupe_key = 'test.outbox.dedupe'",
    )
    .fetch_one(&pool)
    .await
    .expect("统计行数");
    assert_eq!(rows, 1, "重复入队只能落一行");

    // ---------- 2) 失败退避：status=pending 且 available_at 往后推 ----------
    let backoff_id = insert_pending(&pool, "test.outbox.backoff", 0).await;
    let mut tx = uow.begin().await.expect("开启事务");
    let claimed = repo
        .claim_batch(&mut *tx, "owner-a", 100, 30)
        .await
        .expect("认领");
    tx.commit().await.expect("提交认领");
    let backoff_event = claimed
        .iter()
        .find(|event| event.id.get() == backoff_id)
        .expect("必须认领到退避事件");
    assert_eq!(backoff_event.attempts, 1, "认领时 attempts 自增");

    let mut tx = uow.begin().await.expect("开启事务");
    repo.mark_failed(
        &mut *tx,
        "owner-a",
        backoff_event.id,
        backoff_event.attempts,
    )
    .await
    .expect("标记失败");
    tx.commit().await.expect("提交");
    let (status, attempts, delay_secs): (String, i32, f64) = sqlx::query_as(
        "SELECT status, attempts,
                extract(epoch FROM (available_at - now()))::float8
           FROM outbox_events WHERE id = $1",
    )
    .bind(backoff_id)
    .fetch_one(&pool)
    .await
    .expect("读退避结果");
    assert_eq!(status, "pending");
    assert_eq!(attempts, 1);
    assert!(delay_secs > 4.0, "退避至少 5s×2^1=10s，实际 {delay_secs}s");

    // ---------- 3) 租约过期可被另一个消费者重认领；旧租约不能再回写 ----------
    let lease_id = insert_pending(&pool, "test.outbox.lease", 0).await;
    let mut tx = uow.begin().await.expect("开启事务");
    let first_claim = repo
        .claim_batch(&mut *tx, "owner-a", 100, -5)
        .await
        .expect("负租约认领");
    tx.commit().await.expect("提交");
    assert!(first_claim.iter().any(|event| event.id.get() == lease_id));
    assert_eq!(
        first_claim
            .iter()
            .find(|event| event.id.get() == lease_id)
            .unwrap()
            .attempts,
        1
    );

    let mut tx = uow.begin().await.expect("开启事务");
    let second_claim = repo
        .claim_batch(&mut *tx, "owner-b", 100, 30)
        .await
        .expect("重认领");
    tx.commit().await.expect("提交");
    let stolen = second_claim
        .iter()
        .find(|event| event.id.get() == lease_id)
        .expect("租约过期必须可被重认领");
    assert_eq!(stolen.attempts, 2, "重认领 attempts 继续自增");

    // 旧 owner 已失去租约：mark_done / mark_failed 都必须失败。
    let mut tx = uow.begin().await.expect("开启事务");
    let stale_done = repo
        .mark_done(&mut *tx, "owner-a", stolen.id, stolen.attempts - 1)
        .await;
    assert!(stale_done.is_err(), "旧租约不得标记完成");
    let stale_failed = repo
        .mark_failed(&mut *tx, "owner-a", stolen.id, stolen.attempts - 1)
        .await;
    assert!(stale_failed.is_err(), "旧租约不得标记失败");
    tx.rollback().await.expect("回滚");

    let mut tx = uow.begin().await.expect("开启事务");
    repo.mark_done(&mut *tx, "owner-b", stolen.id, stolen.attempts)
        .await
        .expect("现租约标记完成");
    tx.commit().await.expect("提交");
    let done: (String, Option<String>) =
        sqlx::query_as("SELECT status, lease_owner FROM outbox_events WHERE id = $1")
            .bind(lease_id)
            .fetch_one(&pool)
            .await
            .expect("读完成状态");
    assert_eq!(done.0, "done");
    assert!(done.1.is_none(), "完成后必须清空租约");

    // ---------- 4) 同一 owner 跨租约回写被令牌拦下（防原持有者越期回写） ----------
    let token_id = insert_pending(&pool, "test.outbox.token", 0).await;
    let mut tx = uow.begin().await.expect("开启事务");
    let first_claim = repo
        .claim_batch(&mut *tx, "owner-same", 100, -5)
        .await
        .expect("负租约认领");
    tx.commit().await.expect("提交");
    let first_claim_event = first_claim
        .iter()
        .find(|event| event.id.get() == token_id)
        .expect("必须认领到令牌事件");
    let token_event = first_claim_event.id;
    let first_token = first_claim_event.attempts;

    // 租约过期后**同一个 owner** 重认领：attempts 自增，旧令牌作废。
    let mut tx = uow.begin().await.expect("开启事务");
    let second_claim = repo
        .claim_batch(&mut *tx, "owner-same", 100, 30)
        .await
        .expect("重认领");
    tx.commit().await.expect("提交");
    let second_token = second_claim
        .iter()
        .find(|event| event.id.get() == token_id)
        .expect("同一 owner 也必须能重认领过期租约")
        .attempts;
    assert!(
        second_token > first_token,
        "重认领必须换新令牌：{first_token} -> {second_token}"
    );

    let mut tx = uow.begin().await.expect("开启事务");
    assert!(
        repo.mark_done(&mut *tx, "owner-same", token_event, first_token)
            .await
            .is_err(),
        "旧令牌不得回写完成（owner 相同也不行）"
    );
    assert!(
        repo.mark_failed(&mut *tx, "owner-same", token_event, first_token)
            .await
            .is_err(),
        "旧令牌不得回写失败（owner 相同也不行）"
    );
    repo.mark_done(&mut *tx, "owner-same", token_event, second_token)
        .await
        .expect("新令牌可正常回写");
    tx.commit().await.expect("提交");
    let token_done: String = sqlx::query_scalar("SELECT status FROM outbox_events WHERE id = $1")
        .bind(token_id)
        .fetch_one(&pool)
        .await
        .expect("读令牌事件状态");
    assert_eq!(token_done, "done");

    // ---------- 5) attempts 到 5 置 failed，不再重试 ----------
    let failed_id = insert_pending(&pool, "test.outbox.failed", 4).await;
    let mut tx = uow.begin().await.expect("开启事务");
    let claimed = repo
        .claim_batch(&mut *tx, "owner-c", 100, 30)
        .await
        .expect("认领");
    tx.commit().await.expect("提交");
    let fifth = claimed
        .iter()
        .find(|event| event.id.get() == failed_id)
        .expect("必须认领到第 5 次事件");
    assert_eq!(fifth.attempts, 5);

    let mut tx = uow.begin().await.expect("开启事务");
    repo.mark_failed(&mut *tx, "owner-c", fifth.id, fifth.attempts)
        .await
        .expect("标记失败");
    tx.commit().await.expect("提交");
    let status: String = sqlx::query_scalar("SELECT status FROM outbox_events WHERE id = $1")
        .bind(failed_id)
        .fetch_one(&pool)
        .await
        .expect("读状态");
    assert_eq!(status, "failed", "attempts=5 后必须置 failed");

    sqlx::query("DELETE FROM outbox_events WHERE dedupe_key LIKE 'test.outbox.%'")
        .execute(&pool)
        .await
        .expect("清理测试事件");
}
