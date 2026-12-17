//! 业务模块层。
//!
//! 分层约定（见仓库根 `AGENTS.md`）：
//! - 每个模块只有一个写入主权，其他模块与 HTTP 层只能通过本层门面访问；
//! - 门面方法签名描述「做什么」，不暴露表名、SQL 或事务细节；
//! - M0 阶段只落门面骨架，方法体统一返回 [`AppError::NotImplemented`]，不写业务逻辑。
//!
//! 模块划分与里程碑归属见 `design/delivery-plan.md` §1；M0 只落 `identity`、`platform`
//! 与两个被主链依赖的写入主权模块 `inventory`、`trade`，其余模块随 M1–M5 增补。

pub mod identity;
pub mod inventory;
pub mod platform;
pub mod trade;

pub use identity::{IdentityFacade, IdentityKind, SessionSnapshot};
pub use inventory::{InventoryFacade, ReservationLine};
pub use platform::PlatformFacade;
pub use trade::{SubmitOrderInput, SubmitOrderLine, TradeFacade};
