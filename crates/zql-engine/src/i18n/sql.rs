//! Trilingual message catalog and formatters for SQL execution, policies, explain insights, and sessions.

use std::fmt::Debug;
use zql_core::DbType;
use zql_core::i18n::{Locale, current_locale};

zql_core::define_messages! {
    /// Static trilingual message keys for SQL execution, transaction policies, explain, and sessions.
    pub enum SqlMsg {
        // SQL execution & registry
        ExecutionIdInUse => (
            "该执行编号正在使用。",
            "該執行編號正在使用中。",
            "This execution ID is already in use."
        ),
        TxConfigChanged => (
            "连接配置已变更，请回滚旧事务并重新开启。",
            "連線設定已變更，請回滾舊交易並重新開啟。",
            "Connection configuration has changed; roll back the existing transaction and start a new one."
        ),
        SqlStatementEmpty => (
            "SQL 语句不能为空。",
            "SQL 陳述式不能為空。",
            "SQL statement cannot be empty."
        ),
        ReadonlyChannelSingleQueryOnly => (
            "只读查询通道仅允许执行单条只读查询语句。",
            "唯讀查詢通道僅允許執行單一唯讀查詢陳述式。",
            "The read-only query channel only permits a single read-only query statement."
        ),
        ScriptNoExecutableStatements => (
            "脚本中不包含可执行的 SQL 语句。",
            "指令碼中不包含可執行的 SQL 陳述式。",
            "Script contains no executable SQL statements."
        ),
        PageOffsetExceeded => (
            "分页偏移量不能超过 1000000。",
            "分頁位移量不能超過 1000000。",
            "Pagination offset cannot exceed 1,000,000."
        ),
        PageQueryReadonlySelectOnly => (
            "分页查询仅支持只读 SELECT 语句。",
            "分頁查詢僅支援唯讀 SELECT 陳述式。",
            "Paginated queries only support read-only SELECT statements."
        ),
        ExplainReadonlyQueryOnly => (
            "执行计划仅支持只读查询语句。",
            "執行計畫僅支援唯讀查詢陳述式。",
            "Execution plans only support read-only query statements."
        ),
        TxStateLockError => (
            "事务状态锁异常。",
            "交易狀態鎖定異常。",
            "Transaction state lock error."
        ),
        ActiveManualTxExists => (
            "当前连接上已有未结束的手动事务，请先提交或回滚。",
            "目前連線已有未結束的手動交易，請先提交或回滾。",
            "An active manual transaction already exists on this connection; commit or roll it back first."
        ),
        ManualTxNotFoundOrTimedOut => (
            "手动事务不存在或已超时回滚。",
            "手動交易不存在或已逾時回滾。",
            "Manual transaction not found or already rolled back due to timeout."
        ),
        ManualTxBusyExecuting => (
            "该手动事务正在执行上一条语句。",
            "該手動交易正在執行上一條陳述式。",
            "This manual transaction is currently executing another statement."
        ),
        ManualTxNotOwnedOperate => (
            "不能操作其他用户的手动事务。",
            "無法操作其他使用者的手動交易。",
            "Cannot operate on another user's manual transaction."
        ),
        ManualTxFinishing => (
            "事务正在结束。",
            "交易正在結束。",
            "Transaction is currently finishing."
        ),
        ManualTxNotFoundOrEnded => (
            "手动事务不存在或已结束。",
            "手動交易不存在或已結束。",
            "Manual transaction not found or already ended."
        ),
        ManualTxBusyRetry => (
            "事务正在执行语句或结束，请稍后重试。",
            "交易正在執行陳述式或結束中，請稍後重試。",
            "Transaction is executing a statement or finishing; please retry shortly."
        ),
        ManualTxNotOwnedFinish => (
            "不能提交或回滚其他用户的手动事务。",
            "無法提交或回滾其他使用者的手動交易。",
            "Cannot commit or roll back another user's manual transaction."
        ),
        ManualTxAlreadyFinishing => (
            "该手动事务正在提交或回滚。",
            "該手動交易正在提交或回滾。",
            "This manual transaction is already committing or rolling back."
        ),

        // Explain insights
        ExplainFullScanTitle => (
            "检测到全表扫描",
            "偵測到全表掃描",
            "Full table scan detected"
        ),
        ExplainFullScanDetail => (
            "执行计划包含全表扫描（Seq Scan / SCAN），大表场景下建议检查 WHERE 条件是否命中索引。",
            "執行計畫包含全表掃描（Seq Scan / SCAN），大資料表場景下建議檢查 WHERE 條件是否命中索引。",
            "Execution plan includes a full scan (Seq Scan / SCAN). For large tables, verify that WHERE predicates use an index."
        ),
        ExplainTempSortTitle => (
            "检测到临时表或外部排序",
            "偵測到暫存資料表或外部排序",
            "Temporary table or external sort detected"
        ),
        ExplainTempSortDetail => (
            "查询触发了临时表/文件排序，可考虑建立覆盖 ORDER BY / GROUP BY 的联合索引。",
            "查詢觸發了暫存資料表/檔案排序，可考慮建立涵蓋 ORDER BY / GROUP BY 的複合索引。",
            "Query triggered a temporary table or filesort. Consider creating a composite index covering ORDER BY / GROUP BY."
        ),
        ExplainMissingIndexTitle => (
            "检测到缺失索引建议",
            "偵測到缺少索引建議",
            "Missing index recommendation detected"
        ),
        ExplainMissingIndexDetail => (
            "SQL Server XML 执行计划包含 MissingIndexes 提示，建议评估补充对应索引。",
            "SQL Server XML 執行計畫包含 MissingIndexes 提示，建議評估補建對應索引。",
            "SQL Server XML execution plan contains MissingIndexes hints; consider evaluating and adding the suggested index."
        ),
        ExplainGeneratedTitle => (
            "执行计划已生成",
            "執行計畫已產生",
            "Execution plan generated"
        ),
        ExplainGeneratedDetail => (
            "未检测到明显的全表扫描或临时排序告警。",
            "未偵測到明顯的全表掃描或暫存排序警告。",
            "No obvious full table scan or temporary sort warnings detected."
        ),

        // Execution policy
        CannotVerifyTxBoundary => (
            "无法确认 SQL 事务边界。",
            "無法確認 SQL 交易邊界。",
            "Unable to verify SQL transaction boundaries."
        ),
        DdlImplicitCommitUnsupported => (
            "当前数据库的 DDL 可能隐式提交，不支持在托管事务中执行。",
            "目前資料庫的 DDL 可能隱式提交，不支援在受管交易中執行。",
            "DDL statements in this database may commit implicitly and are not supported inside managed transactions."
        ),
        ManagedTxBoundaryForbidden => (
            "托管事务中不允许改变事务边界，请使用保存点。",
            "受管交易中不允許變更交易邊界，請使用儲存點。",
            "Changing transaction boundaries is not allowed inside a managed transaction; use savepoints instead."
        ),
        PooledTxControlUnsupported => (
            "普通执行通道不支持事务控制，请使用手动事务或独立脚本。",
            "一般執行通道不支援交易控制，請使用手動交易或獨立指令碼。",
            "Transaction control statements are not supported on the pooled channel; use a manual transaction or a standalone script."
        ),
        InitSqlSessionSettingsOnly => (
            "初始化 SQL 仅支持会话设置，其他操作请在 SQL 工作区确认后执行。",
            "初始化 SQL 僅支援工作階段設定，其他操作請在 SQL 工作區確認後執行。",
            "Initialization SQL only permits session settings; run other statements after confirming in the SQL workspace."
        ),
        ManualTxSessionBroken => (
            "当前手动事务会话已中断或损坏，请回滚以释放事务后重新开启。",
            "目前手動交易工作階段已中斷或損壞，請回滾以釋放交易後重新開啟。",
            "The active manual transaction session is broken or disconnected; roll back to release it and start a new transaction."
        ),
        ConnectionHasActiveManualTx => (
            "该连接存在未结束的手动事务，请先提交或回滚后再修改、删除连接或关闭连接池。",
            "該連線存在未結束的手動交易，請先提交或回滾後再修改、刪除連線或關閉連線池。",
            "This connection has an active manual transaction; commit or roll it back before modifying, deleting, or closing its pool."
        ),
        ManualTxConnectionMismatch => (
            "分页请求的连接 ID 与手动事务所属连接不一致。",
            "分頁請求的連線 ID 與手動交易歸屬連線不符。",
            "Paginated query connection ID does not match the active manual transaction's connection."
        ),
    }
}

