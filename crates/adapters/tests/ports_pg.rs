//! 端口 → PostgreSQL 实现的端到端验证。
//!
//! 需要真实数据库，因此由环境变量 `B2B_TEST_DATABASE_URL` 显式开启：
//! 未设置时直接跳过（CI 的纯 Rust 任务不会失败），设置后必须真跑通。
//!
//! 本地示例：
//! `B2B_TEST_DATABASE_URL=postgres://b2b_dev@127.0.0.1:5432/b2b_m0 cargo test -p b2b-adapters --test ports_pg`

use b2b_adapters::pg::{PgAdapter, downcast_tx, map_sqlx_error};
use b2b_adapters::repositories::{
    PgAfterSales, PgDocumentSequence, PgIdempotency, PgOrders, PgRefunds,
};
use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, IdentityId};
use b2b_modules::{
    AfterSaleAdminFilter, AfterSaleRepository, DocumentSequenceRepository, IdempotencyRepository,
    OrderRepository, RefundExecutionRepository, RefundListFilter, TwoPhaseClaimOutcome,
};
use chrono::NaiveDate;
use serde_json::json;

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
    assert_eq!(mapped_lock.http_status(), 503);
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

#[tokio::test]
async fn idempotency_owned_fencing_lease_renew_and_takeover_true_db() {
    let Some(url) = database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接测试库");
    let uow = adapter.unit_of_work();
    let scope = "test.owned.fencing";
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos().to_string())
        .unwrap_or_else(|_| "0".to_owned());
    let key = format!("owned-fencing-{suffix}");

    // 种真实身份（idempotency_keys.actor_identity_id 有外键），并清理同名旧行。
    let mut tx = uow.begin().await.expect("开事务");
    let (user_id, identity_id): (i64, i64) = {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query("DELETE FROM idempotency_keys WHERE scope = $1 AND key = $2")
            .bind(scope)
            .bind(&key)
            .execute(&mut **sqlx_tx)
            .await
            .expect("清理旧占位");
        let user_id: i64 =
            sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
                .bind(format!("owned_fence_{suffix}"))
                .fetch_one(&mut **sqlx_tx)
                .await
                .expect("种用户");
        let identity_id: i64 = sqlx::query_scalar(
            "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
        )
        .bind(user_id)
        .bind(format!("OFI{suffix}"))
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("种身份");
        (user_id, identity_id)
    };
    tx.commit().await.expect("提交清理");
    let actor = IdentityId::new(identity_id);

    // 1) 首次两阶段占位 A：租约写为请求值（60s，覆盖 30s 单条上限）。
    let mut tx = uow.begin().await.expect("开事务");
    let claim_a = match PgIdempotency
        .claim_two_phase(&mut *tx, actor, scope, &key, "hash-a", 60)
        .await
        .expect("占位 A")
    {
        TwoPhaseClaimOutcome::Proceed { claim_id } => claim_id,
        other => panic!("首次占位应 Proceed，实际：{other:?}"),
    };
    tx.commit().await.expect("提交占位 A");

    // 2) A 过期但未被接管：renew_owned 仍应顺延（不能因已过期永远 0 行）；
    //    错 hash 的续租必须 0 行（fencing）。
    let mut tx = uow.begin().await.expect("开事务");
    {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query(
            "UPDATE idempotency_keys SET expires_at = now() - interval '1 second' WHERE id = $1",
        )
        .bind(claim_a)
        .execute(&mut **sqlx_tx)
        .await
        .expect("令 A 过期");
    }
    let renewed_a = PgIdempotency
        .renew_owned(&mut *tx, actor, scope, &key, "hash-a", claim_a, 60)
        .await
        .expect("续租 A");
    assert_eq!(renewed_a, 1, "过期但未被接管的占位应可自助续租");
    let renewed_wrong_hash = PgIdempotency
        .renew_owned(&mut *tx, actor, scope, &key, "hash-other", claim_a, 60)
        .await
        .expect("错 hash 续租");
    assert_eq!(renewed_wrong_hash, 0, "不同 request_hash 不得续租");
    tx.commit().await.expect("提交续租");

    // 3) A 再次过期后 B 接管：新旧占位行 id 必须不同。
    let mut tx = uow.begin().await.expect("开事务");
    {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query(
            "UPDATE idempotency_keys SET expires_at = now() - interval '1 second' WHERE id = $1",
        )
        .bind(claim_a)
        .execute(&mut **sqlx_tx)
        .await
        .expect("令 A 再次过期");
    }
    tx.commit().await.expect("提交过期");
    let mut tx = uow.begin().await.expect("开事务");
    let claim_b = match PgIdempotency
        .claim_two_phase(&mut *tx, actor, scope, &key, "hash-b", 60)
        .await
        .expect("接管占位 B")
    {
        TwoPhaseClaimOutcome::Proceed { claim_id } => claim_id,
        other => panic!("过期后应被接管为新占位，实际：{other:?}"),
    };
    assert_ne!(claim_b, claim_a, "接管后必须产生可区分的新占位行 id");
    tx.commit().await.expect("提交占位 B");

    // 4) A 的回填/释放只能作用于 A 自己那次占位：不得写入或删除 B 的行。
    let mut tx = uow.begin().await.expect("开事务");
    let saved_a = PgIdempotency
        .save_response_owned(
            &mut *tx,
            actor,
            scope,
            &key,
            "hash-a",
            claim_a,
            200,
            &json!({"from": "A"}),
        )
        .await
        .expect("A 回填");
    assert_eq!(saved_a, 0, "A 的回填不得写进 B 的新占位行");
    let released_a = PgIdempotency
        .release_owned(&mut *tx, actor, scope, &key, "hash-a", claim_a)
        .await
        .expect("A 释放");
    assert_eq!(released_a, 0, "A 的释放不得删掉 B 的新占位");
    // 错 hash 即使带对 id 也不能回填 B。
    let saved_bad_hash = PgIdempotency
        .save_response_owned(
            &mut *tx,
            actor,
            scope,
            &key,
            "hash-a",
            claim_b,
            200,
            &json!({"from": "A"}),
        )
        .await
        .expect("错 hash 回填 B");
    assert_eq!(saved_bad_hash, 0, "request_hash 不匹配不得回填");
    tx.commit().await.expect("提交 A 的 fencing 尝试");

    // 5) B 仍在且未回填；B 自己回填成功并写 7 天保留期。
    let mut tx = uow.begin().await.expect("开事务");
    let saved_b = PgIdempotency
        .save_response_owned(
            &mut *tx,
            actor,
            scope,
            &key,
            "hash-b",
            claim_b,
            200,
            &json!({"from": "B"}),
        )
        .await
        .expect("B 回填");
    assert_eq!(saved_b, 1, "B 应能回填自己的占位");
    tx.commit().await.expect("提交 B 回填");

    let mut tx = uow.begin().await.expect("开事务");
    let (row_id, body, long_retention): (i64, serde_json::Value, bool) = {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query_as(
            "SELECT id, response_body, expires_at > now() + interval '6 days'
               FROM idempotency_keys WHERE scope = $1 AND key = $2 AND actor_identity_id = $3",
        )
        .bind(scope)
        .bind(&key)
        .bind(actor.get())
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("直查 B 占位")
    };
    assert_eq!(row_id, claim_b);
    assert_eq!(body, json!({"from": "B"}), "A 的响应绝不能写进 B 的行");
    assert!(long_retention, "回填后应为 7 天保留期");
    let count: i64 = {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
            .bind(&key)
            .fetch_one(&mut **sqlx_tx)
            .await
            .expect("直查唯一行")
    };
    assert_eq!(count, 1, "A 的释放不得删掉 B 的新占位");
    let _ = tx.rollback().await;

    // 清理测试种下的幂等行与身份。
    let mut tx = uow.begin().await.expect("开清理事务");
    {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        sqlx::query("DELETE FROM idempotency_keys WHERE scope = $1 AND key = $2")
            .bind(scope)
            .bind(&key)
            .execute(&mut **sqlx_tx)
            .await
            .expect("清理幂等行");
        sqlx::query("DELETE FROM identities WHERE id = $1")
            .bind(identity_id)
            .execute(&mut **sqlx_tx)
            .await
            .expect("清理身份");
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user_id)
            .execute(&mut **sqlx_tx)
            .await
            .expect("清理用户");
    }
    tx.commit().await.expect("提交清理");
}

