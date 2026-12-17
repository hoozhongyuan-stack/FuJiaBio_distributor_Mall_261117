//! 报价用例：客户自购与业务员代客共用同一条取价链路（PRD §14 维护性验收）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, TransactionHandle};
use b2b_modules::{
    CustomerFacade, PriceQueryLine, PriceQuote, PricingFacade, SessionView,
};

use crate::viewer::ViewerResolver;

/// 报价用例。
#[derive(Clone)]
pub struct PriceQuoteWorkflow {
    uow: Arc<dyn UnitOfWork>,
    viewer: ViewerResolver,
    pricing: Arc<PricingFacade>,
}

impl PriceQuoteWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        customer: Arc<CustomerFacade>,
        pricing: Arc<PricingFacade>,
    ) -> Self {
        Self {
            uow,
            viewer: ViewerResolver::new(customer),
            pricing,
        }
    }

    /// 报价：未登录 403；登录但未审核通过 403 `CUSTOMER_DISABLED`（PRD §3.2、U01）。
    pub async fn quote(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        lines: &[PriceQueryLine],
    ) -> Result<PriceQuote, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let Some(session) = session else {
                return Err(AppError::Forbidden);
            };
            let viewer = self
                .viewer
                .resolve(&mut *tx, Some(session), acting_customer_id)
                .await?;
            let customer_id = viewer
                .customer_id()
                .ok_or(AppError::CustomerDisabled)?;
            self.pricing.quote(&mut *tx, customer_id, lines).await
        }
        .await;
        finish(tx, result).await
    }
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "报价用例回滚失败");
            }
            Err(err)
        }
    }
}
