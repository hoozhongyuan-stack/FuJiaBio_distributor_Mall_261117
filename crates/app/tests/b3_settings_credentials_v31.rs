//! 配置中心 M1 后端切片 v3.1 / R6 对应 AC 补充测试。
//!
//! - 非 ignore 纯单测：由 `rust` job（无库环境）与 CI 静态检查共同运行。
//! - `#[ignore]` 真库测试：由 CI 专用独立库 `b2b_m1_ci` 注入后以 `--include-ignored --test-threads=1` 运行，
//!   避免全表首绑前置（payments/refunds）受其它套件残留影响。
#![allow(dead_code, unused_imports)]

mod m1_test_common;
use m1_test_common as m1c;

use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use b2b_core::settings_config::{
    FK_PAYMENT_IDENTITY, WriteFenceMode, draft_aad, far_future_retired_after, settings_request_hash,
};
use b2b_core::{AppError, SecretCipher, UnitOfWork};
use b2b_modules::settings_audit::AuditAction;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;

fn write_fence_503(b: &Value, h: &axum::http::HeaderMap) {
    m1c::assert_err_shape(b, "SETTINGS_WRITE_FENCE_ACTIVE");
    assert_eq!(
        b["retry_after_seconds"].as_i64(),
        Some(30),
        "F1/F2 冻结 30：{b}"
    );
    assert_eq!(
        h.get("retry-after").and_then(|v| v.to_str().ok()),
        Some("30"),
        "Retry-After 头须为 30"
    );
}

fn walk_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_rs_files(&p, out);
        } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
            out.push(p);
        }
    }
}

// ===========================================================================
// 纯单元测试（无 DB、无特定环境变量依赖，在 rust job 运行）
// ===========================================================================

#[test]
fn ac_draft_03_draft_aad_closed_set_and_cross_decrypt() {
    let cipher = SecretCipher::from_single_key(1, [7u8; 32]).unwrap();
    let pairs = [
        ("map", "amap_key", "map-amap-key-plain-1"),
        ("map", "amap_security_code", "map-amap-sec-plain-2"),
        (
            "miniprogram",
            "app_secret",
            "0123456789abcdefABCDEF0123456789",
        ),
        ("payment", "api_v3_key", m1c::APIV3_KEY),
        (
            "payment",
            "mch_private_key",
            "fake-private-key-pem-for-aad-test",
        ),
    ];
    let mut aads = HashSet::new();
    let mut rows = Vec::new();
    for (g, f, pt) in pairs {
        let aad_bytes = draft_aad(g, f).expect("5 闭集 AAD");
        let aad = std::str::from_utf8(aad_bytes).unwrap().to_owned();
        assert!(aads.insert(aad.clone()), "AAD 必须唯一：{aad}");
        assert_eq!(aad, format!("draft:{g}:{f}"));
        let enc = cipher.encrypt(&aad, pt).unwrap();
        assert_eq!(
            cipher
                .decrypt(&aad, &enc.cipher_text, &enc.nonce, enc.key_version)
                .unwrap(),
            pt
        );
        rows.push((aad, enc.cipher_text, enc.nonce, enc.key_version));
    }
    assert_eq!(rows.len(), 5);
    for (own_aad, ct, nonce, kv) in &rows {
        for other_aad in &aads {
            if other_aad != own_aad {
                assert!(
                    cipher.decrypt(other_aad, ct, nonce, *kv).is_err(),
                    "{own_aad} 密文不得用其它 AAD（{other_aad}）解开"
                );
            }
        }
        for active_aad in [
            "amap_key",
            "amap_security_code",
            "miniprogram_app_secret",
            "wechatpay_api_v3_key",
        ] {
            assert!(
                cipher.decrypt(active_aad, ct, nonce, *kv).is_err(),
                "active AAD 不得解草稿密文"
            );
        }
        assert!(
            cipher.decrypt(own_aad, ct, nonce, *kv + 1).is_err(),
            "错误 key_version 解不开"
        );
    }
    assert!(draft_aad("map", "api_v3_key").is_none());
    assert!(draft_aad("sun_code", "amap_key").is_none());
    assert!(draft_aad("payment", "api_v3_key").is_some());
}

#[test]
fn forbidden_literals_and_capability_key_static_guard() {
    let crates_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates 目录")
        .to_path_buf();
    let mut files = Vec::new();
    walk_rs_files(&crates_dir, &mut files);
    assert!(files.len() > 50, "应扫描到 crates 源码文件");

    let v4a_bare = ["v4a_login", "_ready"].concat();
    let legacy_switch_err = ["PAYMENT_MERCHANT", "_SWITCH_BLOCKED"].concat();
    let bad_actions = [
        ["settings.payment.gate", "_blocked"].concat(),
        ["settings.config.source", "_reverted"].concat(),
        ["shop.revert", "_env"].concat(),
        ["permission.change", ".denied"].concat(),
        ["PASSWORD", "_INCORRECT"].concat(),
        ["UNKNOWN", "_ATTESTATION"].concat(),
        ["ATTESTATION", "_REQUIRED"].concat(),
        ["ACCOUNT", "_DISABLED"].concat(),
        ["PAYMENT_LOCK", "_BUSY"].concat(),
    ];
    for action in &bad_actions {
        assert_eq!(
            AuditAction::from_name(action),
            None,
            "闭集外 action 必须拒写"
        );
    }
    assert_eq!(AuditAction::ALL.len(), 16);
    for a in AuditAction::ALL {
        assert_eq!(AuditAction::from_name(a.as_str()), Some(a));
    }

    for p in &files {
        let txt = std::fs::read_to_string(p).unwrap();
        assert!(
            !txt.contains(&legacy_switch_err),
            "{} 不得含旧商户开关错误码",
            p.display()
        );
        for m in txt.match_indices(&v4a_bare) {
            let before = &txt[..m.0];
            assert!(
                before.ends_with("wechat_login_"),
                "{} 不得含不带 wechat_login_ 前缀的能力键",
                p.display()
            );
        }
        let in_src_dir = p.components().any(|c| c.as_os_str() == "src")
            && !p.components().any(|c| c.as_os_str() == "tests");
        if in_src_dir {
            assert!(
                !txt.contains("format!(\"draft:"),
                "{} 业务源码不得动态 format 拼 AAD 前缀",
                p.display()
            );
        }
        for needle in [
            "APP_ENV == \"production\"",
            "APP_ENV==\"production\"",
            "APP_ENV != \"production\"",
            "APP_ENV!=\"production\"",
        ] {
            assert!(
                !txt.contains(needle),
                "{} 不得直接比较 APP_ENV",
                p.display()
            );
        }
    }
    let cap_src = include_str!("../../../crates/workflows/src/settings_config.rs");
    assert!(
        cap_src.contains("wechat_login_v4a_ready"),
        "V4-A 能力键为 wechat_login_v4a_ready"
    );

    // AC-DRAFT-01：AAD 闭集常量函数 5 行输出恰为修订书 §3.2 五个精确字符串（逐字节相等、集合唯一）。
    let expected_aads: std::collections::BTreeSet<String> = [
        "draft:payment:api_v3_key",
        "draft:payment:mch_private_key",
        "draft:miniprogram:app_secret",
        "draft:map:amap_key",
        "draft:map:amap_security_code",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut actual_aads = std::collections::BTreeSet::new();
    for g in ["payment", "miniprogram", "map", "sun_code", "other"] {
        for f in [
            "api_v3_key",
            "mch_private_key",
            "app_secret",
            "amap_key",
            "amap_security_code",
            "previous",
        ] {
            if let Some(bytes) = b2b_core::settings_config::draft_aad(g, f) {
                actual_aads.insert(std::str::from_utf8(bytes).unwrap().to_owned());
            }
        }
    }
    assert_eq!(actual_aads, expected_aads, "AAD 5 闭集输出逐字节相等");

    // AC-DRAFT-02：全 crates 扫描不存在 draft 双段格式化拼接（拼接模式避免自匹配）。
    let dyn_fmt_pat = ["format!(\"draft:", "{}:{}\""].concat();
    for p in &files {
        let txt = std::fs::read_to_string(p).unwrap();
        assert!(
            !txt.contains(&dyn_fmt_pat),
            "{} 不得动态拼接 draft AAD",
            p.display()
        );
    }
}

#[test]
fn ac_rb03_01_canonical_origin_and_callback_url_pure() {
    use b2b_core::settings_config::{
        ORDER_CALLBACK_PATH, REFUND_CALLBACK_PATH, canonical_callback_url, canonical_origin,
    };
    let a = canonical_origin("https://mall.example.com:443/", false).expect(":443/ 合法");
    let b = canonical_origin("https://Mall.Example.com", false).expect("大小写合法");
    let c = canonical_origin("https://mall.example.com", false).expect("裸域名合法");
    assert_eq!(a, b);
    assert_eq!(b, c);
    assert_eq!(a, "https://mall.example.com");

    for bad in [
        "https://user:pw@mall.example.com",
        "https://mall.example.com?x=1",
        "https://mall.example.com#frag",
        "https://mall.example.com:99999",
        "https://mall.example.com/not-root",
        "https://bad host.example.com",
        "http://mall.example.com",
        "",
        " https://mall.example.com",
    ] {
        assert!(
            canonical_origin(bad, false).is_err(),
            "非法 origin 必须拒绝：{bad}"
        );
    }

    // notify_url 接受 :443 等价 origin
    let ok_u = canonical_callback_url(
        "https://mall.example.com:443/api/v1/callbacks/wechatpay/order",
        "https://mall.example.com",
        ORDER_CALLBACK_PATH,
        false,
        "notify_url",
    )
    .expect(":443 origin 等价须接受");
    assert_eq!(
        ok_u,
        "https://mall.example.com/api/v1/callbacks/wechatpay/order"
    );

    for bad_u in [
        "https://evil.example.com/api/v1/callbacks/wechatpay/order",
        "https://mall.example.com/api/v1/callbacks/wechatpay/order/",
        "https://mall.example.com/api/v1/callbacks/wechatpay/order?x=1",
        "https://mall.example.com/api/v1/callbacks/wechatpay/order#f",
        "https://u:p@mall.example.com/api/v1/callbacks/wechatpay/order",
        "https://mall.example.com:8443/api/v1/callbacks/wechatpay/order",
        "http://mall.example.com/api/v1/callbacks/wechatpay/order",
    ] {
        let err = canonical_callback_url(
            bad_u,
            "https://mall.example.com",
            ORDER_CALLBACK_PATH,
            false,
            "notify_url",
        )
        .expect_err(&format!("非法回调 URL 必须拒绝：{bad_u}"));
        assert_eq!(
            err.code(),
            "CALLBACK_URL_NOT_CANONICAL",
            "错误码固定：{bad_u}"
        );
        assert_eq!(err.http_status(), 422);
        let fields = err.field_errors().expect("字段错误");
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].field, "notify_url");
        assert_eq!(fields[0].reason, "not_canonical");
        assert!(fields[0].index.is_none());
    }
    let ok_r = canonical_callback_url(
        "https://mall.example.com/api/v1/callbacks/wechatpay/refund",
        "https://mall.example.com:443/",
        REFUND_CALLBACK_PATH,
        false,
        "refund_notify_url",
    )
    .expect("refund 合法 URL");
    assert_eq!(
        ok_r,
        "https://mall.example.com/api/v1/callbacks/wechatpay/refund"
    );
}

#[test]
fn permission_closure_bootstrap_and_sensitive_sets() {
    assert!(b2b_modules::identity::PERMISSION_CODES.contains(&m1c::M1_CODE));
    assert!(b2b_workflows::update_permissions::SENSITIVE_PERMISSIONS.contains(&m1c::M1_CODE));
    assert!(
        !b2b_workflows::update_permissions::BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&m1c::M1_CODE),
        "settings.credentials.manage 严禁加入 BOOTSTRAP_GRANTABLE_PERMISSIONS"
    );
    assert!(
        b2b_workflows::update_permissions::BOOTSTRAP_GRANTABLE_PERMISSIONS
            .contains(&"settings.manage")
    );
}

#[test]
fn ac_snap_03_consumer_source_boundaries_and_ci_static_guard() {
    let customers_repo = include_str!("../../../crates/adapters/src/repositories/customers.rs");
    assert!(
        !customers_repo.contains("fn shop_payment_methods"),
        "customers.rs 不得再实现 shop_payment_methods 直读"
    );
    assert!(
        !customers_repo.contains("fn shop_min_order_cent"),
        "customers.rs 不得保留 shop_min_order_cent SQL 直读"
    );

    for src in [
        include_str!("../../../crates/adapters/src/repositories/customers.rs"),
        include_str!("../../../crates/workflows/src/quote.rs"),
        include_str!("../../../crates/workflows/src/payment.rs"),
        include_str!("../../../crates/workflows/src/refund.rs"),
        include_str!("../../../crates/workflows/src/funds.rs"),
    ] {
        let low = src.to_lowercase();
        for tbl in [
            "from shop_settings",
            "from app_secrets",
            "from wechat_platform_keys",
            "join shop_settings",
        ] {
            assert!(!low.contains(tbl), "运行时消费侧不得直读 {tbl}");
        }
    }
    let customer_mod = include_str!("../../../crates/modules/src/customer.rs");
    assert!(
        customer_mod.contains("snapshot_sync_source()"),
        "CustomerFacade 开关/最小下单金额优先走 ConfigSnapshot"
    );

    let ci = include_str!("../../../.github/workflows/ci.yml");
    let s = ci.index_of_b3_step();
    let e = ci[s..]
        .find("\n      - name: B3 协议管理（真库）\n")
        .map(|x| s + x)
        .unwrap_or(ci.len());
    let b3 = &ci[s..e];
    for key in [
        "PUBLIC_BASE_URL",
        "IDEMPOTENCY_HMAC_KEY",
        "APP_ENV: \"development\"",
    ] {
        assert!(b3.contains(key), "b3 CI 步骤 env 缺 {key}");
    }
    assert!(!b3.contains("APP_ENV: \"test\""));
}

trait CiStrHelper {
    fn index_of_b3_step(&self) -> usize;
}
impl CiStrHelper for str {
    fn index_of_b3_step(&self) -> usize {
        self.find("\n      - name: B3 设置与加密凭据（真库）\n")
            .expect("ci.yml 有 B3 步骤")
    }
}

