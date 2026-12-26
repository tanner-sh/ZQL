//! Trilingual messages and formatters for `workspace`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum WorkspaceMsg {
        TxOutcomeRolledBack => ("已回滚", "已回滾", "Rolled back"),
        TxOutcomeCommitted => ("已提交", "已提交", "Committed"),
        TxOutcomeAutocommit => ("自动提交", "自動提交", "Autocommit"),
        TxOutcomeManualPending => (
            "手动事务尚未结束",
            "手動交易尚未結束",
            "Manual tx open"
        ),
        ScriptCompleted => ("脚本执行完成", "指令碼執行完成", "Script completed"),
        CannotSwitchSchemaBusy => (
            "执行或手动事务进行中，暂时无法切换 Schema",
            "執行或手動交易進行中，暫時無法切換 Schema",
            "Cannot switch schema while a query or manual transaction is active"
        ),
        CannotSwitchConnBusy => (
            "执行或手动事务进行中，暂时无法切换数据库连接",
            "執行或手動交易進行中，暫時無法切換資料庫連線",
            "Cannot switch connection while a query or manual transaction is active"
        ),

        // Dock & toolbar buttons (ultra-short verbs for English wide dock & narrow toolbar)
        DockFormat => ("格式化", "格式化", "Format"),
        DockHistory => ("历史", "歷史", "History"),
        DockSnippets => ("片段", "片段", "Snippets"),
        DockExplain => ("执行计划", "執行計畫", "EXPLAIN"),
        DockCommit => ("提交", "提交", "Commit"),
        DockRollback => ("回滚", "回滾", "Rollback"),
        DockManualTx => ("手动事务", "手動交易", "Manual Tx"),
        DockManualTxShort => ("手动事务", "手動交易", "Tx"),
        DockCancel => ("取消", "取消", "Cancel"),
        DockCancelling => ("取消中", "取消中", "Cancelling"),
        DockRun => ("执行", "執行", "Run"),

        // Confirmation action labels & error sources
        ConfirmExecuteSqlAction => ("执行 SQL", "執行 SQL", "Execute SQL"),
        ErrorSourceSqlWorkspace => ("SQL 工作区", "SQL 工作區", "SQL Workspace"),
        ConfirmExplainAction => (
            "分析执行计划 (EXPLAIN)",
            "分析執行計畫 (EXPLAIN)",
            "Analyze Execution Plan (EXPLAIN)"
        ),
        ConfirmPageFilterAction => (
            "分页/筛选查询结果",
            "分頁/篩選查詢結果",
            "Paginate / Filter Query Results"
        ),
        ConfirmBeginTxAction => ("开启手动事务", "開啟手動交易", "Begin Manual Transaction"),
        TxCommittedStatus => (
            "手动事务已提交 (COMMIT)",
            "手動交易已提交 (COMMIT)",
            "Manual transaction committed (COMMIT)"
        ),
        TxRolledBackStatus => (
            "手动事务已回滚 (ROLLBACK)",
            "手動交易已回滾 (ROLLBACK)",
            "Manual transaction rolled back (ROLLBACK)"
        ),
        SqlCancelledStatus => (
            "SQL 执行已取消",
            "SQL 執行已取消",
            "SQL execution cancelled"
        ),
        TxExpiredClearedStatus => (
            "原手动事务已超时或失效，已同步清理状态",
            "原手動交易已逾時或失效，已同步清除狀態",
            "Previous manual transaction expired or became invalid; state cleared"
        ),
        TxRecoveredStatus => (
            "已同步恢复当前连接上的活跃手动事务",
            "已同步恢復目前連線上的活躍手動交易",
            "Recovered active manual transaction on this connection"
        ),

        // Tooltips & menus
        TooltipFormatSql => (
            "格式化 SQL（选中时格式化选区，否则格式化光标所在语句）(⌘⇧F)",
            "格式化 SQL（選取時格式化選區，否則格式化游標所在陳述式）(⌘⇧F)",
            "Format SQL (selection or statement at cursor) (⌘⇧F)"
        ),
        TooltipHistory => (
            "SQL 执行历史与统计",
            "SQL 執行歷史與統計",
            "SQL Execution History & Stats"
        ),
        TooltipSnippets => ("SQL 片段库", "SQL 片段庫", "SQL Snippets"),
        TooltipExplain => (
            "查看执行计划 (EXPLAIN)",
            "檢視執行計畫 (EXPLAIN)",
            "View Execution Plan (EXPLAIN)"
        ),
        TooltipManualTx => ("开启手动事务", "開啟手動交易", "Begin Manual Transaction"),
        TooltipManualTxReadonly => (
            "只读连接不支持开启手动事务",
            "唯讀連線不支援開啟手動交易",
            "Manual transactions are disabled on read-only connections"
        ),
        TooltipCommitTx => (
            "提交手动事务 (COMMIT)",
            "提交手動交易 (COMMIT)",
            "Commit Transaction (COMMIT)"
        ),
        TooltipRollbackTx => (
            "回滚手动事务 (ROLLBACK)",
            "回滾手動交易 (ROLLBACK)",
            "Rollback Transaction (ROLLBACK)"
        ),
        TooltipRunSql => (
            "执行选中或光标所在当前语句 (⌘↵)",
            "執行選取或游標所在目前陳述式 (⌘↵)",
            "Run selected or current statement (⌘↵)"
        ),
        TooltipRunMenu => (
            "更多执行方式与语句分隔符",
            "更多執行方式與陳述式分隔符號",
            "More run options & statement delimiters"
        ),
        MenuRunInConsole => ("在命令窗口执行", "在命令視窗執行", "Run in Command Console"),
        MenuRunLocalSqlFile => (
            "执行本地 SQL 文件…",
            "執行本機 SQL 檔案…",
            "Execute Local SQL File…"
        ),
        MenuDelimiterLabel => ("语句分隔符", "陳述式分隔符號", "Statement Delimiter"),
        MenuDelimiterSemicolon => ("分号 (;)", "分號 (;)", "Semicolon (;)"),

        // Collapsed results bar & transaction banner
        CollapsedLastFailed => (
            "上次执行失败（点击展开查看）",
            "上次執行失敗（點擊展開檢視）",
            "Last run failed (click to expand)"
        ),
        CollapsedEmpty => ("结果区已折叠", "結果區已摺疊", "Results collapsed"),
        ResultsTitle => ("执行结果", "執行結果", "Results"),
        ExpandResults => ("展开", "展開", "Expand"),
        MaximizeResultsTooltip => ("最大化结果区", "最大化結果區", "Maximize results pane"),
        TxBannerCommit => ("提交 COMMIT", "提交 COMMIT", "COMMIT"),
        TxBannerRollback => ("回滚 ROLLBACK", "回滾 ROLLBACK", "ROLLBACK"),
    }
}

