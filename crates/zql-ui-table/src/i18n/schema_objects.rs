//! Trilingual messages and formatters for `schema_objects.rs` (Programmable Schema Object Manager).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum SchemaObjectMsg {
        // Placeholders
        FilterPlaceholder => ("过滤对象名...", "篩選物件名稱...", "Filter object name..."),
        ObjectNamePlaceholder => ("对象名称...", "物件名稱...", "Object name..."),

        // Status filters
        StatusAll => ("全部状态", "全部狀態", "All Statuses"),
        StatusAllShort => ("全部", "全部", "All"),
        StatusValidShort => ("有效", "有效", "Valid"),
        StatusInvalidShort => ("失效", "失效", "Invalid"),

        // Actions (wide dock & narrow inline)
        ActionLoadTemplate => ("载入模板", "載入範本", "Template"),
        ActionInvoke => ("调用", "呼叫", "Run"),
        ActionRefreshMv => ("刷新物化视图", "重新整理實體化檢視表", "Refresh MV"),
        ActionEnable => ("启用", "啟用", "Enable"),
        ActionDisable => ("禁用", "停用", "Disable"),
        ActionEnableTrigger => ("启用触发器", "啟用觸發程序", "Enable Trigger"),
        ActionDisableTrigger => ("禁用触发器", "停用觸發程序", "Disable Trigger"),
        DockActionSave => ("创建 / 替换", "建立 / 取代", "Save"),
        InlineActionCreateReplace => ("创建 / 替换", "建立 / 取代", "Create / Replace"),
        TooltipRefreshList => ("刷新列表", "重新整理清單", "Refresh List"),

        // Loading & empty states
        LoadingList => ("加载对象列表...", "載入物件清單...", "Loading objects..."),
        LoadingDetail => ("正在加载对象源码...", "正在載入物件原始碼...", "Loading object source..."),
        SubTabSource => ("SQL 源码", "SQL 原始碼", "SQL Source"),
        ParamsSourceIntrospected => (
            "服务端元数据自省",
            "伺服器端中繼資料自省",
            "Server Metadata Introspection"
        ),
        ParamsSourceDdlFallback => (
            "DDL 源码解析回退",
            "DDL 原始碼解析回退",
            "DDL Source Fallback"
        ),
        EmptyParams => ("未解析到参数签名", "未解析到參數簽章", "No parameter signature found"),
        EmptyDependencies => ("暂无依赖对象信息", "暫無相依物件資訊", "No dependency information"),
        TooltipMoreActions => ("更多对象操作", "更多物件操作", "More Object Actions"),
        MenuLoadStarterDdl => ("载入初始 DDL 模板", "載入初始 DDL 範本", "Load Starter DDL Template"),
        BtnConfirmExec => ("确认执行", "確認執行", "Confirm Execute"),
        DiscardSourceTitle => (
            "放弃未保存的源码修改？",
            "放棄未儲存的原始碼修改？",
            "Discard unsaved source changes?"
        ),
        DiscardSourceDesc => (
            "当前对象源码存在未保存修改，继续切换或重载将丢失这些更改。",
            "目前物件原始碼存在未儲存的修改，繼續切換或重新載入將遺失這些變更。",
            "Current object source has unsaved changes. Continuing will discard them."
        ),
        DiscardSourceConfirm => ("放弃修改", "放棄修改", "Discard Changes"),
    }
}

pub fn format_create_replace_title(kind_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("创建 / 替换{kind_label}"),
        Locale::ZhTw => format!("建立 / 取代{kind_label}"),
        Locale::En => format!("Create / Replace {kind_label}"),
    }
}

pub fn format_drop_kind_title(kind_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除{kind_label}"),
        Locale::ZhTw => format!("刪除{kind_label}"),
        Locale::En => format!("Drop {kind_label}"),
    }
}

pub fn format_drop_kind_menu(kind_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除{kind_label}…"),
        Locale::ZhTw => format!("刪除{kind_label}…"),
        Locale::En => format!("Drop {kind_label}…"),
    }
}

pub fn format_drop_confirm_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确认删除对象 {name}"),
        Locale::ZhTw => format!("確認刪除物件 {name}"),
        Locale::En => format!("Confirm Drop Object {name}"),
    }
}

pub fn format_drop_confirm_desc(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("此操作将永久删除 {name}，请输入对象名称确认。"),
        Locale::ZhTw => format!("此操作將永久刪除 {name}，請輸入物件名稱確認。"),
        Locale::En => format!(
            "This permanently drops {name}. Type the object name to confirm."
        ),
    }
}

pub fn format_exec_success_status(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已执行对象操作：{name}"),
        Locale::ZhTw => format!("已執行物件操作：{name}"),
        Locale::En => format!("Executed object operation: {name}"),
    }
}

pub fn format_exec_with_errors_status(name: &str, count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("已执行 {name}，但存在 {count} 条编译诊断错误（见下方 ALL_ERRORS 面板）")
        }
        Locale::ZhTw => {
            format!("已執行 {name}，但存在 {count} 筆編譯診斷錯誤（見下方 ALL_ERRORS 面板）")
        }
        Locale::En => format!(
            "Executed {name} with {count} compilation {} (see ALL_ERRORS panel below)",
            en_plural(count, "error", "errors")
        ),
    }
}

pub fn format_preview_modal_title(title: &str, count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("SQL 预览 — {title}（{count} 条）"),
        Locale::ZhTw => format!("SQL 預覽 — {title}（{count} 筆）"),
        Locale::En => format!(
            "SQL Preview — {title} ({count} {})",
            en_plural(count, "statement", "statements")
        ),
    }
}

pub fn format_empty_kind_list(kind_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("暂无{kind_label}"),
        Locale::ZhTw => format!("暫無{kind_label}"),
        Locale::En => format!("No {kind_label} found"),
    }
}

pub fn format_sub_tab_params(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("参数列表 ({count})"),
        Locale::ZhTw => format!("參數清單 ({count})"),
        Locale::En => format!("Parameters ({count})"),
    }
}

pub fn format_sub_tab_deps(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("依赖关系 ({count})"),
        Locale::ZhTw => format!("相依關係 ({count})"),
        Locale::En => format!("Dependencies ({count})"),
    }
}

pub fn format_diag_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("编译诊断 (ALL_ERRORS · {count} 条错误)"),
        Locale::ZhTw => format!("編譯診斷 (ALL_ERRORS · {count} 筆錯誤)"),
        Locale::En => format!(
            "Compilation Diagnostics (ALL_ERRORS · {count} {})",
            en_plural(count, "error", "errors")
        ),
    }
}

pub fn format_diag_line_col(line: i32, col: i32, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("第 {line} 行, 列 {col}"),
        Locale::ZhTw => format!("第 {line} 行，第 {col} 欄"),
        Locale::En => format!("Ln {line}, Col {col}"),
    }
}
