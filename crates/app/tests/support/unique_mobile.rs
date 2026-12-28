//! 测试夹具用 11 位合法手机号生成器。
//!
//! 并行用例在同一进程内由原子计数保证不撞号；进程间用进程号与启动时刻打散，
//! 避免重复跑同一真库时撞上历史数据的 `users_phone_key`。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// 生成 `3 位号段 + 8 位尾号` 的 11 位纯数字手机号。
pub fn unique_mobile(prefix: &str) -> String {
    debug_assert!(
        prefix.len() == 3 && prefix.bytes().all(|byte| byte.is_ascii_digit()),
        "手机号段必须是 3 位数字：{prefix}"
    );
    static SEQ: AtomicU64 = AtomicU64::new(0);
    static BASE: OnceLock<u64> = OnceLock::new();
    let base = *BASE.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        (nanos / 100) ^ u64::from(std::process::id()).wrapping_mul(1_000_003)
    });
    let tail = base.wrapping_add(SEQ.fetch_add(1, Ordering::Relaxed)) % 100_000_000;
    format!("{prefix}{tail:08}")
}
