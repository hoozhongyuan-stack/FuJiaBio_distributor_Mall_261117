//! 配置中心 M1 后端切片 R6 AC 收口测试（运维/回滚/审计/调试面/太阳码 scene/CI 守卫）。
//!
//! - 非 ignore 纯单测：不碰数据库、不改进程环境变量，由 CI `rust` job 直接运行。
//! - `#[ignore]` 真库测试：由 CI 独立库 `b2b_m1_ci` 或本地 DB34 库以 `--include-ignored --test-threads=1` 运行。

mod m1_test_common;
use m1_test_common as m1c;

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::payment::{DEFAULT_API_BASE, WechatpayConfig};
use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::{PgCustomers, PgSettingsConfig};
use b2b_app::config::{PaymentConfig, PaymentGatewayKind};
use b2b_core::settings_config::{SourceMode, WriteFenceMode};
use b2b_core::{IdentityId, UnitOfWork};
use b2b_modules::customer::CustomerRepository;
use b2b_modules::platform::AuditEntry;
use b2b_modules::settings_audit::{AuditAction, project_config_audit_payload};
use b2b_modules::settings_config::SettingsConfigRepository;
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root canonicalize")
}

fn db_named_url(base: &str, db_name: &str) -> String {
    let (head, tail) = base.rsplit_once('/').expect("postgres url 含 /dbname");
    let query = tail.find('?').map(|i| &tail[i..]).unwrap_or("");
    format!("{head}/{db_name}{query}")
}

async fn raw_http(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => builder
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .expect("build request"),
        None => builder.body(Body::empty()).expect("build request"),
    };
    let resp = router.clone().oneshot(req).await.expect("router oneshot");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("read response body")
        .to_bytes();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn find_check<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("ready 缺检查项 {name}：{body}"))
}

