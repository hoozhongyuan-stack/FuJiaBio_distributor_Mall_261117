//! M4-00 底座断言（R10 契约先行）。
//!
//! M4-00 只交付后续切片的共同前置：M4 契约缺口（81 条路径 + 关键 schema 字段）、
//! 9 个新授权项、22 个新错误码、`0009` 主链迁移。这里守住「不依赖数据库、
//! 但改坏就会让后续切片返工」的事实：端点与字段齐全、权限码登记、
//! 409/422 响应形状正确、复用授权项未被合并。

use b2b_core::{AppError, FieldError};
use b2b_modules::PERMISSION_CODES;

const CONTRACT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../contracts/openapi.yaml"
));

fn schema_properties(name: &str) -> Vec<String> {
    let anchor = format!("\n    {name}:\n");
    let start = CONTRACT
        .find(&anchor)
        .unwrap_or_else(|| panic!("契约缺少 components.schemas.{name}"));
    let rest = &CONTRACT[start + anchor.len()..];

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
fn m4_contract_paths_are_present() {
    for path in [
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
        "/admin/delivery-fee/items",
        "/admin/delivery-fee/settlements",
        "/admin/delivery-fee/settlements/{settlement_no}",
        "/admin/delivery-fee/settlements/{settlement_no}/confirm",
        "/admin/delivery-fee/settlements/{settlement_no}/pay",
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
        "/admin/orders/export",
        "/admin/reconciliations/customers/export",
        "/admin/reconciliations/suppliers/export",
        "/admin/commission/settlements/export",
        "/admin/delivery-fee/settlements/export",
    ] {
        assert!(has_path(path), "契约缺少 M4 端点 {path}（R10）");
    }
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
    let start = CONTRACT
        .find("\n    Refund:\n")
        .expect("契约缺少 components.schemas.Refund");
    let rest = &CONTRACT[start + "\n    Refund:\n".len()..];
    let end = rest
        .find("\n    RefundNotification:\n")
        .unwrap_or(rest.len());
    let block = &rest[..end];

    let required_line = block
        .lines()
        .find(|line| line.trim_start().starts_with("required:"))
        .expect("Refund 必须有 required");
    assert!(
        required_line.contains("order_no"),
        "Refund.required 应声明 order_no：{required_line}"
    );
    assert!(
        !required_line.contains("order_id"),
        "Refund.required 不得引用不存在的 order_id：{required_line}"
    );
    assert!(
        block.contains("notifications:"),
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

    assert_eq!(codes.len(), expected.len());
    for (err, (code, status)) in codes.iter().zip(expected.iter()) {
        assert_eq!(err.code(), *code, "错误码不匹配");
        assert_eq!(err.http_status(), *status, "{code} 的 HTTP 状态码不匹配");
        assert!(
            CONTRACT.contains(&format!("            - {code}\n")),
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
