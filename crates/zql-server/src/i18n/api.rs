//! Trilingual messages and formatters for REST API endpoints (`api.rs` and `api/*.rs`).

use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys for REST API handlers.
    pub enum ApiMsg {
        // ── `api.rs` ────────────────────────────────────────────────────────
        DriverImportInvalidJar => (
            "导入文件必须是 .jar，且文件名不能包含目录",
            "匯入檔案必須是 .jar，且檔名不能包含目錄",
            "Imported file must be a .jar and the file name must not contain directory separators."
        ),
        DriverImportTooLarge => (
            "JDBC 驱动包超过 128 MiB 导入限制",
            "JDBC 驅動程式套件超過 128 MiB 匯入限制",
            "JDBC driver archive exceeds the 128 MiB import limit."
        ),
        DriverImportAlreadyExistsDifferent => (
            "目标驱动文件已存在且内容不一致，禁止静默覆盖现有驱动包。",
            "目標驅動程式檔案已存在且內容不一致，禁止靜默覆寫現有驅動程式套件。",
            "A different driver JAR with the same file name already exists; refusing to overwrite."
        ),
        DriverImportQuotaExceeded => (
            "已导入的 JDBC 驱动数量或总容量已达上限。",
            "已匯入的 JDBC 驅動程式數量或總容量已達上限。",
            "Installed JDBC driver count or total storage quota exceeded."
        ),
        JreImportInvalidArchive => (
            "导入文件必须是 .tar.gz、.tgz 或 .zip，且文件名不能包含目录。",
            "匯入檔案必須是 .tar.gz、.tgz 或 .zip，且檔名不能包含目錄。",
            "Imported JRE file must be a .tar.gz, .tgz, or .zip archive and the file name must not contain directory separators."
        ),
        JreImportTooLarge => (
            "JRE 压缩包超过 300 MiB 导入限制。",
            "JRE 壓縮檔超過 300 MiB 匯入限制。",
            "JRE archive exceeds the 300 MiB import limit."
        ),
        JreImportEmpty => (
            "上传的 JRE 压缩包不能为空。",
            "上傳的 JRE 壓縮檔不能為空。",
            "Uploaded JRE archive cannot be empty."
        ),
        ConnectionHasActiveTransaction => (
            "该连接存在未关闭的活跃手动事务，请先提交或回滚后再操作。",
            "此連線存在未關閉的活躍手動交易，請先提交或回復後再操作。",
            "Connection has an active manual transaction. Commit or roll it back before proceeding."
        ),
        ConnectionHasActiveTasks => (
            "该连接存在正在运行或排队中的后台任务，请等待完成或取消后再操作。",
            "此連線存在正在執行或排隊中的背景任務，請等待完成或取消後再操作。",
            "Connection has active or queued background tasks. Wait for them to finish or cancel them first."
        ),
        SseTooManyConnections => (
            "实时事件流并发连接数已达服务端上限，请关闭闲置标签页后重试。",
            "即時事件串流並行連線數已達伺服器上限，請關閉閒置分頁後重試。",
            "Maximum concurrent SSE connections reached. Close idle streams and retry."
        ),
        RestoreInvalidSchemaName => (
            "恢复目标 schemaName 格式不合法。",
            "還原目標 schemaName 格式無效。",
            "Invalid restore target schemaName."
        ),
        RestoreInvalidNativeConnectName => (
            "nativeConnectName 格式不合法。",
            "nativeConnectName 格式無效。",
            "Invalid nativeConnectName format."
        ),
        RestoreNativeConnectMismatch => (
            "nativeConnectName 指向的主机或端口与目标连接不一致。",
            "nativeConnectName 指向的主機或連接埠與目標連線不一致。",
            "nativeConnectName host or port does not match the target connection."
        ),
        AuthNotEnabled => (
            "当前服务端未启用用户认证。",
            "目前伺服器未啟用使用者驗證。",
            "User authentication is not enabled on this server."
        ),
        PatNotNeededInDesktop => (
            "Desktop 免认证模式下无需创建个人访问令牌。",
            "桌面免驗證模式下無需建立個人存取權杖。",
            "Personal Access Tokens are not needed when authentication is disabled in Desktop mode."
        ),
        TokenExpiryInvalid => (
            "令牌有效期应为未来时间或 1 至 365 天。",
            "權杖有效期應為未來時間或 1 至 365 天。",
            "Token expiration must be a future timestamp or between 1 and 365 days."
        ),
        TokenNameInvalid => (
            "令牌名称无效。",
            "權杖名稱無效。",
            "Invalid token name."
        ),
        LoginRequired => (
            "请先登录。",
            "請先登入。",
            "Please sign in first."
        ),
        CannotRevokeOthersToken => (
            "无权吊销其他用户的访问令牌。",
            "無權撤銷其他使用者的存取權杖。",
            "Not authorized to revoke another user's access token."
        ),
        AuditDateIso8601Required => (
            "审计日期需要 ISO 8601 时间和时区。",
            "稽核日期需要包含時區的 ISO 8601 時間。",
            "Audit date must be an ISO 8601 timestamp with timezone."
        ),
        InvalidMigrationVerifyLevel => (
            "无效的迁移校验级别。",
            "無效的遷移驗證層級。",
            "Invalid migration verification level."
        ),
        ExecutionIdEmpty => (
            "executionId 不能为空。",
            "executionId 不能為空。",
            "executionId cannot be empty."
        ),
        CancelSqlExecutionDenied => (
            "当前身份无权取消未知归属或未授权连接的 SQL 执行任务。",
            "目前身分無權取消未知歸屬或未授權連線的 SQL 執行任務。",
            "Current identity is not authorized to cancel a SQL execution of unknown ownership or an unauthorized connection."
        ),
        TransactionNotFoundOrEnded => (
            "事务不存在或已结束。",
            "交易不存在或已結束。",
            "Transaction does not exist or has already ended."
        ),
        SqlScriptEmpty => (
            "SQL 脚本不能为空。",
            "SQL 指令碼不能為空。",
            "SQL script cannot be empty."
        ),
        ExecutionSucceeded => (
            "执行成功",
            "執行成功",
            "Execution succeeded"
        ),
        ExecutionFailed => (
            "执行失败",
            "執行失敗",
            "Execution failed"
        ),
        ScriptCancelled => (
            "脚本已被取消。",
            "指令碼已取消。",
            "Script was cancelled."
        ),
        SseMaxLifetimeReached => (
            "实时事件流已达到最大存活时间，请重新连接。",
            "即時事件串流已達最大存活時間，請重新連線。",
            "Event stream reached its maximum lifetime. Please reconnect."
        ),

        // ── `api/access.rs` ─────────────────────────────────────────────────
        TemplateReadOnlyName => (
            "只读分析",
            "唯讀分析",
            "Read-Only Analyst"
        ),
        TemplateReadOnlyDesc => (
            "浏览元数据、执行查询、导出结果",
            "瀏覽中繼資料、執行查詢、匯出結果",
            "Browse metadata, run queries, and export results"
        ),
        TemplateDeveloperName => (
            "开发人员",
            "開發人員",
            "Developer"
        ),
        TemplateDeveloperDesc => (
            "读写数据并维护表结构",
            "讀寫資料並維護資料表結構",
            "Read/write data and maintain table schemas"
        ),
        TemplateOperationsName => (
            "运维人员",
            "維運人員",
            "Operations"
        ),
        TemplateOperationsDesc => (
            "维护数据库并执行备份恢复",
            "維護資料庫並執行備份與還原",
            "Maintain databases and run backups and restores"
        ),
        TemplateConnectionOwnerName => (
            "连接管理员",
            "連線管理員",
            "Connection Admin"
        ),
        TemplateConnectionOwnerDesc => (
            "管理指定连接的所有功能",
            "管理指定連線的所有功能",
            "Administer all capabilities of the assigned connection"
        ),
        InvalidConnectionId => (
            "连接编号无效。",
            "連線編號無效。",
            "Invalid connection ID."
        ),
        TokenScopeMismatch => (
            "令牌范围与连接列表不符。",
            "權杖範圍與連線清單不符。",
            "Token scope does not match the provided connection list."
        ),
        TokenGrantUnauthorizedConnection => (
            "不能授权无权访问的连接。",
            "無法授權無權存取的連線。",
            "Cannot grant access to a connection you are not authorized to access."
        ),
        LoginRequiredToModifyToken => (
            "修改令牌需要登录。",
            "修改權杖需要先登入。",
            "Sign-in is required to modify an access token."
        ),
        TokenNotFound => (
            "令牌不存在。",
            "權杖不存在。",
            "Access token not found."
        ),

        // ── `api/analysis_tools.rs` ─────────────────────────────────────────
        CurrentSchemaLabel => (
            "当前结构",
            "目前結構",
            "Current schema"
        ),

        // ── `api/backups.rs` ────────────────────────────────────────────────
        BackupWaitUntilFinished => (
            "请等待备份任务结束。",
            "請等待備份任務結束。",
            "Please wait for the backup task to finish."
        ),
        RemoteBackupNoLocalToolPath => (
            "远程备份禁止指定本机程序路径和额外参数。",
            "遠端備份禁止指定本機程式路徑與額外參數。",
            "Specifying local tool paths or extra arguments is forbidden for remote backups."
        ),
        ConnectionRequired => (
            "请指定连接。",
            "請指定連線。",
            "Please specify a connection."
        ),
        BackupHistoryNotInTask => (
            "该任务下没有此备份记录。",
            "此任務下沒有這筆備份紀錄。",
            "Backup history record does not belong to this task."
        ),
        RemoteBackupFileManageViaStorage => (
            "远端文件请通过存储服务管理。",
            "遠端檔案請透過儲存服務管理。",
            "Manage remote backup files through the storage service."
        ),
        DeleteBackupFileFailed => (
            "删除备份文件失败。",
            "刪除備份檔案失敗。",
            "Failed to delete backup file."
        ),
        BackupHistoryDeleted => (
            "已删除备份历史",
            "已刪除備份歷史紀錄",
            "Backup history deleted"
        ),
        BackupDownloadSuccessOnly => (
            "只能下载成功的备份。",
            "只能下載成功的備份。",
            "Only successful backups can be downloaded."
        ),
        BackupFileUnreadable => (
            "备份文件不可读。",
            "備份檔案無法讀取。",
            "Backup file is unreadable."
        ),
        BackupTaskNoSuccessRecord => (
            "该任务没有成功的备份。",
            "此任務沒有成功的備份。",
            "This task has no successful backup."
        ),
        NamespaceRequired => (
            "请选择命名空间。",
            "請選擇命名空間。",
            "Please select a namespace."
        ),
        PoolSizeRangeInvalid => (
            "连接池大小应在 1 到 100 之间。",
            "連線池大小應介於 1 到 100 之間。",
            "Connection pool size must be between 1 and 100."
        ),

        // ── `api/files.rs` ──────────────────────────────────────────────────
        CannotAccessOthersTask => (
            "无权查看或操作他人的任务。",
            "無權檢視或操作他人的任務。",
            "Not authorized to view or operate on another user's task."
        ),
        CreateSqlDirFailed => (
            "无法创建 SQL 文件目录。",
            "無法建立 SQL 檔案目錄。",
            "Failed to create SQL files directory."
        ),
        CreateSqlFileFailed => (
            "无法创建 SQL 文件。",
            "無法建立 SQL 檔案。",
            "Failed to create SQL file."
        ),
        WriteSqlFileIncomplete => (
            "无法完整写入 SQL 文件。",
            "無法完整寫入 SQL 檔案。",
            "Failed to write the complete SQL file."
        ),
        InvalidFileNameOrDelimiter => (
            "文件名或分隔符不合法。",
            "檔案名稱或分隔符號無效。",
            "Invalid file name or statement delimiter."
        ),
        CreateSqlTempFileFailed => (
            "无法创建 SQL 临时文件。",
            "無法建立 SQL 暫存檔案。",
            "Failed to create temporary SQL file."
        ),
        SqlFileTooLarge512MiB => (
            "SQL 文件超过 512 MiB 上限。",
            "SQL 檔案超過 512 MiB 上限。",
            "SQL file exceeds the 512 MiB limit."
        ),
        SqlFileEmpty => (
            "上传的 SQL 文件不能为空。",
            "上傳的 SQL 檔案不能為空。",
            "Uploaded SQL file cannot be empty."
        ),
        ScanSqlFileTaskFailed => (
            "流式扫描 SQL 文件任务失败。",
            "串流掃描 SQL 檔案任務失敗。",
            "Streaming SQL file scan task failed."
        ),
        NoExecutableStatements => (
            "文件中没有可执行的语句。",
            "檔案中沒有可執行的陳述式。",
            "No executable statements found in the file."
        ),
        ImportTargetTableRequired => (
            "请指定导入目标表。",
            "請指定匯入目標資料表。",
            "Please specify the target table for import."
        ),
        SqlExceeds64MiB => (
            "SQL 超过 64 MiB。",
            "SQL 超過 64 MiB。",
            "Generated SQL exceeds the 64 MiB limit."
        ),
        TaskAlreadyStartingOrRunning => (
            "该任务已在启动或执行中。",
            "此任務已在啟動或執行中。",
            "This task is already starting or running."
        ),
        TaskCannotStart => (
            "该任务不能启动。",
            "此任務無法啟動。",
            "This task cannot be started."
        ),
        SqlFileNotFound => (
            "SQL 文件不存在。",
            "SQL 檔案不存在。",
            "SQL file does not exist."
        ),
        SqlFilePathOrSizeInvalid => (
            "SQL 文件路径或大小异常。",
            "SQL 檔案路徑或大小異常。",
            "SQL file path or size is invalid."
        ),
        VerifySqlFileTaskFailed => (
            "流式校验 SQL 文件失败。",
            "串流驗證 SQL 檔案失敗。",
            "Streaming SQL file verification failed."
        ),
        SqlFileChangedReupload => (
            "SQL 文件已变化，请重新上传。",
            "SQL 檔案已變更，請重新上傳。",
            "SQL file has changed. Please upload it again."
        ),

        // ── `api/mcp_admin.rs` ──────────────────────────────────────────────
        McpConfigOutOfRange => (
            "MCP 配置数值超出范围或默认值高于上限。",
            "MCP 設定數值超出範圍或預設值高於上限。",
            "MCP configuration values are out of range or defaults exceed limits."
        ),
        McpLimitFieldInvalid => (
            "MCP 限额字段无效。",
            "MCP 限額欄位無效。",
            "Invalid MCP limit field."
        ),
        McpLimitOutOfRange => (
            "MCP 限额超出范围。",
            "MCP 限額超出範圍。",
            "MCP limit value is out of range."
        ),
        McpMaxOriginsExceeded => (
            "最多允许 100 个来源。",
            "最多允許 100 個來源。",
            "At most 100 allowed origins are permitted."
        ),
        McpInvalidOrigin => (
            "无效的来源地址。",
            "無效的來源位址。",
            "Invalid origin URL."
        ),
        McpOriginHttpOnly => (
            "来源地址只能包含 HTTP 协议、主机和端口。",
            "來源位址只能包含 HTTP/HTTPS 協定、主機與連接埠。",
            "Origin URL must contain only http/https scheme, host, and optional port."
        ),
        McpGrantsRequiredOrTooMany => (
            "请授权连接或开启连接管理权限，最多授权 200 个连接。",
            "請授權連線或開啟連線管理權限，最多授權 200 個連線。",
            "Grant at least one connection or enable connection management (max 200 connections)."
        ),
        McpGrantDuplicateOrConflict => (
            "连接授权重复或与只读、生产环境限制冲突。",
            "連線授權重複或與唯讀、正式環境限制衝突。",
            "Duplicate connection grant or conflict with read-only or production restrictions."
        ),
        McpAgentNotFound => (
            "代理不存在。",
            "代理程式不存在。",
            "MCP agent not found."
        ),
        McpAgentIdInvalid => (
            "代理 ID 只允许 1 到 64 个字母、数字、下划线或短横线。",
            "代理程式 ID 僅允許 1 到 64 個字母、數字、底線或連字號。",
            "Agent ID must be 1-64 ASCII letters, digits, underscores, or hyphens."
        ),
        McpMissingEnabled => (
            "缺少 enabled。",
            "缺少 enabled 欄位。",
            "Missing required `enabled` field."
        ),

        // ── `api/migration.rs` ──────────────────────────────────────────────
        MigrationSchemaOnlyUnsupported => (
            "当前不支持仅迁移表结构，可下载计划 DDL。",
            "目前不支援僅遷移資料表結構，可改為下載計畫 DDL。",
            "Schema-only migration is not currently supported. Download the planned DDL instead."
        ),
        MigrationOptionsInvalid => (
            "迁移选项无效。",
            "遷移選項無效。",
            "Invalid migration options."
        ),
        MigrationRequestInvalid => (
            "迁移请求无效。",
            "遷移請求無效。",
            "Invalid migration request."
        ),
        MigrationOptionsMustBeObject => (
            "迁移选项必须为对象。",
            "遷移選項必須為 JSON 物件。",
            "Migration options must be a JSON object."
        ),
        MigrationCheckInputs => (
            "请检查连接、表和迁移选项。",
            "請檢查連線、資料表與遷移選項。",
            "Please check the connections, tables, and migration options."
        ),
        MigrationModeSourceTargetMismatch => (
            "迁移模式、来源和目标不匹配或目标与来源相同。",
            "遷移模式、來源與目標不相符，或目標與來源相同。",
            "Migration mode, source, and target do not match, or source and target are identical."
        ),
        MigrationPlanCacheFull => (
            "迁移评估缓存已满，请稍后重试。",
            "遷移評估快取已滿，請稍後再試。",
            "Migration assessment cache is full. Please try again later."
        ),
        MigrationPlanNotFoundOrExpired => (
            "迁移计划不存在或已过期。",
            "遷移計畫不存在或已過期。",
            "Migration plan does not exist or has expired."
        ),
        MigrationInputsChangedReassess => (
            "迁移连接或文件已更改，请重新评估。",
            "遷移連線或檔案已變更，請重新評估。",
            "Migration connection or artifact has changed. Please reassess."
        ),
        MigrationPlanTableNotFound => (
            "计划中没有此表。",
            "計畫中沒有此資料表。",
            "Table not found in the migration plan."
        ),
        MigrationAssessRequired => (
            "请先执行迁移评估。",
            "請先執行遷移評估。",
            "Please run migration assessment first."
        ),
        MigrationOptionsFormatInvalid => (
            "迁移选项格式无效。",
            "遷移選項格式無效。",
            "Invalid migration options format."
        ),
        MigrationOptionsChangedReassess => (
            "迁移选项已变化，请重新评估。",
            "遷移選項已變更，請重新評估。",
            "Migration options have changed. Please reassess."
        ),
        MigrationNoTablesSelected => (
            "没有选中可迁移的数据表。",
            "未選取可遷移的資料表。",
            "No migratable tables were selected."
        ),
        MigrationConflictModeUnsupported => (
            "不支持的冲突处理策略。",
            "不支援的衝突處理策略。",
            "Unsupported conflict resolution strategy."
        ),
        MigrationPlanStaleOrNotReady => (
            "迁移评估已变化或未就绪。",
            "遷移評估已變更或尚未就緒。",
            "Migration assessment has changed or is not ready."
        ),
        MigrationSourceInvalid => (
            "迁移来源无效。",
            "遷移來源無效。",
            "Invalid migration source."
        ),
        MigrationPlanAlreadyUsed => (
            "该计划已经使用。",
            "此遷移計畫已使用。",
            "This migration plan has already been used."
        ),

        // ── `api/restore.rs` ────────────────────────────────────────────────
        RestoreFormatUnsupported => (
            "不支持的恢复文件格式（支持 SQL / PG_DUMP / ORACLE_DMP / MYSQL）。",
            "不支援的還原檔案格式（支援 SQL / PG_DUMP / ORACLE_DMP / MYSQL）。",
            "Unsupported restore file format (supported: SQL / PG_DUMP / ORACLE_DMP / MYSQL)."
        ),
        RestoreConflictModeUnsupported => (
            "不支持的恢复冲突策略（支持 SAFE / APPEND / OVERWRITE）。",
            "不支援的還原衝突策略（支援 SAFE / APPEND / OVERWRITE）。",
            "Unsupported restore conflict strategy (supported: SAFE / APPEND / OVERWRITE)."
        ),
        RestoreUploadRequiresFilenameOrJson => (
            "上传恢复文件需要 filename 或 JSON 文件数据。",
            "上傳還原檔案需要 filename 或 JSON 檔案資料。",
            "Uploading a restore file requires a filename query parameter or JSON file payload."
        ),
        RestoreUploadInvalidBase64 => (
            "恢复文件 Base64 无效。",
            "還原檔案的 Base64 編碼無效。",
            "Invalid Base64 content for restore file."
        ),
        RestoreFileAndNameEmpty => (
            "恢复文件及文件名不能为空。",
            "還原檔案與檔名不能為空。",
            "Restore file content and file name cannot be empty."
        ),
        RemoteRestoreNoLocalToolPath => (
            "远程恢复禁止指定本机程序路径和参数。",
            "遠端還原禁止指定本機程式路徑與額外參數。",
            "Specifying local tool paths or extra arguments is forbidden for remote restores."
        ),
        RestoreSingleSourceRequired => (
            "请指定唯一的恢复来源。",
            "請指定唯一的還原來源。",
            "Please specify exactly one restore source."
        ),
        RestoreFileBelongsToOtherUser => (
            "该文件属于其他用户。",
            "此檔案屬於其他使用者。",
            "This restore file belongs to another user."
        ),
        RestoreUploadExpired => (
            "上传文件已过期。",
            "上傳的檔案已過期。",
            "Uploaded restore file has expired."
        ),
        RestoreHistorySuccessOnly => (
            "只能恢复成功的备份历史。",
            "只能還原成功的備份歷史紀錄。",
            "Only successful backup history entries can be restored."
        ),
        RestoreSourceMustBeUploadOrHistory => (
            "恢复来源应为 UPLOAD 或 HISTORY。",
            "還原來源應為 UPLOAD 或 HISTORY。",
            "Restore source kind must be UPLOAD or HISTORY."
        ),
        BackupDirNotFound => (
            "备份目录不存在。",
            "備份目錄不存在。",
            "Backup directory does not exist."
        ),
        RestoreFileNotFound => (
            "找不到恢复文件。",
            "找不到還原檔案。",
            "Restore file not found."
        ),
        RestoreFileOutOfScope => (
            "恢复文件超出允许范围。",
            "還原檔案超出允許範圍。",
            "Restore file is outside the allowed directory."
        ),
        RestoreFileChecksumFailed => (
            "恢复文件校验失败，请重新上传或备份。",
            "還原檔案校驗失敗，請重新上傳或備份。",
            "Restore file checksum verification failed. Please re-upload or re-run the backup."
        ),
        RestoreQueueTooManyPlans => (
            "待执行的恢复计划过多，请稍后再试。",
            "待執行的還原計畫過多，請稍後再試。",
            "Too many pending restore plans. Please try again later."
        ),
        RestorePreflightInvalidOrExpired => (
            "恢复预检已过期、已使用或与本次请求不一致。",
            "還原預檢已過期、已使用或與本次請求不一致。",
            "Restore preflight plan has expired, was already used, or does not match this request."
        ),

        // ── `api/scheduled.rs` ──────────────────────────────────────────────
        ScheduledQueryCannotChangeConnection => (
            "不能改变定时任务所属的连接。",
            "無法變更排程任務所屬的連線。",
            "Cannot change the connection of an existing scheduled task."
        ),
        ExportFileMissingOrInaccessible => (
            "导出文件已清理或不可访问。",
            "匯出檔案已清理或無法存取。",
            "Export file has been cleaned up or is inaccessible."
        ),

        // ── `api/schema.rs` ─────────────────────────────────────────────────
        ObjectNameEmptyOrNullChar => (
            "对象名不能为空或包含空字符。",
            "物件名稱不能為空或包含空字元。",
            "Object name cannot be empty or contain NUL characters."
        ),
        NoSchemaChangesDetected => (
            "没有检测到结构变更。",
            "未偵測到結構變更。",
            "No schema changes detected."
        ),
        DdlExecuted => (
            "已执行 DDL。",
            "已執行 DDL。",
            "DDL executed."
        ),
        DdlGenerated => (
            "已生成 DDL。",
            "已產生 DDL。",
            "DDL generated."
        ),
        ColumnDesignInvalid => (
            "字段名、类型、默认值或注释不合法。",
            "欄位名稱、類型、預設值或註解無效。",
            "Invalid column name, type, default value, or comment."
        ),
        CheckColumnsPkIndexes => (
            "请检查字段、主键和索引列。",
            "請檢查欄位、主鍵與索引欄位。",
            "Please check the columns, primary keys, and index columns."
        ),
        TableStructureChangedRefresh => (
            "表结构已变化，请刷新。",
            "資料表結構已變更，請重新整理。",
            "Table structure has changed. Please refresh."
        ),
        DesignMissingExistingColumnsOrIndexes => (
            "设计稿缺少已有字段或索引，请明确标记删除。",
            "設計稿缺少現有欄位或索引，請明確標記刪除。",
            "Design omits existing columns or indexes. Mark deletions explicitly."
        ),
        NewTableNameRequired => (
            "请填写新表名。",
            "請填寫新資料表名稱。",
            "Please provide the new table name."
        ),
        UnsupportedTableOperation => (
            "不支持的表操作。",
            "不支援的資料表操作。",
            "Unsupported table operation."
        ),
        TablePropertiesChangedRefresh => (
            "表属性已变化，请刷新。",
            "資料表屬性已變更，請重新整理。",
            "Table properties have changed. Please refresh."
        ),
        AutoIncrementInvalid => (
            "自增值无效。",
            "自動遞增值無效。",
            "Invalid auto-increment value."
        ),
        ObjectKindRequired => (
            "请指定对象类型。",
            "請指定物件類型。",
            "Please specify the object kind."
        ),
        ObjectNotFoundOrNoSource => (
            "对象不存在或无法获取对象定义。",
            "物件不存在或無法取得物件定義。",
            "Object does not exist or its definition could not be retrieved."
        ),
        SingleMatchingCreateDefRequired => (
            "请仅提交与对象类型、名称和命名空间一致的一条 CREATE 定义。",
            "請僅提交與物件類型、名稱及命名空間相符的單一 CREATE 定義。",
            "Submit a single CREATE statement matching the object kind, name, and namespace."
        ),
        OriginalObjectKeyRequired => (
            "请提供原对象标识。",
            "請提供原物件識別鍵。",
            "Please provide the original object key."
        ),
        ObjectIdentityOrVersionMismatch => (
            "对象标识或版本不符，请刷新。",
            "物件識別或版本不符，請重新整理。",
            "Object identity or version does not match. Please refresh."
        ),
        OnlyFunctionOrProcedureInvocable => (
            "只能调用函数或存储过程。",
            "僅能呼叫函式或預存程序。",
            "Only functions or stored procedures can be invoked."
        ),
        RoutineChangedRefresh => (
            "例程已变化，请刷新。",
            "常式已變更，請重新整理。",
            "Routine definition has changed. Please refresh."
        ),
        RoutineArgsInvalid => (
            "参数过多或位置重复。",
            "參數過多或位置重複。",
            "Too many parameters or duplicate parameter positions."
        ),
        SchemaExportCountRangeInvalid => (
            "一次请选择 1 至 500 个对象。",
            "一次請選擇 1 至 500 個物件。",
            "Please select between 1 and 500 objects at a time."
        ),
        SchemaExportObjectInvalid => (
            "对象不存在或类型不支持。",
            "物件不存在或不支援此類型。",
            "Object does not exist or its kind is not supported."
        ),
        SchemaExportDefinerWarning => (
            "导出脚本包含 DEFINER，请在执行前检查定义者。",
            "匯出指令碼包含 DEFINER，請在執行前檢查定義者。",
            "Exported script contains DEFINER clauses; review definers before executing."
        ),

        // ── `api/sql_tools.rs` ──────────────────────────────────────────────
        SqlParamInvalidInt => (
            "整数参数无效",
            "整數參數無效",
            "Invalid integer parameter"
        ),
        SqlParamInvalidBool => (
            "布尔参数无效",
            "布林參數無效",
            "Invalid boolean parameter"
        ),
        SqlParamInvalidDecimal => (
            "小数参数无效",
            "小數參數無效",
            "Invalid decimal parameter"
        ),
        SqlParamInvalidDate => (
            "日期参数无效",
            "日期參數無效",
            "Invalid date parameter"
        ),
        SqlParamInvalidTimestamp => (
            "时间参数无效",
            "時間參數無效",
            "Invalid timestamp parameter"
        ),
        SqlParamUnsupportedType => (
            "不支持的 SQL 参数类型",
            "不支援的 SQL 參數類型",
            "Unsupported SQL parameter type"
        ),
        SqlParamTooMany => (
            "参数数量不能超过 100",
            "參數數量不能超過 100",
            "Cannot specify more than 100 parameters"
        ),
        InvalidSortDirection => (
            "无效的排序方向。",
            "無效的排序方向。",
            "Invalid sort direction."
        ),
        InvalidFilterOperator => (
            "无效的筛选操作。",
            "無效的篩選條件運算子。",
            "Invalid filter operator."
        ),
        InvalidHistoryScope => (
            "历史范围须为 mine 或 all。",
            "歷史範圍須為 mine 或 all。",
            "History scope must be `mine` or `all`."
        ),
        SnippetInvalidFields => (
            "请检查片段名、SQL 及可见范围。",
            "請檢查片段名稱、SQL 及可見範圍。",
            "Please check the snippet name, SQL, and visibility."
        ),
        SnippetAccessDenied => (
            "没有权限访问该 SQL 片段。",
            "沒有權限存取此 SQL 片段。",
            "No permission to access this SQL snippet."
        ),

        // ── `api/table.rs` ──────────────────────────────────────────────────
        TableChangeCannotMixFormats => (
            "不能混用两种表变更格式。",
            "無法混用兩種資料表變更格式。",
            "Cannot mix two table change request formats."
        ),
        TableChangeMissingKeyToken => (
            "缺少行定位令牌 keyToken。",
            "缺少資料列定位權杖 keyToken。",
            "Missing row locator keyToken."
        ),
        TableChangeUnknownType => (
            "无法识别表变更类型。",
            "無法識別資料表變更類型。",
            "Unrecognized table change type."
        ),
        TableChangeAtLeastOneRequired => (
            "请至少提交一条变更。",
            "請至少提交一筆變更。",
            "Please submit at least one change."
        ),
        TableChangeMissingValues => (
            "缺少变更值或用于冲突校验的原始值。",
            "缺少變更值或用於衝突驗證的原始值。",
            "Missing updated values or original values for conflict verification."
        ),
        ConflictRowRequiresKeyToken => (
            "请选择一条带 keyToken 的冲突记录。",
            "請選擇一筆包含 keyToken 的衝突紀錄。",
            "Please select a conflict record with a keyToken."
        ),

        // ── `api/workbench.rs` & extended workbench REST endpoints ───────────
        DriverInstallTargetRequired => (
            "请指定要安装的数据库类型（dbType）或组件（component: \"jre\"）。",
            "請指定要安裝的資料庫類型（dbType）或元件（component: \"jre\"）。",
            "Please specify a database type (dbType) or component (component: \"jre\") to install."
        ),
        DriverInstallUnsupportedComponent => (
            "不支持的驱动安装组件类型（仅支持 jdbc 或 jre）。",
            "不支援的驅動程式安裝元件類型（僅支援 jdbc 或 jre）。",
            "Unsupported driver install component (supported: jdbc or jre)."
        ),
        DriverInstallNotJdbcManaged => (
            "该数据库类型使用内置原生驱动，无需下载外部 JDBC 驱动包。",
            "此資料庫類型使用內建原生驅動程式，無需下載外部 JDBC 驅動程式套件。",
            "This database type uses a built-in native driver and does not require a downloadable JDBC driver."
        ),
        DriverInstallJreTitle => (
            "安装托管 Java 17 运行时",
            "安裝受控 Java 17 執行環境",
            "Install managed Java 17 runtime"
        ),
        OperationCancelDenied => (
            "当前身份无权取消该后台任务或任务不存在。",
            "目前身分無權取消此背景任務，或任務不存在。",
            "Not authorized to cancel this background operation, or the operation does not exist."
        ),
        DraftTestReenterDbPassword => (
            "数据库类型、连接地址、用户名或 SSH 隧道配置已变更，出于安全考虑请重新输入数据库密码后再测试。",
            "資料庫類型、連線位址、使用者名稱或 SSH 通道設定已變更，基於安全考量請重新輸入資料庫密碼後再測試。",
            "Database type, URL, username, or SSH tunnel configuration changed; re-enter the database password before testing."
        ),
        DraftTestReenterSshSecret => (
            "SSH 隧道主机、端口、用户名或主机密钥校验策略已变更，出于安全考虑请重新输入 SSH 凭据后再测试。",
            "SSH 通道主機、連接埠、使用者名稱或主機金鑰驗證策略已變更，基於安全考量請重新輸入 SSH 憑證後再測試。",
            "SSH tunnel host, port, username, or host-key verification policy changed; re-enter SSH credentials before testing."
        ),
        StorageDraftReenterCredentials => (
            "存储目标主机、端口、协议或校验策略已变更，出于安全考虑请重新输入存储凭据后再测试。",
            "儲存目標主機、連接埠、通訊協定或驗證策略已變更，基於安全考量請重新輸入儲存憑證後再測試。",
            "Storage target host, port, protocol, or verification policy changed; re-enter storage credentials before testing."
        ),
        TableImportPayloadRequired => (
            "导入内容不能为空，请提供 content 或 contentBase64。",
            "匯入內容不能為空，請提供 content 或 contentBase64。",
            "Import payload cannot be empty; provide content or contentBase64."
        ),
        TableImportInvalidBase64 => (
            "导入文件 Base64 编码无效。",
            "匯入檔案的 Base64 編碼無效。",
            "Invalid Base64 content for table import."
        ),
        TableImportPayloadTooLarge => (
            "导入文件大小超过 16 MiB 限制。",
            "匯入檔案大小超過 16 MiB 限制。",
            "Table import payload exceeds the 16 MiB limit."
        ),
        TableImportUnsupportedFormat => (
            "不支持的导入格式（支持 csv、json、xlsx、sql）。",
            "不支援的匯入格式（支援 csv、json、xlsx、sql）。",
            "Unsupported import format (supported: csv, json, xlsx, sql)."
        ),
    }
}

