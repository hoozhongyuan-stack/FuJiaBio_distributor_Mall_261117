//! M2「交易主链」端到端验收入口（需要真实数据库）。
//!
//! 开启方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m2_features -- --nocapture
//! ```
//! 未设置时整条测试跳过（CI 的 sqlx job 会显式注入）。
//!
//! M2-00 只建立入口与 0004 基线证据，业务用例（U05/U06/U09/U23/U27/U33/U41–U70）
//! 随切片 M2-02 起逐条补进本文件；此处先守住「迁移到位的结构事实」，
//! 避免后续切片在错误的结构假设上开工。

use sqlx::PgPool;

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

async fn connect() -> Option<PgPool> {
    let url = database_url()?;
    Some(PgPool::connect(&url).await.expect("连接测试库"))
}

/// 0004 基线：报价版本列、在途支付唯一索引、多券表与通知表。
#[tokio::test]
async fn m2_0004_baseline_schema_is_in_place() {
    let Some(pool) = connect().await else {
        return;
    };

    let version_hash_type: Option<String> = sqlx::query_scalar(
        "SELECT data_type FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'quotes' AND column_name = 'version_hash'",
    )
    .fetch_optional(&pool)
    .await
    .expect("查询 quotes.version_hash");
    assert_eq!(version_hash_type.as_deref(), Some("text"));

    let inflight_index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
          WHERE schemaname = 'public' AND indexname = 'ux_payments_inflight'",
    )
    .fetch_optional(&pool)
    .await
    .expect("查询 ux_payments_inflight");
    let inflight_index = inflight_index.expect("0004 必须建立 ux_payments_inflight");
    assert!(inflight_index.contains("UNIQUE INDEX"));
    assert!(inflight_index.contains("WHERE (status"));

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables
          WHERE table_schema = 'public' AND table_name = ANY($1)",
    )
    .bind(
        ["order_coupons", "notifications", "notification_untouched"]
            .map(str::to_owned)
            .to_vec(),
    )
    .fetch_all(&pool)
    .await
    .expect("查询 0004 新增表");
    for expected in ["order_coupons", "notifications", "notification_untouched"] {
        assert!(
            tables.iter().any(|name| name == expected),
            "缺少 0004 表 {expected}：{tables:?}"
        );
    }

    // 单券唯一索引必须已被替换，否则多券在库层就写不进去。
    let legacy_unique: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_indexes
          WHERE schemaname = 'public'
            AND indexname IN ('ux_coupon_instance_occupied_order', 'ux_coupon_instance_used_order')",
    )
    .fetch_one(&pool)
    .await
    .expect("查询旧单券索引");
    assert_eq!(legacy_unique, 0, "0001 的单券唯一索引必须已替换");

    pool.close().await;
}