pub fn format_script_stmt_failed(stmt_num: usize, line: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("第 {stmt_num} 条失败（第 {line} 行）"),
        Locale::ZhTw => format!("第 {stmt_num} 筆失敗（第 {line} 行）"),
        Locale::En => format!("Statement #{stmt_num} failed (line {line})"),
    }
}

pub fn format_script_incomplete(status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("脚本未完成（{status}）"),
        Locale::ZhTw => format!("指令碼未完成（{status}）"),
        Locale::En => format!("Script incomplete ({status})"),
    }
}

pub fn format_script_status_text(
    summary: &str,
    successful: usize,
    tx: &str,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("{summary} · 成功 {successful} 条 · {tx} · {elapsed_ms} ms"),
        Locale::ZhTw => format!("{summary} · 成功 {successful} 筆 · {tx} · {elapsed_ms} ms"),
        Locale::En => format!("{summary} · {successful} succeeded · {tx} · {elapsed_ms} ms"),
    }
}

pub fn format_page_size_updated(clamped: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已将每页查询行数设为 {clamped} 行"),
        Locale::ZhTw => format!("已將每頁查詢列數設為 {clamped} 列"),
        Locale::En => format!(
            "Page size set to {clamped} {}",
            en_plural(clamped, "row", "rows"),
        ),
    }
}

pub fn format_dock_running(secs: f32, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("运行中 {secs:.1}s"),
        Locale::ZhTw => format!("執行中 {secs:.1}s"),
        Locale::En => format!("Running {secs:.1}s"),
    }
}

