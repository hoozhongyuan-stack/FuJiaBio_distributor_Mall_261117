//! 错误码 ↔ 契约一致性测试（B4）。
//!
//! 每个 `AppError` 变体对外渲染出的 `code` 必须是契约 `Error.code` 枚举里的值；
//! 内部占位 `NOT_IMPLEMENTED` 不得出现在契约，也不得作为对外 code。

use b2b_core::{AppError, FieldError};

const CONTRACT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../contracts/openapi.yaml"
));

/// 取出 `Error.code` 的枚举取值。
fn contract_error_codes() -> Vec<String> {
    let block_start = CONTRACT
        .find("\n    Error:\n")
        .expect("契约必须定义 components.schemas.Error");
    let block = &CONTRACT[block_start..];
    let block_end = block.find("\n    PageMeta:").unwrap_or(block.len());
    let block = &block[..block_end];

    let code_at = block.find("\n        code:").expect("Error 必须定义 code");
    let rest = &block[code_at..];
    let enum_at = rest.find("enum:").expect("Error.code 必须有 enum");
    let rest = &rest[enum_at..];
    let end = rest.find("message:").expect("错误码枚举后必须是 message");

    rest[..end]
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed
                .strip_prefix("- ")
                .map(|code| code.trim().to_owned())
        })
        .collect()
}

