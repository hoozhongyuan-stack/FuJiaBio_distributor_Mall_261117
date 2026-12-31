//! 首发投产启动修复回归：引导脚本真库 + 生产通知不假 sent / 站内消息可用。
//!
//! 纯离线测试（权限码闭集比对）默认运行；真库用例标记 `#[ignore]`，需：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_startup_ci' \
//! B2B_TEST_ADMIN_DATABASE_URL='postgres://postgres:ci_only_not_a_secret@127.0.0.1:5432/b2b_startup_ci' \
//!   cargo test -p b2b-app --test production_startup -- --include-ignored --test-threads=1
//! ```
//! 注意：bootstrap 真库用例要求目标隔离库初始 `staff_credentials` 为空（CI 专门建 `b2b_startup_ci`）。

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use b2b_modules::OutboxEvent;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const FORBIDDEN_CREDENTIAL_CODE: &str = "settings.credentials.manage";

fn repo_file(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

fn bootstrap_sh() -> PathBuf {
    repo_file("scripts/db/bootstrap_initial_admin.sh")
}

fn env_or_panic(key: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| panic!("真库测试必须设置 {key}"))
}

fn db_env_urls() -> (String, String) {
    (
        env_or_panic("B2B_TEST_DATABASE_URL"),
        env_or_panic("B2B_TEST_ADMIN_DATABASE_URL"),
    )
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "b2b-ps-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("创建测试临时目录");
        set_mode(&path, 0o700);
        Self { path }
    }

    fn write_secret_file(&self, name: &str, content: &str) -> PathBuf {
        let file = self.path.join(name);
        std::fs::write(&file, content).expect("写测试口令文件");
        set_mode(&file, 0o600);
        file
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("设置文件权限");
}

#[cfg(not(unix))]
fn set_mode(_path: &std::path::Path, _mode: u32) {}

fn run_bootstrap(database_url: &str, args: &[&str], stdin_data: Option<&str>) -> Output {
    run_bootstrap_with_env(database_url, args, stdin_data, &[])
}

fn run_bootstrap_with_env(
    database_url: &str,
    args: &[&str],
    stdin_data: Option<&str>,
    extra_env: &[(&str, &str)],
) -> Output {
    let mut cmd = Command::new("bash");
    cmd.arg(bootstrap_sh())
        .args(args)
        .env("DATABASE_URL", database_url)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().expect("启动 bootstrap 脚本");
    if let Some(data) = stdin_data {
        use std::io::Write;
        child
            .stdin
            .take()
            .expect("stdin 管道")
            .write_all(data.as_bytes())
            .expect("写入 stdin 口令");
    }
    child.wait_with_output().expect("等待 bootstrap 结束")
}

fn assert_bootstrap_ok(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "bootstrap 应成功，实际 exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "bootstrap stdout 非 JSON：{err} stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn assert_bootstrap_fail(out: &Output, context: &str) {
    assert!(
        !out.status.success(),
        "[{context}] bootstrap 应拒绝失败，却成功退出（stdout 长度 {}）",
        out.stdout.len()
    );
}

/// 严格负向断言：退出码恰为指定值（参数/前置拒绝为 1），且秘密字符串不出现在 stdout/stderr。
/// 注意：断言失败信息绝不打印原始 stdout/stderr，防止一旦泄露时测试日志二次泄密。
fn assert_exact_code_and_secret_absent(out: &Output, code: i32, secret: &str, context: &str) {
    assert_eq!(
        out.status.code(),
        Some(code),
        "[{context}] 退出码必须恰为 {code}（stdout 长度 {}，stderr 长度 {}）",
        out.stdout.len(),
        out.stderr.len()
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains(secret) && !stderr.contains(secret),
        "[{context}] 检测到秘密字符串出现在 stdout/stderr（内容已省略不回显）"
    );
    assert!(
        !stderr.contains("Traceback"),
        "[{context}] stderr 不应出现 Python Traceback"
    );
}

#[test]
fn bootstrap_python_security_unit_tests_pass() {
    let script = repo_file("scripts/db/test_bootstrap_initial_admin.py");
    assert!(
        script.is_file(),
        "缺少 Python 安全单测脚本 {}",
        script.display()
    );
    let output = Command::new("python3")
        .arg("-B")
        .arg(&script)
        .env("PYTHONWARNINGS", "error")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("启动 python3 执行 bootstrap 安全单测");
    assert!(
        output.status.success(),
        "Python bootstrap 安全单测失败：\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn sql_permission_allowlist_matches_module_codes() {
    let sql = std::fs::read_to_string(repo_file("scripts/db/bootstrap_initial_admin.sql"))
        .expect("读取 bootstrap SQL");
    let start_marker = "c_permission_codes constant text[] := ARRAY[";
    let start = sql.find(start_marker).expect("SQL 含权限码闭集标记") + start_marker.len();
    let rest = &sql[start..];
    let end = rest.find("]::text[];").expect("SQL 权限码闭集结束标记");
    let array_body = &rest[..end];
    let parsed: Vec<String> = array_body
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|token| {
            let unquoted = token.trim_matches('\'');
            assert_eq!(
                token,
                format!("'{unquoted}'"),
                "权限码闭集应仅含标准单引号字符串，实际片段：{token}"
            );
            unquoted.to_owned()
        })
        .collect();

    let expected: Vec<String> = b2b_modules::PERMISSION_CODES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(
        parsed, expected,
        "bootstrap SQL 权限码闭集必须与 identity.rs PERMISSION_CODES 完全一致"
    );
    assert!(parsed.contains(&FORBIDDEN_CREDENTIAL_CODE.to_owned()));
}

async fn http_call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    idem_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = idem_key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由调用成功");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn staff_login(router: &Router, login_name: &str, password: &str) -> (StatusCode, Value) {
    http_call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await
}

