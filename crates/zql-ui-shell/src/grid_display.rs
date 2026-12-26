//! 网格单元格单行展示截断与列语义预分类辅助模块。
//!
//! 供 `zql-ui-sql`（`ResultGridView`）与 `zql-ui-table`（`EditableTableView`）共享：
//! - 对单行单元格展示文本执行安全 UTF-8 字符上限截断并将 `\r`/`\n`/`\t` 折叠为空格，
//!   避免超大 CLOB / JSON / TEXT 单元格在每帧滚动时送入文本排版引擎引发掉帧；
//! - 短且干净的 `CellValue::String` 返回 `Cow::Borrowed`，实现零堆分配展示；
//! - 完整原始值仍保留于底层 `CellValue`，双击 `CellViewerModal`、行内编辑与复制导出均不受影响。

use std::borrow::Cow;
use zql_core::CellValue;

/// 单行网格单元格最多送排的字符数（超出后按字符边界截断并追加 `…`）。
pub const MAX_GRID_CELL_DISPLAY_CHARS: usize = 256;

/// 列级别预计算的语义着色大类，避免在 `render_td` 热路径上每格每帧执行 `to_ascii_uppercase()`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnSemanticHint {
    #[default]
    Plain,
    Json,
    Uuid,
    Temporal,
}

/// 根据列类型名一次性预分类语义大类（仅在加载列元数据时调用一次，每列 O(1)）。
pub fn classify_column_type_hint(col_type: Option<&str>) -> ColumnSemanticHint {
    let Some(raw) = col_type else {
        return ColumnSemanticHint::Plain;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ColumnSemanticHint::Plain;
    }
    let up = trimmed.to_ascii_uppercase();
    if up.contains("JSON") || up.contains("XML") || up.ends_with("[]") {
        ColumnSemanticHint::Json
    } else if up.contains("UUID") || up.contains("BYTEA") || up.contains("BLOB") || up == "RAW" {
        ColumnSemanticHint::Uuid
    } else if up.contains("TIME") || up.contains("DATE") || up.contains("INTERVAL") {
        ColumnSemanticHint::Temporal
    } else {
        ColumnSemanticHint::Plain
    }
}

/// 列首个非空值为数值时，单元格按右对齐渲染；表头据此跟随对齐。仅探测前若干行，可在 `render_th` 中直接调用。
pub fn column_values_align_right<'a>(cells: impl IntoIterator<Item = &'a CellValue>) -> bool {
    const PROBE_ROWS: usize = 50;
    cells
        .into_iter()
        .take(PROBE_ROWS)
        .find(|c| !matches!(c, CellValue::Null))
        .is_some_and(|c| matches!(c, CellValue::Int(_) | CellValue::Float(_)))
}

/// 将任意字符串格式化为单行网格缩略展示文本：
/// - 若字符数 `<= max_chars` 且不含 `\r`/`\n`/`\t`，零拷贝返回 `Cow::Borrowed(raw)`；
/// - 若含控制换行/制表符或超出 `max_chars`，安全按 UTF-8 字符边界折叠空白并截断加 `…`。
pub fn format_grid_str_display_with_limit(raw: &str, max_chars: usize) -> Cow<'_, str> {
    // 快路径：大多数普通列不含换行/制表且长度远低于上限，零分配借用原串。
    let mut needs_transform = false;
    let mut char_count = 0usize;
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            needs_transform = true;
            break;
        }
        char_count += 1;
        if char_count > max_chars {
            needs_transform = true;
            break;
        }
    }
    if !needs_transform {
        return Cow::Borrowed(raw);
    }

    let cap = raw.len().min(max_chars.saturating_mul(4).saturating_add(4));
    let mut out = String::with_capacity(cap);
    let mut count = 0usize;
    let mut chars = raw.chars().peekable();
    let mut truncated = false;

    while let Some(ch) = chars.next() {
        if count >= max_chars {
            truncated = true;
            break;
        }
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            out.push(' ');
            count += 1;
        } else if ch == '\n' || ch == '\t' {
            out.push(' ');
            count += 1;
        } else {
            out.push(ch);
            count += 1;
        }
    }
    if truncated {
        out.push('…');
    }
    Cow::Owned(out)
}