fn emitted_codes() -> Vec<&'static str> {
    vec![
        AppError::AuthRequired.code(),
        AppError::InvalidCredentials.code(),
        AppError::RateLimited {
            retry_after_seconds: 60,
        }
        .code(),
        AppError::DbLockTimeout.code(),
        AppError::DbStatementTimeout.code(),
        AppError::Forbidden.code(),
        AppError::IdentityDisabled.code(),
        AppError::CustomerDisabled.code(),
        AppError::NotFound.code(),
        AppError::LastAdmin.code(),
        AppError::Validation(vec![FieldError::new("qty", "库存不足")]).code(),
        AppError::StateConflict {
            current_status: "pending_payment".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        AppError::IdempotencyKeyReused.code(),
        // M2 交易主链九个错误码（契约 Error.code 必须同步收录）
        AppError::StockInsufficient(vec![FieldError::new("items[0]", "缺 5 瓶")]).code(),
        AppError::MinOrderNotMet { gap_cent: 1200 }.code(),
        AppError::CouponUnavailable("未达门槛".to_owned()).code(),
        AppError::CouponDuplicate { coupon_id: 1 }.code(),
        AppError::PaymentAmountMismatch {
            expected_cent: 10_000,
            actual_cent: 9_900,
        }
        .code(),
        AppError::PaymentChannelDisabled {
            payment_method: "online".to_owned(),
        }
        .code(),
        AppError::PaymentChannelRejected {
            channel: "wechat".to_owned(),
        }
        .code(),
        AppError::quote_expired().code(),
        AppError::quote_changed().code(),
        AppError::CancellationNotAllowed {
            current_status: "pending_print".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        // M3 履约新错误码（契约 Error.code 必须同步收录）
        AppError::CollectionExceedsReceivable {
            receivable_cent: 28_000,
            confirmed_cent: 10_000,
            amount_cent: 20_000,
        }
        .code(),
        AppError::CourierUnavailable { courier_id: 1 }.code(),
        AppError::TransferNotAllowed {
            current_status: "delivering".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        AppError::SignQtyMismatch {
            details: vec![FieldError::new("items[0].qty_received", "实收超过订单量")],
        }
        .code(),
        AppError::RecoveryProductDisabled {
            index: 0,
            recovery_product_id: 1,
        }
        .code(),
        AppError::SignNoReceivedQty.code(),
        AppError::RecoveryNotAllowed { index: 0 }.code(),
        AppError::ReturnQtyExceeds {
            details: vec![FieldError::new("items[0].qty_received", "实收超过应退")],
        }
        .code(),
        AppError::RecoveryExceedsPayable {
            receivable_cent: 48_000,
            recovery_cent: 50_000,
        }
        .code(),
        AppError::note_version_void().code(),
        AppError::print_job_inflight().code(),
        // M4 逆向与账务 22 个新错误码（契约 Error.code 必须同步收录）
        AppError::AfterSaleQtyExceeds {
            details: vec![FieldError::new("items[0].qty", "超过可申请数量")],
        }
        .code(),
        AppError::AfterSaleAmountExceeds {
            details: vec![FieldError::new("items[0].refund_cent", "超过可退净额")],
        }
        .code(),
        AppError::AfterSaleWindowExpired.code(),
        AppError::RefundAmountExceeds {
            details: vec![FieldError::new("amount_cent", "超过可退金额")],
        }
        .code(),
        AppError::SupplierDisabled { supplier_id: 1 }.code(),
        AppError::PurchaseOverReceipt {
            details: vec![FieldError::new("items[0].qty_received", "超过待收")],
        }
        .code(),
        AppError::PurchaseReturnQtyExceeded {
            details: vec![FieldError::new("items[0].qty_returned", "超过可退")],
        }
        .code(),
        AppError::PurchaseCancelNotAllowed {
            current_status: "partially_received".to_owned(),
            allowed_actions: vec!["close_purchase".to_owned()],
        }
        .code(),
        AppError::ReceiptAlreadyConfirmed {
            current_status: "confirmed".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        AppError::StockCountBookChanged {
            current_status: "counting".to_owned(),
            allowed_actions: vec!["recount".to_owned()],
        }
        .code(),
        AppError::StockCountDispositionRequired {
            details: vec![FieldError::new("items[0].disposition", "未选择处置方式")],
        }
        .code(),
        AppError::TransferSameWarehouse.code(),
        AppError::TransferQtyExceeded {
            details: vec![FieldError::new("items[0].qty_received", "超过在途")],
        }
        .code(),
        AppError::TransferVarianceAlreadyClosed {
            current_status: "closed".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        AppError::OutboundLossReasonRequired {
            details: vec![FieldError::new("reason", "报损必须填原因")],
        }
        .code(),
        AppError::InvoiceQuotaExceeded {
            details: vec![FieldError::new("amount_cent", "可开额度不足")],
        }
        .code(),
        AppError::InvoiceTitleInvalid {
            details: vec![FieldError::new("tax_no", "企业抬头必须填税号")],
        }
        .code(),
        AppError::InvoiceAlreadyIssued {
            current_status: "issued".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        AppError::InvoiceRedFlushExceeded {
            details: vec![FieldError::new("amount_cent", "超过原开票金额")],
        }
        .code(),
        AppError::InvoiceAttachmentRequired {
            details: vec![FieldError::new("file_id", "登记发票必须上传附件")],
        }
        .code(),
        AppError::SettlementPeriodOverlap {
            current_status: "confirmed".to_owned(),
            allowed_actions: vec![],
        }
        .code(),
        AppError::ReconAmountMismatch {
            details: vec![FieldError::new("closing_balance_cent", "与账本不符")],
        }
        .code(),
        // 配置中心 v4.0 R4.0.2 新增错误码（PaymentIdentityLockTimeout 复用 DB_LOCK_TIMEOUT）
        AppError::MiniCodeInvalid.code(),
        AppError::CallbackSignatureInvalid.code(),
        AppError::CustomerNotApproved.code(),
        AppError::CustomerPayDisabled.code(),
        AppError::MiniPhoneLoginDisabled.code(),
        AppError::InviteNotFound.code(),
        AppError::InviteSceneInvalid.code(),
        AppError::SettingsLegacyWriteRemoved {
            details: vec![FieldError::new(
                "group",
                "payment_fields_require_draft_publish_flow",
            )],
        }
        .code(),
        AppError::RequestFieldUnknown {
            details: vec![FieldError::new("foo", "unknown")],
        }
        .code(),
        AppError::CustomerProfileIncomplete.code(),
        AppError::PaymentOpenidNotBound.code(),
        AppError::PaymentConfigIncomplete {
            details: vec![FieldError::new("wechat_mch_id", "required")],
        }
        .code(),
        AppError::PaymentCapabilityNotReady {
            details: vec![FieldError::new("capability", "not_ready")],
        }
        .code(),
        AppError::CallbackUrlNotCanonical {
            details: vec![FieldError::new("notify_url", "not_canonical")],
        }
        .code(),
        AppError::AttestationInvalid {
            details: vec![FieldError::new("attestations", "invalid")],
        }
        .code(),
        AppError::PlatformKeyInvalid {
            details: vec![FieldError::new("platform_keys", "invalid")],
        }
        .code(),
        AppError::PlatformKeyConflict {
            details: vec![FieldError::new("platform_keys", "conflict")],
        }
        .code(),
        AppError::RetireWindowConfirmRequired.code(),
        AppError::RetireWindowOutOfRange.code(),
        AppError::SsrfBlocked.code(),
        AppError::CallbackPayloadInvalid.code(),
        AppError::CallbackIdentityMismatch.code(),
        AppError::ConfigVersionConflict { current_version: 2 }.code(),
        AppError::DraftRevisionConflict {
            current_draft_revision: 3,
        }
        .code(),
        AppError::PaymentMerchantIdentityLocked {
            details: vec![FieldError::new("wechat_mch_id", "locked")],
        }
        .code(),
        AppError::PaymentIdentityBindingConflict.code(),
        AppError::SunCodeUnavailable.code(),
        AppError::SettingsWriteFenceActive.code(),
        AppError::WechatPhoneUnbound.code(),
        AppError::WechatBindingConflict.code(),
        AppError::PaymentIdentityLockTimeout.code(),
        AppError::NotImplemented("any::facade").code(),
        AppError::Internal("boom".to_owned()).code(),
    ]
}

#[test]
fn every_emitted_error_code_is_in_the_contract() {
    let codes = contract_error_codes();
    assert!(codes.len() >= 20, "契约错误码枚举明显变少：{codes:?}");

    for code in emitted_codes() {
        assert!(
            codes.iter().any(|declared| declared == code),
            "错误码 {code} 不在 contracts/openapi.yaml 的 Error.code 枚举里"
        );
    }
}

#[test]
fn contract_only_error_codes_are_explicitly_whitelisted() {
    let contract = contract_error_codes();
    let mut emitted: Vec<String> = emitted_codes().into_iter().map(str::to_owned).collect();
    emitted.sort();
    emitted.dedup();

    // 仅允许契约预留给尚未落地切片的码；新增“契约有但 AppError 永不产出”的码必须失败。
    const RESERVED_CONTRACT_ONLY: &[&str] = &["COUPON_BATCH_WITHDRAWN"];
    for code in &contract {
        assert!(
            emitted.iter().any(|known| known == code)
                || RESERVED_CONTRACT_ONLY.contains(&code.as_str()),
            "契约错误码 {code} 无 AppError 产出且不在预留白名单内（契约/实现已漂移）"
        );
    }
    for reserved in RESERVED_CONTRACT_ONLY {
        assert!(
            contract.iter().any(|code| code == reserved),
            "预留错误码 {reserved} 已不在契约中，请清理白名单"
        );
    }
}

#[test]
fn internal_placeholder_never_surfaces() {
    let codes = contract_error_codes();

    assert!(codes.iter().any(|code| code == "INTERNAL"));
    assert!(
        !codes.iter().any(|code| code == "NOT_IMPLEMENTED"),
        "内部占位不得进入契约"
    );
    assert_eq!(
        AppError::NotImplemented("any::facade").code(),
        "INTERNAL",
        "占位实现对外必须收敛成 INTERNAL"
    );
    assert_eq!(AppError::Internal("boom".to_owned()).code(), "INTERNAL");
}
