//! Trilingual messages and formatters for `routine_invoke.rs` (Stored Procedure & Function invocation modal).

use zql_core::i18n::Locale;

zql_core::define_messages! {
    pub enum RoutineInvokeMsg {
        // Placeholders
        ParamNamePlaceholder => ("参数名", "參數名稱", "Param name"),
        ParamValuePlaceholder => ("输入参数值...", "輸入參數值...", "Enter value..."),

        // Column headers
        ColHeaderParamName => ("参数名", "參數名稱", "Parameter"),
        ColHeaderDirection => ("参数方向", "參數方向", "Direction"),
        ColHeaderType => ("数据类型", "資料類型", "Data Type"),
        ColHeaderValue => ("参数值", "參數值", "Value"),
        ColHeaderNull => ("置空", "設空", "NULL"),

        // Hints & badges
        EmptyParamsHint => (
            "当前例程无入参签名，可直接调用，或点击右上角「添加参数」手动添加。",
            "目前常式無參數簽章，可直接呼叫，或點擊右上角「新增參數」手動新增。",
            "This routine has no parameter signature. Invoke directly or click \"Add Parameter\" above."
        ),
        OutValueCaptureHint => (
            "← 执行后捕获 OUT 返回值",
            "← 執行後擷取 OUT 回傳值",
            "← Captured from OUT parameter after execution"
        ),
        ExplicitNullHint => (
            "已显式绑定 SQL NULL",
            "已明確繫結 SQL NULL",
            "Explicitly bound to SQL NULL"
        ),
        BtnCopySql => ("复制 SQL", "複製 SQL", "Copy SQL"),
        BtnCopyOutput => ("复制输出", "複製輸出", "Copy Output"),
        EmptyConsoleOutput => (
            "（无警告或 DBMS_OUTPUT 输出）",
            "（無警告或 DBMS_OUTPUT 輸出）",
            "(No warnings or DBMS_OUTPUT lines)"
        ),
        SourceIntrospected => ("服务端自省", "伺服器端自省", "Introspected"),
        SourceDdlFallback => ("DDL 解析", "DDL 解析", "DDL Parsed"),
        BtnAddParam => ("添加参数", "新增參數", "Add Parameter"),
        RemoveParamTooltip => ("移除参数", "移除參數", "Remove parameter"),
        BtnBgInvoke => (
            "后台调用（派发至命令窗口）",
            "背景呼叫（派發至命令視窗）",
            "Run in Command Console"
        ),
        BtnCancelExec => ("取消执行", "取消執行", "Cancel Execution"),
        BtnFgInvoke => ("前台立即调用", "前景立即呼叫", "Invoke Now"),
        StatusCancelled => (
            "已取消例程执行。",
            "已取消常式執行。",
            "Routine execution cancelled."
        ),
        BtnSwitchBgAfterTimeout => (
            "转至命令窗口后台执行",
            "轉至命令視窗背景執行",
            "Run in Command Console"
        ),
    }
}

pub fn format_prod_invoke_action(kind_label: &str, name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("调用{kind_label} ({name})"),
        Locale::ZhTw => format!("呼叫{kind_label} ({name})"),
        Locale::En => format!("Invoke {kind_label} ({name})"),
    }
}

pub fn format_invoke_done_status(name: &str, elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{name}调用完成（{elapsed_ms} ms）"),
        Locale::ZhTw => format!("{name}呼叫完成（{elapsed_ms} ms）"),
        Locale::En => format!("{name} invoked ({elapsed_ms} ms)"),
    }
}

pub fn format_cmd_window_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("命令窗口: {name}"),
        Locale::ZhTw => format!("命令視窗: {name}"),
        Locale::En => format!("Console: {name}"),
    }
}

pub fn format_dispatched_bg_status(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已派发 {name} 至后台命令窗口执行"),
        Locale::ZhTw => format!("已派發 {name} 至背景命令視窗執行"),
        Locale::En => format!("Dispatched {name} to Command Console"),
    }
}

pub fn format_invoke_done_badge(elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("调用完成 · {elapsed_ms} ms"),
        Locale::ZhTw => format!("呼叫完成 · {elapsed_ms} ms"),
        Locale::En => format!("Completed · {elapsed_ms} ms"),
    }
}

pub fn format_warnings_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行警告 ({count})"),
        Locale::ZhTw => format!("執行警告 ({count})"),
        Locale::En => format!("Warnings ({count})"),
    }
}

pub fn format_result_set_tab(index_1based: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结果集 {index_1based}"),
        Locale::ZhTw => format!("結果集 {index_1based}"),
        Locale::En => format!("Result {index_1based}"),
    }
}

pub fn format_console_output_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("控制台输出 / SQLWarning / DBMS_OUTPUT ({count})"),
        Locale::ZhTw => format!("主控台輸出 / SQLWarning / DBMS_OUTPUT ({count})"),
        Locale::En => format!("Console Output / SQLWarning / DBMS_OUTPUT ({count})"),
    }
}

pub fn format_modal_title(kind_label: &str, name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("调用{kind_label} — {name}"),
        Locale::ZhTw => format!("呼叫{kind_label} — {name}"),
        Locale::En => format!("Invoke {kind_label} — {name}"),
    }
}

pub fn format_param_list_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("参数列表 ({count})"),
        Locale::ZhTw => format!("參數清單 ({count})"),
        Locale::En => format!("Parameters ({count})"),
    }
}

pub fn format_result_set_truncated(shown: usize, total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!(
                "结果集已截断：当前仅展示前 {shown} 行（共返回 {total} 行），完整结果请使用后台命令窗口查看。"
            )
        }
        Locale::ZhTw => {
            format!(
                "結果集已截斷：目前僅顯示前 {shown} 列（共回傳 {total} 列），完整結果請使用背景命令視窗檢視。"
            )
        }
        Locale::En => format!(
            "Result set truncated: showing first {shown} of {total} rows. Run in Command Console to inspect full output."
        ),
    }
}

pub fn format_timeout_bg_hint(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("{err} · 建议改用「后台调用（派发至命令窗口）」异步执行长耗时例程。")
        }
        Locale::ZhTw => {
            format!("{err} · 建議改用「背景呼叫（派發至命令視窗）」非同步執行長耗時常式。")
        }
        Locale::En => {
            format!("{err} · Tip: Use \"Run in Command Console\" for long-running routines.")
        }
    }
}

pub fn format_param_type_err(name: &str, type_hint: &str, raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("参数「{name}」({type_hint}) 无法解析值 \"{raw}\""),
        Locale::ZhTw => format!("參數「{name}」({type_hint}) 無法解析值 \"{raw}\""),
        Locale::En => format!("Parameter \"{name}\" ({type_hint}) cannot parse value \"{raw}\""),
    }
}
