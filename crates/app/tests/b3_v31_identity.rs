//! 支付身份锁定、首绑四前置、下单共享锁/排他锁栅栏与回调时间窗（AC-RB04、AC-SNAP-05）测试。

mod m1_test_common;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use b2b_core::settings_config::{FK_PAYMENT_IDENTITY, WriteFenceMode};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use m1_test_common as m1c;

const TEST_MCH: &str = "1900001234";
const TEST_APPID: &str = "wx0123456789abcdef";

async fn build_id_router(
    mc: Option<Arc<b2b_core::MockClock>>,
) -> (Router, Option<Arc<m1c::MockTransport>>) {
    let (r, _, t) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        mc,
    )
    .await;
    (r, t)
}

fn pay_vals(mch: &str, appid: &str, online: bool, origin: &str) -> Value {
    let mut v = m1c::payment_values(mch, appid, online, origin);
    v["platform_keys"] = json!([m1c::pk_item("PK-ID1", "plat_id1", None)]);
    v
}

async fn save_pay_draft(router: &Router, token: &str, p: &sqlx::PgPool, vals: Value) -> i64 {
    let (_, dr, _) = m1c::state_group(p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        router,
        token,
        "payment",
        dr,
        vals,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "payment E2-D 草稿失败：{b}");
    b["draft_revision"].as_i64().unwrap()
}

