//! 适配器层。
//!
//! 只有本层可以接触外部依赖（数据库连接、外部 HTTP、文件系统）。
//! modules 与 workflows 通过门面表达意图，具体 SQL 与连接池细节落在本层。

pub mod pg;
