//! 标识与单据编号。
//!
//! 两类东西放这里：
//!
//! 1. **主键标识**：数据库主键一律 `bigint`（`GENERATED ALWAYS AS IDENTITY`），
//!    因此代码里用 `i64` newtype 承载，禁止用 `Uuid` 表示业务实体 id
//!    （`uuid` 只用于 `request_id`）。newtype 只做类型区分，不做 IO 与校验。
//! 2. **单据编号** [`DocumentNo`]：`<前缀 2 位大写><业务日期 YYYYMMDD><流水>`，
//!    流水默认 4 位，超过 9999 自然扩展为 5 位，不截断、不回绕
//!    （`design/state-machines.md` 与 0001_init.sql 中 `next_document_no` 的既定行为）。

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// 主键标识 newtype：`i64` 一一对应数据库 `bigint`。
///
/// 只做类型区分（防止 `OrderId` 与 `SkuId` 混用），不带 IO、不做合法性校验；
/// 合法性由数据库主键约束与写入主权模块保证。
macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(i64);

        impl $name {
            #[must_use]
            pub const fn new(value: i64) -> Self {
                Self(value)
            }

            #[must_use]
            pub const fn get(self) -> i64 {
                self.0
            }
        }

        impl From<i64> for $name {
            fn from(value: i64) -> Self {
                Self(value)
            }
        }

        impl From<$name> for i64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_type!(
    /// 账号 id（`users.id`）。一个账号可挂多个身份。
    UserId
);
id_type!(
    /// 身份 id（`identities.id`）。权限、版本、单据归属都按身份维度。
    IdentityId
);
id_type!(
    /// 会话 id（`sessions.id`）。
    SessionId
);
id_type!(
    /// 客户档案 id（`customers.id`）。
    CustomerId
);
id_type!(
    /// 商品 id（`products.id`）。
    ProductId
);
id_type!(
    /// SKU id（`skus.id`）。
    SkuId
);
id_type!(
    /// 销售单位 id（`sku_units.id`）。
    SkuUnitId
);
id_type!(
    /// 商品分类 id（`categories.id`）。
    CategoryId
);
id_type!(
    /// 客户等级 id（`customer_levels.id`）。
    CustomerLevelId
);
id_type!(
    /// 文件 id（`files.id`）：拜访照片等统一走文件存储接口。
    FileId
);
id_type!(
    /// 导入批次 id（`import_batches.id`）。
    ImportBatchId
);
id_type!(
    /// 仓库 id（`warehouses.id`）。
    WarehouseId
);
id_type!(
    /// 报价 id（`quotes.id`）。
    QuoteId
);
id_type!(
    /// 订单 id（`orders.id`）。库存预留与状态流水都以它为外键。
    OrderId
);
id_type!(
    /// 订单行 id（`order_items.id`）。
    OrderItemId
);
id_type!(
    /// 支付单 id（`payments.id`）。
    PaymentId
);
id_type!(
    /// 配送任务 id（`delivery_tasks.id`）。
    DeliveryTaskId
);
id_type!(
    /// 自增事件 id（`outbox_events.id`）。
    OutboxEventId
);

/// 已校验格式的单据编号。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DocumentNo(String);

impl DocumentNo {
    /// 解析并校验编号格式。
    ///
    /// 合法示例：`XS202612150001`（4 位流水）、`TS2026121610000`（第 10000 笔，5 位流水）。
    pub fn parse(raw: impl Into<String>) -> Result<Self, InvalidDocumentNo> {
        let raw = raw.into();
        let bytes = raw.as_bytes();

        if bytes.len() < 2 + 8 + 4 {
            return Err(InvalidDocumentNo::TooShort);
        }
        if !bytes[..2].iter().all(u8::is_ascii_uppercase) {
            return Err(InvalidDocumentNo::BadPrefix);
        }
        let date_part = raw.get(2..10).ok_or(InvalidDocumentNo::BadDate)?;
        if !date_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(InvalidDocumentNo::BadDate);
        }
        let serial_part = raw.get(10..).ok_or(InvalidDocumentNo::BadSerial)?;
        if serial_part.is_empty() || !serial_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(InvalidDocumentNo::BadSerial);
        }

        Ok(Self(raw))
    }

    /// 前缀，如 `XS`（销售单）、`TS`（测试单）。
    #[must_use]
    pub fn prefix(&self) -> &str {
        &self.0[..2]
    }

    /// 业务日期部分。
    pub fn business_date(&self) -> Option<NaiveDate> {
        NaiveDate::parse_from_str(&self.0[2..10], "%Y%m%d").ok()
    }

    /// 流水号部分。
    #[must_use]
    pub fn serial(&self) -> &str {
        &self.0[10..]
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DocumentNo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// 编号格式错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidDocumentNo {
    #[error("编号长度不足：至少 2 位前缀 + 8 位日期 + 4 位流水")]
    TooShort,
    #[error("编号前缀必须为 2 位大写字母")]
    BadPrefix,
    #[error("编号日期段必须为 8 位数字")]
    BadDate,
    #[error("编号流水段必须为纯数字且至少 4 位")]
    BadSerial,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_as_i64_and_serialize_as_number() {
        let order_id = OrderId::new(42);

        assert_eq!(order_id.get(), 42);
        assert_eq!(i64::from(order_id), 42);
        assert_eq!(OrderId::from(42), order_id);
        assert_eq!(order_id.to_string(), "42");
        // 契约为 integer(int64)，JSON 里必须是数字而不是字符串或对象。
        assert_eq!(serde_json::to_string(&order_id).unwrap(), "42");
        assert_eq!(serde_json::from_str::<OrderId>("42").unwrap(), order_id);
    }

    #[test]
    fn accepts_four_and_five_digit_serials() {
        assert_eq!(
            DocumentNo::parse("XS202612150001").unwrap().serial(),
            "0001"
        );
        assert_eq!(
            DocumentNo::parse("TS2026121610000").unwrap().serial(),
            "10000"
        );
    }

    #[test]
    fn keeps_prefix_and_business_date() {
        let no = DocumentNo::parse("QX202612150001").unwrap();
        assert_eq!(no.prefix(), "QX");
        assert_eq!(
            no.business_date(),
            Some(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap())
        );
    }

    #[test]
    fn rejects_malformed_numbers() {
        assert_eq!(
            DocumentNo::parse("XS2026"),
            Err(InvalidDocumentNo::TooShort)
        );
        assert_eq!(
            DocumentNo::parse("xs202612150001"),
            Err(InvalidDocumentNo::BadPrefix)
        );
        assert_eq!(
            DocumentNo::parse("XS2026121A0001"),
            Err(InvalidDocumentNo::BadDate)
        );
        assert_eq!(
            DocumentNo::parse("XS20261215ABCD"),
            Err(InvalidDocumentNo::BadSerial)
        );
    }
}
