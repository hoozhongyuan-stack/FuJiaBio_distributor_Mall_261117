//! 报价单据化基元：有效期与版本摘要（无 IO）。
//!
//! 报价是「只算不占」的单据：生成时把价格/等级/支付权限/地址/券集合固化成快照，
//! 并对快照取 SHA-256 作为 `quote_version`。提交订单时服务端重算并比对摘要，
//! 不一致返回 409 `QUOTE_CHANGED`。
//!
//! 失效口径（D-10 已拍板）：**时间只决定过期**（`expires_at` 到点 → 409 `QUOTE_EXPIRED`），
//! **内容变化只决定版本不一致**（`quote_version` 不同 → 409 `QUOTE_CHANGED`）。
//! `expires_at` 由 D-10 的 15 分钟固定口径计算，**不读 `shop_settings`**（改配置不影响已发报价的寿命）；
//! 但快照内容**包含店铺设置**（起送额、支付方式交集），所以店铺设置或价格变化会改变摘要，
//! 提交时按 `QUOTE_CHANGED` 让用户重新确认，而不是让旧报价继续生效。

use serde_json::Value;
use sha2::{Digest, Sha256};

/// 报价有效期（分钟）：D-10 定为 15 分钟，与 `shop_settings` 解耦。
pub const QUOTE_TTL_MINUTES: i64 = 15;

/// 报价快照摘要：对规范化后的 JSON 取 SHA-256，返回小写十六进制。
///
/// `serde_json::Map` 默认按 key 排序，同一份事实序列化结果稳定；摘要**不含**时间、
/// 报价 id 等与内容无关的字段，因此同一批事实跨请求得到同一摘要（U42），
/// 而价格、数量、地址、券集合任一变化都会得到不同摘要（U51）。
#[must_use]
pub fn quote_version_hash(snapshot: &Value) -> String {
    // `Value` 的序列化不会失败（没有自定义 Serialize 实现与 IO）。
    let bytes = serde_json::to_vec(snapshot).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hash_is_stable_for_same_facts() {
        // key 顺序不同也要得到同一摘要：map 默认按 key 排序。
        let a = json!({"goods_amount_cent": 11400, "items": [{"qty": 2, "unit_price_cent": 5200}]});
        let b = json!({"items": [{"unit_price_cent": 5200, "qty": 2}], "goods_amount_cent": 11400});
        assert_eq!(quote_version_hash(&a), quote_version_hash(&b));
        assert_eq!(quote_version_hash(&a).len(), 64);
    }

    #[test]
    fn hash_changes_when_price_changes() {
        let before = json!({"items": [{"unit_price_cent": 5200, "qty": 2}]});
        let after = json!({"items": [{"unit_price_cent": 5500, "qty": 2}]});
        assert_ne!(quote_version_hash(&before), quote_version_hash(&after));
    }

    #[test]
    fn hash_ignores_nothing_else_but_content() {
        // 同一内容加一个无关字段就不能再用旧版本，这正是「重新确认」的语义。
        let base = json!({"goods_amount_cent": 5200});
        let extra = json!({"goods_amount_cent": 5200, "address_id": 7});
        assert_ne!(quote_version_hash(&base), quote_version_hash(&extra));
    }
}
