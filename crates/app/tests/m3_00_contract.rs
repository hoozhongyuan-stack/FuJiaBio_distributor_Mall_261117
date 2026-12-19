//! M3-00 底座断言（R10 契约先行）。
//!
//! M3-00 只交付后续切片的共同前置：契约缺口、五个授权项、五个错误码、`0006` 迁移。
//! 这里守住前两项里「不依赖数据库、但改坏就会让 M3-01 之后全线返工」的事实：
//! 端点存在、打印视图字段齐全、`DeliveryTask` 不得回潮 `handover_note`、
//! 回单必须是按送货单聚合的口径、五个授权项在 `PERMISSION_CODES` 内。

use b2b_modules::PERMISSION_CODES;

const CONTRACT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../contracts/openapi.yaml"
));

/// 取 `components.schemas.<name>` 段的属性名（8 空格缩进）。
fn schema_properties(name: &str) -> Vec<String> {
    let anchor = format!("\n    {name}:\n");
    let start = CONTRACT
        .find(&anchor)
        .unwrap_or_else(|| panic!("契约缺少 components.schemas.{name}"));
    let rest = &CONTRACT[start + anchor.len()..];

    // 段结束 = 下一个 4 空格缩进的同级 schema 键（属性是 8 空格，不会命中也无空格）
    let mut end = rest.len();
    for (offset, _) in rest.match_indices("\n    ") {
        let after = &rest[offset + 5..];
        let line = &after[..after.find('\n').unwrap_or(after.len())];
        let is_key = line.ends_with(':') && !line.contains(' ') && !line.is_empty();
        if is_key {
            end = offset;
            break;
        }
    }

    rest[..end]
        .lines()
        .filter_map(|line| {
            // 只认 schema 本层的属性（恰好 8 空格缩进）；更深的属于 items/properties 内层
            let after_indent = line.strip_prefix("        ")?;
            if after_indent.starts_with(' ') {
                return None;
            }
            let field = after_indent.split(':').next()?.trim();
            (!field.is_empty() && !field.contains(' ')).then_some(field.to_owned())
        })
        .collect()
}

fn has_path(path: &str) -> bool {
    CONTRACT.contains(&format!("\n  {path}:\n"))
}

#[test]
fn m3_contract_paths_are_present() {
    // §4.1 十五项缺口合并后的端点全集（缺一个 M3-01 之后就没有落点）
    for path in [
        "/orders/{order_no}/delivery-note",
        "/delivery-notes/{note_no}",
        "/delivery-notes/{note_no}/reissue",
        "/print-jobs/batch",
        "/admin/print-jobs",
        "/admin/print-settings",
        "/admin/print-settings/test",
        "/admin/delivery-tasks",
        "/admin/delivery-tasks/{task_no}",
        "/delivery-tasks/{task_no}",
        "/delivery-tasks/{task_no}/sign-preview",
        "/delivery-tasks/{task_no}/reject",
        "/admin/couriers",
        "/admin/couriers/{courier_id}/status",
        "/couriers/me/delivery-fees",
        "/couriers/me/transfer-requests",
        "/admin/recovery-products",
        "/admin/recovery-products/{product_id}/status",
        "/admin/cash-collections",
        "/admin/paper-receipts",
        "/paper-receipts/{note_no}",
    ] {
        assert!(has_path(path), "契约缺少 M3 端点 {path}（R10）");
    }
}

#[test]
fn print_view_and_delivery_task_follow_m3_shape() {
    let print_view = schema_properties("PrintView");
    for field in ["copies", "page_total", "lines_per_page", "outbound_no"] {
        assert!(
            print_view.iter().any(|name| name == field),
            "PrintView 缺少 M3 字段 {field}（缺口 #14）"
        );
    }

    let task = schema_properties("DeliveryTask");
    assert!(
        !task.iter().any(|name| name == "handover_note"),
        "DeliveryTask 不得再有 handover_note（LEO 2026-12-18 已否决）"
    );
}

#[test]
fn paper_receipt_summary_is_aggregated_per_delivery_note() {
    let summary = schema_properties("PaperReceiptSummary");
    for field in [
        "expected_pages",
        "finance_received_pages",
        "returned_received_pages",
        "missing",
    ] {
        assert!(
            summary.iter().any(|name| name == field),
            "PaperReceiptSummary 缺少聚合字段 {field}（缺口 #11）"
        );
    }
    // 按页口径已迁到明细端点，聚合行不应再带单页字段
    assert!(
        !summary.iter().any(|name| name == "page_no"),
        "PaperReceiptSummary 是按送货单聚合的行，不得带 page_no"
    );
}

#[test]
fn five_m3_permission_codes_are_registered() {
    for code in [
        "outbound.confirm",
        "print.execute",
        "delivery.manage",
        "collection.confirm",
        "receipt.confirm",
    ] {
        assert!(
            PERMISSION_CODES.contains(&code),
            "PERMISSION_CODES 缺少 M3 授权项 {code}（方案 §7.2 / D-M3-05）"
        );
    }
    // 职责分离：确认出库不得并进 order.edit
    assert!(PERMISSION_CODES.contains(&"order.edit"));
}
