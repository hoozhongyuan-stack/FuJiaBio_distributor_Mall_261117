//! 配置中心平台公钥（AC-KEYS-01～08）与 APIv3 previous 双解窗口（R3.4.4）测试。

mod m1_test_common;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use b2b_core::Clock;
use b2b_core::settings_config::{WriteFenceMode, far_future_retired_after};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use m1_test_common as m1c;

#[test]
fn platform_key_fingerprint_spki_bits_and_format_pure() {
    let pem1 = m1c::rsa_public_pem("fp_pure_a");
    let fp1 = b2b_core::settings_config::platform_key_fingerprint(&pem1).expect("SPKI 2048 指纹");
    assert_eq!(fp1.len(), 64, "fingerprint 64 字符");
    assert!(
        fp1.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "64 小写 hex：{fp1}"
    );
    assert_eq!(
        b2b_core::settings_config::platform_key_fingerprint(&pem1).unwrap(),
        fp1,
        "同一 PEM 指纹稳定"
    );
    assert!(
        b2b_core::settings_config::platform_key_fingerprint(&m1c::rsa_pkcs1_public_pem("fp_pkcs1"))
            .is_err(),
        "PKCS#1 非 SPKI 必须拒绝"
    );
    assert!(
        b2b_core::settings_config::platform_key_fingerprint(&m1c::rsa_1024_public_pem()).is_err(),
        "RSA 1024 <2048 必须拒绝"
    );
    assert!(
        b2b_core::settings_config::platform_key_fingerprint("not-a-pem").is_err(),
        "不可解析 PEM 必须拒绝"
    );
}

/// E2-D 保存 payment 草稿（缺省 values 覆盖于合法基线上）。
async fn save_payment_draft(
    router: &Router,
    token: &str,
    p: &sqlx::PgPool,
    values_override: Value,
    secrets: Value,
) -> i64 {
    let (_, dr, _) = m1c::state_group(p, "payment").await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let mut vals = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    if let Some(obj) = values_override.as_object() {
        for (k, v) in obj {
            vals[k] = v.clone();
        }
    }
    let (s, b) = m1c::e2d_pass(router, token, "payment", dr, vals, secrets, json!([])).await;
    assert_eq!(s, StatusCode::OK, "payment E2-D 失败：{b}");
    b["draft_revision"].as_i64().unwrap()
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_keys_01_add_key_invalid_pem_conflict_and_no_serial_column() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        None,
    )
    .await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "k1",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // information_schema 断言 wechat_platform_keys 无 serial 列。
    let serial_cols: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns WHERE table_name = 'wechat_platform_keys' AND column_name = 'serial'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(serial_cols, 0);
    // E2-D 提交 serial 键 → 422 REQUEST_FIELD_UNKNOWN（不产生/变更 key 行）。
    let keys_before: i64 = sqlx::query_scalar("SELECT count(*) FROM wechat_platform_keys")
        .fetch_one(&p)
        .await
        .unwrap();
    let dr = m1c::state_group(&p, "payment").await.1;
    let (s, b) = m1c::e2d_pass(&router, &token, "payment", dr, json!({"platform_keys": [{"key_id": "K-SERIAL", "public_key_pem": m1c::rsa_public_pem("ks", ), "serial": "123"}]}), json!({}), json!([])).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{b}");
    m1c::assert_err_shape(&b, "REQUEST_FIELD_UNKNOWN");

    // 三个非法 PEM 分支：不可解析 / 非 SPKI / RSA<2048 → 422 PLATFORM_KEY_INVALID。
    for bad_pem in [
        "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----".to_owned(),
        m1c::rsa_pkcs1_public_pem("bad_pkcs1"),
        m1c::rsa_1024_public_pem(),
    ] {
        let mut item = m1c::pk_item("K-BAD", "ignored", None);
        item["public_key_pem"] = json!(bad_pem);
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "payment",
            dr,
            json!({"platform_keys": [item]}),
            json!({}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "非法 PEM 应 422：{b}");
        m1c::assert_err_shape(&b, "PLATFORM_KEY_INVALID");
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM wechat_platform_keys")
            .fetch_one(&p)
            .await
            .unwrap(),
        keys_before,
        "负向分支不改 key 行"
    );

    // 合法 key：1 把无 not_before（默认发布时刻），1 把显式 not_before。
    let explicit_nb = DateTime::from_timestamp(Utc::now().timestamp() - 600, 0).unwrap();
    let k_new2 = m1c::pk_item("K-NEW2", "plat_k_new2", Some(explicit_nb));
    let k_new1 = m1c::pk_item("K-NEW1", "plat_k_new1", None);
    let now_before_pub = Utc::now();
    let dr_pub = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [k_new1, k_new2]}),
        m1c::payment_secrets(),
    )
    .await;
    let ver = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_pub}),
        ver,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "合法新增 key 发布：{b}");
    let now_after_pub = Utc::now();

    for (kid, expect_nb_opt) in [("K-NEW1", None), ("K-NEW2", Some(explicit_nb))] {
        let row: (String, DateTime<Utc>, DateTime<Utc>, DateTime<Utc>, String) = sqlx::query_as(
            "SELECT status, not_before, rotated_at, retired_after, fingerprint FROM wechat_platform_keys WHERE key_id = $1",
        )
        .bind(kid)
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(row.0, "active", "{kid} status=active");
        assert!(
            isfinite_eq(&row.3, far_future_retired_after()),
            "{kid} retired_after 有限哨兵 9999-12-31"
        );
        assert!(
            row.2 >= now_before_pub - Duration::seconds(1)
                && row.2 <= now_after_pub + Duration::seconds(1),
            "rotated_at 为发布时刻"
        );
        match expect_nb_opt {
            Some(nb) => assert_eq!(row.1, nb, "显式 not_before 等于提交值"),
            None => assert!(
                row.1 >= now_before_pub - Duration::seconds(1)
                    && row.1 <= now_after_pub + Duration::seconds(1),
                "默认 not_before 为发布时刻"
            ),
        }
        assert_eq!(row.4.len(), 64);
        assert!(
            row.4
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    }

    // 同 key_id 提交与库内不同公钥内容 → E2-P 422 PLATFORM_KEY_CONFLICT，且不产生/变更 key 行。
    let keys_snap: Vec<(String, String, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT key_id, fingerprint, rotated_at, retired_after FROM wechat_platform_keys ORDER BY key_id",
    )
    .fetch_all(&p)
    .await
    .unwrap();
    let dr_conf = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [m1c::pk_item("K-NEW1", "plat_conflict_other", None), k_new2]}),
        m1c::payment_secrets(),
    )
    .await;
    let ver_c = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_conf}),
        ver_c,
        json!({}),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "同 key_id 不同 PEM 发布冲突：{b}"
    );
    m1c::assert_err_shape(&b, "PLATFORM_KEY_CONFLICT");
    let keys_now: Vec<(String, String, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as("SELECT key_id, fingerprint, rotated_at, retired_after FROM wechat_platform_keys ORDER BY key_id")
        .fetch_all(&p).await.unwrap();
    assert_eq!(keys_now, keys_snap, "冲突发布前后 key 行完全不变");

    m1c::reset_m1_state(&p).await;
}

