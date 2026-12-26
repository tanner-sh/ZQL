//! Shared modal & drawer dialogs (`TypedConfirmationModal`, `CellViewerModal`, `ModalShell`,
//! `DrawerShell`, shared Export & Optimistic Concurrency Conflict modals).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ModalMsg {
        // TypedConfirmationModal
        ConfirmInputPlaceholder => ("请输入确认文本", "請輸入確認文字", "Type confirmation text"),
        ConfirmExecuteButton => ("确认执行", "確認執行", "Confirm & Run"),
        ConfirmUnscopedDescription => (
            "检测到缺少 WHERE 条件的 UPDATE/DELETE 语句，可能影响整张表数据。请核对以下语句后确认执行：",
            "偵測到缺少 WHERE 條件的 UPDATE/DELETE 陳述式，可能影響整張資料表資料。請核對以下陳述式後確認執行：",
            "Detected UPDATE/DELETE statement(s) without a WHERE clause, which may affect the entire table. Review carefully before confirming:"
        ),
        NoticeBadgeDanger => ("确认", "確認", "CONFIRM"),
        NoticeBadgeInfo => ("提示", "提示", "NOTICE"),
        FullTableWriteRiskBadge => (
            "全表扫描写入风险",
            "全表掃描寫入風險",
            "Full-table Write Risk"
        ),
        CopySqlButton => ("复制 SQL", "複製 SQL", "Copy SQL"),
        ConfirmMatchedBadge => ("已匹配 ✓", "已符合 ✓", "Matched ✓"),
        ConfirmMismatchBadge => ("拼写不匹配", "拼寫不相符", "Mismatch"),
        ConfirmPendingBadge => ("待输入", "待輸入", "Required"),
        ConfirmExactWordPrompt => ("请输入精确确认词", "請輸入精確確認詞", "Type exact confirmation"),
        CancelButton => ("取消", "取消", "Cancel"),
        CancelEscTooltip => ("取消 (Esc)", "取消 (Esc)", "Cancel (Esc)"),
        CloseEscTooltip => ("关闭 (Esc)", "關閉 (Esc)", "Close (Esc)"),

        // Shared Export Modal (`overlays::render_export_modal`)
        ExportCsvBomTitle => ("写入 UTF-8 BOM 头", "寫入 UTF-8 BOM 標頭", "Write UTF-8 BOM"),
        ExportCsvBomHint => (
            "开启后 Excel 直接打开中文 CSV 不会乱码",
            "開啟後 Excel 直接開啟中文 CSV 不會亂碼",
            "Prevents garbled CJK text when opening CSV directly in Excel"
        ),

        // Shared 3-way Optimistic Concurrency Conflict Modal (`overlays::render_conflict_modal`)
        ConflictDeletedRemotely => (
            "（已被其他会话删除）",
            "（已被其他工作階段刪除）",
            "(Deleted by another session)"
        ),
        ConflictBadge => ("冲突", "衝突", "Conflict"),
        ConflictColName => ("列名", "欄位名稱", "Column"),
        ConflictColOriginal => ("原始值", "原始值", "Original"),
        ConflictColMine => ("我的修改", "我的修改", "Mine"),
        ConflictColLatest => ("数据库最新值", "資料庫最新值", "Latest in DB"),

        // CellViewerModal
        CellWrapButton => ("自动换行", "自動換行", "Word Wrap"),
        CellWrapDisableTooltip => ("点击关闭自动换行", "點擊關閉自動換行", "Disable word wrap"),
        CellWrapEnableTooltip => ("点击开启自动换行", "點擊開啟自動換行", "Enable word wrap"),
        CellFormatJsonButton => ("格式化 JSON", "格式化 JSON", "Format JSON"),
        CellCloseTooltip => ("关闭 (Esc)", "關閉 (Esc)", "Close (Esc)"),
        CellCopyRawButton => ("复制原值", "複製原始值", "Copy Raw"),
        CellCopyFormattedButton => ("复制当前文本", "複製目前文字", "Copy Displayed"),
    }
}

pub fn format_confirm_prod_title(action_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("生产环境安全确认 — {action_label}"),
        Locale::ZhTw => format!("正式環境安全確認 — {action_label}"),
        Locale::En => format!("Production Confirmation — {action_label}"),
    }
}

pub fn format_confirm_prod_description(connection_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("目标连接「{connection_name}」为生产环境，请输入完整连接名称以继续执行。")
        }
        Locale::ZhTw => {
            format!("目標連線「{connection_name}」為正式環境，請輸入完整連線名稱以繼續執行。")
        }
        Locale::En => format!(
            "Target connection \"{connection_name}\" is a Production environment. Type the exact connection name to continue."
        ),
    }
}

pub fn format_confirm_unscoped_title(connection_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无 WHERE 条件变更确认 — {connection_name}"),
        Locale::ZhTw => format!("無 WHERE 條件變更確認 — {connection_name}"),
        Locale::En => format!("Unscoped Write Confirmation — {connection_name}"),
    }
}

pub fn format_confirm_high_risk_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("待确认高危语句 ({count} 条)"),
        Locale::ZhTw => format!("待確認高風險陳述式 ({count} 筆)"),
        Locale::En => format!(
            "High-risk {} to confirm ({count})",
            en_plural(count, "statement", "statements")
        ),
    }
}

pub fn format_cell_viewer_title(col_label: &str, row_num: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{col_label} · 第 {row_num} 行"),
        Locale::ZhTw => format!("{col_label} · 第 {row_num} 列"),
        Locale::En => format!("{col_label} · Row {row_num}"),
    }
}

pub fn format_cell_viewer_stats(line_count: usize, char_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{line_count} 行 · {char_count} 字符"),
        Locale::ZhTw => format!("{line_count} 行 · {char_count} 字元"),
        Locale::En => format!(
            "{line_count} {} · {char_count} {}",
            en_plural(line_count, "line", "lines"),
            en_plural(char_count, "char", "chars")
        ),
    }
}

pub fn format_invalid_json_error(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("非合法 JSON：{err}"),
        Locale::ZhTw => format!("無效的 JSON：{err}"),
        Locale::En => format!("Invalid JSON: {err}"),
    }
}

pub fn format_confirm_empty_feedback(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("请先输入完整确认文本「{expected}」后再确认执行"),
        Locale::ZhTw => format!("請先輸入完整確認文字「{expected}」後再確認執行"),
        Locale::En => format!("Enter the exact confirmation text \"{expected}\" before confirming"),
    }
}

pub fn format_confirm_mismatch_feedback(expected: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("输入内容与「{expected}」不匹配，请核对大小写与拼写"),
        Locale::ZhTw => format!("輸入內容與「{expected}」不相符，請核對大小寫與拼寫"),
        Locale::En => {
            format!("Input does not match \"{expected}\". Check spelling and case, then try again.")
        }
    }
}
