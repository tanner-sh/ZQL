//! Trilingual messages and formatters for `editable_table.rs` (Editable Grid, Batch Bar,
//! Cell Editor Modal, Validation, Staging Parsers, and Optimistic Conflict Modal).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum EditableTableMsg {
        // Locator / staging import errors
        ErrMissingLocatorUpdate => (
            "缺少行定位令牌，无法提交更新。",
            "缺少資料列定位權杖，無法提交更新。",
            "Missing row locator token; cannot commit update."
        ),
        ErrMissingLocatorDelete => (
            "缺少行定位令牌，无法提交删除。",
            "缺少資料列定位權杖，無法提交刪除。",
            "Missing row locator token; cannot commit delete."
        ),
        ErrCsvTooLarge => (
            "CSV 文件超过 10MB，请使用后台流式导入模式。",
            "CSV 檔案超過 10MB，請使用背景串流匯入模式。",
            "CSV file exceeds 10 MB; use streaming import instead."
        ),
        ErrJsonTooLarge => (
            "JSON 文件超过 10MB，请使用后台流式导入模式。",
            "JSON 檔案超過 10MB，請使用背景串流匯入模式。",
            "JSON file exceeds 10 MB; use streaming import instead."
        ),
        ErrJsonNotArray => (
            "JSON 导入必须是对象数组。",
            "JSON 匯入必須為物件陣列。",
            "JSON import payload must be an array of objects."
        ),

        // Cell & row context menu
        MenuCopyCell => ("复制单元格", "複製儲存格", "Copy Cell"),
        NoticeCopiedCell => ("已复制单元格值", "已複製儲存格值", "Cell value copied"),
        MenuCopyRowText => ("复制整行（文本）", "複製整列（文字）", "Copy Row (Text)"),
        NoticeCopiedRowText => ("已复制整行文本", "已複製整列文字", "Row text copied"),
        MenuCopyRowPipe => ("复制整行（管道分隔 |）", "複製整列（管線分隔 |）", "Copy Row (Pipe-delimited |)"),
        NoticeCopiedRowPipe => ("已复制整行 (管道分隔 |)", "已複製整列（管線分隔 |）", "Pipe-delimited row copied"),
        MenuCopyRowInsert => ("复制整行（INSERT SQL）", "複製整列（INSERT SQL）", "Copy Row (INSERT SQL)"),
        NoticeCopiedRowInsert => ("已复制 INSERT 语句", "已複製 INSERT 陳述式", "INSERT statement copied"),
        MenuSetNull => ("设为 NULL", "設為 NULL", "Set NULL"),
        MenuSetEmptyOracle => (
            "设为空字符串 \"\"（Oracle 等同 NULL）",
            "設為空字串 \"\"（Oracle 等同 NULL）",
            "Set Empty String \"\" (NULL in Oracle)"
        ),
        MenuSetEmpty => ("设为空字符串 \"\"", "設為空字串 \"\"", "Set Empty String \"\""),
        MenuFilterByValue => ("按此值筛选", "依此值篩選", "Filter by This Value"),
        MenuEditCellModal => ("弹窗编辑长文本 / JSON", "彈窗編輯長文字 / JSON", "Edit Long Text / JSON…"),
        MenuUnmarkDeleteRow => ("取消删除标记", "取消刪除標記", "Unmark Row for Deletion"),
        MenuMarkDeleteRow => ("标记删除此行", "標記刪除此列", "Mark Row for Deletion"),
        EmptyPageRows => ("当前页暂无数据行", "目前頁面暫無資料列", "No rows on this page"),

        // Batch bar
        BatchValuePlaceholder => ("批量设置的新值...", "批次設定的新值...", "New value for selected rows..."),
        BatchSelectCol => ("选择列", "選擇欄位", "Select Column"),
        BatchApply => ("批量更新", "批次更新", "Apply"),
        BatchSetNull => ("设为 NULL", "設為 NULL", "Set NULL"),
        BatchSetEmptyOracle => ("设为 \"\" (Oracle=NULL)", "設為 \"\" (Oracle=NULL)", "Set \"\" (Oracle=NULL)"),
        BatchSetEmpty => ("设为 \"\"", "設為 \"\"", "Set \"\""),
        BatchDuplicate => ("批量复制", "批次複製", "Duplicate"),
        BatchDelete => ("标记删除", "標記刪除", "Delete"),
        BatchClearSel => ("取消选择", "取消選取", "Clear"),

        // Cell modal & validation banner
        BtnFormatJson => ("格式化 JSON", "格式化 JSON", "Format JSON"),
        OracleEmptyStringHint => (
            "提示：Oracle / 达梦方言中空字符串 \"\" 与 NULL 等价。",
            "提示：Oracle / 達夢方言中空字串 \"\" 與 NULL 等價。",
            "Note: Empty string \"\" is equivalent to NULL in Oracle / Dameng dialects."
        ),
        BadgeJsonMode => ("JSON 模式", "JSON 模式", "JSON Mode"),
        BtnApplyCellEdit => ("应用修改", "套用修改", "Apply"),
        BtnClearValidationErrs => ("清除提示", "清除提示", "Dismiss"),

        // Optimistic concurrency conflict resolution modal
        ConflictTitle => (
            "数据并发冲突解决（Optimistic Concurrency）",
            "資料並行衝突解決（Optimistic Concurrency）",
            "Resolve Data Conflict (Optimistic Concurrency)"
        ),
        ConflictDeletedRemotely => (
            "（已被其他会话删除）",
            "（已被其他工作階段刪除）",
            "(Deleted by another session)"
        ),
        ConflictBadge => ("冲突", "衝突", "Conflict"),
        ConflictColHeader => ("列名", "欄位名稱", "Column"),
        ConflictBaseLabel => ("原始值", "原始值", "Original"),
        ConflictMineLabel => ("我的修改", "我的修改", "Mine"),
        ConflictLatestLabel => ("数据库最新值", "資料庫最新值", "Latest in DB"),
        ConflictTakeLatest => ("采用最新值", "採用最新值", "Take Latest"),
        ConflictKeepMineReinsert => (
            "保留我的修改（将转为新增行）",
            "保留我的修改（將轉為新增列）",
            "Keep Mine (Re-insert Row)"
        ),
        ConflictKeepMine => ("保留我的修改", "保留我的修改", "Keep Mine"),
        ConflictKeepDelete => ("仍删除该行", "仍刪除此列", "Keep Delete"),
        ConflictAcceptDeleted => (
            "确认已删除（清除待删标记）",
            "確認已刪除（清除待刪標記）",
            "Accept Already Deleted"
        ),
        ConflictDeleteRemoteModified => (
            "你标记删除该行，但数据库中该行已被其他会话修改。",
            "你標記刪除此列，但資料庫中該列已被其他工作階段修改。",
            "You marked this row for deletion, but it was modified by another session."
        ),
        ConflictDeleteRemoteDeleted => (
            "你标记删除该行，且该行已在数据库中被其他会话删除。",
            "你標記刪除此列，且該列已在資料庫中被其他工作階段刪除。",
            "You marked this row for deletion, and it was already deleted by another session."
        ),
        BatchErrPrimaryKeyForbidden => (
            "不允许批量修改主键列。",
            "不允許批次修改主鍵欄位。",
            "Batch editing primary key columns is not allowed."
        ),
        BatchErrGeneratedColumnForbidden => (
            "不允许修改只读生成列。",
            "不允許修改唯讀產生欄位。",
            "Editing read-only generated columns is not allowed."
        ),
        BatchErrEmptyStringForbidden => (
            "该列为非字符类型，不允许设为空字符串 \"\"。",
            "此欄位為非字元類型，不允許設為空字串 \"\"。",
            "Empty string \"\" is not allowed for non-character columns."
        ),
        BatchErrNoEligibleRows => (
            "当前选中行均已标记删除或无有效目标行。",
            "目前選取的資料列均已標記刪除或無有效目標列。",
            "No eligible non-deleted selected rows to update."
        ),
    }
}

