//! 健康检查结构。
//!
//! liveness 只表示进程存活（不查任何外部依赖）；
//! readiness 表示可以接流量（必须能拿到数据库等必需依赖）。
//! 两者路径与语义分离，避免编排系统因依赖抖动误杀进程。

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Up,
    Down,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: CheckStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Check {
    #[must_use]
    pub fn up(name: &'static str) -> Self {
        Self {
            name,
            status: CheckStatus::Up,
            detail: None,
        }
    }

    #[must_use]
    pub fn down(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            status: CheckStatus::Down,
            detail: Some(detail.into()),
        }
    }

    /// 补充说明（例如已迁移到的 schema 版本）。仅当本条检查通过时使用。
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// readiness 聚合结果。任一检查 down 即整体 down。
#[derive(Debug, Clone, Serialize)]
pub struct Readiness {
    pub status: CheckStatus,
    pub checks: Vec<Check>,
}

impl Readiness {
    #[must_use]
    pub fn from_checks(checks: Vec<Check>) -> Self {
        let status = if checks.iter().all(|c| c.status == CheckStatus::Up) {
            CheckStatus::Up
        } else {
            CheckStatus::Down
        };
        Self { status, checks }
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.status == CheckStatus::Up
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_is_down_when_any_check_down() {
        let readiness = Readiness::from_checks(vec![
            Check::up("database"),
            Check::down("outbox", "lag > 60s"),
        ]);

        assert!(!readiness.is_ready());
        assert_eq!(readiness.status, CheckStatus::Down);
    }

    #[test]
    fn aggregate_is_up_when_all_checks_up() {
        let readiness = Readiness::from_checks(vec![Check::up("database")]);

        assert!(readiness.is_ready());
    }
}
