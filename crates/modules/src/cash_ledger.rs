//! cash_ledger 模块（M4-09 G3）：资金台账 `cash_ledger_entries` 的唯一写入口。
//!
//! 写入主权：
//! - 台账行只经本门面追加（只追加表，库层已收回 `UPDATE`/`DELETE`）；
//! - 每个资金动作在**业务同一事务**内追加一行：签收代收（`collected`）、在线收款
//!   （`payment`）、交款（`remitted`）、退款（`refund_offset`）、结算付款（`settlement_paid`）；
//! - 资金事务里的追加只能走 [`CashLedgerFacade::append_in_funds`]（只接受 [`FundsTx`]，
//!   AGENTS.md R5 / L10）；签收代收与签收同事务，走普通事务的 [`CashLedgerFacade::append`]；
//! - `event_key` 唯一索引兜底「同一业务事件不二次追加」，业务侧用幂等键拼装。
//!
//! 对账口径（G1）：配送员与客户对账一律按台账 `occurred_at` / `business_date` 汇总，
//! 历史期间重跑结果稳定；0017 之前的数据由迁移回填并标 `backfilled=true`，
//! 覆盖起点读 [`CashLedgerFacade::coverage`]，由对账响应如实说明。

use std::sync::Arc;

use b2b_core::ports::{BoxFuture, FundsTx};
use b2b_core::{AppError, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};

/// 主体：配送员（代收现金）。
pub const SUBJECT_COURIER: &str = "courier";
/// 主体：客户（在线收款 / 退款）。
pub const SUBJECT_CUSTOMER: &str = "customer";
/// 主体：业务员（提成结算付款）。
pub const SUBJECT_SALESPERSON: &str = "salesperson";

/// 签收代收（in）。
pub const KIND_COLLECTED: &str = "collected";
/// 交款（out）。
pub const KIND_REMITTED: &str = "remitted";
/// 在线收款（in）。
pub const KIND_PAYMENT: &str = "payment";
/// 退款（out）。
pub const KIND_REFUND_OFFSET: &str = "refund_offset";
/// 结算付款（out）。
pub const KIND_SETTLEMENT_PAID: &str = "settlement_paid";

/// 方向：流入。
pub const DIRECTION_IN: &str = "in";
/// 方向：流出。
pub const DIRECTION_OUT: &str = "out";

/// 追加台账行入参。
#[derive(Debug, Clone)]
pub struct NewCashLedgerEntry<'a> {
    pub subject_type: &'a str,
    pub courier_id: Option<i64>,
    pub customer_id: Option<i64>,
    pub salesperson_id: Option<i64>,
    pub order_id: Option<i64>,
    pub task_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    /// 店铺时区业务日。
    pub business_date: NaiveDate,
    /// 事件发生时刻（不可变；对账期间按它过滤）。
    pub occurred_at: DateTime<Utc>,
    pub kind: &'a str,
    pub direction: &'a str,
    /// 带符号金额：in 为正、out 为负。
    pub amount_cent: i64,
    pub source_type: &'a str,
    pub source_id: Option<i64>,
    pub source_no: Option<&'a str>,
    /// 业务事件唯一键（幂等键拼装），用于唯一索引兜底。
    pub event_key: Option<&'a str>,
    pub note: &'a str,
    pub created_by: Option<i64>,
}

/// 台账覆盖起点（0017 迁移写入的单行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerCoverage {
    pub covered_from: DateTime<Utc>,
    pub backfilled_at: DateTime<Utc>,
    pub note: String,
}

/// 台账仓库端口（`cash_ledger_entries` / `cash_ledger_coverage` 的唯一写出口）。
pub trait CashLedgerRepository: Send + Sync + std::fmt::Debug {
    fn append<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _entry: &'a NewCashLedgerEntry<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("cash_ledger::append")) })
    }

    fn coverage<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Option<LedgerCoverage>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("cash_ledger::coverage")) })
    }
}

/// 资金台账门面。
#[derive(Debug, Clone)]
pub struct CashLedgerFacade {
    repo: Arc<dyn CashLedgerRepository>,
}

impl CashLedgerFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn CashLedgerRepository>) -> Self {
        Self { repo }
    }

    /// 普通事务追加（签收代收：与签收同事务）。
    pub async fn append(
        &self,
        tx: &mut dyn TransactionHandle,
        entry: &NewCashLedgerEntry<'_>,
    ) -> Result<i64, AppError> {
        self.repo.append(tx, entry).await
    }

    /// 资金事务追加：只接受 [`FundsTx`]，普通事务句柄在类型上就写不了（AGENTS.md R5 / L10）。
    pub async fn append_in_funds(
        &self,
        tx: &mut FundsTx,
        entry: &NewCashLedgerEntry<'_>,
    ) -> Result<i64, AppError> {
        self.repo.append(tx.handle(), entry).await
    }

    /// 台账覆盖起点（未迁移到 0017 的库返回 `None`）。
    pub async fn coverage(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Option<LedgerCoverage>, AppError> {
        self.repo.coverage(tx).await
    }
}

/// 对账响应里的台账说明（覆盖起点 + 回填口径）。
#[must_use]
pub fn ledger_coverage_json(coverage: Option<&LedgerCoverage>, period_covered: bool) -> Value {
    match coverage {
        Some(value) => json!({
            "covered_from": value.covered_from,
            "backfilled_at": value.backfilled_at,
            "backfilled": true,
            // 复评 P2：显式布尔——请求期间起点是否落在覆盖起点之后（逐事件可复现）。
            // 未指定期间或期间早于覆盖起点时为 false，调用方据此提示「含回填行」。
            "period_covered": period_covered,
            "note": value.note,
        }),
        None => json!({
            "covered_from": Value::Null,
            "backfilled_at": Value::Null,
            "backfilled": false,
            "period_covered": false,
            "note": "台账未接入（缺少 0017 迁移）",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_json_states_backfill_start() {
        let coverage = LedgerCoverage {
            covered_from: Utc::now(),
            backfilled_at: Utc::now(),
            note: "回填口径".to_owned(),
        };
        let json = ledger_coverage_json(Some(&coverage), true);
        assert_eq!(json["backfilled"], true);
        assert_eq!(json["period_covered"], true);
        assert_eq!(json["note"], "回填口径");
        let uncovered = ledger_coverage_json(Some(&coverage), false);
        assert_eq!(uncovered["period_covered"], false);
        assert!(ledger_coverage_json(None, false)["covered_from"].is_null());
    }
}