fn isfinite_eq(a: &DateTime<Utc>, b: DateTime<Utc>) -> bool {
    a == &b
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_keys_02_03_05_07_retire_windows_and_unchanged_resave() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let mc = Arc::new(b2b_core::MockClock::new(
        DateTime::from_timestamp(Utc::now().timestamp() - 120, 0).unwrap(),
    ));
    let (router, state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "k235",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 先发布两把 key A、B（A 用 plat_ka 签名，B 用 plat_kb 签名）。
    let dr0 = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-A", "plat_ka", None),
            m1c::pk_item("K-B", "plat_kb", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr0}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "首发布 K-A/K-B：{b}");
    // payment 非首绑（mch 空）effective_appid = wechat_pay_app_id = wx0123456789abcdef
    let mch_eff = "";
    let appid_eff = "wx0123456789abcdef";
    let plain_pt = b"not-json";

    // AC-KEYS-02：同 key_id 完全相同 PEM 再发布（附无关字段变化）→ not_before/rotated_at/retired_after/status 逐字段相等。
    let snap_a: (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>, String) = sqlx::query_as(
        "SELECT not_before, rotated_at, retired_after, status FROM wechat_platform_keys WHERE key_id = 'K-A'",
    ).fetch_one(&p).await.unwrap();
    let dr2 = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-A", "plat_ka", None),
            m1c::pk_item("K-B", "plat_kb", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    // 把 online_pay_enabled 改成同值（map 无关字段变化走 map 组发布更稳）：发布 map 组后再检查 payment K-A。
    let (_, mdr0, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        mdr0,
        json!({}),
        json!({"amap_key": "keys-amap-unrelated-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let mdr1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": mdr1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "无关组发布：{b}");
    // 再同 PEM 重发 payment 草稿（加 retire_window_hours 参数亦不改未移除行）
    let ver_k2 = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr2}),
        ver_k2,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "同 key 重发布：{b}");
    let snap_a2: (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>, String) = sqlx::query_as(
        "SELECT not_before, rotated_at, retired_after, status FROM wechat_platform_keys WHERE key_id = 'K-A'",
    ).fetch_one(&p).await.unwrap();
    assert_eq!(
        snap_a, snap_a2,
        "AC-KEYS-02：同 key_id 同 PEM 重发布窗口字段不顺延"
    );

    // AC-KEYS-03 + AC-KEYS-05 + AC-KEYS-07：省略 K-A（默认 24h 窗口），K-B 保留。
    let t_enabled = mc.now();
    let dr3 = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-B", "plat_kb", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr3}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "省略 K-A 发布：{b}");
    let expected_end = t_enabled + Duration::hours(24);
    let row_a: (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>, String) = sqlx::query_as(
        "SELECT not_before, rotated_at, retired_after, status FROM wechat_platform_keys WHERE key_id = 'K-A'",
    ).fetch_one(&p).await.unwrap();
    assert_eq!(row_a.3, "active", "默认窗口内 status 仍 active");
    assert!(
        (row_a.2 - expected_end).num_seconds().abs() < 1,
        "retired_after == enabled_at + 24h（容差<1s）：{} vs {}",
        row_a.2,
        expected_end
    );

    // 窗口内回调仍可验（用 A 签名，在 enabled_at + 23h59m 处，ts = clock.now() → 签验通过、载荷非 JSON → 400 PAYLOAD_INVALID，非 401）。
    mc.set(
        DateTime::from_timestamp(
            (t_enabled + Duration::hours(24) - Duration::seconds(60)).timestamp(),
            0,
        )
        .unwrap(),
    );
    let ts_in = mc.now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        "K-A",
        "plat_ka",
        ts_in,
        "nonceinwin001",
        m1c::APIV3_KEY,
        "not-json",
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-in-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "窗口内回调须通过验签进入解密（400 PAYLOAD_INVALID）：{b}"
    );
    assert_eq!(
        b["code"], "PAYMENT_CALLBACK_PAYLOAD_INVALID",
        "绝不能是 401 验签失败"
    );

    // AC-KEYS-07：再发布一次同全量数组（仍不含 K-A）且不修改窗口 → retired_after/rotated_at 不变。
    mc.set(t_enabled + Duration::hours(1));
    let dr4 = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-B", "plat_kb", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr4}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "再次发布：{b}");
    let row_a2: (DateTime<Utc>, DateTime<Utc>) = sqlx::query_as(
        "SELECT rotated_at, retired_after FROM wechat_platform_keys WHERE key_id = 'K-A'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        (row_a2.0, row_a2.1),
        (row_a.1, row_a.2),
        "AC-KEYS-07 已排窗口 key retired_after/rotated_at 不重写"
    );

    // AC-KEYS-05 到期边界：t < enabled_at+24h 通过；t >= enabled_at+24h 401；全程 MockClock 无真实 sleep。
    let exp_t = t_enabled + Duration::hours(24);
    mc.set(DateTime::from_timestamp(exp_t.timestamp() - 1, 0).unwrap());
    let ts1 = mc.now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        "K-A",
        "plat_ka",
        ts1,
        "noncepreexp1",
        m1c::APIV3_KEY,
        "not-json",
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-pre-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "t = end-1s 仍通过验签：{b}");

    mc.set(DateTime::from_timestamp(exp_t.timestamp(), 0).unwrap());
    let ts2 = mc.now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        "K-A",
        "plat_ka",
        ts2,
        "nonceatexp1",
        m1c::APIV3_KEY,
        "not-json",
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-at-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "t >= enabled_at+24h 必须 401：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CALLBACK_SIGNATURE_INVALID");

    // 全表 retired_after 无 NULL、无 infinity（isfinite 全真）。
    let (total, non_finite): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE NOT isfinite(retired_after)) FROM wechat_platform_keys",
    ).fetch_one(&p).await.unwrap();
    assert!(
        total >= 2 && non_finite == 0,
        "retired_after 全部有限非 NULL"
    );
    let _ = (mch_eff, appid_eff, plain_pt, state);
    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_keys_04_retire_window_param_codes_and_extended_window() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let mc = Arc::new(b2b_core::MockClock::new(
        DateTime::from_timestamp(Utc::now().timestamp() - 60, 0).unwrap(),
    ));
    let (router, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "k4",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let dr = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-W1", "plat_kw1", None),
            m1c::pk_item("K-W2", "plat_kw2", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 草稿省略 K-W2 用于测试 retire_window 参数错误与 25h 扩展窗口。
    let dr_omit = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-W1", "plat_kw1", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;

    for (hours, extra_flag, expected_code) in [
        (25, false, "RETIRE_WINDOW_CONFIRM_REQUIRED"),
        (73, true, "RETIRE_WINDOW_OUT_OF_RANGE"),
        (0, false, "RETIRE_WINDOW_OUT_OF_RANGE"),
    ] {
        let ver = m1c::shop_version(&p).await;
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["payment"],
            json!({"payment": dr_omit}),
            ver,
            json!({"retire_window_hours": hours, "extended_retire": extra_flag}),
        )
        .await;
        assert_eq!(
            s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "hours={hours} 应 422：{b}"
        );
        m1c::assert_err_shape(&b, expected_code);
        assert_eq!(m1c::shop_version(&p).await, ver);
        let ra: DateTime<Utc> = sqlx::query_scalar(
            "SELECT retired_after FROM wechat_platform_keys WHERE key_id = 'K-W2'",
        )
        .fetch_one(&p)
        .await
        .unwrap();
        assert!(
            ra > DateTime::from_timestamp(Utc::now().timestamp() + 86400 * 30000, 0).unwrap(),
            "负向分支未改写 retired_after"
        );
    }

    // 最后一种：25h + extended_retire=true → 200 且窗口 = 25h
    let enabled = mc.now();
    let ver = m1c::shop_version(&p).await;
    let (s, _b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_omit}),
        ver,
        json!({"retire_window_hours": 25, "extended_retire": true}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "25h + extended_retire=true 应 200：{b}");
    let ra: DateTime<Utc> =
        sqlx::query_scalar("SELECT retired_after FROM wechat_platform_keys WHERE key_id = 'K-W2'")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        ra,
        enabled + Duration::hours(25),
        "窗口精确等于 enabled_at + 25h"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_keys_06_emergency_retire_inverted_window_check_and_guards() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let mc = Arc::new(b2b_core::MockClock::new(
        DateTime::from_timestamp(Utc::now().timestamp() - 60, 0).unwrap(),
    ));
    let (router, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "k6",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 直接插入非紧急 active 倒置行（retired_after < not_before）→ 23514 拒绝。
    let mut conn = p.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
    let inv_err = sqlx::query(
        "INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, status, not_before, rotated_at, retired_after, emergency_retired) \
         VALUES ('K-INV-RAW', 'pem', 'fp', 'active', now() + interval '2 hours', now(), now() + interval '1 hour', false)",
    )
    .execute(&mut *conn)
    .await
    .expect_err("非紧急 active 倒置行必须被 ck_wpk_window 拒绝");
    assert_eq!(
        inv_err
            .as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.into_owned())
            .as_deref(),
        Some("23514")
    );
    sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();

    // 构造 not_before 晚于 enabled_at（+1h）的合法草稿 key K-EM：先发布 K-EM 本身，再紧急退役它。
    let dr = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-EM", "plat_kem", Some(mc.now() + Duration::hours(1)))
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "未来 not_before 的 K-EM 正常入库：{b}");

    // 无密码 → 422 VALIDATION_FAILED（current_password required）。
    let dr_em = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": []}),
        m1c::payment_secrets(),
    )
    .await;
    let ver0 = m1c::shop_version(&p).await;
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        "/api/v1/admin/settings/publish",
        Some(&token),
        Some(&m1c::idem_key("em-nopw")),
        Some(json!({"groups": ["payment"], "draft_revisions": {"payment": dr_em}, "expected_version": ver0, "attestations": m1c::all_attestations(), "confirm": true, "emergency_retire_key_ids": ["K-EM"]})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "缺密码：{b}");
    m1c::assert_err_shape(&b, "VALIDATION_FAILED");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "current_password", "reason": "required"}))
    );

    // 缺 attestation → 422 ATTESTATION_INVALID。
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_em}),
        ver0,
        json!({"emergency_retire_key_ids": ["K-EM"], "attestations": ["trial_warning_confirmed"]}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "缺 attestation：{b}");
    m1c::assert_err_shape(&b, "ATTESTATION_INVALID");
    let st0: String =
        sqlx::query_scalar("SELECT status FROM wechat_platform_keys WHERE key_id = 'K-EM'")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(st0, "active");

    // 完整强密码 + attestation + emergency_retire_key_ids=[K-EM] → 200；立即 retired、retired_after=enabled_at、emergency_retired=true（CHECK 放行倒置行）。
    let enabled_at = mc.now();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_em}),
        ver0,
        json!({"emergency_retire_key_ids": ["K-EM"]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "紧急退役应 200：{b}");
    let row: (String, DateTime<Utc>, DateTime<Utc>, bool) = sqlx::query_as(
        "SELECT status, not_before, retired_after, emergency_retired FROM wechat_platform_keys WHERE key_id = 'K-EM'",
    ).fetch_one(&p).await.unwrap();
    assert_eq!(row.0, "retired");
    assert!(row.3, "emergency_retired=true");
    assert!(
        (row.2 - enabled_at).num_seconds().abs() < 2,
        "retired_after == enabled_at"
    );
    assert!(
        row.2 < row.1,
        "退役行 retired_after < not_before 倒置落库被 CHECK 放行"
    );

    // 审计含 emergency 列表（after_data.emergency_retire_key_ids == ["K-EM"]）
    let after: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs WHERE action = 'settings.draft.published' AND after_data->'emergency_retire_key_ids' = '[\"K-EM\"]'::jsonb ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&p).await.unwrap();
    assert_eq!(after["emergency_retire_key_ids"], json!(["K-EM"]));

    // 旧签名回调当场 401（旧 key 在紧急退役前窗口外不可签，故另测正常 active 窗口 key 紧急退役后 401）。
    let dr_n = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-EM2", "plat_kem2", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_n}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "新增正常 K-EM2：{b}");
    // 退役前 K-EM2 验签通过
    let ts_ok = mc.now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        "K-EM2",
        "plat_kem2",
        ts_ok,
        "noncekemok",
        m1c::APIV3_KEY,
        "not-json",
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("em2-pre-{}", m1c::run_tag()),
    );
    let (s, _) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "退役前验签通过（400 非 401）");

    let dr_em2 = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": []}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_em2}),
        m1c::shop_version(&p).await,
        json!({"emergency_retire_key_ids": ["K-EM2"]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "紧急退役 K-EM2：{b}");
    let ts_after = mc.now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        "K-EM2",
        "plat_kem2",
        ts_after,
        "noncekemaft",
        m1c::APIV3_KEY,
        "not-json",
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("em2-post-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "紧急退役后旧签名回调当场 401：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CALLBACK_SIGNATURE_INVALID");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
#[allow(clippy::type_complexity)]
async fn ac_keys_08_runtime_dual_condition_table_driven() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let now0 = DateTime::from_timestamp(Utc::now().timestamp() - 600, 0).unwrap();
    let mc = Arc::new(b2b_core::MockClock::new(now0));
    let (router, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;

    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "k8",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // K-RET 预置 status='retired'（窗口未到）；K-SENT/K-WIN 走 E2-D/E2-P 首次发布 active 入库。
    // 三者放进同一草稿数组发布：已有 key 指纹一致跳过 add，K-RET status 非 active 不被移除差集触碰，全部保留原状态。
    let k_ret_pem = m1c::rsa_public_pem("plat_kret");
    let k_ret_fp = b2b_core::settings_config::platform_key_fingerprint(&k_ret_pem).unwrap();
    sqlx::query(
        "INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, status, not_before, rotated_at, retired_after, emergency_retired)          VALUES ('K-RET', $1, $2, 'retired', $3, $4, $5, false)",
    )
    .bind(&k_ret_pem).bind(&k_ret_fp)
    .bind(now0 - Duration::hours(1)).bind(now0 - Duration::hours(2)).bind(now0 + Duration::hours(1))
    .execute(&p).await.unwrap();

    let dr_k8 = save_payment_draft(
        &router,
        &token,
        &p,
        json!({"platform_keys": [
            m1c::pk_item("K-SENT", "plat_ksent", None),
            m1c::pk_item("K-RET", "plat_kret", None),
            m1c::pk_item("K-WIN", "plat_kwin", None)
        ]}),
        m1c::payment_secrets(),
    )
    .await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_k8}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "K-SENT/K-RET/K-WIN 发布：{b}");
    // 给 K-WIN 设置精确 2h 窗口（初始发布为 far-future 哨兵；此处直接 SQL 更新窗口后经 map 组 version 变化触发快照重建）。
    sqlx::query("UPDATE wechat_platform_keys SET not_before = $1, retired_after = CASE WHEN key_id = 'K-SENT' THEN $3 ELSE $2 END, status = 'active' WHERE key_id IN ('K-WIN', 'K-SENT')")
        .bind(now0 - Duration::hours(1)).bind(now0 + Duration::hours(1)).bind(far_future_retired_after())
        .execute(&p).await.unwrap();
    let (_, mdr_k8, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        mdr_k8,
        json!({}),
        json!({"amap_key": "k8-snap-reload-key-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let mdr_k8_new = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": mdr_k8_new}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "快照重建发布：{b}");
    let (st_ret, st_win): (String, String) = (
        sqlx::query_scalar("SELECT status FROM wechat_platform_keys WHERE key_id = 'K-RET'")
            .fetch_one(&p)
            .await
            .unwrap(),
        sqlx::query_scalar("SELECT status FROM wechat_platform_keys WHERE key_id = 'K-WIN'")
            .fetch_one(&p)
            .await
            .unwrap(),
    );
    assert_eq!((st_ret.as_str(), st_win.as_str()), ("retired", "active"));

    // 表驱动：(key_id, label, 时钟时刻, 回调 ts, 期望 HTTP 状态, 期望码或说明)
    // 注意 now0 有秒精度；MockClock 毫秒取整秒避免纳秒误差。
    let cases: Vec<(&str, &str, i64, i64, StatusCode, Option<&str>)> = vec![
        (
            "K-WIN",
            "plat_kwin",
            now0.timestamp(),
            now0.timestamp() - 301,
            StatusCode::UNAUTHORIZED,
            Some("PAYMENT_CALLBACK_SIGNATURE_INVALID"),
        ),
        (
            "K-WIN",
            "plat_kwin",
            now0.timestamp(),
            now0.timestamp() - 300,
            StatusCode::BAD_REQUEST,
            Some("PAYMENT_CALLBACK_PAYLOAD_INVALID"),
        ),
        (
            "K-WIN",
            "plat_kwin",
            now0.timestamp(),
            now0.timestamp() + 300,
            StatusCode::BAD_REQUEST,
            Some("PAYMENT_CALLBACK_PAYLOAD_INVALID"),
        ),
        (
            "K-SENT",
            "plat_ksent",
            now0.timestamp(),
            now0.timestamp() - 300,
            StatusCode::BAD_REQUEST,
            Some("PAYMENT_CALLBACK_PAYLOAD_INVALID"),
        ),
        (
            "K-SENT",
            "plat_ksent",
            now0.timestamp(),
            now0.timestamp() + 300,
            StatusCode::BAD_REQUEST,
            Some("PAYMENT_CALLBACK_PAYLOAD_INVALID"),
        ),
        (
            "K-RET",
            "plat_kret",
            now0.timestamp(),
            now0.timestamp(),
            StatusCode::UNAUTHORIZED,
            Some("PAYMENT_CALLBACK_SIGNATURE_INVALID"),
        ),
    ];
    let mut seq = 0;
    for (kid, label, clock_ts, hdr_ts, expect_st, expect_code) in cases {
        seq += 1;
        mc.set(DateTime::from_timestamp(clock_ts, 0).unwrap());
        let nonce = format!("nonce{:028}", seq);
        let (body, headers) = m1c::build_signed_callback(
            kid,
            label,
            hdr_ts,
            &nonce,
            m1c::APIV3_KEY,
            "not-json",
            "transaction",
            "TRANSACTION.SUCCESS",
            &format!("ev-k8-{seq}-{}", m1c::run_tag()),
        );
        let (s, b) =
            m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
        assert_eq!(
            s, expect_st,
            "case #{seq} {kid} clock={clock_ts} ts={hdr_ts}：{b}"
        );
        if let Some(c) = expect_code {
            assert_eq!(b["code"], c, "case #{seq} code：{b}");
        }
    }

    // 同步断言哨兵值精确为 9999-12-31 23:59:59+00 且 active 行未过期选入逻辑无 'infinity'。
    let ra_sent: DateTime<Utc> = sqlx::query_scalar(
        "SELECT retired_after FROM wechat_platform_keys WHERE key_id = 'K-SENT'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ra_sent, far_future_retired_after());
    assert_eq!(ra_sent.to_rfc3339(), "9999-12-31T23:59:59+00:00");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn apiv3_previous_window_dual_decrypt_reanchor_and_expiry() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let t0 = DateTime::from_timestamp(Utc::now().timestamp() - 30, 0).unwrap();
    let mc = Arc::new(b2b_core::MockClock::new(t0));
    let (router, _state, _t) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "ap3",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 第一次发布：mch=1900001234，appid=wxap3test001? 用 wx0123456789abcdef；online=false 首绑。
    let mut v1 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    v1["platform_keys"] = json!([m1c::pk_item("PK-AP3", "plat_ap3", None)]);
    let (_, dr0, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr0,
        v1,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let dr1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "首绑发布：{b}");

    // E2-D 合同负向：body 不允许 api_v3_key_previous / previous_clear（HTTP 只接受 values 闭集内键）。
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        json!({"wechatpay_api_v3_key_previous": "0123456789abcdef0123456789abcdef"}),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    m1c::assert_err_shape(&b, "REQUEST_FIELD_UNKNOWN");

    // 轮换 1：APIv3 K1 → K2（K2 = APIV3_PREV_KEY），previous_window_hours = 2。
    let k1 = m1c::APIV3_KEY;
    let k2 = m1c::APIV3_PREV_KEY;
    let mut sec2 = m1c::payment_secrets();
    sec2["api_v3_key"] = json!(k2);
    let (_, drr1, _) = m1c::state_group(&p, "payment").await;
    let mut v2 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    v2["platform_keys"] = json!([m1c::pk_item("PK-AP3", "plat_ap3", None)]);
    let (s, b) = m1c::e2d_pass(&router, &token, "payment", drr1, v2, sec2, json!([])).await;
    assert_eq!(s, StatusCode::OK);
    let dr2 = b["draft_revision"].as_i64().unwrap();
    // previous_window_hours 越界（0 / 25）→ 422 RETIRE_WINDOW_OUT_OF_RANGE（实现映射统一窗口范围码）。
    for bad_pw in [0, 25] {
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["payment"],
            json!({"payment": dr2}),
            m1c::shop_version(&p).await,
            json!({"previous_window_hours": bad_pw}),
        )
        .await;
        assert_eq!(b["code"], "RETIRE_WINDOW_OUT_OF_RANGE", "{b}");
        assert_eq!(
            s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "previous_window_hours={bad_pw} 422：{b}"
        );
    }
    // HTTP 禁止 previous_clear
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr2}),
        m1c::shop_version(&p).await,
        json!({"previous_clear": true}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    m1c::assert_err_shape(&b, "REQUEST_FIELD_UNKNOWN");

    let anchor1 = mc.now();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr2}),
        m1c::shop_version(&p).await,
        json!({"previous_window_hours": 2}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 1 发布：{b}");
    let exp1: DateTime<Utc> = sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT apiv3_previous_expires_at FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap()
    .unwrap();
    assert!(
        (exp1 - (anchor1 + Duration::hours(2))).num_seconds().abs() <= 2,
        "apiv3_previous_expires_at = now + 2h"
    );

    // 构造真实订单与支付单用于验证 previous 解密入账闭环。
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    let (oid1, _ono1) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    let pno1 = m1c::seed_payment(
        &p,
        oid1,
        &format!("B2BAP3A{}", m1c::run_tag()),
        "pending",
        1000,
    )
    .await;
    let _ = pno1;
    let otn1: String = sqlx::query_scalar("SELECT out_trade_no FROM payments WHERE order_id = $1")
        .bind(oid1)
        .fetch_one(&p)
        .await
        .unwrap();
    let pt1 = json!({
        "mchid": "1900001234", "appid": "wx0123456789abcdef", "out_trade_no": otn1,
        "transaction_id": "420000AP3PREV1", "trade_state": "SUCCESS", "amount": {"total": 1000}
    })
    .to_string();
    // 窗口内用 K1（旧 key）加密的回调：200 SUCCESS 且真实入账。
    let ts_now = mc.now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        "PK-AP3",
        "plat_ap3",
        ts_now,
        "nonck1win001",
        k1,
        &pt1,
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-k1-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        s,
        StatusCode::OK,
        "窗口内 previous APIv3 K1 回调应成功：{b}"
    );
    assert_eq!(b["code"], "SUCCESS");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM payments WHERE order_id = $1")
            .bind(oid1)
            .fetch_one(&p)
            .await
            .unwrap(),
        "succeeded"
    );

    // 同时 active K2 也能解密入账
    let (oid2, _) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    m1c::seed_payment(
        &p,
        oid2,
        &format!("B2BAP3B{}", m1c::run_tag()),
        "pending",
        1000,
    )
    .await;
    let otn2: String = sqlx::query_scalar("SELECT out_trade_no FROM payments WHERE order_id = $1")
        .bind(oid2)
        .fetch_one(&p)
        .await
        .unwrap();
    let pt2 = json!({"mchid": "1900001234", "appid": "wx0123456789abcdef", "out_trade_no": otn2, "transaction_id": "420000AP3CUR2", "trade_state": "SUCCESS", "amount": {"total": 1000}}).to_string();
    let (body, headers) = m1c::build_signed_callback(
        "PK-AP3",
        "plat_ap3",
        ts_now,
        "nonck2win001",
        k2,
        &pt2,
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-k2-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(s, StatusCode::OK, "active K2 回调成功：{b}");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM payments WHERE order_id = $1")
            .bind(oid2)
            .fetch_one(&p)
            .await
            .unwrap(),
        "succeeded"
    );

    // 窗口内再次轮换（K2 → K3）：previous 覆盖为新上一把 K2，窗口重锚（R3.4.4-4），K1 立即不再解密。
    let k3 = "33345678901234567890123456789012";
    let mut sec3 = m1c::payment_secrets();
    sec3["api_v3_key"] = json!(k3);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        v2_with_pk(&origin),
        sec3,
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 2 草稿：{b}");
    let dr3 = b["draft_revision"].as_i64().unwrap();
    mc.advance(Duration::minutes(30));
    let anchor2 = mc.now();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr3}),
        m1c::shop_version(&p).await,
        json!({"previous_window_hours": 3}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 2 发布：{b}");
    let exp2: DateTime<Utc> = sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT apiv3_previous_expires_at FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap()
    .unwrap();
    assert!(
        (exp2 - (anchor2 + Duration::hours(3))).num_seconds().abs() <= 2,
        "previous_window_expires_at 重锚为新 now + 3h（不是旧窗口）"
    );

    // 无关发布（只发 map）不得重写/顺延 previous 行与到期时间（R3.4.4-5）。
    let prev_ct_before: Vec<u8> = sqlx::query_scalar(
        "SELECT cipher_text FROM app_secrets WHERE name = 'wechatpay_api_v3_key_previous'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    mc.advance(Duration::minutes(10));
    let (_, mdr, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        mdr,
        json!({}),
        json!({"amap_key": "ap3-unrelated-map-key"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let mdr1 = b["draft_revision"].as_i64().unwrap();
    let (s, _b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": mdr1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let prev_ct_after: Vec<u8> = sqlx::query_scalar(
        "SELECT cipher_text FROM app_secrets WHERE name = 'wechatpay_api_v3_key_previous'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let exp2_after: DateTime<Utc> = sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT apiv3_previous_expires_at FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        prev_ct_after, prev_ct_before,
        "无关发布不重写 previous 密文行"
    );
    assert_eq!(exp2_after, exp2, "无关发布不顺延 previous 到期时间");

    // 窗口内 K2（当前 previous）可解密；K1 不可解密；到期后 K2 不再解密。
    // 注意：GCM 解密失败返回 400 PAYLOAD_INVALID，JSON 解析失败也是 400 PAYLOAD_INVALID；
    // 因此用「mchid 故意错配 → 400 IDENTITY_MISMATCH」作为解密成功的唯一判据！
    // 用合法 mchid 配错 appid 不可区分，统一用错误 mchid 构造明文：解密成功→400 IDENTITY_MISMATCH，解密失败→400 PAYLOAD_INVALID。
    let bad_mch_pt = json!({"mchid": "1999999999", "appid": "wx0123456789abcdef", "out_trade_no": "B2BPROBE", "transaction_id": "tx", "trade_state": "SUCCESS", "amount": {"total": 1}}).to_string();

    let sign_probe = |key: &str, label_n: u32, tag: &str| {
        let ts = mc.now().timestamp();
        m1c::build_signed_callback(
            "PK-AP3",
            "plat_ap3",
            ts,
            &format!("{:032}", label_n),
            key,
            &bad_mch_pt,
            "transaction",
            "TRANSACTION.SUCCESS",
            &format!("p-{tag}-{}", m1c::run_tag()),
        )
    };
    let (body, headers) = sign_probe(k2, 1, "inwin-k2");
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        (s, b["code"].clone()),
        (
            StatusCode::BAD_REQUEST,
            json!("PAYMENT_CALLBACK_IDENTITY_MISMATCH")
        ),
        "窗口内 K2 解密成功进入身份比对"
    );

    let (body, headers) = sign_probe(k1, 2, "inwin-k1");
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        (s, b["code"].clone()),
        (
            StatusCode::BAD_REQUEST,
            json!("PAYMENT_CALLBACK_PAYLOAD_INVALID")
        ),
        "二次轮换后 K1 已被覆盖不可解密"
    );

    // 推进到 exp2 之前 1s：K2 仍可解；推进到 exp2 之后 1s：K2 不可解而 K3 可解。
    let delta_pre = (exp2 - mc.now()).num_seconds() - 1;
    assert!(delta_pre > 0);
    mc.advance(Duration::seconds(delta_pre));
    let (body, headers) = sign_probe(k2, 3, "preexp-k2");
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        (s, b["code"].clone()),
        (
            StatusCode::BAD_REQUEST,
            json!("PAYMENT_CALLBACK_IDENTITY_MISMATCH")
        ),
        "exp-1s K2 仍可解"
    );

    mc.advance(Duration::seconds(2));
    assert!(mc.now() > exp2);
    // 过期后触发一次 version 递增的无关发布（强制 rebuild 快照并以工作流 MockClock now 计算 previous 到期）。
    let (_, mdr2, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        mdr2,
        json!({}),
        json!({"amap_key": "ap3-after-exp-rebuild"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let mdr2_new = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": mdr2_new}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "到期后触发快照重建发布：{b}");

    let (body, headers) = sign_probe(k2, 4, "postexp-k2");
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        (s, b["code"].clone()),
        (
            StatusCode::BAD_REQUEST,
            json!("PAYMENT_CALLBACK_PAYLOAD_INVALID")
        ),
        "exp 到期后 previous K2 不再解密（{b}）"
    );

    let (body, headers) = sign_probe(k3, 5, "postexp-k3");
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        (s, b["code"].clone()),
        (
            StatusCode::BAD_REQUEST,
            json!("PAYMENT_CALLBACK_IDENTITY_MISMATCH")
        ),
        "exp 到期后 active K3 仍可解"
    );

    m1c::reset_m1_state(&p).await;
}

fn v2_with_pk(origin: &str) -> Value {
    let mut v = m1c::payment_values("1900001234", "wx0123456789abcdef", false, origin);
    v["platform_keys"] = json!([m1c::pk_item("PK-AP3", "plat_ap3", None)]);
    v
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn b4_emergency_retire_after_regular_window_and_callback_401() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let mc = Arc::new(b2b_core::MockClock::new(
        chrono::DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap(),
    ));
    let (router, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "b4em", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    let k1_id = format!("K1B4{}", &m1c::run_tag()[..8]);
    let k2_id = format!("K2B4{}", &m1c::run_tag()[..8]);
    let pk1 = m1c::pk_item(&k1_id, "plat_b4_k1", Some(mc.now() - Duration::hours(1)));
    let pk2 = m1c::pk_item(&k2_id, "plat_b4_k2", Some(mc.now() - Duration::hours(1)));

    // 1) 初始两 key 发布（均 active，retired_after 为远期）。
    let vals0 = json!({"platform_keys": [pk1.clone(), pk2.clone()]});
    let mut v0 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    for (k, val) in vals0.as_object().unwrap() {
        v0[k] = val.clone();
    }
    let (_, dr0, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr0,
        v0,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "初始草稿：{b}");
    let dr0 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr0}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "初始发布：{b}");
    let ver1 = m1c::shop_version(&p).await;

    // 2) 首次省略 K1（不带 emergency）→ K1 进入常规窗口：status 仍为 active、retired_after 有限期。
    let mut v1 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    v1["platform_keys"] = json!([pk2.clone()]);
    let (_, dr_state, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr_state,
        v1,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "省略草稿：{b}");
    let dr_omit = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_omit}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "常规窗口发布：{b}");
    let ver2 = m1c::shop_version(&p).await;
    assert!(ver2 > ver1);

    let (st1, ret1, em1): (String, DateTime<Utc>, bool) = sqlx::query_as(
        "SELECT status, retired_after, emergency_retired FROM wechat_platform_keys WHERE key_id = $1",
    )
    .bind(&k1_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(st1, "active", "常规窗口内 status 仍为 active");
    assert!(!em1, "常规窗口 emergency_retired=false");
    assert!(
        ret1 > mc.now() && ret1 < far_future_retired_after(),
        "K1 已进入有限期常规窗口：retired_after={ret1}, now={}",
        mc.now()
    );

    // 常规窗口内 K1 签名回调不 401（签名可验；报文 mchid 不符返回 400 IDENTITY_MISMATCH 证明已过验签+解密）。
    let apiv3: String = m1c::payment_secrets()["api_v3_key"]
        .as_str()
        .unwrap()
        .to_owned();
    let bad_pt = json!({
        "mchid": "1999999999", "appid": "wx0123456789abcdef",
        "out_trade_no": "M1TREGWIN", "transaction_id": "TXREGWIN1",
        "trade_state": "SUCCESS", "amount": {"total": 1000},
    })
    .to_string();
    let (body, headers) = m1c::build_signed_callback(
        &k1_id,
        "plat_b4_k1",
        mc.now().timestamp(),
        &format!("nonce-win-{tag}"),
        &apiv3,
        &bad_pt,
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-win-{tag}"),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "常规窗口内 K1 应通过验签与解密（仅 mchid 不符）: status={s} b={b}"
    );
    assert_eq!(b["code"], "PAYMENT_CALLBACK_IDENTITY_MISMATCH", "{b}");

    // 3) 常规窗口后再次省略同一草稿（draft_revision 未变），仅传 emergency_retire_key_ids → K1 立即退役（非 unchanged）。
    mc.advance(Duration::minutes(5));
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_omit}),
        ver2,
        json!({"emergency_retire_key_ids": [k1_id.clone()]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "窗口后紧急退役发布应 200：{b}");
    let ver3 = m1c::shop_version(&p).await;
    assert!(
        ver3 > ver2,
        "B4：实际紧急退役差异必须使 publish 非 unchanged（version {ver2} → {ver3}）"
    );

    let (st2, ret2, em2): (String, DateTime<Utc>, bool) = sqlx::query_as(
        "SELECT status, retired_after, emergency_retired FROM wechat_platform_keys WHERE key_id = $1",
    )
    .bind(&k1_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(st2, "retired", "紧急退役后 status='retired'");
    assert!(em2, "紧急退役后 emergency_retired=true");
    assert!(ret2 <= mc.now(), "retired_after 应为 now（立即生效）");

    // 4) 回调 401。
    let (body2, headers2) = m1c::build_signed_callback(
        &k1_id,
        "plat_b4_k1",
        mc.now().timestamp(),
        &format!("nonce-em-{tag}"),
        &apiv3,
        &bad_pt,
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("ev-em-{tag}"),
    );
    let (s, b) = m1c::post_callback(
        &router,
        "/api/v1/callbacks/wechatpay/order",
        &headers2,
        body2,
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "紧急退役后 K1 回调必须 401：{b}"
    );
    assert_eq!(b["code"], "PAYMENT_CALLBACK_SIGNATURE_INVALID", "{b}");
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn b5_apiv3_previous_expiry_clock_only_cleanup_and_audit() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let mc = Arc::new(b2b_core::MockClock::new(
        chrono::DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap(),
    ));
    let (router, state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "b5pv", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let pk = m1c::pk_item(
        "PK-B5AP3",
        "plat_b5_ap3",
        Some(mc.now() - Duration::hours(1)),
    );

    let k1 = "11145678901234567890123456789012";
    let k2 = "22245678901234567890123456789012";

    // 初始发布 K1 作为 active api_v3_key。
    let mut vals1 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    vals1["platform_keys"] = json!([pk.clone()]);
    let mut sec1 = m1c::payment_secrets();
    sec1["api_v3_key"] = json!(k1);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        vals1,
        sec1,
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "初始 APIv3 草稿：{b}");
    let dr1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "初始 APIv3 发布：{b}");

    // 轮换到 K2 → K1 转入 previous 窗口（2 小时）。
    let mut vals2 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    vals2["platform_keys"] = json!([pk.clone()]);
    let mut sec2 = m1c::payment_secrets();
    sec2["api_v3_key"] = json!(k2);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        vals2,
        sec2,
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 APIv3 草稿：{b}");
    let dr2 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr2}),
        m1c::shop_version(&p).await,
        json!({"previous_window_hours": 2}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 APIv3 发布：{b}");

    let exp: DateTime<Utc> = sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT apiv3_previous_expires_at FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap()
    .expect("已写入 previous 窗口到期时间");

    let bad_mch_pt = json!({
        "mchid": "1999999999", "appid": "wx0123456789abcdef",
        "out_trade_no": "M1TB5OLD", "transaction_id": "TXB5OLD1",
        "trade_state": "SUCCESS", "amount": {"total": 1000},
    })
    .to_string();

    let old_key_callback = |nonce_sfx: &str| {
        let router = router.clone();
        let mc = mc.clone();
        let pt = bad_mch_pt.clone();
        let sfx = nonce_sfx.to_owned();
        async move {
            let (body, headers) = m1c::build_signed_callback(
                "PK-B5AP3",
                "plat_b5_ap3",
                mc.now().timestamp(),
                &format!("nonce-b5-{sfx}"),
                k1,
                &pt,
                "transaction",
                "TRANSACTION.SUCCESS",
                &format!("ev-b5-{sfx}"),
            );
            m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await
        }
    };

    // 到期前：K1 仍可解密（mchid 不符 → IDENTITY_MISMATCH）。
    let (s, b) = old_key_callback("before").await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "窗口内 K1 应可解密：{b}");
    assert_eq!(b["code"], "PAYMENT_CALLBACK_IDENTITY_MISMATCH", "{b}");

    let ver_before_expire = m1c::shop_version(&p).await;
    let prev_rows_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app_secrets WHERE name = 'wechatpay_api_v3_key_previous'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(prev_rows_before, 1);

    // 仅推进时钟到到期之后（不做任何 version 递增 / 发布）。
    mc.advance(Duration::seconds(
        (exp.timestamp() - mc.now().timestamp()) + 5,
    ));

    // 解密路径即刻拒绝 previous key（依赖 decrypt_lease now < exp，无需 version 递增）。
    let (s, b) = old_key_callback("at-exp").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        b["code"], "PAYMENT_CALLBACK_PAYLOAD_INVALID",
        "到期（now >= exp）K1 即使未清理未递增 version 也不得解密：{b}"
    );
    assert_eq!(
        m1c::shop_version(&p).await,
        ver_before_expire,
        "推进时钟本身不改变 version"
    );

    // 后台周期同步路径（ConfigSnapshotSync::sync_now）执行 DB 清理 + secret.cleared 审计且不递增 version。
    let sync_port = state
        .snapshot_sync_port()
        .expect("AppState 已装配 ConfigSnapshotSync");
    sync_port.sync_now().await.expect("后台周期同步成功");

    assert_eq!(
        m1c::shop_version(&p).await,
        ver_before_expire,
        "B5：到期清理不得递增 config version"
    );
    let prev_rows_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app_secrets WHERE name = 'wechatpay_api_v3_key_previous'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(prev_rows_after, 0, "到期后 DB previous 密文行必须删除");
    let exp_after: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT apiv3_previous_expires_at FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert!(
        exp_after.is_none(),
        "到期后 shop_settings.apiv3_previous_expires_at 清空为 NULL"
    );
    assert!(
        state
            .settings_snapshot_holder()
            .current()
            .payment
            .apiv3_previous_key
            .is_none(),
        "内存快照 holder 中 previous key 同步清空"
    );

    let (cnt_audit, sample): (i64, Option<Value>) = (
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE action = 'secret.cleared' AND after_data->>'name' = 'wechatpay_api_v3_key_previous' AND after_data->>'reason_code' = 'previous_window_expired'",
        )
        .fetch_one(&p)
        .await
        .unwrap(),
        sqlx::query_scalar(
            "SELECT after_data FROM audit_logs WHERE action = 'secret.cleared' AND after_data->>'name' = 'wechatpay_api_v3_key_previous' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&p)
        .await
        .ok(),
    );
    assert!(
        cnt_audit >= 1,
        "必须写入 reason_code=previous_window_expired 的 secret.cleared 审计"
    );
    let sample = sample.unwrap();
    assert_eq!(sample["schema_version"], 1);

    // 清理后再次以 K1 回调仍不可解，且不重复写清理审计（幂等）。
    let (s, b) = old_key_callback("after-clean").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(b["code"], "PAYMENT_CALLBACK_PAYLOAD_INVALID");
    sync_port.sync_throttled().await.expect("轻量路径同步成功");
    let cnt_audit_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'secret.cleared' AND after_data->>'name' = 'wechatpay_api_v3_key_previous' AND after_data->>'reason_code' = 'previous_window_expired'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(cnt_audit, cnt_audit_after, "重复同步不重复产生过期清理审计");
}