#[test]
fn ac_rb05_01_hmac_hash_canonical_and_key_independence() {
    let body1 = serde_json::from_str::<Value>(
        r#"{"values":{"b":2,"a":1},"current_password":"secret-one","confirm":true}"#,
    )
    .unwrap();
    let body2 = serde_json::from_str::<Value>(
        r#"{"confirm":true,"values":{"a":1,"b":2},"current_password":"another-password"}"#,
    )
    .unwrap();
    let k1 = b"0123456789abcdef0123456789abcdef01";
    let k2 = b"fedcba9876543210fedcba9876543210fedc";
    let h1 = settings_request_hash(k1, &body1);
    assert_eq!(h1.len(), 64);
    assert!(
        h1.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert_eq!(
        h1,
        settings_request_hash(k1, &body2),
        "key 排序与密码差异不影响 request_hash"
    );
    assert_ne!(
        h1,
        settings_request_hash(k2, &body1),
        "不同 HMAC key 摘要独立"
    );
    let body3 = json!({"values":{"a":2,"b":2},"confirm":true});
    assert_ne!(
        h1,
        settings_request_hash(k1, &body3),
        "非密码参数变化改变 request_hash"
    );
    // 固定向量可复现性（不随进程随机变化）
    assert_eq!(h1, settings_request_hash(k1, &body1));
}

#[test]
fn ac_rb05_01_prod_startup_fail_closed_hmac_and_public_url() {
    let bin = env!("CARGO_BIN_EXE_b2b-app");
    let base_env = |cmd: &mut Command| {
        cmd.env_clear()
            .env(
                "PATH",
                std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
            )
            .env("APP_ENV", "production")
            .env(
                "DATABASE_URL",
                "postgres://b2b_app:strong-prod-pass-9f8e7d6c5b@db.internal.example.com:5432/b2b",
            )
            .env("PUBLIC_BASE_URL", "https://mall.example.com");
    };
    // 1) 缺 IDEMPOTENCY_HMAC_KEY
    let mut c1 = Command::new(bin);
    base_env(&mut c1);
    let o1 = c1.output().expect("运行 b2b-app");
    assert!(!o1.status.success(), "production 缺 HMAC key 必须非零退出");
    let err1 = String::from_utf8_lossy(&o1.stderr).to_uppercase();
    assert!(
        err1.contains("IDEMPOTENCY_HMAC_KEY"),
        "stderr 须点名变量：{err1}"
    );

    // 2) 短 HMAC key 不回显秘密
    let short_secret = "s3cr3t-tiny-hmac-key";
    let mut c2 = Command::new(bin);
    base_env(&mut c2);
    c2.env("IDEMPOTENCY_HMAC_KEY", short_secret);
    let o2 = c2.output().expect("运行 b2b-app");
    assert!(!o2.status.success(), "短 HMAC key 必须非零退出");
    let err2 = String::from_utf8_lossy(&o2.stderr);
    assert!(
        err2.to_uppercase().contains("IDEMPOTENCY_HMAC_KEY"),
        "stderr 须点名变量：{err2}"
    );
    assert!(
        !err2.contains(short_secret) && !String::from_utf8_lossy(&o2.stdout).contains(short_secret),
        "不得回显秘密明文"
    );

    // 3) 合法 HMAC 但缺 PUBLIC_BASE_URL → 拒绝且不回显 secret
    let mut c3 = Command::new(bin);
    c3.env_clear()
        .env(
            "PATH",
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
        )
        .env("APP_ENV", "production")
        .env(
            "DATABASE_URL",
            "postgres://b2b_app:strong-prod-pass-9f8e7d6c5b@db.internal.example.com:5432/b2b",
        )
        .env(
            "IDEMPOTENCY_HMAC_KEY",
            "0123456789abcdef0123456789abcdef32bytes",
        );
    let o3 = c3.output().expect("运行 b2b-app");
    assert!(
        !o3.status.success(),
        "production 缺 PUBLIC_BASE_URL 必须非零退出"
    );
    assert!(
        String::from_utf8_lossy(&o3.stderr)
            .to_uppercase()
            .contains("PUBLIC_BASE_URL")
    );

    // 4) 非 canonical PUBLIC_BASE_URL（带路径）→ 拒绝
    let mut c4 = Command::new(bin);
    base_env(&mut c4);
    c4.env(
        "IDEMPOTENCY_HMAC_KEY",
        "0123456789abcdef0123456789abcdef32bytes",
    )
    .env("PUBLIC_BASE_URL", "https://mall.example.com/not-root");
    let o4 = c4.output().expect("运行 b2b-app");
    assert!(!o4.status.success(), "带路径 PUBLIC_BASE_URL 必须拒绝");
}

// ===========================================================================
// AC-LEGACY-01..09 与 AC-RB01-01..04
// ===========================================================================

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_legacy_01_to_03_identity_matrix_410_and_audit_rules() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "lgs", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let stoken = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let mgr = m1c::seed_staff(&p, &tag, "lgm", &["settings.manage"], m1c::PASSWORD).await;
    let mtoken = m1c::login_staff(&router, &mgr.login_name, m1c::PASSWORD).await;
    let plain = m1c::seed_staff(&p, &tag, "lgp", &["audit.view"], m1c::PASSWORD).await;
    let ptoken = m1c::login_staff(&router, &plain.login_name, m1c::PASSWORD).await;
    let cust = m1c::seed_customer(&p, &tag, "approved", true).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let pay_url = format!("{origin}/api/v1/callbacks/wechatpay/order");

    // 1) E0-1/E0-2：匿名/坏 token 410 且不写审计（含坏 JSON body 也先 410）。
    for path in [
        "/api/v1/admin/settings/miniprogram",
        "/api/v1/admin/settings/map",
    ] {
        for bad_auth in [None, Some("Bearer invalid-token")] {
            let before: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_logs WHERE action = 'settings.legacy_write.denied'",
            )
            .fetch_one(&p)
            .await
            .unwrap();
            let (s, _, b) = m1c::send_raw(
                &router,
                Method::PUT,
                path,
                bad_auth,
                Some(&m1c::idem_key("lg")),
                &[],
                Some(b"{broken".to_vec()),
            )
            .await;
            assert_eq!(s, StatusCode::GONE, "E0-1/2 body 解析前即 410：{path} {b}");
            assert_eq!(b["code"], "SETTINGS_LEGACY_WRITE_REMOVED");
            assert!(b.get("reason_code").is_none(), "顶层无 reason_code：{b}");
            assert_eq!(b["details"][0]["field"], "*");
            assert_eq!(b["details"][0]["reason"], "moved_to_draft_publish_flow");
            m1c::assert_two_key_details(&b["details"]);
            let after: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_logs WHERE action = 'settings.legacy_write.denied'",
            )
            .fetch_one(&p)
            .await
            .unwrap();
            assert_eq!(
                before, after,
                "匿名/非 Staff 不得写 settings.legacy_write.denied"
            );
        }
        // 非 Staff（customer）有效会话也 410 且不写审计。
        let before: i64 =
            sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE actor_user_id = $1")
                .bind(cust.user_id)
                .fetch_one(&p)
                .await
                .unwrap();
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            path,
            Some(&cust.token),
            Some(&m1c::idem_key("lg")),
            Some(json!({"a": 1})),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "非 Staff 也 410：{b}");
        let after: i64 =
            sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE actor_user_id = $1")
                .bind(cust.user_id)
                .fetch_one(&p)
                .await
                .unwrap();
        assert_eq!(before, after, "customer 410 不写审计");

        // Staff 410 且写审计（result=failed，rejected_fields=["*"]，reason_code 可空）。
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            path,
            Some(&stoken),
            Some(&m1c::idem_key("lg")),
            Some(json!({"a": 1})),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "Staff 也 410：{b}");
        let rows: Vec<(String, Value)> = sqlx::query_as(
            "SELECT result, after_data FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
        ).bind(staff.user_id).fetch_all(&p).await.unwrap();
        assert_eq!(rows[0].0, "failed");
        assert_eq!(
            rows[0].1["group"],
            path.trim_start_matches("/api/v1/admin/settings/")
        );
        assert_eq!(rows[0].1["rejected_fields"], json!(["*"]));
    }

    // E0-3 匿名命中支付特征也先 410；匿名纯非密 shop 请求则走认证 401（不命中 410）。
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        None,
        Some(&m1c::idem_key("lg")),
        Some(json!({"group": "payment", "values": {}, "confirm": true, "clear": []})),
    )
    .await;
    assert_eq!(s, StatusCode::GONE, "E0-3 匿名支付特征 410：{b}");
    let (s, _) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        None,
        Some(&m1c::idem_key("lg")),
        Some(json!({"group": "shop", "values": {}, "confirm": true, "clear": []})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "E0-3 匿名非支付特征走认证 401");
    // E0-3 坏 JSON 在 Json 解析失败（非 410）；E0-1/2 坏 JSON 已验证 410。
    let (s, _, _) = m1c::send_raw(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        Some(&stoken),
        Some(&m1c::idem_key("lg")),
        &[],
        Some(b"{bad".to_vec()),
    )
    .await;
    assert_ne!(s, StatusCode::GONE, "E0-3 Json 解析先于 410 判据");

    // 无权限 Staff 命中 E0 支付特征仍先 410；纯非密写入 403。
    let (s, b) = m1c::call(&router, Method::PUT, "/api/v1/admin/settings/shop", Some(&ptoken), Some(&m1c::idem_key("lg")), Some(json!({"group": "shop", "values": {"notify_url": pay_url}, "confirm": true, "clear": []}))).await;
    assert_eq!(s, StatusCode::GONE, "无权限 Staff 命中支付特征仍 410：{b}");
    let (s, b) = m1c::call(&router, Method::PUT, "/api/v1/admin/settings/shop", Some(&ptoken), Some(&m1c::idem_key("lg")), Some(json!({"group": "shop", "values": {"shop_name": "无权限"}, "confirm": true, "clear": []}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "无权限纯非密写 403：{b}");

    // GET 保留只读掩码视图：settings.manage 或 settings.credentials.manage 任一 200；无码 403。
    for t in [&stoken, &mtoken] {
        for uri in [
            "/api/v1/admin/settings/miniprogram",
            "/api/v1/admin/settings/map",
            "/api/v1/admin/settings/shop?group=shop",
            "/api/v1/admin/settings/shop?group=trade",
            "/api/v1/admin/settings/shop?group=payment",
        ] {
            let (s, _) = m1c::get(&router, uri, t).await;
            assert_eq!(s, StatusCode::OK, "{uri} 应 200");
        }
    }
    let (s, _) = m1c::get(&router, "/api/v1/admin/settings/map", &ptoken).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // 审计中 E0-3 reason_code ∈ 5 闭集，E0-1/2 reason_code 为 null/缺省。
    let rc_vals: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT after_data->>'reason_code' FROM audit_logs WHERE action = 'settings.legacy_write.denied'",
    ).fetch_all(&p).await.unwrap();
    assert!(
        rc_vals.iter().any(|r| r.is_none()),
        "E0-1/2 reason_code 可空"
    );
    for r in rc_vals.iter().flatten() {
        assert!(
            matches!(
                r.as_str(),
                "group_mismatch"
                    | "query_group_present"
                    | "body_group_payment"
                    | "nested_payment_key"
                    | "secret_clear_name"
            ),
            "reason_code 闭集：{r}"
        );
    }
    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_legacy_04_to_09_priority_zero_partial_write_and_nonsecret_control() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    // 先种一个基线 shop 非密设置（合法 PUT 200）。
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "lgz",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let _origin = m1c::public_base().trim_end_matches('/').to_owned();
    let file_id: i64 = sqlx::query_scalar("INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256) VALUES ($1, 'public', 'image/png', 16, $2) RETURNING id")
        .bind(format!("m1/logo-{}.png", tag)).bind(format!("sha-m1-{}", tag)).fetch_one(&p).await.unwrap();
    let logo_key = format!("/api/v1/files/{file_id}");
    let shop_v = json!({
        "shop_name": "基线店", "service_phone": "4000000000", "service_note": "n", "logo_key": logo_key,
        "address": "a", "business_hours": "9-18", "notice": "n"
    });
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        Some(&token),
        Some(&m1c::idem_key("base")),
        Some(json!({"group": "shop", "values": shop_v, "confirm": true, "clear": []})),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::OK,
        "非密 shop 对照必须 200（410 不得误伤）：{b}"
    );
    let trade_v = json!({"min_order_cent": 0, "pay_timeout_minutes": 30, "after_sale_days": 7, "auto_confirm_days": 7, "cod_reminder_days": 3});
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        Some(&token),
        Some(&m1c::idem_key("baset")),
        Some(json!({"group": "trade", "values": trade_v, "confirm": true, "clear": []})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "非密 trade 对照必须 200：{b}");

    let snap_before: String =
        sqlx::query_scalar("SELECT row_to_json(s)::text FROM shop_settings s WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();

    // 4 组叠加组合测 NB-05 优先级（从最低 secret_clear_name 到最高 group_mismatch 逐级叠加触发源）。
    let cases: Vec<(Value, String, String, &str)> = vec![
        (
            json!({"group": "shop", "values": shop_v, "confirm": true, "clear": ["api_v3_key"]}),
            "shop".into(),
            "shop".into(),
            "secret_clear_name",
        ),
        (
            json!({"group": "shop", "values": {"wechat_mch_id": "1900001234"}, "confirm": true, "clear": ["api_v3_key"]}),
            "shop".into(),
            "shop".into(),
            "nested_payment_key",
        ),
        (
            json!({"group": "payment", "values": {"wechat_mch_id": "1900001234"}, "confirm": true, "clear": ["api_v3_key"]}),
            "payment".into(),
            "shop".into(),
            "query_group_present",
        ),
        (
            json!({"group": "payment", "values": {"wechat_mch_id": "1900001234"}, "confirm": true, "clear": ["api_v3_key"]}),
            "shop".into(),
            "payment".into(),
            "group_mismatch",
        ),
    ];
    for (body, qg, bg, expected_rc) in cases {
        let uri = format!("/api/v1/admin/settings/shop?group={qg}");
        let before_aud: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied'")
            .bind(staff.user_id).fetch_one(&p).await.unwrap();
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            &uri,
            Some(&token),
            Some(&m1c::idem_key("pri")),
            Some(body),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "{b}");
        m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
        m1c::assert_legacy_shop_details(&b["details"]);
        assert!(b.get("reason_code").is_none());
        let (rc, rf): (Option<String>, Value) = sqlx::query_as(
            "SELECT after_data->>'reason_code', after_data->'rejected_fields' FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
        ).bind(staff.user_id).fetch_one(&p).await.unwrap();
        assert_eq!(
            rc.as_deref(),
            Some(expected_rc),
            "主码优先级不符（期望 {expected_rc}）：{rf}"
        );
        let rf_arr = rf.as_array().expect("rejected_fields 数组");
        let strings: Vec<&str> = rf_arr.iter().map(|v| v.as_str().unwrap()).collect();
        let mut sorted = strings.clone();
        sorted.sort();
        assert_eq!(strings, sorted, "rejected_fields 已排序去重");
        assert!(!rf_arr.is_empty());
        let after_aud: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied'")
            .bind(staff.user_id).fetch_one(&p).await.unwrap();
        assert_eq!(after_aud, before_aud + 1, "每次 Staff 410 恰新增 1 条审计");
        let _ = bg;
    }

    // AC-LEGACY-07/08/09 精确 details 定位 + 审计主码/rejected_fields（R1.4/R3.6.2/R4.1）
    for (body, expected_rc, expected_details, expected_rf) in [
        (
            json!({"group":"payment","values":{"wechat_mch_id":"1900001234","notify_url":"https://mall.example.com/api/v1/callbacks/wechatpay/order","online_pay_enabled":true},"confirm":true,"clear":[]}),
            "body_group_payment",
            json!([
                {"field":"group","reason":"payment_fields_require_draft_publish_flow"},
                {"field":"values.notify_url","reason":"payment_fields_require_draft_publish_flow"},
                {"field":"values.online_pay_enabled","reason":"payment_fields_require_draft_publish_flow"},
                {"field":"values.wechat_mch_id","reason":"payment_fields_require_draft_publish_flow"},
            ]),
            json!([
                "group",
                "values.notify_url",
                "values.online_pay_enabled",
                "values.wechat_mch_id"
            ]),
        ),
        (
            json!({"group":"shop","values":{"shop_name":"正常店名","wechat_mch_serial_no":"SER","wechatpay_private_key":"-----BEGIN","refund_notify_url":"https://x/refund"},"confirm":true,"clear":[]}),
            "nested_payment_key",
            json!([
                {"field":"values.refund_notify_url","reason":"payment_fields_require_draft_publish_flow"},
                {"field":"values.wechat_mch_serial_no","reason":"payment_fields_require_draft_publish_flow"},
                {"field":"values.wechatpay_private_key","reason":"payment_fields_require_draft_publish_flow"},
            ]),
            json!([
                "values.refund_notify_url",
                "values.wechat_mch_serial_no",
                "values.wechatpay_private_key"
            ]),
        ),
        (
            json!({"group":"miniprogram","values":{"miniprogram_app_id":"wx123"},"confirm":true,"clear":["app_secret","wechatpay_api_v3_key"]}),
            "secret_clear_name",
            json!([
                {"field":"clear","index":0,"reason":"payment_fields_require_draft_publish_flow"},
                {"field":"clear","index":1,"reason":"payment_fields_require_draft_publish_flow"},
            ]),
            json!(["clear[0]", "clear[1]"]),
        ),
    ] {
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            Some(&token),
            Some(&m1c::idem_key("e0-shape")),
            Some(body),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "{b}");
        m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
        m1c::assert_legacy_shop_details(&b["details"]);
        assert_eq!(b["details"], expected_details, "E0-3 details 精确形状：{b}");
        let (rc, rf): (Option<String>, Value) = sqlx::query_as(
            "SELECT after_data->>'reason_code', after_data->'rejected_fields' FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
        ).bind(staff.user_id).fetch_one(&p).await.unwrap();
        assert_eq!(
            rc.as_deref(),
            Some(expected_rc),
            "{expected_rc} 审计主码：{b}"
        );
        assert_eq!(
            rf, expected_rf,
            "审计 rejected_fields（clear[i] 口径）：{rf}"
        );
    }

    // AC-LEGACY-03 query 攻击特征命中：HTTP details 为非行级 query.group 两键（无 index），审计主码 group_mismatch
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop?group=payment",
        Some(&token),
        Some(&m1c::idem_key("q-group")),
        Some(json!({"group": "shop", "values": shop_v, "confirm": true, "clear": []})),
    )
    .await;
    assert_eq!(s, StatusCode::GONE);
    m1c::assert_legacy_shop_details(&b["details"]);
    assert_eq!(
        b["details"],
        json!([{"field":"query.group","reason":"payment_fields_require_draft_publish_flow"}]),
        "AC-LEGACY-03 details 恰 field/reason 两键：{b}"
    );
    assert!(
        b.get("reason_code").is_none(),
        "响应无顶层 reason_code：{b}"
    );
    let (rc, rf): (Option<String>, Value) = sqlx::query_as(
        "SELECT after_data->>'reason_code', after_data->'rejected_fields' FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
    ).bind(staff.user_id).fetch_one(&p).await.unwrap();
    assert_eq!(
        rc.as_deref(),
        Some("group_mismatch"),
        "query+body 不一致主码：{b}"
    );
    assert_eq!(rf, json!(["query.group"]), "审计 rejected_fields：{rf}");

    // AC-LEGACY-09 对照：clear 仅含非密未知键时不触发 410，走普通校验路径（422 VALIDATION_FAILED）。
    for (body, tag) in [
        (
            json!({"group":"miniprogram","values":{"miniprogram_app_id":"wx123"},"confirm":true,"clear":["not_a_secret_field"]}),
            "ctl-a",
        ),
        (
            json!({"group":"shop","values":shop_v,"confirm":true,"clear":["not_a_secret_field"]}),
            "ctl-b",
        ),
    ] {
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            Some(&token),
            Some(&m1c::idem_key(tag)),
            Some(body),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{b}");
        assert_eq!(
            b["code"], "VALIDATION_FAILED",
            "非密 clear 不产 410 码：{b}"
        );
    }

    // 零部分写入：shop_settings 所有列（含 version/updated_at）与草稿表计数完全不变。
    let snap_after: String =
        sqlx::query_scalar("SELECT row_to_json(s)::text FROM shop_settings s WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        snap_before, snap_after,
        "410 攻击后 shop_settings 不得有任何部分写入"
    );
    m1c::reset_m1_state(&p).await;
}

