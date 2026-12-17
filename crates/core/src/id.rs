//! 单据/档案编号。
//!
//! 形态：`<前缀 2 位大写><业务日期 YYYYMMDD><流水>`，流水默认 4 位，
//! 超过 9999 自然扩展为 5 位，不截断、不回绕（`design/state-machines.md` 与 0001_init.sql
//! 中 `next_document_no` 的既定行为）。取号本身由 `platform` 模块经数据库函数完成，
//! 本类型只负责格式校验与承载。

use chrono::NaiveDate;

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
