//! 「取号」用例（④ 编号接线 + ⑤ 幂等）。
//!
//! - ④：服务层只经 `PlatformFacade::next_document_no` 取号，单号来源唯一；
//! - ⑤：带 `Idempotency-Key` 时同键同参重放首次结果、同键不同参 409，
//!   占位、取号、回填响应在同一事务里完成（不出现「占了键没结果」）。
//!
//! 取号成功但后续写失败时整事务回滚、单号不回收复用（C23）——被回滚的流水号
//! 由数据库序列值直接跳过，成为永久缺号，而不是被下一笔复用。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, IdentityId, ShopTimeZone};
use b2b_modules::{IdempotencyOutcome, NewOutboxEvent, PlatformFacade};
use chrono::NaiveDate;
use serde_json::json;

/// 幂等作用域（命令名，落 `idempotency_keys.scope`）。
pub const DOCUMENT_ISSUE_SCOPE: &str = "document.issue";

/// 取号请求。
#[derive(Debug, Clone)]
pub struct IssueDocumentNoRequest {
    /// 发起者身份：幂等键按 (scope, key, actor) 隔离，跨用户不得重放他人响应。
    pub actor: IdentityId,
    pub prefix: String,
    /// 不传时按店铺时区取当天业务日期。
    pub business_date: Option<NaiveDate>,
    /// 请求级幂等键；为空表示不启用。
    pub idempotency_key: Option<String>,
}

/// 取号结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentNoIssued {
    pub document_no: String,
    /// `true` 表示命中了幂等重放，没有真的再取一个号。
    pub replayed: bool,
}

/// 取号用例。
#[derive(Clone)]
pub struct IssueDocumentNoWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
}

impl IssueDocumentNoWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
    ) -> Self {
        Self {
            uow,
            platform,
            clock,
            shop_tz,
        }
    }

    /// 执行取号。
    pub async fn execute(
        &self,
        request: IssueDocumentNoRequest,
    ) -> Result<DocumentNoIssued, AppError> {
        validate_prefix(&request.prefix)?;
        let business_date = request
            .business_date
            .unwrap_or_else(|| self.shop_tz.business_date(self.clock.now()));

        let mut tx = self.uow.begin().await?;
        let result = self.run(&mut *tx, request, business_date).await;

        match result {
            Ok(issued) => {
                tx.commit().await?;
                Ok(issued)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "取号失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn run(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        request: IssueDocumentNoRequest,
        business_date: NaiveDate,
    ) -> Result<DocumentNoIssued, AppError> {
        let date_part = business_date.format("%Y%m%d").to_string();
        let digest = b2b_core::auth::request_digest(&[&request.prefix, &date_part]);

        let idempotency_key = match request.idempotency_key.as_deref() {
            Some(key) if !key.trim().is_empty() => Some(key.to_owned()),
            _ => None,
        };

        if let Some(key) = idempotency_key.as_deref() {
            match self
                .platform
                .claim_idempotency(tx, request.actor, DOCUMENT_ISSUE_SCOPE, key, &digest)
                .await?
            {
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Replay {
                    response_code,
                    response_body,
                } => {
                    let document_no = response_body
                        .get("document_no")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| AppError::Internal("幂等重放缺少 document_no".to_owned()))?;
                    if response_code != 200 {
                        return Err(AppError::Internal(format!(
                            "幂等重放的状态码异常：{response_code}"
                        )));
                    }
                    return Ok(DocumentNoIssued {
                        document_no: document_no.to_owned(),
                        replayed: true,
                    });
                }
                IdempotencyOutcome::Proceed => {}
            }
        }

        let document_no = self
            .platform
            .next_document_no(tx, &request.prefix, business_date)
            .await?;

        let body = json!({ "document_no": document_no.as_str() });

        if let Some(key) = idempotency_key.as_deref() {
            self.platform
                .save_idempotent_response(tx, request.actor, DOCUMENT_ISSUE_SCOPE, key, 200, &body)
                .await?;
        }

        // outbox 骨架的可测事件：编号已发出。消费者只记录与转发，不做外部 IO。
        let dedupe_key = format!("document.issued:{}", document_no.as_str());
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "document.issued",
                    aggregate_type: "document_sequence",
                    aggregate_id: 0,
                    payload: json!({
                        "document_no": document_no.as_str(),
                        "prefix": request.prefix,
                        "business_date": date_part,
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;

        Ok(DocumentNoIssued {
            document_no: document_no.as_str().to_owned(),
            replayed: false,
        })
    }
}

fn validate_prefix(prefix: &str) -> Result<(), AppError> {
    if prefix.len() == 2 && prefix.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Ok(());
    }
    Err(AppError::Validation(vec![FieldError::new(
        "prefix",
        "单据前缀必须是 2 位大写字母（如 XS、TS）",
    )]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_must_be_two_uppercase_letters() {
        assert!(validate_prefix("XS").is_ok());
        for bad in ["xs", "X", "XSX", "X1", ""] {
            assert!(validate_prefix(bad).is_err(), "{bad} 应被拒绝");
        }
    }
}
