//! 架构约束测试（B3）。
//!
//! 依赖方向只能向内：`core ← modules ← workflows ← app`，`adapters` 只被 `app` 装配。
//! 这里用「读 Cargo.toml + 扫描源码」的硬断言替代口头约定，改坏了 CI 直接失败。

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("定位仓库根目录")
}

/// 收集某个 crate 的全部 `.rs` 源码。
fn rust_sources(root: &Path, crate_dir: &str) -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = fs::read_to_string(&path).expect("读取源码");
                out.push((path, text));
            }
        }
    }

    let mut out = Vec::new();
    walk(&root.join(crate_dir), &mut out);
    assert!(!out.is_empty(), "{crate_dir} 下应有 Rust 源码");
    out
}

#[test]
fn modules_and_workflows_never_depend_on_sqlx_or_adapters() {
    let root = workspace_root();

    for crate_dir in ["crates/modules", "crates/workflows"] {
        let manifest =
            fs::read_to_string(root.join(crate_dir).join("Cargo.toml")).expect("读取 Cargo.toml");

        for forbidden in ["sqlx", "b2b-adapters"] {
            let declared = manifest.lines().any(|line| {
                let line = line.trim();
                !line.starts_with('#') && line.split(['=', '.', ' ']).next() == Some(forbidden)
            });
            assert!(
                !declared,
                "{crate_dir} 不得依赖 {forbidden}：数据库访问只能出现在 adapters 层"
            );
        }

        for (path, source) in rust_sources(&root, crate_dir) {
            // 本测试自身要写下被禁止的字面量，跳过自己。
            if path.ends_with("tests/architecture.rs") {
                continue;
            }
            for forbidden in ["use sqlx", "sqlx::", "b2b_adapters"] {
                assert!(
                    !source.contains(forbidden),
                    "{} 出现 {forbidden}：违反分层依赖方向",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn facades_do_not_start_transactions() {
    // 事务边界只能在用例层：门面源码里不得出现事务开启调用。
    let root = workspace_root();

    for (path, source) in rust_sources(&root, "crates/modules") {
        for forbidden in [
            "begin()",
            "begin_funds()",
            ".begin(",
            "commit(",
            "rollback(",
        ] {
            assert!(
                !source.contains(forbidden),
                "{} 出现 {forbidden}：门面不得自己开启/提交事务",
                path.display()
            );
        }
    }
}

#[test]
fn app_and_workflows_never_touch_stock_tables() {
    // R1：HTTP 层与用例层不得出现库存表名，改库存只能经 InventoryFacade。
    // 只扫 src：测试与架构断言本身需要写出表名来守住这条规则。
    const STOCK_TABLES: [&str; 3] = ["stock_balances", "stock_movements", "reservations"];
    let root = workspace_root();

    for crate_src in ["crates/app/src", "crates/workflows/src"] {
        for (path, source) in rust_sources(&root, crate_src) {
            for table in STOCK_TABLES {
                assert!(
                    !source.contains(table),
                    "{} 出现库存表名 {table}：改库存只能经 InventoryFacade（AGENTS.md R1）",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn login_runs_dummy_hash_for_unknown_accounts() {
    // 安全复核 M2：登录名不存在时也要跑一次 Argon2，避免用耗时差枚举账号。
    let root = workspace_root();
    let source =
        fs::read_to_string(root.join("crates/workflows/src/login.rs")).expect("读取登录用例源码");
    assert!(
        source.contains("dummy_verify(&request.password)"),
        "未知账号分支必须调用 dummy_verify，保持与真实校验相同的哈希成本（M2）"
    );
}

#[test]
fn access_target_has_no_implicit_default() {
    // 安全复核 M1：数据范围不得靠 `Default` 静默跳过校验。
    // 全仓源码里不允许出现 `AccessTarget::default`，调用方必须显式选择
    // `administrative()` 或具体维度（for_customer_owner / for_warehouse / with_months ...）。
    let root = workspace_root();
    for crate_src in [
        "crates/app/src",
        "crates/workflows/src",
        "crates/modules/src",
    ] {
        for (path, source) in rust_sources(&root, crate_src) {
            assert!(
                !source.contains("AccessTarget::default"),
                "{} 使用了 AccessTarget::default：数据范围必须显式声明（安全复核 M1）",
                path.display()
            );
        }
    }
}

#[test]
fn modules_never_issue_sql_against_stock_tables() {
    // 模块层持有写主权，但写库存也只能经 repository 端口，不得出现针对库存表的 SQL。
    // 只认 SQL 里的表引用（FROM / JOIN / INTO / UPDATE），不误判 Rust 标识符
    // （`InventoryFacade` 的字段名就叫 reservations）。
    const STOCK_TABLES: [&str; 3] = ["stock_balances", "stock_movements", "reservations"];
    const SQL_VERBS: [&str; 4] = ["from ", "join ", "into ", "update "];

    let root = workspace_root();
    for (path, source) in rust_sources(&root, "crates/modules/src") {
        let lowered = source.to_lowercase();
        for table in STOCK_TABLES {
            for verb in SQL_VERBS {
                let needle = format!("{verb}{table}");
                assert!(
                    !lowered.contains(&needle),
                    "{} 出现针对 {table} 的 SQL（{needle}）：库存写入只能经 repository 端口，\
                     不得在模块层拼 SQL（AGENTS.md R1/R2）",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn business_routes_never_use_administrative_access_target() {
    // 安全复核：`require_permission` 的目标由调用方显式给出，`administrative()` 只允许
    // 出现在身份停用 / 权限组维护所在的 `routes/admin.rs`。业务路由（客户、定价、目录、
    // 库存、业务员、平台）必须声明具体范围，避免 M2 订单列表重演「默认全放行」。
    let root = workspace_root();
    for (path, source) in rust_sources(&root, "crates/app/src") {
        if path.ends_with("routes/admin.rs") {
            continue;
        }
        assert!(
            !source.contains("AccessTarget::administrative()"),
            "{} 使用了 AccessTarget::administrative()：业务入口必须显式声明数据范围\
             （customer_target / salesperson_target / AccessTarget::scoped_rows）",
            path.display()
        );
    }
}

#[test]
fn scoped_reports_actually_filter_rows_by_data_scope() {
    // 阻断项「库存报表 / 客户统计的范围没落地」：光传 AccessTarget 不够，必须在用例里过滤行。
    let root = workspace_root();

    let stock = fs::read_to_string(root.join("crates/workflows/src/inventory_report.rs"))
        .expect("读取库存报表用例源码");
    assert!(
        stock.contains("visible_warehouses") && stock.contains("warehouse_ids"),
        "库存报表必须按 DataScope.warehouse_ids 过滤余额与流水，空集合 fail-closed"
    );

    let routes = fs::read_to_string(root.join("crates/app/src/routes/admin_m1.rs"))
        .expect("读取 M1 路由源码");
    assert!(
        routes.contains("customer_owner_filter")
            && routes.contains("stock(&query.sku_code, &view.group.data)"),
        "客户统计与库存报表必须把数据范围传进用例，不能只判授权项"
    );
}

#[test]
fn funds_use_cases_never_open_plain_transactions() {
    // 安全复核 L10 / AGENTS.md R5：资金用例只能拿 `FundsTx` 走 `begin_funds()`。
    // 一旦这里出现普通 `begin()`，`SET LOCAL synchronous_commit=on` 就可能是 off，
    // 资金写入没有持久性保证。
    let root = workspace_root();
    let path = root.join("crates/workflows/src/funds.rs");
    let source = fs::read_to_string(&path).expect("读取资金用例源码");

    assert!(
        source.contains("begin_funds()"),
        "资金用例必须用 begin_funds() 开启事务"
    );
    for forbidden in ["begin()", ".begin("] {
        assert!(
            !source.contains(forbidden),
            "{} 出现 {forbidden}：资金用例不得开启普通事务（AGENTS.md R5 / L10）",
            path.display()
        );
    }
    // 资金写入只能经「只接受 FundsTx」的门面方法。
    for required in [
        "mark_succeeded_in_funds",
        "mark_paid",
        "consume_in_funds",
        "confirm_collection_in_funds",
        // M4-07：供应商付款 / 收回退款确认同样只能经资金事务写（评审 P1-1）。
        "mark_supplier_payment_confirmed_in_funds",
        "insert_ledger_entry_in_funds",
        // M4-09 G4：结算付款同样只能经资金事务写（M4-07 评审 P1-1 同类）。
        "mark_commission_paid_in_funds",
        "mark_delivery_fee_paid_in_funds",
        // M4-09 G2/G3：结算付款记录与台账追加同样只能经资金事务写。
        "insert_settlement_payment_in_funds",
        "append_in_funds",
    ] {
        assert!(
            source.contains(required),
            "{} 必须经 {required} 写资金：普通事务句柄在类型上就写不了钱",
            path.display()
        );
    }

    // 支付发起/查单用例不得自己开资金事务：入账一律下沉到 funds 用例。
    let payment =
        fs::read_to_string(root.join("crates/workflows/src/payment.rs")).expect("读取支付用例源码");
    assert!(
        !payment.contains("uow.begin_funds"),
        "payment.rs 不得自己开资金事务：入账统一走 funds 用例（L10）"
    );
}

#[test]
fn funds_tx_can_only_be_minted_by_the_adapter() {
    // `FundsTx::from_handle` 是唯一构造入口：只允许适配器的 `begin_funds` 调用。
    // 否则任意普通事务都能被包装成资金事务，类型约束就形同虚设。
    let root = workspace_root();

    for crate_src in [
        "crates/workflows/src",
        "crates/modules/src",
        "crates/app/src",
    ] {
        for (path, source) in rust_sources(&root, crate_src) {
            assert!(
                !source.contains("FundsTx::from_handle"),
                "{} 自行构造资金事务：只能经 UnitOfWork::begin_funds() 拿到（AGENTS.md R5）",
                path.display()
            );
        }
    }

    // 适配器层同样要扫：`from_handle` 只允许出现在 `pg.rs` 的 `begin_funds` 里，
    // 否则别的适配器（或测试辅助）就能再开一个铸造点（复核要求扩大扫描范围）。
    let mut found_in_adapter = false;
    for (path, source) in rust_sources(&root, "crates/adapters/src") {
        if source.contains("FundsTx::from_handle") {
            assert!(
                path.ends_with("adapters/src/pg.rs"),
                "{} 自行构造资金事务：适配器里只允许 pg.rs 的 begin_funds（AGENTS.md R5）",
                path.display()
            );
            found_in_adapter = true;
        }
    }
    assert!(
        found_in_adapter,
        "适配器的 begin_funds 必须是 FundsTx 的唯一来源"
    );
}

#[test]
fn plain_transaction_supplier_payment_confirm_is_removed() {
    // 评审 P2-6：非资金版 `mark_supplier_payment_confirmed` 已删除，trait / 门面 / 适配器三层都不得再出现，
    // 否则未来误用仍可把资金写入放回普通事务。只认「名字后紧跟 `(` 或 `<`」的写法，
    // `mark_supplier_payment_confirmed_in_funds` 不受影响。
    let root = workspace_root();

    for crate_src in [
        "crates/modules/src",
        "crates/adapters/src",
        "crates/workflows/src",
        "crates/app/src",
    ] {
        for (path, source) in rust_sources(&root, crate_src) {
            for needle in [
                "mark_supplier_payment_confirmed(",
                "mark_supplier_payment_confirmed<",
            ] {
                assert!(
                    !source.contains(needle),
                    "{} 出现 {needle}：供应商付款确认只能走资金事务（AGENTS.md R5 / L10）",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn plain_transaction_settlement_payment_is_removed() {
    // M4-09 G4：非资金版 `mark_commission_paid` / `mark_delivery_fee_paid` 已删除，
    // trait / 门面 / 适配器 / 用例四层都不得再出现，否则结算付款仍可跑在普通事务里。
    // 只认「名字后紧跟 `(` 或 `<`」的写法，`*_in_funds` 不受影响。
    let root = workspace_root();

    for crate_src in [
        "crates/modules/src",
        "crates/adapters/src",
        "crates/workflows/src",
        "crates/app/src",
    ] {
        for (path, source) in rust_sources(&root, crate_src) {
            for needle in [
                "mark_commission_paid(",
                "mark_commission_paid<",
                "mark_delivery_fee_paid(",
                "mark_delivery_fee_paid<",
            ] {
                assert!(
                    !source.contains(needle),
                    "{} 出现 {needle}：结算付款只能走资金事务（AGENTS.md R5 / L10 / G4）",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn funds_writes_only_appear_in_funds_use_case() {
    // 安全复核 L10：三个只接受 `&mut FundsTx` 的资金写入方法只允许在 funds.rs 里调用。
    // 其他用例出现同名调用，说明资金写入跑进了普通事务（持久性档位不受控）。
    let root = workspace_root();
    let funds = root.join("crates/workflows/src/funds.rs");

    for (path, source) in rust_sources(&root, "crates/workflows/src") {
        if path == funds {
            continue;
        }
        for forbidden in [
            "mark_paid",
            "mark_succeeded_in_funds",
            "consume_in_funds",
            "confirm_collection_in_funds",
            // M4-07：供应商付款的资金写入同样只允许在 funds.rs。
            "mark_supplier_payment_confirmed_in_funds",
            "insert_ledger_entry_in_funds",
            // M4-09 G4：结算付款的资金写入同样只允许在 funds.rs。
            "mark_commission_paid_in_funds",
            "mark_delivery_fee_paid_in_funds",
            // M4-09 G2/G3：结算付款记录与台账追加的资金写入同样只允许在 funds.rs。
            "insert_settlement_payment_in_funds",
            "append_in_funds",
        ] {
            assert!(
                !source.contains(forbidden),
                "{} 出现 {forbidden}：资金写入只允许在 funds.rs（AGENTS.md R5 / L10）",
                path.display()
            );
        }
    }
}

#[test]
fn payment_facade_has_no_generic_transition_entry() {
    // 安全复核 L10：普通事务入口不得接受任意目标状态——`succeeded` 只能经
    // `mark_succeeded_in_funds` 写。门面只暴露 `mark_channel_inflight`
    // （白名单 `pending`/`unknown`）与 `mark_closed`。
    let root = workspace_root();
    let path = root.join("crates/modules/src/payment.rs");
    let source = fs::read_to_string(&path).expect("读取 payment 门面源码");

    assert!(
        !source.contains("pub async fn transition("),
        "{} 暴露了任意目标状态的迁移入口：succeeded 只能走资金事务（L10）",
        path.display()
    );
    for required in [
        "pub async fn mark_channel_inflight(",
        "pub async fn mark_closed(",
    ] {
        assert!(
            source.contains(required),
            "{} 缺少 {required}",
            path.display()
        );
    }
    assert!(
        source.contains(r#"["pending", "unknown"]"#),
        "普通事务的目标状态必须有白名单，且不得包含 succeeded"
    );
}

/// 凭据字段名关键词（AGENTS.md R9 结构体级规则，含 HMAC 键环）。
const CREDENTIAL_FIELD_MARKERS: [&str; 7] = [
    "token",
    "password",
    "secret",
    "private_key",
    "api_v3_key",
    "apiv3",
    "hmac",
];

/// 一个结构体的最小形状：名字、凭据相关字段、是否 `derive(Debug)`、声明行号。
struct StructShape {
    name: String,
    fields: Vec<String>,
    derives_debug: bool,
    line: usize,
}

/// 逐个结构体读出「字段名 + 是否 derive(Debug)」，够用来守 R9 的结构体级规则。
fn struct_shapes(source: &str) -> Vec<StructShape> {
    let lines: Vec<&str> = source.lines().collect();
    let mut shapes = Vec::new();

    for (index, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_start();
        let Some(rest) = trimmed
            .strip_prefix("pub struct ")
            .or_else(|| trimmed.strip_prefix("struct "))
        else {
            continue;
        };
        let name = rest.split(['{', '<', '(', ' ']).next().unwrap_or("");
        if name.is_empty() {
            continue;
        }

        // 属性块：声明上方连续的 `#[...]`（中间允许夹文档注释）。
        let mut derives_debug = false;
        let mut above = index;
        while above > 0 {
            above -= 1;
            let attr = lines[above].trim();
            if attr.starts_with("#[") {
                if attr.contains("derive") && attr.contains("Debug") {
                    derives_debug = true;
                }
            } else if attr.starts_with("//") {
                continue;
            } else {
                break;
            }
        }

        // 字段：从声明行的 `{` 之后开始，到同缩进的 `}` 为止。
        let mut fields = Vec::new();
        let mut cursor = index;
        let mut opened = false;
        while cursor < lines.len() {
            let line = lines[cursor];
            if !opened {
                if line.contains('{') {
                    opened = true;
                } else if line.trim_end().ends_with(';') {
                    // 元组结构体/别名：没有字段块。
                    break;
                } else {
                    cursor += 1;
                    continue;
                }
            }
            if cursor > index || line.contains('{') {
                if let Some(field) = credential_field_name(line) {
                    fields.push(field);
                }
            }
            if cursor > index && line.trim() == "}" {
                break;
            }
            cursor += 1;
        }

        shapes.push(StructShape {
            name: name.to_owned(),
            fields,
            derives_debug,
            line: index + 1,
        });
    }

    shapes
}

/// 取字段名（`pub token: String` → `token`）；不是字段声明的行返回 `None`。
fn credential_field_name(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.starts_with("//") || trimmed.starts_with('#') {
        return None;
    }
    let rest = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub(super) "))
        .or_else(|| trimmed.strip_prefix("pub "))
        .unwrap_or(trimmed);
    let (name, _) = rest.split_once(':')?;
    let name = name.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '#')
    {
        return None;
    }
    Some(name.to_owned())
}

/// 找出 `impl ... Debug for <name>` 的起点。
fn debug_impl_offset(source: &str, name: &str) -> Option<usize> {
    for prefix in ["impl std::fmt::Debug for ", "impl fmt::Debug for "] {
        let needle = format!("{prefix}{name}");
        if let Some(offset) = source.find(&needle) {
            let after = &source[offset + needle.len()..];
            let continues = after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if !continues {
                return Some(offset);
            }
        }
    }
    None
}

#[test]
fn credential_structures_never_derive_debug() {
    // 安全复核 L9 二次结论（AGENTS.md R9 结构体级规则）：含 `token|password|secret`
    // 字段的结构不得 `derive(Debug)`；手写 `Debug` 也不得直接打印该字段。
    let root = workspace_root();
    let mut scanned = 0;

    for crate_src in [
        "crates/app/src",
        "crates/modules/src",
        "crates/workflows/src",
        "crates/adapters/src",
    ] {
        for (path, source) in rust_sources(&root, crate_src) {
            for shape in struct_shapes(&source) {
                let sensitive: Vec<&String> = shape
                    .fields
                    .iter()
                    .filter(|field| {
                        let lowered = field.to_lowercase();
                        CREDENTIAL_FIELD_MARKERS
                            .iter()
                            .any(|marker| lowered.contains(marker))
                    })
                    .collect();
                if sensitive.is_empty() {
                    continue;
                }
                scanned += 1;

                assert!(
                    !shape.derives_debug,
                    "{}:{} 结构 {} 含凭据字段 {:?} 却 derive(Debug)：改为手写 Debug \
                     并输出 <redacted>（AGENTS.md R9）",
                    path.display(),
                    shape.line,
                    shape.name,
                    sensitive
                );

                if let Some(offset) = debug_impl_offset(&source, &shape.name) {
                    let rest = &source[offset..];
                    let body = &rest[..rest.find("\n}").unwrap_or(rest.len())];
                    for field in &sensitive {
                        assert!(
                            !body.contains(&format!("self.{field}")),
                            "{} 结构 {} 的手写 Debug 直接打印了 {field}：必须输出 <redacted>\
                             （AGENTS.md R9）",
                            path.display(),
                            shape.name
                        );
                    }
                }
            }
        }
    }

    // 扫描逻辑自检：仓内至少有这些已知的凭据结构，数量骤降说明解析失效。
    assert!(
        scanned >= 8,
        "含凭据字段的结构只扫到 {scanned} 个，扫描逻辑可能失效"
    );

    // AC-DEBUG-01：基线手写脱敏 Debug 与本包 PaymentLease/ConfigSnapshot 手写 Debug 不回归。
    for (rel, name) in [
        ("crates/app/src/config.rs", "PaymentConfig"),
        ("crates/adapters/src/payment/wechat.rs", "WechatpayConfig"),
        ("crates/core/src/settings_config.rs", "PaymentLease"),
        ("crates/core/src/settings_config.rs", "ConfigSnapshot"),
    ] {
        let path = root.join(rel);
        let source = std::fs::read_to_string(&path).expect("读取 Debug 结构源码");
        let offset = debug_impl_offset(&source, name)
            .unwrap_or_else(|| panic!("{rel} 必须手写 Debug for {name}"));
        let rest = &source[offset..];
        let body = &rest[..rest.find("\n}").unwrap_or(rest.len())];
        assert!(
            body.contains("<redacted>"),
            "{name} 手写 Debug 必须包含 <redacted> 脱敏输出"
        );
        for field in [
            "apiv3_key",
            "private_key",
            "app_secret",
            "mch_private_key_pem",
        ] {
            assert!(
                !body.contains(&format!("self.{field}")),
                "{name} 手写 Debug 不得直接打印 self.{field}"
            );
        }
    }
}

#[test]
fn settings_config_workflow_debug_redacts_hmac_keys_and_hmac_root_guarded() {
    assert!(
        CREDENTIAL_FIELD_MARKERS.contains(&"hmac"),
        "凭据词根必须包含 hmac"
    );
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(manifest.join("src/settings_config.rs")).expect("读源码");
    let offset = debug_impl_offset(&src, "SettingsConfigWorkflow")
        .expect("SettingsConfigWorkflow 必须手写 Debug");
    let rest = &src[offset..];
    let body = &rest[..rest.find("\n}").unwrap_or(rest.len())];
    assert!(
        !body.contains("self.hmac_keys"),
        "SettingsConfigWorkflow Debug 不得直接输出 self.hmac_keys"
    );
    assert!(
        body.contains(".field(\"hmac_keys\", &\"<redacted>\")"),
        "SettingsConfigWorkflow Debug 必须将 hmac_keys 输出为 <redacted>"
    );
}