/// N2 独立用例：group 首尾空白变体（" payment "、"shop " 等）单独走 410 收口，零 active 写入、
/// 审计独立留痕；不抢占 AC-LEGACY-09 `miniprogram` 的 `secret_clear_name` 主码。
#[tokio::test]
#[ignore = "需要真实数据库"]
async fn e0_3_whitespace_group_410_independent_zero_active_write() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "lgws",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        Some(&token),
        Some(&m1c::idem_key("ws-base")),
        Some(json!({
            "group":"shop",
            "values":{
                "shop_name":"空白变体基线","service_phone":"4000000000","service_note":"n",
                "logo_key":"","address":"a","business_hours":"9-18","notice":"n"
            },
            "confirm":true,
            "clear":[]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "基线 shop 写入应 200：{b}");

    let shop_snap_before: String =
        sqlx::query_scalar("SELECT row_to_json(s)::text FROM shop_settings s WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    let secrets_snap_before: String = sqlx::query_scalar(
        "SELECT COALESCE(md5(string_agg(name || ':' || encode(cipher_text, 'hex'), ',' ORDER BY name)), '') FROM app_secrets",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let pk_snap_before: i64 = sqlx::query_scalar("SELECT count(*) FROM wechat_platform_keys")
        .fetch_one(&p)
        .await
        .unwrap();

    let ws_bodies = [
        json!({"group":" payment ","values":{"cod_enabled":true},"confirm":true,"clear":[]}),
        json!({"group":"shop ","values":{"shop_name":"x"},"confirm":true,"clear":[]}),
        json!({"group":" payment","values":{"shop_name":"x"},"confirm":true,"clear":[]}),
        json!({"group":"payment ","values":{},"confirm":true,"clear":[]}),
        json!({"group":"payment\n","values":{"shop_name":"x"},"confirm":true,"clear":[]}),
        json!({"group":"\tshop","values":{"shop_name":"x"},"confirm":true,"clear":[]}),
        json!({"group":"shop ","values":{"shop_name":"x"},"confirm":true,"clear":["not_a_secret_field"]}),
    ];
    let mut expected_aud = 0i64;
    for (idx, body) in ws_bodies.into_iter().enumerate() {
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            Some(&token),
            Some(&m1c::idem_key(&format!("ws-{idx}"))),
            Some(body),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "空白变体必须 410：{b}");
        m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
        assert_eq!(
            b["details"],
            json!([{"field":"group","reason":"payment_fields_require_draft_publish_flow"}]),
            "空白变体 details 定位 field=group：{b}"
        );
        assert!(b.get("reason_code").is_none());
        expected_aud += 1;

        // 审计校验：每请求恰 +1，reason_code=group_mismatch（独立分支）、rejected_fields=["group"]、不挂具体 group。
        let cnt: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied'",
        )
        .bind(staff.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        let (rc, rf, grp, ver): (Option<String>, Value, Option<Value>, Option<i64>) = sqlx::query_as(
            "SELECT after_data->>'reason_code', after_data->'rejected_fields', after_data->'group', (after_data->>'schema_version')::bigint FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
        )
        .bind(staff.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(cnt, expected_aud, "每个 Staff 空白 410 恰新增 1 条审计");
        assert_eq!(rc.as_deref(), Some("group_mismatch"), "{rc:?}");
        assert_eq!(rf, json!(["group"]), "{rf}");
        assert!(grp.is_none(), "非精确 group 审计不挂 GroupKey：{grp:?}");
        assert_eq!(ver, Some(1));
    }

    // 匿名命中空白变体同样 410，且不写审计。
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        None,
        Some(&m1c::idem_key("ws-anon")),
        Some(json!({"group":" payment ","values":{},"confirm":true,"clear":[]})),
    )
    .await;
    assert_eq!(s, StatusCode::GONE, "匿名空白变体也 410：{b}");
    m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
    let null_actor_aud: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'settings.legacy_write.denied' AND actor_user_id IS NULL",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(null_actor_aud, 0, "匿名 410 不写审计");

    // 零 active 写入断言：shop_settings / app_secrets / 平台公钥表完全不变。
    let shop_snap_after: String =
        sqlx::query_scalar("SELECT row_to_json(s)::text FROM shop_settings s WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    let secrets_snap_after: String = sqlx::query_scalar(
        "SELECT COALESCE(md5(string_agg(name || ':' || encode(cipher_text, 'hex'), ',' ORDER BY name)), '') FROM app_secrets",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let pk_snap_after: i64 = sqlx::query_scalar("SELECT count(*) FROM wechat_platform_keys")
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(
        shop_snap_before, shop_snap_after,
        "shop_settings 零 active 变化"
    );
    assert_eq!(
        secrets_snap_before, secrets_snap_after,
        "app_secrets 零 active 变化"
    );
    assert_eq!(pk_snap_before, pk_snap_after, "平台公钥零变化");

    // 同测试内交叉确认：AC-LEGACY-09 主码 secret_clear_name 不被抢占；非密对照仍 422。
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/shop",
        Some(&token),
        Some(&m1c::idem_key("ws-after-legacy09")),
        Some(json!({"group":"miniprogram","values":{"miniprogram_app_id":"wx123"},"confirm":true,"clear":["app_secret","wechatpay_api_v3_key"]})),
    )
    .await;
    assert_eq!(s, StatusCode::GONE, "{b}");
    let (rc, rf): (Option<String>, Value) = sqlx::query_as(
        "SELECT after_data->>'reason_code', after_data->'rejected_fields' FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
    )
    .bind(staff.user_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(rc.as_deref(), Some("secret_clear_name"), "主码不被抢占");
    assert_eq!(rf, json!(["clear[0]", "clear[1]"]));

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb01_01_to_04_write_fence_rolling_rollback_off_and_db_outage() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let url = m1c::app_database_url();
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "fn",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;

    // 1) F1 rolling：新写 503 + Retry-After 30，E0-3 也 503，GET/E1/ready 正常，零新 revision/零业务写。
    let (r_f1, _s_f1, _) = m1c::build_m1_router(
        &url,
        m1c::test_cipher(),
        WriteFenceMode::Rolling,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let token = m1c::login_staff(&r_f1, &staff.login_name, m1c::PASSWORD).await;
    let rev_before: i64 = sqlx::query_scalar("SELECT count(*) FROM settings_revisions")
        .fetch_one(&p)
        .await
        .unwrap();
    let (_, dr_map, _) = m1c::state_group(&p, "map").await;
    let ver = m1c::shop_version(&p).await;

    let write_calls = vec![
        (
            Method::PUT,
            "/api/v1/admin/settings/drafts/map".to_owned(),
            json!({"expected_draft_revision": dr_map, "confirm": true, "current_password": m1c::PASSWORD, "values": {}, "secrets": {"amap_key": "fence-test-key-1"}, "clears": []}),
        ),
        (
            Method::POST,
            "/api/v1/admin/settings/drafts/map/discard".to_owned(),
            json!({"expected_draft_revision": dr_map, "expected_version": ver, "confirm": true, "current_password": m1c::PASSWORD}),
        ),
        (
            Method::POST,
            "/api/v1/admin/settings/drafts/map/rollback".to_owned(),
            json!({"target_revision_no": 1, "reason": "fence test", "expected_draft_revision": dr_map, "expected_version": ver, "confirm": true, "current_password": m1c::PASSWORD}),
        ),
        (
            Method::POST,
            "/api/v1/admin/settings/publish".to_owned(),
            json!({"groups": ["map"], "draft_revisions": {"map": dr_map}, "expected_version": ver, "confirm": true, "current_password": m1c::PASSWORD, "attestations": m1c::all_attestations()}),
        ),
        (
            Method::POST,
            "/api/v1/admin/settings/reload".to_owned(),
            json!({}),
        ),
        (
            Method::PUT,
            "/api/v1/admin/settings/shop".to_owned(),
            json!({"group": "shop", "values": {"shop_name": "fence"}, "confirm": true, "clear": []}),
        ),
        (
            Method::PUT,
            "/api/v1/admin/settings/miniprogram".to_owned(),
            json!({"app_secret": "x"}),
        ),
    ];
    for (m, uri, body) in write_calls {
        let (s, h, b) = m1c::send_raw(
            &r_f1,
            m,
            &uri,
            Some(&token),
            Some(&m1c::idem_key("f1")),
            &[],
            Some(body.to_string().into_bytes()),
        )
        .await;
        assert_eq!(
            s,
            StatusCode::SERVICE_UNAVAILABLE,
            "F1 rolling 应拦 {uri}：{b}"
        );
        write_fence_503(&b, &h);
    }
    // F1 下 E2-V 也 503（只有 F2 放行 E2-V）。
    let (s, h, b) = m1c::send_raw(&r_f1, Method::POST, "/api/v1/admin/settings/shop/revert-env", Some(&token), Some(&m1c::idem_key("f1v")), &[], Some(json!({"expected_version": ver, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD}).to_string().into_bytes())).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    write_fence_503(&b, &h);

    // GET 与 E1 正常、ready 200 且 fence check 展示 rolling。
    let (s, _) = m1c::get_state(&r_f1, &token).await;
    assert_eq!(s, StatusCode::OK);
    let (s, rb) = m1c::call(&r_f1, Method::GET, "/health/ready", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(rb.to_string().contains("rolling"));
    let (s, _) = m1c::call(&r_f1, Method::GET, "/health/live", None, None, None).await;
    assert_eq!(s, StatusCode::OK);
    let rev_after_f1: i64 = sqlx::query_scalar("SELECT count(*) FROM settings_revisions")
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(rev_before, rev_after_f1, "F1 拦截不得写新 revision");

    // 2) F2 rollback：E2-P/E2-D/E6 503，E2-V 200 且回 env；随后切 off 后旧路由 410 与正常写恢复。
    let (r_f2, _s_f2, _) = m1c::build_m1_router(
        &url,
        m1c::test_cipher(),
        WriteFenceMode::Rollback,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    for (m, uri, body) in [
        (
            Method::POST,
            "/api/v1/admin/settings/publish".to_owned(),
            json!({"groups": ["map"], "draft_revisions": {"map": dr_map}, "expected_version": ver, "confirm": true, "current_password": m1c::PASSWORD, "attestations": m1c::all_attestations()}),
        ),
        (
            Method::POST,
            "/api/v1/admin/settings/reload".to_owned(),
            json!({}),
        ),
        (
            Method::PUT,
            "/api/v1/admin/settings/drafts/map".to_owned(),
            json!({"expected_draft_revision": dr_map, "confirm": true, "current_password": m1c::PASSWORD, "values": {}}),
        ),
    ] {
        let (s, h, b) = m1c::send_raw(
            &r_f2,
            m,
            &uri,
            Some(&token),
            Some(&m1c::idem_key("f2")),
            &[],
            Some(body.to_string().into_bytes()),
        )
        .await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "F2 应拦 {uri}：{b}");
        write_fence_503(&b, &h);
    }
    let ver_f2 = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2v(&r_f2, &token, json!({"expected_version": ver_f2, "reason_code": "rollback_image", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK, "F2 放行 E2-V 回切 env：{b}");
    assert_eq!(b["payment_source_mode"], "env");
    assert_eq!(b["online_pay_enabled"], false);
    assert_eq!(m1c::shop_version(&p).await, ver_f2 + 1);

    let (r_off, _s_off, _) = m1c::build_m1_router(
        &url,
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let (s, b) = m1c::call(
        &r_off,
        Method::PUT,
        "/api/v1/admin/settings/miniprogram",
        Some(&token),
        Some(&m1c::idem_key("off")),
        Some(json!({"app_secret": "x".repeat(32), "confirm": true})),
    )
    .await;
    assert_eq!(s, StatusCode::GONE, "off 后旧路由恢复 410：{b}");
    let (s, b) = m1c::e2d_pass(
        &r_off,
        &token,
        "map",
        m1c::state_group(&p, "map").await.1,
        json!({}),
        json!({"amap_key": "after-fence-key-123"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "off 后 E2-D 恢复：{b}");

    // 3) AC-RB01-04：DB 连接池关闭（不可达）时，栅栏判定不查库 → E2-P 仍 503 SETTINGS_WRITE_FENCE_ACTIVE、/health/live 200。
    let adapter = Arc::new(
        b2b_adapters::pg::PgAdapter::connect_lazy(
            "postgres://b2b_login:ci_login_only@127.0.0.1:59999/m1_unreachable",
            2,
        )
        .expect("惰性连接池构造成功"),
    );
    let state_dead = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(200),
        b2b_core::ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    )
    .with_secret_cipher(Arc::new(m1c::test_cipher()))
    .with_config_center_settings(
        Default::default(),
        m1c::public_base(),
        WriteFenceMode::Rolling,
        false,
        m1c::hmac_keys(),
    );
    let r_dead = b2b_app::build_router(state_dead);
    let (s, b) = m1c::call(&r_dead, Method::POST, "/api/v1/admin/settings/publish", Some(&token), Some(&m1c::idem_key("dead")), Some(json!({"groups": ["map"], "draft_revisions": {"map": 1}, "expected_version": 1, "confirm": true, "current_password": m1c::PASSWORD, "attestations": m1c::all_attestations()}))).await;
    assert_eq!(
        s,
        StatusCode::SERVICE_UNAVAILABLE,
        "DB 不可达时栅栏仍 503：{b}"
    );
    assert_eq!(
        b["code"], "SETTINGS_WRITE_FENCE_ACTIVE",
        "不得因 DB 不可用变成 500：{b}"
    );
    let (s, _) = m1c::call(&r_dead, Method::GET, "/health/live", None, None, None).await;
    assert_eq!(s, StatusCode::OK, "DB 不可达不影响 /health/live");

    m1c::reset_m1_state(&p).await;
}

// ===========================================================================
// AC-RB02 迁移终态/verify、app_secret_drafts CHECK、角色权限闭集
// ===========================================================================

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb02_01_schema_34_and_verify_files_including_0003() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    sqlx::query("UPDATE shop_settings SET logo_key = '', address = '', business_hours = '', notice = '' WHERE id = 1")
        .execute(&p).await.unwrap();
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM schema_migrations ORDER BY version")
            .fetch_all(&p)
            .await
            .unwrap();
    assert_eq!(
        versions,
        (1..=34i64).collect::<Vec<i64>>(),
        "schema_migrations 恰 1..=34 连续版本"
    );
    let dirty_cols: i64 = sqlx::query_scalar("SELECT count(*) FROM information_schema.columns WHERE table_name = 'schema_migrations' AND column_name = 'dirty'")
        .fetch_one(&p).await.unwrap();
    assert_eq!(dirty_cols, 0, "迁移表无 dirty 列");
    assert_eq!(b2b_adapters::migrate::EXPECTED_SCHEMA_VERSION, 34);

    for up in [
        include_str!("../../../migrations/verify/0031_upgrade_assert.sql"),
        include_str!("../../../migrations/verify/0032_upgrade_assert.sql"),
        include_str!("../../../migrations/verify/0033_upgrade_assert.sql"),
        include_str!("../../../migrations/verify/0034_upgrade_assert.sql"),
    ] {
        assert!(
            !up.contains("SET ROLE"),
            "四位 upgrade_assert 不得含 SET ROLE"
        );
        assert!(!up.contains("DROP TABLE"), "upgrade_assert 不得破坏性 DDL");
    }
    let u31 = include_str!("../../../migrations/verify/0031_upgrade_assert.sql");
    assert!(
        u31.contains("permission_groups"),
        "0031_upgrade_assert 保留无组持码状态断言"
    );
    let f31 =
        include_str!("../../../migrations/verify/0031_settings_credentials_closure_assert.sql");
    assert!(
        !f31.contains("array_agg(pg")
            && !f31.contains("SELECT count(*) FROM permission_groups WHERE permissions @>"),
        "0031 终态 assert 不再含可变权限状态断言"
    );
    assert!(f31.contains("app_secrets_name_check"));

    // AC-RB02-01：原样未改的 0003 与 0025 终态、0031–0034 终态在 DB34 全绿：用 psql -f 原文件跑（超户 URL）。
    for rel in [
        "0003_catalog_pricing_assert.sql",
        "0025_admin_settings_and_secrets_assert.sql",
        "0031_settings_credentials_closure_assert.sql",
        "0032_settings_drafts_payment_identity_assert.sql",
        "0033_sun_code_scene_and_caches_assert.sql",
        "0034_wechat_user_bindings_assert.sql",
    ] {
        let full = format!(
            "{}/../../migrations/verify/{rel}",
            env!("CARGO_MANIFEST_DIR")
        );
        let db_url = m1c::admin_database_url();
        let out = tokio::task::spawn_blocking(move || {
            Command::new("psql")
                .arg(db_url)
                .arg("-v")
                .arg("ON_ERROR_STOP=1")
                .arg("-q")
                .arg("-f")
                .arg(&full)
                .output()
                .expect("执行 psql verify")
        })
        .await
        .expect("join psql task");
        assert!(
            out.status.success(),
            "{rel} 在 DB34 必须全绿：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // AC-RB02-05：升级断言与终态断言职责分离、0003 与 0025_upgrade_assert 相对 HEAD 零改动。
    let u25 = include_str!("../../../migrations/verify/0025_upgrade_assert.sql");
    assert!(
        u25.contains("v_versions IS DISTINCT FROM '1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25'")
            && u25.contains("OR NOT has_table_privilege('b2b_ro', 'app_secrets', 'SELECT')")
            && u25.contains("OR has_table_privilege('b2b_app', 'app_secrets', 'UPDATE')")
            && !u25.contains("app_secrets_meta"),
        "0025_upgrade_assert 保持升级期历史语义（1..25、b2b_ro 可读基表、无 meta 视图）"
    );
    let f25 = include_str!("../../../migrations/verify/0025_admin_settings_and_secrets_assert.sql");
    assert!(
        f25.contains("NOT has_table_privilege('b2b_ro', 'app_secrets', 'SELECT')")
            && f25.contains("has_table_privilege('b2b_ro', 'app_secrets_meta', 'SELECT')"),
        "0025 终态断言验证反转语义（b2b_ro 基表不可读、meta 视图可读）"
    );
    let ci_txt = include_str!("../../../.github/workflows/ci.yml");
    assert!(
        ci_txt.contains(
            "psql \"$UPGRADE_URL\" -v ON_ERROR_STOP=1 -f migrations/verify/0025_upgrade_assert.sql"
        ),
        "CI 升级阶段在版本 25 执行 0025_upgrade_assert.sql"
    );
    for needle in [
        "-f migrations/verify/0003_catalog_pricing_assert.sql",
        "-f migrations/verify/0025_admin_settings_and_secrets_assert.sql",
        "-f migrations/verify/0031_settings_credentials_closure_assert.sql",
        "-f migrations/verify/0032_settings_drafts_payment_identity_assert.sql",
        "-f migrations/verify/0033_sun_code_scene_and_caches_assert.sql",
        "-f migrations/verify/0034_wechat_user_bindings_assert.sql",
    ] {
        assert!(ci_txt.contains(needle), "CI 终态 verify 缺 {needle}");
    }
    // AC-RB02-01：0031_upgrade_assert 只在升级 job 版本 31 阶段执行并含「无组持码」，终态 assert 不含该可变检查。
    let u31 = include_str!("../../../migrations/verify/0031_upgrade_assert.sql");
    assert!(u31.contains("permission_groups") && u31.contains("settings.credentials.manage"));
    let f31 =
        include_str!("../../../migrations/verify/0031_settings_credentials_closure_assert.sql");
    assert!(
        !f31.contains("permission_groups"),
        "终态 0031 assert 不含无组持码可变态检查"
    );
    assert!(
        !ci_txt.contains(
            "psql \"$DATABASE_URL\" -v ON_ERROR_STOP=1 -f migrations/verify/0031_upgrade_assert.sql"
        ) && !ci_txt.contains(
            "psql \"$DATABASE_URL\" -v ON_ERROR_STOP=1 -f migrations/verify/0025_upgrade_assert.sql"
        ),
        "终态 verify 不在 $DATABASE_URL 上执行 0031/0025 upgrade_assert"
    );
    let exec31 = ci_txt.find("执行 \\[31\\]").expect("ci 含执行 [31] 断言");
    let up31 = ci_txt
        .find(
            "psql \"$UPGRADE_URL\" -v ON_ERROR_STOP=1 -f migrations/verify/0031_upgrade_assert.sql",
        )
        .expect("ci 0031 upgrade assert 位置");
    let exec32 = ci_txt.find("执行 \\[32\\]").expect("ci 含执行 [32] 断言");
    assert!(
        exec31 < up31 && up31 < exec32,
        "0031_upgrade_assert 仅在版本 31 迁移后、32 阶段前执行"
    );
    let exec25 = ci_txt.find("0025 阶段版本").unwrap_or_else(|| {
        ci_txt
            .find("0025_upgrade_assert.sql")
            .expect("ci 0025 upgrade assert")
    });
    let up25 = ci_txt
        .find("migrations/verify/0025_upgrade_assert.sql")
        .expect("0025_upgrade 引用");
    assert!(up25 >= exec25, "0025_upgrade_assert 在 25 阶段迁移后执行");

    let repo_root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let diff_status = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "diff",
            "--quiet",
            "HEAD",
            "--",
            "migrations/verify/0025_upgrade_assert.sql",
            "migrations/verify/0003_catalog_pricing_assert.sql",
        ])
        .status()
        .expect("执行 git diff --quiet");
    assert!(
        diff_status.success(),
        "0025_upgrade_assert.sql 与 0003_catalog_pricing_assert.sql 相对 HEAD 必须零 diff"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb02_02_to_04_draft_check_and_roles_acl_real_sessions() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;

    // 1) app_secret_drafts ck_asd_group_field：5 合法组合可插；2 非法组合各在独立事务报 23514（非 25P02）后 rollback。
    let tag_u = m1c::run_tag();
    let seed_uid: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m1_ck_uid_{tag_u}"))
        .fetch_one(&p)
        .await
        .unwrap();
    let valid_pairs = [
        ("payment", "api_v3_key"),
        ("payment", "mch_private_key"),
        ("miniprogram", "app_secret"),
        ("map", "amap_key"),
        ("map", "amap_security_code"),
    ];
    for (g, f) in valid_pairs {
        sqlx::query("INSERT INTO app_secret_drafts (\"group\", field, cipher_text, nonce, key_version, updated_by) VALUES ($1, $2, decode(repeat('ab', 48), 'hex'), decode('000000000000000000000000', 'hex'), 1, $3) ON CONFLICT (\"group\", field) DO NOTHING")
            .bind(g).bind(f).bind(seed_uid).execute(&p).await.unwrap_or_else(|e| panic!("合法组合 {g}/{f} 应可插：{e}"));
    }
    sqlx::query("DELETE FROM app_secret_drafts")
        .execute(&p)
        .await
        .unwrap();
    for (g, f) in [("sun_code", "app_secret"), ("payment", "previous")] {
        let mut tx = p.begin().await.unwrap();
        let err = sqlx::query("INSERT INTO app_secret_drafts (\"group\", field, cipher_text, nonce, key_version, updated_by) VALUES ($1, $2, decode(repeat('ab', 48), 'hex'), decode('000000000000000000000000', 'hex'), 1, $3)")
            .bind(g).bind(f).bind(seed_uid).execute(&mut *tx).await.expect_err("非法组合必须报 CHECK 违反");
        let sqlstate = err
            .as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.into_owned())
            .unwrap_or_default();
        assert_eq!(sqlstate, "23514", "预期 23514 而非 {sqlstate}：{err}");
        assert_ne!(sqlstate, "25P02");
        assert_eq!(
            err.as_database_error().and_then(|d| d.constraint()),
            Some("ck_asd_group_field")
        );
        tx.rollback().await.unwrap();
        let one: i32 = sqlx::query_scalar("SELECT 1").fetch_one(&p).await.unwrap();
        assert_eq!(one, 1);
    }
    sqlx::query("DELETE FROM app_secret_drafts")
        .execute(&p)
        .await
        .unwrap();

    // 2) 真实非超户登录会话：`b2b_login`（非超户，b2b_app 成员）会话内 `SET LOCAL ROLE b2b_app`。
    let app_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&m1c::app_database_url())
        .await
        .unwrap();
    let who: String = sqlx::query_scalar("SELECT current_user")
        .fetch_one(&app_pool)
        .await
        .unwrap();
    assert_eq!(who, "b2b_login", "正向/负向须用 b2b_login 非超户登录会话");
    let super_flag: bool =
        sqlx::query_scalar("SELECT rolsuper FROM pg_roles WHERE rolname = current_user")
            .fetch_one(&app_pool)
            .await
            .unwrap();
    assert!(!super_flag);

    // b2b_app 负向权限矩阵（R2.5：列级 UPDATE 白名单、不可变表/状态行无 DELETE、视图不可写）。
    let b2b_app_negatives = [
        "UPDATE app_secrets SET name = 'forbidden_rename'",
        "UPDATE wechat_platform_keys SET rotated_at = now()",
        "UPDATE wechat_platform_keys SET not_before = now()",
        "UPDATE wechat_platform_keys SET public_key_pem = 'x'",
        "UPDATE wechat_platform_keys SET key_id = 'other'",
        "DELETE FROM wechat_platform_keys WHERE false",
        "UPDATE settings_revisions SET change_summary = 'mutated'",
        "UPDATE settings_revisions SET payload = payload",
        "DELETE FROM settings_revisions WHERE false",
        "DELETE FROM settings_group_state WHERE false",
        "DELETE FROM wechat_user_bindings WHERE false",
        "UPDATE wechat_user_bindings SET openid = 'other'",
        "INSERT INTO app_secrets_meta (name, key_version) VALUES ('x', 1)",
    ];
    for sql in b2b_app_negatives {
        let mut conn = app_pool.acquire().await.unwrap();
        sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
        sqlx::query("SET LOCAL ROLE b2b_app")
            .execute(&mut *conn)
            .await
            .unwrap();
        let err = sqlx::query(sql)
            .execute(&mut *conn)
            .await
            .expect_err(&format!("b2b_app 应被拒：{sql}"));
        let code = err
            .as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.into_owned())
            .unwrap_or_default();
        assert_eq!(
            code, "42501",
            "b2b_app 预期 42501 实得 {code}：{sql} -> {err}"
        );
        sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();
    }

    // app_secrets 六名闭集 CHECK：第 7 个名字在写库时 23514 app_secrets_name_check。
    {
        let mut conn = app_pool.acquire().await.unwrap();
        sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
        sqlx::query("SET LOCAL ROLE b2b_app")
            .execute(&mut *conn)
            .await
            .unwrap();
        let err = sqlx::query("INSERT INTO app_secrets (name, cipher_text, nonce, key_version) VALUES ('not_in_six_names', decode(repeat('ab', 48), 'hex'), decode('000000000000000000000000', 'hex'), 1)")
            .execute(&mut *conn).await.expect_err("第 7 个秘密名必须拒绝");
        assert_eq!(
            err.as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.into_owned())
                .as_deref(),
            Some("23514")
        );
        assert_eq!(
            err.as_database_error().and_then(|d| d.constraint()),
            Some("app_secrets_name_check")
        );
        sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();
    }

    // b2b_app 正向：app_secrets SELECT + 列级 UPDATE(cipher_text)；app_secrets_meta 三列 SELECT、cipher_text → 42703；shop_settings/salesperson_invites 可读。
    {
        let mut conn = app_pool.acquire().await.unwrap();
        sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
        sqlx::query("SET LOCAL ROLE b2b_app")
            .execute(&mut *conn)
            .await
            .unwrap();
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM app_secrets")
            .fetch_one(&mut *conn)
            .await
            .expect("b2b_app 可读 app_secrets");
        sqlx::query("UPDATE app_secrets SET cipher_text = cipher_text")
            .execute(&mut *conn)
            .await
            .expect("b2b_app 列级 UPDATE cipher_text 允许");
        sqlx::query("UPDATE wechat_platform_keys SET status = status, retired_after = retired_after, emergency_retired = emergency_retired")
            .execute(&mut *conn)
            .await
            .expect("b2b_app 列级 UPDATE status/retired_after/emergency_retired 允许");
        sqlx::query(
            "UPDATE wechat_user_bindings SET last_login_at = last_login_at, unionid = unionid",
        )
        .execute(&mut *conn)
        .await
        .expect("b2b_app 列级 UPDATE last_login_at/unionid 允许");
        sqlx::query("INSERT INTO settings_revisions (config_version, \"group\", revision_no, payload, attestations) VALUES (999999999, 'map', 999999, '{}'::jsonb, '[]'::jsonb)")
            .execute(&mut *conn)
            .await
            .expect("b2b_app INSERT settings_revisions 允许（事务末 ROLLBACK）");
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM shop_settings")
            .fetch_one(&mut *conn)
            .await
            .expect("b2b_app 可读 shop_settings");
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM salesperson_invites")
            .fetch_one(&mut *conn)
            .await
            .expect("b2b_app 可读 salesperson_invites");
        let _: Vec<(Option<String>, Option<i16>)> =
            sqlx::query_as("SELECT name, key_version FROM app_secrets_meta")
                .fetch_all(&mut *conn)
                .await
                .expect("app_secrets_meta 三列可读");
        let err = sqlx::query("SELECT cipher_text FROM app_secrets_meta LIMIT 1")
            .fetch_one(&mut *conn)
            .await
            .expect_err("app_secrets_meta 无 cipher_text 列");
        assert_eq!(
            err.as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.into_owned())
                .as_deref(),
            Some("42703"),
            "cipher_text 应为 42703"
        );
        sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();
    }
    app_pool.close().await;

    // 3) `b2b_ro` 九表零 SELECT 权限：超户仅做测试准备（创建非超户 LOGIN 角色并 GRANT b2b_ro），真实以该非超户角色登录执行 SET LOCAL ROLE b2b_ro。
    let ro_login_role = format!("b2bro_t{}", &m1c::run_tag()[..9]);
    let ro_pwd = "ci_ro_login_only_pass";
    let _ = sqlx::query(&format!("DROP ROLE IF EXISTS {ro_login_role}"))
        .execute(&p)
        .await;
    sqlx::query(&format!(
        "CREATE ROLE {ro_login_role} LOGIN PASSWORD '{ro_pwd}' NOSUPERUSER NOCREATEDB NOCREATEROLE"
    ))
    .execute(&p)
    .await
    .expect("超户准备非超户测试登录角色");
    sqlx::query(&format!("GRANT b2b_ro TO {ro_login_role}"))
        .execute(&p)
        .await
        .expect("授予 b2b_ro");

    let db_name = m1c::app_database_url()
        .rsplit('/')
        .next()
        .unwrap()
        .split('?')
        .next()
        .unwrap()
        .to_owned();
    let ro_url = format!("postgres://{ro_login_role}:{ro_pwd}@localhost:5432/{db_name}");
    let ro_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&ro_url)
        .await
        .expect("非超户 b2b_ro 登录连接");
    let ro_user: String = sqlx::query_scalar("SELECT current_user")
        .fetch_one(&ro_pool)
        .await
        .unwrap();
    assert_eq!(ro_user, ro_login_role);
    let ro_super: bool =
        sqlx::query_scalar("SELECT rolsuper FROM pg_roles WHERE rolname = current_user")
            .fetch_one(&ro_pool)
            .await
            .unwrap();
    assert!(!ro_super, "验证会话必须是非超户登录角色");

    let nine_ro_tables = [
        "app_secrets",
        "settings_drafts",
        "app_secret_drafts",
        "settings_group_state",
        "settings_revisions",
        "wechat_platform_keys",
        "wx_token_cache",
        "wx_sun_code_cache",
        "wechat_user_bindings",
    ];
    for tbl in nine_ro_tables {
        let mut conn = ro_pool.acquire().await.unwrap();
        sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
        sqlx::query("SET LOCAL ROLE b2b_ro")
            .execute(&mut *conn)
            .await
            .unwrap();
        let err = sqlx::query(&format!("SELECT * FROM {tbl} LIMIT 1"))
            .execute(&mut *conn)
            .await
            .expect_err("b2b_ro SELECT 封闭表须 42501");
        assert_eq!(
            err.as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.into_owned())
                .as_deref(),
            Some("42501"),
            "b2b_ro SELECT {tbl}"
        );
        sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();
    }
    // b2b_ro 正向：app_secrets_meta 三列、shop_settings、salesperson_invites 可读；app_secrets_meta.cipher_text 为 42703；
    // salesperson_invites 的 INSERT/UPDATE/DELETE 仍 42501（AC-RB02-03）。
    {
        let mut conn = ro_pool.acquire().await.unwrap();
        sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
        sqlx::query("SET LOCAL ROLE b2b_ro")
            .execute(&mut *conn)
            .await
            .unwrap();
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM app_secrets_meta")
            .fetch_one(&mut *conn)
            .await
            .expect("b2b_ro 可读 app_secrets_meta");
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM shop_settings")
            .fetch_one(&mut *conn)
            .await
            .expect("b2b_ro 可读 shop_settings");
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM salesperson_invites")
            .fetch_one(&mut *conn)
            .await
            .expect("b2b_ro 可读 salesperson_invites（基线 SELECT 权限保留）");
        let err = sqlx::query("SELECT cipher_text FROM app_secrets_meta LIMIT 1")
            .fetch_one(&mut *conn)
            .await
            .expect_err("b2b_ro 不可见 cipher_text 列");
        assert_eq!(
            err.as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.into_owned())
                .as_deref(),
            Some("42703")
        );
        sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();

        for bad_sql in [
            "INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target) VALUES ('ro_forbidden_tok', 1, 'home')",
            "UPDATE salesperson_invites SET token = token",
            "DELETE FROM salesperson_invites",
        ] {
            sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
            sqlx::query("SET LOCAL ROLE b2b_ro")
                .execute(&mut *conn)
                .await
                .unwrap();
            let err = sqlx::query(bad_sql)
                .execute(&mut *conn)
                .await
                .expect_err("b2b_ro 对 salesperson_invites 写操作须 42501");
            assert_eq!(
                err.as_database_error()
                    .and_then(|d| d.code())
                    .map(|c| c.into_owned())
                    .as_deref(),
                Some("42501"),
                "b2b_ro 预期 42501：{bad_sql}"
            );
            sqlx::query("ROLLBACK").execute(&mut *conn).await.unwrap();
        }
    }
    ro_pool.close().await;
    sqlx::query(&format!("REVOKE b2b_ro FROM {ro_login_role}"))
        .execute(&p)
        .await
        .ok();
    sqlx::query(&format!("DROP ROLE IF EXISTS {ro_login_role}"))
        .execute(&p)
        .await
        .expect("清理测试角色");

    m1c::reset_m1_state(&p).await;
}

