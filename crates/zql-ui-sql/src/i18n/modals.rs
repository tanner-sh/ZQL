//! Trilingual messages and formatters for `params_modal` and `export_modal`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ParamsMsg {
        TypeString => ("文本", "文字", "Text"),
        TypeInt => ("整数", "整數", "Integer"),
        TypeFloat => ("小数", "小數", "Float"),
        TypeBool => ("布尔", "布林", "Boolean"),
        NullBindingHint => (
            "参数将按 SQL NULL 绑定",
            "參數將以 SQL NULL 繫結",
            "Parameter will bind as SQL NULL"
        ),
        SelectTypeTooltip => ("选择参数类型", "選擇參數類型", "Select parameter type"),
        BindNullTooltip => (
            "将该参数绑定为 SQL NULL",
            "將此參數繫結為 SQL NULL",
            "Bind parameter as SQL NULL"
        ),
        ModalTitle => ("绑定 SQL 参数", "繫結 SQL 參數", "Bind SQL Parameters"),
        ModalSubtitle => (
            "检测到命名参数占位符，请填写各参数值后继续执行：",
            "偵測到命名參數預留位置，請填寫各參數值後繼續執行：",
            "Named parameters detected. Enter values to run the query:"
        ),
        Cancel => ("取消", "取消", "Cancel"),
        RunQuery => ("执行查询", "執行查詢", "Run Query"),
    }
}

pub fn format_param_placeholder(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("输入 :{name} 的参数值"),
        Locale::ZhTw => format!("輸入 :{name} 的參數值"),
        Locale::En => format!("Value for :{name}"),
    }
}

zql_core::define_messages! {
    pub enum ExportMsg {
        TargetTablePlaceholder => (
            "目标表名 (SQL INSERT 模式)",
            "目標資料表名稱 (SQL INSERT 模式)",
            "Target table (SQL INSERT mode)"
        ),
        ModalTitle => ("导出查询结果", "匯出查詢結果", "Export Query Results"),
        NotifExportTitle => ("导出查询结果", "匯出查詢結果", "Export Query Results"),
        NotifFullExportTitle => ("完整查询导出", "完整查詢匯出", "Full Query Export"),
        ConfirmFullExportAction => ("完整查询导出", "完整查詢匯出", "Full Query Export"),
        RunningFullExport => (
            "正在执行完整查询导出...",
            "正在執行完整查詢匯出...",
            "Running full query export..."
        ),
        AwaitingProdConfirm => (
            "等待生产环境确认...",
            "等待正式環境確認...",
            "Awaiting production confirmation..."
        ),
        ScopeLoadedBatch => ("当前已加载批次", "目前已載入批次", "Currently loaded batch"),
        ScopeFullQuery => (
            "重新执行完整查询（最多 10 万行）",
            "重新執行完整查詢（最多 10 萬列）",
            "Re-run full query (up to 100,000 rows)"
        ),
        EncodingUtf8Bom => (
            "UTF-8 + BOM（Excel 兼容）",
            "UTF-8 + BOM（相容 Excel）",
            "UTF-8 with BOM (Excel compatible)"
        ),
        EncodingUtf8Plain => ("纯 UTF-8（无 BOM）", "純 UTF-8（無 BOM）", "UTF-8 (no BOM)"),
        LabelFormat => ("导出格式", "匯出格式", "Export Format"),
        LabelScope => ("导出范围", "匯出範圍", "Export Scope"),
        LabelEncoding => ("字符编码", "字元編碼", "Character Encoding"),
        LabelTargetTable => ("目标表名", "目標資料表名稱", "Target Table"),
        Cancel => ("取消", "取消", "Cancel"),
        ChoosePathAndExport => (
            "选择路径并导出…",
            "選擇路徑並匯出…",
            "Choose Path & Export…"
        ),
        FooterFullQueryLimit => (
            "完整查询上限 100,000 行",
            "完整查詢上限 100,000 列",
            "Full query limit: 100,000 rows"
        ),
        TargetTableRequired => (
            "SQL INSERT 导出请先填写目标表名",
            "SQL INSERT 匯出請先填寫目標資料表名稱",
            "Please enter a target table name for SQL INSERT export"
        ),
        RunningBatchExport => (
            "正在后台写入导出文件...",
            "正在背景寫入匯出檔案...",
            "Writing export file in background..."
        ),
        AwaitingSavePath => (
            "正在等待选择保存路径...",
            "正在等待選擇儲存路徑...",
            "Choosing save destination..."
        ),
        CancelExport => ("取消导出", "取消匯出", "Cancel Export"),
        CancellingExport => ("正在取消...", "正在取消...", "Cancelling..."),
        ExportCancelled => ("已取消导出", "已取消匯出", "Export cancelled"),
        SqlTruncatedCellsBlocked => (
            "当前结果集包含被截断的超长单元格，已拦截 SQL INSERT 导出以防写入残缺数据。请改用完整查询导出或其他格式。",
            "目前結果集包含被截斷的超長儲存格，已攔截 SQL INSERT 匯出以防寫入殘缺資料。請改用完整查詢匯出或其他格式。",
            "Result set contains truncated cells; SQL INSERT export is blocked to prevent partial data writes. Use full-query export or another format."
        ),
    }
}

