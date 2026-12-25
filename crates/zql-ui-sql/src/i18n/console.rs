//! Trilingual messages and formatters for `command_console`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ConsoleMsg {
        TabTitle => ("命令窗口", "命令視窗", "Command Console"),
        OnErrorStop => ("遇错停止", "遇錯停止", "Stop on Error"),
        OnErrorContinue => ("继续执行", "繼續執行", "Continue on Error"),
        OnErrorStopShort => ("遇错停止", "遇錯停止", "Stop"),
        OnErrorContinueShort => ("继续执行", "繼續執行", "Continue"),
        ClearLog => ("清空日志", "清除日誌", "Clear Log"),
        DockStop => ("停止", "停止", "Stop"),
        DockRun => ("执行脚本", "執行指令碼", "Run"),
        ToolbarRunScript => ("执行脚本", "執行指令碼", "Run Script"),
        ConfirmCancelledSummary => (
            "已取消安全确认，停止执行",
            "已取消安全確認，停止執行",
            "Safety confirmation cancelled; execution stopped"
        ),
        RunningStepByStep => ("正在逐条执行", "正在逐筆執行", "Running statements"),
        PolicyStopBadge => ("策略: 遇错停止", "策略: 遇錯停止", "On Error: Stop"),
        PolicyContinueBadge => ("策略: 继续执行", "策略: 繼續執行", "On Error: Continue"),
        EmptyLogTitle => ("命令窗口日志为空", "命令視窗日誌為空", "No Console Output"),
        EmptyLogHint => (
            "输入多条 SQL 语句并按 ⌘↵ 或点击右上角「执行脚本」（支持仅执行选中语句）",
            "輸入多筆 SQL 陳述式並按 ⌘↵ 或點擊右上角「執行指令碼」（支援僅執行選取陳述式）",
            "Enter SQL statements and press ⌘↵ or click Run (runs selection when highlighted)"
        ),
        CancelledSummary => ("已取消执行", "已取消執行", "Execution cancelled"),
        ConsoleCancelledStatus => (
            "命令窗口执行已取消",
            "命令視窗執行已取消",
            "Command console execution cancelled"
        ),
        SoftWrapOnTooltip => ("关闭自动换行", "關閉自動換行", "Disable Soft Wrap"),
        SoftWrapOffTooltip => ("开启自动换行", "開啟自動換行", "Enable Soft Wrap"),
    }
}

pub fn format_dock_line_badge(ln: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("第 {ln} 行"),
        Locale::ZhTw => format!("第 {ln} 行"),
        Locale::En => format!("Ln {ln}"),
    }
}

pub fn format_stmt_success_summary(rows: usize, affected: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("成功 · {rows} 行结果 / {affected} 行受影响"),
        Locale::ZhTw => format!("成功 · {rows} 列結果 / {affected} 列受影響"),
        Locale::En => format!(
            "OK · {rows} {} / {affected} affected",
            en_plural(rows, "row", "rows"),
        ),
    }
}

pub fn format_confirm_stmt_action(seq: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("命令窗口执行第 {seq} 条语句"),
        Locale::ZhTw => format!("命令視窗執行第 {seq} 筆陳述式"),
        Locale::En => format!("Run console statement #{seq}"),
    }
}

pub fn format_task_exception(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("任务异常: {err}"),
        Locale::ZhTw => format!("任務例外: {err}"),
        Locale::En => format!("Task error: {err}"),
    }
}

pub fn format_console_finished(ok_count: usize, fail_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("命令窗口执行完成：成功 {ok_count} 条，失败 {fail_count} 条"),
        Locale::ZhTw => format!("命令視窗執行完成：成功 {ok_count} 筆，失敗 {fail_count} 筆"),
        Locale::En => format!("Console finished: {ok_count} succeeded, {fail_count} failed"),
    }
}

pub fn format_located_line_badge(ln: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已定位 L{ln}"),
        Locale::ZhTw => format!("已定位 L{ln}"),
        Locale::En => format!("At L{ln}"),
    }
}

pub fn format_jump_line_range(start: usize, end: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("定位 L{start}-{end}"),
        Locale::ZhTw => format!("定位 L{start}-{end}"),
        Locale::En => format!("Go to L{start}-{end}"),
    }
}