// ===========================================================================
// AC-DRAFT-04、AC-RB03、AC-ATTR 与草稿/发布不变量属性测试
// ===========================================================================

async fn build_off_router() -> axum::Router {
    let (r, _, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    r
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_draft_04_map_two_secrets_publish_and_e1() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "d4",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let (_, dr0, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr0,
        json!({}),
        json!({"amap_key": "map-amap-key-d4-0001", "amap_security_code": "map-amap-sec-d4-0002"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-D map 两秘密：{b}");
    let ndr = b["draft_revision"].as_i64().unwrap();
    assert!(m1c::state_group(&p, "map").await.2, "保存后草稿 dirty");

    let ver = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": ndr}),
        ver,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-P map：{b}");
    assert_eq!(b["unchanged"], false);

    let cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app_secrets WHERE name IN ('amap_key', 'amap_security_code') AND key_version = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(cnt, 2, "app_secrets 出现 amap_key/amap_security_code 两行");

    let (s, st) = m1c::get_state(&router, &token).await;
    assert_eq!(s, StatusCode::OK, "E1：{st}");
    assert_eq!(st["map"]["amap_key_state"]["configured"], true);
    assert_eq!(st["map"]["amap_key_state"]["key_version"].as_i64(), Some(1));
    assert!(
        st["map"]["amap_key_state"]["masked_tail"].is_string(),
        "E1 掩码字段存在：{st}"
    );
    assert!(
        !m1c::state_group(&p, "map").await.2,
        "发布后 draft_dirty=false"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn e2x_discard_e2r_rollback_and_sun_code_permission() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    sqlx::query("UPDATE settings_group_state SET draft_revision = 1, draft_dirty = false WHERE \"group\" = 'payment'")
        .execute(&p).await.unwrap();
    let router = build_off_router().await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "rb3",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let (ar0, dr1_map, dirty0) = m1c::state_group(&p, "map").await;
    assert!(!dirty0);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr1_map,
        json!({}),
        json!({"amap_key": "draft-amap-key-abc-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-D 首次写：{b}");
    let dr_after_1 = b["draft_revision"].as_i64().unwrap();
    assert_eq!(dr_after_1, dr1_map + 1);
    let (ar1, dr1, dirty1) = m1c::state_group(&p, "map").await;
    assert_eq!(ar1, ar0, "active_revision 指针不应在 E2-D 改变");
    assert_eq!(dr1, dr_after_1);
    assert!(dirty1, "E2-D 后 draft_dirty=true");
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr_after_1,
        json!({}),
        json!({"amap_key": "draft-amap-key-abc-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-D unchanged：{b}");
    assert_eq!(b["unchanged"], true, "同内容幂等须 unchanged=true：{b}");
    assert_eq!(m1c::state_group(&p, "map").await.1, dr_after_1);

    // E2-X 丢弃草稿
    let (_, dr_x0, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr_x0,
        json!({}),
        json!({"amap_key": "to-be-discarded-key-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let dr_x1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/drafts/map/discard",
        Some(&token),
        Some(&m1c::idem_key("dx-np")),
        Some(json!({"expected_draft_revision": dr_x1, "expected_version": m1c::shop_version(&p).await, "confirm": true})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["field"] == "current_password" && d["reason"] == "required")
    );
    let pub_ver = m1c::shop_version(&p).await;
    let (s, b) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/drafts/map/discard", Some(&token), Some(&m1c::idem_key("dx")), Some(json!({"expected_draft_revision": dr_x1, "expected_version": pub_ver, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::OK, "E2-X 成功：{b}");
    let (ar_x2, dr_x2, dirty_x2) = m1c::state_group(&p, "map").await;
    assert_eq!(dr_x2, dr_x1 + 1);
    assert!(!dirty_x2);
    assert_eq!(ar_x2, ar1);
    let ds_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app_secret_drafts WHERE \"group\" = 'map' AND field = 'amap_key'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ds_left, 0, "丢弃草稿后秘密草稿行清除");

    // E2-R 回滚生成草稿
    let (_, dr_r0, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/drafts/map/rollback", Some(&token), Some(&m1c::idem_key("rb404")), Some(json!({"target_revision_no": 999999, "reason": "test rollback target missing", "expected_draft_revision": dr_r0, "expected_version": pub_ver, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "目标 revision 不存在 404：{b}");
    let (s, _) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/drafts/map/rollback", Some(&token), Some(&m1c::idem_key("rbx1")), Some(json!({"target_revision_no": ar_x2, "target_config_version": pub_ver, "reason": "both targets", "expected_draft_revision": dr_r0, "expected_version": pub_ver, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, b) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/drafts/map/rollback", Some(&token), Some(&m1c::idem_key("rbok")), Some(json!({"target_config_version": pub_ver, "reason": "回滚到已发布版本生成草稿", "expected_draft_revision": dr_r0, "expected_version": pub_ver, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::OK, "E2-R 应 200：{b}");
    let (ar_r1, dr_r1, _) = m1c::state_group(&p, "map").await;
    assert_eq!(ar_r1, ar_x2, "E2-R 不改 active_revision 指针");
    assert_eq!(dr_r1, dr_r0 + 1);
    assert_eq!(
        m1c::shop_version(&p).await,
        pub_ver,
        "E2-R 不 bump 全局 version"
    );

    // sun_code 权限差异
    let sm_only = m1c::seed_staff(&p, &tag, "smsc", &["settings.manage"], m1c::PASSWORD).await;
    let sm_token = m1c::login_staff(&router, &sm_only.login_name, m1c::PASSWORD).await;
    let (_, sc_dr, _) = m1c::state_group(&p, "sun_code").await;
    let (s, b) = m1c::e2d_pass(&router, &sm_token, "sun_code", sc_dr, json!({"sun_code_width": 600, "line_color": "#000000", "is_hyaline": false, "env_version": "release"}), json!({}), json!([])).await;
    assert_eq!(
        s,
        StatusCode::OK,
        "sun_code 允许 settings.manage 且免密码：{b}"
    );
    let (s, b) = m1c::e2d_pass(
        &router,
        &sm_token,
        "map",
        m1c::state_group(&p, "map").await.1,
        json!({}),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "map E2-D 需要 credentials.manage：{b}"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb03_01_draft_revision_state_columns_and_callback_url_canonical() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    sqlx::query("UPDATE settings_group_state SET draft_revision = 1, draft_dirty = false WHERE \"group\" = 'payment'")
        .execute(&p).await.unwrap();
    let router = build_off_router().await;
    let staff = m1c::seed_staff(&p, &m1c::run_tag(), "rb31", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    let (ar0, _, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        1,
        m1c::payment_values("", "wx0123456789abcdef", false, &origin),
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-D payment 首存：{b}");
    let (ar1, dr1, dirty1) = m1c::state_group(&p, "payment").await;
    assert_eq!(
        (ar1, dr1, dirty1),
        (ar0, 2, true),
        "settings_group_state 列精确断言"
    );

    let bad_cols: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns WHERE table_name = 'settings_drafts' AND column_name IN ('draft_revision', 'draft_dirty')",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        bad_cols, 0,
        "settings_drafts 无 draft_revision/draft_dirty 列"
    );

    let dpl: Value =
        sqlx::query_scalar("SELECT payload FROM settings_drafts WHERE \"group\" = 'payment'")
            .fetch_one(&p)
            .await
            .unwrap();
    let dpl_s = dpl.to_string();
    assert!(
        !dpl_s.contains(m1c::APIV3_KEY),
        "草稿 payload 不含 api_v3 明文"
    );
    assert!(!dpl_s.contains("PRIVATE KEY"), "草稿 payload 不含私钥明文");
    assert!(
        !dpl_s.contains("fingerprint"),
        "草稿 payload 不含秘密引用对象"
    );
    assert!(dpl.get("api_v3_key").is_none() && dpl.get("mch_private_key").is_none());

    let draft_rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT field, cipher_text FROM app_secret_drafts WHERE \"group\" = 'payment' ORDER BY field",
    )
    .fetch_all(&p)
    .await
    .unwrap();
    assert_eq!(
        draft_rows.len(),
        2,
        "秘密只在 app_secret_drafts（payment 2 行）"
    );
    for (f, ct) in &draft_rows {
        assert!(ct.len() > 16, "{f} 为密文");
        assert!(
            !ct.windows(m1c::APIV3_KEY.len())
                .any(|w| w == m1c::APIV3_KEY.as_bytes()),
            "密文不得包含 APIV3 明文字节片段"
        );
    }

    let cases = [
        (
            "notify_url",
            "https://evil.example.com/api/v1/callbacks/wechatpay/order",
        ),
        (
            "notify_url",
            "https://mall.example.com/api/v1/callbacks/wechatpay/order/extra",
        ),
        (
            "notify_url",
            "https://mall.example.com/api/v1/callbacks/wechatpay/order/",
        ),
        (
            "refund_notify_url",
            "https://mall.example.com/api/v1/callbacks/wechatpay/refund/",
        ),
        (
            "refund_notify_url",
            "https://mall.example.com/api/v1/callbacks/wechatpay/refund?a=1",
        ),
        (
            "notify_url",
            "https://u:p@mall.example.com/api/v1/callbacks/wechatpay/order",
        ),
        (
            "notify_url",
            "https://mall.example.com/api/v1/callbacks/wechatpay/order#x",
        ),
    ];
    for (field, bad_url) in cases {
        let (_, cur_dr, _) = m1c::state_group(&p, "payment").await;
        let mut vals = m1c::payment_values("", "wx0123456789abcdef", false, &origin);
        vals[field] = json!(bad_url);
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "payment",
            cur_dr,
            vals,
            json!({}),
            json!([]),
        )
        .await;
        assert_eq!(
            s,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{field}={bad_url} 应 422：{b}"
        );
        m1c::assert_err_shape(&b, "CALLBACK_URL_NOT_CANONICAL");
        m1c::assert_two_key_details(&b["details"]);
        assert_eq!(
            b["details"],
            json!([{"field": field, "reason": "not_canonical"}])
        );
    }
    assert_eq!(
        m1c::state_group(&p, "payment").await.1,
        dr1,
        "失败草稿不递增 draft_revision"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb03_02_03_04_05_draft_cas_reencrypt_unchanged_and_source_mode() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "rb32",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // RB03-02：连续两次旧 expected_draft_revision 保存
    let (_, dr0, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr0,
        m1c::payment_values("", "wx0123456789abcdef", false, &origin),
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let dr1 = b["draft_revision"].as_i64().unwrap();
    assert_eq!(dr1, dr0 + 1);
    for i in 0..2 {
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "payment",
            dr0,
            json!({}),
            json!({"api_v3_key": format!("stale-apiv3-{i}-0123456789abcdef")}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "第 {i} 次旧值均 409：{b}");
        m1c::assert_err_shape(&b, "DRAFT_REVISION_CONFLICT");
        assert_eq!(
            b["details"],
            json!([{"field": "expected_draft_revision", "reason": "stale"}])
        );
        m1c::assert_two_key_details(&b["details"]);
        assert_eq!(b["current_draft_revision"].as_i64(), Some(dr1));
    }
    assert_eq!(
        m1c::state_group(&p, "payment").await.1,
        dr1,
        "连续 stale 后库 revision 不重复递增"
    );

    // RB03-03：完整 E2-P payment 发布（重加密、active 可解、revision、dirty=false、审计）
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr1,
        m1c::payment_values("", "wx0123456789abcdef", false, &origin),
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "重存一致草稿：{b}");
    let dr_pub = b["draft_revision"].as_i64().unwrap();
    let draft_secrets: std::collections::HashMap<String, (Vec<u8>, Vec<u8>)> =
        sqlx::query_as::<_, (String, Vec<u8>, Vec<u8>)>(
            "SELECT field, cipher_text, nonce FROM app_secret_drafts WHERE \"group\" = 'payment'",
        )
        .fetch_all(&p)
        .await
        .unwrap()
        .into_iter()
        .map(|(f, ct, n)| (f, (ct, n)))
        .collect();
    assert_eq!(draft_secrets.len(), 2);

    let v0 = m1c::shop_version(&p).await;
    let pub_audit0: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'settings.draft.published' AND result = 'ok'")
        .fetch_one(&p).await.unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_pub}),
        v0,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-P payment 发布：{b}");
    let cv = b["config_version"].as_i64().unwrap();
    assert_eq!(cv, v0 + 1, "config_version=旧+1");
    assert_eq!(m1c::shop_version(&p).await, cv);

    let rev_groups: Vec<String> =
        sqlx::query_scalar("SELECT \"group\" FROM settings_revisions WHERE config_version = $1")
            .bind(cv)
            .fetch_all(&p)
            .await
            .unwrap();
    assert_eq!(rev_groups, vec!["payment".to_owned()], "每组一行 revision");

    for (active_name, short, expected_pt) in [
        (
            "wechatpay_api_v3_key",
            "api_v3_key",
            m1c::APIV3_KEY.to_owned(),
        ),
        (
            "wechatpay_mch_private_key",
            "mch_private_key",
            m1c::merchant_private_pem(),
        ),
    ] {
        let row: (Vec<u8>, Vec<u8>, i16) = sqlx::query_as(
            "SELECT cipher_text, nonce, key_version FROM app_secrets WHERE name = $1",
        )
        .bind(active_name)
        .fetch_one(&p)
        .await
        .unwrap();
        let (dct, dn) = &draft_secrets[short];
        assert_ne!(&row.0, dct, "{active_name} active 密文与草稿不同（重加密）");
        assert_ne!(&row.1, dn, "{active_name} active nonce 与草稿不同");
        let aad = std::str::from_utf8(b2b_core::settings_config::active_aad(active_name).unwrap())
            .unwrap()
            .to_owned();
        let pt = m1c::test_cipher()
            .decrypt(&aad, &row.0, &row.1, row.2)
            .expect("active AAD 解密成功");
        assert_eq!(pt, expected_pt, "{active_name} 解密明文一致");
    }
    assert!(!m1c::state_group(&p, "payment").await.2, "草稿 dirty=false");
    let pub_audit1: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'settings.draft.published' AND result = 'ok'")
        .fetch_one(&p).await.unwrap();
    assert_eq!(
        pub_audit1,
        pub_audit0 + 1,
        "写一条 settings.draft.published ok 审计"
    );

    // RB03-04：过期 expected_version → 409，version/revision/秘密/审计均无变化
    let sec_before: Vec<(String, String)> =
        sqlx::query_as("SELECT name, encode(cipher_text, 'hex') FROM app_secrets ORDER BY name")
            .fetch_all(&p)
            .await
            .unwrap();
    let revs_before: i64 = sqlx::query_scalar("SELECT count(*) FROM settings_revisions")
        .fetch_one(&p)
        .await
        .unwrap();
    let audit_all_before: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs")
        .fetch_one(&p)
        .await
        .unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_pub}),
        cv - 1,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "过期 expected_version 应 409：{b}");
    m1c::assert_err_shape(&b, "CONFIG_VERSION_CONFLICT");
    assert_eq!(
        b["current_version"].as_i64(),
        Some(cv),
        "顶层 current_version=库内当前整数"
    );
    assert_eq!(m1c::shop_version(&p).await, cv);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM settings_revisions")
            .fetch_one(&p)
            .await
            .unwrap(),
        revs_before
    );
    assert_eq!(
        sqlx::query_as::<_, (String, String)>(
            "SELECT name, encode(cipher_text, 'hex') FROM app_secrets ORDER BY name"
        )
        .fetch_all(&p)
        .await
        .unwrap(),
        sec_before
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM audit_logs")
            .fetch_one(&p)
            .await
            .unwrap(),
        audit_all_before,
        "冲突失败零新增审计"
    );

    // RB03-05：无变化草稿相同 expected_version 发布 unchanged:true
    let (_, dr_now, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_now}),
        cv,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "无变化发布应 200：{b}");
    assert_eq!(b["unchanged"], true);
    assert_eq!(m1c::shop_version(&p).await, cv);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM settings_revisions")
            .fetch_one(&p)
            .await
            .unwrap(),
        revs_before
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs WHERE action = 'settings.draft.published'"
        )
        .fetch_one(&p)
        .await
        .unwrap(),
        pub_audit1
    );

    // RB03-05 V31-04 增补 source_mode 判据：E2-V 置 env 后，同 payment 草稿发布不得 unchanged，须回 db。
    let (s, b) = m1c::e2v(&router, &token, json!({"expected_version": cv, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK, "E2-V 置 env：{b}");
    let mode_env: String =
        sqlx::query_scalar("SELECT payment_source_mode FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(mode_env, "env");
    let ver_after_v = m1c::shop_version(&p).await;
    let (_, dr_after_v, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_after_v}),
        ver_after_v,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "source_mode env→db 发布应 200：{b}");
    assert_eq!(
        b["unchanged"], false,
        "source_mode env→db 不得返回 unchanged：{b}"
    );
    let mode_db: String =
        sqlx::query_scalar("SELECT payment_source_mode FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(mode_db, "db", "发布后 payment_source_mode='db'");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb03_06_miniprogram_payment_cross_group_commit_and_rollback() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    sqlx::query("DROP FUNCTION IF EXISTS m1_test_fail_revision_insert()")
        .execute(&p)
        .await
        .unwrap();
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let staff = m1c::seed_staff(&p, &m1c::run_tag(), "rb36", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 准备两组非 unchanged 草稿的闭包
    let prep = |mp_sec: &str, apiv3: &str| {
        let router = router.clone();
        let token = token.clone();
        let p = p.clone();
        let mp_sec = mp_sec.to_owned();
        let apiv3 = apiv3.to_owned();
        let origin = origin.clone();
        async move {
            let (_, mpdr, _) = m1c::state_group(&p, "miniprogram").await;
            let (s, b) = m1c::e2d_pass(
                &router,
                &token,
                "miniprogram",
                mpdr,
                json!({}),
                json!({"app_secret": mp_sec}),
                json!([]),
            )
            .await;
            assert_eq!(s, StatusCode::OK, "miniprogram E2-D：{b}");
            let mp_dr = b["draft_revision"].as_i64().unwrap();
            let (_, pdr, _) = m1c::state_group(&p, "payment").await;
            let mut sec = m1c::payment_secrets();
            sec["api_v3_key"] = json!(apiv3);
            let (s, b) = m1c::e2d_pass(
                &router,
                &token,
                "payment",
                pdr,
                m1c::payment_values("", "wx0123456789abcdef", false, &origin),
                sec,
                json!([]),
            )
            .await;
            assert_eq!(s, StatusCode::OK, "payment E2-D：{b}");
            let p_dr = b["draft_revision"].as_i64().unwrap();
            (mp_dr, p_dr)
        }
    };

    // 成功子例：两行 revision 共享同一新 config_version
    let (mp_dr, p_dr) = prep(
        "0123456789abcdef0123456789ABCD01",
        "1123456789abcdef0123456789abcdef",
    )
    .await;
    let v0 = m1c::shop_version(&p).await;
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["miniprogram", "payment"],
        json!({"miniprogram": mp_dr, "payment": p_dr}),
        v0,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "跨组发布成功：{b}");
    let cv = b["config_version"].as_i64().unwrap();
    assert_eq!(cv, v0 + 1);
    let groups: Vec<String> = sqlx::query_scalar(
        "SELECT \"group\" FROM settings_revisions WHERE config_version = $1 ORDER BY \"group\"",
    )
    .bind(cv)
    .fetch_all(&p)
    .await
    .unwrap();
    assert_eq!(
        groups,
        vec!["miniprogram".to_owned(), "payment".to_owned()],
        "两行 revision 共享同一新 config_version"
    );

    // 注入失败子例（A：在 payment 注入失败；B：payment 先插后 miniprogram 注入失败验证前组回滚）
    sqlx::query("DROP FUNCTION IF EXISTS m1_test_fail_revision_insert()")
        .execute(&p)
        .await
        .ok();
    sqlx::query(
        "CREATE FUNCTION m1_test_fail_revision_insert() RETURNS trigger AS $fn$ \
         BEGIN \
           IF NEW.\"group\" = tg_argv[0] THEN \
             RAISE EXCEPTION 'm1 injected cross-group failure'; \
           END IF; \
           RETURN NEW; \
         END; $fn$ LANGUAGE plpgsql",
    )
    .execute(&p)
    .await
    .unwrap();
    for (idx, fail_group) in ["payment", "miniprogram"].iter().enumerate() {
        let (mp_dr, p_dr) = prep(
            &format!("0123456789abcdef0123456789ABCD{:02}", idx + 2),
            &format!("2123456789abcdef0123456789abc{:03}", idx),
        )
        .await;
        sqlx::query("DROP TRIGGER IF EXISTS m1_test_fail_revision_trg ON settings_revisions")
            .execute(&p)
            .await
            .unwrap();
        sqlx::query(&format!(
            "CREATE TRIGGER m1_test_fail_revision_trg BEFORE INSERT ON settings_revisions FOR EACH ROW EXECUTE FUNCTION m1_test_fail_revision_insert('{fail_group}')"
        ))
        .execute(&p).await.unwrap();

        let ver_before = m1c::shop_version(&p).await;
        let mp_active_before = m1c::state_group(&p, "miniprogram").await.0;
        let p_active_before = m1c::state_group(&p, "payment").await.0;
        let revs_before: i64 = sqlx::query_scalar("SELECT count(*) FROM settings_revisions")
            .fetch_one(&p)
            .await
            .unwrap();
        let apiv3_before: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT cipher_text FROM app_secrets WHERE name = 'wechatpay_api_v3_key'",
        )
        .fetch_optional(&p)
        .await
        .unwrap();
        let mpsec_before: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT cipher_text FROM app_secrets WHERE name = 'miniprogram_app_secret'",
        )
        .fetch_optional(&p)
        .await
        .unwrap();

        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["miniprogram", "payment"],
            json!({"miniprogram": mp_dr, "payment": p_dr}),
            ver_before,
            json!({}),
        )
        .await;

        sqlx::query("DROP TRIGGER IF EXISTS m1_test_fail_revision_trg ON settings_revisions")
            .execute(&p)
            .await
            .unwrap();

        assert_eq!(
            s,
            StatusCode::INTERNAL_SERVER_ERROR,
            "注入失败须 500（fail_group={fail_group}）：{b}"
        );
        assert_eq!(m1c::shop_version(&p).await, ver_before, "无 version+1");
        assert_eq!(
            m1c::state_group(&p, "miniprogram").await.0,
            mp_active_before
        );
        assert_eq!(m1c::state_group(&p, "payment").await.0, p_active_before);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM settings_revisions")
                .fetch_one(&p)
                .await
                .unwrap(),
            revs_before,
            "无 revision 半写"
        );
        assert_eq!(
            sqlx::query_scalar::<_, Vec<u8>>(
                "SELECT cipher_text FROM app_secrets WHERE name = 'wechatpay_api_v3_key'"
            )
            .fetch_optional(&p)
            .await
            .unwrap(),
            apiv3_before,
            "payment active 秘密无半写"
        );
        assert_eq!(
            sqlx::query_scalar::<_, Vec<u8>>(
                "SELECT cipher_text FROM app_secrets WHERE name = 'miniprogram_app_secret'"
            )
            .fetch_optional(&p)
            .await
            .unwrap(),
            mpsec_before,
            "miniprogram active 秘密无半写"
        );
    }

    m1c::reset_m1_state(&p).await;
}

fn run_nanoid() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn concurrent_publish_pointer_invariant() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let staff = m1c::seed_staff(&p, &m1c::run_tag(), "cnc", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let mut handles = Vec::new();
    for i in 0..4 {
        let r = router.clone();
        let t = token.clone();
        let p2 = p.clone();
        handles.push(tokio::spawn(async move {
            for _ in 0..6 {
                let (_, dr, _) = m1c::state_group(&p2, "map").await;
                let (s1, b1) = m1c::e2d_pass(
                    &r,
                    &t,
                    "map",
                    dr,
                    json!({}),
                    json!({"amap_key": format!("concurrent-key-{i}-{:?}", run_nanoid())}),
                    json!([]),
                )
                .await;
                if s1 != StatusCode::OK {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                }
                let ndr = b1["draft_revision"].as_i64().unwrap();
                let v = m1c::shop_version(&p2).await;
                let (s2, _) = m1c::e2p(&r, &t, &["map"], json!({"map": ndr}), v, json!({})).await;
                if s2 == StatusCode::OK {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            false
        }));
    }
    let mut oks = 0;
    for h in handles {
        if h.await.unwrap_or(false) {
            oks += 1;
        }
    }
    assert!(oks >= 1, "至少一个并发发布成功");
    let (ar_fin, _, _) = m1c::state_group(&p, "map").await;
    let max_rev: i64 = sqlx::query_scalar(
        "SELECT max(revision_no) FROM settings_revisions WHERE \"group\" = 'map'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ar_fin, max_rev, "active_revision 必须等于最新 revision_no");
    let max_cv_map: i64 = sqlx::query_scalar(
        "SELECT max(config_version) FROM settings_revisions WHERE \"group\" = 'map'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(max_cv_map, m1c::shop_version(&p).await);

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb03_07_group_xor_and_auth_guards() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "full",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 1) group 与 groups 不一致
    let (s, b) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/publish", Some(&token), Some(&m1c::idem_key("xor")), Some(json!({"group": "payment", "groups": ["map"], "draft_revisions": {"payment": 1}, "expected_version": 1, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "group/groups 冲突应 422：{b}"
    );
    m1c::assert_err_shape(&b, "REQUEST_FIELD_UNKNOWN");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "groups", "reason": "conflicts_with_group"}))
    );

    // 2) 两者都不给
    let (s, b) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/publish", Some(&token), Some(&m1c::idem_key("nogrp")), Some(json!({"draft_revisions": {"payment": 1}, "expected_version": 1, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "两者都不给应 422：{b}");
    m1c::assert_err_shape(&b, "VALIDATION_FAILED");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["field"] == "group" || d["field"] == "groups")
    );

    // 3) 无会话调 E2-D / E2-P → 401 AUTH_REQUIRED
    let (s, b) = m1c::call(
        &router,
        Method::PUT,
        "/api/v1/admin/settings/drafts/payment",
        None,
        Some(&m1c::idem_key("noauth1")),
        Some(json!({"expected_draft_revision": 1, "confirm": true})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    m1c::assert_err_shape(&b, "AUTH_REQUIRED");
    let (s, b) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/publish", None, Some(&m1c::idem_key("noauth2")), Some(json!({"groups": ["payment"], "draft_revisions": {"payment": 1}, "expected_version": 1, "confirm": true}))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    m1c::assert_err_shape(&b, "AUTH_REQUIRED");

    // 4) 已登录但只有 settings.manage 的 Staff 访问 payment E2-D/E2-P → 403 FORBIDDEN + access.denied 审计
    let sm = m1c::seed_staff(&p, &tag, "smonly", &["settings.manage"], m1c::PASSWORD).await;
    let sm_token = m1c::login_staff(&router, &sm.login_name, m1c::PASSWORD).await;
    let sm_code: String = sqlx::query_scalar("SELECT code FROM identities WHERE id = $1")
        .bind(sm.identity_id)
        .fetch_one(&p)
        .await
        .unwrap();
    let denied0: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'access.denied' AND actor_identity LIKE $1",
    )
    .bind(format!("%{sm_code}%"))
    .fetch_one(&p)
    .await
    .unwrap();
    let (s, b) = m1c::e2d_pass(
        &router,
        &sm_token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        json!({}),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    m1c::assert_err_shape(&b, "FORBIDDEN");
    let (s, b) = m1c::e2p(
        &router,
        &sm_token,
        &["payment"],
        json!({"payment": m1c::state_group(&p, "payment").await.1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    m1c::assert_err_shape(&b, "FORBIDDEN");
    let denied1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'access.denied' AND actor_identity LIKE $1",
    )
    .bind(format!("%{sm_code}%"))
    .fetch_one(&p)
    .await
    .unwrap();
    assert!(
        denied1 >= denied0 + 2,
        "缺码 Staff 拒绝须写 access.denied 审计（{denied0}→{denied1}）"
    );

    // 5) 非 Staff 身份（customer）在会话组解析中含 settings.credentials.manage → 仍 403 FORBIDDEN + access.denied
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", true).await;
    let cgrp: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope, permissions, can_view_cost, months_limit) VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("m1-grp-{tag}-custgrp"))
    .bind(vec![m1c::M1_CODE.to_owned()])
    .fetch_one(&p)
    .await
    .unwrap();
    sqlx::query("INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)")
        .bind(cust.identity_id)
        .bind(format!("m1_cst_{}", m1c::run_tag()))
        .bind(b2b_core::auth::hash_password(m1c::PASSWORD).unwrap())
        .bind(cgrp)
        .execute(&p)
        .await
        .expect("为非 Staff 身份关联含码权限组以测试身份双守卫");
    let cust_code: String = sqlx::query_scalar("SELECT code FROM identities WHERE id = $1")
        .bind(cust.identity_id)
        .fetch_one(&p)
        .await
        .unwrap();
    let cdenied0: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'access.denied' AND actor_identity LIKE $1",
    )
    .bind(format!("%{cust_code}%"))
    .fetch_one(&p)
    .await
    .unwrap();
    let (s, b) = m1c::e2d_pass(
        &router,
        &cust.token,
        "payment",
        m1c::state_group(&p, "payment").await.1,
        json!({}),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "非 Staff 持码访问 E2-D 仍 403：{b}"
    );
    m1c::assert_err_shape(&b, "FORBIDDEN");
    let (s, b) = m1c::e2p(
        &router,
        &cust.token,
        &["payment"],
        json!({"payment": m1c::state_group(&p, "payment").await.1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "非 Staff 持码访问 E2-P 仍 403：{b}"
    );
    m1c::assert_err_shape(&b, "FORBIDDEN");
    let cdenied1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'access.denied' AND actor_identity LIKE $1",
    )
    .bind(format!("%{cust_code}%"))
    .fetch_one(&p)
    .await
    .unwrap();
    assert!(
        cdenied1 >= cdenied0 + 2,
        "非 Staff 持码拒绝须写 access.denied 审计"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_attr_01_to_04_attestations_closed_set_and_dedup() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let staff = m1c::seed_staff(
        &p,
        &m1c::run_tag(),
        "attr2",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 准备 payment 有变化草稿（mch 空，免首绑）
    let (_, dr0, _) = m1c::state_group(&p, "payment").await;
    let mut vals = m1c::payment_values("", "wx0123456789abcdef", false, &origin);
    vals["platform_keys"] = json!([m1c::pk_item("M1KEY-ATTR1", "plat_attr1", None)]);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr0,
        vals,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let pdr = b["draft_revision"].as_i64().unwrap();
    let v0 = m1c::shop_version(&p).await;

    // AC-ATTR-01：未知 attestation 键带 index:1 unknown_key
    let revs0: i64 = sqlx::query_scalar("SELECT count(*) FROM settings_revisions")
        .fetch_one(&p)
        .await
        .unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": pdr}),
        v0,
        json!({"attestations": ["external_checklist_confirmed", "bogus_key"]}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{b}");
    m1c::assert_err_shape(&b, "ATTESTATION_INVALID");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "attestations", "index": 1, "reason": "unknown_key"})),
        "ATTR-01 details：{b}"
    );
    assert_eq!(m1c::shop_version(&p).await, v0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM settings_revisions")
            .fetch_one(&p)
            .await
            .unwrap(),
        revs0
    );

    // AC-ATTR-02：缺 external_checklist_confirmed
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": pdr}),
        v0,
        json!({"attestations": ["trial_warning_confirmed", "appid_namespace_warning_confirmed"]}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{b}");
    m1c::assert_err_shape(&b, "ATTESTATION_INVALID");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["field"] == "attestations"
                && d["reason"] == "missing:external_checklist_confirmed"),
        "ATTR-02 details：{b}"
    );
    assert_eq!(m1c::shop_version(&p).await, v0);

    // AC-ATTR-03：首绑缺 merchant_identity_initial_bind_confirmed
    let mut bvals = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    bvals["platform_keys"] = json!([m1c::pk_item("M1KEY-ATTR3", "plat_attr3", None)]);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        pdr,
        bvals,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "首绑草稿 E2-D：{b}");
    let pdr3 = b["draft_revision"].as_i64().unwrap();
    let four_no_bind = json!([
        "external_checklist_confirmed",
        "trial_warning_confirmed",
        "appid_namespace_warning_confirmed",
        "appsecret_corotation_confirmed"
    ]);
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": pdr3}),
        m1c::shop_version(&p).await,
        json!({"attestations": four_no_bind}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{b}");
    m1c::assert_err_shape(&b, "ATTESTATION_INVALID");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["field"] == "attestations"
                && d["reason"] == "missing:merchant_identity_initial_bind_confirmed"),
        "ATTR-03 details：{b}"
    );
    let locked: bool =
        sqlx::query_scalar("SELECT payment_identity_locked FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert!(!locked, "ATTR-03 锁定列不写");
    assert!(
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT locked_config_version FROM shop_settings WHERE id = 1"
        )
        .fetch_one(&p)
        .await
        .unwrap()
        .is_none()
    );

    // AC-ATTR-04a：attestations 传对象 → 422 VALIDATION_FAILED reason=invalid_type
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": m1c::state_group(&p, "map").await.1}),
        m1c::shop_version(&p).await,
        json!({"attestations": {"external_checklist_confirmed": true}}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    m1c::assert_err_shape(&b, "VALIDATION_FAILED");
    assert!(
        b["details"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "attestations", "reason": "invalid_type"})),
        "ATTR-04 对象分支：{b}"
    );

    // AC-ATTR-04b：合法数组含重复键 → 200 且库内为排序去重数组
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        m1c::state_group(&p, "map").await.1,
        json!({}),
        json!({"amap_key": "attr4-dedup-amap-key-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let mdr = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": mdr}),
        m1c::shop_version(&p).await,
        json!({"attestations": ["trial_warning_confirmed", "trial_warning_confirmed"]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "重复合法 attestation 应发布成功：{b}");
    assert_eq!(
        b["attestations_recorded"],
        json!(["trial_warning_confirmed"]),
        "响应记录排序去重数组"
    );
    let stored_att: Value = sqlx::query_scalar("SELECT attestations FROM settings_revisions WHERE \"group\" = 'map' ORDER BY revision_no DESC LIMIT 1")
        .fetch_one(&p).await.unwrap();
    assert_eq!(
        stored_att,
        json!(["trial_warning_confirmed"]),
        "库内 attestations 为排序去重数组"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn draft_publish_conservation_and_immutability_invariants() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let router = build_off_router().await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "attr",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base().trim_end_matches('/').to_owned();

    // 不变量 1：随机序列 E2-D 后 active_revision 不变、draft_revision 单调不减、秘密不落草稿明文。
    let mut rng_state: u64 = 0x9E3779B97F4A7C15;
    let mut next_u = || {
        rng_state ^= rng_state << 13;
        rng_state ^= rng_state >> 7;
        rng_state ^= rng_state << 17;
        rng_state
    };
    for _ in 0..12 {
        let (_, dr, _) = m1c::state_group(&p, "map").await;
        let ar_before = m1c::state_group(&p, "map").await.0;
        let val = format!("amap-prop-key-{:06}", next_u() % 1_000_000);
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "map",
            dr,
            json!({}),
            json!({"amap_key": val}),
            json!([]),
        )
        .await;
        assert!(s == StatusCode::OK, "{b}");
        let dr_new = m1c::state_group(&p, "map").await.1;
        assert!(dr_new >= dr);
        assert_eq!(m1c::state_group(&p, "map").await.0, ar_before);
        let payload: Value =
            sqlx::query_scalar("SELECT payload FROM settings_drafts WHERE \"group\" = 'map'")
                .fetch_one(&p)
                .await
                .unwrap();
        assert!(
            !payload.to_string().contains(&val),
            "秘密不得落 settings_drafts 明文 JSON"
        );
    }

    // 不变量 2：E2-P 守恒 —— active_revision == max(revision_no)、version 递增、历史 revision 不可变。
    let mut prev_version = m1c::shop_version(&p).await;
    let hist_before: Vec<(i64, String, Value)> = sqlx::query_as(
        "SELECT revision_no, \"group\", payload FROM settings_revisions ORDER BY id",
    )
    .fetch_all(&p)
    .await
    .unwrap();
    for i in 0..3 {
        let (_, dr, _) = m1c::state_group(&p, "map").await;
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "map",
            dr,
            json!({}),
            json!({"amap_key": format!("attr-pub-key-{i:03}")}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let ndr = b["draft_revision"].as_i64().unwrap();
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["map"],
            json!({"map": ndr}),
            prev_version,
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        prev_version = b["config_version"].as_i64().unwrap();
        assert_eq!(m1c::shop_version(&p).await, prev_version);
        let (ar, _, dirty) = m1c::state_group(&p, "map").await;
        assert!(!dirty);
        let maxr: i64 = sqlx::query_scalar(
            "SELECT max(revision_no) FROM settings_revisions WHERE \"group\" = 'map'",
        )
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(ar, maxr);
    }
    let hist_after: Vec<(i64, String, Value)> = sqlx::query_as(
        "SELECT revision_no, \"group\", payload FROM settings_revisions ORDER BY id",
    )
    .fetch_all(&p)
    .await
    .unwrap();
    assert!(hist_after.len() > hist_before.len());
    for (no, g, pl) in &hist_before {
        assert!(
            hist_after
                .iter()
                .any(|(n, gg, p2)| n == no && gg == g && p2 == pl),
            "不可变历史 revision 行不得被修改"
        );
    }

    // 不变量 3：跨组 draft_revision 隔离。
    let map_dr_before = m1c::state_group(&p, "map").await.1;
    let (_, pdr, _) = m1c::state_group(&p, "payment").await;
    let _ = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        pdr,
        m1c::payment_values("", "wx0123456789abcdef", false, &origin),
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(
        m1c::state_group(&p, "map").await.1,
        map_dr_before,
        "跨组草稿版本隔离"
    );

    // 不变量 4：乐观锁拒绝任何非当前 expected_version 且库态不变。
    for stale in [0, prev_version - 100, prev_version + 100] {
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["map"],
            json!({"map": m1c::state_group(&p, "map").await.1}),
            stale,
            json!({}),
        )
        .await;
        assert!(
            s == StatusCode::CONFLICT || s == StatusCode::UNPROCESSABLE_ENTITY,
            "{s} {b}"
        );
        assert_eq!(m1c::shop_version(&p).await, prev_version);
    }

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn e0_3_b2_non_exact_group_410_zero_active_and_audit() {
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
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "b2g",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let cust = m1c::seed_customer(&p, &tag, "approved", true).await;

    let shop_before_txt: String =
        sqlx::query_scalar("SELECT row_to_json(s)::text FROM shop_settings s WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    let secrets_before: i64 = sqlx::query_scalar("SELECT count(*) FROM app_secrets")
        .fetch_one(&p)
        .await
        .unwrap();
    let audit_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'settings.legacy_write.denied'",
    )
    .fetch_one(&p)
    .await
    .unwrap();

    let cases = [
        (" payment ", json!({"cod_enabled": true})),
        ("shop ", json!({"shop_name": "B2零写入"})),
        ("payment ", json!({"cod_enabled": true})),
        (" shop", json!({"shop_name": "B2零写入"})),
    ];
    let mut expected_audit = audit_before;
    for (i, (g, values)) in cases.iter().enumerate() {
        let body = json!({"group": g, "values": values, "confirm": true, "clear": []});
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            Some(&token),
            Some(&m1c::idem_key(&format!("b2-staff-{i}"))),
            Some(body),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "group {g:?} 必须 410：{b}");
        m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
        assert_eq!(
            b["details"],
            json!([{"field": "group", "reason": "payment_fields_require_draft_publish_flow"}]),
            "{g:?} details：{b}"
        );
        expected_audit += 1;
        let (result, after): (String, Value) = sqlx::query_as(
            "SELECT result, after_data FROM audit_logs WHERE action = 'settings.legacy_write.denied' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(result, "failed");
        assert_eq!(after["reason_code"], "group_mismatch");
        assert_eq!(after["rejected_fields"], json!(["group"]));
        assert_eq!(after["route_template"], "/api/v1/admin/settings/shop");
        assert_eq!(after["schema_version"], 1);
    }

    // 匿名与非 Staff：同样 410，但不写审计。
    for (tok, g) in [(None, " payment "), (Some(cust.token.as_str()), "shop ")] {
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            tok,
            Some(&m1c::idem_key(&format!("b2-anon-{}", tok.is_some()))),
            Some(json!({"group": g, "values": {}, "confirm": true, "clear": []})),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "匿名/非 Staff {g:?} 也必须 410：{b}");
        m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
    }

    let audit_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'settings.legacy_write.denied'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(audit_after, expected_audit, "匿名/非 Staff 不得多写审计");
    let shop_after_txt: String =
        sqlx::query_scalar("SELECT row_to_json(s)::text FROM shop_settings s WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        shop_before_txt, shop_after_txt,
        "零 active shop_settings 变化"
    );
    let secrets_after: i64 = sqlx::query_scalar("SELECT count(*) FROM app_secrets")
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(secrets_before, secrets_after, "零 active app_secrets 变化");
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn e2p_draft_revisions_optional_partial_and_cas() {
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
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "drp",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    async fn save_map_draft(
        router: &axum::Router,
        p: &sqlx::PgPool,
        token: &str,
        val: &str,
    ) -> i64 {
        let dr = m1c::state_group(p, "map").await.1;
        let (s, b) = m1c::e2d_pass(
            router,
            token,
            "map",
            dr,
            json!({}),
            json!({"amap_key": val}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "map 草稿失败：{b}");
        b["draft_revision"].as_i64().unwrap()
    }

    async fn publish_map(
        router: &axum::Router,
        p: &sqlx::PgPool,
        token: &str,
        tag_sfx: &str,
        extra: Value,
    ) -> (StatusCode, Value) {
        let mut body = json!({
            "groups": ["map"],
            "expected_version": m1c::shop_version(p).await,
            "confirm": true,
            "current_password": m1c::PASSWORD,
            "attestations": m1c::all_attestations(),
        });
        if let (Some(dst), Some(src)) = (body.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        m1c::call(
            router,
            Method::POST,
            "/api/v1/admin/settings/publish",
            Some(token),
            Some(&m1c::idem_key(&format!("drp-{tag_sfx}"))),
            Some(body),
        )
        .await
    }

    // 1) 完全省略 draft_revisions → 200。
    let _ = save_map_draft(&router, &p, &token, "b2p-map-key-00000001").await;
    let (s, b) = publish_map(&router, &p, &token, "omit", json!({})).await;
    assert_eq!(s, StatusCode::OK, "省略 draft_revisions 必须 200：{b}");
    assert_eq!(b["unchanged"], false, "map 有秘密变更不得 unchanged：{b}");

    // 2) 传空对象（键集与 groups 不全等）→ 200。
    let _ = save_map_draft(&router, &p, &token, "b2p-map-key-00000002").await;
    let (s, b) = publish_map(&router, &p, &token, "empty", json!({"draft_revisions": {}})).await;
    assert_eq!(s, StatusCode::OK, "空 draft_revisions 对象不得 422：{b}");

    // 3) 多组发布只给部分组 draft_revisions（键集为 groups 子集）→ 200。
    let dr_map = save_map_draft(&router, &p, &token, "b2p-map-key-00000003").await;
    let (s, b) = publish_map(
        &router,
        &p,
        &token,
        "subset",
        json!({"groups": ["map", "sun_code"], "draft_revisions": {"map": dr_map}}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "子集 draft_revisions 不得 422：{b}");

    // 4) 给出的键 CAS 不符仍 409。
    let _ = save_map_draft(&router, &p, &token, "b2p-map-key-00000004").await;
    let (s, b) = publish_map(
        &router,
        &p,
        &token,
        "badcas",
        json!({"draft_revisions": {"map": 999_999}}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "CAS 不符应 409：{b}");
    m1c::assert_err_shape(&b, "DRAFT_REVISION_CONFLICT");
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn b1_delegation_guards_and_b63_dto_closed_e8_no_legacy_unparsed() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        true,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let start_max_id: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM audit_logs")
        .fetch_one(&p)
        .await
        .unwrap();

    let boot = m1c::seed_staff(
        &p,
        &tag,
        "b1boot",
        &[
            "admin.identity",
            "admin.permission",
            "audit.view",
            m1c::M1_CODE,
        ],
        m1c::PASSWORD,
    )
    .await;
    let boot_token = m1c::login_staff(&router, &boot.login_name, m1c::PASSWORD).await;

    async fn put_perms(
        router: &axum::Router,
        token: &str,
        gid: i64,
        perms: Value,
    ) -> (StatusCode, Value) {
        m1c::call(
            router,
            Method::PUT,
            &format!("/api/v1/admin/permission-groups/{gid}/permissions"),
            Some(token),
            None,
            Some(json!({"permissions": perms})),
        )
        .await
    }

    async fn group_perms(p: &sqlx::PgPool, gid: i64) -> Vec<String> {
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(gid)
            .fetch_one(p)
            .await
            .unwrap()
    }

    // --- B1(a) 非 Staff 持 admin.permission：路由层 403 + access.denied，不改目标组 ---
    let cust = m1c::seed_customer(&p, &tag, "approved", true).await;
    let g_ns_actor: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope, permissions, can_view_cost) \
         VALUES ($1, true, '{}', 'all', 'all', ARRAY['admin.permission']::text[], false) RETURNING id",
    )
    .bind(format!("m1-grp-b1ns-{tag}"))
    .fetch_one(&p)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)",
    )
    .bind(cust.identity_id)
    .bind(format!("m1_custlink_{tag}"))
    .bind(b2b_core::auth::hash_password(m1c::PASSWORD).unwrap())
    .bind(g_ns_actor)
    .execute(&p)
    .await
    .unwrap();
    let ns_token = m1c::mint_session(&p, cust.user_id, cust.identity_id, "mini").await;

    let t_ns_target = m1c::seed_staff(&p, &tag, "b1tns", &["order.view"], m1c::PASSWORD).await;
    let g_t_ns = t_ns_target.group_id;
    let (s, b) = put_perms(
        &router,
        &ns_token,
        g_t_ns,
        json!(["admin.permission", "order.view"]),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "非 Staff 持 admin.permission 不得进入委派：{b}"
    );
    assert_eq!(b["code"], "FORBIDDEN");
    assert_eq!(group_perms(&p, g_t_ns).await, vec!["order.view".to_owned()]);
    let ns_route_denied: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'access.denied' AND result = 'failed' AND actor_user_id = $1 AND after_data->>'permission_code' = 'admin.permission' AND after_data->>'schema_version' = '1'",
    )
    .bind(cust.user_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        ns_route_denied, 1,
        "非 Staff 路由拒绝须写版本化 access.denied"
    );

    // 用例层独立强制 Staff（即使调用方绕过路由直接 execute 也 403）。
    let actor = b2b_workflows::AuditActor {
        user_id: Some(b2b_core::UserId::new(cust.user_id)),
        identity: Some(format!("customer:{}", cust.customer_id)),
    };
    let usecase_err = state
        .update_permissions_workflow()
        .execute(
            g_t_ns,
            vec!["admin.permission".to_owned(), "order.view".to_owned()],
            &["admin.permission".to_owned()],
            None,
            b2b_modules::IdentityKind::Customer,
            &actor,
            None,
        )
        .await
        .expect_err("非 Staff 用例层必须拒绝");
    assert_eq!(usecase_err.http_status(), StatusCode::FORBIDDEN);
    let ns_total_denied: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'access.denied' AND result = 'failed' AND actor_user_id = $1 AND after_data->>'permission_code' = 'admin.permission'",
    )
    .bind(cust.user_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ns_total_denied, 2, "用例层非 Staff 拒绝也写 access.denied");

    // --- B1(b) 全量目标数组 ensure_delegatable：持 admin.permission + credentials.manage 者夹带未持码 → 403 ---
    let cred_admin = m1c::seed_staff(
        &p,
        &tag,
        "b1ca",
        &["admin.permission", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let cred_admin_token = m1c::login_staff(&router, &cred_admin.login_name, m1c::PASSWORD).await;
    let t_full = m1c::seed_staff(&p, &tag, "b1tfull", &["order.view"], m1c::PASSWORD).await;
    let (s, b) = put_perms(
        &router,
        &cred_admin_token,
        t_full.group_id,
        json!([m1c::M1_CODE, "order.view", "cost.view"]),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "全量目标数组超集委派必须拒绝：{b}"
    );
    assert_eq!(
        group_perms(&p, t_full.group_id).await,
        vec!["order.view".to_owned()]
    );

    // 非 admin.permission 委派者改非目标码 → 403。
    let cred_only = m1c::seed_staff(&p, &tag, "b1co", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let cred_only_token = m1c::login_staff(&router, &cred_only.login_name, m1c::PASSWORD).await;
    let (s, b) = put_perms(
        &router,
        &cred_only_token,
        t_full.group_id,
        json!([m1c::M1_CODE, "refund.execute"]),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "非目标码改动必须拒绝：{b}");
    assert_eq!(
        group_perms(&p, t_full.group_id).await,
        vec!["order.view".to_owned()]
    );

    // --- 审计类别：普通权限编辑与委派成功统一 permission.change（闭集 grant_temporary/revoke_temporary + 受控 reason_code）；
    //     委派拒绝使用 *_delegation_denied ---
    let t_del = m1c::seed_staff(&p, &tag, "b1tdel", &[], m1c::PASSWORD).await;
    let (s, b) = put_perms(
        &router,
        &cred_only_token,
        t_del.group_id,
        json!([m1c::M1_CODE]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "委派授予应 200：{b}");
    let (s, b) = put_perms(&router, &cred_only_token, t_del.group_id, json!([])).await;
    assert_eq!(s, StatusCode::OK, "委派撤销应 200：{b}");

    // revoke_delegation_denied：无 credentials.manage 的 admin.permission Staff 试图撤销目标组的该码。
    let admin_no_cred =
        m1c::seed_staff(&p, &tag, "b1anc", &["admin.permission"], m1c::PASSWORD).await;
    let admin_no_cred_token =
        m1c::login_staff(&router, &admin_no_cred.login_name, m1c::PASSWORD).await;
    let t_rev = m1c::seed_staff(&p, &tag, "b1trev", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let (s, b) = put_perms(&router, &admin_no_cred_token, t_rev.group_id, json!([])).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "无凭据码者撤销凭据码须拒绝：{b}");
    assert_eq!(
        group_perms(&p, t_rev.group_id).await,
        vec![m1c::M1_CODE.to_owned()]
    );

    // 普通权限编辑（引导授予 audit.view → 撤销）：写 permission.change + reason_code=group_permission_update。
    let (s, b) = put_perms(&router, &boot_token, t_del.group_id, json!(["audit.view"])).await;
    assert_eq!(s, StatusCode::OK, "基线授予 audit.view 应 200：{b}");
    let (s, b) = put_perms(&router, &boot_token, t_del.group_id, json!([])).await;
    assert_eq!(s, StatusCode::OK, "基线撤销 audit.view 应 200：{b}");

    // --- access.denied 多写侧（路由 require_permission、端点 Staff 守卫、用例层非 Staff） ---
    let t_plain_token = m1c::login_staff(&router, &t_ns_target.login_name, m1c::PASSWORD).await;
    let (s, _) = m1c::get(&router, "/api/v1/admin/audit-logs", &t_plain_token).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = m1c::get(
        &router,
        "/api/v1/admin/settings/capabilities",
        &t_plain_token,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // 无 permission.change.denied 行；普通权限编辑与委派统一写 permission.change。
    let legacy_denied_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE id > $1 AND action = 'permission.change.denied'",
    )
    .bind(start_max_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        legacy_denied_count, 0,
        "不得再产生 permission.change.denied 审计"
    );
    let stray_pg_updated: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE id > $1 AND action = 'permission_group.updated'",
    )
    .bind(start_max_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        stray_pg_updated, 0,
        "不得新造 permission_group.updated 审计动作"
    );

    // 1) E8 普通权限编辑路径：action=permission.change，change 为闭集 grant_temporary/revoke_temporary，
    //    reason_code=group_permission_update，E8 白名单投影非 legacy_unparsed、无规格外枚举。
    let normal_rows: Vec<(i64, Option<Value>, Option<Value>)> = sqlx::query_as(
        "SELECT id, before_data, after_data FROM audit_logs WHERE id > $1 AND action = 'permission.change' AND result = 'ok' AND object_id = $2 AND after_data->>'reason_code' = 'group_permission_update' ORDER BY id",
    )
    .bind(start_max_id)
    .bind(t_del.group_id)
    .fetch_all(&p)
    .await
    .unwrap();
    assert_eq!(
        normal_rows.len(),
        2,
        "普通编辑授予与撤销 audit.view 应各写 1 条 permission.change：{}",
        normal_rows.len()
    );
    for (idx, (id, before, after)) in normal_rows.iter().enumerate() {
        assert!(before.is_none(), "permission.change before_data 应为 NULL");
        let after = after.as_ref().expect("permission.change after_data");
        assert_eq!(after["kind"], "permission.change", "{after}");
        assert_eq!(after["schema_version"], 1, "{after}");
        let expected_change = if idx == 0 {
            "grant_temporary"
        } else {
            "revoke_temporary"
        };
        assert_eq!(
            after["change"], expected_change,
            "普通编辑 change 必须为闭集 grant_temporary/revoke_temporary：{after}"
        );
        assert_eq!(after["reason_code"], "group_permission_update", "{after}");
        assert_eq!(after["permission_code"], "audit.view", "{after}");
        for spec_extra in [
            "grant_bootstrap",
            "revoke_bootstrap",
            "grant_delegation",
            "revoke_delegation",
        ] {
            assert_ne!(after["change"], spec_extra, "不得出现规格外 change 枚举");
        }

        let (s, e8) = m1c::get(
            &router,
            &format!("/api/v1/admin/audit-logs/{id}"),
            &boot_token,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "普通编辑 E8 详情 200：{e8}");
        assert_eq!(
            e8["after_data"]["kind"], "permission.change",
            "普通编辑 E8 必须按 permission.change 白名单投影而非 legacy_unparsed：{e8}"
        );
        assert_eq!(e8["after_data"]["schema_version"], 1, "{e8}");
        assert_eq!(e8["after_data"]["change"], expected_change, "{e8}");
        assert_eq!(
            e8["after_data"]["reason_code"], "group_permission_update",
            "E8 白名单投影应保留受控 reason_code：{e8}"
        );
        assert_eq!(e8["after_data"]["permission_code"], "audit.view", "{e8}");
        assert_eq!(
            e8["after_data"]["group_id"],
            json!(t_del.group_id),
            "E8 group_id 应一致：{e8}"
        );
    }

    // 2) permission.change 与 access.denied：版本化 DTO 写侧 + E8 读回不落 legacy_unparsed。
    type AuditLogRow = (i64, String, String, Option<Value>, Option<Value>);
    let rows: Vec<AuditLogRow> = sqlx::query_as(
        "SELECT id, action, result, before_data, after_data FROM audit_logs WHERE id > $1 AND action IN ('permission.change', 'access.denied') ORDER BY id",
    )
    .bind(start_max_id)
    .fetch_all(&p)
    .await
    .unwrap();

    let allowed_changes: std::collections::BTreeSet<&str> = [
        "grant_temporary",
        "revoke_temporary",
        "grant_delegation_denied",
        "revoke_delegation_denied",
    ]
    .into_iter()
    .collect();
    let mut change_kinds = std::collections::BTreeSet::new();
    let mut ok_reason_codes = std::collections::BTreeSet::new();
    let mut endpoint_templates = std::collections::BTreeSet::new();
    let mut pc_count = 0usize;
    let mut saw_access_denied = 0usize;
    for (id, action, result, before, after) in &rows {
        assert!(
            before.is_none(),
            "版本化审计 before_data 应为 NULL：id={id}"
        );
        let after = after
            .as_ref()
            .unwrap_or_else(|| panic!("after_data 非空 id={id}"));
        assert_eq!(
            after["schema_version"], 1,
            "写侧必须带 schema_version=1：id={id} {after}"
        );
        if action == "permission.change" {
            pc_count += 1;
            let change = after["change"].as_str().unwrap_or("");
            assert!(
                allowed_changes.contains(change),
                "change={change:?} 必须在 R3.6.2 四值闭集内（无 grant_delegation/grant_bootstrap 等私扩枚举）：id={id}"
            );
            if result == "ok" {
                let rc = after["reason_code"].as_str().unwrap_or("");
                assert!(
                    [
                        "group_permission_update",
                        "delegation_grant",
                        "delegation_revoke"
                    ]
                    .contains(&rc),
                    "permission.change ok 行必须带受控 reason_code，实得 {rc:?}：id={id} {after}"
                );
                match rc {
                    "delegation_grant" => {
                        assert_eq!(change, "grant_temporary", "id={id} {after}");
                        assert_eq!(after["permission_code"], m1c::M1_CODE, "id={id} {after}");
                    }
                    "delegation_revoke" => {
                        assert_eq!(change, "revoke_temporary", "id={id} {after}");
                        assert_eq!(after["permission_code"], m1c::M1_CODE, "id={id} {after}");
                    }
                    "group_permission_update" => {
                        assert!(
                            change == "grant_temporary" || change == "revoke_temporary",
                            "id={id} {after}"
                        );
                    }
                    _ => unreachable!(),
                }
                ok_reason_codes.insert(rc.to_owned());
            }
            change_kinds.insert(change.to_owned());
            assert_eq!(after["kind"], "permission.change");
        } else {
            saw_access_denied += 1;
            assert_eq!(after["kind"], "access.denied");
            assert_eq!(after["required_identity_kind"], "staff");
            assert!(
                after.get("entry").is_none(),
                "N3 AccessDenied DTO 已去 entry 字段：id={id} {after}"
            );
            let tpl = after["endpoint_template"].as_str().unwrap_or("");
            assert!(
                tpl.starts_with("/api/v1/") && tpl != "/api/v1/" && !tpl.contains('?'),
                "endpoint_template 必须是真实路由模板而非伪路由：{tpl}"
            );
            endpoint_templates.insert(tpl.to_owned());
        }

        // E8 读回：after_data 与 before_data 均不落 legacy_unparsed，且不出现规格外枚举。
        let (s, e8) = m1c::get(
            &router,
            &format!("/api/v1/admin/audit-logs/{id}"),
            &boot_token,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E8 详情 200：{e8}");
        assert_ne!(
            e8["after_data"]["kind"], "legacy_unparsed",
            "E8 after_data 落 legacy_unparsed id={id}：{e8}"
        );
        assert_eq!(
            e8["after_data"]["kind"],
            action.as_str(),
            "E8 kind 应等于 action：{e8}"
        );
        assert_eq!(e8["after_data"]["schema_version"], 1, "{e8}");
        assert!(
            !e8["before_data"].is_object() || e8["before_data"]["kind"] != "legacy_unparsed",
            "E8 before_data 落 legacy_unparsed id={id}：{e8}"
        );
        if action == "permission.change" {
            assert_eq!(e8["after_data"]["change"], after["change"], "{e8}");
            assert_eq!(
                e8["after_data"]["reason_code"], after["reason_code"],
                "{e8}"
            );
        } else {
            assert_eq!(
                e8["after_data"]["endpoint_template"], after["endpoint_template"],
                "{e8}"
            );
            assert_eq!(e8["after_data"]["required_identity_kind"], "staff", "{e8}");
            assert!(e8["after_data"].get("entry").is_none(), "{e8}");
        }
    }
    assert!(pc_count >= 7, "permission.change 行数不足：{pc_count}");
    for expected_rc in [
        "group_permission_update",
        "delegation_grant",
        "delegation_revoke",
    ] {
        assert!(
            ok_reason_codes.contains(expected_rc),
            "缺少受控 reason_code={expected_rc}，实得 {ok_reason_codes:?}"
        );
    }
    for expected in allowed_changes {
        assert!(
            change_kinds.contains(expected),
            "缺少规格内 change={expected}，实得 {change_kinds:?}"
        );
    }
    assert!(
        saw_access_denied >= 4,
        "AccessDenied DTO 覆盖行数不足：{saw_access_denied}"
    );
    for expected_tpl in [
        "/api/v1/admin/permission-groups/{group_id}/permissions",
        "/api/v1/admin/audit-logs",
        "/api/v1/admin/settings/capabilities",
    ] {
        assert!(
            endpoint_templates.contains(expected_tpl),
            "缺少真实路由模板 {expected_tpl}，实得 {endpoint_templates:?}"
        );
    }
}

fn rg_secret_item<'a>(secrets: &'a Value, field: &str) -> &'a Value {
    secrets
        .as_array()
        .and_then(|arr| arr.iter().find(|s| s["field"] == field))
        .unwrap_or_else(|| panic!("secrets_state 缺少字段 {field}：{secrets}"))
}

fn rg_pk_item<'a>(pks: &'a Value, key_id: &str) -> Option<&'a Value> {
    pks.as_array()
        .and_then(|arr| arr.iter().find(|k| k["key_id"] == key_id))
}