async fn seed_staff_direct(
    pool: &PgPool,
    login_name: &str,
    password: &str,
    permissions: &[&str],
) -> i64 {
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("ps-staff-{login_name}"))
        .fetch_one(pool)
        .await
        .expect("插入测试 staff user");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS{:06}", user_id))
    .fetch_one(pool)
    .await
    .expect("插入测试 staff identity");
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups (name, all_warehouses, salesperson_scope, customer_scope, permissions) \
         VALUES ($1, true, 'all', 'all', $2) RETURNING id",
    )
    .bind(format!("PS组-{login_name}"))
    .bind(
        permissions
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("插入测试权限组");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)",
    )
    .bind(identity_id)
    .bind(login_name)
    .bind(hash_password(password).expect("Rust Argon2id 摘要"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("插入测试 staff 凭据");
    identity_id
}

/// 一次性初始管理员引导：负向安全守卫 → disabled 创建 → activate 改密启用 → rotate-password 首登改密
/// → 会话失效与审计留痕 → disable 停用与最后管理员守卫 → 不可逆一次性守卫。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / B2B_TEST_ADMIN_DATABASE_URL）"]
async fn bootstrap_admin_lifecycle_and_negative_guards() {
    let (app_url, admin_url) = db_env_urls();
    let admin_pool = PgPool::connect(&admin_url).await.expect("管理连接池");
    let staff_before: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
        .fetch_one(&admin_pool)
        .await
        .expect("查询员工凭据数");
    assert_eq!(
        staff_before, 0,
        "bootstrap 用例必须在 staff_credentials 为空的全新隔离库执行"
    );

    let adapter = Arc::new(PgAdapter::connect(&app_url, 8).await.expect("应用连接"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Production,
    );
    let router = b2b_app::build_router(state);

    let tmp = TempDir::new("boot");
    let pw_init = "InitPass#2026Alpha!";
    let pw_v2 = "SecondPass#2026Bravo!";
    let pw_v3 = "ThirdPass#2026Gamma!";
    let f_init = tmp.write_secret_file("init.pw", pw_init);
    let f_v2 = tmp.write_secret_file("v2.pw", pw_v2);
    let f_init_str = f_init.to_str().unwrap().to_owned();
    let f_v2_str = f_v2.to_str().unwrap().to_owned();

    // ---- A. create 前的负向安全守卫（全部拒绝且不得产生数据或触碰一次性审计标记）----
    let out = run_bootstrap(
        &app_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password-file",
            &f_init_str,
        ],
        None,
    );
    assert_bootstrap_fail(&out, "b2b_login 角色连接串必须拒绝");

    let out = run_bootstrap(&admin_url, &["create", "--login-name", "boot_admin"], None);
    assert_bootstrap_fail(&out, "非交互无口令来源必须拒绝（不硬编码默认口令）");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("非交互环境必须显式指定口令来源"),
        "应明确提示未提供口令来源：{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let weak_file = tmp.write_secret_file("weak.pw", "lowercaseonlypassword");
    let weak_str = weak_file.to_str().unwrap().to_owned();
    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password-file",
            &weak_str,
        ],
        None,
    );
    assert_bootstrap_fail(&out, "单一字符类弱口令拒绝");

    let wide_file = tmp.write_secret_file("wide.pw", pw_init);
    set_mode(&wide_file, 0o644);
    let wide_str = wide_file.to_str().unwrap().to_owned();
    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password-file",
            &wide_str,
        ],
        None,
    );
    assert_bootstrap_fail(&out, "0644 宽权限口令文件必须拒绝");

    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password",
            pw_init,
        ],
        None,
    );
    assert_exact_code_and_secret_absent(&out, 1, pw_init, "不允许 --password 经命令行参数传口令");

    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password-file",
            &f_init_str,
            "--permissions",
            "admin.identity,admin.permission,settings.credentials.manage",
        ],
        None,
    );
    assert_bootstrap_fail(&out, "settings.credentials.manage 不得经 bootstrap 授予");

    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password-file",
            &f_init_str,
            "--permissions",
            "admin.identity,admin.permission,root.super",
        ],
        None,
    );
    assert_bootstrap_fail(&out, "闭集外权限码必须拒绝");

    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--password-file",
            &f_init_str,
            "--permissions",
            "admin.permission,order.view",
        ],
        None,
    );
    assert_bootstrap_fail(&out, "缺少 admin.identity 必须拒绝（防后台失管）");

    let left_over: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
        .fetch_one(&admin_pool)
        .await
        .unwrap();
    let ok_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'bootstrap.initial_admin'",
    )
    .fetch_one(&admin_pool)
    .await
    .unwrap();
    assert_eq!(
        (left_over, ok_audits),
        (0, 0),
        "失败尝试不得落数据或成功审计标记"
    );

    // ---- B. 初始即停用（disabled）创建 + 自动生成口令落 0600 文件 ----
    let gen_pw_file = tmp.path.join("generated.pw");
    let gen_pw_str = gen_pw_file.to_str().unwrap().to_owned();
    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin",
            "--group-name",
            "初始管理员引导组",
            "--initial-status",
            "disabled",
            "--generate-password-to",
            &gen_pw_str,
            "--change-ticket",
            "CI-BOOT-001",
            "--approved-by",
            "security-review-ci",
        ],
        None,
    );
    let summary = assert_bootstrap_ok(&out);
    assert_eq!(summary["outcome"], "created");
    assert_eq!(summary["status"], "disabled");
    assert_eq!(summary["changed"], true);
    assert_eq!(summary["password_rotated"], false);
    assert!(
        summary
            .as_object()
            .is_some_and(|obj| !obj.contains_key("password_reset_required")),
        "结果摘要不得含旧硬编码 password_reset_required 字段"
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains(pw_init));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("argon2id$"));

    let generated_pw = std::fs::read_to_string(&gen_pw_file)
        .expect("读生成口令")
        .trim()
        .to_owned();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&gen_pw_file)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "生成口令文件不得组/他人可读");
    }

    let stored_hash: String = sqlx::query_scalar(
        "SELECT password_hash FROM staff_credentials WHERE login_name = 'boot_admin'",
    )
    .fetch_one(&admin_pool)
    .await
    .expect("查询存储摘要");
    assert!(stored_hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(
        b2b_core::auth::verify_password(&generated_pw, &stored_hash),
        "脚本生成的摘要必须能通过 Rust 应用 verify_password 校验"
    );

    let group_row: (Vec<String>, bool, String, String) = sqlx::query_as(
        "SELECT pg.permissions, pg.can_view_cost, pg.salesperson_scope, pg.customer_scope \
         FROM permission_groups pg JOIN staff_credentials sc ON sc.group_id = pg.id \
         WHERE sc.login_name = 'boot_admin'",
    )
    .fetch_one(&admin_pool)
    .await
    .expect("查询引导权限组");
    for required in [
        "admin.identity",
        "admin.permission",
        "audit.view",
        "cost.view",
    ] {
        assert!(
            group_row.0.iter().any(|c| c == required),
            "初始管理组应默认包含 {required}"
        );
    }
    assert!(!group_row.0.iter().any(|c| c == FORBIDDEN_CREDENTIAL_CODE));
    assert!(group_row.1, "持有 cost.view 时 can_view_cost 应同步为 true");
    assert_eq!((group_row.2.as_str(), group_row.3.as_str()), ("all", "all"));

    // 审计不落明文口令或摘要；只记事实字段 password_rotated（create 初始设定口令，非轮换，故 false），无旧字段
    let audit_rows: Vec<Value> = sqlx::query_scalar(
        "SELECT COALESCE(before_data, '{}'::jsonb) || jsonb_build_object('after', COALESCE(after_data, '{}'::jsonb)) \
         FROM audit_logs WHERE action = 'bootstrap.initial_admin' AND result = 'ok'",
    )
    .fetch_all(&admin_pool)
    .await
    .expect("查询引导审计");
    assert_eq!(audit_rows.len(), 1);
    let audit_dump = audit_rows[0].to_string();
    assert!(audit_dump.contains("password_rotated"));
    assert!(!audit_dump.contains("password_reset_required"));
    assert!(!audit_dump.contains(&generated_pw));
    assert!(!audit_dump.contains("$argon2id$"));

    // disabled 状态用初始口令登录被拒（IDENTITY_DISABLED 403）
    let (status, body) = staff_login(&router, "boot_admin", &generated_pw).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "disabled 初始账号不得登录：{body}"
    );
    assert_eq!(body["code"], "IDENTITY_DISABLED");

    // 一次性：立即二次 create 拒绝
    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "boot_admin_again",
            "--password-file",
            &f_init_str,
        ],
        None,
    );
    assert_bootstrap_fail(&out, "已有员工凭据后二次 create 必须拒绝");

    // ---- C. activate：同口令拒绝、新口令改密后启用 ----
    let out = run_bootstrap(
        &admin_url,
        &[
            "activate",
            "--login-name",
            "boot_admin",
            "--password-file",
            &gen_pw_str,
        ],
        None,
    );
    assert_bootstrap_fail(&out, "activate 必须拒绝沿用初始口令");
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM identities WHERE id = (SELECT identity_id FROM staff_credentials WHERE login_name='boot_admin')",
        )
        .fetch_one(&admin_pool)
        .await
        .unwrap(),
        "disabled"
    );

    let out = run_bootstrap(
        &admin_url,
        &[
            "activate",
            "--login-name",
            "boot_admin",
            "--password-file",
            &f_v2_str,
        ],
        None,
    );
    let act_summary = assert_bootstrap_ok(&out);
    assert_eq!(act_summary["status"], "active");
    assert_eq!(act_summary["password_rotated"], true);
    assert!(
        act_summary
            .as_object()
            .is_some_and(|obj| !obj.contains_key("password_reset_required")),
        "activate 摘要不得含旧 password_reset_required 字段"
    );
    assert!(act_summary["auth_version"].as_i64().unwrap() >= 2);

    let (status, _) = staff_login(&router, "boot_admin", &generated_pw).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "改密后旧口令必须失效");
    let (status, body) = staff_login(&router, "boot_admin", pw_v2).await;
    assert_eq!(status, StatusCode::OK, "改密后新口令应可登录：{body}");
    let token_v2 = body["token"].as_str().expect("token").to_owned();

    // 再经 rotate-password（首登改密）换到 pw_v3（用 --password-stdin 通道）
    let out = run_bootstrap(
        &admin_url,
        &[
            "rotate-password",
            "--login-name",
            "boot_admin",
            "--password-stdin",
        ],
        Some(&format!("{pw_v3}\n")),
    );
    assert_eq!(assert_bootstrap_ok(&out)["outcome"], "password_rotated");

    // 轮换后旧 token 立即失效（401）
    let (me_status, _) = http_call(
        &router,
        Method::GET,
        "/api/v1/auth/me",
        Some(&token_v2),
        None,
        None,
    )
    .await;
    assert_eq!(
        me_status,
        StatusCode::UNAUTHORIZED,
        "rotate-password 后旧会话必须立即失效（revoke + auth_version bump）"
    );
    let (status, _) = staff_login(&router, "boot_admin", pw_v2).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = staff_login(&router, "boot_admin", pw_v3).await;
    assert_eq!(status, StatusCode::OK, "轮换后新口令登录应成功：{body}");

    // 相同口令 rotate-password 拒绝
    let out = run_bootstrap(
        &admin_url,
        &[
            "rotate-password",
            "--login-name",
            "boot_admin",
            "--password-stdin",
        ],
        Some(&format!("{pw_v3}\n")),
    );
    assert_bootstrap_fail(&out, "rotate-password 不得接受与当前相同的口令");

    // ---- D. disable：最后管理员守卫、非最后管理员停用幂等、会话立即失效 ----
    let out = run_bootstrap(&admin_url, &["disable", "--login-name", "boot_admin"], None);
    assert_bootstrap_fail(&out, "最后一个 admin.identity 持有人不得被停用");
    let (status, _) = staff_login(&router, "boot_admin", pw_v3).await;
    assert_eq!(status, StatusCode::OK, "拒绝停用后账号应仍可正常登录");

    let second_pw = "SecondAdmin#2026Delta!";
    let second_identity = seed_staff_direct(
        &admin_pool,
        "second_admin",
        second_pw,
        &["admin.identity", "order.view"],
    )
    .await;
    assert!(second_identity > 0);
    let viewer_pw = "ViewerStaff#2026Echo!";
    let viewer_identity =
        seed_staff_direct(&admin_pool, "viewer_staff", viewer_pw, &["order.view"]).await;

    // 非管理员 staff 停用：预先登录拿 token，停用后 token 立即 401、再登录 403，且 disable 幂等
    let (status, body) = staff_login(&router, "viewer_staff", viewer_pw).await;
    assert_eq!(status, StatusCode::OK);
    let viewer_token = body["token"].as_str().unwrap().to_owned();
    let out = run_bootstrap(
        &admin_url,
        &["disable", "--login-name", "viewer_staff"],
        None,
    );
    let dis = assert_bootstrap_ok(&out);
    assert_eq!(dis["outcome"], "disabled");
    assert_eq!(dis["changed"], true);
    assert_eq!(
        http_call(
            &router,
            Method::GET,
            "/api/v1/auth/me",
            Some(&viewer_token),
            None,
            None,
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED,
        "停用后旧会话 token 必须立即失效"
    );
    let (login_status, login_body) = staff_login(&router, "viewer_staff", viewer_pw).await;
    assert_eq!(login_status, StatusCode::FORBIDDEN);
    assert_eq!(login_body["code"], "IDENTITY_DISABLED");

    let out = run_bootstrap(
        &admin_url,
        &["disable", "--login-name", "viewer_staff"],
        None,
    );
    let dis_again = assert_bootstrap_ok(&out);
    assert_eq!(dis_again["outcome"], "already_disabled");
    assert_eq!(dis_again["changed"], false);

    let (audits_cnt, outbox_cnt): (i64, i64) = (
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE action = 'identity.disable' AND object_id = $1 AND result = 'ok'",
        )
        .bind(viewer_identity)
        .fetch_one(&admin_pool)
        .await
        .unwrap(),
        sqlx::query_scalar(
            "SELECT count(*) FROM outbox_events WHERE event_type = 'identity.disabled' AND aggregate_id = $1",
        )
        .bind(viewer_identity)
        .fetch_one(&admin_pool)
        .await
        .unwrap(),
    );
    assert_eq!(
        (audits_cnt, outbox_cnt),
        (1, 1),
        "重复停用幂等不得重复写审计/outbox"
    );

    // 有第二个启用中的 admin.identity 持有人后，boot_admin 可被停用
    let out = run_bootstrap(&admin_url, &["disable", "--login-name", "boot_admin"], None);
    assert_eq!(assert_bootstrap_ok(&out)["outcome"], "disabled");

    // ---- E. 不可逆一次性：即使 staff_credentials 被清空，审计标记仍阻止再次 create ----
    sqlx::query("DELETE FROM staff_credentials")
        .execute(&admin_pool)
        .await
        .expect("清空测试库员工凭据");
    let out = run_bootstrap(
        &admin_url,
        &[
            "create",
            "--login-name",
            "after_purge_admin",
            "--group-name",
            "二次引导组",
            "--password-file",
            &f_init_str,
        ],
        None,
    );
    assert_bootstrap_fail(&out, "审计成功标记存在时即使凭据表清空也不得重复 create");
}

