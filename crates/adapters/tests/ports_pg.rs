//! 端口 → PostgreSQL 实现的端到端验证。
//!
//! 需要真实数据库，因此由环境变量 `B2B_TEST_DATABASE_URL` 显式开启：
//! 未设置时直接跳过（CI 的纯 Rust 任务不会失败），设置后必须真跑通。
//!
//! 本地示例：
//! `B2B_TEST_DATABASE_URL=postgres://b2b_dev@127.0.0.1:5432/b2b_m0 cargo test -p b2b-adapters --test ports_pg`

use b2b_adapters::pg::{PgAdapter, downcast_tx, map_sqlx_error};
use b2b_adapters::repositories::{PgDocumentSequence, PgOrders};
use b2b_core::AppError;
use b2b_core::ports::UnitOfWork;
use b2b_modules::{DocumentSequenceRepository, OrderRepository};
use chrono::NaiveDate;

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

#[tokio::test]
async fn sequence_and_order_id_ports_run_against_postgres() {
    let Some(url) = database_url() else {
        return;
    };

    let adapter = PgAdapter::connect(&url, 2).await.expect("连接测试库");
    let uow = adapter.unit_of_work();
    let business_date = NaiveDate::from_ymd_opt(2026, 12, 17).expect("合法日期");

    let mut tx = uow.begin().await.expect("开启事务");

    // 取号：走迁移里的 next_document_no()，与单据创建同事务。
    let order_no = PgDocumentSequence
        .next_document_no(&mut *tx, "XS", business_date)
        .await
        .expect("取号成功");
    assert_eq!(order_no.prefix(), "XS");
    assert_eq!(order_no.business_date(), Some(business_date));

    // 订单 id 预分配：必须在落单前拿到，且为正数。
    let order_id = PgOrders
        .allocate_order_id(&mut *tx)
        .await
        .expect("分配订单 id");
    assert!(order_id.get() > 0, "订单 id 必须为正：{order_id}");

    tx.commit().await.expect("提交事务");

    // 回滚路径：取号后回滚，flush 掉的流水号不复用，但事务内写入不得留下痕迹。
    let mut tx = uow.begin().await.expect("开启事务");
    let _ = PgDocumentSequence
        .next_document_no(&mut *tx, "TS", business_date)
        .await
        .expect("取号成功");
    tx.rollback().await.expect("回滚事务");
}

#[tokio::test]
async fn funds_transaction_sets_synchronous_commit_on() {
    let Some(url) = database_url() else {
        return;
    };

    let adapter = PgAdapter::connect(&url, 2).await.expect("连接测试库");
    let mut handle = adapter
        .unit_of_work()
        .begin_funds()
        .await
        .expect("开启资金事务");

    {
        let tx = downcast_tx(handle.handle()).expect("还原事务");
        let level: String = sqlx::query_scalar("SHOW synchronous_commit")
            .fetch_one(&mut **tx)
            .await
            .expect("读取 synchronous_commit");
        assert_eq!(
            level, "on",
            "资金事务必须在事务内抬回 synchronous_commit=on"
        );
    }

    handle.rollback().await.expect("回滚事务");
}

#[tokio::test]
async fn global_pool_has_no_lock_or_statement_timeout_and_batch_sets_local_guards() {
    let Some(url) = database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let uow = adapter.unit_of_work();

    // 普通业务事务：全局池不得注入 5s/30s 会话级超时。
    let mut tx = uow.begin().await.expect("开启普通事务");
    {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        for setting in [
            "lock_timeout",
            "statement_timeout",
            "idle_in_transaction_session_timeout",
        ] {
            let value: String = sqlx::query_scalar(&format!("SHOW {setting}"))
                .fetch_one(&mut **sqlx_tx)
                .await
                .expect("读取会话参数");
            assert_eq!(value, "0", "普通业务事务不得设置全局 {setting}");
        }
    }
    tx.commit().await.expect("提交普通事务");

    // 批量短事务：SET LOCAL 生效，且事务结束后不泄漏到后续连接。
    let mut batch = uow.begin_batch().await.expect("开启批量事务");
    {
        let sqlx_tx = downcast_tx(&mut *batch).expect("还原事务");
        let lock: String = sqlx::query_scalar("SHOW lock_timeout")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect("读 lock_timeout");
        let statement: String = sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect("读 statement_timeout");
        let idle: String = sqlx::query_scalar("SHOW idle_in_transaction_session_timeout")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect("读 idle timeout");
        assert_eq!(lock, "5s");
        assert_eq!(statement, "30s");
        assert_eq!(idle, "1min");
    }
    batch.commit().await.expect("提交批量事务");

    let mut after = uow.begin().await.expect("开启后续普通事务");
    {
        let sqlx_tx = downcast_tx(&mut *after).expect("还原事务");
        let lock: String = sqlx::query_scalar("SHOW lock_timeout")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect("读 lock_timeout");
        assert_eq!(lock, "0", "SET LOCAL 不得泄漏到事务外");
    }
    after.rollback().await.expect("回滚");
}

#[tokio::test]
async fn pg_lock_timeout_and_statement_timeout_map_to_controlled_errors() {
    let Some(url) = database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let uow = adapter.unit_of_work();

    // 55P03：真实等锁触发 lock_timeout=5s。
    let mut hold = uow.begin().await.expect("开启持锁事务");
    {
        let sqlx_tx = downcast_tx(&mut *hold).expect("还原事务");
        sqlx::query("SELECT pg_advisory_xact_lock(883377001)")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect("持有 advisory lock");
    }
    let mut batch = uow.begin_batch().await.expect("开启批量事务");
    let lock_err = {
        let sqlx_tx = downcast_tx(&mut *batch).expect("还原事务");
        sqlx::query("SELECT pg_advisory_xact_lock(883377001)")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect_err("批量事务等锁应超时")
    };
    let mapped_lock = map_sqlx_error(lock_err);
    assert!(
        matches!(mapped_lock, AppError::DbLockTimeout),
        "55P03 必须映射为 DbLockTimeout，实际：{mapped_lock:?}"
    );
    assert_eq!(mapped_lock.http_status(), 409);
    assert_eq!(mapped_lock.code(), "DB_LOCK_TIMEOUT");
    assert_eq!(mapped_lock.retry_after_seconds(), Some(1));
    let _ = batch.rollback().await;
    hold.rollback().await.expect("释放 advisory lock");

    // 57014：真实语句超时。
    let mut tx = uow.begin().await.expect("开启普通事务");
    let stmt_err = {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query("SET LOCAL statement_timeout = '100ms'")
            .execute(&mut **sqlx_tx)
            .await
            .expect("设置短语句超时");
        sqlx::query("SELECT pg_sleep(1)")
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect_err("SELECT pg_sleep(1) 应被语句超时取消")
    };
    let mapped_stmt = map_sqlx_error(stmt_err);
    assert!(
        matches!(mapped_stmt, AppError::DbStatementTimeout),
        "57014 必须映射为 DbStatementTimeout，实际：{mapped_stmt:?}"
    );
    assert_eq!(mapped_stmt.http_status(), 503);
    assert_eq!(mapped_stmt.code(), "DB_STATEMENT_TIMEOUT");
    assert_eq!(mapped_stmt.retry_after_seconds(), Some(1));
    let _ = tx.rollback().await;
}
