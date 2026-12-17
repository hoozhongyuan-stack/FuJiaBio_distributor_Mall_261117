//! 用例编排层。
//!
//! 一个 workflow 对应一个跨模块用例，只做三件事：固定调用顺序、划定事务边界、把模块错误
//! 转成对外错误。禁止在此层出现 SQL、表名与库存字段的直接读写（见 `AGENTS.md`）。

pub mod submit_order;

pub use submit_order::SubmitOrderWorkflow;
