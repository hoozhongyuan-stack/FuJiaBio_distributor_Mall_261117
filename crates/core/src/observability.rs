//! 进程级可观测性计数器（G5-5）。
//!
//! 只保存进程内累计值，不做 IO、不落库；由 `/metrics` 与数据库快照一起输出。
//! 这些计数器用于数据库没有持久化失败记录的信号（报表重算失败、订阅网关请求/错误）
//! 以及越权拒绝的即时增量；重启后归零是 Prometheus 进程级 counter 的预期语义。

use std::sync::atomic::{AtomicU64, Ordering};

static ACCESS_DENIED_TOTAL: AtomicU64 = AtomicU64::new(0);
static REPORT_REBUILD_FAILURES_TOTAL: AtomicU64 = AtomicU64::new(0);
static SUBSCRIBE_GATEWAY_REQUESTS_TOTAL: AtomicU64 = AtomicU64::new(0);
static SUBSCRIBE_GATEWAY_ERRORS_TOTAL: AtomicU64 = AtomicU64::new(0);

/// 记录一次越权拒绝（403 安全审计入口）。
pub fn record_access_denied() {
    ACCESS_DENIED_TOTAL.fetch_add(1, Ordering::Relaxed);
}

/// 记录一次报表重算失败（`ReportWorkflow::rebuild` 返回错误）。
pub fn record_report_rebuild_failure() {
    REPORT_REBUILD_FAILURES_TOTAL.fetch_add(1, Ordering::Relaxed);
}

/// 记录一次订阅网关调用结果（`LocalSubscribeGateway` 当前适配器）。
pub fn record_subscribe_gateway_result(ok: bool) {
    SUBSCRIBE_GATEWAY_REQUESTS_TOTAL.fetch_add(1, Ordering::Relaxed);
    if !ok {
        SUBSCRIBE_GATEWAY_ERRORS_TOTAL.fetch_add(1, Ordering::Relaxed);
    }
}

/// 进程级计数器快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessCounters {
    pub access_denied_total: u64,
    pub report_rebuild_failures_total: u64,
    pub subscribe_gateway_requests_total: u64,
    pub subscribe_gateway_errors_total: u64,
}

/// 读取当前进程计数器。
#[must_use]
pub fn process_counters() -> ProcessCounters {
    ProcessCounters {
        access_denied_total: ACCESS_DENIED_TOTAL.load(Ordering::Relaxed),
        report_rebuild_failures_total: REPORT_REBUILD_FAILURES_TOTAL.load(Ordering::Relaxed),
        subscribe_gateway_requests_total: SUBSCRIBE_GATEWAY_REQUESTS_TOTAL.load(Ordering::Relaxed),
        subscribe_gateway_errors_total: SUBSCRIBE_GATEWAY_ERRORS_TOTAL.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_are_monotonic() {
        let before = process_counters();
        record_access_denied();
        record_report_rebuild_failure();
        record_subscribe_gateway_result(true);
        record_subscribe_gateway_result(false);
        let after = process_counters();

        assert!(after.access_denied_total > before.access_denied_total);
        assert!(after.report_rebuild_failures_total > before.report_rebuild_failures_total);
        assert!(after.subscribe_gateway_requests_total > before.subscribe_gateway_requests_total);
        assert!(after.subscribe_gateway_errors_total > before.subscribe_gateway_errors_total);
    }
}