pub(crate) fn format_script_too_many_statements(max_statements: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("单次脚本最多允许 {max_statements} 条语句，大脚本请使用「大文件执行」。")
        }
        Locale::ZhTw => format!(
            "單次指令碼最多允許 {max_statements} 條陳述式，大型指令碼請使用「大檔案執行」。"
        ),
        Locale::En => format!(
            "A script may contain at most {max_statements} statements; use Large SQL File Execution for larger scripts."
        ),
    }
}

pub(crate) fn format_explain_unsupported(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 暂不支持执行计划。"),
        Locale::ZhTw => format!("{db} 暫不支援執行計畫。"),
        Locale::En => format!("{db} does not support execution plans."),
    }
}

pub(crate) fn format_manual_tx_statement_rejected(kind: impl Debug) -> String {
    match current_locale() {
        Locale::ZhCn => format!("手动事务内仅允许执行查询与普通 DML（已拒绝 {kind:?} 语句）。"),
        Locale::ZhTw => format!("手動交易內僅允許執行查詢與一般 DML（已拒絕 {kind:?} 陳述式）。"),
        Locale::En => format!(
            "Only queries and standard DML statements are permitted inside a manual transaction (rejected {kind:?} statement)."
        ),
    }
}

// ── Database session inspection & kill formatters ────────────────────────────

