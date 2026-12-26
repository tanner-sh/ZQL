//! Trilingual messages and formatters for `drawers` (History, Snippets, Large SQL File Execution).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum DrawerMsg {
        // SQL History & Statistics drawer
        HistorySearchPlaceholder => (
            "按关键词搜索 SQL 历史…",
            "依關鍵字搜尋 SQL 歷史…",
            "Search SQL history by keyword…"
        ),
        HistoryEmpty => ("暂无 SQL 执行历史", "暫無 SQL 執行歷史", "No SQL execution history"),
        HistoryLoadIntoEditor => ("载入编辑器", "載入編輯器", "Load"),
        HistoryStatTotal => ("总执行次数", "總執行次數", "Total Runs"),
        HistoryStatSuccess => ("成功", "成功", "Succeeded"),
        HistoryStatFailed => ("失败", "失敗", "Failed"),
        HistorySlowestTop10 => ("最慢查询 TOP 10", "最慢查詢 TOP 10", "Slowest Queries (Top 10)"),
        HistoryMostFailed => ("高频失败 SQL", "高頻失敗 SQL", "Most Frequent Failures"),
        HistoryTopActors => ("活跃执行者", "活躍執行者", "Top Actors"),
        HistoryDrawerTitle => (
            "SQL 执行历史与统计",
            "SQL 執行歷史與統計",
            "SQL History & Statistics"
        ),
        HistoryTabRecords => ("历史记录", "歷史記錄", "History"),
        HistoryTabStats => ("SQL 统计", "SQL 統計", "Stats"),
        HistoryFilterAll => ("全部", "全部", "All"),
        HistoryFilterSuccess => ("成功", "成功", "Success"),
        HistoryFilterFailed => ("失败", "失敗", "Failed"),
        HistoryLoadingRecords => (
            "正在加载 SQL 执行历史...",
            "正在載入 SQL 執行歷史...",
            "Loading SQL history..."
        ),
        HistoryLoadingStats => (
            "正在统计 SQL 执行数据...",
            "正在統計 SQL 執行資料...",
            "Loading SQL statistics..."
        ),
        HistoryStatsUnavailable => (
            "暂无统计数据",
            "暫無統計資料",
            "Statistics unavailable"
        ),
        HistoryLoadMore => ("加载更多", "載入更多", "Load More"),
        HistoryLoadingMore => ("加载中...", "載入中...", "Loading..."),

        // SQL Snippets drawer
        SnippetSearchPlaceholder => (
            "搜索 SQL 片段名称/标签/内容...",
            "搜尋 SQL 片段名稱/標籤/內容...",
            "Search snippets by name, tag, or SQL..."
        ),
        SnippetNamePlaceholder => ("片段名称", "片段名稱", "Snippet name"),
        SnippetTagsPlaceholder => ("标签 (逗号分隔)", "標籤 (逗號分隔)", "Tags (comma-separated)"),
        SnippetSqlPlaceholder => (
            "输入 SQL 模板，支持 :param 命名参数...",
            "輸入 SQL 範本，支援 :param 命名參數...",
            "Enter SQL template (:param placeholders supported)..."
        ),
        SnippetFieldName => ("片段名称", "片段名稱", "Snippet Name"),
        SnippetFieldTags => ("标签", "標籤", "Tags"),
        SnippetFieldSql => ("SQL 模板", "SQL 範本", "SQL Template"),
        SnippetCancelEdit => ("取消编辑", "取消編輯", "Cancel Edit"),
        SnippetUpdate => ("更新片段", "更新片段", "Update Snippet"),
        SnippetSaveNew => ("保存新片段", "儲存新片段", "Save Snippet"),
        SnippetEmpty => ("暂无保存的 SQL 片段", "暫無儲存的 SQL 片段", "No saved SQL snippets"),
        SnippetEditingBadge => ("编辑中", "編輯中", "Editing"),
        SnippetInsert => ("插入", "插入", "Insert"),
        SnippetEdit => ("编辑", "編輯", "Edit"),
        SnippetMoreTooltip => ("更多操作", "更多操作", "More actions"),
        SnippetMenuLoadForm => ("载入编辑表单", "載入編輯表單", "Load into Editor Form"),
        SnippetMenuDelete => ("删除片段", "刪除片段", "Delete Snippet"),
        SnippetDrawerTitle => (
            "SQL 片段与参数模板",
            "SQL 片段與參數範本",
            "SQL Snippets & Templates"
        ),
        SnippetDefaultName => ("新建 SQL 片段", "新增 SQL 片段", "New SQL Snippet"),

        // Large SQL File Execution drawer
        FilePathPlaceholder => (
            "输入本地 .sql 脚本文件绝对路径...",
            "輸入本機 .sql 指令碼檔案絕對路徑...",
            "Enter local .sql script file path..."
        ),
        FilePathRequired => (
            "请先输入 .sql 文件路径",
            "請先輸入 .sql 檔案路徑",
            "Please enter a .sql file path first"
        ),
        FileSubmittingBg => (
            "正在后台提交大 SQL 文件任务...",
            "正在背景提交大型 SQL 檔案任務...",
            "Submitting SQL file execution job..."
        ),
        FileConfirmAction => ("执行 SQL 文件", "執行 SQL 檔案", "Execute SQL File"),
        FileAwaitingConfirm => (
            "等待安全确认...",
            "等待安全確認...",
            "Awaiting safety confirmation..."
        ),
        FileAwaitingConfirmShort => (
            "等待安全确认",
            "等待安全確認",
            "Awaiting safety confirmation"
        ),
        FileReadingAndRunning => (
            "正在后台读取并执行 SQL 文件...",
            "正在背景讀取並執行 SQL 檔案...",
            "Reading and executing SQL file..."
        ),
        FileScriptFailed => ("脚本执行失败", "指令碼執行失敗", "Script execution failed"),
        FileCancelRequested => ("已请求取消执行", "已請求取消執行", "Cancellation requested"),
        FileCancelling => (
            "正在向后端发送取消信号...",
            "正在向後端發送取消訊號...",
            "Cancelling execution..."
        ),
        FileCancelled => (
            "大 SQL 文件执行已取消",
            "大型 SQL 檔案執行已取消",
            "SQL file execution cancelled"
        ),
        FileConfirmCancelled => (
            "已取消安全确认，未执行文件",
            "已取消安全確認，未執行檔案",
            "Safety confirmation cancelled; file was not executed"
        ),
        FileScriptRolledBack => (
            "执行完成并已回滚 (ROLLBACK)",
            "執行完成並已回滾 (ROLLBACK)",
            "Completed and rolled back (ROLLBACK)"
        ),
        FileConnDefaultSchema => ("连接默认", "連線預設", "Connection default"),
        FileConnUnavailable => ("连接不可用", "連線不可用", "Connection unavailable"),
        FileFieldPath => ("SQL 脚本文件路径", "SQL 指令碼檔案路徑", "SQL Script File Path"),
        FileBrowseButton => ("选择文件…", "選擇檔案…", "Browse…"),
        FileBrowsePrompt => (
            "选择要执行的 SQL 文件",
            "選擇要執行的 SQL 檔案",
            "Select a SQL file to execute"
        ),
        FileFieldTxMode => ("事务模式", "交易模式", "Transaction Mode"),
        FileTxAutocommit => ("自动提交", "自動提交", "Autocommit"),
        FileTxSingleScript => ("单事务脚本", "單一交易指令碼", "Single Transaction"),
        FileFieldEofAction => ("文件结束动作", "檔案結束動作", "End-of-File Action"),
        FileEofRollback => ("回滚 (ROLLBACK)", "回滾 (ROLLBACK)", "Rollback"),
        FileEofCommit => ("提交 (COMMIT)", "提交 (COMMIT)", "Commit"),
        FileCancelButton => ("取消", "取消", "Cancel"),
        FileRunButton => ("执行 SQL 文件", "執行 SQL 檔案", "Run SQL File"),
        FileEmptyJobs => (
            "暂无大文件执行记录",
            "暫無大型檔案執行記錄",
            "No SQL file execution records"
        ),
        FileDrawerTitle => ("大 SQL 文件执行", "大型 SQL 檔案執行", "Large SQL File Execution"),
    }
}

