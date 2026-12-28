//! 券写路径的真库验证（评审阻断项：M2-05 券状态机零测试覆盖）。
//!
//! 覆盖：
//! 4. 占用 → 释放 → 再占用（按 `coupon_instance_id` 升序、`status='available'` 守卫）；
//!    第二张失败时整单回滚（第一张不得残留 occupied）；
//! 5. 自领：`remaining_qty=0`、领取窗口外、超出每人限领各返回 422。
//!
//! 需要真实数据库，`B2B_TEST_DATABASE_URL` 未设置时整条跳过。

mod common;

use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::PgCoupons;
use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, OrderId};
use b2b_modules::{CouponRepository, NewCouponConfig, coupon_status_actions};
use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// 券活动造数参数（面额、余量、窗口）。`total_qty` 由余量 + 已发放推出。
struct CouponSeed<'a> {
    name: &'a str,
    face_cent: i64,
    remaining: i32,
    issued: i32,
    per_user_limit: i32,
    claim_start: Option<DateTime<Utc>>,
    claim_end: Option<DateTime<Utc>>,
}

impl CouponSeed<'_> {
    /// 常规活动：无领取窗口限制。
    fn open(name: &str, face_cent: i64, remaining: i32, per_user_limit: i32) -> CouponSeed<'_> {
        CouponSeed {
            name,
            face_cent,
            remaining,
            issued: 0,
            per_user_limit,
            claim_start: None,
            claim_end: None,
        }
    }
}

/// 造一张券活动（余量与窗口由 `CouponSeed` 决定）。
async fn seed_coupon(pool: &PgPool, seed: CouponSeed<'_>) -> i64 {
    sqlx::query_scalar(
        r#"
        INSERT INTO coupons
          (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
           per_user_limit, claim_start_at, claim_end_at, valid_from, valid_to, status)
        VALUES ($1, 'no_threshold', $2, 0, $3, $4, $5, $6, $7, $8,
                now() - interval '1 day', now() + interval '1 day', 'active')
        RETURNING id
        "#,
    )
    .bind(seed.name)
    .bind(seed.face_cent)
    .bind(seed.remaining + seed.issued)
    .bind(seed.remaining)
    .bind(seed.issued)
    .bind(seed.per_user_limit)
    .bind(seed.claim_start)
    .bind(seed.claim_end)
    .fetch_one(pool)
    .await
    .expect("造券活动")
}

/// 直接造一张可用券实例（跳过领取，专注占用/释放路径）。
async fn seed_instance(pool: &PgPool, coupon_id: i64, customer_id: i64) -> i64 {
    sqlx::query_scalar(
        r#"
        INSERT INTO coupon_instances
          (coupon_id, customer_id, status, source, claimed_at, expires_at)
        VALUES ($1, $2, 'available', 'self', now(), now() + interval '1 day')
        RETURNING id
        "#,
    )
    .bind(coupon_id)
    .bind(customer_id)
    .fetch_one(pool)
    .await
    .expect("造券实例")
}