pub fn format_driver_overview_probe_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("驱动概览探测任务失败：{err}"),
        Locale::ZhTw => format!("驅動程式概覽探測任務失敗：{err}"),
        Locale::En => format!("Driver overview probe task failed: {err}"),
    }
}

pub fn format_serialize_driver_overview_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化驱动概览失败：{err}"),
        Locale::ZhTw => format!("序列化驅動程式概覽失敗：{err}"),
        Locale::En => format!("Failed to serialize driver overview: {err}"),
    }
}

pub fn format_driver_import_invalid_base64(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JDBC 驱动 Base64 内容无效：{err}"),
        Locale::ZhTw => format!("JDBC 驅動程式 Base64 內容無效：{err}"),
        Locale::En => format!("Invalid Base64 content for JDBC driver: {err}"),
    }
}

pub fn format_driver_staging_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建驱动组件暂存目录失败：{err}"),
        Locale::ZhTw => format!("建立驅動程式元件暫存目錄失敗：{err}"),
        Locale::En => format!("Failed to create driver component staging directory: {err}"),
    }
}

pub fn format_driver_staging_write_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入驱动组件暂存文件失败：{err}"),
        Locale::ZhTw => format!("寫入驅動程式元件暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to write staged driver component file: {err}"),
    }
}

pub fn format_serialize_driver_state_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化驱动组件状态失败：{err}"),
        Locale::ZhTw => format!("序列化驅動程式元件狀態失敗：{err}"),
        Locale::En => format!("Failed to serialize driver component state: {err}"),
    }
}