pub(crate) fn format_active_sessions_unsupported(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 暂不支持查看活动会话。"),
        Locale::ZhTw => format!("{db} 暫不支援檢視活動工作階段。"),
        Locale::En => format!("{db} does not support viewing active sessions."),
    }
}

pub(crate) fn format_read_active_sessions_failed(err_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未能读取活动会话（可能缺少系统视图查询权限）：{err_msg}"),
        Locale::ZhTw => format!("無法讀取活動工作階段（可能缺少系統檢視表查詢權限）：{err_msg}"),
        Locale::En => {
            format!(
                "Failed to read active sessions (system view privileges may be missing): {err_msg}"
            )
        }
    }
}

pub(crate) fn format_read_blocking_sessions_failed(err_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未能读取锁阻塞关系（可能缺少视图权限）：{err_msg}"),
        Locale::ZhTw => format!("無法讀取鎖定阻塞關係（可能缺少檢視表權限）：{err_msg}"),
        Locale::En => {
            format!(
                "Failed to read lock blocking relationships (view privileges may be missing): {err_msg}"
            )
        }
    }
}

pub(crate) fn format_blocking_analysis_unsupported(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 暂不支持锁阻塞关系分析。"),
        Locale::ZhTw => format!("{db} 暫不支援鎖定阻塞關係分析。"),
        Locale::En => format!("{db} does not support lock blocking analysis."),
    }
}

pub(crate) fn format_kill_session_unsupported(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 不支持终止会话。"),
        Locale::ZhTw => format!("{db} 不支援終止工作階段。"),
        Locale::En => format!("{db} does not support terminating sessions."),
    }
}

pub(crate) fn format_invalid_session_id(session_id: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的会话标识：{session_id}"),
        Locale::ZhTw => format!("無效的工作階段識別碼：{session_id}"),
        Locale::En => format!("Invalid session identifier: {session_id}"),
    }
}

pub(crate) fn format_kill_session_failed(session_id: &str, err_msg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("终止会话 {session_id} 失败：{err_msg}"),
        Locale::ZhTw => format!("終止工作階段 {session_id} 失敗：{err_msg}"),
        Locale::En => format!("Failed to terminate session {session_id}: {err_msg}"),
    }
}

pub(crate) fn format_kill_session_no_effect(session_id: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("终止会话 {session_id} 未生效：目标会话可能已结束或当前账号无权终止该会话。")
        }
        Locale::ZhTw => format!(
            "終止工作階段 {session_id} 未生效：目標工作階段可能已結束或目前帳號無權終止該工作階段。"
        ),
        Locale::En => format!(
            "Terminating session {session_id} had no effect: the target session may have already ended or the current account lacks permission."
        ),
    }
}

pub(crate) fn format_generated_column_not_editable(col_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("生成列「{col_name}」为只读计算列，不允许直接写入或修改。"),
        Locale::ZhTw => format!("產生欄位「{col_name}」為唯讀計算欄位，不允許直接寫入或修改。"),
        Locale::En => format!(
            "Generated column '{col_name}' is a read-only computed column and cannot be inserted or modified."
        ),
    }
}