/// 生产装配通知：即使 `notification_settings.gateway_mode` 保持默认 `success` 且客户已订阅，
/// `NotificationWorkflow` 仍走 `DisabledSubscribeGateway`，订阅绝不假 `sent`；
/// 站内消息照常写入可读；显式 `gateway_mode=disabled` 同样不假 `sent` 且站内可用；非生产 `local` 网关对照仍为 `sent`。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn production_notification_never_fakes_sent_and_inapp_works() {
    static NOTIFY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = NOTIFY_LOCK.lock().await;

    let (app_url, admin_url) = db_env_urls();
    // 连接串使用 b2b_login（app_url），确保生产应用运行角色可正常写入站内消息/尝试记录
    let pool = PgPool::connect(&app_url).await.expect("应用角色连接池");
    let admin_pool = PgPool::connect(&admin_url).await.expect("管理连接池");

    let (orig_inapp, orig_sub, orig_mode): (bool, bool, String) =
        sqlx::query_as("SELECT inapp_enabled, subscribe_enabled, gateway_mode FROM notification_settings WHERE id = 1")
            .fetch_one(&admin_pool)
            .await
            .expect("读取原通知设置");

    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    // 种客户 + mini 会话（客户订阅 preference subscribed=true）
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("PS-LVL-{suffix}"))
    .fetch_one(&admin_pool)
    .await
    .expect("种等级");
    let customer_token = format!("ps-cust-token-{suffix}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("ps-cust-openid-{suffix}"))
        .fetch_one(&admin_pool)
        .await
        .expect("种客户 user");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PSKH{:06}", user_id))
    .fetch_one(&admin_pool)
    .await
    .expect("种客户 identity");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status, group_name, cod_enabled, online_pay_enabled, approved_at) \
         VALUES ($1, $2, $3, '联系人', $4, 'approved', $5, true, false, now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("PS客户{suffix}"))
    .bind(format!("139{:08}", suffix % 100_000_000))
    .bind(format!("PS组{suffix}"))
    .fetch_one(&admin_pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id, auth_version, expires_at) \
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&customer_token))
    .bind(identity_id)
    .execute(&admin_pool)
    .await
    .expect("种客户会话");
    sqlx::query(
        "INSERT INTO customer_subscription_preferences (customer_id, node, subscribed, authorized_at) \
         VALUES ($1, 'coupon_arrived', true, now())",
    )
    .bind(customer_id)
    .execute(&admin_pool)
    .await
    .expect("种客户订阅意向（已订阅）");

    // 种具 notification.manage 权限的员工，用 HTTP 登录后测后台人工重发
    let admin_pw = "NotifyAdmin#2026Pass!";
    seed_staff_direct(
        &admin_pool,
        "ps_notify_admin",
        admin_pw,
        &["notification.manage"],
    )
    .await;

    let prod_adapter = Arc::new(PgAdapter::connect(&app_url, 8).await.expect("生产适配器"));
    let prod_state = b2b_app::AppState::new(
        Some(prod_adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Production,
    );
    assert_eq!(
        prod_state.notification_workflow().subscribe_gateway_label(),
        "disabled"
    );
    let prod_router = b2b_app::build_router(prod_state.clone());
    let (st, login_body) = staff_login(&prod_router, "ps_notify_admin", admin_pw).await;
    assert_eq!(st, StatusCode::OK, "通知管理员登录失败：{login_body}");
    let staff_token = login_body["token"].as_str().unwrap().to_owned();

    // 直接调用与经 outbox dispatcher 双路径验证
    for (idx, gateway_mode) in ["success", "failure", "disabled"].iter().enumerate() {
        sqlx::query(
            "UPDATE notification_settings SET inapp_enabled = true, subscribe_enabled = true, gateway_mode = $1, updated_at = now() WHERE id = 1",
        )
        .bind(*gateway_mode)
        .execute(&admin_pool)
        .await
        .expect("更新通知设置");

        let instance_id = 880_000 + idx as i64;
        let dedupe_key = format!("coupon:{instance_id}:arrived:customer:{customer_id}");
        // 1) 直接走生产 NotificationWorkflow
        let ev = OutboxEvent {
            id: b2b_core::OutboxEventId::new(1),
            event_type: "coupon.arrived".to_owned(),
            aggregate_type: "coupon_instance".to_owned(),
            aggregate_id: instance_id,
            payload: json!({
                "customer_id": customer_id,
                "coupon_id": 770,
                "coupon_instance_id": instance_id,
                "name": "首发生产券"
            }),
            attempts: 1,
        };
        prod_state
            .notification_workflow()
            .handle(&ev)
            .await
            .expect("通知消费成功");

        // 2) 第二条经真实 outbox_worker + worker::dispatcher（worker 启动路径）再投递一条
        let instance_id_outbox = instance_id + 10_000;
        sqlx::query(
            "INSERT INTO outbox_events (event_type, aggregate_type, aggregate_id, payload, dedupe_key) \
             VALUES ('coupon.arrived', 'coupon_instance', $1, $2, $3)",
        )
        .bind(instance_id_outbox)
        .bind(json!({
            "customer_id": customer_id,
            "coupon_id": 771,
            "coupon_instance_id": instance_id_outbox,
            "name": "outbox验证券"
        }))
        .bind(format!("ps-outbox-coupon-{instance_id_outbox}"))
        .execute(&admin_pool)
        .await
        .expect("插入 outbox 事件");
        let worker = prod_state.outbox_worker(Arc::new(b2b_app::worker::dispatcher(&prod_state)));
        for _ in 0..5 {
            let n = worker.run_once().await.expect("outbox run_once");
            if n == 0 {
                break;
            }
        }

        // 校验订阅尝试：所有尝试都必须是 untouched/gateway_disabled（不得有 sent、不得有 failed）
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT a.status, a.reason, a.gateway FROM notification_send_attempts a \
             WHERE a.customer_id = $1 AND (a.dedupe_key = $2 OR a.dedupe_key = $3)",
        )
        .bind(customer_id)
        .bind(format!("{dedupe_key}:subscribe"))
        .bind(format!(
            "coupon:{instance_id_outbox}:arrived:customer:{customer_id}:subscribe"
        ))
        .fetch_all(&pool)
        .await
        .expect("查询发送尝试记录");
        assert_eq!(rows.len(), 2, "两条路径应各落 1 条发送尝试");
        for (status, reason, gateway) in &rows {
            assert_eq!(
                status, "untouched",
                "生产不得假 sent（gateway_mode={gateway_mode}）"
            );
            assert_eq!(reason, "gateway_disabled", "原因必须为 gateway_disabled");
            assert_ne!(gateway, "local", "生产禁用网关不得谎标 local");
        }
        let untouched_reasons: Vec<String> = sqlx::query_scalar(
            "SELECT reason FROM notification_untouched WHERE customer_id = $1 AND node = 'coupon_arrived'",
        )
        .bind(customer_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(!untouched_reasons.is_empty(), "未触达留痕表必须同步落行");
        assert!(
            untouched_reasons.iter().all(|r| r == "gateway_disabled"),
            "未触达留痕原因必须为 gateway_disabled（按客户/节点/订单去重）：{untouched_reasons:?}"
        );

        // 站内消息照常可读（customer API）
        let (msg_status, msg_body) = http_call(
            &prod_router,
            Method::GET,
            "/api/v1/customers/me/notifications",
            Some(&customer_token),
            None,
            None,
        )
        .await;
        assert_eq!(msg_status, StatusCode::OK, "站内消息查询应可用：{msg_body}");
        let inapp_db_cnt: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notifications WHERE customer_id = $1 AND node = 'coupon_arrived' AND channel = 'inapp' AND read_at IS NULL",
        )
        .bind(customer_id)
        .fetch_one(&pool)
        .await
        .expect("查询站内通知表");
        assert!(inapp_db_cnt >= 2, "站内通知必须真实落库");

        // 人工重发（HTTP /admin/notifications/{id}/resend）也不得假 sent
        let notification_id: i64 = sqlx::query_scalar(
            "SELECT id FROM notifications WHERE customer_id = $1 AND node = 'coupon_arrived' ORDER BY id DESC LIMIT 1",
        )
        .bind(customer_id)
        .fetch_one(&pool)
        .await
        .expect("取一条通知 id");
        let (rs_status, rs_body) = http_call(
            &prod_router,
            Method::POST,
            &format!("/api/v1/admin/notifications/{notification_id}/resend"),
            Some(&staff_token),
            Some(&format!("resend-ps-{suffix}-{idx}")),
            Some(json!({})),
        )
        .await;
        assert_eq!(rs_status, StatusCode::OK, "人工重发接口应成功：{rs_body}");
        let data = rs_body.get("data").unwrap_or(&rs_body);
        assert_eq!(
            data["status"], "untouched",
            "生产人工重发也不得假 sent：{rs_body}"
        );
        assert_eq!(data["reason"], "gateway_disabled");
        let max_gw: String = sqlx::query_scalar(
            "SELECT gateway FROM notification_send_attempts ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            max_gw, "disabled",
            "发送尝试网关标识应记为 disabled 而非 local"
        );
    }

    // 对照组：开发环境 state 使用 LocalSubscribeGateway，gateway_mode=success + 已订阅 → sent（确认修复不改变非生产行为）
    sqlx::query("UPDATE notification_settings SET gateway_mode = 'success' WHERE id = 1")
        .execute(&admin_pool)
        .await
        .unwrap();
    let dev_adapter = Arc::new(PgAdapter::connect(&app_url, 4).await.expect("开发适配器"));
    let dev_state = b2b_app::AppState::new(
        Some(dev_adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    assert_eq!(
        dev_state.notification_workflow().subscribe_gateway_label(),
        "local"
    );
    let dev_instance = 990_001_i64;
    let dev_ev = OutboxEvent {
        id: b2b_core::OutboxEventId::new(2),
        event_type: "coupon.arrived".to_owned(),
        aggregate_type: "coupon_instance".to_owned(),
        aggregate_id: dev_instance,
        payload: json!({
            "customer_id": customer_id,
            "coupon_id": 772,
            "coupon_instance_id": dev_instance,
            "name": "开发对照券"
        }),
        attempts: 1,
    };
    dev_state
        .notification_workflow()
        .handle(&dev_ev)
        .await
        .expect("开发环境投递");
    let dev_status: String =
        sqlx::query_scalar("SELECT status FROM notification_send_attempts WHERE dedupe_key = $1")
            .bind(format!(
                "coupon:{dev_instance}:arrived:customer:{customer_id}:subscribe"
            ))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        dev_status, "sent",
        "非生产 LocalSubscribeGateway + success 仍应 sent"
    );

    // 恢复全店通知开关单例
    sqlx::query(
        "UPDATE notification_settings SET inapp_enabled = $1, subscribe_enabled = $2, gateway_mode = $3 WHERE id = 1",
    )
    .bind(orig_inapp)
    .bind(orig_sub)
    .bind(orig_mode)
    .execute(&admin_pool)
    .await
    .expect("恢复原通知设置");

    // 清理种子会话与凭据（避免残留在共享 DB）
    sqlx::query("DELETE FROM sessions WHERE user_id = $1 OR active_identity_id IN (SELECT identity_id FROM staff_credentials WHERE login_name = 'ps_notify_admin')")
        .bind(user_id)
        .execute(&admin_pool)
        .await
        .expect("清理测试会话");
}

