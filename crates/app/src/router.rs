//! 路由装配：健康检查（根路径）+ 业务接口（`/api/v1`）+ request_id + 结构化访问日志。
//!
//! 基路径 `/api/v1` 与 `contracts/openapi.yaml` 的 `servers[0].url`、Nginx 的
//! `location /api/v1/`、Vite 的 proxy 三处一致；健康检查故意留在根路径，
//! 便于编排系统与运维直接探测，不受接口版本影响。
//!
//! 未匹配的路径也返回统一错误信封（`code=NOT_FOUND` + `request_id`），
//! 避免出现 axum 默认的纯文本 404 破坏前端错误处理。

use axum::Router;
use axum::extract::Request;
use axum::http::HeaderName;
use axum::middleware::Next;
use axum::routing::{delete, get, patch, post, put};
use b2b_core::AppError;
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::{
    admin, admin_m1, admin_m2, admin_m3, after_sales, agreements, archive, auth, callbacks, cart,
    catalog, customer, dashboard, delivery, documents, finance, fulfillment, health, invoice,
    manual_stock_in, marketing, monitoring, notifications, orders, payments, platform, purchase,
    quotes, refunds, reports, sales, salesman, salesmen, settings, settlement, stock_ops,
};
use crate::state::AppState;

/// 业务接口基路径（改这里要同步契约、Nginx、Vite 与冒烟测试）。
pub const API_PREFIX: &str = "/api/v1";