pub fn format_login_rate_limited(retry_after: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("登录失败次数过多，请在 {retry_after} 秒后重试。"),
        Locale::ZhTw => format!("登入失敗次數過多，請在 {retry_after} 秒後再試。"),
        Locale::En => {
            let unit = en_plural(retry_after, "second", "seconds");
            format!("Too many failed login attempts. Please retry in {retry_after} {unit}.")
        }
    }
}

pub fn format_sql_script_op_title(connection_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQL 脚本 ({connection_name})"),
        Locale::ZhTw => format!("SQL 指令碼 ({connection_name})"),
        Locale::En => format!("SQL Script ({connection_name})"),
    }
}

pub fn format_unsupported_export_format(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("不支持的导出格式「{other}」（支持 csv/json/sql/xml/markdown/xlsx）。")
        }
        Locale::ZhTw => {
            format!("不支援的匯出格式「{other}」（支援 csv/json/sql/xml/markdown/xlsx）。")
        }
        Locale::En => {
            format!(
                "Unsupported export format \"{other}\" (supported: csv/json/sql/xml/markdown/xlsx)."
            )
        }
    }
}

pub fn format_read_upload_stream_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取上传数据流失败：{err}"),
        Locale::ZhTw => format!("讀取上傳資料串流失敗：{err}"),
        Locale::En => format!("Failed to read upload stream: {err}"),
    }
}