#[tokio::test]
async fn after_sales_and_refunds_limit_offset_share_normalized_page_size_true_db() {
    let Some(url) = database_url() else {
        return;
    };
    let adapter = PgAdapter::connect(&url, 2).await.expect("连接测试库");
    let uow = adapter.unit_of_work();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos().to_string())
        .unwrap_or_else(|_| "0".to_owned());
    let mut tx = uow.begin().await.expect("开事务");
    let order_no = format!("LO-{suffix}");
    let _order_id: i64 = {
        let sqlx_tx = downcast_tx(&mut *tx).expect("还原事务");
        let user_id: i64 =
            sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
                .bind(format!("lo_user_{suffix}"))
                .fetch_one(&mut **sqlx_tx)
                .await
                .expect("种用户");
        let identity_id: i64 = sqlx::query_scalar(
            "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
        )
        .bind(user_id)
        .bind(format!("LOI{suffix}"))
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("种身份");
        let customer_id: i64 = sqlx::query_scalar(
            "INSERT INTO customers (identity_id, company_name, phone, status)
             VALUES ($1, $2, $3, 'approved') RETURNING id",
        )
        .bind(identity_id)
        .bind(format!("LO 客户 {suffix}"))
        .bind(format!("139{suffix}"))
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("种客户");
        let warehouse_id: i64 = sqlx::query_scalar(
            "INSERT INTO warehouses (code, name, is_default) VALUES ($1, $1, false) RETURNING id",
        )
        .bind(format!("LOW-{suffix}"))
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("种仓库");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, acting_user_id, channel, warehouse_id,
                goods_amount_cent, discount_cent, payable_cent, expires_at)
             VALUES ($1, $2, 'self', $3, 10000, 0, 10000, now() + interval '1 hour')
             RETURNING id",
        )
        .bind(customer_id)
        .bind(user_id)
        .bind(warehouse_id)
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, discount_cent, payable_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'completed',
                     10000, 0, 10000, '收货人', '13900000000', '地址')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(customer_id)
        .bind(user_id)
        .bind(warehouse_id)
        .fetch_one(&mut **sqlx_tx)
        .await
        .expect("种订单");

        sqlx::query(
            "INSERT INTO after_sales
               (after_sale_no, order_id, customer_id, kind, status, initiated_by,
                initiated_channel, reason)
             SELECT 'LOAS-' || $2 || '-' || lpad(g::text, 4, '0'), $1, $3,
                    'refund_only', 'pending_review', 'staff', 'admin', '分页对齐'
               FROM generate_series(1, 105) AS g",
        )
        .bind(order_id)
        .bind(&suffix)
        .bind(customer_id)
        .execute(&mut **sqlx_tx)
        .await
        .expect("种 105 条售后");

        sqlx::query(
            "INSERT INTO refunds
               (refund_no, order_id, amount_cent, channel, status, out_refund_no)
             SELECT 'LORF-' || $2 || '-' || lpad(g::text, 4, '0'), $1, 100,
                    'wechat', 'pending', 'LOORF-' || $2 || '-' || lpad(g::text, 4, '0')
               FROM generate_series(1, 105) AS g",
        )
        .bind(order_id)
        .bind(&suffix)
        .execute(&mut **sqlx_tx)
        .await
        .expect("种 105 条退款");
        order_id
    };

    let after_filter = AfterSaleAdminFilter {
        status: None,
        order_no: Some(order_no.clone()),
        scope_warehouse_ids: None,
        owner_salesperson: None,
        order_salesperson: None,
        placed_after: None,
        page: 2,
        page_size: 500,
    };
    let (after_rows, after_total) = PgAfterSales
        .list_admin(&mut *tx, &after_filter)
        .await
        .expect("后台售后分页");
    assert_eq!(after_total, 105);
    assert_eq!(
        after_rows.len(),
        5,
        "page_size=500 归一化为 LIMIT 100，OFFSET 也必须按 100 算（剩余 5 条）"
    );

    let refund_filter = RefundListFilter {
        order_no: Some(order_no),
        page: 2,
        page_size: 500,
        ..RefundListFilter::default()
    };
    let (refund_rows, refund_total) = PgRefunds
        .list(&mut *tx, &refund_filter)
        .await
        .expect("后台退款分页");
    assert_eq!(refund_total, 105);
    assert_eq!(
        refund_rows.len(),
        5,
        "退款列表 LIMIT/OFFSET 与售后统一按归一化 page_size 计算"
    );
    let _ = tx.rollback().await;
}