pub fn format_row_col_validation_err(
    row_1based: usize,
    col_name: &str,
    msg: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("第 {row_1based} 行列「{col_name}」校验失败：{msg}"),
        Locale::ZhTw => format!("第 {row_1based} 列欄位「{col_name}」驗證失敗：{msg}"),
        Locale::En => format!("Row {row_1based}, column \"{col_name}\" validation failed: {msg}"),
    }
}

pub fn format_insert_row_col_validation_err(
    row_1based: usize,
    col_name: &str,
    msg: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("新增第 {row_1based} 行列「{col_name}」校验失败：{msg}"),
        Locale::ZhTw => format!("新增第 {row_1based} 列欄位「{col_name}」驗證失敗：{msg}"),
        Locale::En => {
            format!("Inserted row {row_1based}, column \"{col_name}\" validation failed: {msg}")
        }
    }
}

pub fn format_update_row_col_validation_err(
    row_1based: usize,
    col_name: &str,
    msg: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("更新第 {row_1based} 行列「{col_name}」校验失败：{msg}"),
        Locale::ZhTw => format!("更新第 {row_1based} 列欄位「{col_name}」驗證失敗：{msg}"),
        Locale::En => {
            format!("Updated row {row_1based}, column \"{col_name}\" validation failed: {msg}")
        }
    }
}

