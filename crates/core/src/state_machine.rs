//! 状态机基元。
//!
//! 依据 `design/state-machines.md` §0.2：
//! 状态迁移一律用条件更新，**受影响行数为 0 即判定冲突**，不得「先查后写」；
//! 409 响应必须带 `current_status` 与 `allowed_actions[]`。

use crate::error::AppError;

/// 条件更新的受影响行数判定：0 行说明状态已被他人推进或前置条件不成立。
pub fn guard_affected(
    affected_rows: u64,
    current_status: &str,
    allowed_actions: &[&str],
) -> Result<(), AppError> {
    if affected_rows == 0 {
        return Err(AppError::StateConflict {
            current_status: current_status.to_owned(),
            allowed_actions: allowed_actions.iter().map(|a| (*a).to_owned()).collect(),
        });
    }
    Ok(())
}

/// 断言当前状态属于允许发起该动作的状态集合。
pub fn ensure_status_in(
    current_status: &str,
    expected: &[&str],
    allowed_actions: &[&str],
) -> Result<(), AppError> {
    if expected.contains(&current_status) {
        return Ok(());
    }
    Err(AppError::StateConflict {
        current_status: current_status.to_owned(),
        allowed_actions: allowed_actions.iter().map(|a| (*a).to_owned()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_affected_rows_becomes_state_conflict() {
        let err = guard_affected(0, "pending_payment", &["cancel", "pay"]).unwrap_err();

        assert_eq!(err.code(), "STATE_CONFLICT");
        assert_eq!(err.http_status(), 409);
        let (current_status, allowed_actions) = err.conflict().expect("409 必须带状态与动作");
        assert_eq!(current_status, "pending_payment");
        assert_eq!(allowed_actions, ["cancel".to_owned(), "pay".to_owned()]);
    }

    #[test]
    fn one_affected_row_is_accepted() {
        assert!(guard_affected(1, "pending_payment", &[]).is_ok());
    }

    #[test]
    fn status_outside_expected_set_is_rejected() {
        let err = ensure_status_in("completed", &["pending_outbound"], &[]).unwrap_err();
        assert_eq!(err.http_status(), 409);
    }
}