/// 4) 占用 → 释放 → 再占用；第二张失败整单回滚。
#[tokio::test]
async fn occupy_release_reoccupy_and_rollback_on_second_failure() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let uow = adapter.unit_of_work();
    let repo = PgCoupons;

    let seeds = common::seed_base(&pool).await;
    let customer_id = CustomerId::new(seeds.customer_id);
    let orders = common::seed_orders(
        &pool,
        seeds.customer_id,
        seeds.user_id,
        seeds.warehouse_id,
        &seeds.tag,
        "CUP",
        4,
    )
    .await;
    let first = OrderId::new(orders[0]);
    let second = OrderId::new(orders[1]);
    let third = OrderId::new(orders[2]);

    let coupon_1 = seed_coupon(
        &pool,
        CouponSeed::open(&format!("ADP满30{}", seeds.tag), 3_000, 5, 2),
    )
    .await;
    let coupon_2 = seed_coupon(
        &pool,
        CouponSeed::open(&format!("ADP满10{}", seeds.tag), 1_000, 5, 2),
    )
    .await;
    let instance_1 = seed_instance(&pool, coupon_1, seeds.customer_id).await;
    let instance_2 = seed_instance(&pool, coupon_2, seeds.customer_id).await;
    assert!(instance_1 < instance_2, "实例 id 由序列分配，后者更大");
    let now = Utc::now();

    // ---------- 占用：入参乱序也必须按 id 升序返回与更新 ----------
    let mut tx = uow.begin().await.expect("开启事务");
    let occupied = repo
        .occupy(
            &mut *tx,
            customer_id,
            Some(first),
            &[instance_2, instance_1],
            now,
        )
        .await
        .expect("两张券都可用时应整单占用成功");
    tx.commit().await.expect("提交占用");

    let ids: Vec<i64> = occupied
        .iter()
        .map(|item| item.coupon_instance_id)
        .collect();
    assert_eq!(ids, vec![instance_1, instance_2], "占用顺序必须按 id 升序");
    assert_eq!(occupied[0].coupon_id, coupon_1);
    assert_eq!(occupied[0].face_cent, 3_000, "占用结果要带回面额");
    assert_eq!(occupied[1].face_cent, 1_000);

    let occupied_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM coupon_instances
          WHERE id = ANY($1) AND status = 'occupied' AND occupied_order_id = $2",
    )
    .bind([instance_1, instance_2].to_vec())
    .bind(first.get())
    .fetch_one(&pool)
    .await
    .expect("读占用状态");
    assert_eq!(occupied_rows, 2, "两张实例都必须落到该订单上");

    // ---------- 状态守卫：occupied 的券不能再被别的订单占用 ----------
    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .occupy(&mut *tx, customer_id, Some(second), &[instance_1], now)
        .await
        .expect_err("已被占用的券必须失败");
    assert_eq!(err.http_status(), 422, "券不可用是 422");
    assert!(
        matches!(err, AppError::CouponUnavailable(_)),
        "必须是 COUPON_UNAVAILABLE，实际 {err:?}"
    );
    tx.rollback().await.expect("回滚");

    // ---------- 释放：状态回 available，占用订单清空 ----------
    let mut tx = uow.begin().await.expect("开启事务");
    let released = repo.release(&mut *tx, first, now).await.expect("释放券");
    tx.commit().await.expect("提交释放");
    assert_eq!(released, 2, "释放行数必须等于该订单占用的券数");

    let (available, still_bound): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE status = 'available'),
                count(*) FILTER (WHERE occupied_order_id IS NOT NULL)
           FROM coupon_instances WHERE id = ANY($1)",
    )
    .bind([instance_1, instance_2].to_vec())
    .fetch_one(&pool)
    .await
    .expect("读释放结果");
    assert_eq!(available, 2, "释放后两张券都必须回到 available");
    assert_eq!(still_bound, 0, "释放后不得残留 occupied_order_id");

    // ---------- 再占用：释放后的券可被新订单重新占用 ----------
    let mut tx = uow.begin().await.expect("开启事务");
    let re_occupied = repo
        .occupy(
            &mut *tx,
            customer_id,
            Some(second),
            &[instance_1, instance_2],
            now,
        )
        .await
        .expect("释放后的券必须可再占用");
    tx.commit().await.expect("提交再占用");
    assert_eq!(re_occupied.len(), 2);
    let bound_to_second: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM coupon_instances
          WHERE id = ANY($1) AND status = 'occupied' AND occupied_order_id = $2",
    )
    .bind([instance_1, instance_2].to_vec())
    .bind(second.get())
    .fetch_one(&pool)
    .await
    .expect("读再占用状态");
    assert_eq!(bound_to_second, 2, "再占用必须绑定到新订单");

    // ---------- 第二张失败 → 整单回滚，第一张不得残留 ----------
    let instance_3 = seed_instance(&pool, coupon_1, seeds.customer_id).await;
    assert!(instance_3 > instance_2);
    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .occupy(
            &mut *tx,
            customer_id,
            Some(third),
            &[instance_3, instance_2],
            now,
        )
        .await
        .expect_err("第二张已被占用时必须整单失败");
    assert_eq!(err.http_status(), 422);
    tx.rollback().await.expect("回滚整单");

    let (third_bound, third_available): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE occupied_order_id = $2),
                count(*) FILTER (WHERE status = 'available' AND occupied_order_id IS NULL)
           FROM coupon_instances WHERE id = $1",
    )
    .bind(instance_3)
    .bind(third.get())
    .fetch_one(&pool)
    .await
    .expect("读回滚结果");
    assert_eq!(third_bound, 0, "失败订单不得留下任何占用");
    assert_eq!(third_available, 1, "第一张券回滚后必须回到 available");

    // 清理（券侧数据可删；库存链按只追加规则保留）。
    sqlx::query("DELETE FROM coupon_instances WHERE id = ANY($1)")
        .bind([instance_1, instance_2, instance_3].to_vec())
        .execute(&pool)
        .await
        .expect("清理券实例");
    sqlx::query("DELETE FROM coupons WHERE id = ANY($1)")
        .bind([coupon_1, coupon_2].to_vec())
        .execute(&pool)
        .await
        .expect("清理券活动");
    sqlx::query("DELETE FROM orders WHERE id = ANY($1)")
        .bind(&orders)
        .execute(&pool)
        .await
        .expect("清理订单");
    sqlx::query("DELETE FROM quotes WHERE customer_id = $1")
        .bind(seeds.customer_id)
        .execute(&pool)
        .await
        .expect("清理报价");

    pool.close().await;
}