pub fn format_count_times(count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 次"),
        Locale::ZhTw => format!("{count} 次"),
        Locale::En => format!(
            "{count} {}",
            en_plural(count.max(0) as u64, "time", "times"),
        ),
    }
}

pub fn format_snippet_used_count(count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("· 使用 {count} 次"),
        Locale::ZhTw => format!("· 使用 {count} 次"),
        Locale::En => format!(
            "· Used {count} {}",
            en_plural(count.max(0) as u64, "time", "times"),
        ),
    }
}

pub fn format_bg_job_submitted(id: i64, status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已提交后台任务 #{id} ({status})"),
        Locale::ZhTw => format!("已提交背景任務 #{id} ({status})"),
        Locale::En => format!("Background job #{id} submitted ({status})"),
    }
}

pub fn format_exec_exception(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行异常: {err}"),
        Locale::ZhTw => format!("執行例外: {err}"),
        Locale::En => format!("Execution error: {err}"),
    }
}

pub fn format_read_file_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取文件失败: {err}"),
        Locale::ZhTw => format!("讀取檔案失敗: {err}"),
        Locale::En => format!("Failed to read file: {err}"),
    }
}

pub fn format_read_task_exception(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取任务异常: {err}"),
        Locale::ZhTw => format!("讀取任務例外: {err}"),
        Locale::En => format!("File read task error: {err}"),
    }
}