pub fn format_full_export_limit_exceeded(limit: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("完整导出失败：查询结果超过 {limit} 行上限，未写入文件。请缩小查询范围。")
        }
        Locale::ZhTw => {
            format!("完整匯出失敗：查詢結果超過 {limit} 列上限，未寫入檔案。請縮小查詢範圍。")
        }
        Locale::En => format!(
            "Full export failed: query result exceeded the {limit}-row limit; no file was written. Narrow your query."
        ),
    }
}

pub fn format_exported_rows(rows: usize, byte_len: u64, path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已导出 {rows} 行 ({byte_len} 字节) 到 {path}"),
        Locale::ZhTw => format!("已匯出 {rows} 列 ({byte_len} 位元組) 至 {path}"),
        Locale::En => format!(
            "Exported {rows} {} ({byte_len} {}) to {path}",
            en_plural(rows, "row", "rows"),
            en_plural(byte_len, "byte", "bytes"),
        ),
    }
}

pub fn format_export_failed(message: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出失败: {message}"),
        Locale::ZhTw => format!("匯出失敗: {message}"),
        Locale::En => format!("Export failed: {message}"),
    }
}

pub fn format_export_failed_with_code(code: &str, message: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("[{code}] 导出失败: {message}"),
        Locale::ZhTw => format!("[{code}] 匯出失敗: {message}"),
        Locale::En => format!("[{code}] Export failed: {message}"),
    }
}

pub fn format_full_export_done(rows: usize, path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("完整导出完成：{rows} 行 -> {path}"),
        Locale::ZhTw => format!("完整匯出完成：{rows} 列 -> {path}"),
        Locale::En => format!(
            "Full export complete: {rows} {} -> {path}",
            en_plural(rows, "row", "rows"),
        ),
    }
}

pub fn format_task_exception(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("任务异常: {err}"),
        Locale::ZhTw => format!("任務例外: {err}"),
        Locale::En => format!("Task error: {err}"),
    }
}

pub fn format_scope_selected_rows(selected_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已选行 ({selected_count})"),
        Locale::ZhTw => format!("已選列 ({selected_count})"),
        Locale::En => format!(
            "Selected {} ({selected_count})",
            en_plural(selected_count, "row", "rows"),
        ),
    }
}

pub fn format_footer_selected_rows(selected_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("将导出已选 {selected_count} 行"),
        Locale::ZhTw => format!("將匯出已選 {selected_count} 列"),
        Locale::En => format!(
            "Will export {selected_count} selected {}",
            en_plural(selected_count, "row", "rows"),
        ),
    }
}

pub fn format_footer_loaded_batch(row_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前批次 {row_count} 行"),
        Locale::ZhTw => format!("目前批次 {row_count} 列"),
        Locale::En => format!(
            "Current batch: {row_count} {}",
            en_plural(row_count, "row", "rows"),
        ),
    }
}

/// Detect whether a localized/English driver warning string indicates cell/LOB truncation.
pub fn warning_mentions_cell_truncation(warning: &str) -> bool {
    let low = warning.to_ascii_lowercase();
    (low.contains("truncat")
        && (low.contains("cell")
            || low.contains("lob")
            || low.contains("clob")
            || low.contains("blob")
            || low.contains("column")
            || low.contains("value")
            || low.contains("buffer")))
        || (warning.contains("截断")
            && (warning.contains("单元格")
                || warning.contains("缓冲区")
                || warning.contains("超长")))
        || (warning.contains("截斷") && (warning.contains("儲存格") || warning.contains("緩衝區")))
}
