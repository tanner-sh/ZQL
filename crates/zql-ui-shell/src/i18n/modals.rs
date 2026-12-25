//! Shared modal dialogs (`TypedConfirmationModal`, `ErrorCenterModal`, `CellViewerModal`).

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
        ConfirmPendingBadge => ("待核对", "待核對", "Pending"),
        ConfirmExactWordPrompt => ("请输入精确确认词", "請輸入精確確認詞", "Type exact confirmation"),
        CancelButton => ("取消", "取消", "Cancel"),

        // ErrorCenterModal
        ErrorCenterTitle => ("错误中心", "錯誤中心", "Error Center"),
        ErrorCenterEmpty => ("暂无错误记录", "暫無錯誤記錄", "No errors recorded"),
        ErrorCopySingleTooltip => ("复制此条错误", "複製此筆錯誤", "Copy error"),
        ErrorCopyAllButton => ("复制全部", "複製全部", "Copy All"),
        ErrorClearButton => ("清空", "清除", "Clear"),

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
        Locale::ZhCn => format!(
            "目标连接「{connection_name}」为生产环境，请输入完整连接名称以继续执行。"
        ),
        Locale::ZhTw => format!(
            "目標連線「{connection_name}」為正式環境，請輸入完整連線名稱以繼續執行。"
        ),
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

pub fn format_error_count_badge(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 条"),
        Locale::ZhTw => format!("{count} 筆"),
        Locale::En => format!("{count} {}", en_plural(count, "item", "items")),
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
