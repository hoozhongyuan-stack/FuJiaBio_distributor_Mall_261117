//! 领域基础类型层。
//!
//! 只放与 IO 无关的共享类型：错误与错误码、金额/数量、单号、健康检查结构、状态机基元。
//! 本层不依赖数据库、HTTP 框架与任何具体适配器，供 modules / workflows / adapters / app 共同使用。

pub mod error;
pub mod health;
pub mod id;
pub mod money;
pub mod state_machine;

pub use error::{AppError, FieldError};
pub use health::{Check, CheckStatus, Readiness};
pub use id::DocumentNo;
pub use money::{Money, Quantity};
