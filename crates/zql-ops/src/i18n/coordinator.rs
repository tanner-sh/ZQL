//! Trilingual messages and formatters for coordinator, cleanup, SQL file executor,
//! command window, and scheduled queries.

use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys for coordinator, SQL file, and scheduled query services.
    pub enum CoordMsg {
        SemaphoreClosed => (
            "后台任务并发信号量已关闭。",
            "背景任務並行號誌已關閉。",
            "Background task concurrency semaphore is closed."
        ),
        TaskAlreadyRunning => (
            "该任务已经在运行。",
            "該任務已在執行中。",
            "This task is already running."
        ),
        KindBackup => ("备份任务", "備份任務", "backup task"),
        KindRestore => ("恢复任务", "還原任務", "restore task"),
        KindScheduledQuery => ("定时导出任务", "排程匯出任務", "scheduled export task"),
        KindSqlFile => ("SQL 文件任务", "SQL 檔案任務", "SQL file task"),
        KindCommandWindow => ("命令窗口任务", "命令視窗任務", "command window task"),
        KindDataTransfer => ("数据传输任务", "資料傳輸任務", "data transfer task"),
        KindMigration => ("数据库迁移任务", "資料庫遷移任務", "database migration task"),
        KindDriverInstall => ("驱动安装任务", "驅動程式安裝任務", "driver installation task"),
        QueueFullBackupRestore => (
            "后台备份/恢复执行队列已满，请等待当前任务完成后重试。",
            "背景備份/還原執行佇列已滿，請等待目前任務完成後重試。",
            "Background backup/restore queue is full; wait for active tasks to finish and retry."
        ),
        QueueFullScheduledQuery => (
            "后台定时导出执行队列已满，请等待当前任务完成后重试。",
            "背景排程匯出執行佇列已滿，請等待目前任務完成後重試。",
            "Background scheduled export queue is full; wait for active tasks to finish and retry."
        ),
        QueueFullScript => (
            "后台脚本执行队列已满，请等待当前任务完成后重试。",
            "背景指令碼執行佇列已滿，請等待目前任務完成後重試。",
            "Background script execution queue is full; wait for active tasks to finish and retry."
        ),
        QueueFullMigration => (
            "后台迁移执行队列已满，请等待当前任务完成后重试。",
            "背景遷移執行佇列已滿，請等待目前任務完成後重試。",
            "Background migration queue is full; wait for active tasks to finish and retry."
        ),
        QueueFullDriverInstall => (
            "正在安装其他驱动组件，请稍后重试。",
            "正在安裝其他驅動程式元件，請稍後重試。",
            "Another driver component is currently being installed; please retry later."
        ),
        ConflictBackupRunning => (
            "当前连接已有备份任务正在运行。",
            "目前連線已有備份任務正在執行。",
            "A backup task is already running on this connection."
        ),
        ConflictRestoreRunning => (
            "当前连接已有恢复任务正在运行。",
            "目前連線已有還原任務正在執行。",
            "A restore task is already running on this connection."
        ),
        ConflictScheduledQueryRunning => (
            "当前连接已有定时导出任务正在运行。",
            "目前連線已有排程匯出任務正在執行。",
            "A scheduled export task is already running on this connection."
        ),
        SqlFileUnscopedMutation => (
            "检测到无 WHERE 的 UPDATE/DELETE，未获得二次确认。",
            "偵測到無 WHERE 的 UPDATE/DELETE，未獲得二次確認。",
            "Detected UPDATE/DELETE without a WHERE clause; confirmation was not provided."
        ),
        CommandWindowEmptyScript => (
            "命令窗口脚本文本不能为空。",
            "命令視窗指令碼內容不能為空。",
            "Command window script cannot be empty."
        ),
        CommandWindowTitle => (
            "命令窗口",
            "命令視窗",
            "Command Window"
        ),
        CommandWindowCancelled => (
            "执行已被用户取消",
            "執行已被使用者取消",
            "Execution cancelled by user"
        ),
        ScriptRequestedRollback => (
            "脚本请求回滚",
            "指令碼請求回滾",
            "Script requested rollback"
        ),
        ScheduledQueryNameEmpty => (
            "任务名称不能为空。",
            "任務名稱不能為空。",
            "Task name cannot be empty."
        ),
        ScheduledQueryReadonlyRequired => (
            "定时导出仅允许保存单条只读查询语句。",
            "排程匯出僅允許儲存單條唯讀查詢陳述式。",
            "Scheduled exports only allow saving a single read-only query statement."
        ),
        ScheduledQueryConnectionImmutable => (
            "不能改变定时任务所属的连接。",
            "無法變更排程任務所屬的連線。",
            "Cannot change the connection of an existing scheduled query."
        ),
        ScheduledQueryCancelled => (
            "定时导出已取消。",
            "排程匯出已取消。",
            "Scheduled export was cancelled."
        ),
        ScheduledQueryRunningCannotDelete => (
            "定时导出任务正在运行中，请先取消后再删除。",
            "排程匯出任務正在執行中，請先取消後再刪除。",
            "Scheduled export task is currently running; cancel it before deleting."
        ),
        ScheduledQueryActiveRunCannotDelete => (
            "定时导出任务存在运行中的执行记录，无法删除。",
            "排程匯出任務存在執行中的記錄，無法刪除。",
            "Scheduled export task has active run records and cannot be deleted."
        ),
    }
}

