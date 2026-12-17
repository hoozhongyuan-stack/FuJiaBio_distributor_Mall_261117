//! 契约 / Schema 一致性测试（B1）。
//!
//! 身份类型是「库约束 + 对外契约 + Rust 枚举」三处重复表达的同一份事实，
//! 任何一处漂移都会出现「库能写、接口不认」或「前端收到未定义枚举」。
//! 本测试以 `IdentityKind::ALL` 为基准，双向校验：
//!
//! - `migrations/0001_init.sql` 中 `identities.kind` 的 CHECK 列表；
//! - `contracts/openapi.yaml` 中出现 `kind:` 枚举的每一个位置。
//!
//! 迁移与契约随仓库走，用 `include_str!` 在编译期嵌入，避免测试依赖工作目录。

use b2b_modules::IdentityKind;

const MIGRATION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../migrations/0001_init.sql"
));
const CONTRACT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../contracts/openapi.yaml"
));

/// 取出 `identities` 建表语句里 `CHECK (kind IN (...))` 的字面量列表。
fn identity_kinds_in_migration() -> Vec<String> {
    let table_at = MIGRATION
        .find("CREATE TABLE identities")
        .expect("0001_init.sql 必须包含 identities 建表语句");
    let block = &MIGRATION[table_at..];
    let check_at = block
        .find("CHECK (kind IN (")
        .expect("identities 必须有 kind 取值约束");
    let rest = &block[check_at + "CHECK (kind IN (".len()..];
    collect_single_quoted(rest)
}

/// 取出 openapi 里每个 `kind: { ... enum: [...] }` 的取值列表。
///
/// 只认独立字段名 `kind:`，不匹配 `copy_kind:` / `commission_kind:` 这类同后缀字段
/// （它们属于打印联次、佣金计法等别的值域，与身份类型无关）。
fn identity_kinds_in_contract() -> Vec<Vec<String>> {
    const NEEDLE: &str = "kind: { type: string, enum: [";
    let mut found = Vec::new();
    for (idx, _) in CONTRACT.match_indices(NEEDLE) {
        if CONTRACT[..idx]
            .chars()
            .next_back()
            .is_some_and(|prev| prev.is_alphanumeric() || prev == '_')
        {
            continue;
        }
        let rest = &CONTRACT[idx + NEEDLE.len()..];
        let end = rest.find(']').expect("enum 必须闭合");
        found.push(
            rest[..end]
                .split(',')
                .map(|item| item.trim().to_owned())
                .filter(|item| !item.is_empty())
                .collect(),
        );
    }
    assert!(
        !found.is_empty(),
        "contracts/openapi.yaml 必须至少有一处 kind 枚举（会话身份列表）"
    );
    found
}

/// 从 `'a','b','c'))` 这类片段里取出单引号内的字面量，遇到 `)` 停止。
fn collect_single_quoted(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = raw.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '\'' => {
                let rest = &raw[idx + 1..];
                let end = rest.find('\'').expect("引号必须配对");
                out.push(rest[..end].to_owned());
                // 跳过已消费的字符
                for _ in 0..=end {
                    chars.next();
                }
            }
            ')' => break,
            _ => {}
        }
    }
    out
}

#[test]
fn identity_kind_matches_database_check_constraint() {
    let mut db = identity_kinds_in_migration();
    let mut rust: Vec<String> = IdentityKind::ALL
        .iter()
        .map(|kind| kind.as_str().to_owned())
        .collect();
    db.sort();
    rust.sort();

    assert_eq!(
        db, rust,
        "identities.kind 的 CHECK 与 IdentityKind 不一致：库能写但代码不认（或反之）"
    );
}

#[test]
fn identity_kind_matches_openapi_enum() {
    let rust: Vec<String> = IdentityKind::ALL
        .iter()
        .map(|kind| kind.as_str().to_owned())
        .collect();

    for (index, enum_values) in identity_kinds_in_contract().into_iter().enumerate() {
        let mut sorted = enum_values.clone();
        sorted.sort();
        let mut expected = rust.clone();
        expected.sort();
        assert_eq!(
            sorted,
            expected,
            "openapi 第 {} 处 kind 枚举与 IdentityKind 不一致：{:?}",
            index + 1,
            enum_values
        );
    }
}

#[test]
fn legacy_identity_kinds_are_gone() {
    // 仓库/财务/管理已收敛为 staff + 权限组，库约束、契约枚举、Rust 枚举三处都不得再出现。
    let db = identity_kinds_in_migration();
    let contract = identity_kinds_in_contract();

    for legacy in ["warehouse", "finance", "admin", "deliveryman"] {
        assert!(
            !db.iter().any(|kind| kind == legacy),
            "0001_init.sql 的 identities.kind 仍允许旧类型 {legacy}"
        );
        for enum_values in &contract {
            assert!(
                !enum_values.iter().any(|kind| kind == legacy),
                "openapi.yaml 的 kind 枚举仍允许旧类型 {legacy}：{enum_values:?}"
            );
        }
        assert_eq!(
            IdentityKind::from_literal(legacy),
            None,
            "IdentityKind 仍能解析旧身份类型 {legacy}"
        );
    }
}
