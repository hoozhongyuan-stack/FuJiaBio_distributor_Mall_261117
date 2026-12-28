//! CSV 文本字段转义（M4 评审 P3-2 口径，M5-04 复用）。
//!
//! 防公式注入：文本字段首字符为 `= + - @`、制表符或回车时前置 `'`；
//! 含逗号 / 双引号 / 换行 / 回车 / 制表符时按 RFC4180 加双引号并双写引号。
//! 数字列（如 `net_qty = -10`）不得走本函数，避免被错误前置 `'` 破坏解析。

pub(crate) fn csv_text(value: &str) -> String {
    // 先给危险首字符前置 `'`，再按 RFC4180 引用整个字段：`'` 必须位于引号内（`"'+A1,x"`），
    // 否则引号不在字段起始位置会破坏 CSV 解析。
    let content = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if !content.contains([',', '"', '\n', '\r', '\t']) {
        return content;
    }
    let mut out = String::with_capacity(content.len() + 2);
    out.push('"');
    for ch in content.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_text_blocks_formula_injection_and_escapes_delimiters() {
        assert_eq!(csv_text("plain"), "plain");
        assert_eq!(csv_text("=1+1"), "'=1+1");
        assert_eq!(csv_text("+A1"), "'+A1");
        assert_eq!(csv_text("-1"), "'-1");
        assert_eq!(csv_text("@cmd"), "'@cmd");
        assert_eq!(csv_text("\tfoo"), "\"'\tfoo\"");
        assert_eq!(csv_text("\rfoo"), "\"'\rfoo\"");
        assert_eq!(csv_text("a,b"), "\"a,b\"");
        assert_eq!(csv_text("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_text("line1\nline2"), "\"line1\nline2\"");
        // 前置 `'` 后仍需按 RFC4180 引用（例如 `=1,1`）
        assert_eq!(csv_text("=1,1"), "\"'=1,1\"");
    }
}