pub(crate) fn format_script_concurrency_limit(running: usize, limit: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "当前连接已有 {running} 个脚本任务运行中（同连接并发上限 {limit}），请等待完成后再提交。"
        ),
        Locale::ZhTw => format!(
            "目前連線已有 {running} 個指令碼任務執行中（同連線並行上限 {limit}），請等待完成後再提交。"
        ),
        Locale::En => format!(
            "{running} script {} already running on this connection (per-connection concurrency limit: {limit}); wait for completion before submitting.",
            en_plural(running, "task is", "tasks are")
        ),
    }
}

pub(crate) fn format_conflict_with_restore(existing_title: &str, incoming: CoordMsg) -> String {
    let locale = current_locale();
    let kind = incoming.get(locale);
    match locale {
        Locale::ZhCn => {
            format!("当前连接正在执行恢复任务「{existing_title}」，无法同时启动{kind}。")
        }
        Locale::ZhTw => {
            format!("目前連線正在執行還原任務「{existing_title}」，無法同時啟動{kind}。")
        }
        Locale::En => format!(
            "A restore task \"{existing_title}\" is currently running on this connection; cannot start {kind} at the same time."
        ),
    }
}

pub(crate) fn format_conflict_scheduled_query_busy(
    existing_kind: CoordMsg,
    existing_title: &str,
) -> String {
    let locale = current_locale();
    let kind = existing_kind.get(locale);
    match locale {
        Locale::ZhCn => {
            format!("当前连接正在执行{kind}「{existing_title}」，无法同时启动定时导出。")
        }
        Locale::ZhTw => {
            format!("目前連線正在執行{kind}「{existing_title}」，無法同時啟動排程匯出。")
        }
        Locale::En => format!(
            "Connection is currently running {kind} \"{existing_title}\"; cannot start scheduled export at the same time."
        ),
    }
}

pub(crate) fn format_conflict_heavy_op_busy(
    existing_kind: CoordMsg,
    existing_title: &str,
) -> String {
    let locale = current_locale();
    let kind = existing_kind.get(locale);
    match locale {
        Locale::ZhCn => format!(
            "当前连接正在执行{kind}「{existing_title}」，同一连接不能同时执行备份、恢复或定时导出。"
        ),
        Locale::ZhTw => format!(
            "目前連線正在執行{kind}「{existing_title}」，同一連線不能同時執行備份、還原或排程匯出。"
        ),
        Locale::En => format!(
            "Connection is currently running {kind} \"{existing_title}\"; backup, restore, and scheduled export cannot run concurrently on the same connection."
        ),
    }
}

pub(crate) fn format_cleanup_query_expired_uploads(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("查询过期恢复上传记录失败：{err}"),
        Locale::ZhTw => format!("查詢過期還原上傳記錄失敗：{err}"),
        Locale::En => format!("Failed to query expired restore upload records: {err}"),
    }
}

pub(crate) fn format_cleanup_read_expired_uploads(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取过期恢复上传记录失败：{err}"),
        Locale::ZhTw => format!("讀取過期還原上傳記錄失敗：{err}"),
        Locale::En => format!("Failed to read expired restore upload records: {err}"),
    }
}

pub(crate) fn format_cleanup_parse_expired_uploads(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析过期上传记录失败：{err}"),
        Locale::ZhTw => format!("解析過期上傳記錄失敗：{err}"),
        Locale::En => format!("Failed to parse expired upload record: {err}"),
    }
}

pub(crate) fn format_cleanup_query_active_uploads(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("查询有效恢复上传记录失败：{err}"),
        Locale::ZhTw => format!("查詢有效還原上傳記錄失敗：{err}"),
        Locale::En => format!("Failed to query active restore upload records: {err}"),
    }
}

pub(crate) fn format_cleanup_read_active_uploads(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取有效恢复上传记录失败：{err}"),
        Locale::ZhTw => format!("讀取有效還原上傳記錄失敗：{err}"),
        Locale::En => format!("Failed to read active restore upload records: {err}"),
    }
}

pub(crate) fn format_cleanup_query_expired_staging(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("查询过期失败暂存记录失败：{err}"),
        Locale::ZhTw => format!("查詢過期失敗暫存記錄失敗：{err}"),
        Locale::En => format!("Failed to query expired failed staging records: {err}"),
    }
}

pub(crate) fn format_cleanup_read_expired_staging(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取过期失败暂存记录失败：{err}"),
        Locale::ZhTw => format!("讀取過期失敗暫存記錄失敗：{err}"),
        Locale::En => format!("Failed to read expired failed staging records: {err}"),
    }
}