fn replace_db_name_in_url(url: &str, new_db: &str) -> String {
    let (base, tail) = url.rsplit_once('/').expect("postgres URL 应含数据库名路径");
    let query_suffix = tail.find('?').map_or("", |i| &tail[i..]);
    format!("{base}/{new_db}{query_suffix}")
}

fn append_url_query(url: &str, kv: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{kv}")
}

/// 安全评审返工（B-01/B-02/B-03/N-01/N-02）在独立第二库 `b2b_startup_extra_ci` 上的真库端到端验证。
/// 与 `b2b_startup_ci` 完全隔离，不受测试执行顺序影响；只在 `#[ignore]` 显式开启时运行。
#[tokio::test]
#[ignore = "需要独立第二真库 b2b_startup_extra_ci（由 CI 步骤建库并迁移）"]
async fn bootstrap_cli_security_rework_real_db() {
    let (app_url, admin_url) = db_env_urls();
    let extra_admin_url = replace_db_name_in_url(&admin_url, "b2b_startup_extra_ci");
    let extra_app_url = replace_db_name_in_url(&app_url, "b2b_startup_extra_ci");

    let admin_pool = PgPool::connect(&extra_admin_url)
        .await
        .expect("连接 b2b_startup_extra_ci 管理池");
    let staff_before: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
        .fetch_one(&admin_pool)
        .await
        .expect("查询 staff_credentials 初始计数");
    assert_eq!(staff_before, 0, "b2b_startup_extra_ci 必须为全新空凭据库");

    let adapter = Arc::new(
        PgAdapter::connect(&extra_app_url, 8)
            .await
            .expect("连接 b2b_startup_extra_ci 应用池"),
    );
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Production,
    );
    let router = b2b_app::build_router(state);

    let tmp = TempDir::new("boot-rework");
    let probe_secret = "ProbeSecretPlain#NeverEcho1";
    let f_pw2 = tmp.write_secret_file("pw2.pw", "ReworkPass#2026Bravo!");
    let f_pw2_str = f_pw2.to_str().unwrap().to_owned();
    let f_pw3_pw = "ReworkPass#2026Gamma!";

    // ---- 1) B-01 参数泄露向量：在真库环境同样恰退出 1、秘密不出现在 stdout/stderr、库零写入 ----
    for args in [
        vec![
            "create",
            "--login-name",
            "rework_admin",
            &format!("--password={probe_secret}"),
        ],
        vec![
            "create",
            "--login-name",
            "rework_admin",
            "--passwd",
            probe_secret,
        ],
        vec!["create", "--login-name", "rework_admin", probe_secret],
        vec!["create", probe_secret],
    ] {
        let out = run_bootstrap(&extra_admin_url, &args, None);
        assert_exact_code_and_secret_absent(&out, 1, probe_secret, "B-01 参数负向向量真库环境");
    }

    // ---- 2) B-03 query password / query user 角色预检：真库零写入、psql 未执行到主事务 ----
    let q_pw_secret = "QueryPasswordProbe987654";
    let bad_q_url = append_url_query(&extra_admin_url, &format!("password={q_pw_secret}"));
    let out = run_bootstrap(
        &bad_q_url,
        &[
            "create",
            "--login-name",
            "rework_admin",
            "--password-file",
            &f_pw2_str,
        ],
        None,
    );
    assert_exact_code_and_secret_absent(&out, 1, q_pw_secret, "?password= 必须退出码 1");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("PGPASSWORD")
            && String::from_utf8_lossy(&out.stderr).contains("PGPASSFILE"),
        "query password 拒绝提示应建议 userinfo/PGPASSWORD/PGPASSFILE"
    );

    let bad_q_user_url = append_url_query(&extra_admin_url, "user=b2b%5Flogin");
    let out = run_bootstrap(
        &bad_q_user_url,
        &[
            "create",
            "--login-name",
            "rework_admin",
            "--password-file",
            &f_pw2_str,
        ],
        None,
    );
    assert_exact_code_and_secret_absent(
        &out,
        1,
        "b2b%5Flogin",
        "query 编码 user=b2b_login 预检拒绝",
    );

    // ---- 3) B-02 带密 DATABASE_URL 下 --help 退出 0 且不泄露口令、不含 %(default)s ----
    let help_db_secret = "HelpUrlSecretPw987654";
    let help_url =
        format!("postgres://postgres:{help_db_secret}@127.0.0.1:5432/b2b_startup_extra_ci");
    let out = run_bootstrap(&help_url, &["--help"], None);
    assert_eq!(
        out.status.code(),
        Some(0),
        "--help 在带密 DATABASE_URL 下应退出 0"
    );
    assert_exact_code_and_secret_absent(
        &out,
        0,
        help_db_secret,
        "--help 不得泄露 DATABASE_URL 口令",
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("%(default)s"));

    // 负向前置测试之后库仍完全未写入
    let after_neg: (i64, i64) = (
        sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
            .fetch_one(&admin_pool)
            .await
            .unwrap(),
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE action = 'bootstrap.initial_admin'",
        )
        .fetch_one(&admin_pool)
        .await
        .unwrap(),
    );
    assert_eq!(after_neg, (0, 0), "所有负向测试不得写入凭据或引导审计");

    // ---- 4) N-02 默认 disabled + B-02 位置参数 create 不被 ACTION=disable 覆盖 + N-01 下划线码 CSV ----
    let url_with_query = append_url_query(
        &extra_admin_url,
        "sslmode=disable&application_name=b2b_sec_rework",
    );
    let gen_pw_file = tmp.path.join("rework_generated.pw");
    let gen_pw_str = gen_pw_file.to_str().unwrap().to_owned();
    let csv_underscore = "admin.identity,admin.permission,order.view,delivery_fee.settle,after_sale.view,after_sale.manage,after_sale.receive";

    let out = run_bootstrap_with_env(
        &url_with_query,
        &[
            "create",
            "--login-name",
            "rework_admin",
            "--group-name",
            "返工验证管理组",
            "--permissions",
            csv_underscore,
            "--generate-password-to",
            &gen_pw_str,
            "--change-ticket",
            "CI-REWORK-B-001",
            "--approved-by",
            "security-review-b01",
        ],
        None,
        &[("ACTION", "disable")],
    );
    let summary = assert_bootstrap_ok(&out);
    assert_eq!(
        summary["outcome"], "created",
        "ACTION=disable 不得覆盖位置参数 create"
    );
    assert_eq!(summary["action"], "create");
    assert_eq!(
        summary["status"], "disabled",
        "N-02 create 默认 initial_status 必须为 disabled"
    );
    assert_eq!(summary["password_rotated"], false);
    assert!(
        summary
            .as_object()
            .is_some_and(|obj| !obj.contains_key("password_reset_required")),
        "create 摘要不得含旧 password_reset_required"
    );

    let generated_pw = std::fs::read_to_string(&gen_pw_file)
        .expect("读取生成的 0600 初始口令文件")
        .trim()
        .to_owned();

    let stored_perms: Vec<String> = sqlx::query_scalar(
        "SELECT pg.permissions FROM permission_groups pg JOIN staff_credentials sc ON sc.group_id = pg.id WHERE sc.login_name = 'rework_admin'",
    )
    .fetch_one(&admin_pool)
    .await
    .expect("查询显式 CSV 授权码");
    let mut expected_perms: Vec<String> = csv_underscore.split(',').map(str::to_owned).collect();
    expected_perms.sort();
    let mut actual_sorted = stored_perms.clone();
    actual_sorted.sort();
    assert_eq!(
        actual_sorted, expected_perms,
        "N-01 显式 CSV（含 4 个带下划线合法码）必须逐码准确写入权限组"
    );

    let init_audit_flags: (Option<bool>, bool) = sqlx::query_as(
        "SELECT (after_data->>'password_rotated')::boolean, (after_data ? 'password_reset_required') \
         FROM audit_logs WHERE action = 'bootstrap.initial_admin' AND result = 'ok'",
    )
    .fetch_one(&admin_pool)
    .await
    .expect("查询 create 审计事实字段");
    assert_eq!(init_audit_flags, (Some(false), false));

    let (st, body) = staff_login(&router, "rework_admin", &generated_pw).await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "默认 disabled 初始账号不得直接登录：{body}"
    );

    // ---- 5) activate：显式 --action 覆盖环境 ACTION，改密后启用，审计 password_rotated=true ----
    let out = run_bootstrap_with_env(
        &extra_admin_url,
        &[
            "--action",
            "activate",
            "--login-name",
            "rework_admin",
            "--password-file",
            &f_pw2_str,
        ],
        None,
        &[("ACTION", "disable")],
    );
    let act = assert_bootstrap_ok(&out);
    assert_eq!(
        act["action"], "activate",
        "显式 --action activate 必须优先于 ACTION=disable"
    );
    assert_eq!(act["status"], "active");
    assert_eq!(act["password_rotated"], true);
    assert!(
        act.as_object()
            .is_some_and(|obj| !obj.contains_key("password_reset_required")),
        "activate 摘要不得含旧 password_reset_required"
    );
    let enable_audit_flags: (Option<bool>, bool) = sqlx::query_as(
        "SELECT (after_data->>'password_rotated')::boolean, (after_data ? 'password_reset_required') \
         FROM audit_logs WHERE action = 'identity.enable' AND object_id = (SELECT identity_id FROM staff_credentials WHERE login_name = 'rework_admin')",
    )
    .fetch_one(&admin_pool)
    .await
    .expect("查询 activate 审计");
    assert_eq!(enable_audit_flags, (Some(true), false));

    let (st, _) = staff_login(&router, "rework_admin", &generated_pw).await;
    assert_eq!(
        st,
        StatusCode::UNAUTHORIZED,
        "activate 换口令后初始口令必须失效"
    );
    let (st, body) = staff_login(&router, "rework_admin", "ReworkPass#2026Bravo!").await;
    assert_eq!(st, StatusCode::OK, "activate 后新口令应可登录：{body}");

    // ---- 6) rotate-password：审计 before/after 均无 password_reset_required，只有事实 password_rotated ----
    let out = run_bootstrap(
        &extra_admin_url,
        &[
            "rotate-password",
            "--login-name",
            "rework_admin",
            "--password-stdin",
        ],
        Some(&format!("{f_pw3_pw}\n")),
    );
    let rot = assert_bootstrap_ok(&out);
    assert_eq!(rot["outcome"], "password_rotated");
    assert_eq!(rot["password_rotated"], true);
    assert!(
        rot.as_object()
            .is_some_and(|obj| !obj.contains_key("password_reset_required")),
        "rotate-password 摘要不得含旧 password_reset_required"
    );
    let rot_audit_flags: (bool, bool, Option<bool>) = sqlx::query_as(
        "SELECT (before_data ? 'password_reset_required'), (after_data ? 'password_reset_required'), \
         (after_data->>'password_rotated')::boolean \
         FROM audit_logs WHERE action = 'auth.password_reset' \
           AND object_id = (SELECT identity_id FROM staff_credentials WHERE login_name = 'rework_admin') \
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&admin_pool)
    .await
    .expect("查询 rotate-password 审计字段");
    assert_eq!(
        rot_audit_flags,
        (false, false, Some(true)),
        "auth.password_reset 审计只记 password_rotated 事实，不残留 password_reset_required"
    );

    // ---- 7) 最后管理员 disable 守卫：退出码恰为 1（非 2），身份仍 active 可登录 ----
    let out = run_bootstrap(
        &extra_admin_url,
        &["disable", "--login-name", "rework_admin"],
        None,
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "LAST_ADMIN 守卫拒绝是事务回滚前置/业务拒绝，退出码必须恰为 1"
    );
    let (st, _) = staff_login(&router, "rework_admin", f_pw3_pw).await;
    assert_eq!(st, StatusCode::OK, "守卫拒绝后账号口令/状态不受影响");

    // 清理本测试业务凭据以便重复执行时不留孤儿（一次性审计标记只影响本独立库）
    sqlx::query("DELETE FROM staff_credentials WHERE login_name = 'rework_admin'")
        .execute(&admin_pool)
        .await
        .expect("清理独立测试库凭据");
}
