//! M4-00 底座断言（R10 契约先行）。
//!
//! 用 `serde_yaml` 解析契约（不靠换行/字面量匹配）：守住 M4 路径清单、
//! 全部 M4 2xx 响应均有 content.schema、通用 required ⊆ properties、
//! 9 个授权项、22 个错误码及 403/409/422 渲染形状。

use b2b_core::{AppError, FieldError};
use b2b_modules::PERMISSION_CODES;
use serde_yaml::Value;
use std::sync::OnceLock;

const CONTRACT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../contracts/openapi.yaml"
));

fn contract() -> &'static Value {
    static DOC: OnceLock<Value> = OnceLock::new();
    DOC.get_or_init(|| serde_yaml::from_str(CONTRACT).expect("契约必须是合法 YAML"))
}

fn field<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    node.as_mapping()?
        .iter()
        .find_map(|(k, v)| (k.as_str() == Some(key)).then_some(v))
}

fn schema(name: &str) -> &'static Value {
    field(
        field(contract(), "components").expect("缺少 components"),
        "schemas",
    )
    .and_then(|schemas| field(schemas, name))
    .unwrap_or_else(|| panic!("契约缺少 components.schemas.{name}"))
}

fn schema_properties(name: &str) -> Vec<String> {
    field(schema(name), "properties")
        .and_then(Value::as_mapping)
        .map(|map| {
            map.keys()
                .filter_map(|k| k.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn contract_error_codes() -> Vec<String> {
    field(schema("Error"), "properties")
        .and_then(|props| field(props, "code"))
        .and_then(|code| field(code, "enum"))
        .and_then(Value::as_sequence)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn collect_schema_properties(
    node: &Value,
    doc: &Value,
    seen: &mut std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    let mut props = std::collections::HashSet::new();
    if let Some(properties) = field(node, "properties").and_then(Value::as_mapping) {
        for key in properties.keys().filter_map(Value::as_str) {
            props.insert(key.to_owned());
        }
    }
    if let Some(reference) = field(node, "$ref").and_then(Value::as_str) {
        if let Some(name) = reference.strip_prefix("#/components/schemas/") {
            if seen.insert(name.to_owned()) {
                if let Some(target) = field(
                    field(doc, "components")
                        .and_then(|c| field(c, "schemas"))
                        .unwrap_or(doc),
                    name,
                ) {
                    props.extend(collect_schema_properties(target, doc, seen));
                }
            }
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(items) = field(node, keyword).and_then(Value::as_sequence) {
            for item in items {
                if let Some(reference) = field(item, "$ref").and_then(Value::as_str) {
                    if let Some(name) = reference.strip_prefix("#/components/schemas/") {
                        if seen.insert(name.to_owned()) {
                            if let Some(target) = field(
                                field(doc, "components")
                                    .and_then(|c| field(c, "schemas"))
                                    .unwrap_or(doc),
                                name,
                            ) {
                                props.extend(collect_schema_properties(target, doc, seen));
                            }
                        }
                    }
                } else {
                    props.extend(collect_schema_properties(item, doc, seen));
                }
            }
        }
    }
    props
}

fn has_path(path: &str) -> bool {
    field(contract(), "paths")
        .and_then(|paths| field(paths, path))
        .is_some()
}

const M4_PATHS: &[&str] = &[
    "/orders/{order_no}/after-sales",
    "/customers/me/after-sales",
    "/after-sales/{after_sale_no}",
    "/after-sales/{after_sale_no}/withdraw",
    "/admin/after-sales",
    "/after-sales/{after_sale_no}/review",
    "/after-sales/{after_sale_no}/receive",
    "/after-sales/{after_sale_no}/refund",
    "/refunds/{refund_no}",
    "/refunds/{refund_no}/confirm",
    "/refunds/{refund_no}/query",
    "/refunds/{refund_no}/retry",
    "/admin/refunds",
    "/orders/{order_no}/refund-and-close",
    "/callbacks/wechatpay/refund",
    "/files/{file_id}",
    "/admin/payment-notifications",
    "/customers/me/invoice-titles",
    "/customers/me/invoice-titles/{title_id}",
    "/orders/{order_no}/invoice-applications",
    "/customers/me/invoice-applications",
    "/invoice-applications/{application_no}",
    "/admin/invoice-applications",
    "/admin/invoice-applications/{application_no}/review",
    "/invoice-applications/{application_no}/issue",
    "/invoices/{invoice_no}",
    "/invoices/{invoice_no}/red-flush",
    "/admin/invoices",
    "/admin/commission/items",
    "/admin/commission/settlements",
    "/admin/commission/settlements/{settlement_no}",
    "/admin/commission/settlements/{settlement_no}/confirm",
    "/admin/commission/settlements/{settlement_no}/pay",
    "/admin/commission/settlements/{settlement_no}/void",
    "/admin/delivery-fee/items",
    "/admin/delivery-fee/settlements",
    "/admin/delivery-fee/settlements/{settlement_no}",
    "/admin/delivery-fee/settlements/{settlement_no}/confirm",
    "/admin/delivery-fee/settlements/{settlement_no}/pay",
    "/admin/delivery-fee/settlements/{settlement_no}/void",
    "/admin/reconciliations/customers",
    "/admin/reconciliations/couriers",
    "/admin/reconciliations/suppliers",
    "/admin/supplier-settlements",
    "/admin/supplier-settlements/{settlement_id}/confirm",
    "/admin/suppliers",
    "/admin/suppliers/{supplier_id}",
    "/admin/suppliers/{supplier_id}/status",
    "/admin/suppliers/{supplier_id}/ledger",
    "/admin/purchase-orders",
    "/admin/purchase-orders/{po_no}",
    "/admin/purchase-orders/{po_no}/submit",
    "/admin/purchase-orders/{po_no}/close",
    "/admin/purchase-orders/{po_no}/cancel",
    "/admin/purchase-receipts",
    "/admin/purchase-receipts/{receipt_no}",
    "/admin/purchase-receipts/{receipt_no}/confirm",
    "/admin/purchase-returns",
    "/admin/purchase-returns/{return_no}",
    "/admin/purchase-returns/{return_no}/confirm",
    "/admin/supplier-payments",
    "/admin/supplier-payments/{payment_no}/confirm",
    "/admin/stock-counts",
    "/admin/stock-counts/{count_no}",
    "/admin/stock-counts/{count_no}/start",
    "/admin/stock-counts/{count_no}/count",
    "/admin/stock-counts/{count_no}/confirm",
    "/admin/stock-shortage-tickets",
    "/admin/stock-shortage-tickets/{ticket_id}/action",
    "/admin/transfers",
    "/admin/transfers/{transfer_no}",
    "/admin/transfers/{transfer_no}/confirm-out",
    "/admin/transfers/{transfer_no}/receive",
    "/admin/transfers/{transfer_no}/variances",
    "/admin/transfers/in-transit",
    "/admin/stock-outbounds",
    "/admin/stock-outbounds/{outbound_no}",
    "/admin/stock-outbounds/{outbound_no}/confirm",
    "/admin/loss-summary",
    "/admin/commission/settlements/export",
    "/admin/delivery-fee/settlements/export",
];
#[test]
fn m4_contract_paths_are_present() {
    for path in M4_PATHS {
        assert!(has_path(path), "契约缺少 M4 端点 {path}（R10）");
    }
}

/// B6 下线收口：三个旧同步导出端点必须从契约净删除；P1-1 拍板保留的两个同步导出仍在。
#[test]
fn b6_removed_sync_export_paths_are_absent_and_retained_paths_remain() {
    for path in [
        "/admin/orders/export",
        "/admin/reconciliations/customers/export",
        "/admin/reconciliations/suppliers/export",
    ] {
        assert!(!has_path(path), "B6 已下线路径不得残留在契约：{path}");
        assert!(
            !CONTRACT.contains(path),
            "B6 已下线路径不得在契约中残留任何引用：{path}"
        );
    }
    for path in [
        "/admin/commission/settlements/export",
        "/admin/delivery-fee/settlements/export",
    ] {
        assert!(has_path(path), "P1-1 保留的同步导出路径不得删除：{path}");
    }
}

#[test]
fn m4_2xx_responses_all_have_content_schema() {
    for path in M4_PATHS {
        let node = field(field(contract(), "paths").expect("缺少 paths"), path)
            .unwrap_or_else(|| panic!("契约缺少路径 {path}"));
        let mut operations = 0;
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(op) = field(node, method) else {
                continue;
            };
            operations += 1;
            let responses = field(op, "responses")
                .and_then(Value::as_mapping)
                .unwrap_or_else(|| panic!("{method} {path} 缺少 responses"));
            let mut has_2xx = false;
            for (code, response) in responses {
                let Some(code) = code.as_str() else {
                    continue;
                };
                if !code.starts_with('2') {
                    continue;
                }
                has_2xx = true;
                let content = field(response, "content").and_then(Value::as_mapping);
                let has_schema = content.is_some_and(|media| {
                    media.values().any(|mt| {
                        field(mt, "schema")
                            .and_then(Value::as_mapping)
                            .is_some_and(|schema| !schema.is_empty())
                    })
                });
                assert!(
                    has_schema,
                    "M4 {method} {path} {code} 缺少 2xx 响应 content.schema"
                );
            }
            assert!(has_2xx, "M4 {method} {path} 缺少 2xx 响应");
        }
        assert!(operations > 0, "M4 {path} 没有任何操作方法");
    }
}

fn collect_required_violations(node: &Value, path: &str, doc: &Value, out: &mut Vec<String>) {
    match node {
        Value::Mapping(map) => {
            if let Some(required) = field(node, "required").and_then(Value::as_sequence) {
                let has_properties = field(node, "properties")
                    .and_then(Value::as_mapping)
                    .is_some();
                let has_composition = field(node, "$ref").and_then(Value::as_str).is_some()
                    || ["allOf", "anyOf", "oneOf"]
                        .iter()
                        .any(|keyword| field(node, keyword).and_then(Value::as_sequence).is_some());
                if has_properties || has_composition {
                    let props =
                        collect_schema_properties(node, doc, &mut std::collections::HashSet::new());
                    for item in required {
                        let Some(name) = item.as_str() else {
                            out.push(format!("{path}: required 项不是字符串"));
                            continue;
                        };
                        if !props.contains(name) {
                            out.push(format!("{path}: required `{name}` 不在 properties 中"));
                        }
                    }
                } else {
                    out.push(format!(
                        "{path}: 有 required 列表但缺少 properties（且无 $ref/allOf/anyOf/oneOf）"
                    ));
                }
            }
            for (key, value) in map {
                let key = key.as_str().unwrap_or("?");
                collect_required_violations(value, &format!("{path}.{key}"), doc, out);
            }
        }
        Value::Sequence(items) => {
            for (index, item) in items.iter().enumerate() {
                collect_required_violations(item, &format!("{path}[{index}]"), doc, out);
            }
        }
        _ => {}
    }
}

#[test]
fn all_schemas_required_subset_of_properties() {
    let mut violations = Vec::new();
    collect_required_violations(contract(), "openapi", contract(), &mut violations);
    assert!(
        violations.is_empty(),
        "存在 required ⊄ properties：{violations:?}"
    );
}

#[test]
fn required_with_top_level_ref_is_not_false_positive() {
    let synthetic: Value = serde_yaml::from_str(
        r#"
$ref: '#/components/schemas/Demo'
required: [base_field]
components:
  schemas:
    Demo:
      type: object
      properties:
        base_field: { type: string }
        other: { type: integer }
"#,
    )
    .expect("合成 YAML 必须可解析");
    let mut violations = Vec::new();
    collect_required_violations(&synthetic, "synthetic", &synthetic, &mut violations);
    assert!(
        violations.is_empty(),
        "$ref 与 required 直接同级是合法写法，不得误报缺少 properties：{violations:?}"
    );

    let bad: Value = serde_yaml::from_str(
        "$ref: '#/components/schemas/Demo'\nrequired: [missing]\ncomponents:\n  schemas:\n    Demo:\n      type: object\n      properties:\n        ok: { type: string }\n",
    )
    .expect("合成 YAML 必须可解析");
    let mut bad_violations = Vec::new();
    collect_required_violations(&bad, "synthetic", &bad, &mut bad_violations);
    assert!(
        bad_violations.iter().any(|v| v.contains("missing")),
        "$ref + required 引用目标 schema 不存在的字段仍应报错：{bad_violations:?}"
    );
}

#[test]
fn required_with_allof_composition_is_not_false_positive() {
    let synthetic: Value = serde_yaml::from_str(
        r#"
type: object
allOf:
  - $ref: '#/components/schemas/Demo'
  - type: object
    properties:
      written_count: { type: integer }
required: [written_count, base_field]
components:
  schemas:
    Demo:
      type: object
      properties:
        base_field: { type: string }
"#,
    )
    .expect("合成 YAML 必须可解析");
    let mut violations = Vec::new();
    collect_required_violations(&synthetic, "synthetic", &synthetic, &mut violations);
    assert!(
        violations.is_empty(),
        "required 与 allOf 同级是合法写法，不得误报：{violations:?}"
    );

    let bad: Value = serde_yaml::from_str(
        "type: object\nallOf:\n  - properties:\n      ok: { type: string }\nrequired: [missing]\n",
    )
    .expect("合成 YAML 必须可解析");
    let mut bad_violations = Vec::new();
    collect_required_violations(&bad, "synthetic", &bad, &mut bad_violations);
    assert!(
        bad_violations.iter().any(|v| v.contains("missing")),
        "allOf 场景下 required 引用不存在的字段仍应报错：{bad_violations:?}"
    );
}

#[test]
fn m4_schemas_follow_base_shape() {
    for field in [
        "initiated_channel",
        "is_complaint",
        "received_mismatch",
        "invoice_check_required",
        "closed_at",
    ] {
        assert!(
            schema_properties("AfterSale")
                .iter()
                .any(|name| name == field),
            "AfterSale 缺少 {field}"
        );
    }
    for field in [
        "commission_reversal_cent",
        "restock_unit_cost",
        "restock_value",
    ] {
        assert!(
            schema_properties("AfterSaleItem")
                .iter()
                .any(|name| name == field),
            "AfterSaleItem 缺少 {field}"
        );
    }
    for field in [
        "attempt_no",
        "previous_refund_id",
        "refund_person",
        "payee",
        "voucher_file_id",
        "confirmed_at",
    ] {
        assert!(
            schema_properties("Refund").iter().any(|name| name == field),
            "Refund 缺少 {field}"
        );
    }
    for field in ["red_flushed_cent", "status", "file_id"] {
        assert!(
            schema_properties("Invoice")
                .iter()
                .any(|name| name == field),
            "Invoice 缺少 {field}"
        );
    }
    for field in ["price_diff_cent", "total_cost_value", "reason"] {
        assert!(
            schema_properties("PurchaseReturn")
                .iter()
                .any(|name| name == field),
            "PurchaseReturn 缺少 {field}"
        );
    }
    for (schema, field) in [
        ("Transfer", "in_transit_base"),
        ("StockCount", "status"),
        ("StockShortageTicket", "shortage_qty"),
    ] {
        assert!(
            schema_properties(schema).iter().any(|name| name == field),
            "{schema} 缺少 {field}"
        );
    }
}

#[test]
fn refund_required_matches_properties() {
    let refund = schema("Refund");
    let required: Vec<&str> = field(refund, "required")
        .and_then(Value::as_sequence)
        .expect("Refund 必须有 required 列表")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let props = schema_properties("Refund");

    for required_field in &required {
        assert!(
            props.iter().any(|name| name.as_str() == *required_field),
            "Refund.required 引用了不存在的 properties 字段：{required_field}"
        );
    }
    assert!(
        required.contains(&"order_no"),
        "Refund.required 应声明 order_no：{required:?}"
    );
    assert!(
        !required.contains(&"order_id"),
        "Refund.required 不得引用不存在的 order_id：{required:?}"
    );
    assert!(
        props.iter().any(|name| name == "notifications"),
        "Refund 详情应引用 RefundNotification（避免零引用 schema）"
    );
}

#[test]
fn m4_error_codes_are_registered_and_render_shapes() {
    let codes = [
        AppError::AfterSaleQtyExceeds {
            details: vec![FieldError::new("items[0].qty", "超限")],
        },
        AppError::AfterSaleAmountExceeds {
            details: vec![FieldError::new("items[0].refund_cent", "超限")],
        },
        AppError::AfterSaleWindowExpired,
        AppError::RefundAmountExceeds {
            details: vec![FieldError::new("amount_cent", "超限")],
        },
        AppError::SupplierDisabled { supplier_id: 1 },
        AppError::PurchaseOverReceipt {
            details: vec![FieldError::new("items[0].qty_received", "超收")],
        },
        AppError::PurchaseReturnQtyExceeded {
            details: vec![FieldError::new("items[0].qty_returned", "超退")],
        },
        AppError::PurchaseCancelNotAllowed {
            current_status: "partially_received".to_owned(),
            allowed_actions: vec!["close_purchase".to_owned()],
        },
        AppError::ReceiptAlreadyConfirmed {
            current_status: "confirmed".to_owned(),
            allowed_actions: vec![],
        },
        AppError::StockCountBookChanged {
            current_status: "counting".to_owned(),
            allowed_actions: vec!["recount".to_owned()],
        },
        AppError::StockCountDispositionRequired {
            details: vec![FieldError::new("items[0].disposition", "未选处置")],
        },
        AppError::TransferSameWarehouse,
        AppError::TransferQtyExceeded {
            details: vec![FieldError::new("items[0].qty", "超在途")],
        },
        AppError::TransferVarianceAlreadyClosed {
            current_status: "closed".to_owned(),
            allowed_actions: vec![],
        },
        AppError::OutboundLossReasonRequired {
            details: vec![FieldError::new("reason", "必填")],
        },
        AppError::InvoiceQuotaExceeded {
            details: vec![FieldError::new("amount_cent", "额度不足")],
        },
        AppError::InvoiceTitleInvalid {
            details: vec![FieldError::new("tax_no", "税号必填")],
        },
        AppError::InvoiceAlreadyIssued {
            current_status: "issued".to_owned(),
            allowed_actions: vec![],
        },
        AppError::InvoiceRedFlushExceeded {
            details: vec![FieldError::new("amount_cent", "超额")],
        },
        AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new("file_id", "缺附件")],
        },
        AppError::SettlementPeriodOverlap {
            current_status: "confirmed".to_owned(),
            allowed_actions: vec![],
        },
        AppError::ReconAmountMismatch {
            details: vec![FieldError::new("closing_balance_cent", "不符")],
        },
    ];

    let expected = [
        ("AFTER_SALE_QTY_EXCEEDS", 422),
        ("AFTER_SALE_AMOUNT_EXCEEDS", 422),
        ("AFTER_SALE_WINDOW_EXPIRED", 403),
        ("REFUND_AMOUNT_EXCEEDS", 422),
        ("SUPPLIER_DISABLED", 422),
        ("PURCHASE_OVER_RECEIPT", 422),
        ("PURCHASE_RETURN_QTY_EXCEEDED", 422),
        ("PURCHASE_CANCEL_NOT_ALLOWED", 409),
        ("RECEIPT_ALREADY_CONFIRMED", 409),
        ("STOCK_COUNT_BOOK_CHANGED", 409),
        ("STOCK_COUNT_DISPOSITION_REQUIRED", 422),
        ("TRANSFER_SAME_WAREHOUSE", 422),
        ("TRANSFER_QTY_EXCEEDED", 422),
        ("TRANSFER_VARIANCE_ALREADY_CLOSED", 409),
        ("OUTBOUND_LOSS_REASON_REQUIRED", 422),
        ("INVOICE_QUOTA_EXCEEDED", 422),
        ("INVOICE_TITLE_INVALID", 422),
        ("INVOICE_ALREADY_ISSUED", 409),
        ("INVOICE_RED_FLUSH_EXCEEDED", 422),
        ("INVOICE_ATTACHMENT_REQUIRED", 422),
        ("SETTLEMENT_PERIOD_OVERLAP", 409),
        ("RECON_AMOUNT_MISMATCH", 422),
    ];

    let contract_codes = contract_error_codes();
    assert!(!contract_codes.is_empty(), "契约 Error.code 枚举为空");
    assert_eq!(codes.len(), expected.len());
    for (err, (code, status)) in codes.iter().zip(expected.iter()) {
        assert_eq!(err.code(), *code, "错误码不匹配");
        assert_eq!(err.http_status(), *status, "{code} 的 HTTP 状态码不匹配");
        assert!(
            contract_codes.iter().any(|declared| declared == code),
            "契约 Error.code 缺少 {code}"
        );
        match *status {
            409 => {
                let (current, actions) = err
                    .conflict()
                    .expect("409 必须平铺 current_status + allowed_actions");
                assert!(!current.is_empty());
                assert!(actions.iter().all(|a| !a.is_empty()));
                assert!(err.field_errors().is_none(), "409 不得带 details");
            }
            422 => {
                let details = err.field_errors().expect("422 必须给 details[]");
                assert!(!details.is_empty());
            }
            _ => {}
        }
    }
}

#[test]
fn nine_m4_permission_codes_are_registered_and_split() {
    for code in [
        "after_sale.view",
        "after_sale.manage",
        "after_sale.receive",
        "invoice.manage",
        "purchase.view",
        "purchase.manage",
        "purchase.pay",
        "stock.operate",
        "finance.reconcile",
    ] {
        assert!(
            PERMISSION_CODES.contains(&code),
            "PERMISSION_CODES 缺少 M4 授权项 {code}（方案 §5.3）"
        );
    }
    for code in [
        "refund.execute",
        "commission.settle",
        "delivery_fee.settle",
        "export.execute",
        "cost.view",
    ] {
        assert!(
            PERMISSION_CODES.contains(&code),
            "M4 复用的授权项丢失：{code}"
        );
    }
    // T-06：提成与配送费结算必须是两个独立授权项。
    let settlement_permissions = ["commission.settle", "delivery_fee.settle"];
    assert_eq!(
        settlement_permissions
            .iter()
            .filter(|code| PERMISSION_CODES.contains(code))
            .count(),
        2,
        "提成结算与配送费结算必须各自独立存在于 PERMISSION_CODES"
    );
}

/// V2-B-08：发票号/发票文件字段闭集与下载鉴权契约（不依赖数据库）。
#[test]
fn v2_b_08_invoice_contract_fields_and_download_auth_clauses() {
    let app = schema("InvoiceApplication");
    let app_props = field(app, "properties")
        .and_then(Value::as_mapping)
        .expect("InvoiceApplication.properties");
    for name in [
        "invoice_no",
        "invoice_status",
        "issued_date",
        "invoice_file_id",
    ] {
        assert!(
            field(app, "properties")
                .and_then(|p| field(p, name))
                .is_some(),
            "InvoiceApplication 缺少 V2-B-08 字段 {name}"
        );
        assert!(
            field(app, "required")
                .and_then(Value::as_sequence)
                .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(name))),
            "InvoiceApplication.required 必须包含 {name}"
        );
    }
    assert!(
        !app_props.keys().any(|key| key.as_str() == Some("file_url")),
        "InvoiceApplication 不得出现 file_url"
    );
    assert_eq!(
        field(app, "additionalProperties").and_then(Value::as_bool),
        Some(false),
        "InvoiceApplication 必须声明 additionalProperties: false"
    );

    let invoice = schema("Invoice");
    assert_eq!(
        field(invoice, "additionalProperties").and_then(Value::as_bool),
        Some(false),
        "Invoice 必须声明 additionalProperties: false"
    );
    let invoice_props = field(invoice, "properties")
        .and_then(Value::as_mapping)
        .expect("Invoice.properties");
    assert!(
        invoice_props
            .keys()
            .any(|key| key.as_str() == Some("file_id"))
    );
    assert!(
        !invoice_props
            .keys()
            .any(|key| key.as_str() == Some("file_url")),
        "Invoice 不得出现 file_url（唯一文件字段为 file_id）"
    );

    let order_invoice = field(schema("Order"), "properties")
        .and_then(|props| field(props, "invoice"))
        .expect("Order.invoice 摘要");
    let order_invoice_props = field(order_invoice, "properties")
        .and_then(Value::as_mapping)
        .expect("Order.invoice.properties");
    for name in [
        "invoice_no",
        "invoice_status",
        "issued_date",
        "invoice_file_id",
    ] {
        assert!(
            field(order_invoice, "properties")
                .and_then(|p| field(p, name))
                .is_some(),
            "Order.invoice 缺少 V2-B-08 字段 {name}"
        );
    }
    assert!(
        !order_invoice_props
            .keys()
            .any(|key| key.as_str() == Some("file_url")),
        "Order.invoice 不得出现 file_url"
    );
    assert_eq!(
        field(order_invoice, "additionalProperties").and_then(Value::as_bool),
        Some(false),
        "Order.invoice 必须声明 additionalProperties: false"
    );

    let files_get = field(
        field(contract(), "paths").expect("paths"),
        "/files/{file_id}",
    )
    .and_then(|path| field(path, "get"))
    .expect("GET /files/{file_id}");
    let responses = field(files_get, "responses").expect("responses");
    for code in ["200", "401", "403", "404", "500"] {
        assert!(
            field(responses, code).is_some(),
            "GET /files/{{file_id}} 缺少 {code} 响应"
        );
    }
    let desc = field(files_get, "description")
        .and_then(Value::as_str)
        .expect("下载鉴权说明");
    for marker in [
        "仅发票所属客户本人",
        "invoice.manage",
        "四维数据范围",
        "salesperson_scope",
        "orders.salesperson_id",
        "统一返回 404",
        "不泄露文件是否存在",
        "visibility='private'",
        "invoice_file_id",
        "不提供 `file_url`",
        "GET /files/{file_id}",
        "Cache-Control: private, no-store",
    ] {
        assert!(
            desc.contains(marker),
            "GET /files/{{file_id}} 鉴权/私有存储说明缺少口径标记：{marker}"
        );
    }

    for (path, marker) in [
        ("/invoice-applications/{application_no}", "不泄露申请存在性"),
        ("/invoices/{invoice_no}", "不泄露发票存在性"),
    ] {
        let operation = field(field(contract(), "paths").expect("paths"), path)
            .and_then(|node| field(node, "get"))
            .unwrap_or_else(|| panic!("缺少 GET {path}"));
        let text = field(operation, "description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for required in [
            "仅发票所属客户本人",
            "invoice.manage",
            "四维数据范围",
            "统一返回 404",
            marker,
        ] {
            assert!(
                text.contains(required),
                "GET {path} 说明缺少口径标记：{required}"
            );
        }
    }
}
