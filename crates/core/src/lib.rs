//! 领域基础类型层。
//!
//! 只放与 IO 无关的共享类型：错误与错误码、标识与单号、金额/数量、健康检查结构、状态机基元。
//! 本层不依赖数据库、HTTP 框架与任何具体适配器，供 modules / workflows / adapters / app 共同使用。
//!
//! 主键约定：数据库主键一律 `bigint`，代码里用 [`id`] 中的 newtype 承载，业务实体不使用 `Uuid`；
//! `uuid` 仅用于 HTTP 的 `request_id`（由 tower-http 的 `MakeRequestUuid` 生成）。

pub mod auth;
pub mod clock;
pub mod coupon;
pub mod error;
pub mod health;
pub mod id;
pub mod money;
pub mod observability;
pub mod pagination;
pub mod ports;
pub mod pricing;
pub mod quote;
pub mod secrets;
pub mod settings_config;
pub mod state_machine;

pub use clock::{Clock, MockClock, ShopTimeZone, SystemClock};
pub use coupon::{
    AppliedCoupon, CouponCandidate, CouponLine, CouponRefundPlan, DiscountPlan, OrderCouponRow,
    RejectedCoupon, plan_coupon_refund, plan_discount,
};
pub use error::{AppError, FieldError};
pub use health::{Check, CheckStatus, Readiness};
pub use id::{
    CategoryId, CustomerId, CustomerLevelId, DeliveryTaskId, DocumentNo, FileId, IdentityId,
    ImportBatchId, OrderId, OrderItemId, OutboxEventId, PaymentId, ProductId, QuoteId, SessionId,
    SkuId, SkuUnitId, UserId, WarehouseId,
};
pub use money::{Money, Quantity};
pub use ports::{
    BoxFuture, ChannelNotification, ChannelNotificationHeaders, ChannelPaymentState,
    ChannelQueryResult, ChannelRefundNotification, ChannelRefundResult, ChannelRefundState,
    FundsTx, PaymentGateway, PrepayParams, PrepayRequest, RefundRequest, TransactionHandle,
    UnitOfWork,
};
pub use pricing::{BulkPriceMode, PriceSource, ResolvedPrice};
pub use quote::{QUOTE_TTL_MINUTES, quote_version_hash};
pub use secrets::{EncryptedSecret, SecretCipher, mask_secret};
