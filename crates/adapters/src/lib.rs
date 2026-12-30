//! 适配器层。
//!
//! 只有本层可以接触外部依赖（数据库连接、外部 HTTP、文件系统）。
//! modules 与 workflows 通过端口（trait）表达意图，具体 SQL 与连接池细节落在本层；
//! 依赖方向：`adapters → core/modules`，由 `app` 装配，反向依赖一律禁止。

pub mod cost;
pub mod migrate;
pub mod monitoring;
pub mod payment;
pub mod pg;
pub mod repositories;
pub mod stub;
pub mod wechat_auth;
