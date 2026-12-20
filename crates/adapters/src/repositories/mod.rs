//! 仓库实现：模块端口的 PostgreSQL 版本。
//!
//! 每个实现只做两件事：把端口参数转成 SQL、把 SQL 结果转成领域类型。
//! 表名与 SQL 只允许出现在本层（AGENTS.md R1/R2）。

mod after_sales;
mod cancellations;
mod cart;
mod cash_collections;
mod catalog;
mod coupons;
mod couriers;
mod customers;
mod delivery_notes;
mod delivery_tasks;
mod document_sequence;
mod imports;
mod invoices;
mod notifications;
mod opening_stock;
mod orders;
mod outbounds;
mod paper_receipts;
mod payments;
mod platform;
mod pricing;
mod print_jobs;
mod quotes;
mod recovery_products;
mod refunds;
mod reservations;
mod return_inbounds;
mod sessions;
mod settlements;
mod sign_records;
mod transfer_requests;

pub use after_sales::PgAfterSales;
pub use cancellations::PgCancellations;
pub use cart::PgCarts;
pub use cash_collections::PgCashCollections;
pub use catalog::PgCatalog;
pub use coupons::PgCoupons;
pub use couriers::PgCouriers;
pub use customers::PgCustomers;
pub use delivery_notes::PgDeliveryNotes;
pub use delivery_tasks::PgDeliveryTasks;
pub use document_sequence::PgDocumentSequence;
pub use imports::PgImports;
pub use invoices::PgInvoices;
pub use notifications::PgNotifications;
pub use opening_stock::PgOpeningStock;
pub use orders::PgOrders;
pub use outbounds::PgOutbounds;
pub use paper_receipts::PgPaperReceipts;
pub use payments::PgPayments;
pub use platform::{PgAudit, PgIdempotency, PgOutbox, PgRateLimits};
pub use pricing::PgPricing;
pub use print_jobs::PgPrintJobs;
pub use quotes::PgQuotes;
pub use recovery_products::PgRecoveryProducts;
pub use refunds::PgRefunds;
pub use reservations::PgReservations;
pub use return_inbounds::PgReturnInbounds;
pub use sessions::PgSessions;
pub use settlements::PgSettlements;
pub use sign_records::PgSigns;
pub use transfer_requests::PgTransferRequests;
