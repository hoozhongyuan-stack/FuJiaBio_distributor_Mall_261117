//! 用例编排层。
//!
//! 一个 workflow 对应一个跨模块用例，只做三件事：固定调用顺序、划定事务边界、把模块错误
//! 转成对外错误。禁止在此层出现 SQL、表名与库存字段的直接读写（见 `AGENTS.md`）。

pub mod access_denied;
pub mod actor;
pub mod cart;
pub mod catalog_admin;
pub mod catalog_view;
pub mod customer_admin;
pub mod customer_pricing;
pub mod disable_identity;
pub mod inventory_report;
pub mod issue_document_no;
pub mod login;
pub mod logout;
pub mod mini_login;
pub mod opening_import;
pub mod outbox;
pub mod price_quote;
pub mod quote;
pub mod session_check;
pub mod submit_order;
pub mod update_permissions;
pub mod viewer;
pub mod visit_followup;

pub use access_denied::AccessDeniedWorkflow;
pub use actor::AuditActor;
pub use cart::CartWorkflow;
pub use catalog_admin::CatalogAdminWorkflow;
pub use catalog_view::{
    CartLineView, CartView, CatalogQueryWorkflow, CategoryView, ProductDetailView, ProductSkuView,
    ProductSummaryView, ProductUnitView,
};
pub use customer_admin::{ApplicationOutcome, CustomerAdminWorkflow};
pub use customer_pricing::{CustomerPricingWorkflow, PriceOverview};
pub use disable_identity::{
    DisableIdentityOutcome, DisableIdentityWorkflow, DisableRejection, ensure_disable_allowed,
};
pub use inventory_report::{InventoryReportWorkflow, StockReport};
pub use issue_document_no::{
    DOCUMENT_ISSUE_SCOPE, DocumentNoIssued, IssueDocumentNoRequest, IssueDocumentNoWorkflow,
};
pub use login::{LoginRequest, LoginResult, LoginWorkflow};
pub use logout::LogoutWorkflow;
pub use mini_login::{MiniLoginResult, MiniLoginWorkflow};
pub use opening_import::{ImportOutcome, ImportRowFailure, ImportWorkflow, parse_yuan_cent};
pub use outbox::{EventHandler, OutboxDispatcher, OutboxWorker};
pub use price_quote::PriceQuoteWorkflow;
pub use quote::{CreateQuoteRequest, QuoteWorkflow};
pub use session_check::SessionAuthenticator;
pub use submit_order::{
    SUBMIT_ORDER_SCOPE, SubmitOrderRequest, SubmitOrderResult, SubmitOrderWorkflow,
};
pub use update_permissions::{
    DelegationError, SENSITIVE_PERMISSIONS, UpdatePermissionsOutcome, UpdatePermissionsWorkflow,
    ensure_delegatable,
};
pub use viewer::{PriceAudience, PriceViewer, ViewerResolver};
pub use visit_followup::{NewVisit, VisitWorkflow};