pub(crate) fn format_cleanup_parse_expired_staging(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析失败暂存记录失败：{err}"),
        Locale::ZhTw => format!("解析失敗暫存記錄失敗：{err}"),
        Locale::En => format!("Failed to parse failed staging record: {err}"),
    }
}

pub(crate) fn format_sql_file_open_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("打开 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("開啟 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to open SQL file: {err}"),
    }
}

pub(crate) fn format_sql_file_read_header_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 SQL 文件头失败：{err}"),
        Locale::ZhTw => format!("讀取 SQL 檔案標頭失敗：{err}"),
        Locale::En => format!("Failed to read SQL file header: {err}"),
    }
}

pub(crate) fn format_sql_file_seek_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("定位 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("定位 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to seek SQL file: {err}"),
    }
}

pub(crate) fn format_sql_file_read_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("讀取 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to read SQL file: {err}"),
    }
}

pub(crate) fn format_sql_file_read_utf16_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取 UTF-16 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("讀取 UTF-16 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to read UTF-16 SQL file: {err}"),
    }
}

pub(crate) fn format_sql_file_access_failed(path: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法访问 SQL 文件「{path}」：{err}"),
        Locale::ZhTw => format!("無法存取 SQL 檔案「{path}」：{err}"),
        Locale::En => format!("Failed to access SQL file \"{path}\": {err}"),
    }
}

pub(crate) fn format_sql_file_commit_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("提交 SQL 文件事务失败：{err}"),
        Locale::ZhTw => format!("提交 SQL 檔案交易失敗：{err}"),
        Locale::En => format!("Failed to commit SQL file transaction: {err}"),
    }
}

pub(crate) fn format_sql_file_executed_statements(count: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已成功执行 {count} 条语句"),
        Locale::ZhTw => format!("已成功執行 {count} 條陳述式"),
        Locale::En => format!(
            "Successfully executed {count} {}",
            en_plural(count, "statement", "statements")
        ),
    }
}

pub(crate) fn format_cmd_returned_rows(count: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("返回 {count} 行"),
        Locale::ZhTw => format!("傳回 {count} 列"),
        Locale::En => format!("Returned {count} {}", en_plural(count, "row", "rows")),
    }
}

pub(crate) fn format_cmd_affected_rows(count: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("影响 {count} 行"),
        Locale::ZhTw => format!("影響 {count} 列"),
        Locale::En => format!("Affected {count} {}", en_plural(count, "row", "rows")),
    }
}

pub(crate) fn format_cmd_log_ok(
    index: usize,
    start_line: usize,
    end_line: usize,
    ms: i64,
    msg: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("[#{index} 行 {start_line}-{end_line}] OK ({ms}ms): {msg}"),
        Locale::ZhTw => format!("[#{index} 行 {start_line}-{end_line}] OK ({ms}ms): {msg}"),
        Locale::En => format!("[#{index} lines {start_line}-{end_line}] OK ({ms}ms): {msg}"),
    }
}

pub(crate) fn format_cmd_compile_error(line: i32, position: i32, text: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("编译错误 (行 {line} 列 {position}): {text}"),
        Locale::ZhTw => format!("編譯錯誤 (第 {line} 行第 {position} 欄): {text}"),
        Locale::En => format!("Compilation error (line {line}, col {position}): {text}"),
    }
}

pub(crate) fn format_cmd_log_error(
    index: usize,
    start_line: usize,
    end_line: usize,
    msg: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("[#{index} 行 {start_line}-{end_line}] ERROR: {msg}"),
        Locale::ZhTw => format!("[#{index} 行 {start_line}-{end_line}] ERROR: {msg}"),
        Locale::En => format!("[#{index} lines {start_line}-{end_line}] ERROR: {msg}"),
    }
}

pub(crate) fn format_cmd_sync_status_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("更新命令窗口任务状态失败：{err}"),
        Locale::ZhTw => format!("更新命令視窗任務狀態失敗：{err}"),
        Locale::En => format!("Failed to update command window job status: {err}"),
    }
}

pub fn format_tx_rollback_failed(cause: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{cause}。事务回滚失败：{err}"),
        Locale::ZhTw => format!("{cause}。交易回滾失敗：{err}"),
        Locale::En => format!("{cause}. Transaction rollback failed: {err}"),
    }
}

pub(crate) fn format_scheduled_query_row_limit_exceeded(limit: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("查询结果超过 {limit} 行上限，未生成导出文件。请缩小查询范围。")
        }
        Locale::ZhTw => {
            format!("查詢結果超過 {limit} 列上限，未產生匯出檔案。請縮小查詢範圍。")
        }
        Locale::En => format!(
            "Query result exceeded the {limit}-row limit; export file was not created. Please narrow your query."
        ),
    }
}

pub(crate) fn format_scheduled_query_exported_rows(count: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已导出 {count} 行"),
        Locale::ZhTw => format!("已匯出 {count} 列"),
        Locale::En => format!("Exported {count} {}", en_plural(count, "row", "rows")),
    }
}
