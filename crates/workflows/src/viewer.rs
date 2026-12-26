//! 价格可见性判定：把「谁在看」收敛成一个对象，列表/搜索/详情/分享/购物车五处共用。
//!
//! 依据 PRD §3.2：审核通过前所有渠道均无采购报价；只有登录且审核通过的客户可以看价。
//! 判定只在这里做一次，任何渠道都不得自行决定是否返回价格——这是五处一致脱敏的结构性保证。

use std::sync::Arc;

use b2b_core::{AppError, CustomerId, TransactionHandle};
use b2b_modules::{CustomerFacade, IdentityKind, SalespersonScope, SessionView};

/// 价格受众。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceAudience {
    /// 游客、未提交资料、待审核、驳回、停用：不返回任何报价。
    Guest,
    /// 审核通过的客户（本人或业务员代客）：按该客户取价。
    Customer(CustomerId),
    /// 后台员工未指定代客：只返回基础价，不涉及任何客户专属价。
    StaffBase,
}

impl PriceAudience {
    #[must_use]
    pub const fn can_view_price(self) -> bool {
        !matches!(self, Self::Guest)
    }

    #[must_use]
    pub const fn base_only(self) -> bool {
        matches!(self, Self::StaffBase)
    }

    #[must_use]
    pub const fn customer_id(self) -> Option<CustomerId> {
        match self {
            Self::Customer(id) => Some(id),
            _ => None,
        }
    }
}

/// 解析后的价格受众。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceViewer {
    pub audience: PriceAudience,
}

impl PriceViewer {
    #[must_use]
    pub const fn guest() -> Self {
        Self {
            audience: PriceAudience::Guest,
        }
    }

    #[must_use]
    pub const fn can_view_price(&self) -> bool {
        self.audience.can_view_price()
    }

    #[must_use]
    pub const fn base_only(&self) -> bool {
        self.audience.base_only()
    }

    #[must_use]
    pub const fn customer_id(&self) -> Option<CustomerId> {
        self.audience.customer_id()
    }
}

/// 受众解析器：唯一判定入口。
#[derive(Debug, Clone)]
pub struct ViewerResolver {
    customer: Arc<CustomerFacade>,
}

impl ViewerResolver {
    #[must_use]
    pub fn new(customer: Arc<CustomerFacade>) -> Self {
        Self { customer }
    }

    /// 判定当前请求的价格受众。
    ///
    /// - 无会话 → 游客；
    /// - 客户身份 → 只看本人档案（`X-Acting-Customer-Id` 对客户无效）；
    /// - 业务员/员工 → 带代客头时校验归属与审核状态，否则只看基础价。
    pub async fn resolve(
        &self,
        tx: &mut dyn TransactionHandle,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<PriceViewer, AppError> {
        let Some(session) = session else {
            return Ok(PriceViewer::guest());
        };

        if session.session.identity_kind == IdentityKind::Customer {
            let profile = self
                .customer
                .find_by_identity(tx, session.session.identity_id)
                .await?;
            return Ok(match profile {
                Some(profile) if profile.status.can_purchase() => PriceViewer {
                    audience: PriceAudience::Customer(profile.customer_id),
                },
                // 待审核/驳回/停用：允许浏览，但不返回任何报价（PRD §3.2）。
                _ => PriceViewer::guest(),
            });
        }

        let Some(customer_id) = acting_customer_id else {
            return Ok(PriceViewer {
                audience: PriceAudience::StaffBase,
            });
        };

        // 代客（含价格受众/写路径）以现有权限码 `sales.edit` 表达（M2 §4.2：S = sales.edit + 本人客户范围）；
        // 不新增权限码。零权限员工即便带代客头也一律 403。
        if !session.group.has_permission("sales.edit") {
            return Err(AppError::Forbidden);
        }

        let profile = self
            .customer
            .find_by_id(tx, customer_id)
            .await?
            .ok_or(AppError::CustomerDisabled)?;

        if !profile.status.can_purchase() {
            return Err(AppError::CustomerDisabled);
        }

        // 代客必须归属当前业务员身份：与 `customer_scope` 取值无关（own/all 均不放宽），
        // 并叠加 `salesperson_scope`（self/assigned 同样要求归属；all 也不豁免归属校验）。
        let owned = profile.salesperson_id == Some(session.session.identity_id);
        let scope_ok = match session.group.data.salesperson_scope {
            SalespersonScope::All => true,
            SalespersonScope::SelfOnly | SalespersonScope::Assigned => owned,
        };
        if !owned || !scope_ok {
            return Err(AppError::Forbidden);
        }

        Ok(PriceViewer {
            audience: PriceAudience::Customer(profile.customer_id),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_never_sees_price() {
        let viewer = PriceViewer::guest();
        assert!(!viewer.can_view_price());
        assert!(!viewer.base_only());
        assert_eq!(viewer.customer_id(), None);
    }

    #[test]
    fn customer_audience_carries_customer_id() {
        let viewer = PriceViewer {
            audience: PriceAudience::Customer(CustomerId::new(7)),
        };
        assert!(viewer.can_view_price());
        assert!(!viewer.base_only());
        assert_eq!(viewer.customer_id(), Some(CustomerId::new(7)));
    }

    #[test]
    fn staff_base_only_is_price_visible_but_not_customer_specific() {
        let viewer = PriceViewer {
            audience: PriceAudience::StaffBase,
        };
        assert!(viewer.can_view_price());
        assert!(viewer.base_only());
        assert_eq!(viewer.customer_id(), None);
    }
}