pub fn format_script_exec_done(count: usize, elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行完成：{count} 条语句 ({elapsed_ms} ms)"),
        Locale::ZhTw => format!("執行完成：{count} 筆陳述式 ({elapsed_ms} ms)"),
        Locale::En => format!(
            "Completed: {count} {} ({elapsed_ms} ms)",
            en_plural(count, "statement", "statements"),
        ),
    }
}

pub fn format_stream_exec_done(done_count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("流式执行完成：{done_count} 条语句"),
        Locale::ZhTw => format!("串流執行完成：{done_count} 筆陳述式"),
        Locale::En => format!(
            "Streaming completed: {done_count} {}",
            en_plural(done_count.max(0) as u64, "statement", "statements"),
        ),
    }
}

pub fn format_job_statements_progress(done: i64, total: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{done}/{total} 语句"),
        Locale::ZhTw => format!("{done}/{total} 陳述式"),
        Locale::En => format!("{done}/{total} stmts"),
    }
}

pub fn format_failed_lines(start: i64, end: i64, sql: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("失败行 {start}-{end}: {sql}"),
        Locale::ZhTw => format!("失敗行 {start}-{end}: {sql}"),
        Locale::En => format!("Failed L{start}-{end}: {sql}"),
    }
}

pub fn format_history_load_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("加载 SQL 历史失败: {err}"),
        Locale::ZhTw => format!("載入 SQL 歷史失敗: {err}"),
        Locale::En => format!("Failed to load SQL history: {err}"),
    }
}

pub fn format_stream_exec_cancelled(done_count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已取消执行（已完成 {done_count} 条语句）"),
        Locale::ZhTw => format!("已取消執行（已完成 {done_count} 筆陳述式）"),
        Locale::En => format!(
            "Execution cancelled ({done_count} {} completed)",
            en_plural(done_count.max(0) as u64, "statement", "statements"),
        ),
    }
}

pub fn format_stream_exec_rolled_back(done_count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("流式执行完成并已回滚：{done_count} 条语句 (ROLLBACK)"),
        Locale::ZhTw => format!("串流執行完成並已回滾：{done_count} 筆陳述式 (ROLLBACK)"),
        Locale::En => format!(
            "Streaming completed and rolled back: {done_count} {} (ROLLBACK)",
            en_plural(done_count.max(0) as u64, "statement", "statements"),
        ),
    }
}