/// 读缺口 1/2/3/5：E1 返回 sun_code 当前值、platform_keys.public_key_pem（重提/删除退役）、E1/E7 环境与所需 attestation。
#[tokio::test]
#[ignore = "需要真实数据库"]
async fn e1_sun_code_env_attestations_and_platform_public_key_pem_lifecycle() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "rgs1",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/state", &token).await;
    assert_eq!(s, StatusCode::OK, "E1 初始 200：{b}");
    assert_eq!(b["environment"], "development", "非生产环境标识：{b}");
    assert!(
        b["required_attestations"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "trial_warning_confirmed")),
        "非生产 required_attestations 应含 trial_warning_confirmed：{b}"
    );
    assert_eq!(b["sun_code"]["sun_code_width"], 430, "sun_code 默认值：{b}");
    assert_eq!(b["sun_code"]["env_version"], "release");

    let (s, cap) = m1c::get(&router, "/api/v1/admin/settings/capabilities", &token).await;
    assert_eq!(s, StatusCode::OK, "E7 初始 200：{cap}");
    assert_eq!(cap["environment"], "development", "E7 环境标识：{cap}");
    assert!(
        cap["required_attestations"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "trial_warning_confirmed")),
        "E7 required_attestations：{cap}"
    );

    // 发布 sun_code 后 E1 返回当前 active 值。
    let (_, dr, _) = m1c::state_group(&p, "sun_code").await;
    let ver = m1c::shop_version(&p).await;
    let (sd, sdb) = m1c::e2d(
        &router,
        &token,
        "sun_code",
        json!({
            "expected_draft_revision": dr,
            "expected_version": ver,
            "confirm": true,
            "values": {"sun_code_width": 560, "line_color": "#112233", "is_hyaline": true, "env_version": "trial"}
        }),
    )
    .await;
    assert_eq!(sd, StatusCode::OK, "sun_code E2-D 200：{sdb}");
    let dr_new = sdb["draft_revision"].as_i64().unwrap_or(dr + 1);
    let (sp, spb) = m1c::e2p(
        &router,
        &token,
        &["sun_code"],
        json!({"sun_code": dr_new}),
        ver,
        json!({"change_summary": "rg-sun-code-active"}),
    )
    .await;
    assert_eq!(sp, StatusCode::OK, "sun_code E2-P 200：{spb}");
    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/state", &token).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b["sun_code"]["sun_code_width"], 560,
        "E1 sun_code active：{b}"
    );
    assert_eq!(b["sun_code"]["line_color"], "#112233");
    assert_eq!(b["sun_code"]["is_hyaline"], true);
    assert_eq!(b["sun_code"]["env_version"], "trial");

    // 发布 payment 含两把平台公钥，E1 返回 public_key_pem。
    let k1 = m1c::pk_item("PK-RG-1", "rg-pk-1", None);
    let k2 = m1c::pk_item("PK-RG-2", "rg-pk-2", None);
    let pem1 = k1["public_key_pem"].as_str().unwrap().to_owned();
    let pem2 = k2["public_key_pem"].as_str().unwrap().to_owned();
    let origin = m1c::public_base().trim_end_matches('/').to_owned();
    let mut vals = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    vals["platform_keys"] = json!([k1.clone(), k2.clone()]);
    let (_, dr, _) = m1c::state_group(&p, "payment").await;
    let (sd, sdb) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr,
        vals,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(sd, StatusCode::OK, "payment E2-D 含公钥：{sdb}");
    let dr_new = sdb["draft_revision"].as_i64().unwrap_or(dr + 1);
    let ver = m1c::shop_version(&p).await;
    let (sp, spb) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_new}),
        ver,
        json!({}),
    )
    .await;
    assert_eq!(sp, StatusCode::OK, "payment E2-P 含公钥：{spb}");

    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/state", &token).await;
    assert_eq!(s, StatusCode::OK);
    let pks = &b["payment"]["platform_keys"];
    assert_eq!(
        rg_pk_item(pks, "PK-RG-1").and_then(|k| k["public_key_pem"].as_str()),
        Some(pem1.as_str()),
        "E1 必须返回 K1 public_key_pem：{pks}"
    );
    assert_eq!(
        rg_pk_item(pks, "PK-RG-2").and_then(|k| k["public_key_pem"].as_str()),
        Some(pem2.as_str()),
        "E1 必须返回 K2 public_key_pem：{pks}"
    );

    // 从 E1 重提 K1（key_id + public_key_pem）并省略 K2 退役/删除：证明公钥可重提与可省略退役。
    let e1_k1 = rg_pk_item(pks, "PK-RG-1").unwrap();
    let resubmit_k1 = json!({
        "key_id": e1_k1["key_id"],
        "public_key_pem": e1_k1["public_key_pem"],
    });
    let mut vals2 = m1c::payment_values("1900001234", "wx0123456789abcdef", false, &origin);
    vals2["platform_keys"] = json!([resubmit_k1]);
    let (_, dr, _) = m1c::state_group(&p, "payment").await;
    let (sd, sdb) =
        m1c::e2d_pass(&router, &token, "payment", dr, vals2, json!({}), json!([])).await;
    assert_eq!(
        sd,
        StatusCode::OK,
        "用 E1 public_key_pem 重提公钥 200：{sdb}"
    );
    let dr_new = sdb["draft_revision"].as_i64().unwrap_or(dr + 1);
    let ver = m1c::shop_version(&p).await;
    let (sp, spb) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_new}),
        ver,
        json!({"emergency_retire_key_ids": ["PK-RG-2"]}),
    )
    .await;
    assert_eq!(sp, StatusCode::OK, "省略 K2 退役发布 200：{spb}");

    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/state", &token).await;
    assert_eq!(s, StatusCode::OK);
    let pks2 = &b["payment"]["platform_keys"];
    let k1_after = rg_pk_item(pks2, "PK-RG-1").expect("重提后 K1 仍在");
    assert_eq!(k1_after["public_key_pem"].as_str(), Some(pem1.as_str()));
    assert_eq!(k1_after["status"], "active");
    if let Some(k2_after) = rg_pk_item(pks2, "PK-RG-2") {
        assert_eq!(
            k2_after["status"], "retired",
            "省略并紧急退役后 K2 状态：{k2_after}"
        );
        assert!(k2_after["public_key_pem"].is_string());
    }
}