pub fn format_dock_tx_badge(
    stmt_count: usize,
    running_secs: Option<f32>,
    locale: Locale,
) -> String {
    match (locale, running_secs) {
        (Locale::ZhCn, Some(secs)) => format!("事务中 ({stmt_count} 条) · 运行中 {secs:.1}s"),
        (Locale::ZhCn, None) => format!("事务中 ({stmt_count} 条)"),
        (Locale::ZhTw, Some(secs)) => format!("交易中 ({stmt_count} 筆) · 執行中 {secs:.1}s"),
        (Locale::ZhTw, None) => format!("交易中 ({stmt_count} 筆)"),
        (Locale::En, Some(secs)) => format!("Tx ({stmt_count}) · {secs:.1}s"),
        (Locale::En, None) => format!("Tx ({stmt_count})"),
    }
}

pub fn format_query_completed_multi(
    total_sets: usize,
    primary_rows: usize,
    ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("查询完成 · {total_sets} 个结果集（主结果 {primary_rows} 行）· {ms} ms")
        }
        Locale::ZhTw => {
            format!("查詢完成 · {total_sets} 個結果集（主結果 {primary_rows} 列）· {ms} ms")
        }
        Locale::En => format!(
            "Query completed · {total_sets} result {} (primary {primary_rows} {}) · {ms} ms",
            en_plural(total_sets, "set", "sets"),
            en_plural(primary_rows, "row", "rows"),
        ),
    }
}

pub fn format_query_completed_single(rows: usize, ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("查询完成 · {rows} 行 · {ms} ms"),
        Locale::ZhTw => format!("查詢完成 · {rows} 列 · {ms} ms"),
        Locale::En => format!(
            "Query completed · {rows} {} · {ms} ms",
            en_plural(rows, "row", "rows"),
        ),
    }
}

pub fn format_exec_task_error(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行任务异常: {err}"),
        Locale::ZhTw => format!("執行任務例外: {err}"),
        Locale::En => format!("Execution task error: {err}"),
    }
}

pub fn format_explain_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("EXPLAIN 失败: {err}"),
        Locale::ZhTw => format!("EXPLAIN 失敗: {err}"),
        Locale::En => format!("EXPLAIN failed: {err}"),
    }
}

pub fn format_paging_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("分页失败: {err}"),
        Locale::ZhTw => format!("分頁失敗: {err}"),
        Locale::En => format!("Pagination failed: {err}"),
    }
}

pub fn format_begin_tx_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("开启事务失败: {err}"),
        Locale::ZhTw => format!("開啟交易失敗: {err}"),
        Locale::En => format!("Failed to begin transaction: {err}"),
    }
}

pub fn format_finish_tx_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结束事务失败: {err}"),
        Locale::ZhTw => format!("結束交易失敗: {err}"),
        Locale::En => format!("Failed to finish transaction: {err}"),
    }
}

pub fn format_auto_delimiter_label(default_delim: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("自动识别（默认 {default_delim}）"),
        Locale::ZhTw => format!("自動辨識（預設 {default_delim}）"),
        Locale::En => format!("Auto-detect (default {default_delim})"),
    }
}

pub fn format_collapsed_rows(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 行"),
        Locale::ZhTw => format!("{count} 列"),
        Locale::En => format!("{count} {}", en_plural(count, "row", "rows")),
    }
}

pub fn format_tx_banner_text(
    stmt_count: usize,
    schema: Option<&str>,
    locale: Locale,
) -> String {
    match (locale, schema) {
        (Locale::ZhCn, Some(sc)) => format!(
            "手动事务进行中（已执行 {stmt_count} 条语句 · 锁定 Schema: {sc}）— 关闭前请提交或回滚"
        ),
        (Locale::ZhCn, None) => {
            format!("手动事务进行中（已执行 {stmt_count} 条语句）— 关闭前请提交或回滚")
        }
        (Locale::ZhTw, Some(sc)) => format!(
            "手動交易進行中（已執行 {stmt_count} 筆陳述式 · 鎖定 Schema: {sc}）— 關閉前請提交或回滾"
        ),
        (Locale::ZhTw, None) => {
            format!("手動交易進行中（已執行 {stmt_count} 筆陳述式）— 關閉前請提交或回滾")
        }
        (Locale::En, Some(sc)) => format!(
            "Manual transaction active ({stmt_count} {} · Locked schema: {sc}) — Commit or rollback before closing",
            en_plural(stmt_count, "statement", "statements"),
        ),
        (Locale::En, None) => format!(
            "Manual transaction active ({stmt_count} {}) — Commit or rollback before closing",
            en_plural(stmt_count, "statement", "statements"),
        ),
    }
}
