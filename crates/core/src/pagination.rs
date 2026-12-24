//! 分页参数统一归一化：限制 `page` 上限并用饱和乘法计算 offset，避免 i64 溢出。

/// 分页页码上限（超过上限按上限处理，通常落入空页）。
pub const MAX_PAGE: i64 = 10_000;
/// 默认每页条数。
pub const DEFAULT_PAGE_SIZE: i64 = 20;
/// 每页条数上限。
pub const MAX_PAGE_SIZE: i64 = 100;

/// 归一化页码与每页条数：`page` 限制在 `[1, MAX_PAGE]`，`page_size` 限制在
/// `[1, MAX_PAGE_SIZE]`（非法值回退默认 20）。
#[must_use]
pub fn normalize_page(page: i64, page_size: i64) -> (i64, i64) {
    let page = if page > MAX_PAGE {
        MAX_PAGE
    } else {
        page.max(1)
    };
    let page_size = if page_size <= 0 {
        DEFAULT_PAGE_SIZE
    } else {
        page_size.min(MAX_PAGE_SIZE)
    };
    (page, page_size)
}

/// 饱和计算 `OFFSET = (page - 1) * page_size`；溢出时取 `i64::MAX`（查询返回空页）。
#[must_use]
pub fn page_offset(page: i64, page_size: i64) -> i64 {
    let page = if page > MAX_PAGE {
        MAX_PAGE
    } else {
        page.max(1)
    };
    let page_size = if page_size <= 0 {
        DEFAULT_PAGE_SIZE
    } else {
        page_size.min(MAX_PAGE_SIZE)
    };
    (page - 1).saturating_mul(page_size)
}

#[cfg(test)]
mod tests {
    use super::{MAX_PAGE, normalize_page, page_offset};

    #[test]
    fn page_upper_bound_and_saturating_offset() {
        assert_eq!(normalize_page(0, 0), (1, 20));
        assert_eq!(normalize_page(i64::MAX, 1000), (MAX_PAGE, 100));
        assert_eq!(page_offset(i64::MAX, i64::MAX), (MAX_PAGE - 1) * 100);
        assert_eq!(page_offset(3, 20), 40);
    }
}