async fn pub_pay(router: &Router, token: &str, p: &sqlx::PgPool, vals: Value) -> i64 {
    let dr = save_pay_draft(router, token, p, vals).await;
    let (s, b) = m1c::e2p(
        router,
        token,
        &["payment"],
        json!({"payment": dr}),
        m1c::shop_version(p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "payment E2-P 发布失败：{b}");
    b["config_version"].as_i64().unwrap()
}

async fn seed_identity_staff(router: &Router, p: &sqlx::PgPool) -> (m1c::StaffFx, String) {
    let staff = m1c::seed_staff(
        p,
        &m1c::run_tag(),
        "idn",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(router, &staff.login_name, m1c::PASSWORD).await;
    (staff, token)
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb04_01_initial_bind_success_lock_columns_audit_config_version_and_23505() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, transport) = build_id_router(None).await;
    let (staff, token) = seed_identity_staff(&router, &p).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 四前置满足 → 首绑 200
    let cv1 = pub_pay(
        &router,
        &token,
        &p,
        pay_vals(TEST_MCH, TEST_APPID, false, &origin),
    )
    .await;
    let lock_row: (bool, String, String, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT payment_identity_locked, locked_mch_id, locked_effective_appid, locked_config_version, locked_by FROM shop_settings WHERE id = 1",
    ).fetch_one(&p).await.unwrap();
    assert!(lock_row.0, "payment_identity_locked=true");
    assert_eq!(lock_row.1, TEST_MCH);
    assert_eq!(lock_row.2, TEST_APPID);
    assert_eq!(lock_row.3, Some(cv1), "locked_config_version=新版本");
    assert_eq!(
        lock_row.4,
        Some(staff.user_id),
        "locked_by=当前 Staff users.id"
    );
    let locked_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT locked_at FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert!(locked_at.is_some());
    let bind_audit: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'payment.identity.bound_initial' AND result = 'ok'").fetch_one(&p).await.unwrap();
    assert_eq!(bind_audit, 1, "审计 payment.identity.bound_initial");

    // 后续下单（prepay）写入同版本 payments.config_version（需 online_pay_enabled=true + 客户开关 true + binding）
    pub_pay(
        &router,
        &token,
        &p,
        pay_vals(TEST_MCH, TEST_APPID, true, &origin),
    )
    .await;
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = true WHERE id = $1")
        .bind(cust.customer_id)
        .execute(&p)
        .await
        .unwrap();
    m1c::add_openid_binding(
        &p,
        &cust,
        TEST_APPID,
        &format!("oopenid_{}", m1c::run_tag()),
    )
    .await;
    let (oid, ono) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/orders/{ono}/payments"),
        Some(&cust.token),
        Some(&m1c::idem_key("pp1")),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "prepay 应 200：{b}");
    assert_eq!(
        b["prepay"]["package"], "prepay_id=wx20261218m1",
        "prepay 真实微信参数返回"
    );
    let p_cv: Option<i64> =
        sqlx::query_scalar("SELECT config_version FROM payments WHERE order_id = $1")
            .bind(oid)
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        p_cv,
        Some(m1c::shop_version(&p).await),
        "payments.config_version == 当前锁内快照版本"
    );
    assert_eq!(
        transport.as_ref().map(|t| t.call_count()).unwrap_or(0),
        1,
        "恰好一次 prepay 出站"
    );

    // 注入 23505 首绑写库冲突 → 409 PAYMENT_IDENTITY_BINDING_CONFLICT 且事务回滚不留半绑定。
    m1c::reset_m1_state(&p).await;
    let (_, token2) = seed_identity_staff(&router, &p).await;
    let dr2 = save_pay_draft(
        &router,
        &token2,
        &p,
        pay_vals(TEST_MCH, TEST_APPID, false, &origin),
    )
    .await;
    sqlx::query(
        "CREATE FUNCTION m1_test_fail_bind_update() RETURNS trigger AS $fn$ \
         BEGIN \
           RAISE EXCEPTION 'm1 injected bind unique conflict' USING ERRCODE = '23505'; \
         END; $fn$ LANGUAGE plpgsql",
    )
    .execute(&p)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER m1_test_fail_bind_trg BEFORE UPDATE OF payment_identity_locked ON shop_settings FOR EACH ROW WHEN (OLD.payment_identity_locked = false AND NEW.payment_identity_locked = true) EXECUTE FUNCTION m1_test_fail_bind_update()")
        .execute(&p).await.unwrap();
    let ver_before = m1c::shop_version(&p).await;
    let revs_before: i64 = sqlx::query_scalar("SELECT count(*) FROM settings_revisions")
        .fetch_one(&p)
        .await
        .unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token2,
        &["payment"],
        json!({"payment": dr2}),
        ver_before,
        json!({}),
    )
    .await;
    sqlx::query("DROP TRIGGER IF EXISTS m1_test_fail_bind_trg ON shop_settings")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DROP FUNCTION IF EXISTS m1_test_fail_bind_update()")
        .execute(&p)
        .await
        .unwrap();

    assert_eq!(s, StatusCode::CONFLICT, "注入 23505 首绑须 409：{b}");
    m1c::assert_err_shape(&b, "PAYMENT_IDENTITY_BINDING_CONFLICT");
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT payment_identity_locked FROM shop_settings WHERE id = 1"
        )
        .fetch_one(&p)
        .await
        .unwrap(),
        "事务回滚不留半绑定"
    );
    assert_eq!(m1c::shop_version(&p).await, ver_before);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM settings_revisions")
            .fetch_one(&p)
            .await
            .unwrap(),
        revs_before
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs WHERE action = 'payment.identity.bound_initial'"
        )
        .fetch_one(&p)
        .await
        .unwrap(),
        0
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb04_02_locked_rotation_allowed_identity_change_rejected() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _) = build_id_router(None).await;
    let (_, token) = seed_identity_staff(&router, &p).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    pub_pay(
        &router,
        &token,
        &p,
        pay_vals(TEST_MCH, TEST_APPID, false, &origin),
    )
    .await;

    // 同 mchid/appid 仅轮换 APIv3/公钥 → 200
    let (_, dr, _) = m1c::state_group(&p, "payment").await;
    let mut vals = pay_vals(TEST_MCH, TEST_APPID, false, &origin);
    vals["platform_keys"] = json!([
        m1c::pk_item("PK-ID1", "plat_id1", None),
        m1c::pk_item("PK-ID2", "plat_id2", None)
    ]);
    let mut secs = m1c::payment_secrets();
    secs["api_v3_key"] = json!(m1c::APIV3_PREV_KEY);
    let (s, b) = m1c::e2d_pass(&router, &token, "payment", dr, vals, secs, json!([])).await;
    assert_eq!(s, StatusCode::OK);
    let ndr = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": ndr}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "同身份密钥轮换应 200：{b}");
    assert_eq!(b["unchanged"], false);

    // 改 mchid → 409 PAYMENT_MERCHANT_IDENTITY_LOCKED
    let lock_blocked0: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'payment.identity.lock_blocked'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let dr_mch = save_pay_draft(
        &router,
        &token,
        &p,
        pay_vals("1900009999", TEST_APPID, false, &origin),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_mch}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "改 mchid 应 409：{b}");
    m1c::assert_err_shape(&b, "PAYMENT_MERCHANT_IDENTITY_LOCKED");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "wechat_mch_id", "reason": "identity_locked"}))
    );

    // 改 effective_appid → 409 PAYMENT_MERCHANT_IDENTITY_LOCKED
    let dr_app = save_pay_draft(
        &router,
        &token,
        &p,
        pay_vals(TEST_MCH, "wx9999999999999999", false, &origin),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_app}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "改 effective_appid 应 409：{b}");
    m1c::assert_err_shape(&b, "PAYMENT_MERCHANT_IDENTITY_LOCKED");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "effective_appid", "reason": "identity_locked"}))
    );

    let lock_blocked1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'payment.identity.lock_blocked'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert!(
        lock_blocked1 >= lock_blocked0 + 2,
        "两次锁定拒绝均写 payment.identity.lock_blocked 审计"
    );
    let (lmch, lapp): (String, String) = sqlx::query_as(
        "SELECT locked_mch_id, locked_effective_appid FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!((lmch.as_str(), lapp.as_str()), (TEST_MCH, TEST_APPID));

    m1c::reset_m1_state(&p).await;
}

