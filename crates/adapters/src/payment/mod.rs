//! 支付网关实现（M2-08，真实渠道 V4-B）。
//!
//! 只有本层可以接触渠道（外部 IO）。三种实现：
//!
//! - [`LocalGateway`]：本地假签名网关，**只用于开发/测试**（生产装配直接失败）；
//! - [`DisabledGateway`]：未接入渠道，发起支付一律 422 `PAYMENT_CHANNEL_DISABLED`；
//! - [`WechatGateway`]：微信支付 APIv3 公钥模式（下单/查单/回调验签解密），
//!   只能由配置显式开启（`PAYMENT_GATEWAY=wechat`），凭据全部从环境/只读挂载注入。
//!
//! 任何生产凭据都不进仓库（AGENTS.md R9）。

mod dynamic;
mod local;
mod wechat;

pub use dynamic::{DynamicEnvGatewayKind, DynamicPaymentGateway, EnvGatewayKind};
pub use local::{DisabledGateway, LocalGateway, LocalGatewayConfig};
pub use wechat::{
    CALLBACK_TIME_WINDOW_SECS, DEFAULT_API_BASE, HttpRequest, HttpResponse, ReqwestTransport,
    WechatGateway, WechatHttpTransport, WechatpayConfig, load_private_key_from_pem,
};
