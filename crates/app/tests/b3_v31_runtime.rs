//! 运行时快照消费、四象限/出站熔断/渠道关闭对照、支付门禁矩阵、幂等 TTL 与 V4-A 能力键测试。

mod m1_test_common;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use b2b_core::settings_config::{SourceMode, WriteFenceMode};
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use m1_test_common as m1c;

const TEST_MCH: &str = "1900001234";
const TEST_APPID: &str = "wx0123456789abcdef";

async fn build_rt_router(
    fence: WriteFenceMode,
    breaker_on: bool,
    env_defaults: b2b_modules::settings_config::EnvLeaseDefaults,
    dynamic_gw: bool,
    mc: Option<Arc<b2b_core::MockClock>>,
) -> (Router, b2b_app::AppState, Option<Arc<m1c::MockTransport>>) {
    m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        fence,
        breaker_on,
        env_defaults,
        dynamic_gw,
        mc,
    )
    .await
}

fn pay_vals(mch: &str, appid: &str, online: bool) -> Value {
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let mut v = m1c::payment_values(mch, appid, online, &origin);
    v["platform_keys"] = json!([m1c::pk_item("PK-RT1", "plat_rt1", None)]);
    v
}

async fn pub_pay(router: &Router, token: &str, p: &sqlx::PgPool, vals: Value) -> i64 {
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
    assert_eq!(s, StatusCode::OK, "payment E2-D：{b}");
    let ndr = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        router,
        token,
        &["payment"],
        json!({"payment": ndr}),
        m1c::shop_version(p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "payment E2-P：{b}");
    b["config_version"].as_i64().unwrap()
}

async fn pub_mini(
    router: &Router,
    token: &str,
    p: &sqlx::PgPool,
    vals: Value,
    secrets: Value,
    clears: Value,
) -> i64 {
    let (_, dr, _) = m1c::state_group(p, "miniprogram").await;
    let (s, b) = m1c::e2d_pass(router, token, "miniprogram", dr, vals, secrets, clears).await;
    assert_eq!(s, StatusCode::OK, "miniprogram E2-D：{b}");
    let ndr = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        router,
        token,
        &["miniprogram"],
        json!({"miniprogram": ndr}),
        m1c::shop_version(p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "miniprogram E2-P：{b}");
    b["config_version"].as_i64().unwrap()
}

async fn prep_ready_shop_and_customer(
    router: &Router,
    token: &str,
    p: &sqlx::PgPool,
) -> m1c::CustomerFx {
    // 首绑须 online=false；首绑完成后再开店铺在线开关。
    pub_pay(router, token, p, pay_vals(TEST_MCH, TEST_APPID, false)).await;
    pub_pay(router, token, p, pay_vals(TEST_MCH, TEST_APPID, true)).await;
    let cust = m1c::seed_customer(p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = true WHERE id = $1")
        .bind(cust.customer_id)
        .execute(p)
        .await
        .unwrap();
    m1c::add_openid_binding(
        p,
        &cust,
        TEST_APPID,
        &format!("ort_openid_{}", m1c::run_tag()),
    )
    .await;
    cust
}

async fn prepay_order(
    router: &Router,
    cust_token: &str,
    order_no: &str,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    m1c::send_raw(
        router,
        axum::http::Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        Some(cust_token),
        Some(&m1c::idem_key("prep")),
        &[],
        None,
    )
    .await
}

#[test]
fn ac_snap03_runtime_modules_have_no_bypass_config_table_reads() {
    // AC-SNAP-03：运行时模块与用例层零直读 shop_settings/app_secrets/wechat_platform_keys；
    // customers.rs 的 shop_payment_methods 旁路已删除。
    let crates_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let mut files = Vec::new();
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
                out.push(p);
            }
        }
    }
    walk(
        &std::path::Path::new(crates_dir).join("workflows/src"),
        &mut files,
    );
    walk(
        &std::path::Path::new(crates_dir).join("modules/src"),
        &mut files,
    );
    let pat1 = ["FROM ", "shop_settings"].concat();
    let pat2 = ["FROM ", "app_secrets"].concat();
    let pat3 = ["FROM ", "wechat_platform_keys"].concat();
    for f in &files {
        let txt = std::fs::read_to_string(f).unwrap();
        assert!(
            !txt.contains(&pat1) && !txt.contains(&pat2) && !txt.contains(&pat3),
            "运行时模块 {} 不得直读配置表",
            f.display()
        );
    }

    // adapters repositories 中只允许快照仓库/管理读侧/非支付配置仓库出现这些 SQL，customers.rs 绝对禁止。
    let mut repo_files = Vec::new();
    walk(
        &std::path::Path::new(crates_dir).join("adapters/src/repositories"),
        &mut repo_files,
    );
    let allowed = ["settings_config.rs", "settings.rs", "delivery_notes.rs"];
    for f in &repo_files {
        let txt = std::fs::read_to_string(f).unwrap();
        if txt.contains(&pat1) || txt.contains(&pat2) || txt.contains(&pat3) {
            let name = f.file_name().unwrap().to_str().unwrap();
            assert!(
                allowed.contains(&name),
                "非白名单仓库 {name} 出现配置表直读 SQL"
            );
        }
    }
    let cust_repo = std::fs::read_to_string(
        std::path::Path::new(crates_dir).join("adapters/src/repositories/customers.rs"),
    )
    .unwrap();
    assert!(
        !cust_repo.contains("fn shop_payment_methods"),
        "PgCustomers 不覆写 shop_payment_methods（trait 默认返回禁旁路错误）"
    );
    let mod_cust =
        std::fs::read_to_string(std::path::Path::new(crates_dir).join("modules/src/customer.rs"))
            .unwrap();
    assert!(
        mod_cust.contains("shop payment switches must be read from ConfigSnapshot"),
        "trait 默认禁直读兜底在案"
    );
    assert!(
        mod_cust.contains("online: snap.payment.online_pay_enabled"),
        "shop_payment_methods 从快照读取 online 开关"
    );
    assert!(!cust_repo.contains(&pat1) && !cust_repo.contains(&pat2) && !cust_repo.contains(&pat3));
}

