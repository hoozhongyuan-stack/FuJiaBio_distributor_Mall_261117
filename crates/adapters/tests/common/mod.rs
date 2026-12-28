//! 适配器真库测试的公共造数（预留/券写路径共用）。
//!
//! 每个用例用时间戳后缀造独立的分类/仓库/规格/客户/订单，互不干扰；
//! `stock_movements` 对运行账号只授予 INSERT（AGENTS.md R4「流水只追加」），
//! 因此不清理库存链（仓库/规格/余额/流水），只清理可删的券与订单侧数据。
//! CI 每次在空库上跑，本地重复跑也不会因唯一键冲突失败。

#![allow(dead_code)]

use sqlx::PgPool;

/// 测试库连接串；未设置时用例整体跳过（与 `outbox_pg` / `m2_features` 同一约定）。
pub fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

/// 本轮运行的后缀：区分并发/重复执行造出的数据。
///
/// 同一测试二进制里的多个用例是并行跑的，只用时间戳会撞车，因此再叠一个进程内序号。
pub fn run_tag() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_micros() % 1_000_000_000)
        .unwrap_or(0);
    format!("{micros}{:02}", SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 客户/仓库/分类等基础数据（一个用例一份）。
pub struct Seeds {
    pub tag: String,
    pub category_id: i64,
    pub warehouse_id: i64,
    pub user_id: i64,
    pub customer_id: i64,
}

/// 造分类 + 仓库 + 客户（用户 → 身份 → 客户档案）。
pub async fn seed_base(pool: &PgPool) -> Seeds {
    let tag = run_tag();

    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("ADP测试分类{tag}"))
            .fetch_one(pool)
            .await
            .expect("造分类");

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name) VALUES ($1, 'ADP 测试仓') RETURNING id",
    )
    .bind(format!("ADPWH{tag}"))
    .fetch_one(pool)
    .await
    .expect("造仓库");

    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("adp_{tag}"))
            .bind(format!("1390003{tag:0>4}"))
            .fetch_one(pool)
            .await
            .expect("造用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("ADPKH{tag}"))
    .fetch_one(pool)
    .await
    .expect("造身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("ADP 测试客户{tag}"))
    .bind(format!("1390003{tag:0>4}"))
    .fetch_one(pool)
    .await
    .expect("造客户");

    Seeds {
        tag,
        category_id,
        warehouse_id,
        user_id,
        customer_id,
    }
}

/// 造一个可售规格，返回 `sku_id`。
pub async fn seed_sku(pool: &PgPool, category_id: i64, tag: &str, suffix: &str) -> i64 {
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, $2, $3, 'on') RETURNING id",
    )
    .bind(format!("ADPPT{tag}{suffix}"))
    .bind(format!("ADP 测试商品{tag}{suffix}"))
    .bind(category_id)
    .fetch_one(pool)
    .await
    .expect("造商品");
    sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit)
         VALUES ($1, $2, '500ml', '瓶') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("ADPSKU{tag}{suffix}"))
    .fetch_one(pool)
    .await
    .expect("造规格")
}

/// 造库存余额行（`on_hand` 为基础单位数量）。
///
/// `cost_value` 必须与 `on_hand` 同为零/非零（`ck_stock_zero_balance_zero_value`），
/// 这里给一个非零成本值占位，本文件的断言不涉及成本金额。
pub async fn seed_balance(pool: &PgPool, warehouse_id: i64, sku_id: i64, on_hand: i64) {
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value)
         VALUES ($1, $2, $3, 1)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(on_hand)
    .execute(pool)
    .await
    .expect("造库存余额");
}

/// 造 `count` 张订单（每张各带一条报价），返回 `order_id`（升序）。
///
/// 预留与券占用都有指向 `orders(id)` 的外键，因此真库用例必须先有订单行；
/// 这里的订单只作为幂等/外键载体，不参与本文件断言。
pub async fn seed_orders(
    pool: &PgPool,
    customer_id: i64,
    user_id: i64,
    warehouse_id: i64,
    tag: &str,
    prefix: &str,
    count: i32,
) -> Vec<i64> {
    sqlx::query_scalar(
        r#"
        WITH q AS (
          INSERT INTO quotes
            (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
          SELECT $1, 'self', $2, 0, 0, now() + interval '1 day'
            FROM generate_series(1, $3::int)
          RETURNING id
        )
        INSERT INTO orders
          (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
           payment_method, status, goods_amount_cent, payable_cent,
           receiver, receiver_phone, receiver_address)
        SELECT $4 || '-' || q.id, q.id, $1, $5, 'self', $2, 'cod', 'pending_payment', 0, 0,
               '测试收货人', '13700000000', '测试地址'
          FROM q
        RETURNING id
        "#,
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .bind(count)
    .bind(format!("{prefix}{tag}"))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .expect("造订单")
}
