//! 契约 / Schema 一致性测试（B1）。
//!
//! 身份类型是「库约束 + 对外契约 + Rust 枚举」三处重复表达的同一份事实，
//! 任何一处漂移都会出现「库能写、接口不认」或「前端收到未定义枚举」。
//! 本测试以 `IdentityKind::ALL` 为基准，双向校验：
//!
//! - `migrations/0001_init.sql` 中 `identities.kind` 的 CHECK 列表；
//! - `contracts/openapi.yaml` 中 `Session.identities[].kind`、`Session.active_identity.kind`、
//!   `MeResponse.identity_kind` 的枚举（用 `serde_yaml` 解析结构，多行写法不会绕过）。
//!
//! 迁移与契约随仓库走，用 `include_str!` 在编译期嵌入，避免测试依赖工作目录。

use b2b_modules::IdentityKind;
use serde_yaml::Value;
use std::sync::OnceLock;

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

fn contract() -> &'static Value {
    static DOC: OnceLock<Value> = OnceLock::new();
    DOC.get_or_init(|| serde_yaml::from_str(CONTRACT).expect("契约必须是合法 YAML"))
}

fn field<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    node.as_mapping()?
        .iter()
        .find_map(|(k, v)| (k.as_str() == Some(key)).then_some(v))
}

fn enum_values(node: &Value) -> Option<Vec<String>> {
    field(node, "enum")
        .and_then(Value::as_sequence)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

/// 递归收集指定父节点下所有名为 `kind` 的字段枚举（结构解析，覆盖多行写法）。
fn collect_kind_enums(node: &Value, path: &str, out: &mut Vec<(String, Vec<String>)>) {
    match node {
        Value::Mapping(map) => {
            for (key, value) in map {
                let Some(key) = key.as_str() else {
                    continue;
                };
                if key == "kind" {
                    if let Some(values) = enum_values(value) {
                        out.push((path.to_owned(), values));
                    }
                }
                collect_kind_enums(value, &format!("{path}.{key}"), out);
            }
        }
        Value::Sequence(items) => {
            for (index, item) in items.iter().enumerate() {
                collect_kind_enums(item, &format!("{path}[{index}]"), out);
            }
        }
        _ => {}
    }
}

/// 取出契约里身份类型枚举的每一处：Session 下的所有 `kind` + 所有 `identity_kind` 字段。
fn identity_kinds_in_contract() -> Vec<(String, Vec<String>)> {
    let schemas = field(
        field(contract(), "components").expect("缺少 components"),
        "schemas",
    )
    .and_then(Value::as_mapping)
    .expect("契约缺少 components.schemas");

    let mut found = Vec::new();

    // 1) Session 内的 kind（identities[].kind 与 active_identity.kind，含未来新增列表）
    let session = field(
        field(contract(), "components").expect("缺少 components"),
        "schemas",
    )
    .and_then(|s| field(s, "Session"))
    .expect("契约缺少 components.schemas.Session");
    let before = found.len();
    collect_kind_enums(session, "Session", &mut found);
    assert!(
        found.len() >= before + 2,
        "Session 至少应有 identities[].kind 与 active_identity.kind 两处身份枚举"
    );

    // 2) 任何 schema 里名为 identity_kind 的字段
    let mut identity_kind_fields = Vec::new();
    for (name, schema) in schemas {
        let Some(name) = name.as_str() else {
            continue;
        };
        collect_identity_kind_fields(schema, name, &mut identity_kind_fields);
    }
    assert!(
        !identity_kind_fields.is_empty(),
        "契约缺少 identity_kind 字段枚举（MeResponse 等）"
    );
    found.extend(identity_kind_fields);
    found
}

fn collect_identity_kind_fields(node: &Value, path: &str, out: &mut Vec<(String, Vec<String>)>) {
    match node {
        Value::Mapping(map) => {
            for (key, value) in map {
                let Some(key) = key.as_str() else {
                    continue;
                };
                if key == "identity_kind" {
                    if let Some(values) = enum_values(value) {
                        out.push((format!("{path}.identity_kind"), values));
                    }
                }
                collect_identity_kind_fields(value, &format!("{path}.{key}"), out);
            }
        }
        Value::Sequence(items) => {
            for (index, item) in items.iter().enumerate() {
                collect_identity_kind_fields(item, &format!("{path}[{index}]"), out);
            }
        }
        _ => {}
    }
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

    let found = identity_kinds_in_contract();
    assert!(
        found.len() >= 3,
        "至少应解析到 3 处身份枚举（Session×2 + identity_kind），实际 {}",
        found.len()
    );
    for (path, enum_values) in found {
        let mut sorted = enum_values.clone();
        sorted.sort();
        let mut expected = rust.clone();
        expected.sort();
        assert_eq!(
            sorted, expected,
            "openapi {path} 的枚举与 IdentityKind 不一致：{enum_values:?}"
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
        for (path, enum_values) in &contract {
            assert!(
                !enum_values.iter().any(|kind| kind == legacy),
                "openapi.yaml {path} 的枚举仍允许旧类型 {legacy}：{enum_values:?}"
            );
        }
        assert_eq!(
            IdentityKind::from_literal(legacy),
            None,
            "IdentityKind 仍能解析旧身份类型 {legacy}"
        );
    }
}