pub fn format_col_not_null_err(col_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」不允许为 NULL"),
        Locale::ZhTw => format!("欄位「{col_name}」不允許為 NULL"),
        Locale::En => format!("Column \"{col_name}\" cannot be NULL"),
    }
}

pub fn format_col_int_err(col_name: &str, type_name: &str, val: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」({type_name}) 需要整数，当前值 \"{val}\" 无效"),
        Locale::ZhTw => format!("欄位「{col_name}」({type_name}) 需要整數，目前值 \"{val}\" 無效"),
        Locale::En => {
            format!("Column \"{col_name}\" ({type_name}) expects an integer; \"{val}\" is invalid")
        }
    }
}

pub fn format_col_num_err(col_name: &str, type_name: &str, val: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」({type_name}) 需要数值，当前值 \"{val}\" 无效"),
        Locale::ZhTw => format!("欄位「{col_name}」({type_name}) 需要數值，目前值 \"{val}\" 無效"),
        Locale::En => {
            format!("Column \"{col_name}\" ({type_name}) expects a number; \"{val}\" is invalid")
        }
    }
}

pub fn format_col_bool_err(col_name: &str, type_name: &str, val: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "列「{col_name}」({type_name}) 需要布尔值 (true/false/1/0)，当前值 \"{val}\" 无效"
        ),
        Locale::ZhTw => format!(
            "欄位「{col_name}」({type_name}) 需要布林值 (true/false/1/0)，目前值 \"{val}\" 無效"
        ),
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) expects a boolean (true/false/1/0); \"{val}\" is invalid"
        ),
    }
}

pub fn format_col_json_err(col_name: &str, type_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」({type_name}) 需要合法 JSON 格式"),
        Locale::ZhTw => format!("欄位「{col_name}」({type_name}) 需要有效的 JSON 格式"),
        Locale::En => format!("Column \"{col_name}\" ({type_name}) expects valid JSON"),
    }
}

pub fn format_col_date_err(col_name: &str, type_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」({type_name}) 日期格式无效（期望 YYYY-MM-DD）"),
        Locale::ZhTw => format!("欄位「{col_name}」({type_name}) 日期格式無效（預期 YYYY-MM-DD）"),
        Locale::En => {
            format!("Column \"{col_name}\" ({type_name}) has an invalid date (expected YYYY-MM-DD)")
        }
    }
}

pub fn format_col_datetime_err(col_name: &str, type_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("列「{col_name}」({type_name}) 时间戳格式无效（期望 YYYY-MM-DD HH:MM:SS）")
        }
        Locale::ZhTw => {
            format!("欄位「{col_name}」({type_name}) 時間戳記格式無效（預期 YYYY-MM-DD HH:MM:SS）")
        }
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) has an invalid timestamp (expected YYYY-MM-DD HH:MM:SS)"
        ),
    }
}

pub fn format_col_int_parse_err(
    col_name: &str,
    type_name: &str,
    raw: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」({type_name}) 需要整数，无法解析 \"{raw}\""),
        Locale::ZhTw => format!("欄位「{col_name}」({type_name}) 需要整數，無法解析 \"{raw}\""),
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) expects an integer; cannot parse \"{raw}\""
        ),
    }
}

pub fn format_col_num_parse_err(
    col_name: &str,
    type_name: &str,
    raw: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("列「{col_name}」({type_name}) 需要数值，无法解析 \"{raw}\""),
        Locale::ZhTw => format!("欄位「{col_name}」({type_name}) 需要數值，無法解析 \"{raw}\""),
        Locale::En => {
            format!("Column \"{col_name}\" ({type_name}) expects a number; cannot parse \"{raw}\"")
        }
    }
}

pub fn format_col_bool_parse_err(
    col_name: &str,
    type_name: &str,
    raw: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("列「{col_name}」({type_name}) 需要布尔值 (true/false/1/0)，无法解析 \"{raw}\"")
        }
        Locale::ZhTw => {
            format!(
                "欄位「{col_name}」({type_name}) 需要布林值 (true/false/1/0)，無法解析 \"{raw}\""
            )
        }
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) expects a boolean (true/false/1/0); cannot parse \"{raw}\""
        ),
    }
}