async fn assert_first_bind_blocked(
    p: &sqlx::PgPool,
    router: &Router,
    token: &str,
    extra_detail_field: &str,
    label: &str,
) {
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let dr = save_pay_draft(
        router,
        token,
        p,
        pay_vals(TEST_MCH, TEST_APPID, false, &origin),
    )
    .await;
    let ver = m1c::shop_version(p).await;
    let blocked0: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'payment.identity.lock_blocked'",
    )
    .fetch_one(p)
    .await
    .unwrap();
    let (s, b) = m1c::e2p(
        router,
        token,
        &["payment"],
        json!({"payment": dr}),
        ver,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{label} 首绑应 409：{b}");
    m1c::assert_err_shape(&b, "PAYMENT_MERCHANT_IDENTITY_LOCKED");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["field"] == extra_detail_field),
        "{label} details 须指明失败前置项 {extra_detail_field}：{b}"
    );
    assert_eq!(m1c::shop_version(p).await, ver);
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT payment_identity_locked FROM shop_settings WHERE id = 1"
        )
        .fetch_one(p)
        .await
        .unwrap(),
        "{label} 锁定列保持未写"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs WHERE action = 'payment.identity.lock_blocked'"
        )
        .fetch_one(p)
        .await
        .unwrap(),
        blocked0 + 1,
        "{label} 写一条 lock_blocked 审计"
    );
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb04_03_and_snap05_1_2_four_preconditions_and_offline_refund_exemption() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _) = build_id_router(None).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 每个子例独立 reset + seed staff
    // AC-SNAP-05①：已有 succeeded 微信支付 → 409
    m1c::reset_m1_state(&p).await;
    let (_, token) = seed_identity_staff(&router, &p).await;
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    let (oid, _) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        1000,
    )
    .await;
    m1c::seed_payment(
        &p,
        oid,
        &format!("M1TSUCC{}", m1c::run_tag()),
        "succeeded",
        1000,
    )
    .await;
    assert_first_bind_blocked(
        &p,
        &router,
        &token,
        "succeeded_payment",
        "succeeded wechat payment",
    )
    .await;

    // AC-SNAP-05②：created / pending / unknown 三种微信未结支付各测一次
    for st in ["created", "pending", "unknown"] {
        m1c::reset_m1_state(&p).await;
        let (_, token) = seed_identity_staff(&router, &p).await;
        let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
        let (oid, _) = m1c::seed_order(
            &p,
            &cust,
            &m1c::run_tag(),
            1000,
            "pending_payment",
            "online",
            0,
        )
        .await;
        m1c::seed_payment(&p, oid, &format!("M1TOPEN{st}"), st, 1000).await;
        assert_first_bind_blocked(
            &p,
            &router,
            &token,
            "open_payment",
            &format!("wechat payment {st}"),
        )
        .await;
    }

    // AC-SNAP-05②：微信 pending / processing / unknown 三种未结退款各测一次
    for st in ["pending", "processing", "unknown"] {
        m1c::reset_m1_state(&p).await;
        let (_, token) = seed_identity_staff(&router, &p).await;
        let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
        let (oid, _) = m1c::seed_order(
            &p,
            &cust,
            &m1c::run_tag(),
            1000,
            "pending_payment",
            "online",
            1000,
        )
        .await;
        m1c::seed_refund(&p, oid, &format!("M1RREF{st}"), "wechat", st, 500).await;
        assert_first_bind_blocked(
            &p,
            &router,
            &token,
            "open_refund",
            &format!("wechat refund {st}"),
        )
        .await;
    }

    // AC-SNAP-05②：仅 offline pending 退款存在时允许绑定 → 200
    m1c::reset_m1_state(&p).await;
    let (_, token) = seed_identity_staff(&router, &p).await;
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    let (oid, _) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "cod",
        0,
    )
    .await;
    m1c::seed_refund(
        &p,
        oid,
        &format!("M1ROFFLINE{}", m1c::run_tag()),
        "offline",
        "pending",
        300,
    )
    .await;
    pub_pay(
        &router,
        &token,
        &p,
        pay_vals(TEST_MCH, TEST_APPID, false, &origin),
    )
    .await;
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT payment_identity_locked FROM shop_settings WHERE id = 1"
        )
        .fetch_one(&p)
        .await
        .unwrap(),
        "仅 offline pending 退款时允许绑定"
    );

    // AC-RB04-03：店铺级 online_pay_enabled=true 时尝试绑定 → 409（details 含 online_pay_enabled/must_be_false）
    m1c::reset_m1_state(&p).await;
    let (_, token) = seed_identity_staff(&router, &p).await;
    // 先发布 online_pay_enabled=true 且 mch 留空（不触发首绑）
    pub_pay(&router, &token, &p, pay_vals("", TEST_APPID, true, &origin)).await;
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT online_pay_enabled FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap()
    );
    assert_first_bind_blocked(
        &p,
        &router,
        &token,
        "online_pay_enabled",
        "shop online_pay_enabled=true",
    )
    .await;
    assert!(m1c::state_group(&p, "payment").await.0 >= 0);

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap05_3_advisory_lock_constant_sql_and_pg_locks_namespace() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;

    assert_eq!(FK_PAYMENT_IDENTITY, 1_402_481_226);
    let db_h: i64 = sqlx::query_scalar("SELECT hashtext('config:payment_identity')::bigint")
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(
        db_h, FK_PAYMENT_IDENTITY,
        "hashtext('config:payment_identity') 与 Rust 常量一致"
    );

    // 代码与 SQL 均使用 concat / format!，禁竖线连接构造 wx_token / wx_login 锁名
    for pth in [
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../adapters/src/repositories/settings_config.rs"
        ),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../workflows/src/settings_config.rs"
        ),
    ] {
        let src = std::fs::read_to_string(pth).unwrap();
        assert!(
            !src.contains("wx_token:' ||")
                && !src.contains("wx_token:\" ||")
                && !src.contains("\"wx_token:\" +"),
            "锁命名不得用 || 拼接：{pth}"
        );
    }

    // 会话级 pg_locks classid/objid 验证
    let mut conn_a = p.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock($1::bigint)")
        .bind(FK_PAYMENT_IDENTITY)
        .execute(&mut *conn_a)
        .await
        .unwrap();
    let (granted_cnt, classid, objid): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), classid::bigint, objid::bigint FROM pg_locks WHERE locktype='advisory' AND classid=0 AND objid=$1 AND granted = true GROUP BY classid, objid",
    ).bind(FK_PAYMENT_IDENTITY).fetch_one(&p).await.unwrap();
    assert_eq!(granted_cnt, 1);
    assert_eq!(
        (classid, objid),
        (0, FK_PAYMENT_IDENTITY),
        "pg_locks 中 classid=0、objid=1402481226"
    );

    // 第二会话 pg_try_advisory_lock 返回 false（被锁命名空间互斥）
    let mut conn_b = p.acquire().await.unwrap();
    let ok_b: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1::bigint)")
        .bind(FK_PAYMENT_IDENTITY)
        .fetch_one(&mut *conn_b)
        .await
        .unwrap();
    assert!(
        !ok_b,
        "排他锁持有期间其它会话 pg_try_advisory_lock 必为 false"
    );
    sqlx::query("SELECT pg_advisory_unlock($1::bigint)")
        .bind(FK_PAYMENT_IDENTITY)
        .execute(&mut *conn_a)
        .await
        .unwrap();

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb04_05_lock_timeout_maps_503_db_lock_timeout_with_retry_after_no_payment_row() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, transport) = build_id_router(None).await;
    let (_, token) = seed_identity_staff(&router, &p).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    pub_pay(
        &router,
        &token,
        &p,
        pay_vals(TEST_MCH, TEST_APPID, true, &origin),
    )
    .await;
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = true WHERE id = $1")
        .bind(cust.customer_id)
        .execute(&p)
        .await
        .unwrap();
    m1c::add_openid_binding(
        &p,
        &cust,
        TEST_APPID,
        &format!("oopenid_{}", m1c::run_tag()),
    )
    .await;
    let (oid, ono) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;

    // 会话 A 持排他事务锁不提交
    let mut conn_a = p.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn_a).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1::bigint)")
        .bind(FK_PAYMENT_IDENTITY)
        .execute(&mut *conn_a)
        .await
        .unwrap();

    // 直连 SQL 1s lock_timeout 验证 SQLSTATE 55P03
    let mut conn_b = p.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn_b).await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '1s'")
        .execute(&mut *conn_b)
        .await
        .unwrap();
    let sql_err = sqlx::query("SELECT pg_advisory_xact_lock_shared($1::bigint)")
        .bind(FK_PAYMENT_IDENTITY)
        .fetch_all(&mut *conn_b)
        .await
        .expect_err("1s lock_timeout 下共享锁等待必超时 55P03");
    assert_eq!(
        sql_err
            .as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.into_owned())
            .as_deref(),
        Some("55P03")
    );
    sqlx::query("ROLLBACK").execute(&mut *conn_b).await.unwrap();

    // HTTP prepay 走 R3.3.3 lock_payment_identity_shared（SET LOCAL lock_timeout='3s'）→ 503 DB_LOCK_TIMEOUT + Retry-After: 2
    let payments_before: i64 = sqlx::query_scalar("SELECT count(*) FROM payments")
        .fetch_one(&p)
        .await
        .unwrap();
    let calls_before = transport.as_ref().map(|t| t.call_count()).unwrap_or(0);
    let (s, headers, b) = m1c::send_raw(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/orders/{ono}/payments"),
        Some(&cust.token),
        Some(&m1c::idem_key("prepay_lock_to")),
        &[],
        None,
    )
    .await;
    assert_eq!(
        s,
        StatusCode::SERVICE_UNAVAILABLE,
        "锁超时 prepay 应 503：{b}"
    );
    m1c::assert_err_shape(&b, "DB_LOCK_TIMEOUT");
    assert_eq!(
        headers.get("retry-after").map(|v| v.to_str().unwrap()),
        Some("2"),
        "Retry-After 头须为 2"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payments WHERE order_id = $1")
            .bind(oid)
            .fetch_one(&p)
            .await
            .unwrap(),
        0,
        "锁超时不创建 payments 行"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payments")
            .fetch_one(&p)
            .await
            .unwrap(),
        payments_before
    );
    assert_eq!(
        transport.as_ref().map(|t| t.call_count()).unwrap_or(0),
        calls_before,
        "锁超时零渠道外呼"
    );

    sqlx::query("ROLLBACK").execute(&mut *conn_a).await.unwrap();
    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap05_4_shared_lock_blocks_publish_exclusive_lock_until_commit() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _) = build_id_router(None).await;
    let (_, token) = seed_identity_staff(&router, &p).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 初始发布（未绑定，mch 空）后再准备有变化的 payment 草稿
    pub_pay(
        &router,
        &token,
        &p,
        pay_vals("", TEST_APPID, false, &origin),
    )
    .await;
    let mut vals = pay_vals("", TEST_APPID, false, &origin);
    vals["wechat_pay_app_id"] = json!("wx0123456789abcde0");
    let dr_change = save_pay_draft(&router, &token, &p, vals).await;
    let ar_before = m1c::state_group(&p, "payment").await.0;
    let ver_before = m1c::shop_version(&p).await;

    // 会话 A 模拟下单事务持共享咨询锁
    let mut conn_a = p.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn_a).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1::bigint)")
        .bind(FK_PAYMENT_IDENTITY)
        .execute(&mut *conn_a)
        .await
        .unwrap();

    // 并发发起 E2-P（排他锁），应进入 pg_locks 等待（granted=false）且不完成
    let router2 = router.clone();
    let token2 = token.clone();
    let pub_handle = tokio::spawn(async move {
        m1c::e2p(
            &router2,
            &token2,
            &["payment"],
            json!({"payment": dr_change}),
            ver_before,
            json!({}),
        )
        .await
    });

    let mut waiting_seen = false;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=0 AND objid=$1 AND NOT granted")
            .bind(FK_PAYMENT_IDENTITY).fetch_one(&p).await.unwrap();
        let shared_held: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=0 AND objid=$1 AND granted")
            .bind(FK_PAYMENT_IDENTITY).fetch_one(&p).await.unwrap();
        if waiting >= 1 {
            assert!(shared_held >= 1, "共享锁仍在持有中");
            waiting_seen = true;
            break;
        }
    }
    assert!(
        waiting_seen,
        "pg_locks 必须观察到发布排他锁等待共享锁（granted=false）"
    );
    assert!(
        !pub_handle.is_finished(),
        "共享锁释放前 E2-P 不得完成进入临界区"
    );
    assert_eq!(
        m1c::shop_version(&p).await,
        ver_before,
        "等待期间未提交 version"
    );

    // 下单事务提交（释放共享锁）→ 发布完成 200
    sqlx::query("COMMIT").execute(&mut *conn_a).await.unwrap();
    let (s, b) = tokio::time::timeout(std::time::Duration::from_secs(8), pub_handle)
        .await
        .expect("发布等待超时")
        .expect("join");
    assert_eq!(s, StatusCode::OK, "共享锁释放后发布应完成：{b}");
    assert_eq!(m1c::shop_version(&p).await, ver_before + 1);
    let (ar_after, _, _) = m1c::state_group(&p, "payment").await;
    assert!(ar_after > ar_before, "active_revision 指向新插入行");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb04_06_callback_timestamp_window_boundaries_with_mock_clock() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let base_now = DateTime::from_timestamp(Utc::now().timestamp() - 3000, 0).unwrap();
    let mc = Arc::new(b2b_core::MockClock::new(base_now));
    let (r, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let (_, token) = seed_identity_staff(&r, &p).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 绑定 mch/appid 并带平台公钥 PK-TS（not_before = base_now - 1000s，retired_after 设 base_now + 1000s）
    let nb = base_now - Duration::seconds(1000);
    let ra = base_now + Duration::seconds(1000);
    let mut vals = pay_vals(TEST_MCH, TEST_APPID, false, &origin);
    vals["platform_keys"] = json!([m1c::pk_item("PK-TS", "plat_ts", Some(nb))]);
    pub_pay(&r, &token, &p, vals).await;
    sqlx::query("UPDATE wechat_platform_keys SET retired_after = $1 WHERE key_id = 'PK-TS'")
        .bind(ra)
        .execute(&p)
        .await
        .unwrap();
    // 触发 version 变化使快照重建读取新 retired_after
    let (_, mdr, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &r,
        &token,
        "map",
        mdr,
        json!({}),
        json!({"amap_key": "rb0406-map-key"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _b) = m1c::e2p(
        &r,
        &token,
        &["map"],
        json!({"map": b["draft_revision"].as_i64().unwrap()}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let cases = [
        (
            "ts=not_before",
            nb,
            nb,
            StatusCode::BAD_REQUEST,
            "PAYMENT_CALLBACK_PAYLOAD_INVALID",
        ),
        (
            "ts=retired_after-1s",
            ra - Duration::seconds(1),
            ra - Duration::seconds(1),
            StatusCode::BAD_REQUEST,
            "PAYMENT_CALLBACK_PAYLOAD_INVALID",
        ),
        (
            "now-ts=300s",
            base_now,
            base_now - Duration::seconds(300),
            StatusCode::BAD_REQUEST,
            "PAYMENT_CALLBACK_PAYLOAD_INVALID",
        ),
        (
            "future ts=now+300s",
            base_now,
            base_now + Duration::seconds(300),
            StatusCode::BAD_REQUEST,
            "PAYMENT_CALLBACK_PAYLOAD_INVALID",
        ),
        (
            "ts=retired_after",
            ra,
            ra,
            StatusCode::UNAUTHORIZED,
            "PAYMENT_CALLBACK_SIGNATURE_INVALID",
        ),
        (
            "now-ts=301s",
            base_now,
            base_now - Duration::seconds(301),
            StatusCode::UNAUTHORIZED,
            "PAYMENT_CALLBACK_SIGNATURE_INVALID",
        ),
        (
            "future ts=now+301s",
            base_now,
            base_now + Duration::seconds(301),
            StatusCode::UNAUTHORIZED,
            "PAYMENT_CALLBACK_SIGNATURE_INVALID",
        ),
    ];
    for (idx, (name, clock_t, ts_t, exp_s, exp_code)) in cases.into_iter().enumerate() {
        mc.set(DateTime::from_timestamp(clock_t.timestamp(), 0).unwrap());
        let ts = ts_t.timestamp();
        let nonce = format!("tsnonce{:024}", idx + 1);
        let (body, headers) = m1c::build_signed_callback(
            "PK-TS",
            "plat_ts",
            ts,
            &nonce,
            m1c::APIV3_KEY,
            "not-json",
            "transaction",
            "TRANSACTION.SUCCESS",
            &format!("rb0406-{idx}-{}", m1c::run_tag()),
        );
        let (s, b) =
            m1c::post_callback(&r, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
        assert_eq!(s, exp_s, "边界 {name}：{b}");
        assert_eq!(b["code"], exp_code, "边界 {name} code：{b}");
    }

    m1c::reset_m1_state(&p).await;
}
