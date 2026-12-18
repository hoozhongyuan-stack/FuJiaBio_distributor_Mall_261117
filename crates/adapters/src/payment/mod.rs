//! 支付网关实现（M2-08）。
//!
//! 只有本层可以接触渠道（外部 IO）。M2 只装配**本地网关**（开发/测试）：
//! 真实微信支付公钥模式依赖 V4-A/V4-B 的回调域名与密钥重置，闭环前不接线，
//! 也不允许把任何生产凭据写进仓库（AGENTS.md R9）。
//!
//! 生产环境装配本地网关会直接失败（`b2b-app` 的 `Config::from_env` 拒绝），
//! 因此本地网关不可能在生产链路上「悄悄当成真渠道」用。

mod local;

pub use local::{DisabledGateway, LocalGateway, LocalGatewayConfig};
