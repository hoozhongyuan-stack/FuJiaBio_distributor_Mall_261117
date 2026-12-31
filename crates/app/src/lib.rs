//! 应用入口层。
//!
//! 组装顺序：配置（环境变量）→ 适配器（连接池）→ 模块门面 → workflow → 路由。
//! HTTP 处理函数只做协议转换与鉴权入口，不得直接写库存表或跨模块取数（见 `AGENTS.md`）。

pub mod config;
pub mod error;
pub mod mini_wechat;
pub mod monitoring;
pub mod request_id;
pub mod router;
pub mod routes;
pub mod server;
pub mod state;
pub mod telemetry;
pub mod worker;

pub use config::Config;
pub use router::{build_metrics_router, build_router};
pub use state::AppState;