/// 读缺口 1：GET /admin/settings/drafts/{group} 刷新恢复补丁/合并值/clears_pending/秘密状态且不泄露明文。
#[tokio::test]
#[ignore = "需要真实数据库"]
async fn draft_read_endpoint_restores_patch_effective_values_clears_and_secret_state() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "rgd1",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    let (s, b0) = m1c::get(&router, "/api/v1/admin/settings/drafts/miniprogram", &token).await;
    assert_eq!(s, StatusCode::OK, "无草稿时 GET 200：{b0}");
    assert_eq!(b0["group"], "miniprogram");
    assert_eq!(b0["draft_dirty"], false);
    assert!(
        b0["values"].is_object()
            && b0["active_values"].is_object()
            && b0["effective_values"].is_object()
    );

    let plain = "0123456789abcdef0123456789abcdef";
    let (_, dr, _) = m1c::state_group(&p, "miniprogram").await;
    let ver = m1c::shop_version(&p).await;
    let (sd, sdb) = m1c::e2d(
        &router,
        &token,
        "miniprogram",
        json!({
            "expected_draft_revision": dr,
            "expected_version": ver,
            "confirm": true,
            "current_password": m1c::PASSWORD,
            "values": {"miniprogram_app_id": "wx0123456789abcdef"},
            "secrets": {"app_secret": plain},
            "clears": []
        }),
    )
    .await;
    assert_eq!(sd, StatusCode::OK, "保存草稿 200：{sdb}");

    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/drafts/miniprogram", &token).await;
    assert_eq!(s, StatusCode::OK, "读草稿 200：{b}");
    assert_eq!(b["draft_dirty"], true, "有未发布草稿：{b}");
    assert_eq!(b["values"]["miniprogram_app_id"], "wx0123456789abcdef");
    assert_eq!(
        b["effective_values"]["miniprogram_app_id"],
        "wx0123456789abcdef"
    );
    assert_ne!(
        b["active_values"]["miniprogram_app_id"], "wx0123456789abcdef",
        "active_values 仍是 active 旧值、草稿未发布：{b}"
    );
    let sec = rg_secret_item(&b["secrets_state"], "app_secret");
    assert_eq!(
        sec["configured"], true,
        "草稿秘密状态 configured=true：{sec}"
    );
    assert!(
        sec["masked_tail"]
            .as_str()
            .is_some_and(|m| m.starts_with("****")),
        "只返回掩码尾：{sec}"
    );
    let raw = b.to_string();
    assert!(!raw.contains(plain), "草稿读取响应不得泄露明文秘密");
    assert!(!raw.contains("cipher_text"), "草稿读取响应不得返回密文");

    // 加 pending clear 后刷新：clears_pending 与补丁均保留。
    let (_, dr, _) = m1c::state_group(&p, "miniprogram").await;
    let ver = m1c::shop_version(&p).await;
    let (sd, sdb) = m1c::e2d(
        &router,
        &token,
        "miniprogram",
        json!({
            "expected_draft_revision": dr,
            "expected_version": ver,
            "confirm": true,
            "current_password": m1c::PASSWORD,
            "values": {},
            "secrets": {},
            "clears": ["app_secret_clear"]
        }),
    )
    .await;
    assert_eq!(sd, StatusCode::OK, "带 clear 保存草稿 200：{sdb}");
    let (s, b2) = m1c::get(&router, "/api/v1/admin/settings/drafts/miniprogram", &token).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        b2["clears_pending"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "app_secret_clear")),
        "clears_pending 必须保留待清除标记：{b2}"
    );
    assert_eq!(b2["values"]["miniprogram_app_id"], "wx0123456789abcdef");

    let (s_unknown, _) =
        m1c::get(&router, "/api/v1/admin/settings/drafts/not_a_group", &token).await;
    assert_eq!(
        s_unknown,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法 group 必须 422"
    );
}