/// 5) 自领：余量为 0、窗口外、超每人限领各 422；正常领取扣减余量并建实例。
#[tokio::test]
async fn claim_rejects_empty_stock_closed_window_and_limit() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let uow = adapter.unit_of_work();
    let repo = PgCoupons;

    let seeds = common::seed_base(&pool).await;
    let customer_id = CustomerId::new(seeds.customer_id);
    let now = Utc::now();

    // 余量为 0：已领完。
    let empty = seed_coupon(
        &pool,
        CouponSeed {
            name: &format!("ADP已领完{}", seeds.tag),
            face_cent: 500,
            remaining: 0,
            issued: 5,
            per_user_limit: 2,
            claim_start: None,
            claim_end: None,
        },
    )
    .await;
    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .claim(&mut *tx, customer_id, empty, now)
        .await
        .expect_err("余量 0 必须拒绝");
    assert_eq!(err.http_status(), 422, "已领完是 422");
    match &err {
        AppError::CouponUnavailable(reason) => {
            assert!(reason.contains("已领完"), "文案要说明已领完：{reason}");
        }
        other => panic!("必须是 CouponUnavailable，实际 {other:?}"),
    }
    tx.rollback().await.expect("回滚");

    // 窗口外：结束时间早于现在。
    let closed = seed_coupon(
        &pool,
        CouponSeed {
            name: &format!("ADP已结束{}", seeds.tag),
            face_cent: 500,
            remaining: 5,
            issued: 0,
            per_user_limit: 2,
            claim_start: Some(now - chrono::Duration::hours(2)),
            claim_end: Some(now - chrono::Duration::hours(1)),
        },
    )
    .await;
    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .claim(&mut *tx, customer_id, closed, now)
        .await
        .expect_err("领取窗口外必须拒绝");
    assert_eq!(err.http_status(), 422, "窗口外是 422");
    match &err {
        AppError::CouponUnavailable(reason) => {
            assert!(reason.contains("不在领取时间"), "文案要说明窗口：{reason}");
        }
        other => panic!("必须是 CouponUnavailable，实际 {other:?}"),
    }
    tx.rollback().await.expect("回滚");

    // 正常领取：余量扣减、已发放累加、实例来源 self。
    let usable = seed_coupon(
        &pool,
        CouponSeed {
            name: &format!("ADP可领{}", seeds.tag),
            face_cent: 800,
            remaining: 2,
            issued: 0,
            per_user_limit: 1,
            claim_start: Some(now - chrono::Duration::hours(1)),
            claim_end: Some(now + chrono::Duration::hours(1)),
        },
    )
    .await;
    let mut tx = uow.begin().await.expect("开启事务");
    let claimed = repo
        .claim(&mut *tx, customer_id, usable, now)
        .await
        .expect("窗口内有余量必须领取成功");
    tx.commit().await.expect("提交领取");

    let (remaining, issued): (i32, i32) =
        sqlx::query_as("SELECT remaining_qty, issued_qty FROM coupons WHERE id = $1")
            .bind(usable)
            .fetch_one(&pool)
            .await
            .expect("读券余量");
    assert_eq!(remaining, 1, "领取后余量必须减一");
    assert_eq!(issued, 1, "领取后已发放必须加一");

    let (source, status, expires_at): (String, String, DateTime<Utc>) =
        sqlx::query_as("SELECT source, status, expires_at FROM coupon_instances WHERE id = $1")
            .bind(claimed.coupon_instance_id)
            .fetch_one(&pool)
            .await
            .expect("读券实例");
    assert_eq!(source, "self", "自领来源必须是 self");
    assert_eq!(status, "available", "新领的券必须是 available");
    assert_eq!(expires_at, claimed.expires_at, "实例有效期必须与返回一致");

    // 每人限领 1：第二次领取被拒。
    let mut tx = uow.begin().await.expect("开启事务");
    let err = repo
        .claim(&mut *tx, customer_id, usable, now)
        .await
        .expect_err("超出每人限领必须拒绝");
    assert_eq!(err.http_status(), 422, "超限是 422");
    match &err {
        AppError::CouponUnavailable(reason) => {
            assert!(reason.contains("每人限领"), "文案要说明限领：{reason}");
        }
        other => panic!("必须是 CouponUnavailable，实际 {other:?}"),
    }
    tx.rollback().await.expect("回滚");

    // 清理券侧数据。
    sqlx::query("DELETE FROM coupon_instances WHERE customer_id = $1")
        .bind(seeds.customer_id)
        .execute(&pool)
        .await
        .expect("清理券实例");
    sqlx::query("DELETE FROM coupons WHERE id = ANY($1)")
        .bind([empty, closed, usable].to_vec())
        .execute(&pool)
        .await
        .expect("清理券活动");

    pool.close().await;
}