/// 构造完整路由。
pub fn build_router(state: AppState) -> Router {
    let correlate = HeaderName::from_static(request_id::HEADER);
    // L1：默认不采信客户端编号；只有显式声明「网关注入可信」时才沿用入站值。
    let trust_inbound = state.trust_gateway_request_id;

    let api = Router::new()
        .route("/auth/staff/login", post(auth::staff_login))
        .route("/auth/mini/login", post(customer::mini_login))
        .route("/auth/session", delete(auth::logout))
        .route("/auth/me", get(auth::me))
        // 目录与客户侧（游客可访问的分类/商品/分享）
        .route("/categories", get(catalog::categories))
        .route("/products", get(catalog::products))
        .route("/products/{product_id}", get(catalog::product))
        .route("/warehouses", get(catalog::warehouses))
        .route("/pricing/quote", post(catalog::quote))
        .route("/cart", get(cart::cart))
        .route("/cart/items", post(cart::add_item))
        .route(
            "/cart/items/{item_id}",
            patch(cart::update_item).delete(cart::remove_item),
        )
        // 报价（只算不占）：生成与查询
        .route("/quotes", post(quotes::create))
        .route("/quotes/{quote_id}", get(quotes::get))
        // 订单：提交（幂等键必填）、列表、详情、未支付取消（M2-07）
        .route("/orders", post(orders::create).get(orders::list))
        .route("/orders/{order_no}", get(orders::detail))
        .route("/orders/{order_no}/cancel", post(orders::cancel))
        // 售后申请与审核（M4-02，幂等键必填）：提交/列表/详情/撤回/后台审核
        .route("/orders/{order_no}/after-sales", post(after_sales::create))
        .route("/customers/me/after-sales", get(after_sales::list_mine))
        .route("/after-sales/{after_sale_no}", get(after_sales::detail))
        .route(
            "/after-sales/{after_sale_no}/withdraw",
            post(after_sales::withdraw),
        )
        .route(
            "/after-sales/{after_sale_no}/review",
            post(after_sales::review),
        )
        .route(
            "/after-sales/{after_sale_no}/receive",
            post(after_sales::receive),
        )
        .route("/admin/after-sales", get(after_sales::list_admin))
        // 退款执行（M4-04，幂等键必填）：发起/登记、详情、线下确认、查单、失败重试、后台列表
        .route("/after-sales/{after_sale_no}/refund", post(refunds::create))
        .route("/refunds/{refund_no}", get(refunds::detail))
        .route("/refunds/{refund_no}/confirm", post(refunds::confirm))
        .route("/refunds/{refund_no}/query", post(refunds::query))
        .route("/refunds/{refund_no}/retry", post(refunds::retry))
        .route("/admin/refunds", get(refunds::admin_list))
        // 退款并关单（M4-09 R3）：未出库订单补退剩余金额并整单关闭，幂等键必填
        .route(
            "/orders/{order_no}/refund-and-close",
            post(refunds::refund_and_close),
        )
        // 出库后取消（M3-09，幂等键必填）：创建、查询、撤销
        .route(
            "/orders/{order_no}/cancellations",
            post(orders::create_cancellation),
        )
        .route("/cancellations/{cancel_no}", get(orders::get_cancellation))
        .route(
            "/cancellations/{cancel_no}/withdraw",
            post(orders::withdraw_cancellation),
        )
        // 履约：确认出库（M3-02，幂等键必填）
        .route(
            "/orders/{order_no}/outbound",
            post(fulfillment::confirm_outbound),
        )
        // 履约：送货单建单与打印视图、版本历史与升版次（M3-03）
        .route(
            "/orders/{order_no}/delivery-note",
            post(documents::ensure).get(documents::print_view),
        )
        .route("/delivery-notes/{note_no}", get(documents::history))
        .route(
            "/delivery-notes/{note_no}/reissue",
            post(documents::reissue),
        )
        // 履约：打印任务（M3-04，幂等键必填）
        .route(
            "/delivery-notes/{note_no}/print-jobs",
            post(documents::create_print_job),
        )
        .route(
            "/print-jobs/{job_id}/confirm",
            post(documents::confirm_print_job),
        )
        .route("/print-jobs/{job_id}/fail", post(documents::fail_print_job))
        .route("/print-jobs/batch", post(documents::batch_print_jobs))
        .route("/admin/print-jobs", get(admin_m3::list_print_jobs))
        .route(
            "/admin/print-settings",
            get(admin_m3::get_print_settings).put(admin_m3::update_print_settings),
        )
        .route(
            "/admin/print-settings/test",
            post(admin_m3::test_print_settings),
        )
        // 基础档案（M3-11）：配送员档案、回收商品档案
        .route(
            "/admin/couriers",
            get(admin_m3::list_couriers).post(admin_m3::create_courier),
        )
        .route(
            "/admin/couriers/{courier_id}/status",
            put(admin_m3::set_courier_status),
        )
        .route(
            "/admin/recovery-products",
            get(admin_m3::list_recovery_products).post(admin_m3::create_recovery_product),
        )
        .route(
            "/admin/recovery-products/{product_id}/status",
            put(admin_m3::set_recovery_product_status),
        )
        // 业务员档案（B3/S3）：/admin/salesmen CRUD 与启停
        .route(
            "/admin/salesmen",
            get(salesmen::list_salesmen).post(salesmen::create_salesman),
        )
        .route(
            "/admin/salesmen/{salesman_id}",
            get(salesmen::salesman_detail).put(salesmen::update_salesman),
        )
        .route(
            "/admin/salesmen/{salesman_id}/status",
            put(salesmen::set_salesman_status),
        )
        // 公开店铺信息（B-12）：匿名只读，仅非敏感展示字段
        .route("/shop-info", get(settings::public_shop_info))
        // 协议管理（B3/S10）：后台版本列表/详情/新建/发布/下线 + 小程序匿名读取
        .route("/agreements/{code}", get(agreements::public_agreement))
        .route("/admin/agreements", get(agreements::list_agreements))
        .route(
            "/admin/agreements/{code}",
            get(agreements::agreement_detail),
        )
        .route(
            "/admin/agreements/{code}/versions",
            get(agreements::list_agreement_versions).post(agreements::create_agreement_version),
        )
        .route(
            "/admin/agreements/{code}/versions/{version_no}",
            get(agreements::agreement_version_detail),
        )
        .route(
            "/admin/agreements/{code}/versions/{version_no}/publish",
            post(agreements::publish_agreement_version),
        )
        .route(
            "/admin/agreements/{code}/versions/{version_no}/offline",
            post(agreements::offline_agreement_version),
        )
        // 财务（M3-10）：代收交款确认/列表、纸质回单聚合/明细/交回登记
        .route(
            "/admin/cash-collections",
            get(finance::list_cash_collections),
        )
        .route(
            "/cash-collections/{task_no}/confirm",
            post(finance::confirm_collection),
        )
        .route("/admin/paper-receipts", get(finance::list_paper_receipts))
        .route("/paper-receipts", get(finance::list_paper_receipts_legacy))
        .route(
            "/paper-receipts/batch-confirm",
            post(finance::batch_confirm_paper_receipts),
        )
        .route(
            "/paper-receipts/{note_no}",
            get(finance::paper_receipt_detail),
        )
        .route(
            "/paper-receipts/{receipt_id}/receive",
            post(finance::receive_paper_receipt),
        )
        // 财务只读视图（B2/S11/S12）：差异核对登记 / 销售收款 / 回收记录
        .route(
            "/admin/finance/variance-register",
            get(finance::variance_register),
        )
        .route(
            "/admin/finance/sales-receipts",
            get(finance::sales_receipts),
        )
        .route(
            "/admin/finance/recovery-records",
            get(finance::recovery_records),
        )
        // 履约：配送任务（M3-05，幂等键必填）
        .route(
            "/admin/delivery-tasks/batch-assign",
            post(delivery::batch_assign),
        )
        .route("/delivery-tasks/{task_no}/publish", post(delivery::publish))
        .route(
            "/delivery-tasks/{task_no}/unpublish",
            post(delivery::unpublish),
        )
        .route("/delivery-tasks/{task_no}/assign", post(delivery::assign))
        .route("/delivery-tasks/{task_no}/grab", post(delivery::grab))
        .route("/delivery-tasks/{task_no}/start", post(delivery::start))
        // 履约：异常重派 / 整单拒收（M3-08，幂等键必填）
        .route("/delivery-tasks/{task_no}/reject", post(delivery::reject))
        // 履约：退货入库单查询与验收（M3-08 拒收退回；M3-09 扩展取消/少货，幂等键必填）
        .route(
            "/return-inbounds/{inbound_no}",
            get(fulfillment::get_return_inbound),
        )
        .route(
            "/return-inbounds/{inbound_no}/accept",
            post(fulfillment::accept_return),
        )
        // 履约：签收试算与签收（M3-07，签收幂等键必填）
        .route(
            "/delivery-tasks/{task_no}/sign-preview",
            post(delivery::sign_preview),
        )
        .route("/delivery-tasks/{task_no}/sign", post(delivery::sign))
        .route(
            "/delivery-tasks/{task_no}/transfer-requests",
            post(delivery::create_transfer),
        )
        .route(
            "/transfer-requests/{request_id}/accept",
            post(delivery::accept_transfer),
        )
        .route(
            "/transfer-requests/{request_id}/reject",
            post(delivery::reject_transfer),
        )
        .route("/delivery-tasks", get(delivery::list))
        .route("/delivery-tasks/{task_no}", get(delivery::detail))
        .route(
            "/delivery-tasks/{task_no}/pool-detail",
            get(delivery::pool_detail),
        )
        .route("/couriers/me/delivery-fees", get(delivery::delivery_fees))
        .route(
            "/couriers/me/cash-collections",
            get(delivery::cash_collections),
        )
        .route(
            "/couriers/me/transfer-requests",
            get(delivery::incoming_transfers),
        )
        .route("/admin/delivery-tasks", get(delivery::admin_list))
        .route(
            "/admin/delivery-tasks/{task_no}",
            get(delivery::admin_detail),
        )
        // 支付：发起（幂等键必填）、查询、查单（M2-09）
        .route("/orders/{order_no}/payments", post(payments::create))
        .route("/payments/{payment_no}", get(payments::get))
        .route("/payments/{payment_no}/sync", post(payments::sync))
        // 渠道回调：无会话，安全边界是验签
        .route(
            "/callbacks/wechatpay/order",
            post(callbacks::wechatpay_order),
        )
        .route(
            "/callbacks/wechatpay/refund",
            post(callbacks::wechatpay_refund),
        )
        // 后台订单列表与 COD 超期提醒（M2-07/M2-10）
        .route("/admin/orders", get(admin_m2::list_orders))
        // 营销：我的券、自领、后台券配置（M2-12/13）
        .route("/customers/me/coupons", get(marketing::my_coupons))
        // V2-B-05 常购清单：客户本人历史订单聚合（只读）
        .route(
            "/customers/me/frequent-products",
            get(orders::frequent_products),
        )
        .route("/coupons", get(marketing::claimable_coupons))
        .route("/coupons/{coupon_id}/claim", post(marketing::claim))
        .route(
            "/admin/coupons",
            get(marketing::admin_list).post(marketing::admin_create),
        )
        .route(
            "/admin/coupons/{coupon_id}/status",
            put(marketing::admin_change_status),
        )
        .route(
            "/admin/coupon-batches",
            get(marketing::admin_batch_list).post(marketing::admin_batch_create),
        )
        .route(
            "/admin/coupon-batches/preview",
            post(marketing::admin_batch_preview),
        )
        .route(
            "/admin/coupon-batches/{batch_no}",
            get(marketing::admin_batch_detail),
        )
        .route(
            "/coupon-batches/{batch_no}/withdraw",
            post(marketing::admin_batch_withdraw),
        )
        // 营销装修（M5-01）：微页面与版本 / Banner / 导航 / 弹窗
        .route(
            "/admin/pages",
            get(marketing::admin_pages_list).post(marketing::admin_pages_create),
        )
        .route(
            "/admin/pages/{page_id}",
            get(marketing::admin_pages_detail).put(marketing::admin_pages_save_draft),
        )
        .route(
            "/admin/pages/{page_id}/publish",
            post(marketing::admin_pages_publish),
        )
        .route(
            "/admin/pages/{page_id}/rollback",
            post(marketing::admin_pages_rollback),
        )
        .route(
            "/admin/pages/{page_id}/offline",
            post(marketing::admin_pages_offline),
        )
        .route(
            "/admin/banners",
            get(marketing::admin_banners_list).post(marketing::admin_banners_create),
        )
        .route(
            "/admin/banners/{slot_id}",
            get(marketing::admin_banners_detail).put(marketing::admin_banners_update),
        )
        .route(
            "/admin/banners/{slot_id}/status",
            post(marketing::admin_banners_status),
        )
        .route(
            "/admin/nav-items",
            get(marketing::admin_nav_items_list).post(marketing::admin_nav_items_create),
        )
        .route(
            "/admin/nav-items/{slot_id}",
            get(marketing::admin_nav_items_detail).put(marketing::admin_nav_items_update),
        )
        .route(
            "/admin/nav-items/{slot_id}/status",
            post(marketing::admin_nav_items_status),
        )
        .route(
            "/admin/popup-ads",
            get(marketing::admin_popup_ads_list).post(marketing::admin_popup_ads_create),
        )
        .route(
            "/admin/popup-ads/{slot_id}",
            get(marketing::admin_popup_ads_detail).put(marketing::admin_popup_ads_update),
        )
        .route(
            "/admin/popup-ads/{slot_id}/status",
            post(marketing::admin_popup_ads_status),
        )
        .route(
            "/admin/notices",
            get(marketing::admin_notices_list).post(marketing::admin_notices_create),
        )
        .route(
            "/admin/notices/{slot_id}",
            get(marketing::admin_notices_detail).put(marketing::admin_notices_update),
        )
        .route(
            "/admin/notices/{slot_id}/status",
            post(marketing::admin_notices_status),
        )
        // 营销素材（M5-02/S9）：公开文件上传（原始字节，5 MiB 上限）+ CRUD；写 material.manage，
        // 读 material.manage 或装修引用侧 marketing.decorate（R12 全店）
        .route(
            "/admin/materials",
            get(marketing::admin_materials_list)
                .post(marketing::admin_materials_create)
                .layer(axum::extract::DefaultBodyLimit::max(
                    marketing::MATERIAL_UPLOAD_BODY_LIMIT,
                )),
        )
        .route(
            "/admin/materials/{material_id}",
            get(marketing::admin_materials_detail)
                .put(marketing::admin_materials_update)
                .delete(marketing::admin_materials_delete),
        )
        // S9：素材分组（写 material.manage；删组仅解绑不删素材）
        .route(
            "/admin/material-groups",
            get(marketing::admin_material_groups_list)
                .post(marketing::admin_material_groups_create),
        )
        .route(
            "/admin/material-groups/{id}",
            put(marketing::admin_material_groups_update)
                .delete(marketing::admin_material_groups_delete),
        )
        // 小程序营销展示（M5-02）：客户会话读取已发布配置
        .route("/home-layout", get(marketing::public_home_layout))
        .route("/pages/{slug}", get(marketing::public_page))
        // M5-03：通知中心与订阅（客户本人）+ 后台模板/开关/重发（notification.manage，R12 全店）
        .route(
            "/customers/me/notifications",
            get(notifications::customer_notifications),
        )
        .route(
            "/customers/me/notifications/{notification_id}/read",
            post(notifications::customer_notification_read),
        )
        .route(
            "/customers/me/subscription-preferences",
            get(notifications::customer_preferences)
                .post(notifications::customer_preference_update),
        )
        .route(
            "/admin/notification-templates",
            get(notifications::admin_templates_list).post(notifications::admin_templates_upsert),
        )
        .route(
            "/admin/notification-templates/{node}",
            put(notifications::admin_template_update),
        )
        .route(
            "/admin/notification-settings",
            get(notifications::admin_settings_get).put(notifications::admin_settings_update),
        )
        .route(
            "/admin/notifications/{notification_id}/resend",
            post(notifications::admin_notification_resend),
        )
        // M5-04：经营报表与异步导出（report.view / report.manage / export.execute）
        .route("/admin/reports/daily-orders", get(reports::daily_orders))
        .route("/admin/reports/daily-stock", get(reports::daily_stock))
        .route("/admin/reports/rebuild", post(reports::rebuild))
        .route(
            "/admin/reports/snapshots",
            get(reports::snapshots_list).post(reports::snapshots_confirm),
        )
        .route(
            "/admin/export-jobs",
            get(reports::export_jobs_list).post(reports::export_jobs_create),
        )
        .route(
            "/admin/export-jobs/{job_no}",
            get(reports::export_jobs_detail),
        )
        .route(
            "/admin/export-jobs/{job_no}/retry",
            post(reports::export_jobs_retry),
        )
        // M5-05：归档冷表与工作台（archive.manage / archive.view；dashboard 按模块权限裁剪）
        .route(
            "/admin/archive-batches",
            get(archive::list_batches).post(archive::create_batch),
        )
        .route("/admin/archive-batches/{batch_no}", get(archive::get_batch))
        .route(
            "/admin/archive-batches/{batch_no}/cancel",
            post(archive::cancel_batch),
        )
        .route("/admin/archive-orders", get(archive::archived_orders))
        .route("/admin/archive-stock", get(archive::archived_stock))
        .route("/admin/dashboard", get(dashboard::summary))
        .route("/customers/me", get(customer::me))
        .route(
            "/customers/me/payment-methods",
            get(customer::my_payment_methods),
        )
        .route(
            "/customers/applications",
            post(customer::submit_application),
        )
        .route(
            "/customers/me/addresses",
            get(customer::addresses).post(customer::create_address),
        )
        .route(
            "/customers/me/addresses/{address_id}",
            put(customer::update_address).delete(customer::delete_address),
        )
        .route(
            "/customers/me/addresses/{address_id}/default",
            post(customer::set_default_address),
        )
        .route("/invites/{token}/resolve", post(customer::resolve_invite))
        // 后台客户与定价
        .route(
            "/admin/customer-levels",
            get(admin_m1::list_levels).post(admin_m1::upsert_level),
        )
        .route("/admin/customers", get(admin_m1::list_customers))
        .route(
            "/admin/customers/{customer_id}",
            get(admin_m1::customer_detail).put(admin_m1::update_customer),
        )
        .route(
            "/admin/customers/{customer_id}/status",
            post(admin_m1::set_customer_status),
        )
        .route(
            "/admin/customers/{customer_id}/level",
            put(admin_m1::set_customer_level),
        )
        .route("/admin/customers/stats", get(admin_m1::customer_stats))
        .route(
            "/admin/customers/payment-methods",
            put(admin_m1::replace_payment_methods),
        )
        .route(
            "/admin/customers/{customer_id}/review",
            post(admin_m1::review_customer),
        )
        .route(
            "/admin/customers/{customer_id}/transfer",
            post(admin_m1::transfer_customer),
        )
        .route(
            "/admin/customers/{customer_id}/ownership-changes",
            get(admin_m1::ownership_changes),
        )
        .route(
            "/admin/customers/{customer_id}/payment-methods",
            get(admin_m1::customer_payment_methods),
        )
        .route(
            "/admin/customers/{customer_id}/prices",
            get(admin_m1::price_overview).put(admin_m1::set_customer_price),
        )
        .route(
            "/admin/customers/{customer_id}/prices/{sku_unit_id}",
            delete(admin_m1::clear_customer_price),
        )
        .route(
            "/admin/customers/{customer_id}/prices/bulk-preview",
            post(admin_m1::bulk_preview),
        )
        .route(
            "/admin/customers/{customer_id}/prices/bulk-apply",
            post(admin_m1::bulk_apply),
        )
        // 后台目录与库存（B2/S2：分类 CRUD、商品读写与批量上下架）
        .route(
            "/admin/categories",
            get(admin_m1::list_categories).post(admin_m1::create_category),
        )
        .route(
            "/admin/categories/{category_id}",
            put(admin_m1::update_category).delete(admin_m1::delete_category),
        )
        .route(
            "/admin/products",
            get(admin_m1::list_products).post(admin_m1::create_product),
        )
        .route(
            "/admin/products/batch-status",
            post(admin_m1::batch_product_status),
        )
        .route(
            "/admin/products/{product_id}",
            get(admin_m1::product_detail).put(admin_m1::update_product),
        )
        .route(
            "/admin/products/{product_id}/status",
            put(admin_m1::set_product_status),
        )
        .route(
            "/admin/sku-units/{sku_unit_id}/level-prices/{level_id}",
            put(admin_m1::set_level_price),
        )
        .route("/admin/inventory/stock", get(admin_m1::stock_report))
        // 期初导入
        .route("/admin/imports", post(admin_m1::run_import))
        .route("/admin/imports/{batch_no}", get(admin_m1::import_detail))
        .route(
            "/admin/imports/{batch_no}/failed-rows.csv",
            get(admin_m1::failed_rows_csv),
        )
        // 业务员
        .route("/sales/invites", post(sales::create_invite))
        .route(
            "/sales/invites/{token}/resolve",
            post(sales::resolve_invite),
        )
        .route(
            "/sales/visits",
            get(sales::list_visits).post(sales::create_visit),
        )
        .route(
            "/sales/follow-ups",
            get(sales::list_follow_ups).post(sales::create_follow_up),
        )
        .route("/salesman/commission", get(salesman::commission))
        .route("/salesman/performance", get(salesman::performance))
        .route(
            "/admin/identities/{identity_id}/disable",
            post(admin::disable_identity),
        )
        .route(
            "/admin/permission-groups",
            get(admin::list_permission_groups),
        )
        .route(
            "/admin/permission-groups/{group_id}",
            get(admin::permission_group_detail),
        )
        .route(
            "/admin/permission-groups/{group_id}/permissions",
            put(admin::update_permissions),
        )
        // 操作日志（B2/S18：仅 audit.view）
        .route("/admin/audit-logs", get(admin::list_audit_logs))
        .route("/admin/audit-logs/{id}", get(admin::audit_log_detail))
        .route(
            "/platform/document-numbers",
            post(platform::issue_document_no),
        )
        // 发票与附件（M4-05）
        .route(
            "/customers/me/invoice-titles",
            get(invoice::list_titles).post(invoice::create_title),
        )
        .route(
            "/customers/me/invoice-titles/{title_id}",
            put(invoice::update_title).delete(invoice::delete_title),
        )
        .route(
            "/orders/{order_no}/invoice-applications",
            post(invoice::create_application),
        )
        .route(
            "/customers/me/invoice-applications",
            get(invoice::list_my_applications),
        )
        .route(
            "/invoice-applications/{application_no}",
            get(invoice::application_detail),
        )
        .route(
            "/admin/invoice-applications",
            get(invoice::list_admin_applications),
        )
        .route(
            "/admin/invoice-applications/{application_no}/review",
            post(invoice::review_application),
        )
        .route(
            "/invoice-applications/{application_no}/issue",
            post(invoice::issue_invoice),
        )
        .route("/invoices/{invoice_no}", get(invoice::invoice_detail))
        .route(
            "/invoices/{invoice_no}/red-flush",
            post(invoice::red_flush_invoice),
        )
        .route("/admin/invoices", get(invoice::list_admin_invoices))
        // 结算与对账（M4-06）：提成与配送费两项授权严格分离，导出为独立授权项
        .route("/admin/commission/items", get(settlement::commission_items))
        .route(
            "/admin/commission/settlements",
            get(settlement::commission_settlements).post(settlement::create_commission_settlement),
        )
        .route(
            "/admin/commission/settlements/export",
            get(settlement::export_commission_settlements),
        )
        .route(
            "/admin/commission/settlements/{settlement_no}",
            get(settlement::commission_detail),
        )
        .route(
            "/admin/commission/settlements/{settlement_no}/confirm",
            post(settlement::confirm_commission),
        )
        .route(
            "/admin/commission/settlements/{settlement_no}/pay",
            post(settlement::pay_commission),
        )
        .route(
            "/admin/commission/settlements/{settlement_no}/void",
            post(settlement::void_commission),
        )
        .route(
            "/admin/delivery-fee/items",
            get(settlement::delivery_fee_items),
        )
        .route(
            "/admin/delivery-fee/settlements",
            get(settlement::delivery_fee_settlements)
                .post(settlement::create_delivery_fee_settlement),
        )
        .route(
            "/admin/delivery-fee/settlements/export",
            get(settlement::export_delivery_fee_settlements),
        )
        .route(
            "/admin/delivery-fee/settlements/{settlement_no}",
            get(settlement::delivery_fee_detail),
        )
        .route(
            "/admin/delivery-fee/settlements/{settlement_no}/confirm",
            post(settlement::confirm_delivery_fee),
        )
        .route(
            "/admin/delivery-fee/settlements/{settlement_no}/pay",
            post(settlement::pay_delivery_fee),
        )
        .route(
            "/admin/delivery-fee/settlements/{settlement_no}/void",
            post(settlement::void_delivery_fee),
        )
        .route(
            "/admin/reconciliations/customers",
            get(settlement::customer_reconciliation),
        )
        .route(
            "/admin/reconciliations/couriers",
            get(settlement::courier_reconciliation),
        )
        // 采购与供应商（M4-07）：档案 / 采购单 / 入库 / 退货 / 付款 / 期间对账 / 往来对账
        .route(
            "/admin/suppliers",
            get(purchase::list_suppliers).post(purchase::create_supplier),
        )
        .route(
            "/admin/suppliers/{supplier_id}",
            put(purchase::update_supplier),
        )
        .route(
            "/admin/suppliers/{supplier_id}/status",
            put(purchase::set_supplier_status),
        )
        .route(
            "/admin/suppliers/{supplier_id}/ledger",
            get(purchase::supplier_ledger),
        )
        .route(
            "/admin/purchase-orders",
            get(purchase::list_purchase_orders).post(purchase::create_purchase_order),
        )
        .route(
            "/admin/purchase-orders/{po_no}",
            get(purchase::purchase_order_detail),
        )
        .route(
            "/admin/purchase-orders/{po_no}/submit",
            post(purchase::submit_purchase_order),
        )
        .route(
            "/admin/purchase-orders/{po_no}/close",
            post(purchase::close_purchase_order),
        )
        .route(
            "/admin/purchase-orders/{po_no}/cancel",
            post(purchase::cancel_purchase_order),
        )
        .route(
            "/admin/purchase-receipts",
            get(purchase::list_purchase_receipts).post(purchase::create_purchase_receipt),
        )
        .route(
            "/admin/purchase-receipts/{receipt_no}",
            get(purchase::purchase_receipt_detail),
        )
        .route(
            "/admin/purchase-receipts/{receipt_no}/confirm",
            post(purchase::confirm_purchase_receipt),
        )
        .route(
            "/admin/purchase-returns",
            get(purchase::list_purchase_returns).post(purchase::create_purchase_return),
        )
        .route(
            "/admin/purchase-returns/{return_no}",
            get(purchase::purchase_return_detail),
        )
        .route(
            "/admin/purchase-returns/{return_no}/confirm",
            post(purchase::confirm_purchase_return),
        )
        .route(
            "/admin/supplier-payments",
            get(purchase::list_supplier_payments).post(purchase::create_supplier_payment),
        )
        .route(
            "/admin/supplier-payments/{payment_no}/confirm",
            post(purchase::confirm_supplier_payment),
        )
        .route(
            "/admin/supplier-settlements",
            get(purchase::list_supplier_settlements).post(purchase::create_supplier_settlement),
        )
        .route(
            "/admin/supplier-settlements/{settlement_id}/confirm",
            post(purchase::confirm_supplier_settlement),
        )
        .route(
            "/admin/supplier-settlements/{settlement_id}/void",
            post(purchase::void_supplier_settlement),
        )
        .route(
            "/admin/reconciliations/suppliers",
            get(purchase::supplier_reconciliation),
        )
        // 库存作业（M4-08）：盘点 / 缺货工单 / 调拨 / 报损与其他出库 / 损耗指标
        .route(
            "/admin/stock-counts",
            get(stock_ops::list_stock_counts).post(stock_ops::create_stock_count),
        )
        .route(
            "/admin/stock-counts/{count_no}",
            get(stock_ops::stock_count_detail),
        )
        .route(
            "/admin/stock-counts/{count_no}/start",
            post(stock_ops::start_stock_count),
        )
        .route(
            "/admin/stock-counts/{count_no}/count",
            post(stock_ops::record_count),
        )
        .route(
            "/admin/stock-counts/{count_no}/confirm",
            post(stock_ops::confirm_stock_count),
        )
        .route(
            "/admin/stock-shortage-tickets",
            get(stock_ops::list_shortage_tickets),
        )
        .route(
            "/admin/stock-shortage-tickets/{ticket_id}/action",
            post(stock_ops::shortage_ticket_action),
        )
        .route(
            "/admin/transfers",
            get(stock_ops::list_transfers).post(stock_ops::create_transfer),
        )
        .route(
            "/admin/transfers/in-transit",
            get(stock_ops::list_in_transit),
        )
        .route(
            "/admin/transfers/{transfer_no}",
            get(stock_ops::transfer_detail),
        )
        .route(
            "/admin/transfers/{transfer_no}/confirm-out",
            post(stock_ops::confirm_transfer_out),
        )
        .route(
            "/admin/transfers/{transfer_no}/receive",
            post(stock_ops::receive_transfer),
        )
        .route(
            "/admin/transfers/{transfer_no}/variances",
            post(stock_ops::close_transfer_variance),
        )
        .route(
            "/admin/stock-outbounds",
            get(stock_ops::list_stock_outbounds).post(stock_ops::create_stock_outbound),
        )
        .route(
            "/admin/stock-outbounds/{outbound_no}",
            get(stock_ops::stock_outbound_detail),
        )
        .route(
            "/admin/stock-outbounds/{outbound_no}/confirm",
            post(stock_ops::confirm_stock_outbound),
        )
        .route("/admin/loss-summary", get(stock_ops::loss_summary))
        // 手工入库单（B3/S13）：建单/确认 stock.operate，列表/详情 purchase.view
        .route(
            "/admin/manual-stock-ins",
            get(manual_stock_in::list_manual_stock_ins)
                .post(manual_stock_in::create_manual_stock_in),
        )
        .route(
            "/admin/manual-stock-ins/{doc_no}",
            get(manual_stock_in::manual_stock_in_detail),
        )
        .route(
            "/admin/manual-stock-ins/{doc_no}/confirm",
            post(manual_stock_in::confirm_manual_stock_in),
        )
        .route(
            "/files",
            post(invoice::upload_file).layer(axum::extract::DefaultBodyLimit::max(
                invoice::UPLOAD_BODY_LIMIT,
            )),
        )
        .route("/files/{file_id}", get(invoice::download_file));

    // 配置中心路由组：统一挂载 F1/F2 写栅栏与 E0-1/E0-2 最前置收口中间件。
    let settings_router = Router::new()
        .route(
            "/admin/settings/shop",
            get(settings::get_shop_settings).put(settings::update_shop_settings),
        )
        .route(
            "/admin/settings/miniprogram",
            get(settings::get_miniprogram_settings).put(settings::e0_removed_put_placeholder),
        )
        .route(
            "/admin/settings/map",
            get(settings::get_map_settings).put(settings::e0_removed_put_placeholder),
        )
        .route("/admin/settings/state", get(settings::get_state))
        .route(
            "/admin/settings/capabilities",
            get(settings::get_capabilities),
        )
        .route(
            "/admin/settings/drafts/{group}",
            get(settings::get_draft).put(settings::save_draft),
        )
        .route(
            "/admin/settings/drafts/{group}/revisions",
            get(settings::list_group_revisions),
        )
        .route(
            "/admin/settings/drafts/{group}/discard",
            post(settings::discard_draft),
        )
        .route(
            "/admin/settings/drafts/{group}/rollback",
            post(settings::rollback_draft),
        )
        .route("/admin/settings/publish", post(settings::publish))
        .route(
            "/admin/settings/shop/revert-env",
            post(settings::revert_env),
        )
        .route("/admin/settings/reload", post(settings::reload_snapshot))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            settings::settings_gate_guard,
        ));

    Router::new()
        .route("/health/live", get(health::live))
        .route("/health/ready", get(health::ready))
        .nest(API_PREFIX, api.merge(settings_router))
        .fallback(not_found)
        .layer(TraceLayer::new_for_http())
        .layer(axum::middleware::from_fn(
            move |request: Request, next: Next| {
                let header = correlate.clone();
                async move { request_id::attach_with(header, trust_inbound, request, next).await }
            },
        ))
        .with_state(state)
}

/// 独立 metrics 监听路由（默认只绑定回环地址；不挂到主业务路由/Nginx 公网入口）。
pub fn build_metrics_router(state: AppState) -> Router {
    Router::new()
        .route("/metrics", get(monitoring::metrics))
        .with_state(state)
}

async fn not_found() -> ApiError {
    ApiError(AppError::NotFound)
}
