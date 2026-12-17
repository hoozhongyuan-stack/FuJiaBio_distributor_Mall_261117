//! 用例编排层。
//!
//! 一个 workflow 对应一个跨模块用例，只做三件事：固定调用顺序、划定事务边界、把模块错误
//! 转成对外错误。禁止在此层出现 SQL、表名与库存字段的直接读写（见 `AGENTS.md`）。

pub mod actor;
pub mod disable_identity;
pub mod issue_document_no;
pub mod login;
pub mod logout;
pub mod outbox;
pub mod session_check;
pub mod submit_order;
pub mod update_permissions;

pub use actor::AuditActor;
pub use disable_identity::{DisableIdentityOutcome, DisableIdentityWorkflow};
pub use issue_document_no::{
    DOCUMENT_ISSUE_SCOPE, DocumentNoIssued, IssueDocumentNoRequest, IssueDocumentNoWorkflow,
};
pub use login::{LoginRequest, LoginResult, LoginWorkflow};
pub use logout::LogoutWorkflow;
pub use outbox::{EventHandler, OutboxDispatcher, OutboxWorker};
pub use session_check::SessionAuthenticator;
pub use submit_order::SubmitOrderWorkflow;
pub use update_permissions::{UpdatePermissionsOutcome, UpdatePermissionsWorkflow};
