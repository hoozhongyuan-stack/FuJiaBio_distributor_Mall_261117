//! 拜访打卡与跟进记录用例。
//!
//! - 打卡必须现场拍照：照片文件由接口层上传后传 `photo_file_id`，不接受相册选图/文件导入；
//!   定位、照片任一缺失即 422，不允许只填备注就打卡（PRD §4.2、U18）；
//! - 文字跟进是独立能力，不受定位/照片/相册权限影响（与打卡互不设前置条件）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, IdentityId, TransactionHandle};
use b2b_modules::{CustomerFacade, FollowUpInput, FollowUpRecord, VisitInput, VisitRecord};

/// 拜访与跟进入参（已由接口层校验来源为现场拍照）。
#[derive(Debug, Clone)]
pub struct NewVisit {
    pub customer_id: CustomerId,
    pub salesperson_id: IdentityId,
    pub latitude: f64,
    pub longitude: f64,
    pub address_text: String,
    pub photo_file_id: b2b_core::FileId,
}

/// 拜访与跟进用例。
#[derive(Clone)]
pub struct VisitWorkflow {
    uow: Arc<dyn UnitOfWork>,
    customer: Arc<CustomerFacade>,
}

impl VisitWorkflow {
    #[must_use]
    pub fn new(uow: Arc<dyn UnitOfWork>, customer: Arc<CustomerFacade>) -> Self {
        Self { uow, customer }
    }

    /// 打卡：客户必须归属当前业务员，照片必须是私密文件。
    pub async fn check_in(&self, visit: &NewVisit) -> Result<VisitRecord, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .add_visit(
                &mut *tx,
                &VisitInput {
                    customer_id: visit.customer_id,
                    salesperson_id: visit.salesperson_id,
                    latitude: visit.latitude,
                    longitude: visit.longitude,
                    address_text: visit.address_text.clone(),
                    photo_file_id: visit.photo_file_id,
                },
            )
            .await;
        finish(tx, result).await
    }

    /// 纯文字跟进：1–500 字，不需要定位与照片。
    pub async fn follow_up(
        &self,
        customer_id: CustomerId,
        salesperson_id: IdentityId,
        content: &str,
    ) -> Result<FollowUpRecord, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .add_follow_up(
                &mut *tx,
                &FollowUpInput {
                    customer_id,
                    salesperson_id,
                    content: content.to_owned(),
                },
            )
            .await;
        finish(tx, result).await
    }

    pub async fn visits(
        &self,
        customer_id: Option<CustomerId>,
        salesperson_id: Option<IdentityId>,
        limit: i64,
    ) -> Result<Vec<VisitRecord>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .visits(&mut *tx, customer_id, salesperson_id, limit)
            .await;
        finish(tx, result).await
    }

    pub async fn follow_ups(
        &self,
        customer_id: Option<CustomerId>,
        salesperson_id: Option<IdentityId>,
        limit: i64,
    ) -> Result<Vec<FollowUpRecord>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .follow_ups(&mut *tx, customer_id, salesperson_id, limit)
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
                tracing::warn!(error = %rollback_err, "拜访用例回滚失败");
            }
            Err(err)
        }
    }
}
