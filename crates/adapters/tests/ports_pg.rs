//! 端口 → PostgreSQL 实现的端到端验证。
//!
//! 需要真实数据库，因此由环境变量 `B2B_TEST_DATABASE_URL` 显式开启：
//! 未设置时直接跳过（CI 的纯 Rust 任务不会失败），设置后必须真跑通。
//!
//! 本地示例：
//! `B2B_TEST_DATABASE_URL=postgres://b2b_dev@127.0.0.1:5432/b2b_m0 cargo test -p b2b-adapters --test ports_pg`

use b2b_adapters::pg::{PgAdapter, downcast_tx};
use b2b_adapters::repositories::{PgDocumentSequence, PgOrders};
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
