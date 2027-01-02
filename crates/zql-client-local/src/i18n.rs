//! Trilingual message catalog for `zql-client-local`.

use zql_core::i18n::{Locale, current_locale};

zql_core::define_messages! {
    pub enum LocalClientMsg {
        AuthNotEnabled => (
            "桌面本地模式未启用账号登录。",
            "桌面本機模式未啟用帳號登入。",
            "Account login is not enabled in local desktop mode."
        ),
        PatNotNeededInDesktop => (
            "桌面本地模式无需签发个人访问令牌。",
            "桌面本機模式無需簽發個人存取權杖。",
            "Personal access tokens are not used in local desktop mode."
        ),
        DriverInstallTargetRequired => (
            "请指定需要安装的数据库驱动类型或组件。",
            "請指定需要安裝的資料庫驅動程式類型或元件。",
            "Specify the database driver type or component to install."
        ),
        DriverInstallNotJdbcManaged => (
            "该数据库类型不支持自动下载托管 JDBC 驱动。",
            "該資料庫類型不支援自動下載託管 JDBC 驅動程式。",
            "This database type does not have an automatically managed JDBC driver."
        ),
        DriverInstallUnsupportedComponent => (
            "不支持的驱动组件类型（仅支持 jdbc 或 jre）。",
            "不支援的驅動元件類型（僅支援 jdbc 或 jre）。",
            "Unsupported driver component (only jdbc or jre is supported)."
        ),
        DriverInstallJreTitle => (
            "下载并安装托管 Java 运行时",
            "下載並安裝託管 Java 執行階段",
            "Download and install managed Java runtime"
        ),
        ConnectionHasActiveTransaction => (
            "该连接存在未提交的手动事务，请先提交或回滚后再修改或清理连接。",
            "該連線存在未提交的手動交易，請先提交或回復後再修改或清理連線。",
            "This connection has an active manual transaction; commit or roll back before modifying or evicting it."
        ),
        ConnectionHasActiveTasks => (
            "该连接存在运行中的后台任务，请等待任务完成或先取消后再修改或清理连接。",
            "該連線存在執行中的背景任務，請等待任務完成或先取消後再修改或清理連線。",
            "This connection has active background tasks; wait for completion or cancel them before modifying or evicting it."
        ),
        TableStructureChangedRefresh => (
            "表结构已变更，请刷新后重试。",
            "資料表結構已變更，請重新整理後重試。",
            "Table structure has changed; refresh and retry."
        ),
        ObjectIdentityOrVersionMismatch => (
            "对象标识或结构版本已变更，请刷新后重试。",
            "物件識別或結構版本已變更，請重新整理後重試。",
            "Object identity or structure version has changed; refresh and retry."
        ),
        RoutineChangedRefresh => (
            "例程定义已变更，请刷新后重试。",
            "常式定義已變更，請重新整理後重試。",
            "Routine definition has changed; refresh and retry."
        ),
        NoExecutableStatements => (
            "导入文件未生成可执行的 SQL 语句。",
            "匯入檔案未產生可執行的 SQL 陳述式。",
            "Import file produced no executable SQL statements."
        ),
        NativeDialogUnavailable => (
            "当前宿主未注册桌面原生文件选择器。",
            "目前宿主未註冊桌面原生檔案選擇器。",
            "No native desktop file dialog handler is attached to this host."
        ),
        ClipboardUnavailable => (
            "当前宿主未注册桌面剪贴板处理器。",
            "目前宿主未註冊桌面剪貼簿處理器。",
            "No desktop clipboard handler is attached to this host."
        ),
        TemplateReadOnlyName => ("只读访问", "唯讀存取", "Read Only"),
        TemplateReadOnlyDesc => (
            "允许查看元数据、执行只读查询并导出结果。",
            "允許檢視中繼資料、執行唯讀查詢並匯出結果。",
            "View metadata, run read-only queries, and export results."
        ),
        TemplateDeveloperName => ("研发人员", "研發人員", "Developer"),
        TemplateDeveloperDesc => (
            "在只读权限基础上增加数据写入与 DDL 变更权限。",
            "在唯讀權限基礎上增加資料寫入與 DDL 變更權限。",
            "Read-only permissions plus data write and DDL privileges."
        ),
        TemplateOperationsName => ("运维人员", "維運人員", "Operations"),
        TemplateOperationsDesc => (
            "包含研发权限以及备份与恢复权限。",
            "包含研發權限以及備份與還原權限。",
            "Developer permissions plus backup and restore privileges."
        ),
        TemplateConnectionOwnerName => ("连接管理员", "連線管理員", "Connection Owner"),
        TemplateConnectionOwnerDesc => (
            "拥有该连接的管理与授权权限。",
            "擁有該連線的管理與授權權限。",
            "Manage connection configuration and access grants."
        ),
        McpAgentNotFound => (
            "未找到指定的 MCP Agent。",
            "找不到指定的 MCP Agent。",
            "MCP agent not found."
        ),
        McpAgentIdInvalid => (
            "MCP Agent ID 无效（仅允许 1-64 位字母、数字、下划线或连字符）。",
            "MCP Agent ID 無效（僅允許 1-64 位字母、數字、底線或連字號）。",
            "Invalid MCP agent ID (1-64 ASCII alphanumeric, `_`, or `-` characters)."
        ),
        McpMissingEnabled => (
            "更新 MCP Agent 必须提供 enabled 字段。",
            "更新 MCP Agent 必須提供 enabled 欄位。",
            "Updating an MCP agent requires the enabled flag."
        ),
        McpLimitFieldInvalid => (
            "MCP 限制配置包含无效字段名或非整数值。",
            "MCP 限制設定包含無效欄位名稱或非整數值。",
            "MCP limits configuration contains an invalid field name or non-integer value."
        ),
        McpGrantsRequiredOrTooMany => (
            "至少需要授权 1 个连接（或开启连接管理权限），且单次最多授权 200 个连接。",
            "至少需要授權 1 個連線（或開啟連線管理權限），且單次最多授權 200 個連線。",
            "At least one connection grant (or connection management permission) is required, with at most 200 grants."
        ),
        McpGrantDuplicateOrConflict => (
            "连接授权重复、只读连接授予了写权限，或未勾选允许生产环境却授权了生产连接。",
            "連線授權重複、唯讀連線授予了寫入權限，或未勾選允許正式環境卻授權了正式連線。",
            "Duplicate connection grant, write grant on a read-only connection, or production connection granted without allowProduction."
        ),
        AuditNotFound => (
            "未找到对应的审计日志记录。",
            "找不到對應的稽核日誌記錄。",
            "Audit log entry not found."
        ),
        BackupHistoryMissingFile => (
            "该备份历史没有可下载的文件。",
            "該備份歷史沒有可下載的檔案。",
            "Backup history has no downloadable file."
        ),
        ScheduledQueryRunMissingFile => (
            "该定时导出记录没有可下载的文件。",
            "該排程匯出記錄沒有可下載的檔案。",
            "Scheduled query run has no downloadable file."
        ),
        RestoreSourceNotFound => (
            "未找到对应的恢复源文件。",
            "找不到對應的還原來源檔案。",
            "Restore source file not found."
        ),
        RestoreUnsupportedSourceKind => (
            "不支持的恢复来源类型（仅支持 UPLOAD 或 BACKUP_HISTORY）。",
            "不支援的還原來源類型（僅支援 UPLOAD 或 BACKUP_HISTORY）。",
            "Unsupported restore source kind (expected UPLOAD or BACKUP_HISTORY)."
        ),
        FileNotRegular => (
            "目标路径不是普通文件（不支持读取目录、管道或特殊设备）。",
            "目標路徑不是一般檔案（不支援讀取目錄、管線或特殊裝置）。",
            "Target path is not a regular file (directories, FIFOs, and special devices are not supported)."
        ),
    }
}