#[test]
fn ac_v4a_01_capability_key_pcre_lookbehind_equivalent_static_guard() {
    // AC-V4A-01：等价 PCRE 后行否定检查——任何能力键出现处紧邻前缀必为 wechat_login_。
    let crates_dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
    let mut files = Vec::new();
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
                out.push(p);
            }
        }
    }
    walk(crates_dir, &mut files);
    let target = ["v4a_login", "_ready"].concat();
    let required_prefix = ["wechat_login", "_"].concat();
    for f in &files {
        let txt = std::fs::read_to_string(f).unwrap();
        let mut rest = txt.as_str();
        while let Some(pos) = rest.find(&target) {
            let before = &rest[..pos];
            assert!(
                before.ends_with(&required_prefix),
                "出现未加 wechat_login_ 前缀的旧能力键名：{}（上下文：{}）",
                f.display(),
                before
                    .chars()
                    .rev()
                    .take(30)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>()
            );
            rest = &rest[pos + target.len()..];
        }
    }
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_v4a_01_02_capabilities_e7_e1_and_mini_ready_matrix() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, _) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), true, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "v4a12",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 组合 1：app_id 空 & secret 无 → false
    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/capabilities", &token).await;
    assert_eq!(s, StatusCode::OK, "E7：{b}");
    assert!(b["capabilities"]["wechat_login_v4a_ready"].is_boolean());
    assert!(b["capabilities"].get("sun_code_ready").is_some());
    assert_eq!(
        b["capabilities"]["wechat_login_v4a_ready"], false,
        "app_id 空 & secret 无 → false"
    );
    assert!(
        !state
            .settings_snapshot_holder()
            .current()
            .capabilities
            .wechat_login_v4a_ready
    );

    // 组合 2：app_id 空 & secret 有 → false（纯配置推导，不外呼）
    pub_mini(
        &router,
        &token,
        &p,
        json!({}),
        json!({"app_secret": "0123456789abcdef0123456789ABCD01"}),
        json!([]),
    )
    .await;
    let (s, e7) = m1c::get(&router, "/api/v1/admin/settings/capabilities", &token).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        e7["capabilities"]["wechat_login_v4a_ready"], false,
        "app_id 空但 secret 有 → false"
    );

    // 组合 3：app_id 有 & secret 有 → true
    pub_mini(
        &router,
        &token,
        &p,
        json!({"miniprogram_app_id": "wx0123456789abcdef"}),
        json!({}),
        json!([]),
    )
    .await;
    let (s, e7) = m1c::get(&router, "/api/v1/admin/settings/capabilities", &token).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        e7["capabilities"]["wechat_login_v4a_ready"], true,
        "app_id + secret 齐备 → true"
    );
    assert!(
        state
            .settings_snapshot_holder()
            .current()
            .capabilities
            .wechat_login_v4a_ready
    );

    // E1 响应检查：miniprogram.app_id 与 app_secret_state 反映配置，且不含未加前缀的旧能力键名。
    let (s, e1) = m1c::get(&router, "/api/v1/admin/settings/state", &token).await;
    assert_eq!(s, StatusCode::OK, "E1：{e1}");
    assert_eq!(e1["miniprogram"]["app_id"], "wx0123456789abcdef");
    assert_eq!(e1["miniprogram"]["app_secret_state"]["configured"], true);
    let bare = ["v4a_login", "_ready"].concat();
    let s_txt = e1.to_string();
    for (pos, _) in s_txt.match_indices(&bare) {
        assert!(
            s_txt[..pos].ends_with("wechat_login_"),
            "E1 出现未加前缀能力键名"
        );
    }

    // 补充组合：app_id 非空 & secret 被清空缺省 → false
    pub_mini(
        &router,
        &token,
        &p,
        json!({}),
        json!({}),
        json!(["app_secret_clear"]),
    )
    .await;
    let (_, e7c) = m1c::get(&router, "/api/v1/admin/settings/capabilities", &token).await;
    assert_eq!(
        e7c["capabilities"]["wechat_login_v4a_ready"], false,
        "app_id 非空但 secret 被清空 → false"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap_04_revert_env_snapshot_lease_from_env_and_online_false() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let env_d = m1c::test_env_defaults();
    // 注意 with_config_center_settings 的 breaker_on=false 读取 F2 fence；E2-V 用 F2=fence? F2 off 亦可调用 E2-V。
    let (router, state, _) =
        build_rt_router(WriteFenceMode::Off, false, env_d.clone(), true, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "s4",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 先在 DB 发布不同 mch_id（首绑前 source_mode=db）以制造 DB 与 env 不同值，再 E2-V 切回 env。
    let ver0 = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2v(&router, &token, json!({"expected_version": ver0, "reason_code": "rollback_image", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK, "E2-V：{b}");

    let snap = state.settings_snapshot_holder().current();
    assert_eq!(
        snap.source_mode,
        SourceMode::Env,
        "快照 source_mode 必须为 Env"
    );
    assert_eq!(snap.payment.mch_id, env_d.mch_id, "lease mchid 来自 env");
    assert_eq!(
        snap.payment.mch_serial_no, env_d.mch_serial_no,
        "serial 来自 env"
    );
    assert_eq!(snap.payment.effective_appid, env_d.effective_appid);
    assert!(
        !snap.payment.online_pay_enabled,
        "env 来源 online_pay_enabled 恒 false（R3.4.5）"
    );
    assert_eq!(
        snap.payment.apiv3_key.as_ref().map(|k| k.as_str()),
        Some(m1c::APIV3_KEY),
        "apiv3 来自 env"
    );
    let pk_pem = snap
        .payment
        .mch_private_key_pem
        .as_ref()
        .map(|k| k.as_str())
        .unwrap_or("");
    assert!(pk_pem.contains("PRIVATE KEY"), "私钥来自 env");
    // Debug 输出不含秘密（AC-DEBUG-01）
    let dbg = format!("{:?}", snap);
    assert!(
        dbg.contains("<redacted>"),
        "ConfigSnapshot Debug 含 <redacted>"
    );
    assert!(!dbg.contains(m1c::APIV3_KEY), "Debug 不泄漏 APIv3");
    assert!(!dbg.contains("PRIVATE KEY"), "Debug 不泄漏私钥");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb05_02_idempotency_expired_reexec_and_unexpired_replay() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _, _) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), false, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "rb52",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 先保存同一秘密值一次，再对同内容保存（unchanged=true 不递增 draft_revision），使重放重执行时 CAS 仍可通过并返回 200。
    let (_, dr0, _) = m1c::state_group(&p, "map").await;
    let (s, _) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr0,
        json!({}),
        json!({"amap_key": "rb52-amap-key-same-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, dr_same, _) = m1c::state_group(&p, "map").await;

    let key1 = m1c::idem_key("rb52-k1");
    let body1 = json!({"expected_draft_revision": dr_same, "values": {}, "secrets": {"amap_key": "rb52-amap-key-same-1"}, "clear": [], "clears": [], "confirm": true, "current_password": m1c::PASSWORD});
    // 使用 e2d_pass 同构 body 但指定固定 Idempotency-Key
    let mut clean_body1 = body1.clone();
    clean_body1.as_object_mut().unwrap().remove("clear");
    let (s1, _, b1) = m1c::send_raw(
        &router,
        axum::http::Method::PUT,
        "/api/v1/admin/settings/drafts/map",
        Some(&token),
        Some(&key1),
        &[],
        Some(serde_json::to_vec(&clean_body1).unwrap()),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "首次写 200：{b1}");

    let (created0, _exp0, rc0, rb0): (chrono::DateTime<Utc>, chrono::DateTime<Utc>, i32, Value) = sqlx::query_as(
        "SELECT created_at, expires_at, response_code, response_body FROM idempotency_keys WHERE key = $1 ORDER BY created_at DESC LIMIT 1",
    ).bind(&key1).fetch_one(&p).await.unwrap();
    assert_eq!(rc0, 200);
    assert_eq!(rb0, b1);

    // 1) 未过期重放（expires_at = now()+1h 模拟）→ 返回首次 response_code/body，且 expires_at 不被顺延。
    sqlx::query(
        "UPDATE idempotency_keys SET expires_at = now() + interval '1 hour' WHERE key = $1",
    )
    .bind(&key1)
    .execute(&p)
    .await
    .unwrap();
    let (_, exp_1h, _, _): (chrono::DateTime<Utc>, chrono::DateTime<Utc>, i32, Value) = sqlx::query_as(
        "SELECT created_at, expires_at, response_code, response_body FROM idempotency_keys WHERE key = $1",
    ).bind(&key1).fetch_one(&p).await.unwrap();
    let (sr, _, br) = m1c::send_raw(
        &router,
        axum::http::Method::PUT,
        "/api/v1/admin/settings/drafts/map",
        Some(&token),
        Some(&key1),
        &[],
        Some(serde_json::to_vec(&clean_body1).unwrap()),
    )
    .await;
    assert_eq!(sr, StatusCode::OK);
    assert_eq!(br, rb0, "未过期重放返回首次响应体");
    let exp_after_replay: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT expires_at FROM idempotency_keys WHERE key = $1")
            .bind(&key1)
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(exp_after_replay, exp_1h, "未过期重放不刷新 expires_at");

    // 2) 同键不同 body → 409 IDEMPOTENCY_KEY_REUSED，不执行业务（AC-RB05-03 前半）。
    let mut other_body = clean_body1.clone();
    other_body["secrets"] = json!({"amap_key": "rb52-different-secret-999"});
    let (_, dr_before_reuse, _) = m1c::state_group(&p, "map").await;
    let (s, _, b) = m1c::send_raw(
        &router,
        axum::http::Method::PUT,
        "/api/v1/admin/settings/drafts/map",
        Some(&token),
        Some(&key1),
        &[],
        Some(serde_json::to_vec(&other_body).unwrap()),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "同键不同 body 409：{b}");
    m1c::assert_err_shape(&b, "IDEMPOTENCY_KEY_REUSED");
    assert_eq!(
        m1c::state_group(&p, "map").await.1,
        dr_before_reuse,
        "409 不执行业务不递增 draft_revision"
    );

    // 3) 过期记录（expires_at = now()-1s，不改 created_at）→ 被清理并重新执行用例。
    sqlx::query(
        "UPDATE idempotency_keys SET expires_at = now() - interval '1 second' WHERE key = $1",
    )
    .bind(&key1)
    .execute(&p)
    .await
    .unwrap();
    let created_before_exp: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT created_at FROM idempotency_keys WHERE key = $1")
            .bind(&key1)
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        created_before_exp, created0,
        "测试构造过期时未修改 created_at"
    );
    let (s2, _, b2) = m1c::send_raw(
        &router,
        axum::http::Method::PUT,
        "/api/v1/admin/settings/drafts/map",
        Some(&token),
        Some(&key1),
        &[],
        Some(serde_json::to_vec(&clean_body1).unwrap()),
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "过期记录重新执行用例应成功：{b2}");
    let new_exp: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT expires_at FROM idempotency_keys WHERE key = $1 AND response_code = 200 ORDER BY created_at DESC LIMIT 1").bind(&key1).fetch_one(&p).await.unwrap();
    assert!(
        new_exp > Utc::now() + Duration::hours(23) && new_exp > exp_1h,
        "过期 claim 被清理并重新写入未来 24h expires_at：{new_exp}（旧 1h={exp_1h}）"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb05_03_password_attempts_rate_limit_and_clear_counter_and_staff_login_401() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _, _) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), false, None).await;
    let tag = m1c::run_tag();

    // 第 1 次缺密码 → 422 required（独立 Staff 不干扰后续错误计数）
    let s_req = m1c::seed_staff(
        &p,
        &tag,
        "reqpw",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let t_req = m1c::login_staff(&router, &s_req.login_name, m1c::PASSWORD).await;
    let (s, b) = m1c::call(&router, axum::http::Method::PUT, "/api/v1/admin/settings/drafts/map", Some(&t_req), Some(&m1c::idem_key("pwreq")), Some(json!({"expected_draft_revision": 1, "values": {}, "secrets": {}, "clears": [], "confirm": true}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "缺密码 422：{b}");
    m1c::assert_err_shape(&b, "VALIDATION_FAILED");
    assert_eq!(
        b["details"],
        json!([{"field": "current_password", "reason": "required"}])
    );

    // 连续 10 次错密码 → 全部 422 incorrect（两键、无 index）；第 11 次 → 429 RATE_LIMITED + Retry-After；不写幂等 claim。
    let s_bad = m1c::seed_staff(
        &p,
        &tag,
        "badpw",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let t_bad = m1c::login_staff(&router, &s_bad.login_name, m1c::PASSWORD).await;
    let mut idem_keys = Vec::new();
    for i in 1..=10 {
        let k = m1c::idem_key(&format!("badpw{i}"));
        idem_keys.push(k.clone());
        let (s, _, b) = m1c::send_raw(&router, axum::http::Method::PUT, "/api/v1/admin/settings/drafts/map", Some(&t_bad), Some(&k), &[], Some(serde_json::to_vec(&json!({"expected_draft_revision": 1, "values": {}, "secrets": {}, "clears": [], "confirm": true, "current_password": format!("wrong-pw-{i}")})).unwrap())).await;
        assert_eq!(
            s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "第 {i} 次错密码 422：{b}"
        );
        assert_eq!(b["code"], "VALIDATION_FAILED");
        assert_eq!(
            b["details"],
            json!([{"field": "current_password", "reason": "incorrect"}])
        );
        assert!(
            b["details"][0].get("index").is_none(),
            "details 无 index 键"
        );
    }
    let k11 = m1c::idem_key("badpw11");
    idem_keys.push(k11.clone());
    let (s, h11, b11) = m1c::send_raw(&router, axum::http::Method::PUT, "/api/v1/admin/settings/drafts/map", Some(&t_bad), Some(&k11), &[], Some(serde_json::to_vec(&json!({"expected_draft_revision": 1, "values": {}, "secrets": {}, "clears": [], "confirm": true, "current_password": "wrong-pw-11"})).unwrap())).await;
    assert_eq!(
        s,
        StatusCode::TOO_MANY_REQUESTS,
        "第 11 次错密码 429：{b11}"
    );
    assert_eq!(b11["code"], "RATE_LIMITED");
    assert!(h11.get("retry-after").is_some(), "429 必须带 Retry-After");

    let idem_cnt: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = ANY($1)")
            .bind(&idem_keys)
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(idem_cnt, 0, "密码失败不写幂等 claim");

    // 窗口内先错 N=5 次 → 输对 1 次 → clear_rate_limit 清空 → 再错 1 次仍 422（从 0 重计）
    let s_clr = m1c::seed_staff(
        &p,
        &tag,
        "clrpw",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let t_clr = m1c::login_staff(&router, &s_clr.login_name, m1c::PASSWORD).await;
    for i in 1..=5 {
        let (s, b) = m1c::e2d_pass_custom_pw(
            &router,
            &t_clr,
            "map",
            m1c::state_group(&p, "map").await.1,
            "wrong-n5",
            i,
        )
        .await;
        assert_eq!(
            s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "先错第 {i} 次 422：{b}"
        );
    }
    let (s, b) = m1c::e2d_pass(
        &router,
        &t_clr,
        "map",
        m1c::state_group(&p, "map").await.1,
        json!({}),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "错 5 次后正确密码应 200 并清计数：{b}");
    let (s, b) = m1c::e2d_pass_custom_pw(
        &router,
        &t_clr,
        "map",
        m1c::state_group(&p, "map").await.1,
        "wrong-after-clear",
        6,
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "清空后再错第 1 次重新 422 而非 429：{b}"
    );
    assert_eq!(
        b["details"],
        json!([{"field": "current_password", "reason": "incorrect"}])
    );

    // 基线 Staff 登录错误口令仍为 401 INVALID_CREDENTIALS（与设置 422 incorrect 区分）
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": s_bad.login_name, "password": "totally-wrong-login"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(b["code"], "INVALID_CREDENTIALS", "基线登录错误口令码：{b}");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb06_06_six_payment_gate_preconditions_each_exact_error() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _, transport) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), true, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "rb66",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 准备完整在线支付环境（用于无 customer 行分支借用 order_no）
    let good_cust = prep_ready_shop_and_customer(&router, &token, &p).await;
    let (_good_oid, good_ono) = m1c::seed_order(
        &p,
        &good_cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;

    let assert_gate = |label: &str,
                       router: &Router,
                       cust_token: &str,
                       ono: &str,
                       exp_status: StatusCode,
                       exp_code: &str,
                       extra_reason: Option<&str>,
                       transport: Option<Arc<m1c::MockTransport>>,
                       p: &sqlx::PgPool| {
        let router = router.clone();
        let cust_token = cust_token.to_owned();
        let ono = ono.to_owned();
        let exp_code = exp_code.to_owned();
        let extra_reason = extra_reason.map(str::to_owned);
        let label = label.to_owned();
        let p = p.clone();
        async move {
            let pays0: i64 = sqlx::query_scalar("SELECT count(*) FROM payments")
                .fetch_one(&p)
                .await
                .unwrap();
            let calls0 = transport.as_ref().map(|t| t.call_count()).unwrap_or(0);
            let (s, _h, b) = prepay_order(&router, &cust_token, &ono).await;
            assert_eq!(s, exp_status, "{label} HTTP 状态：{b}");
            m1c::assert_err_shape(&b, &exp_code);
            if let Some(rsn) = extra_reason {
                assert!(
                    b["details"]
                        .as_array()
                        .map(|a| a.iter().any(|d| d["reason"] == rsn))
                        .unwrap_or(false),
                    "{label} details reason={rsn}：{b}"
                );
            }
            assert_eq!(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payments")
                    .fetch_one(&p)
                    .await
                    .unwrap(),
                pays0,
                "{label} 不创建支付单"
            );
            assert_eq!(
                transport.as_ref().map(|t| t.call_count()).unwrap_or(0),
                calls0,
                "{label} 不外呼"
            );
        }
    };

    // 1) 无 customer 行：新建 user/identity(kind='customer') + session，不建 customers 行 → 422 CUSTOMER_PROFILE_INCOMPLETE
    let uid: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m1_nocust_{}", m1c::run_tag()))
        .fetch_one(&p)
        .await
        .unwrap();
    let iid: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(uid)
    .bind(format!("M1NC{}", m1c::run_tag()))
    .fetch_one(&p)
    .await
    .unwrap();
    let no_cust_token = m1c::mint_session(&p, uid, iid, "mini").await;
    assert_gate(
        "无customer行",
        &router,
        &no_cust_token,
        &good_ono,
        StatusCode::UNPROCESSABLE_ENTITY,
        "CUSTOMER_PROFILE_INCOMPLETE",
        None,
        transport.clone(),
        &p,
    )
    .await;

    // 2) pending 客户 → 403 CUSTOMER_NOT_APPROVED
    let c_pending = m1c::seed_customer(&p, &m1c::run_tag(), "pending", true).await;
    let (_o2, ono2) = m1c::seed_order(
        &p,
        &c_pending,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    assert_gate(
        "pending客户",
        &router,
        &c_pending.token,
        &ono2,
        StatusCode::FORBIDDEN,
        "CUSTOMER_NOT_APPROVED",
        None,
        transport.clone(),
        &p,
    )
    .await;

    // 3) 档案 status='disabled' → 403 CUSTOMER_DISABLED（区别于身份层 403 IDENTITY_DISABLED）
    let c_dis = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET status = 'disabled' WHERE id = $1")
        .bind(c_dis.customer_id)
        .execute(&p)
        .await
        .unwrap();
    let (_o3, ono3) = m1c::seed_order(
        &p,
        &c_dis,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    assert_gate(
        "档案disabled",
        &router,
        &c_dis.token,
        &ono3,
        StatusCode::FORBIDDEN,
        "CUSTOMER_DISABLED",
        None,
        transport.clone(),
        &p,
    )
    .await;

    // 4) approved 但客户开关 false → 403 CUSTOMER_PAY_DISABLED
    let c_payoff = m1c::seed_customer(&p, &m1c::run_tag(), "approved", false).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = false WHERE id = $1")
        .bind(c_payoff.customer_id)
        .execute(&p)
        .await
        .unwrap();
    let (_o4, ono4) = m1c::seed_order(
        &p,
        &c_payoff,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    assert_gate(
        "客户开关false",
        &router,
        &c_payoff.token,
        &ono4,
        StatusCode::FORBIDDEN,
        "CUSTOMER_PAY_DISABLED",
        None,
        transport.clone(),
        &p,
    )
    .await;

    // 5) 店铺开关 false（客户开关 true、绑定齐全）→ 422 PAYMENT_CAPABILITY_NOT_READY (reason=shop_switch_off)
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, false)).await;
    let c_shoff = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    m1c::add_openid_binding(
        &p,
        &c_shoff,
        TEST_APPID,
        &format!("ort_shoff_{}", m1c::run_tag()),
    )
    .await;
    let (_o5, ono5) = m1c::seed_order(
        &p,
        &c_shoff,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    assert_gate(
        "店铺开关false",
        &router,
        &c_shoff.token,
        &ono5,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PAYMENT_CAPABILITY_NOT_READY",
        Some("shop_switch_off"),
        transport.clone(),
        &p,
    )
    .await;
    // 恢复店铺开关 true 供 6 使用
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, true)).await;

    // 6) 无 openid binding → 422 PAYMENT_OPENID_NOT_BOUND
    let c_nobind = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    let (_o6, ono6) = m1c::seed_order(
        &p,
        &c_nobind,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    assert_gate(
        "无binding",
        &router,
        &c_nobind.token,
        &ono6,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PAYMENT_OPENID_NOT_BOUND",
        None,
        transport.clone(),
        &p,
    )
    .await;

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_v4a_07_full_quote_order_prepay_flow_with_online_method_and_fixture_removal() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, transport) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), true, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "v4a7",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let cust = prep_ready_shop_and_customer(&router, &token, &p).await;

    // 种商品类目/SKU/单位/库存/价格等级/客户地址（SQL 最小基线夹具）
    let tag = m1c::run_tag();
    let cat_id: i64 = sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
        .bind(format!("M1类目{tag}"))
        .fetch_one(&p)
        .await
        .unwrap();
    let wh_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name) VALUES ($1, 'M1报价仓') RETURNING id",
    )
    .bind(format!("M1QW{tag}"))
    .fetch_one(&p)
    .await
    .unwrap();
    let prod_id: i64 = sqlx::query_scalar("INSERT INTO products (code, name, category_id, status) VALUES ($1, 'M1水', $2, 'on') RETURNING id")
        .bind(format!("M1P{tag}")).bind(cat_id).fetch_one(&p).await.unwrap();
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, base_unit) VALUES ($1, $2, '瓶') RETURNING id",
    )
    .bind(prod_id)
    .bind(format!("M1SK{tag}"))
    .fetch_one(&p)
    .await
    .unwrap();
    let unit_id: i64 = sqlx::query_scalar("INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent) VALUES ($1, '箱', 12, 5200) RETURNING id")
        .bind(sku_id).fetch_one(&p).await.unwrap();
    sqlx::query("INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value) VALUES ($1, $2, 200, 200.0)").bind(wh_id).bind(sku_id).execute(&p).await.unwrap();
    let addr_id: i64 = sqlx::query_scalar("INSERT INTO customer_addresses (customer_id, receiver, phone, province, city, district, detail, is_default) VALUES ($1, '收货人', '13800001234', '浙江省', '杭州市', '西湖区', '测试路 1 号', true) RETURNING id")
        .bind(cust.customer_id).fetch_one(&p).await.unwrap();

    // 客户报价交集：payment-methods 含 online
    let (s, pm) = m1c::get(&router, "/api/v1/customers/me/payment-methods", &cust.token).await;
    assert_eq!(s, StatusCode::OK, "payment-methods：{pm}");
    assert!(
        pm["payment_methods"]
            .as_array()
            .unwrap()
            .contains(&json!("online")),
        "effective_payment_methods 含 online：{pm}"
    );

    // quote → 下单 → prepay 全 HTTP 200/201
    let (s, q) = m1c::call(&router, axum::http::Method::POST, "/api/v1/quotes", Some(&cust.token), Some(&m1c::idem_key("q1")), Some(json!({"warehouse_id": wh_id, "address_id": addr_id, "items": [{"sku_unit_id": unit_id, "qty": 1}]}))).await;
    assert_eq!(s, StatusCode::OK, "报价 quote 200：{q}");
    let quote_id = q["quote_id"].as_i64().expect("quote_id");
    let (s, o) = m1c::call(
        &router,
        axum::http::Method::POST,
        "/api/v1/orders",
        Some(&cust.token),
        Some(&m1c::idem_key("ord1")),
        Some(json!({"quote_id": quote_id, "payment_method": "online"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "下单 201：{o}");
    let order_no = o["order_no"].as_str().expect("order_no").to_owned();
    let (s, _h, b) = m1c::send_raw(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        Some(&cust.token),
        Some(&m1c::idem_key("pay1")),
        &[],
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "prepay 200：{b}");
    assert_eq!(
        b["prepay"]["package"], "prepay_id=wx20261218m1",
        "prepay 微信参数来自 MockTransport"
    );
    assert!(b["payment"]["payment_no"].is_string(), "返回支付单号：{b}");
    let p_cv: Option<i64> =
        sqlx::query_scalar("SELECT config_version FROM payments WHERE payment_no = $1")
            .bind(b["payment"]["payment_no"].as_str().unwrap())
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        p_cv,
        Some(state.settings_snapshot_holder().current().config_version),
        "支付单 config_version 非空且等于锁内快照版本"
    );

    // 移除 binding 夹具 → 另下一单 prepay 422 PAYMENT_OPENID_NOT_BOUND（证明夹具真实生效而非默认放行）
    sqlx::query("DELETE FROM wechat_user_bindings WHERE identity_id = $1")
        .bind(cust.identity_id)
        .execute(&p)
        .await
        .unwrap();
    let (s, q2) = m1c::call(&router, axum::http::Method::POST, "/api/v1/quotes", Some(&cust.token), Some(&m1c::idem_key("q2")), Some(json!({"warehouse_id": wh_id, "address_id": addr_id, "items": [{"sku_unit_id": unit_id, "qty": 1}]}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, o2) = m1c::call(
        &router,
        axum::http::Method::POST,
        "/api/v1/orders",
        Some(&cust.token),
        Some(&m1c::idem_key("ord2")),
        Some(json!({"quote_id": q2["quote_id"].as_i64().unwrap(), "payment_method": "online"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "下单仍允许：{o2}");
    let ono2 = o2["order_no"].as_str().unwrap();
    let (s, _h2, b2) = prepay_order(&router, &cust.token, ono2).await;
    let _ = s;
    assert_eq!(
        b2["code"], "PAYMENT_OPENID_NOT_BOUND",
        "移除 binding 后 prepay 被门禁拦截：{b2}"
    );
    assert_eq!(
        transport.as_ref().map(|t| t.call_count()).unwrap_or(0),
        1,
        "负向分支无第二次 prepay 外呼"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap_02_quadrants_and_active_config_incomplete_undecryptable() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, transport) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), true, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "qdr",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 首绑（online=false）
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, false)).await;

    for (so, co) in [(true, true), (true, false), (false, true), (false, false)] {
        pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, so)).await;
        assert_eq!(
            state
                .settings_snapshot_holder()
                .current()
                .payment
                .online_pay_enabled,
            so
        );
        let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", co).await;
        sqlx::query("UPDATE customers SET online_pay_enabled = $2 WHERE id = $1")
            .bind(cust.customer_id)
            .bind(co)
            .execute(&p)
            .await
            .unwrap();
        m1c::add_openid_binding(&p, &cust, TEST_APPID, &format!("oquad_{}", m1c::run_tag())).await;
        let (_oid, ono) = m1c::seed_order(
            &p,
            &cust,
            &m1c::run_tag(),
            1000,
            "pending_payment",
            "online",
            0,
        )
        .await;

        let (s, pm) = m1c::get(&router, "/api/v1/customers/me/payment-methods", &cust.token).await;
        assert_eq!(s, StatusCode::OK);
        let has_online = pm["payment_methods"]
            .as_array()
            .unwrap()
            .contains(&json!("online"));
        assert_eq!(
            has_online,
            so && co,
            "交集 (shop={so}, cust={co}) online 成员资格"
        );

        let (s, _h, b) = prepay_order(&router, &cust.token, &ono).await;
        match (so, co) {
            (true, true) => assert_eq!(s, StatusCode::OK, "四象限 T/T prepay 200：{b}"),
            (true, false) => {
                assert_eq!(s, StatusCode::FORBIDDEN);
                m1c::assert_err_shape(&b, "CUSTOMER_PAY_DISABLED");
            }
            (false, true) => {
                assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
                m1c::assert_err_shape(&b, "PAYMENT_CAPABILITY_NOT_READY");
                assert!(
                    b["details"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|d| d["reason"] == "shop_switch_off"),
                    "shop_switch_off：{b}"
                );
            }
            (false, false) => {
                // 客户开关预检先于店铺开关（R3.8.3 顺序），独立客户侧码 403 CUSTOMER_PAY_DISABLED。
                assert_eq!(s, StatusCode::FORBIDDEN);
                m1c::assert_err_shape(&b, "CUSTOMER_PAY_DISABLED");
            }
        }
    }

    // active 配置缺失 → prepay 422 PAYMENT_CONFIG_INCOMPLETE（reason=missing）且不外呼
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, true)).await;
    let cust_inc = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = true WHERE id = $1")
        .bind(cust_inc.customer_id)
        .execute(&p)
        .await
        .unwrap();
    m1c::add_openid_binding(
        &p,
        &cust_inc,
        TEST_APPID,
        &format!("oinc_{}", m1c::run_tag()),
    )
    .await;

    sqlx::query("DELETE FROM app_secrets WHERE name = 'wechatpay_api_v3_key'")
        .execute(&p)
        .await
        .unwrap();
    let (_, mdr, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        mdr,
        json!({}),
        json!({"amap_key": "inc-trigger-map-key"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": b["draft_revision"].as_i64().unwrap()}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "map 发布重建快照：{b}");
    assert!(
        state
            .settings_snapshot_holder()
            .current()
            .payment
            .apiv3_key
            .is_none(),
        "快照 apiv3_key 已缺失"
    );

    let (_oi, ono_inc) = m1c::seed_order(
        &p,
        &cust_inc,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    let calls0 = transport.as_ref().unwrap().call_count();
    let (s, _h, b) = prepay_order(&router, &cust_inc.token, &ono_inc).await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "active missing 预检 422：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CONFIG_INCOMPLETE");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "api_v3_key", "reason": "missing"})),
        "missing details：{b}"
    );
    assert_eq!(transport.as_ref().unwrap().call_count(), calls0);

    // active 配置不可解（篡改 cipher_text 但保留 meta 行）→ 422 PAYMENT_CONFIG_INCOMPLETE reason=undecryptable
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, true)).await;
    assert!(
        state
            .settings_snapshot_holder()
            .current()
            .payment
            .apiv3_key
            .is_some(),
        "重新发布后 apiv3 恢复"
    );
    sqlx::query("UPDATE app_secrets SET cipher_text = $1 WHERE name = 'wechatpay_api_v3_key'")
        .bind(b"not-valid-gcm-ciphertext-blob".to_vec())
        .execute(&p)
        .await
        .unwrap();
    let (_, mdr2, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        mdr2,
        json!({}),
        json!({"amap_key": "undec-trigger-map-key"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": b["draft_revision"].as_i64().unwrap()}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        state
            .settings_snapshot_holder()
            .current()
            .payment
            .apiv3_key
            .is_none(),
        "不可解秘密不进入快照明文"
    );

    let (s, _h, b) = prepay_order(&router, &cust_inc.token, &ono_inc).await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "active undecryptable 预检 422：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CONFIG_INCOMPLETE");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "api_v3_key", "reason": "undecryptable"})),
        "undecryptable details：{b}"
    );
    assert_eq!(
        transport.as_ref().unwrap().call_count(),
        calls0,
        "undecryptable 也不外呼"
    );

    m1c::reset_m1_state(&p).await;
}