fn run_psql_file_sync(db_url: &str, file: &Path) -> (bool, String) {
    let out = Command::new("psql")
        .arg(db_url)
        .arg("-v")
        .arg("ON_ERROR_STOP=1")
        .arg("-q")
        .arg("-f")
        .arg(file)
        .output()
        .expect("spawn psql");
    (
        out.status.success(),
        format!(
            "stdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn is_22_scene(s: &str) -> bool {
    s.chars().count() == 22
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

// ===========================================================================
// 纯单元测试（无 DB，在 rust job 运行）
// ===========================================================================

#[test]
fn ac_ci_01_static_python_upgrade_and_b3_seven_functions() {
    assert_eq!(b2b_adapters::migrate::EXPECTED_SCHEMA_VERSION, 34);
    let ci = include_str!("../../../.github/workflows/ci.yml");

    // 原样抽取 ci.yml 中 AC-CI-01 Python 守卫块执行（工作目录设为仓库根）。
    let py_start = ci
        .find("          python3 - <<'PY'\n")
        .expect("ci 含 python 守卫块")
        + "          python3 - <<'PY'\n".len();
    let py_end = ci[py_start..]
        .find("\n          PY\n")
        .map(|i| py_start + i)
        .expect("ci python 守卫块结束标记");
    let script: String = ci[py_start..py_end]
        .split('\n')
        .map(|l| l.strip_prefix("          ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");
    let py_out = Command::new("python3")
        .arg("-c")
        .arg(&script)
        .current_dir(workspace_root())
        .output()
        .expect("spawn python3");
    assert!(
        py_out.status.success(),
        "CI AC-CI-01 Python 守卫块执行失败：{}",
        String::from_utf8_lossy(&py_out.stderr)
    );

    // ① b3 step 自身 env（只切 b3 单个 step）。
    let b3_s = ci
        .find("\n      - name: B3 设置与加密凭据（真库）\n")
        .expect("b3 step")
        + 1;
    let b3_e = ci[b3_s + 10..]
        .find("\n      - name: ")
        .map(|i| b3_s + 10 + i)
        .expect("b3 下一个 step");
    let b3_step = &ci[b3_s..b3_e];
    for key in ["PUBLIC_BASE_URL", "IDEMPOTENCY_HMAC_KEY", "APP_ENV"] {
        assert!(b3_step.contains(key), "b3 step 缺 env {key}");
    }
    assert!(b3_step.contains("APP_ENV: \"development\""));
    assert!(!b3_step.contains("APP_ENV: \"test\""));
    assert!(b3_step.contains("--test b3_settings_credentials"));
    assert!(b3_step.contains("--include-ignored"));

    // ③ 七函数与 R2.6.2 精确一致且全部 `#[ignore]` 由 `--include-ignored` 执行。
    let b3_src = include_str!("b3_settings_credentials.rs");
    for name in [
        "settings_shop_trade_payment_rw_audit_and_close_timeout_isolation",
        "miniprogram_and_map_secrets_encrypted_masked_and_decryptable",
        "old_key_missing_degrades_reads_writes_and_clear_without_500",
        "password_attempt_rate_limit_returns_429_and_audits_denied",
        "settings_manage_forbidden_and_bootstrap_grant",
        "password_confirm_does_not_trim_leading_or_trailing_spaces",
        "readiness_secrets_check_is_200_when_keyring_covers_all_versions",
    ] {
        assert!(
            b3_src.contains(&format!("async fn {name}(")),
            "b3 缺七函数之一 {name}"
        );
    }
    assert_eq!(
        b3_src.matches("#[ignore").count(),
        7,
        "b3 恰 7 个 ignore 测试"
    );

    // ④ 升级 job 插入点在原 0030 二次幂等之后，0031–0034 按序四段模板齐全、无省略号、无 0030 future。
    let up_anchor = ci
        .find("-f migrations/verify/0029_future_upgrade_assert.sql")
        .expect("0029 future 位置");
    let s31 = ci
        .find("rm -rf /tmp/migrations-0031-real")
        .expect("0031 段起点");
    assert!(up_anchor < s31, "0031 段必须位于 0029 future 之后");
    let seg_0030 = &ci[up_anchor..s31];
    assert!(
        seg_0030.contains("grep -q '执行 \\[\\]'")
            && seg_0030.contains("/tmp/migrations-0030-real"),
        "0031 段前须完成 0030 二次幂等"
    );
    assert!(!ci.contains(&["0030_future_", "upgrade_assert.sql"].concat()));
    let up_end = ci[s31..]
        .find("# M3-10 财务代收")
        .map(|i| s31 + i)
        .unwrap_or(ci.len());
    let tail = &ci[s31..up_end];
    let mut cursor = 0usize;
    for nn in 31usize..=34 {
        let marker = format!("rm -rf /tmp/migrations-{nn:04}-real");
        let rel = tail[cursor..].find(&marker).expect("本段起点") + cursor;
        let next_marker = format!("rm -rf /tmp/migrations-{:04}-real", nn + 1);
        let end = tail[rel..]
            .find(&next_marker)
            .map(|i| rel + i)
            .unwrap_or(tail.len());
        let block = &tail[rel..end];
        for needle in [
            format!("MIGRATIONS_DIR=/tmp/migrations-{nn:04}-real"),
            format!("grep -q '执行 \\[{nn}\\]'"),
            format!("seq -s, 1 {nn}"),
            "string_agg(version::text, ',' ORDER BY version)".to_owned(),
            "[ \"$versions\" = \"$expected_versions\" ]".to_owned(),
            format!("migrations/verify/{nn:04}_upgrade_assert.sql"),
            "grep -q '执行 \\[\\]'".to_owned(),
        ] {
            assert!(block.contains(&needle), "{nn:04} 段缺模板要素 {needle}");
        }
        assert!(!block.contains("'...'"), "{nn:04} 段禁止省略号版本串");
        cursor = end;
    }
}

#[test]
fn ac_debug_01_and_audit01_pure_redaction_and_closed_set() {
    let apiv3_marker = "MARKER_APIV3_KEY_0123456789abcdefSECRET";
    let local_marker = "MARKER_LOCAL_SECRET_9876543210";
    let path_marker = "/secure/keys/MARKER_PRIVATE_PEM_PATH.pem";
    let pc = PaymentConfig {
        gateway: PaymentGatewayKind::Wechat,
        local_secret: local_marker.to_owned(),
        mchid: "1900001234".to_owned(),
        appid: "wx0123456789abcdef".to_owned(),
        mch_serial_no: "SER1234567890".to_owned(),
        private_key_path: path_marker.to_owned(),
        apiv3_key: apiv3_marker.to_owned(),
        platform_public_key_id: "PUB_KEY_ID_TEST".to_owned(),
        platform_public_key_path: PathBuf::from("/pub/platform_pub_key.pem")
            .to_string_lossy()
            .into_owned(),
        notify_url: "https://mall.example.com/api/v1/callbacks/wechatpay/order".to_owned(),
        api_base: DEFAULT_API_BASE.to_owned(),
        callback_time_window_secs: 300,
    };
    let pc_dbg = format!("{pc:?}");
    assert!(pc_dbg.contains("<redacted>"));
    for leak in [apiv3_marker, local_marker, path_marker] {
        assert!(!pc_dbg.contains(leak), "PaymentConfig Debug 泄漏：{leak}");
    }

    let wc = WechatpayConfig {
        mchid: "1900001234".to_owned(),
        appid: "wx0123456789abcdef".to_owned(),
        serial_no: "SER1234567890".to_owned(),
        private_key_path: PathBuf::from(path_marker),
        apiv3_key: apiv3_marker.to_owned(),
        platform_public_key_id: "PUB_KEY_ID_TEST".to_owned(),
        platform_public_key_path: PathBuf::from("/pub/platform.pem"),
        api_base: DEFAULT_API_BASE.to_owned(),
        callback_time_window_secs: 300,
    };
    let wc_dbg = format!("{wc:?}");
    assert!(wc_dbg.contains("<redacted>"));
    assert!(!wc_dbg.contains(apiv3_marker) && !wc_dbg.contains(path_marker));

    let arch = include_str!("../../workflows/tests/architecture.rs");
    for marker in ["\"private_key\"", "\"api_v3_key\"", "\"apiv3\""] {
        assert!(arch.contains(marker), "架构测试凭据词根须含 {marker}");
    }
    for name in [
        "PaymentConfig",
        "WechatpayConfig",
        "PaymentLease",
        "ConfigSnapshot",
    ] {
        assert!(arch.contains(name), "架构测试手写 Debug 断言须含 {name}");
    }

    assert_eq!(AuditAction::ALL.len(), 16);
    let banned = [
        "settings.group.publish".to_owned(),
        ["settings.config", ".source_reverted"].concat(),
        ["shop.revert", "_env"].concat(),
        ["settings.payment.", "gate_blocked"].concat(),
        ["permission.change", ".denied"].concat(),
        ["settings.credential.grant", "_temporary"].concat(),
        ["settings.credential.revoke", "_temporary"].concat(),
    ];
    for b in banned {
        assert_eq!(AuditAction::from_name(&b), None, "废弃动作须拒绝：{b}");
    }

    let dirty_marker = "DIRTY_AUDIT_SECRET_PLAINTEXT_778899";
    let dirty = json!({"api_v3_key": dirty_marker, "extra": true});
    let proj = project_config_audit_payload(
        "settings.draft.saved",
        "ok",
        &Utc::now(),
        Some("req-dirty"),
        Some(&dirty),
    )
    .expect("闭集动作有投影");
    assert_eq!(proj["kind"], "legacy_unparsed");
    assert!(!proj.to_string().contains(dirty_marker));
    assert!(
        project_config_audit_payload("order.paid", "ok", &Utc::now(), None, Some(&dirty)).is_none(),
        "非闭集基线动作交回基线脱敏路径"
    );
}

// ===========================================================================
// 真库测试（DB34，串行，首尾清理）
// ===========================================================================

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb02_05_0025_upgrade_real_db25_and_terminal_db34() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;

    let tmp_db = "b2b_m1_up25";
    let admin_base = m1c::admin_database_url();
    let admin_pg = db_named_url(&admin_base, "postgres");
    let tmp_admin_url = db_named_url(&admin_base, tmp_db);
    let tmp_migrator_url = db_named_url(&m1c::migrator_database_url(), tmp_db);

    let mig_dir = workspace_root().join("migrations");
    let stage_dir = std::env::temp_dir().join(format!("m1_up24_migs_{}", m1c::run_tag()));
    std::fs::create_dir_all(&stage_dir).expect("建阶段迁移目录");
    let copy_range = |stage: &Path, lo: u32, hi: u32| -> std::io::Result<()> {
        for entry in std::fs::read_dir(&mig_dir)? {
            let path = entry?.path();
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !fname.ends_with(".sql") || fname.len() < 8 {
                continue;
            }
            let Some(prefix) = fname.get(..4) else {
                continue;
            };
            let Ok(num) = prefix.parse::<u32>() else {
                continue;
            };
            if (lo..=hi).contains(&num) {
                std::fs::copy(&path, stage.join(fname))?;
            }
        }
        Ok(())
    };
    copy_range(&stage_dir, 1, 24).expect("复制 1..24 迁移");

    let (setup_ok, setup_msg) = tokio::task::spawn_blocking({
        let admin_pg = admin_pg.clone();
        move || {
            for sql in [
                format!("DROP DATABASE IF EXISTS {tmp_db} WITH (FORCE)"),
                format!("CREATE DATABASE {tmp_db} OWNER b2b_migrator"),
            ] {
                let st = Command::new("psql")
                    .arg(&admin_pg)
                    .arg("-v")
                    .arg("ON_ERROR_STOP=1")
                    .arg("-q")
                    .arg("-c")
                    .arg(&sql)
                    .status()
                    .expect("psql create/drop db");
                if !st.success() {
                    return (false, format!("执行失败：{sql}"));
                }
            }
            (true, "ok".to_owned())
        }
    })
    .await
    .expect("setup join");
    assert!(setup_ok, "建 24 暂存库失败：{setup_msg}");

    let bin = workspace_root().join("target/debug/b2b-migrate");
    let m24_out = tokio::task::spawn_blocking({
        let url = tmp_migrator_url.clone();
        let dir = stage_dir.clone();
        let bin = bin.clone();
        move || {
            Command::new(&bin)
                .env("MIGRATIONS_DIR", &dir)
                .env("DATABASE_URL", &url)
                .output()
                .expect("run b2b-migrate 24")
        }
    })
    .await
    .unwrap();
    assert!(
        m24_out.status.success(),
        "b2b-migrate 到 24 失败：{}",
        String::from_utf8_lossy(&m24_out.stderr)
    );

    // 种 CI 4r 节同款 0025 升级前夹具（DB24 上既有 8 列设置值 + 普通权限组）。
    let seed_out = Command::new("psql")
        .arg(&tmp_admin_url)
        .arg("-v")
        .arg("ON_ERROR_STOP=1")
        .arg("-q")
        .arg("-c")
        .arg(
            "UPDATE shop_settings SET shop_name = '0025升级店', service_phone = '021-00000025', \
             min_order_cent = 12345, pay_timeout_minutes = 45, after_sale_days = 10, cod_reminder_days = 9, \
             cod_enabled = false, online_pay_enabled = true WHERE id = 1; \
             INSERT INTO permission_groups (name, permissions) VALUES ('0025升级普通组', ARRAY['order.view']);",
        )
        .output()
        .expect("seed 0025 fixture");
    assert!(
        seed_out.status.success(),
        "0025 前夹具写入失败：{}",
        String::from_utf8_lossy(&seed_out.stderr)
    );

    copy_range(&stage_dir, 25, 25).expect("追加 0025 迁移");
    let m25_out = tokio::task::spawn_blocking({
        let url = tmp_migrator_url.clone();
        let dir = stage_dir.clone();
        let bin = bin.clone();
        move || {
            Command::new(&bin)
                .env("MIGRATIONS_DIR", &dir)
                .env("DATABASE_URL", &url)
                .output()
                .expect("run b2b-migrate 25")
        }
    })
    .await
    .unwrap();
    let m25_stdout = String::from_utf8_lossy(&m25_out.stdout).into_owned();
    let m25_stderr = String::from_utf8_lossy(&m25_out.stderr).into_owned();
    let migrate25_only_ok = m25_out.status.success()
        && m25_stdout.contains("执行 [25]")
        && !m25_stdout.contains("执行 [24]");

    let (up25_ok, up25_log) = run_psql_file_sync(
        &tmp_admin_url,
        &mig_dir.join("verify/0025_upgrade_assert.sql"),
    );
    let (term_on_25_ok, _) = run_psql_file_sync(
        &tmp_admin_url,
        &mig_dir.join("verify/0025_admin_settings_and_secrets_assert.sql"),
    );

    // 清理临时库与目录后再断言（失败也不留残库）。
    let _ = tokio::task::spawn_blocking({
        let admin_pg = admin_pg.clone();
        let stage_dir = stage_dir.clone();
        move || {
            let _ = Command::new("psql")
                .arg(&admin_pg)
                .arg("-q")
                .arg("-c")
                .arg(format!("DROP DATABASE IF EXISTS {tmp_db} WITH (FORCE)"))
                .status();
            let _ = std::fs::remove_dir_all(&stage_dir);
        }
    })
    .await;

    assert!(
        migrate25_only_ok,
        "第二次迁移应只执行 [25]：stdout={m25_stdout} stderr={m25_stderr}"
    );
    assert!(
        up25_ok,
        "DB25 上 0025_upgrade_assert.sql 应通过：{up25_log}"
    );
    assert!(
        !term_on_25_ok,
        "0025 终态反转断言在 DB25 升级态必须失败（职责不可互换）"
    );

    sqlx::query(
        "UPDATE shop_settings SET logo_key = '', address = '', business_hours = '', notice = '' WHERE id = 1",
    )
    .execute(&p)
    .await
    .unwrap();
    let db34_admin = m1c::admin_database_url();
    let (term34_ok, term34_log) = tokio::task::spawn_blocking({
        let db34_admin = db34_admin.clone();
        let mig_dir = mig_dir.clone();
        move || {
            run_psql_file_sync(
                &db34_admin,
                &mig_dir.join("verify/0025_admin_settings_and_secrets_assert.sql"),
            )
        }
    })
    .await
    .unwrap();
    let (up25_on_34_ok, _) = tokio::task::spawn_blocking({
        move || run_psql_file_sync(&db34_admin, &mig_dir.join("verify/0025_upgrade_assert.sql"))
    })
    .await
    .unwrap();
    assert!(term34_ok, "DB34 上 0025 终态断言应通过：{term34_log}");
    assert!(
        !up25_on_34_ok,
        "0025 升级期断言在 DB34 必须失败（历史语义限定 1..25）"
    );
    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_e2v_01_full_negative_success_and_interop_matrix() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        m1c::test_env_defaults(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "e2v",
        &["settings.manage", m1c::M1_CODE, "audit.view"],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;
    let origin = m1c::public_base();

    // 先发布 active payment（online=true + api_v3_key/mch_private_key 秘密），供 E2-V 引用对象断言。
    let (_, dr0, _) = m1c::state_group(&p, "payment").await;
    let mut vals = m1c::payment_values("1900001234", "wx1111111111111111", false, &origin);
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr0,
        vals.clone(),
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-D payment：{b}");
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
    assert_eq!(s, StatusCode::OK, "E2-P 首绑 payment：{b}");
    // 开启店铺 online_pay_enabled（非首绑后续草稿，开关改为 true 无需重复首绑前提）。
    vals["online_pay_enabled"] = json!(true);
    let (_, dr_o, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr_o,
        vals.clone(),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-D 开 online：{b}");
    let dr_on = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_on}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-P 开 online：{b}");

    let v0 = m1c::shop_version(&p).await;
    // 负向矩阵
    for (label, body, exp_code, field, reason) in [
        (
            "body 多 idempotency_key",
            json!({"expected_version": v0, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD, "idempotency_key": "m1-body-idem"}),
            "REQUEST_FIELD_UNKNOWN",
            "idempotency_key",
            "unknown_field",
        ),
        (
            "body 多 group",
            json!({"expected_version": v0, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD, "group": "payment"}),
            "REQUEST_FIELD_UNKNOWN",
            "group",
            "unknown_field",
        ),
        (
            "多自由 reason 字段",
            json!({"expected_version": v0, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD, "reason": "free text"}),
            "REQUEST_FIELD_UNKNOWN",
            "reason",
            "unknown_field",
        ),
        (
            "confirm=false",
            json!({"expected_version": v0, "reason_code": "drill", "confirm": false, "current_password": m1c::PASSWORD}),
            "VALIDATION_FAILED",
            "confirm",
            "required",
        ),
        (
            "confirm 缺省",
            json!({"expected_version": v0, "reason_code": "drill", "current_password": m1c::PASSWORD}),
            "VALIDATION_FAILED",
            "confirm",
            "required",
        ),
        (
            "缺 reason_code",
            json!({"expected_version": v0, "confirm": true, "current_password": m1c::PASSWORD}),
            "VALIDATION_FAILED",
            "reason_code",
            "invalid",
        ),
        (
            "非法 reason_code",
            json!({"expected_version": v0, "reason_code": "rollback", "confirm": true, "current_password": m1c::PASSWORD}),
            "VALIDATION_FAILED",
            "reason_code",
            "invalid",
        ),
        (
            "缺 current_password",
            json!({"expected_version": v0, "reason_code": "drill", "confirm": true}),
            "VALIDATION_FAILED",
            "current_password",
            "required",
        ),
        (
            "错 current_password",
            json!({"expected_version": v0, "reason_code": "drill", "confirm": true, "current_password": "wrong-pw-secret-marker-e2v"}),
            "VALIDATION_FAILED",
            "current_password",
            "incorrect",
        ),
    ] {
        let (s, b) = m1c::e2v(&router, &token, body).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{label} 应 422：{b}");
        assert_eq!(b["code"], exp_code, "{label} code：{b}");
        let details = b["details"].as_array().expect("details 数组");
        assert_eq!(details.len(), 1, "{label} details 恰 1 项：{b}");
        let obj = details[0].as_object().unwrap();
        assert_eq!(
            obj.len(),
            2,
            "{label} details 项恰 2 键（无 index）：{details:?}"
        );
        assert_eq!(obj["field"], field, "{label} field");
        assert_eq!(obj["reason"], reason, "{label} reason");
        assert!(
            !b.to_string().contains("wrong-pw-secret-marker-e2v"),
            "错误响应不得回显密码"
        );
    }
    assert_eq!(m1c::shop_version(&p).await, v0, "全部负向不得改 version");

    // 过期 CAS → 409 CONFIG_VERSION_CONFLICT + 顶层 current_version
    let (s, b) = m1c::e2v(
        &router,
        &token,
        json!({"expected_version": v0 - 1, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "CAS 过期应 409：{b}");
    m1c::assert_err_shape(&b, "CONFIG_VERSION_CONFLICT");
    assert_eq!(b["current_version"].as_i64(), Some(v0));

    // 成功路径 + 同 Idempotency-Key 重放 / 异 body 冲突
    let idem = m1c::idem_key("e2v-ok");
    let (ar_before, _, _) = m1c::state_group(&p, "payment").await;
    let max_rev_before: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(revision_no), 0) FROM settings_revisions WHERE \"group\" = 'payment'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ar_before, max_rev_before);
    let body_ok = json!({
        "expected_version": v0,
        "reason_code": "rollback_image",
        "confirm": true,
        "current_password": m1c::PASSWORD,
    });
    let (_, dr_pre_e2v, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/shop/revert-env",
        Some(&token),
        Some(&idem),
        Some(body_ok.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-V 首次成功：{b}");
    let cv1 = b["config_version"].as_i64().unwrap();
    let rev1 = b["active_revision"].as_i64().unwrap();
    assert_eq!(cv1, v0 + 1);
    assert_eq!(rev1, max_rev_before + 1);
    assert_eq!(b["payment_source_mode"], "env");
    assert_eq!(b["online_pay_enabled"], false);

    // 幂等重放（同 key 同 body）→ 首次 200 结果，不重复 bump version
    let (s, b_re) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/shop/revert-env",
        Some(&token),
        Some(&idem),
        Some(body_ok.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-V 同键重放 200：{b_re}");
    assert_eq!(b_re["config_version"].as_i64(), Some(cv1));
    assert_eq!(b_re["active_revision"].as_i64(), Some(rev1));
    assert_eq!(
        m1c::shop_version(&p).await,
        cv1,
        "同键重放不得再 bump version"
    );
    // 同 key 异 body → 409 IDEMPOTENCY_KEY_REUSED
    let mut body_diff = body_ok.clone();
    body_diff["reason_code"] = json!("emergency");
    let (s, b_diff) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/shop/revert-env",
        Some(&token),
        Some(&idem),
        Some(body_diff),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "同键异 body 应 409：{b_diff}");
    m1c::assert_err_shape(&b_diff, "IDEMPOTENCY_KEY_REUSED");

    // 同事务 DB 断言
    let row: (String, bool, i64) = sqlx::query_as(
        "SELECT payment_source_mode, online_pay_enabled, version FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(row, ("env".to_owned(), false, v0 + 1));
    let (ar_after, dr_after, dirty_after) = m1c::state_group(&p, "payment").await;
    assert_eq!(ar_after, rev1, "active_revision 指向新插入行");
    assert_eq!(dr_after, dr_pre_e2v + 1, "E2-V 草稿 draft_revision+1");
    assert!(dirty_after, "E2-V 后 draft_dirty=true");
    let rev_payload: Value = sqlx::query_scalar(
        "SELECT payload FROM settings_revisions WHERE \"group\" = 'payment' AND revision_no = $1",
    )
    .bind(rev1)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(rev_payload["online_pay_enabled"], false);
    for k in [
        "wechat_mch_id",
        "wechat_pay_app_id",
        "wechat_mch_serial_no",
        "notify_url",
        "refund_notify_url",
    ] {
        assert!(
            rev_payload.get(k).is_some(),
            "revision payload 缺非密键 {k}"
        );
    }
    assert!(
        rev_payload["api_v3_key"].is_object(),
        "payload 含 api_v3_key 秘密引用对象：{rev_payload}"
    );
    assert!(
        rev_payload["mch_private_key"].is_object(),
        "payload 含 mch_private_key 秘密引用对象"
    );
    let rev_text = rev_payload.to_string();
    assert!(
        !rev_text.contains(m1c::APIV3_KEY),
        "revision payload 不得含 apiv3 明文"
    );
    assert!(
        !rev_text.contains("PRIVATE KEY"),
        "revision payload 不得含私钥明文"
    );

    let draft_payload: Value =
        sqlx::query_scalar("SELECT payload FROM settings_drafts WHERE \"group\" = 'payment'")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(
        draft_payload["online_pay_enabled"], false,
        "草稿同步 online=false"
    );

    // 审计 after_data 含 reason_code/active_revision，E8 读取为 schema_version=1 白名单投影
    let audit_id: i64 = sqlx::query_scalar(
        "SELECT id FROM audit_logs WHERE action = 'settings.config.reverted_env' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let raw_after: Value = sqlx::query_scalar("SELECT after_data FROM audit_logs WHERE id = $1")
        .bind(audit_id)
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(raw_after["reason_code"], "rollback_image");
    assert_eq!(raw_after["active_revision"].as_i64(), Some(rev1));
    let (s, e8) = m1c::get(
        &router,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E8 读 E2-V 审计：{e8}");
    assert_eq!(e8["after_data"]["kind"], "settings.config.reverted_env");
    assert_eq!(e8["after_data"]["schema_version"], 1);
    assert_eq!(e8["after_data"]["reason_code"], "rollback_image");
    assert_eq!(e8["after_data"]["active_revision"].as_i64(), Some(rev1));

    // 快照即时收敛为 Env 且 online=false
    let snap = state.settings_snapshot_holder().current();
    assert_eq!(snap.source_mode, SourceMode::Env);
    assert!(!snap.payment.online_pay_enabled);
    let snap_dbg = format!("{snap:?}");
    let lease_dbg = format!("{:?}", snap.payment);
    assert!(snap_dbg.contains("<redacted>") && lease_dbg.contains("<redacted>"));
    assert!(!snap_dbg.contains(m1c::APIV3_KEY) && !lease_dbg.contains(m1c::APIV3_KEY));

    // 连续第二次 E2-V：revision_no 递增、无 23505
    let v1 = m1c::shop_version(&p).await;
    let (s, b2) = m1c::e2v(&router, &token, json!({"expected_version": v1, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK, "连续第二次 E2-V 200：{b2}");
    assert_eq!(b2["active_revision"].as_i64(), Some(rev1 + 1));

    // E2-V → E2-X：得到完整非密草稿（online_pay_enabled=false）
    let v2 = m1c::shop_version(&p).await;
    let (s, _) = m1c::e2v(&router, &token, json!({"expected_version": v2, "reason_code": "emergency", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK);
    let (_, dr_x, dirty_x) = m1c::state_group(&p, "payment").await;
    assert!(dirty_x);
    let (s, bx) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/drafts/payment/discard", Some(&token), Some(&m1c::idem_key("e2vx")), Some(json!({"expected_draft_revision": dr_x, "expected_version": m1c::shop_version(&p).await, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::OK, "E2-V→E2-X 应 200：{bx}");
    let (_, _, dirty_x_after) = m1c::state_group(&p, "payment").await;
    assert!(!dirty_x_after);
    let dp_x: Value =
        sqlx::query_scalar("SELECT payload FROM settings_drafts WHERE \"group\" = 'payment'")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(dp_x["online_pay_enabled"], false);
    assert!(dp_x.get("wechat_mch_id").is_some(), "E2-X 重置草稿含非密键");

    // E2-V → E2-R → E2-P：全部 200 无 23505，active_revision 指向最新插入行
    let v3 = m1c::shop_version(&p).await;
    let (s, bv3) = m1c::e2v(&router, &token, json!({"expected_version": v3, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK, "序列前 E2-V：{bv3}");
    let cv_v3 = bv3["config_version"].as_i64().unwrap();
    let (ar_pre_r, dr_pre_r, _) = m1c::state_group(&p, "payment").await;
    let ver_pre_r = m1c::shop_version(&p).await;
    let (s, br) = m1c::call(&router, Method::POST, "/api/v1/admin/settings/drafts/payment/rollback", Some(&token), Some(&m1c::idem_key("e2vr")), Some(json!({"target_config_version": cv_v3, "reason": "E2-V 后回滚生成草稿", "expected_draft_revision": dr_pre_r, "expected_version": ver_pre_r, "confirm": true, "current_password": m1c::PASSWORD}))).await;
    assert_eq!(s, StatusCode::OK, "E2-V→E2-R 应 200：{br}");
    let (ar_post_r, dr_post_r, _) = m1c::state_group(&p, "payment").await;
    assert_eq!(ar_post_r, ar_pre_r, "E2-R 不改 active_revision");
    assert_eq!(m1c::shop_version(&p).await, ver_pre_r, "E2-R 不改 version");
    let (s, bp) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_post_r}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-V→E2-R→E2-P 应 200：{bp}");
    let (ar_pub1, _, _) = m1c::state_group(&p, "payment").await;
    let max_rev_1: i64 = sqlx::query_scalar(
        "SELECT max(revision_no) FROM settings_revisions WHERE \"group\" = 'payment'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ar_pub1, max_rev_1, "E2-P 后 active_revision 指向最新插入行");

    // E2-V → E2-P：直接发布同步后的草稿
    let v4 = m1c::shop_version(&p).await;
    let (s, _) = m1c::e2v(&router, &token, json!({"expected_version": v4, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD})).await;
    assert_eq!(s, StatusCode::OK);
    let (_, dr_e2p, _) = m1c::state_group(&p, "payment").await;
    let (s, bp2) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_e2p}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E2-V→E2-P 应 200：{bp2}");
    let (ar_pub2, _, _) = m1c::state_group(&p, "payment").await;
    let max_rev_2: i64 = sqlx::query_scalar(
        "SELECT max(revision_no) FROM settings_revisions WHERE \"group\" = 'payment'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ar_pub2, max_rev_2);

    // 409 重读重试上限：客户端最多重试 2 次（构造持续冲突版本，2 次 409 后停止且 DB version 不变）
    let mut cur_v = m1c::shop_version(&p).await;
    let mut conflicts = 0;
    for _attempt in 0..2 {
        let (s, b409) = m1c::e2v(&router, &token, json!({"expected_version": cur_v - 1, "reason_code": "drill", "confirm": true, "current_password": m1c::PASSWORD})).await;
        assert_eq!(s, StatusCode::CONFLICT, "模拟持续冲突 409：{b409}");
        m1c::assert_err_shape(&b409, "CONFIG_VERSION_CONFLICT");
        conflicts += 1;
        cur_v = b409["current_version"].as_i64().unwrap();
    }
    assert_eq!(conflicts, 2, "读回后重试最多 2 次仍冲突停止");
    assert_eq!(m1c::shop_version(&p).await, cur_v, "冲突 E2-V 不改库");

    // break-glass 单事务受控旁路演练（规格 R5.2 Step 4）：只改 online=false、version+1、写应急审计，不改 locked_*/source_mode/草稿/revisions
    sqlx::query("UPDATE shop_settings SET online_pay_enabled = true, payment_source_mode = 'db' WHERE id = 1")
        .execute(&p)
        .await
        .unwrap();
    let before_bg: (bool, String, bool, Option<String>, String, i64, i64) = sqlx::query_as(
        "SELECT online_pay_enabled, payment_source_mode, payment_identity_locked, locked_mch_id, locked_effective_appid, version, (SELECT count(*) FROM settings_revisions) FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    let bg_ticket = format!("BG-{}", m1c::run_tag());
    let mut tx = p.begin().await.unwrap();
    sqlx::query(
        "UPDATE shop_settings SET online_pay_enabled = false, version = version + 1 WHERE id = 1",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_logs (actor_user_id, actor_identity, action, object_type, object_id, after_data, result, request_id) \
         VALUES ($1, 'ops:break-glass', 'settings.break_glass.manual', 'shop_settings', 1, $2, 'ok', $3)",
    )
    .bind(staff.user_id)
    .bind(json!({"ticket": bg_ticket, "reason": "break-glass drill", "old_version": before_bg.5, "new_version": before_bg.5 + 1}))
    .bind(format!("m1-bg-{bg_ticket}"))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let after_bg: (bool, String, bool, Option<String>, String, i64, i64) = sqlx::query_as(
        "SELECT online_pay_enabled, payment_source_mode, payment_identity_locked, locked_mch_id, locked_effective_appid, version, (SELECT count(*) FROM settings_revisions) FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert!(
        !after_bg.0 && before_bg.0,
        "break-glass 强制 online_pay_enabled=false"
    );
    assert_eq!(after_bg.5, before_bg.5 + 1, "break-glass version +1");
    assert_eq!(
        after_bg.1, before_bg.1,
        "break-glass 不改 payment_source_mode"
    );
    assert_eq!(
        after_bg.2, before_bg.2,
        "break-glass 不改 payment_identity_locked"
    );
    assert_eq!(after_bg.3, before_bg.3, "break-glass 不改 locked_mch_id");
    assert_eq!(
        after_bg.4, before_bg.4,
        "break-glass 不改 locked_effective_appid"
    );
    assert_eq!(
        after_bg.6, before_bg.6,
        "break-glass 不改 settings_revisions 行数"
    );
    let bg_aud: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'settings.break_glass.manual' AND request_id = $1")
        .bind(format!("m1-bg-{bg_ticket}"))
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(bg_aud, 1, "同事务应急审计落库");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_audit_01_02_write_guard_dirty_projection_and_secret_leak_guard() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        m1c::test_env_defaults(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "aud12",
        &["settings.manage", m1c::M1_CODE, "audit.view"],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 写侧仓储守卫：闭集外 action 拒绝落库（不断言 23514，因 audit_logs.action 无 CHECK）；闭集内允许构造插入。
    let adapter = PgAdapter::connect(&m1c::admin_database_url(), 4)
        .await
        .expect("pg adapter");
    let uow = adapter.unit_of_work();
    let repo = PgSettingsConfig::new();
    let outside_action = format!("settings.{}", "outside_closed_set_probe_991");
    let mut tx = uow.begin().await.unwrap();
    let mut bad_entry = AuditEntry::ok(outside_action.clone(), "shop_settings", Some(1));
    bad_entry.actor_user_id = None;
    bad_entry.after_data = Some(json!({"probe": true}));
    let bad_res = repo.insert_settings_audit(&mut *tx, &bad_entry).await;
    tx.rollback().await.unwrap();
    assert!(bad_res.is_err(), "仓储必须拒绝闭集外 action 落库");
    let bad_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = $1")
        .bind(&outside_action)
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(bad_rows, 0, "闭集外 action 不得写入 audit_logs");

    let mut tx2 = uow.begin().await.unwrap();
    let mut ok_entry = AuditEntry::ok("settings.draft.discarded", "settings_draft", None);
    ok_entry.after_data =
        Some(json!({"kind": "settings.draft.discarded", "group": "map", "draft_revision": 1}));
    let ok_res = repo.insert_settings_audit(&mut *tx2, &ok_entry).await;
    tx2.rollback().await.unwrap();
    assert!(
        ok_res.is_ok(),
        "闭集内 DTO action 经仓储守卫可正常插入：{ok_res:?}"
    );

    // 正常走 E2-D/E2-P 写秘密与发布（map 两秘密 + payment 完整 notify_url / mch_id + 两秘密）。
    let map_k1 = "MAP-AMAP-KEY-PLAINTEXT-MARKER-0001";
    let map_k2 = "MAP-AMAP-SEC-PLAINTEXT-MARKER-0002";
    let (_, dr_m0, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr_m0,
        json!({}),
        json!({"amap_key": map_k1, "amap_security_code": map_k2}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "map E2-D：{b}");
    let dr_m1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": dr_m1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "map E2-P：{b}");

    let origin = m1c::public_base();
    let mch = "1900001234";
    let pay_vals = m1c::payment_values(mch, "wx1111111111111111", false, &origin);
    let full_notify = format!("{origin}/api/v1/callbacks/wechatpay/order");
    let (_, dr_p0, _) = m1c::state_group(&p, "payment").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "payment",
        dr_p0,
        pay_vals,
        m1c::payment_secrets(),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "payment E2-D：{b}");
    let dr_p1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["payment"],
        json!({"payment": dr_p1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "payment E2-P：{b}");

    // AC-AUDIT-02：审计保留完整 canonical notify_url 与 wechat_mch_id（DB after_data 与 E8 投影双层验证）。
    let pub_audit: (i64, Value) = sqlx::query_as(
        "SELECT id, after_data FROM audit_logs \
         WHERE action = 'settings.draft.published' AND after_data->'revisions' ? 'payment' \
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&p)
    .await
    .expect("payment publish audit row");
    assert_eq!(
        pub_audit.1["revisions"]["payment"]["values"]["notify_url"],
        json!(full_notify),
        "审计保留完整 canonical notify_url：{}",
        pub_audit.1
    );
    assert_eq!(
        pub_audit.1["revisions"]["payment"]["values"]["wechat_mch_id"],
        json!(mch),
        "审计保留完整 wechat_mch_id"
    );
    let (s, e8_pub) = m1c::get(
        &router,
        &format!("/api/v1/admin/audit-logs/{}", pub_audit.0),
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "E8 读发布审计：{e8_pub}");
    assert_eq!(e8_pub["after_data"]["kind"], "settings.draft.published");
    assert_eq!(e8_pub["after_data"]["schema_version"], 1);
    assert_eq!(
        e8_pub["after_data"]["revisions"]["payment"]["values"]["notify_url"],
        json!(full_notify),
        "E8 白名单投影后仍保留完整 notify_url"
    );

    // 全审计行不含任何秘密明文、PEM 片段或 active/草稿密文 base64 片段。
    let audit_texts: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(before_data::text, '') || ' ' || COALESCE(after_data::text, '') FROM audit_logs WHERE actor_user_id = $1",
    )
    .bind(staff.user_id)
    .fetch_all(&p)
    .await
    .unwrap();
    assert!(!audit_texts.is_empty());
    let pem = m1c::merchant_private_pem();
    let pem_body_line = pem
        .lines()
        .map(str::trim)
        .find(|l| l.len() > 40 && !l.starts_with("---"))
        .expect("PEM base64 行")
        .to_owned();
    let cts: Vec<String> = sqlx::query_scalar(
        "SELECT encode(cipher_text, 'base64') FROM app_secrets UNION ALL SELECT encode(cipher_text, 'base64') FROM app_secret_drafts",
    )
    .fetch_all(&p)
    .await
    .unwrap();
    for txt in &audit_texts {
        for plain in [
            map_k1,
            map_k2,
            m1c::APIV3_KEY,
            "BEGIN PRIVATE KEY",
            pem_body_line.as_str(),
        ] {
            assert!(!txt.contains(plain), "审计行泄漏明文/PEM 片段：{plain}");
        }
        for ct in &cts {
            if ct.len() >= 32 {
                let frag = &ct[..32];
                assert!(!txt.contains(frag), "审计行泄漏密文 base64 片段：{frag}");
            }
        }
    }

    // AC-AUDIT-01 读侧：闭集 action 配脏 after_data / NULL after_data → E8 200 legacy_unparsed 不 5xx 不泄密。
    let dirty_marker = "SUPER_DIRTY_SECRET_98765";
    for (act, after, expect_legacy) in [
        (
            "settings.draft.saved",
            Some(json!({"garbage": true, "api_v3_key": dirty_marker})),
            true,
        ),
        ("settings.draft.published", None, true),
        (
            "order.paid",
            Some(json!({"token": "NESTED_TOKEN_SECRET_12345", "amount_cent": 100})),
            false,
        ),
    ] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO audit_logs (actor_user_id, actor_identity, action, object_type, after_data, result, request_id) \
             VALUES ($1, 'staff:M1AUD', $2, 'audit_probe', $3, 'ok', $4) RETURNING id",
        )
        .bind(staff.user_id)
        .bind(act)
        .bind(after.as_ref())
        .bind(format!("m1-aud-{}", m1c::run_tag()))
        .fetch_one(&p)
        .await
        .unwrap();
        let (s, e8) = m1c::get(&router, &format!("/api/v1/admin/audit-logs/{id}"), &token).await;
        assert_eq!(s, StatusCode::OK, "脏审计行 E8 不得 5xx（{act}）：{e8}");
        if expect_legacy {
            assert_eq!(
                e8["after_data"]["kind"], "legacy_unparsed",
                "{act} 投影 legacy_unparsed：{e8}"
            );
            assert_eq!(e8["after_data"]["action"], act);
            assert!(
                !e8.to_string().contains(dirty_marker),
                "legacy_unparsed 不得回带脏秘密"
            );
            assert!(!e8["after_data"].to_string().contains("garbage"));
        } else {
            assert_ne!(
                e8["after_data"]["kind"], "legacy_unparsed",
                "非闭集动作走基线脱敏"
            );
            assert!(
                !e8.to_string().contains("NESTED_TOKEN_SECRET_12345"),
                "基线脱敏掩掉 token 值"
            );
        }
    }

    m1c::reset_m1_state(&p).await;
}

async fn run_p1_script(
    mode: &str,
    group_id: i64,
    customer_owner_group_id: i64,
    ticket: &str,
    actor_user_id: i64,
) -> (bool, String) {
    let root = workspace_root();
    let script = root.join("scripts/db/run_p1_credential_grant.sh");
    let admin_url = m1c::admin_database_url();
    let mode = mode.to_owned();
    let ticket = ticket.to_owned();
    tokio::task::spawn_blocking(move || {
        let out = Command::new("bash")
            .arg(&script)
            .current_dir(&root)
            .env("MODE", &mode)
            .env("GROUP_ID", group_id.to_string())
            .env(
                "CUSTOMER_OWNER_GROUP_ID",
                customer_owner_group_id.to_string(),
            )
            .env("CHANGE_TICKET", &ticket)
            .env("APPROVED_BY", "m1-p1-operator")
            .env("ACTOR_USER_ID", actor_user_id.to_string())
            .env("DATABASE_URL", &admin_url)
            .output()
            .expect("spawn p1 script");
        (
            out.status.success(),
            format!(
                "stdout={}\nstderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    })
    .await
    .expect("p1 join")
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_audit_03_p1_grant_revoke_bump_and_immediate_session_invalidation() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        m1c::test_env_defaults(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let owner_st = m1c::seed_staff(&p, &tag, "p1own", &["settings.manage"], m1c::PASSWORD).await;
    let impl_st = m1c::seed_staff(&p, &tag, "p1imp", &["settings.manage"], m1c::PASSWORD).await;
    let actor_st = m1c::seed_staff(&p, &tag, "p1act", &["audit.view"], m1c::PASSWORD).await;
    let auditor_st = m1c::seed_staff(&p, &tag, "p1aud", &["audit.view"], m1c::PASSWORD).await;
    let impl_token = m1c::login_staff(&router, &impl_st.login_name, m1c::PASSWORD).await;
    let auditor_token = m1c::login_staff(&router, &auditor_st.login_name, m1c::PASSWORD).await;

    let holders: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM permission_groups WHERE permissions @> ARRAY['settings.credentials.manage']::text[]",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(holders, 0, "初始无任何权限组持码");

    // 先给客户负责人组 owner 授权（后续跨组 revoke 前置要求 owner 持码）。
    let (ok, log) = run_p1_script(
        "grant",
        owner_st.group_id,
        owner_st.group_id,
        &format!("P1-M1-{tag}-OWN"),
        actor_st.user_id,
    )
    .await;
    assert!(ok, "P1 owner grant 失败：{log}");

    // impl 组授予前会话可用 E1（持 settings.manage）。
    let (s, b) = m1c::get(&router, "/api/v1/admin/settings/state", &impl_token).await;
    assert_eq!(s, StatusCode::OK, "bump 前旧会话可用：{b}");
    let impl_ver_before: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT auth_version FROM principal_auth_version WHERE identity_id = $1), 1)",
    )
    .bind(impl_st.identity_id)
    .fetch_one(&p)
    .await
    .unwrap();

    let (ok, log) = run_p1_script(
        "grant",
        impl_st.group_id,
        owner_st.group_id,
        &format!("P1-M1-{tag}-IMP"),
        actor_st.user_id,
    )
    .await;
    assert!(ok, "P1 impl grant 失败：{log}");
    let impl_perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(impl_st.group_id)
            .fetch_one(&p)
            .await
            .unwrap();
    assert!(impl_perms.iter().any(|x| x == m1c::M1_CODE));
    assert!(
        impl_perms.iter().any(|x| x == "settings.manage"),
        "原权限保留"
    );
    assert_eq!(
        impl_perms.iter().filter(|x| *x == m1c::M1_CODE).count(),
        1,
        "不重复 array_append"
    );
    let impl_ver_after: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(impl_st.identity_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        impl_ver_after,
        impl_ver_before + 1,
        "auth_version 精确 +1（无行时为 1→2）"
    );
    if impl_ver_before == 1 {
        assert_eq!(impl_ver_after, 2, "无行插入时 version=2");
    }

    // NB-14：bump 后旧会话下一请求立即 401 AUTH_REQUIRED（不等缓存 TTL）。
    let (s, b_stale) = m1c::get(&router, "/api/v1/admin/settings/state", &impl_token).await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "bump 后旧会话首请求即 401：{b_stale}"
    );
    m1c::assert_err_shape(&b_stale, "AUTH_REQUIRED");

    let grant_audit_id: i64 = sqlx::query_scalar(
        "SELECT id FROM audit_logs WHERE action = 'permission.change' AND object_id = $1 AND after_data->>'change' = 'grant_temporary'",
    )
    .bind(impl_st.group_id)
    .fetch_one(&p)
    .await
    .unwrap();

    // 目标组幂等（H-T7）：重复 grant 不二次 bump、不重复审计、不重复追加。
    let (ok, log) = run_p1_script(
        "grant",
        impl_st.group_id,
        owner_st.group_id,
        &format!("P1-M1-{tag}-IMP2"),
        actor_st.user_id,
    )
    .await;
    assert!(ok, "P1 重复 grant 幂等退出 0：{log}");
    let ver_repeat: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(impl_st.identity_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        ver_repeat, impl_ver_after,
        "幂等 grant 不再 bump auth_version"
    );
    let grant_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'permission.change' AND object_id = $1 AND after_data->>'change' = 'grant_temporary'",
    )
    .bind(impl_st.group_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(grant_cnt, 1, "幂等 grant 不重复写审计");

    // 收尾前置负向：CUSTOMER_OWNER_GROUP 未持码时不得撤回 impl。
    let owner2_st = m1c::seed_staff(&p, &tag, "p1o2", &["settings.manage"], m1c::PASSWORD).await;
    let (ok_rev_bad, _) = run_p1_script(
        "revoke",
        impl_st.group_id,
        owner2_st.group_id,
        &format!("P1-M1-{tag}-BADREV"),
        actor_st.user_id,
    )
    .await;
    assert!(!ok_rev_bad, "owner 未持码时 revoke impl 必须拒绝");
    let still_holds: bool = sqlx::query_scalar("SELECT permissions @> ARRAY['settings.credentials.manage']::text[] FROM permission_groups WHERE id = $1")
        .bind(impl_st.group_id)
        .fetch_one(&p)
        .await
        .unwrap();
    assert!(still_holds, "被拒 revoke 不改变 impl 权限");

    // 纯 Staff 守卫负向：组内含非 Staff（customer）成员身份时拒绝授权。
    let cust = m1c::seed_customer(&p, &m1c::run_tag(), "approved", false).await;
    let mixed_st = m1c::seed_staff(&p, &tag, "p1mix", &["settings.manage"], m1c::PASSWORD).await;
    let pw_hash: String =
        sqlx::query_scalar("SELECT password_hash FROM staff_credentials WHERE identity_id = $1")
            .bind(mixed_st.identity_id)
            .fetch_one(&p)
            .await
            .unwrap();
    let mix_login = format!("m1_mix_{}", m1c::run_tag());
    sqlx::query("INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)")
        .bind(cust.identity_id)
        .bind(&mix_login)
        .bind(&pw_hash)
        .bind(mixed_st.group_id)
        .execute(&p)
        .await
        .unwrap();
    let (ok_mix, _) = run_p1_script(
        "grant",
        mixed_st.group_id,
        owner_st.group_id,
        &format!("P1-M1-{tag}-MIX"),
        actor_st.user_id,
    )
    .await;
    sqlx::query("DELETE FROM staff_credentials WHERE login_name = $1")
        .bind(&mix_login)
        .execute(&p)
        .await
        .unwrap();
    assert!(!ok_mix, "含非 Staff 成员的组必须被 P1 纯 Staff 守卫拒绝");
    let mix_holds: bool = sqlx::query_scalar("SELECT permissions @> ARRAY['settings.credentials.manage']::text[] FROM permission_groups WHERE id = $1")
        .bind(mixed_st.group_id)
        .fetch_one(&p)
        .await
        .unwrap();
    assert!(!mix_holds);

    // 正常 revoke 收尾：array_remove 精确回收、成员 auth_version 再 +1、恰一条 revoke_temporary 审计。
    let (ok_rev, log_rev) = run_p1_script(
        "revoke",
        impl_st.group_id,
        owner_st.group_id,
        &format!("P1-M1-{tag}-REV"),
        actor_st.user_id,
    )
    .await;
    assert!(ok_rev, "P1 revoke 失败：{log_rev}");
    let impl_perms_after: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(impl_st.group_id)
            .fetch_one(&p)
            .await
            .unwrap();
    assert!(
        !impl_perms_after.iter().any(|x| x == m1c::M1_CODE),
        "revoke 后权限精确回收"
    );
    assert!(impl_perms_after.iter().any(|x| x == "settings.manage"));
    let impl_ver_rev: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(impl_st.identity_id)
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(
        impl_ver_rev,
        impl_ver_after + 1,
        "revoke 成员 version 再 +1"
    );
    let revoke_rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM audit_logs WHERE action = 'permission.change' AND object_id = $1 AND result = 'ok' AND after_data->>'change' = 'revoke_temporary'",
    )
    .bind(impl_st.group_id)
    .fetch_all(&p)
    .await
    .unwrap();
    assert_eq!(revoke_rows.len(), 1, "恰一条 revoke_temporary ok 审计");

    // 收尾后旧会话（即使重新登录获得新 auth_version）也不再持有 M1_CODE 权限。
    let impl_token_new = m1c::login_staff(&router, &impl_st.login_name, m1c::PASSWORD).await;
    let (_, dr_chk, _) = m1c::state_group(&p, "payment").await;
    let (s, b_forbid) = m1c::e2d_pass(
        &router,
        &impl_token_new,
        "payment",
        dr_chk,
        json!({}),
        json!({}),
        json!([]),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "revoke 后新会话不再能写敏感草稿：{b_forbid}"
    );
    assert_eq!(
        m1c::state_group(&p, "payment").await.1,
        dr_chk,
        "拒绝草稿不改变 draft_revision"
    );
    let _ = impl_token_new;

    // 带 owner 组当前仍持码（revoke 提交不变量）。
    let owner_holds: bool = sqlx::query_scalar("SELECT permissions @> ARRAY['settings.credentials.manage']::text[] FROM permission_groups WHERE id = $1")
        .bind(owner_st.group_id)
        .fetch_one(&p)
        .await
        .unwrap();
    assert!(owner_holds);

    // E8 读取 P1 历史 `payload_version` 格式审计 → 200 版本化 DTO（schema_version=1、去 payload_version、保留 kind 与业务字段）。
    for (aid, change) in [
        (grant_audit_id, "grant_temporary"),
        (revoke_rows[0], "revoke_temporary"),
    ] {
        let (s, e8) = m1c::get(
            &router,
            &format!("/api/v1/admin/audit-logs/{aid}"),
            &auditor_token,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E8 读 P1 审计 200：{e8}");
        assert_eq!(e8["after_data"]["kind"], "permission.change");
        assert_eq!(e8["after_data"]["schema_version"], json!(1));
        assert!(
            e8["after_data"].get("payload_version").is_none(),
            "E8 不输出旧 payload_version 键"
        );
        assert_eq!(e8["after_data"]["change"], change);
        assert_eq!(
            e8["after_data"]["group_id"].as_i64(),
            Some(impl_st.group_id)
        );
        assert_eq!(e8["after_data"]["permission_code"], m1c::M1_CODE);
    }

    // 收回 owner 自身持码（单组自撤），保证全库回到无组持码状态。
    let (ok_own_rev, own_log) = run_p1_script(
        "revoke",
        owner_st.group_id,
        owner_st.group_id,
        &format!("P1-M1-{tag}-OWNREV"),
        actor_st.user_id,
    )
    .await;
    assert!(ok_own_rev, "P1 owner 自撤失败：{own_log}");
    let final_holders: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM permission_groups WHERE permissions @> ARRAY['settings.credentials.manage']::text[]",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(final_holders, 0, "全部收尾后全库无组持码");

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_sun2_01_scene_key_db_rules_0003_and_create_invite_23505_retry() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "sales", &["settings.manage"], m1c::PASSWORD).await;
    let sid = staff.identity_id;

    // DDL：NOT NULL、DEFAULT（无 lower()）、唯一索引、CHECK 约束。
    let nullable: String = sqlx::query_scalar(
        "SELECT is_nullable FROM information_schema.columns WHERE table_name = 'salesperson_invites' AND column_name = 'scene_key'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(nullable, "NO");
    let default_expr: String = sqlx::query_scalar(
        "SELECT pg_get_expr(d.adbin, d.adrelid) FROM pg_attrdef d \
         JOIN pg_attribute a ON a.attrelid = d.adrelid AND a.attnum = d.adnum \
         WHERE a.attrelid = 'salesperson_invites'::regclass AND a.attname = 'scene_key'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert!(
        default_expr.contains("encode") && !default_expr.contains("lower"),
        "DEFAULT 公式合规且无 lower()：{default_expr}"
    );
    let uidx: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_indexes WHERE tablename = 'salesperson_invites' AND indexname = 'uq_salesperson_invites_scene_key' AND indexdef ILIKE '%UNIQUE INDEX%'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(uidx, 1, "scene_key 唯一索引存在");
    let ck_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_constraint WHERE conrelid = 'salesperson_invites'::regclass AND conname = 'ck_salesperson_invites_scene_key'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(ck_cnt, 1, "scene_key CHECK 约束存在");

    // 旧式省略 scene_key INSERT → 00000 且落库 22 字符 base64url。
    let tok_base = format!("m1scene-{}", m1c::run_tag());
    let auto_scene: String = sqlx::query_scalar(
        "INSERT INTO salesperson_invites (token, salesperson_identity_id, share_target, expires_at) VALUES ($1, $2, 'home', now() + interval '30 days') RETURNING scene_key",
    )
    .bind(format!("{tok_base}-auto"))
    .bind(sid)
    .fetch_one(&p)
    .await
    .expect("省略 scene_key 旧式 INSERT 成功");
    assert!(
        is_22_scene(&auto_scene),
        "默认 scene_key 合法：{auto_scene}"
    );

    for (label, sql, expected) in [
        (
            "21 字符 scene_key → 23514",
            format!(
                "INSERT INTO salesperson_invites (token, scene_key, salesperson_identity_id) VALUES ('{tok_base}-s21', '{}', {sid})",
                "A".repeat(21)
            ),
            "23514",
        ),
        (
            "23 字符 scene_key → 23514",
            format!(
                "INSERT INTO salesperson_invites (token, scene_key, salesperson_identity_id) VALUES ('{tok_base}-s23', '{}', {sid})",
                "A".repeat(23)
            ),
            "23514",
        ),
        (
            "显式 NULL scene_key → 23502",
            format!(
                "INSERT INTO salesperson_invites (token, scene_key, salesperson_identity_id) VALUES ('{tok_base}-null', NULL, {sid})"
            ),
            "23502",
        ),
    ] {
        let err = sqlx::query(&sql).execute(&p).await.expect_err(label);
        let code = err
            .as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.to_string());
        assert_eq!(
            code.as_deref(),
            Some(expected),
            "{label}：实际 {code:?} ({err})"
        );
    }

    let fixed_scene = "ABCDEFGHIJKLMNOPQRSTUV";
    assert!(is_22_scene(fixed_scene));
    sqlx::query("INSERT INTO salesperson_invites (token, scene_key, salesperson_identity_id) VALUES ($1, $2, $3)")
        .bind(format!("{tok_base}-dup1"))
        .bind(fixed_scene)
        .bind(sid)
        .execute(&p)
        .await
        .expect("首个显式合法 scene_key 成功");
    let dup_err = sqlx::query("INSERT INTO salesperson_invites (token, scene_key, salesperson_identity_id) VALUES ($1, $2, $3)")
        .bind(format!("{tok_base}-dup2"))
        .bind(fixed_scene)
        .bind(sid)
        .execute(&p)
        .await
        .expect_err("重复 scene_key 应 23505");
    assert_eq!(
        dup_err
            .as_database_error()
            .and_then(|d| d.code())
            .as_deref(),
        Some("23505"),
        "重复合法 scene_key 23505"
    );

    let bad_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM salesperson_invites WHERE scene_key IS NULL OR char_length(scene_key) <> 22 OR scene_key !~ '^[A-Za-z0-9_-]{22}$'",
    )
    .fetch_one(&p)
    .await
    .unwrap();
    assert_eq!(bad_rows, 0, "全表 scene_key 非空、长度与正则合规");
    let total_inv: i64 = sqlx::query_scalar("SELECT count(*) FROM salesperson_invites")
        .fetch_one(&p)
        .await
        .unwrap();
    let distinct_inv: i64 =
        sqlx::query_scalar("SELECT count(DISTINCT scene_key) FROM salesperson_invites")
            .fetch_one(&p)
            .await
            .unwrap();
    assert_eq!(total_inv, distinct_inv, "全表 scene_key 无重复");

    // DB34 上原样跑 0003_catalog_pricing_assert.sql（T4a/T4b/T4c 归属 0003，不改文件）。
    let migs = workspace_root().join("migrations/verify/0003_catalog_pricing_assert.sql");
    let db34_url = m1c::admin_database_url();
    let (ok_0003, log_0003) =
        tokio::task::spawn_blocking(move || run_psql_file_sync(&db34_url, &migs))
            .await
            .unwrap();
    assert!(ok_0003, "DB34 原样跑 0003 全绿：{log_0003}");

    // 新代码 create_invite：20 次显式非空 token 与非空 22 字符 scene_key，互不跨客户/跨次复用。
    let adapter = PgAdapter::connect(&m1c::admin_database_url(), 4)
        .await
        .unwrap();
    let uow = adapter.unit_of_work();
    let repo = PgCustomers;
    let mut tokens = std::collections::HashSet::new();
    let mut scenes = std::collections::HashSet::new();
    for _ in 0..20 {
        let mut tx = uow.begin().await.unwrap();
        let inv = repo
            .create_invite(&mut *tx, IdentityId::new(sid), "home", None)
            .await
            .expect("create_invite 正常创建");
        tx.commit().await.unwrap();
        assert!(!inv.token.is_empty(), "token 非空");
        let sc: String =
            sqlx::query_scalar("SELECT scene_key FROM salesperson_invites WHERE id = $1")
                .bind(inv.invite_id)
                .fetch_one(&p)
                .await
                .unwrap();
        assert!(is_22_scene(&sc), "新代码 scene_key 非空且 22 字符：{sc}");
        assert!(tokens.insert(inv.token), "token 不复用");
        assert!(scenes.insert(sc), "scene_key 不复用");
    }

    // 人工注入同键 23505 冲突：前 2 次失败、第 3 次成功（序列 nextval 不受 SAVEPOINT 回滚影响，精确计量尝试次数）。
    sqlx::query("CREATE SEQUENCE IF NOT EXISTS m1_invite_retry_seq")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query_scalar::<_, i64>("SELECT setval('m1_invite_retry_seq', 1, false)")
        .fetch_one(&p)
        .await
        .unwrap();
    sqlx::query(
        "CREATE OR REPLACE FUNCTION m1_invite_retry_fn() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN \
           IF nextval('m1_invite_retry_seq') <= TG_ARGV[0]::bigint THEN \
             RAISE EXCEPTION 'injected unique violation' USING ERRCODE = '23505'; \
           END IF; \
           RETURN NEW; \
         END $$",
    )
    .execute(&p)
    .await
    .unwrap();
    sqlx::query("DROP TRIGGER IF EXISTS m1_invite_retry_trg ON salesperson_invites")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER m1_invite_retry_trg BEFORE INSERT ON salesperson_invites FOR EACH ROW EXECUTE FUNCTION m1_invite_retry_fn('2')")
        .execute(&p)
        .await
        .unwrap();

    let mut tx = uow.begin().await.unwrap();
    let first_try = repo
        .create_invite(&mut *tx, IdentityId::new(sid), "product", None)
        .await;
    let first_ok = first_try.is_ok();
    if let Ok(ref inv) = first_try {
        tx.commit().await.unwrap();
        let sc: String =
            sqlx::query_scalar("SELECT scene_key FROM salesperson_invites WHERE id = $1")
                .bind(inv.invite_id)
                .fetch_one(&p)
                .await
                .unwrap();
        assert!(is_22_scene(&sc));
    } else {
        tx.rollback().await.ok();
    }
    let seq_after_3: i64 = sqlx::query_scalar("SELECT last_value FROM m1_invite_retry_seq")
        .fetch_one(&p)
        .await
        .unwrap();

    // 改成恒冲突阈值 10：必须在第 3 次尝试后停止（不超试）。
    sqlx::query("DROP TRIGGER IF EXISTS m1_invite_retry_trg ON salesperson_invites")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER m1_invite_retry_trg BEFORE INSERT ON salesperson_invites FOR EACH ROW EXECUTE FUNCTION m1_invite_retry_fn('10')")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query_scalar::<_, i64>("SELECT setval('m1_invite_retry_seq', 1, false)")
        .fetch_one(&p)
        .await
        .unwrap();
    let mut tx2 = uow.begin().await.unwrap();
    let second_try = repo
        .create_invite(&mut *tx2, IdentityId::new(sid), "home", None)
        .await;
    let second_err = second_try.is_err();
    tx2.rollback().await.ok();
    let seq_after_exhaust: i64 = sqlx::query_scalar("SELECT last_value FROM m1_invite_retry_seq")
        .fetch_one(&p)
        .await
        .unwrap();

    // 无条件清理触发器/函数/序列与测试邀请行。
    sqlx::query("DROP TRIGGER IF EXISTS m1_invite_retry_trg ON salesperson_invites")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DROP FUNCTION IF EXISTS m1_invite_retry_fn()")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DROP SEQUENCE IF EXISTS m1_invite_retry_seq")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DELETE FROM salesperson_invites WHERE salesperson_identity_id = $1")
        .bind(sid)
        .execute(&p)
        .await
        .unwrap();

    assert!(first_ok, "注入前两次 23505 后第三次 create_invite 应成功");
    assert_eq!(seq_after_3, 3, "重试在第 3 次尝试成功，nextval 恰推进到 3");
    assert!(second_err, "持续 23505 时 create_invite 重试耗尽返回 Err");
    assert_eq!(
        seq_after_exhaust, 3,
        "最多尝试 3 次不超试（last_value 恰为 3）"
    );

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb07_02_readiness_secrets_ciphertext_draft_fence_and_schema() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        m1c::test_env_defaults(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "rdy",
        &["settings.manage", m1c::M1_CODE],
        m1c::PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, m1c::PASSWORD).await;

    // 发布 active map/amap_key 使 app_secrets 有 key_version=1 行。
    let (_, dr0, _) = m1c::state_group(&p, "map").await;
    let (s, b) = m1c::e2d_pass(
        &router,
        &token,
        "map",
        dr0,
        json!({}),
        json!({"amap_key": "ready-map-amap-key-1"}),
        json!([]),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "map E2-D：{b}");
    let dr1 = b["draft_revision"].as_i64().unwrap();
    let (s, b) = m1c::e2p(
        &router,
        &token,
        &["map"],
        json!({"map": dr1}),
        m1c::shop_version(&p).await,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "map E2-P：{b}");

    // 匿名 live 200；ready 基线 200 且检查项恰 4 项 database/schema/secrets/fence。
    let (s_live, _, live_txt) = raw_http(&router, Method::GET, "/health/live", None, None).await;
    assert_eq!(s_live, StatusCode::OK);
    let live_json: Value = serde_json::from_str(&live_txt).unwrap();
    assert_eq!(live_json["status"], "up");

    let (s0, _, txt0) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(s0, StatusCode::OK, "初始 ready 200：{txt0}");
    let b0: Value = serde_json::from_str(&txt0).unwrap();
    let names: Vec<&str> = b0["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["database", "schema", "secrets", "fence"]);
    assert_eq!(find_check(&b0, "fence")["status"], "up");
    assert_eq!(find_check(&b0, "fence")["detail"], "mode=off");

    // ① active app_secrets key_version 无密钥环覆盖 → 503 secrets down、detail 通用串、响应无内部字段、WARN 日志含两字段。
    sqlx::query("UPDATE app_secrets SET key_version = 99 WHERE name = 'amap_key'")
        .execute(&p)
        .await
        .unwrap();
    let (buf, guard) = m1c::capture_logs();
    let (s1, _, txt1) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    drop(guard);
    let logs = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert_eq!(
        s1,
        StatusCode::SERVICE_UNAVAILABLE,
        "key_version 无覆盖应 503：{txt1}"
    );
    let b1: Value = serde_json::from_str(&txt1).unwrap();
    assert_eq!(b1["status"], "down");
    assert_eq!(find_check(&b1, "secrets")["status"], "down");
    assert_eq!(find_check(&b1, "secrets")["detail"], "凭据密钥环不完整");
    assert!(
        !txt1.contains("active_key_version") && !txt1.contains("missing_key_versions"),
        "响应体不得含内部密钥版本字段"
    );
    assert!(
        logs.contains("app_secrets 存在密钥环外 key_version"),
        "告警日志文案：{logs}"
    );
    assert!(
        logs.contains("active_key_version") && logs.contains("missing_key_versions"),
        "告警日志含两结构化字段：{logs}"
    );
    assert!(
        logs.contains("99"),
        "missing_key_versions 含缺失版本 99：{logs}"
    );

    sqlx::query("UPDATE app_secrets SET key_version = 1 WHERE name = 'amap_key'")
        .execute(&p)
        .await
        .unwrap();
    let (s_back, _, _) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(
        s_back,
        StatusCode::OK,
        "恢复 key_version=1 后 ready 回到 200"
    );

    // ② active 密文损坏（GCM 不可解但 key_version 在环内）→ ready 仍 200、secrets up。
    sqlx::query("UPDATE app_secrets SET cipher_text = decode(repeat('ab', 32), 'hex'), nonce = decode(repeat('cd', 12), 'hex') WHERE name = 'amap_key'")
        .execute(&p)
        .await
        .unwrap();
    let (s2, _, txt2) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(
        s2,
        StatusCode::OK,
        "active 密文损坏不解密不影响 ready 200：{txt2}"
    );
    let b2: Value = serde_json::from_str(&txt2).unwrap();
    assert_eq!(find_check(&b2, "secrets")["status"], "up");

    // ③ 草稿（key_version=77 环外）、令牌缓存（环外+坏密文）、公钥表（已退役倒置窗口）异常 → ready 均 200。
    sqlx::query("UPDATE app_secret_drafts SET key_version = 77 WHERE \"group\" = 'map'")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO wx_token_cache (app_id, secret_fingerprint, cipher_text, nonce, key_version, expires_at) \
         VALUES ('m1probeappid1', repeat('0', 64), decode(repeat('ef', 32), 'hex'), decode(repeat('11', 12), 'hex'), 77, now() + interval '1 hour')",
    )
    .execute(&p)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO wechat_platform_keys (key_id, public_key_pem, fingerprint, status, not_before, retired_after) \
         VALUES ('M1PROBEPK', 'probe-not-pem', repeat('1', 64), 'retired', now(), now() - interval '1 hour')",
    )
    .execute(&p)
    .await
    .unwrap();
    let (s3, _, txt3) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(
        s3,
        StatusCode::OK,
        "草稿/令牌/公钥表异常均不影响 secrets ready 200：{txt3}"
    );

    sqlx::query("UPDATE app_secret_drafts SET key_version = 1 WHERE \"group\" = 'map'")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DELETE FROM wx_token_cache WHERE app_id = 'm1probeappid1'")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DELETE FROM wechat_platform_keys WHERE key_id = 'M1PROBEPK'")
        .execute(&p)
        .await
        .unwrap();
    sqlx::query("DELETE FROM app_secrets WHERE name = 'amap_key'")
        .execute(&p)
        .await
        .unwrap();

    // schema 判定：无 dirty 列、按 max(version) >= EXPECTED（DB34 max=34 >= 30 旧镜像期望 30 满足）；删 34 行模拟缺 34 → 503。
    assert!(
        include_str!("../../adapters/src/pg.rs").contains("version >= EXPECTED_SCHEMA_VERSION")
    );
    let checksum34: String =
        sqlx::query_scalar("SELECT checksum FROM schema_migrations WHERE version = 34")
            .fetch_one(&p)
            .await
            .unwrap();
    sqlx::query("DELETE FROM schema_migrations WHERE version = 34")
        .execute(&p)
        .await
        .unwrap();
    let (s_sch, _, txt_sch) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(
        s_sch,
        StatusCode::SERVICE_UNAVAILABLE,
        "schema 缺版本应 503：{txt_sch}"
    );
    let bs: Value = serde_json::from_str(&txt_sch).unwrap();
    assert_eq!(find_check(&bs, "schema")["status"], "down");
    assert_eq!(find_check(&bs, "database")["status"], "up");
    assert_eq!(find_check(&bs, "fence")["status"], "up");
    sqlx::query("INSERT INTO schema_migrations (version, checksum) VALUES (34, $1)")
        .bind(&checksum34)
        .execute(&p)
        .await
        .unwrap();
    let (s_sch2, _, _) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(s_sch2, StatusCode::OK, "恢复 34 后 schema ready 200");
    let mv: (i64, i64) = sqlx::query_as("SELECT count(*), max(version) FROM schema_migrations")
        .fetch_one(&p)
        .await
        .unwrap();
    assert_eq!(mv, (34, 34), "schema_migrations 完整恢复 34 行 max=34");

    // ④ fence=rolling / rollback 下 ready 仍 200 且 fence=up、detail 含 mode；栅栏只拦配置写。
    for (mode, mstr) in [
        (WriteFenceMode::Rolling, "rolling"),
        (WriteFenceMode::Rollback, "rollback"),
    ] {
        let (r_fence, _, _) = m1c::build_m1_router(
            &m1c::app_database_url(),
            m1c::test_cipher(),
            mode,
            false,
            m1c::test_env_defaults(),
            false,
            None,
        )
        .await;
        let (sf, _, tf) = raw_http(&r_fence, Method::GET, "/health/ready", None, None).await;
        assert_eq!(sf, StatusCode::OK, "fence={mstr} ready 仍 200：{tf}");
        let bf: Value = serde_json::from_str(&tf).unwrap();
        assert_eq!(find_check(&bf, "fence")["status"], "up");
        assert_eq!(find_check(&bf, "fence")["detail"], format!("mode={mstr}"));
        assert_eq!(find_check(&bf, "secrets")["status"], "up");
        assert_eq!(find_check(&bf, "schema")["status"], "up");

        let (s_pub, _, tp) = raw_http(
            &r_fence,
            Method::POST,
            "/api/v1/admin/settings/publish",
            None,
            Some(json!({})),
        )
        .await;
        assert_eq!(
            s_pub,
            StatusCode::SERVICE_UNAVAILABLE,
            "fence={mstr} E2-P 写应 503：{tp}"
        );
        assert!(tp.contains("SETTINGS_WRITE_FENCE_ACTIVE"));

        if mode == WriteFenceMode::Rollback {
            let (s_e2v, _, te) = raw_http(
                &r_fence,
                Method::POST,
                "/api/v1/admin/settings/shop/revert-env",
                None,
                Some(json!({})),
            )
            .await;
            assert_eq!(
                s_e2v,
                StatusCode::UNAUTHORIZED,
                "F2 rollback 仅放行 E2-V（未认证到 401 而非栅栏 503）：{te}"
            );
        }
        let (sf2, _, _) = raw_http(&r_fence, Method::GET, "/health/ready", None, None).await;
        assert_eq!(sf2, StatusCode::OK, "配置写被栅栏拦截后 ready 仍 200");
    }

    m1c::reset_m1_state(&p).await;
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn ac_rb07_03_live_ready_and_metrics_app_layer() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, state, _) = m1c::build_m1_router(
        &m1c::app_database_url(),
        m1c::test_cipher(),
        WriteFenceMode::Off,
        false,
        m1c::test_env_defaults(),
        false,
        None,
    )
    .await;

    let (s_live, _, live_txt) = raw_http(&router, Method::GET, "/health/live", None, None).await;
    assert_eq!(s_live, StatusCode::OK, "匿名 live 200：{live_txt}");
    assert!(live_txt.contains("up"));
    let (s_ready, _, _) = raw_http(&router, Method::GET, "/health/ready", None, None).await;
    assert_eq!(s_ready, StatusCode::OK, "匿名 ready 200");

    // ① 直连 app 业务端口路由：GET /metrics → 404 JSON，非 Prometheus 文本。
    let (s_m, h_m, m_txt) = raw_http(&router, Method::GET, "/metrics", None, None).await;
    assert_eq!(
        s_m,
        StatusCode::NOT_FOUND,
        "业务路由 /metrics 必须 404：{m_txt}"
    );
    let ct = h_m
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("application/json"),
        "404 返回 JSON content-type：{ct}"
    );
    assert!(
        !m_txt.contains("# HELP") && !m_txt.contains("# TYPE"),
        "不得返回 Prometheus 文本"
    );
    let mj: Value = serde_json::from_str(&m_txt).expect("404 JSON body");
    assert_eq!(mj["code"], "NOT_FOUND");

    // E6 手动重载快照：credentials.manage+Staff 双守卫、幂等键必填、重放幂等、同键异参 409。
    let tag = m1c::run_tag();
    let only_manage = m1c::seed_staff(&p, &tag, "e6a", &["settings.manage"], m1c::PASSWORD).await;
    let cred_staff = m1c::seed_staff(&p, &tag, "e6b", &[m1c::M1_CODE], m1c::PASSWORD).await;
    let only_manage_token = m1c::login_staff(&router, &only_manage.login_name, m1c::PASSWORD).await;
    let cred_token = m1c::login_staff(&router, &cred_staff.login_name, m1c::PASSWORD).await;
    let (s_e6_403, b_e6_403) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/reload",
        Some(&only_manage_token),
        Some(&m1c::idem_key("e6-403")),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        s_e6_403,
        StatusCode::FORBIDDEN,
        "仅 settings.manage 调 E6 应 403：{b_e6_403}"
    );
    let (s_e6_noidem, b_e6_noidem) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/reload",
        Some(&cred_token),
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        s_e6_noidem,
        StatusCode::UNPROCESSABLE_ENTITY,
        "E6 缺 Idempotency-Key 应 422：{b_e6_noidem}"
    );
    m1c::assert_err_shape(&b_e6_noidem, "VALIDATION_FAILED");
    let e6_key = m1c::idem_key("e6-ok");
    let (s_e6, b_e6) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/reload",
        Some(&cred_token),
        Some(&e6_key),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_e6, StatusCode::OK, "E6 重载应 200：{b_e6}");
    assert_eq!(b_e6["reloaded"], json!(true));
    let e6_cv = b_e6["config_version"].as_i64().unwrap();
    assert_eq!(
        state.settings_snapshot_holder().current().config_version,
        e6_cv
    );
    let (s_e6_re, b_e6_re) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/reload",
        Some(&cred_token),
        Some(&e6_key),
        Some(json!({})),
    )
    .await;
    assert_eq!(s_e6_re, StatusCode::OK);
    assert_eq!(
        b_e6_re["config_version"].as_i64(),
        Some(e6_cv),
        "E6 幂等重放不重复执行"
    );
    let (s_e6_409, _) = m1c::call(
        &router,
        Method::POST,
        "/api/v1/admin/settings/reload",
        Some(&cred_token),
        Some(&e6_key),
        Some(json!({"expected_version": e6_cv})),
    )
    .await;
    assert_eq!(s_e6_409, StatusCode::CONFLICT, "E6 同键异 body 应 409");

    // 独立 metrics 监听路由（内网抓取层应用侧）：/metrics 200、输出 settings_write_fence{mode=...}、无秘密/原始敏感值。
    let m_router = b2b_app::router::build_metrics_router(state.clone());
    let (s_im, _, im_txt) = raw_http(&m_router, Method::GET, "/metrics", None, None).await;
    assert_eq!(
        s_im,
        StatusCode::OK,
        "metrics 监听路由 /metrics 200：{im_txt}"
    );
    assert!(
        im_txt.contains("settings_write_fence{mode="),
        "含 settings_write_fence 指标：{im_txt}"
    );
    assert!(!im_txt.contains(m1c::APIV3_KEY) && !im_txt.contains(m1c::PASSWORD));
    for line in im_txt
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('{'))
    {
        if let (Some(a), Some(b)) = (line.find('{'), line.rfind('}')) {
            let labels = &line[a..=b];
            assert!(
                !labels.contains('?') && !labels.contains("token="),
                "标签内不得拼 query/原始令牌：{labels}"
            );
        }
    }

    m1c::reset_m1_state(&p).await;
}
