//! 仓库实现：模块端口的 PostgreSQL 版本。
//!
//! 每个实现只做两件事：把端口参数转成 SQL、把 SQL 结果转成领域类型。
//! 表名与 SQL 只允许出现在本层（AGENTS.md R1/R2）。

mod document_sequence;
mod orders;
mod platform;
mod reservations;
mod sessions;

pub use document_sequence::PgDocumentSequence;
pub use orders::PgOrders;
pub use platform::{PgAudit, PgIdempotency, PgOutbox, PgRateLimits};
pub use reservations::PgReservations;
pub use sessions::PgSessions;