/// 6) 后台券配置：新建落 draft → 列表可读 → 状态机只走合法迁移（条件更新 0 行即冲突）。
#[tokio::test]
async fn admin_config_create_list_and_status_transitions() {
    let Some(url) = common::database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    let uow = adapter.unit_of_work();
    let repo = PgCoupons;

    let seeds = common::seed_base(&pool).await;
    let level_id: i64 =
        sqlx::query_scalar("INSERT INTO customer_levels (name) VALUES ($1) RETURNING id")
            .bind(format!("ADP等级{}", seeds.tag))
            .fetch_one(&pool)
            .await
            .expect("造客户等级");

    let now = Utc::now();
    let config = NewCouponConfig {
        name: format!("ADP后台满减{}", seeds.tag),
        kind: "threshold".to_owned(),
        face_cent: 1_000,
        threshold_cent: 5_000,
        total_qty: 10,
        per_user_limit: 2,
        claim_start_at: None,
        claim_end_at: None,
        valid_from: now - chrono::Duration::days(1),
        valid_to: now + chrono::Duration::days(7),
        level_ids: vec![level_id],
        category_ids: vec![seeds.category_id],
        sku_ids: Vec::new(),
    };

    let mut tx = uow.begin().await.expect("开启事务");
    let created = repo
        .create_config(&mut *tx, &config)
        .await
        .expect("新建券配置");
    tx.commit().await.expect("提交新建");

    assert_eq!(created.status, "draft", "新建必须落 draft");
    assert_eq!(created.remaining_qty, 10, "可发余量等于总量");
    assert_eq!(created.issued_qty, 0, "新建时已发放为 0");
    assert_eq!(created.level_ids, vec![level_id], "适用等级要写入并读回");
    assert_eq!(
        created.category_ids,
        vec![seeds.category_id],
        "范围分类要写入"
    );
    assert!(created.sku_ids.is_empty(), "未指定 SKU 时为空");

    let mut tx = uow.begin().await.expect("开启事务");
    let (items, total) = repo
        .list_configs(&mut *tx, Some("draft"), 1, 20)
        .await
        .expect("按状态查券配置");
    tx.commit().await.expect("提交查询");
    assert!(total >= 1, "至少能查到刚建的草稿");
    assert!(
        items.iter().any(|item| item.coupon_id == created.coupon_id),
        "列表必须包含刚建的券配置"
    );

    // 合法性：draft → active。
    assert_eq!(
        coupon_status_actions("draft"),
        vec!["active".to_owned(), "ended".to_owned()],
        "草稿只允许启用或结束"
    );
    let mut tx = uow.begin().await.expect("开启事务");
    let updated = repo
        .set_config_status(&mut *tx, created.coupon_id, "draft", "active")
        .await
        .expect("条件更新状态");
    tx.commit().await.expect("提交状态更新");
    assert_eq!(updated, 1, "状态条件更新必须命中一行");

    // 并发/重复：用旧状态再更新必须 0 行（不是先查后写）。
    let mut tx = uow.begin().await.expect("开启事务");
    let stale = repo
        .set_config_status(&mut *tx, created.coupon_id, "draft", "active")
        .await
        .expect("旧状态条件更新不报错，只返回 0 行");
    tx.rollback().await.expect("回滚");
    assert_eq!(stale, 0, "条件不匹配时不得更新任何行");

    let mut tx = uow.begin().await.expect("开启事务");
    let current = repo
        .find_config(&mut *tx, created.coupon_id, false)
        .await
        .expect("读券配置")
        .expect("券配置存在");
    tx.commit().await.expect("提交查询");
    assert_eq!(current.status, "active", "状态必须是启用");
    assert_eq!(
        coupon_status_actions("active"),
        vec!["paused".to_owned(), "ended".to_owned()],
        "启用后允许暂停或结束"
    );
    assert!(
        !coupon_status_actions("ended").contains(&"active".to_owned()),
        "结束是终态，不给出任何后继动作"
    );

    sqlx::query("DELETE FROM coupons WHERE id = $1")
        .bind(created.coupon_id)
        .execute(&pool)
        .await
        .expect("清理券配置");

    pool.close().await;
}