/// 使用默认上限 [`MAX_GRID_CELL_DISPLAY_CHARS`] 格式化字符串单元格。
#[inline]
pub fn format_grid_str_display(raw: &str) -> Cow<'_, str> {
    format_grid_str_display_with_limit(raw, MAX_GRID_CELL_DISPLAY_CHARS)
}

/// 将 [`CellValue`] 格式化为单行网格缩略文本（短干净字符串零拷贝）。
pub fn format_cell_value_for_grid(cell: &CellValue) -> Cow<'_, str> {
    match cell {
        CellValue::Null => Cow::Borrowed(""),
        CellValue::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
        CellValue::Int(n) => Cow::Owned(n.to_string()),
        CellValue::Float(n) => Cow::Owned(n.to_string()),
        CellValue::String(s) => format_grid_str_display(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_alignment_follows_first_non_null_value() {
        let nums = [CellValue::Null, CellValue::Int(7)];
        let text = [CellValue::Null, CellValue::String("7".into())];
        let empty = [CellValue::Null, CellValue::Null];
        assert!(column_values_align_right(&nums));
        assert!(!column_values_align_right(&text));
        assert!(!column_values_align_right(&empty));
    }

    #[test]
    fn clean_short_string_is_borrowed_zero_copy() {
        let s = "hello_world_12345";
        let out = format_grid_str_display(s);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out.as_ref(), s);
    }

    #[test]
    fn multiline_and_tabs_are_folded_into_single_spaces() {
        let s = "SELECT 1\r\nFROM users\nWHERE id\t= 1";
        let out = format_grid_str_display(s);
        assert_eq!(out.as_ref(), "SELECT 1 FROM users WHERE id = 1");
    }

    #[test]
    fn huge_ascii_and_cjk_strings_are_safely_truncated_at_char_boundary() {
        let huge_ascii = "a".repeat(10_000);
        let out = format_grid_str_display(&huge_ascii);
        assert_eq!(out.chars().count(), MAX_GRID_CELL_DISPLAY_CHARS + 1);
        assert!(out.ends_with('…'));

        let huge_cjk = "数".repeat(400);
        let out_cjk = format_grid_str_display(&huge_cjk);
        assert_eq!(out_cjk.chars().count(), MAX_GRID_CELL_DISPLAY_CHARS + 1);
        assert!(out_cjk.ends_with('…'));
        assert!(out_cjk.starts_with("数数数"));
    }

    #[test]
    fn exact_limit_string_is_not_truncated() {
        let exact = "x".repeat(MAX_GRID_CELL_DISPLAY_CHARS);
        let out = format_grid_str_display(&exact);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out.len(), MAX_GRID_CELL_DISPLAY_CHARS);
    }

    #[test]
    fn column_semantic_hint_classifies_known_sql_types() {
        assert_eq!(
            classify_column_type_hint(Some("jsonb")),
            ColumnSemanticHint::Json
        );
        assert_eq!(
            classify_column_type_hint(Some("text[]")),
            ColumnSemanticHint::Json
        );
        assert_eq!(
            classify_column_type_hint(Some("uuid")),
            ColumnSemanticHint::Uuid
        );
        assert_eq!(
            classify_column_type_hint(Some("timestamptz")),
            ColumnSemanticHint::Temporal
        );
        assert_eq!(
            classify_column_type_hint(Some("varchar(255)")),
            ColumnSemanticHint::Plain
        );
        assert_eq!(classify_column_type_hint(None), ColumnSemanticHint::Plain);
    }

    #[test]
    fn cell_value_grid_format_borrows_short_strings_and_truncates_large_payloads() {
        let short = CellValue::String("normal_value".into());
        assert!(matches!(
            format_cell_value_for_grid(&short),
            Cow::Borrowed("normal_value")
        ));

        let clob = CellValue::from_string("{\"k\":\"".to_string() + &"v".repeat(20_000) + "\"}");
        let display = format_cell_value_for_grid(&clob);
        assert!(display.len() < 1024);
        assert!(display.ends_with('…'));
        // 原始 CellValue 保持 100% 完整，供双击查看器与复制导出使用
        assert_eq!(clob.as_display_string().len(), 20_008);
    }
}