/// 读缺口 4：按组历史修订列表供 E2-R 选择 target_revision_no，校验倒序/limit/分页边界与回滚可用性。
#[tokio::test]
#[ignore = "需要真实数据库"]
async fn group_revisions_list_supports_e2r_target_selection() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        Default::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "rgr1",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    for w in [450_i64, 520, 600] {
        let (_, dr, _) = m1c::state_group(&p, "sun_code").await;
        let ver = m1c::shop_version(&p).await;
        let (sd, sdb) = m1c::e2d(
            &router,
            &token,
            "sun_code",
            json!({
                "expected_draft_revision": dr,
                "expected_version": ver,
                "confirm": true,
                "values": {"sun_code_width": w}
            }),
        )
        .await;
        assert_eq!(sd, StatusCode::OK, "width={w} E2-D：{sdb}");
        let dr_new = sdb["draft_revision"].as_i64().unwrap_or(dr + 1);
        let (sp, spb) = m1c::e2p(
            &router,
            &token,
            &["sun_code"],
            json!({"sun_code": dr_new}),
            ver,
            json!({"change_summary": format!("rg-rev-{w}")}),
        )
        .await;
        assert_eq!(sp, StatusCode::OK, "width={w} E2-P：{spb}");
    }

    let (s, b) = m1c::get(
        &router,
        "/api/v1/admin/settings/drafts/sun_code/revisions",
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "历史修订列表 200：{b}");
    assert_eq!(b["group"], "sun_code");
    let (active_rev, _, _) = m1c::state_group(&p, "sun_code").await;
    assert_eq!(b["active_revision"], active_rev);
    let items = b["items"].as_array().expect("items 数组");
    assert!(items.len() >= 3, "三次发布至少产生 3 条修订：{b}");
    assert!(items[0]["revision_no"].as_i64() > items[1]["revision_no"].as_i64());
    assert_eq!(
        items[0]["active"], true,
        "最新已发布 revision 标 active=true：{items:?}"
    );
    assert_eq!(items[0]["change_summary"], "rg-rev-600");
    for item in items {
        assert!(item["revision_no"].is_i64() && item["config_version"].is_i64());
        assert!(item["created_at"].is_string());
        assert!(
            item.get("payload").is_none(),
            "列表项不得下发原始 payload：{item}"
        );
    }

    let (s_lim, b_lim) = m1c::get(
        &router,
        "/api/v1/admin/settings/drafts/sun_code/revisions?limit=2",
        &token,
    )
    .await;
    assert_eq!(s_lim, StatusCode::OK);
    assert_eq!(b_lim["items"].as_array().map(|a| a.len()), Some(2));

    for bad in ["limit=0", "limit=101"] {
        let (sb, _) = m1c::get(
            &router,
            &format!("/api/v1/admin/settings/drafts/sun_code/revisions?{bad}"),
            &token,
        )
        .await;
        assert_eq!(sb, StatusCode::UNPROCESSABLE_ENTITY, "{bad} 必须 422");
    }
    let (s_bad_g, _) = m1c::get(
        &router,
        "/api/v1/admin/settings/drafts/not_a_group/revisions",
        &token,
    )
    .await;
    assert_eq!(s_bad_g, StatusCode::UNPROCESSABLE_ENTITY);

    // 从列表取首个修订（width=450）作为 E2-R target_revision_no 执行回滚。
    let target_no = items[0]["revision_no"].as_i64().unwrap();
    let oldest_item = items.last().unwrap();
    let rollback_target = oldest_item["revision_no"].as_i64().unwrap();
    assert_ne!(target_no, rollback_target);
    let expected_width: i64 = sqlx::query_scalar(
        "SELECT (payload->>'sun_code_width')::bigint FROM settings_revisions WHERE \"group\" = 'sun_code' AND revision_no = $1",
    )
    .bind(rollback_target)
    .fetch_one(&p)
    .await
    .unwrap();
    let (_, cur_dr, _) = m1c::state_group(&p, "sun_code").await;
    let (sr, br) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/drafts/sun_code/rollback",
        Some(&token),
        Some(&m1c::idem_key("rg-rollback")),
        Some(json!({
            "target_revision_no": rollback_target,
            "reason": "按历史修订列表选择目标回滚",
            "expected_draft_revision": cur_dr,
            "confirm": true,
            "current_password": m1c::PASSWORD
        })),
    )
    .await;
    assert_eq!(
        sr,
        StatusCode::OK,
        "使用列表 revision_no 调 E2-R 必须 200：{br}"
    );
    assert_eq!(
        br["values"]["sun_code_width"].as_i64(),
        Some(expected_width),
        "E2-R 回滚草稿内容应对应所选历史修订：{br}"
    );
}