/// N1 并发回归：多业务事务走 `sync_throttled_with_tx`（shop_payment_methods）同时并发
/// E2-P APIv3 轮换与后台清理，断言无 40P01/25P02 传导、业务事务不中断、不重复写 `secret.cleared`。
#[tokio::test]
#[ignore = "需要真实数据库"]
async fn b5_n1_concurrent_shop_payment_methods_rotation_cleanup_no_tx_abort() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let mc = Arc::new(b2b_core::MockClock::new(
        chrono::DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap(),
    ));
    let (router, state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        Some(mc.clone()),
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "n1cc", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let cust = m1c::seed_customer(&p, &tag, "approved", true).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let pk = m1c::pk_item("PK-N1CC", "plat_n1_cc", Some(mc.now() - Duration::hours(1)));
    let sync_port = state
        .snapshot_sync_port()
        .expect("AppState 已装配 ConfigSnapshotSync");

    // 初始发布 K1，再轮换到 K2 形成 1 小时 previous 窗口。
    let mut vals1 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    vals1["platform_keys"] = json!([pk.clone()]);
    let mut sec1 = m1c::payment_secrets();
    sec1["api_v3_key"] = json!("11145678901234567890123456789012");
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        vals1,
        sec1,
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "初始 E2-D：{b}");
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": b["draft_revision"]}),
        m1c::shop_version(&p).await,
        json!({"previous_window_hours": 1}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "初始 E2-P：{b}");

    let mut vals2 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    vals2["platform_keys"] = json!([pk.clone()]);
    let mut sec2 = m1c::payment_secrets();
    sec2["api_v3_key"] = json!("22245678901234567890123456789012");
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        vals2,
        sec2,
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 E2-D：{b}");
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": b["draft_revision"]}),
        m1c::shop_version(&p).await,
        json!({"previous_window_hours": 1}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "轮换 E2-P：{b}");

    let start_max_id: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM audit_logs")
        .fetch_one(&p)
        .await
        .unwrap();
    let cleared_sql = "SELECT count(*) FROM audit_logs WHERE id > $1 AND action = 'secret.cleared' AND after_data->>'name' = 'wechatpay_api_v3_key_previous' AND after_data->>'reason_code' = 'previous_window_expired'";

    // ---- 段 A：previous 已到期，并发后台清理 + 并发业务事务只读同步 ----
    let exp: DateTime<Utc> =
        sqlx::query_scalar("SELECT apiv3_previous_expires_at FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    mc.advance(Duration::seconds((exp - mc.now()).num_seconds() + 5));

    let biz_errors_a: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut set_a = tokio::task::JoinSet::new();
    for _ in 0..6 {
        let sync_port = Arc::clone(&sync_port);
        set_a.spawn(async move {
            for _ in 0..10 {
                if let Err(err) = sync_port.sync_now().await {
                    return Err(format!("sync_now 失败: {err}"));
                }
            }
            Ok(())
        });
    }
    for _ in 0..8 {
        let workflow = state.customer_admin_workflow();
        let errs = Arc::clone(&biz_errors_a);
        let cust_id = b2b_core::CustomerId::new(cust.customer_id);
        set_a.spawn(async move {
            for _ in 0..30 {
                if let Err(err) = workflow.effective_payment_methods(cust_id).await {
                    errs.lock().unwrap().push(format!("{err:?}"));
                }
            }
            Ok(())
        });
    }
    while let Some(joined) = set_a.join_next().await {
        joined
            .expect("段 A 任务不得 panic")
            .expect("段 A 清理任务必须全部成功");
    }
    let biz_a = biz_errors_a.lock().unwrap().clone();
    assert!(biz_a.is_empty(), "段 A 业务事务不得报错：{biz_a:?}");

    let cleared_a: i64 = sqlx::query_scalar(cleared_sql)
        .bind(start_max_id)
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(
        cleared_a, 1,
        "段 A 并发清理同一到期窗口只写 1 条 secret.cleared"
    );
    let prev_rows_a: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app_secrets WHERE name = 'wechatpay_api_v3_key_previous'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(prev_rows_a, 0);

    // ---- 段 B：业务事务 + 并发 E2-P 轮换 + 并发后台清理三方同时运行，时钟持续推进 ----
    let phase_b_marker: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM audit_logs")
        .fetch_one(&p)
        .await
        .unwrap();
    let stop_clock = Arc::new(AtomicBool::new(false));
    let key_seq = Arc::new(AtomicUsize::new(1));
    let biz_errors_b: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let bad_codes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let success_rotations = Arc::new(AtomicUsize::new(0));

    let clock_driver = {
        let mc = Arc::clone(&mc);
        let stop = Arc::clone(&stop_clock);
        tokio::spawn(async move {
            while !stop.load(Ordering::SeqCst) {
                mc.advance(Duration::minutes(20));
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
    };

    let mut set_b = tokio::task::JoinSet::new();
    for _ in 0..6 {
        let workflow = state.customer_admin_workflow();
        let errs = Arc::clone(&biz_errors_b);
        let cust_id = b2b_core::CustomerId::new(cust.customer_id);
        set_b.spawn(async move {
            for _ in 0..35 {
                if let Err(err) = workflow.effective_payment_methods(cust_id).await {
                    errs.lock().unwrap().push(format!("{err:?}"));
                }
                tokio::task::yield_now().await;
            }
        });
    }
    for _ in 0..3 {
        let sync_port = Arc::clone(&sync_port);
        let errs = Arc::clone(&bad_codes);
        set_b.spawn(async move {
            for _ in 0..25 {
                if let Err(err) = sync_port.sync_now().await {
                    errs.lock().unwrap().push(format!("cleaner: {err}"));
                }
                tokio::task::yield_now().await;
            }
        });
    }
    // 仅串行化「E2-D 写草稿 + E2-P 发布」这一对共享 payment 草稿的 CAS 步骤，避免轮换 worker 互相覆盖草稿造成纯 CAS 饥饿；
    // 轮换仍与 6 路业务事务（sync_throttled_with_tx）及 3 路后台清理完全并发执行。
    let rot_lock = Arc::new(tokio::sync::Mutex::new(()));
    let rot_samples: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    for _ in 0..3 {
        let router = router.clone();
        let token = token.clone();
        let p = p.clone();
        let origin = origin.clone();
        let pk = pk.clone();
        let ok_count = Arc::clone(&success_rotations);
        let key_seq = Arc::clone(&key_seq);
        let samples = Arc::clone(&rot_samples);
        let rot_lock = Arc::clone(&rot_lock);
        set_b.spawn(async move {
            let mut local_ok = 0usize;
            let mut local_attempts = 0usize;
            for _attempt in 0..30 {
                if local_ok >= 4 {
                    break;
                }
                local_attempts += 1;
                let _rot_guard = rot_lock.lock().await;
                let seq = key_seq.fetch_add(1, Ordering::SeqCst);
                let new_key = format!("{:032}", 50_000 + seq);
                let (_, dr, _) = m1c::state_group(&p, "payment").await;
                let mut vals =
                    m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
                vals["platform_keys"] = json!([pk.clone()]);
                let mut sec = m1c::payment_secrets();
                sec["api_v3_key"] = json!(new_key);
                let (sd, bd) =
                    m1c::e2d_pass(&router, &token, "payment", dr, vals, sec, json!([])).await;
                if sd != StatusCode::OK {
                    let text = format!("{bd}");
                    assert!(
                        !text.contains("40P01") && !text.contains("25P02"),
                        "E2-D 不得出现死锁/事务 aborted：{text}"
                    );
                    samples
                        .lock()
                        .unwrap()
                        .push(format!("e2d status={sd} body={text}"));
                    continue;
                }
                let dr_new = bd["draft_revision"].as_i64().unwrap_or(dr + 1);
                let ver = m1c::shop_version(&p).await;
                let (sp, bp) = m1c::e2p(
                    &router,
                    &token,
                    &["payment"],
                    json!({"payment": dr_new}),
                    ver,
                    json!({"previous_window_hours": 1}),
                )
                .await;
                drop(_rot_guard);
                if sp == StatusCode::OK {
                    local_ok += 1;
                    ok_count.fetch_add(1, Ordering::SeqCst);
                } else {
                    let text = format!("{bp}");
                    assert!(
                        !text.contains("40P01") && !text.contains("25P02"),
                        "E2-P 不得出现死锁/事务 aborted：{text}"
                    );
                    samples
                        .lock()
                        .unwrap()
                        .push(format!("e2p status={sp} body={text}"));
                }
            }
            assert!(
                local_ok >= 2,
                "轮换 worker 成功次数过少：{local_ok} attempts={local_attempts} samples={:?}",
                samples.lock().unwrap()
            );
        });
    }

    while let Some(joined) = set_b.join_next().await {
        joined.expect("段 B 任务不得 panic");
    }
    stop_clock.store(true, Ordering::SeqCst);
    clock_driver.await.expect("时钟驱动任务不得 panic");

    let biz_b = biz_errors_b.lock().unwrap().clone();
    assert!(
        biz_b.is_empty(),
        "段 B 业务事务不得出现任何错误（含 40P01/25P02/池超时）：{biz_b:?}"
    );
    let cleaner_errs = bad_codes.lock().unwrap().clone();
    assert!(
        cleaner_errs.is_empty(),
        "后台清理任务不得出现 40P01/25P02/死锁错误：{cleaner_errs:?}"
    );

    let total_ok_rotations = success_rotations.load(Ordering::SeqCst) as i64;
    assert!(
        total_ok_rotations >= 6,
        "段 B 至少完成 6 次成功轮换：{total_ok_rotations}"
    );
    let cleared_b: i64 = sqlx::query_scalar(cleared_sql)
        .bind(phase_b_marker)
        .fetch_one(&p)
        .await
        .unwrap();
    assert!(
        cleared_b >= 1,
        "段 B 时钟持续推进，后台清理确实清到了过期 previous 窗口"
    );
    assert!(
        cleared_b <= total_ok_rotations,
        "段 B 产生的 previous 窗口数 {total_ok_rotations} 不得少于清理审计数 {cleared_b}（无重复清理审计）"
    );

    // 业务事务最终再跑一轮确认完全健康，无残留 aborted/锁异常。
    let final_methods = state
        .customer_admin_workflow()
        .effective_payment_methods(b2b_core::CustomerId::new(cust.customer_id))
        .await;
    assert!(
        final_methods.is_ok(),
        "最终业务事务读取正常：{:?}",
        final_methods.err()
    );
}