pub fn format_write_sql_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("寫入 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to write SQL file: {err}"),
    }
}

pub fn format_flush_sql_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷盘 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("寫入磁碟同步 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to flush SQL file to disk: {err}"),
    }
}

pub fn format_publish_sql_file_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("发布 SQL 文件失败：{err}"),
        Locale::ZhTw => format!("發佈 SQL 檔案失敗：{err}"),
        Locale::En => format!("Failed to publish SQL file: {err}"),
    }
}

pub fn format_update_sql_file_mode_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("更新 SQL 文件执行模式失败：{err}"),
        Locale::ZhTw => format!("更新 SQL 檔案執行模式失敗：{err}"),
        Locale::En => format!("Failed to update SQL file execution mode: {err}"),
    }
}

pub fn format_confirm_full_object_name(target: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("请输入完整对象名确认：{target}"),
        Locale::ZhTw => format!("請輸入完整物件名稱確認：{target}"),
        Locale::En => format!("Enter the full object name to confirm: {target}"),
    }
}

pub fn format_invoke_routine_title(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("调用 {name}"),
        Locale::ZhTw => format!("呼叫 {name}"),
        Locale::En => format!("Invoke {name}"),
    }
}

pub fn format_routine_succeeded_detail(
    name: &str,
    elapsed_ms: u64,
    result_sets: usize,
    output_lines: usize,
    warnings: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "例程 {name} 执行成功（{elapsed_ms}ms，结果集 {result_sets} 个，输出 {output_lines} 行，警告 {warnings} 条）"
        ),
        Locale::ZhTw => format!(
            "常式 {name} 執行成功（{elapsed_ms}ms，結果集 {result_sets} 個，輸出 {output_lines} 行，警告 {warnings} 則）"
        ),
        Locale::En => {
            let rs_u = en_plural(result_sets, "result set", "result sets");
            let ln_u = en_plural(output_lines, "output line", "output lines");
            let wr_u = en_plural(warnings, "warning", "warnings");
            format!(
                "Routine {name} succeeded ({elapsed_ms}ms, {result_sets} {rs_u}, {output_lines} {ln_u}, {warnings} {wr_u})"
            )
        }
    }
}

pub fn format_routine_succeeded_summary(name: &str, elapsed_ms: u64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("例程 {name} 执行成功（{elapsed_ms}ms）"),
        Locale::ZhTw => format!("常式 {name} 執行成功（{elapsed_ms}ms）"),
        Locale::En => format!("Routine {name} succeeded ({elapsed_ms}ms)"),
    }
}

pub fn format_driver_install_jdbc_title(db_label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("安装 {db_label} JDBC 驱动"),
        Locale::ZhTw => format!("安裝 {db_label} JDBC 驅動程式"),
        Locale::En => format!("Install {db_label} JDBC driver"),
    }
}
