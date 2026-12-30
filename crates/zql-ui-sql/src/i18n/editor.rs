//! Trilingual messages and formatters for `editor` and `editor::popup`.

use zql_core::i18n::Locale;

zql_core::define_messages! {
    pub enum EditorMsg {
        CompletionKeyword => ("关键字", "關鍵字", "Keyword"),
        DiagnosticSource => ("ZQL Schema 检查", "ZQL Schema 檢查", "ZQL Schema Check"),
        SwitchConnTooltipEmpty => (
            "切换当前标签页数据库连接",
            "切換目前分頁資料庫連線",
            "Switch database connection for this tab"
        ),
        SchemaLockedTooltip => (
            "手动事务进行中，当前执行 Schema 已锁定",
            "手動交易進行中，目前執行 Schema 已鎖定",
            "Execution schema is locked during a manual transaction"
        ),
        SwitchSchemaTooltip => (
            "切换当前标签页执行 Schema",
            "切換目前分頁執行 Schema",
            "Switch execution schema for this tab"
        ),
        CtxAddSnippetSelection => (
            "加入 SQL 片段库（选中）",
            "加入 SQL 片段庫（已選）",
            "Save Selection to Snippets"
        ),
        CtxAddSnippet => ("加入 SQL 片段库", "加入 SQL 片段庫", "Save to Snippets"),
        CtxRunSelection => ("执行选中语句", "執行選取陳述式", "Run Selected SQL"),
        CtxRunCurrent => ("执行当前语句", "執行目前陳述式", "Run Current Statement"),
        CtxFormatSql => ("格式化 SQL", "格式化 SQL", "Format SQL"),
        CtxGotoDefinition => ("跳转到对象定义", "跳轉至物件定義", "Go to Definition"),
        CtxToggleLineComment => ("切换行注释 (--)", "切換行註解 (--)", "Toggle Line Comment"),
        CtxToggleBlockComment => (
            "切换块注释 (/* ... */)",
            "切換區塊註解 (/* ... */)",
            "Toggle Block Comment"
        ),
        CtxToggleCase => ("切换大小写", "切換大小寫", "Toggle Case"),
        CtxFind => ("查找…", "尋找…", "Find…"),
        CtxFindReplace => ("查找并替换…", "尋找與取代…", "Find and Replace…"),
        CtxCut => ("剪切", "剪下", "Cut"),
        CtxCopy => ("复制", "複製", "Copy"),
        CtxPaste => ("粘贴", "貼上", "Paste"),
        CtxSelectAll => ("全选", "全選", "Select All"),
        CtxExplain => (
            "查看执行计划 (EXPLAIN)",
            "檢視執行計畫 (EXPLAIN)",
            "Execution Plan (EXPLAIN)"
        ),
        CtxCopySelection => ("复制选中 SQL", "複製選取 SQL", "Copy Selected SQL"),
        CtxCopyCurrent => ("复制当前语句", "複製目前陳述式", "Copy Current Statement"),
        PopupTitle => ("智能补全", "智慧補全", "Autocomplete"),
        PopupKeySelect => ("选择", "選擇", "Select"),
        PopupKeyConfirm => ("确认", "確認", "Accept"),
        SoftWrapOnTooltip => ("关闭自动换行", "關閉自動換行", "Disable Soft Wrap"),
        SoftWrapOffTooltip => ("开启自动换行", "開啟自動換行", "Enable Soft Wrap"),
        CtxToggleSoftWrap => ("自动换行", "自動換行", "Soft Wrap"),
    }
}

pub fn format_dialect_function(dialect_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{dialect_label} 函数"),
        Locale::ZhTw => format!("{dialect_label} 函式"),
        Locale::En => format!("{dialect_label} function"),
    }
}

pub fn format_unknown_object_diagnostic(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前 Schema 中未找到对象「{name}」"),
        Locale::ZhTw => format!("目前 Schema 中找不到物件「{name}」"),
        Locale::En => format!("Object \"{name}\" not found in current schema"),
    }
}

pub fn format_object_structure_tab_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{name} · 结构"),
        Locale::ZhTw => format!("{name} · 結構"),
        Locale::En => format!("{name} · Structure"),
    }
}

pub fn format_tab_conn_tooltip(
    name: &str,
    dialect: &str,
    env_tag: &str,
    readonly: bool,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            let ro = if readonly { " · 只读" } else { "" };
            format!("{name}（{dialect}{env_tag}{ro}）— 点击切换当前标签页连接")
        }
        Locale::ZhTw => {
            let ro = if readonly { " · 唯讀" } else { "" };
            format!("{name}（{dialect}{env_tag}{ro}）— 點擊切換目前分頁連線")
        }
        Locale::En => {
            let ro = if readonly { " · Read-only" } else { "" };
            format!("{name} ({dialect}{env_tag}{ro}) — Click to switch tab connection")
        }
    }
}

pub fn format_running_elapsed(secs: f32, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("运行中 · {secs:.1}s"),
        Locale::ZhTw => format!("執行中 · {secs:.1}s"),
        Locale::En => format!("Running · {secs:.1}s"),
    }
}

pub fn format_unknown_object_pill(name: &str, line: u32, total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("未知对象: {name} (L{line} · 共 {total} 处)"),
        Locale::ZhTw => format!("未知物件: {name} (L{line} · 共 {total} 處)"),
        Locale::En => format!("Unknown: {name} (L{line} · {total} total)"),
    }
}

pub fn format_delimiter_badge(delim: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("分隔符 {delim}"),
        Locale::ZhTw => format!("分隔符號 {delim}"),
        Locale::En => format!("Delimiter {delim}"),
    }
}