pub(crate) fn format_file_too_large(max_bytes: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("文件大小超过允许上限（最大 {max_bytes} 字节）。"),
        Locale::ZhTw => format!("檔案大小超過允許上限（最大 {max_bytes} 位元組）。"),
        Locale::En => format!("File size exceeds the allowed limit (maximum {max_bytes} bytes)."),
    }
}

pub(crate) fn format_file_read_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取本地文件失败：{err}"),
        Locale::ZhTw => format!("讀取本機檔案失敗：{err}"),
        Locale::En => format!("Failed to read local file: {err}"),
    }
}

pub(crate) fn format_driver_install_jdbc_title(db_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("下载并安装 {db_label} JDBC 驱动"),
        Locale::ZhTw => format!("下載並安裝 {db_label} JDBC 驅動程式"),
        Locale::En => format!("Download and install {db_label} JDBC driver"),
    }
}

pub(crate) fn format_background_task_panicked(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("后台任务执行异常终止：{err}"),
        Locale::ZhTw => format!("背景任務執行異常終止：{err}"),
        Locale::En => format!("Background task terminated abnormally: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, with_locale};

    #[test]
    fn local_client_dictionary_is_valid_across_all_locales() {
        assert_messages_valid(LocalClientMsg::ALL, LocalClientMsg::get);
        with_locale(Locale::En, || {
            assert!(!zql_core::i18n::contains_cjk(
                &format_driver_install_jdbc_title("Oracle")
            ));
            assert!(!zql_core::i18n::contains_cjk(
                &format_background_task_panicked("boom")
            ));
            assert!(!zql_core::i18n::contains_cjk(
                &format_file_too_large(1024)
            ));
            assert!(!zql_core::i18n::contains_cjk(
                &format_file_read_failed("permission denied")
            ));
        });
    }
}