#[allow(clippy::too_many_arguments)]
async fn push_refund_and_order_callbacks_on_router(
    router: &Router,
    kid: &str,
    klabel: &str,
    apiv3: &str,
    mch: &str,
    appid: &str,
    out_trade_no: &str,
    amount: i64,
    tag: &str,
) -> (StatusCode, Value) {
    let pt = json!({
        "mchid": mch, "appid": appid, "out_trade_no": out_trade_no,
        "transaction_id": format!("4200TX{tag}"), "trade_state": "SUCCESS", "amount": {"total": amount}
    }).to_string();
    let ts = Utc::now().timestamp();
    let (body, headers) = m1c::build_signed_callback(
        kid,
        klabel,
        ts,
        &format!("n{:029}", (tag.len() * 7 + ts as usize) % 1_000_000_000),
        apiv3,
        &pt,
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("env-ord-{tag}-{}", m1c::run_tag()),
    );
    m1c::post_callback(router, "/api/v1/callbacks/wechatpay/order", &headers, body).await
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap_02_breaker_on_db_and_env_retains_e14_e15_blocks_prepay_refund() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;

    // === A：source_mode=db + breaker on（env_kind=wechat 模拟 PAYMENT_GATEWAY=wechat） ===
    let (router, state, transport) = build_rt_router(
        WriteFenceMode::Off,
        true,
        m1c::test_env_defaults(),
        true,
        None,
    )
    .await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "brdb",
        &["settings.manage", m1c::M1_CODE, "refund.execute"],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 在 DB 首绑并开 online（breaker on 不拦配置发布）
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, false)).await;
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, true)).await;
    assert_eq!(
        state.settings_snapshot_holder().current().source_mode,
        SourceMode::Db
    );
    assert!(
        state.settings_snapshot_holder().current().gateway_disabled,
        "breaker_on=true 时快照 gateway_disabled=true"
    );

    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = true WHERE id = $1")
        .bind(cust.customer_id)
        .execute(&p)
        .await
        .unwrap();
    m1c::add_openid_binding(&p, &cust, TEST_APPID, &format!("obr_db_{}", m1c::run_tag())).await;
    let (oid_p, ono_p) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;

    // 1) prepay 被熔断拦：422 PAYMENT_CAPABILITY_NOT_READY + details 恰 breaker_on、零支付行、零渠道出站、写 gate_blocked 审计
    let pays0: i64 = sqlx::query_scalar("SELECT count(*) FROM payments")
        .fetch_one(&p)
        .await
        .unwrap();
    let gb0: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'settings.config.gate_blocked'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let (s, _h, b) = prepay_order(&router, &cust.token, &ono_p).await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "db breaker prepay 422：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CAPABILITY_NOT_READY");
    assert_eq!(
        b["details"],
        json!([{"field": "gateway", "reason": "breaker_on"}]),
        "H-02 固定 details：{b}"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payments")
            .fetch_one(&p)
            .await
            .unwrap(),
        pays0
    );
    assert_eq!(
        transport.as_ref().unwrap().call_count(),
        0,
        "prepay 拦截零出站"
    );
    let gb1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'settings.config.gate_blocked'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        gb1,
        gb0 + 1,
        "prepay 熔断恰写一条 settings.config.gate_blocked 审计"
    );
    let latest_gb: Value = sqlx::query_scalar("SELECT after_data FROM audit_logs WHERE action = 'settings.config.gate_blocked' ORDER BY id DESC LIMIT 1")
        .fetch_one(&p).await.unwrap();
    assert_eq!(
        latest_gb["kind"], "settings.config.gate_blocked",
        "{latest_gb}"
    );
    assert_eq!(
        latest_gb["reason_code"], "capability_not_ready",
        "breaker_on 映射 GateBlockReasonCode::CapabilityNotReady：{latest_gb}"
    );

    // 2) 新渠道退款 create + retry 被拦：零退款行新增、无 unknown 半记录、零出站
    let refunds0: i64 = sqlx::query_scalar("SELECT count(*) FROM refunds")
        .fetch_one(&p)
        .await
        .unwrap();
    let unk0: i64 = sqlx::query_scalar("SELECT count(*) FROM refunds WHERE status = 'unknown'")
        .fetch_one(&p)
        .await
        .unwrap();
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        "/api/v1/after-sales/AS-BRK-1/refund",
        Some(&token),
        Some(&m1c::idem_key("rc1")),
        Some(json!({"channel": "wechat", "amount_cent": 100, "remark": "m1 breaker check"})),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "breaker 退款 create 422：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CAPABILITY_NOT_READY");
    assert_eq!(
        b["details"],
        json!([{"field": "gateway", "reason": "breaker_on"}])
    );

    // 退款 retry 用受保护种子退款（状态 failed 可通过校验进入渠道分支）
    let (oid_rf, _) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        5000,
        "pending_print",
        "online",
        5000,
    )
    .await;
    let rf_no = m1c::seed_refund(&p, oid_rf, "M1BRKRETRY01", "wechat", "failed", 1000).await;
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/refunds/{rf_no}/retry"),
        Some(&token),
        Some(&m1c::idem_key("rr1")),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "breaker 退款 retry 422：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CAPABILITY_NOT_READY");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM refunds")
            .fetch_one(&p)
            .await
            .unwrap(),
        refunds0 + 1,
        "create 未新增、仅测试种子 1 行"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM refunds WHERE status = 'unknown'")
            .fetch_one(&p)
            .await
            .unwrap(),
        unk0,
        "无新增 unknown"
    );
    assert_eq!(
        transport.as_ref().unwrap().call_count(),
        0,
        "退款拦截零渠道出站"
    );

    // 3) E14 查单保留真实外呼：塞 NOTPAY 响应 → 200 且 status=pending（且 MockTransport 调用计数 +1，排除假 Pending）
    let pno_q = m1c::seed_payment(
        &p,
        oid_p,
        &format!("B2BE14DB{}", m1c::run_tag()),
        "pending",
        1000,
    )
    .await;
    transport
        .as_ref()
        .unwrap()
        .push_query(200, r#"{"trade_state":"NOTPAY","amount":{"total":1000}}"#);
    let c_before_q = transport.as_ref().unwrap().call_count();
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/payments/{pno_q}/sync"),
        Some(&cust.token),
        Some(&m1c::idem_key("sy1")),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "breaker 下 E14 查单应 200：{b}");
    assert_eq!(b["status"], "pending", "NOTPAY 响应真实映射 pending：{b}");
    assert!(
        transport.as_ref().unwrap().call_count() > c_before_q,
        "E14 真实外呼 MockTransport（非假 Pending）"
    );

    // E14 返回 SUCCESS 时真实入账为 succeeded（进一步证明非固定 Pending）
    let (oid_s, _) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    let pno_s = m1c::seed_payment(
        &p,
        oid_s,
        &format!("B2BE14SU{}", m1c::run_tag()),
        "pending",
        1000,
    )
    .await;
    transport.as_ref().unwrap().push_query(
        200,
        r#"{"trade_state":"SUCCESS","transaction_id":"4200SYNCSUCCESS","amount":{"total":1000}}"#,
    );
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/payments/{pno_s}/sync"),
        Some(&cust.token),
        Some(&m1c::idem_key("sy2")),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "breaker 下 E14 SUCCESS 查单 200：{b}");
    assert_eq!(b["status"], "succeeded", "E14 真实查单入账：{b}");

    // 4) E15 订单回调在 breaker on 下仍验签解密入账（200 SUCCESS，payments=succeeded）
    let (oid_cb, _) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;
    let otn_cb = format!("B2BEBRKCB{}", m1c::run_tag());
    m1c::seed_payment(&p, oid_cb, &otn_cb, "pending", 1000).await;
    let (s, b) = push_refund_and_order_callbacks_on_router(
        &router,
        "PK-RT1",
        "plat_rt1",
        m1c::APIV3_KEY,
        TEST_MCH,
        TEST_APPID,
        &otn_cb,
        1000,
        &format!("brkdb{}", m1c::run_tag()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "db breaker E15 回调 200：{b}");
    assert_eq!(b["code"], "SUCCESS");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM payments WHERE order_id = $1")
            .bind(oid_cb)
            .fetch_one(&p)
            .await
            .unwrap(),
        "succeeded",
        "breaker 下 E15 真实入账"
    );

    // === B：source_mode=env + breaker on（E2-V 切 env） ===
    m1c::reset_m1_state(&p).await;
    let (router2, state2, transport2) = build_rt_router(
        WriteFenceMode::Off,
        true,
        m1c::test_env_defaults(),
        true,
        None,
    )
    .await;
    let staff2 = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "bre",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let _token2 = m1c::login_staff(&router2, &staff2.login_name, m1c::PASSWORD).await;
    assert_eq!(
        state2.settings_snapshot_holder().current().source_mode,
        SourceMode::Env,
        "初始 env source_mode"
    );
    let cust2 = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    let (oid2, ono2) = m1c::seed_order(
        &p,
        &cust2,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;

    let (s, _h, b) = prepay_order(&router2, &cust2.token, &ono2).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    m1c::assert_err_shape(&b, "PAYMENT_CAPABILITY_NOT_READY");
    assert_eq!(
        b["details"],
        json!([{"field": "gateway", "reason": "breaker_on"}]),
        "env breaker prepay 也 422 breaker_on：{b}"
    );
    assert_eq!(transport2.as_ref().unwrap().call_count(), 0);

    // env 模式 E15 用 env lease 的平台公钥/商户/apiv3：M1KEY-ENV / plat_env / mchid=1900998877 / appid=wxenv0000000001
    let otn_env = format!("B2BENVCBBRK{}", m1c::run_tag());
    m1c::seed_payment(&p, oid2, &otn_env, "pending", 1000).await;
    let (s, b) = push_refund_and_order_callbacks_on_router(
        &router2,
        "M1KEY-ENV",
        "plat_env",
        m1c::APIV3_KEY,
        "1900998877",
        "wxenv0000000001",
        &otn_env,
        1000,
        &format!("brkenv{}", m1c::run_tag()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "env breaker E15 回调 200：{b}");
    assert_eq!(b["code"], "SUCCESS");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM payments WHERE order_id = $1")
            .bind(oid2)
            .fetch_one(&p)
            .await
            .unwrap(),
        "succeeded",
        "env breaker 下 E15 真实入账"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap_02_disabled_gateway_assembly_control_channel_disabled_fake_pending_401() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    // dynamic_gw=false → AppState 默认 DisabledGateway（PAYMENT_GATEWAY=disabled 装配），breaker_on=false
    let (router, state, _) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), false, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "dgw",
        &["settings.manage", m1c::M1_CODE, "refund.execute"],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, false)).await;
    pub_pay(&router, &token, &p, pay_vals(TEST_MCH, TEST_APPID, true)).await;
    assert!(
        !state.settings_snapshot_holder().current().gateway_disabled,
        "disabled 装配不等于 gateway_disabled 熔断布尔位"
    );

    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    sqlx::query("UPDATE customers SET online_pay_enabled = true WHERE id = $1")
        .bind(cust.customer_id)
        .execute(&p)
        .await
        .unwrap();
    m1c::add_openid_binding(&p, &cust, TEST_APPID, &format!("odgw_{}", m1c::run_tag())).await;
    let (oid1, ono1) = m1c::seed_order(
        &p,
        &cust,
        &m1c::run_tag(),
        1000,
        "pending_payment",
        "online",
        0,
    )
    .await;

    // disabled 装配 prepay → 422 PAYMENT_CHANNEL_DISABLED
    let (s, _h, b) = prepay_order(&router, &cust.token, &ono1).await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "disabled prepay 应 422：{b}"
    );
    m1c::assert_err_shape(&b, "PAYMENT_CHANNEL_DISABLED");

    use b2b_core::ports::PaymentGateway;
    let gw_err = b2b_adapters::payment::DisabledGateway
        .ensure_ready()
        .expect_err("DisabledGateway 未就绪");
    assert_eq!(gw_err.code(), "PAYMENT_CHANNEL_DISABLED");
    let _ = &token;

    // disabled 装配 E14 → 200 假 Pending（对比 breaker on 下真实外呼）
    let pno = m1c::seed_payment(
        &p,
        oid1,
        &format!("B2BDGW{}", m1c::run_tag()),
        "pending",
        1000,
    )
    .await;
    let (s, b) = m1c::call(
        &router,
        axum::http::Method::POST,
        &format!("/api/v1/payments/{pno}/sync"),
        Some(&cust.token),
        Some(&m1c::idem_key("dgwsy")),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "disabled E14 假 Pending 200：{b}");
    assert_eq!(b["status"], "pending", "disabled 假 Pending 状态字段：{b}");

    // disabled 装配 E15 → 401 验签失败
    let (body, headers) = m1c::build_signed_callback(
        "PK-RT1",
        "plat_rt1",
        Utc::now().timestamp(),
        "noncedgw01",
        m1c::APIV3_KEY,
        "not-json",
        "transaction",
        "TRANSACTION.SUCCESS",
        &format!("dgw-{}", m1c::run_tag()),
    );
    let (s, b) =
        m1c::post_callback(&router, "/api/v1/callbacks/wechatpay/order", &headers, body).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "disabled E15 应 401：{b}");
    assert_eq!(b["code"], "AUTH_REQUIRED");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_snap_01_snapshot_arc_immutable_and_monotonic_convergence_during_publishes() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, _) =
        build_rt_router(WriteFenceMode::Off, false, Default::default(), false, None).await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "snap1",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 固定一份 Arc 引用：连续发布 3 次后旧 Arc 指针内 config_version 不变、新 current() 单调前进。
    let held_arc = state.settings_snapshot_holder().current();
    let held_cv = held_arc.config_version;
    for i in 0..3 {
        let (_, mdr, _) = m1c::state_group(&p, "map").await;
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "map",
            mdr,
            json!({}),
            json!({"amap_key": format!("snap-arc-map-{i}")}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["map"],
            json!({"map": b["draft_revision"].as_i64().unwrap()}),
            m1c::shop_version(&p).await,
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(b["config_version"].as_i64().unwrap() > held_cv);
        assert_eq!(
            held_arc.config_version, held_cv,
            "旧 Arc<ConfigSnapshot> 不可变，不被原地改写"
        );
        let cur = state.settings_snapshot_holder().current();
        assert_eq!(
            cur.config_version,
            m1c::shop_version(&p).await,
            "已提交配置立即在新快照指针收敛（单一真相源）"
        );
    }

    // 多消费者并发采样 current() 版本号：单调不减、且读取过程中并发发布成功
    let holder = state.settings_snapshot_holder();
    let monitor_handle = tokio::spawn(async move {
        let mut last = holder.current().config_version;
        for _ in 0..2000 {
            let v = holder.current().config_version;
            if v < last {
                return false;
            }
            last = v;
            tokio::task::yield_now().await;
        }
        true
    });
    for i in 0..5 {
        let (_, mdr, _) = m1c::state_group(&p, "map").await;
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "map",
            mdr,
            json!({}),
            json!({"amap_key": format!("snap-concur-map-{i}")}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let (s, _b) = m1c::e2p(
            &router,
            &token,
            &["map"],
            json!({"map": b["draft_revision"].as_i64().unwrap()}),
            m1c::shop_version(&p).await,
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
    }
    assert!(
        monitor_handle.await.unwrap(),
        "并发发布期间所有消费者读到的 config_version 单调不减、无撕裂"
    );
    assert_eq!(
        state.settings_snapshot_holder().current().config_version,
        m1c::shop_version(&p).await
    );

    m1c::reset_m1_state(&p).await;
}