pub fn format_csv_header_err(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("解析 CSV 表头失败：{err}"),
        Locale::ZhTw => format!("解析 CSV 標頭失敗：{err}"),
        Locale::En => format!("Failed to parse CSV header: {err}"),
    }
}

pub fn format_csv_row_err(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("解析 CSV 行失败：{err}"),
        Locale::ZhTw => format!("解析 CSV 資料列失敗：{err}"),
        Locale::En => format!("Failed to parse CSV row: {err}"),
    }
}

pub fn format_json_parse_err(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("解析 JSON 失败：{err}"),
        Locale::ZhTw => format!("解析 JSON 失敗：{err}"),
        Locale::En => format!("Failed to parse JSON: {err}"),
    }
}

pub fn format_fk_jump_menu(ref_table: &str, ref_col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("跳转外键关联行 → {ref_table}.{ref_col}"),
        Locale::ZhTw => format!("跳轉外鍵關聯列 → {ref_table}.{ref_col}"),
        Locale::En => format!("Go to FK Row → {ref_table}.{ref_col}"),
    }
}

pub fn format_batch_selected_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已选中 {count} 行"),
        Locale::ZhTw => format!("已選取 {count} 列"),
        Locale::En => format!("{count} {} selected", en_plural(count, "row", "rows")),
    }
}

pub fn format_cell_modal_title(col_name: &str, row_1based: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("单元格编辑 — {col_name} (第 {row_1based} 行)"),
        Locale::ZhTw => format!("儲存格編輯 — {col_name} (第 {row_1based} 列)"),
        Locale::En => format!("Edit Cell — {col_name} (Row {row_1based})"),
    }
}

pub fn format_cell_json_err(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("JSON 格式错误：{err}"),
        Locale::ZhTw => format!("JSON 格式錯誤：{err}"),
        Locale::En => format!("Invalid JSON: {err}"),
    }
}

pub fn format_validation_banner(
    count: usize,
    row_1based: usize,
    msg: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("校验未通过（共 {count} 处，已阻断提交）· 第 {row_1based} 行：{msg}")
        }
        Locale::ZhTw => {
            format!("驗證未通過（共 {count} 處，已阻斷提交）· 第 {row_1based} 列：{msg}")
        }
        Locale::En => format!(
            "Validation failed ({count} {}, commit blocked) · Row {row_1based}: {msg}",
            en_plural(count, "error", "errors")
        ),
    }
}

pub fn format_col_uint_err(col_name: &str, type_name: &str, val: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("列「{col_name}」({type_name}) 需要非负整数，当前值 \"{val}\" 无效")
        }
        Locale::ZhTw => {
            format!("欄位「{col_name}」({type_name}) 需要非負整數，目前值 \"{val}\" 無效")
        }
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) expects a non-negative integer; \"{val}\" is invalid"
        ),
    }
}

pub fn format_col_uint_parse_err(
    col_name: &str,
    type_name: &str,
    raw: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("列「{col_name}」({type_name}) 需要非负 64 位整数，无法解析 \"{raw}\"")
        }
        Locale::ZhTw => {
            format!("欄位「{col_name}」({type_name}) 需要非負 64 位元整數，無法解析 \"{raw}\"")
        }
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) expects an unsigned 64-bit integer; cannot parse \"{raw}\""
        ),
    }
}

pub fn format_col_non_char_empty_err(col_name: &str, type_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("列「{col_name}」({type_name}) 为非字符类型，不允许设为空字符串 \"\"")
        }
        Locale::ZhTw => {
            format!("欄位「{col_name}」({type_name}) 為非字元類型，不允許設為空字串 \"\"")
        }
        Locale::En => format!(
            "Column \"{col_name}\" ({type_name}) is not a character type and cannot be set to empty string \"\""
        ),
    }
}

pub fn format_batch_limit_exceeded(selected: usize, limit: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("单次批量修改上限为 {limit} 格（当前已选中 {selected} 行），请缩小选择范围。")
        }
        Locale::ZhTw => {
            format!("單次批次修改上限為 {limit} 格（目前已選取 {selected} 列），請縮小選取範圍。")
        }
        Locale::En => format!(
            "Batch edit is limited to {limit} cells at once ({selected} selected); narrow your selection."
        ),
    }
}

pub fn format_default_value_placeholder(expr: &str) -> String {
    let trimmed = expr.trim();
    if trimmed.chars().count() > 24 {
        let short: String = trimmed.chars().take(24).collect();
        format!("DEFAULT ({short}…)")
    } else {
        format!("DEFAULT ({trimmed})")
    }
}
