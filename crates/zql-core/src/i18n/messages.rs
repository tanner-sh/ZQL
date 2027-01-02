//! Trilingual message catalog and dynamic formatters for `zql-core`.

use super::{Locale, current_locale, en_plural};

crate::define_messages! {
    /// Static trilingual message keys owned by `zql-core`.
    pub enum CoreMsg {
        // DbType labels (only those varying across locales; ASCII brand names are shared)
        DbDameng => ("达梦", "達夢", "Dameng"),
        DbOceanBaseMySql => (
            "OceanBase（MySQL 模式）",
            "OceanBase（MySQL 模式）",
            "OceanBase (MySQL Mode)"
        ),
        DbOceanBaseOracle => (
            "OceanBase（Oracle 模式）",
            "OceanBase（Oracle 模式）",
            "OceanBase (Oracle Mode)"
        ),

        // DriverTier labels & short badges
        DriverTierNative => (
            "Tier 1 · 纯 Rust 内置",
            "Tier 1 · 純 Rust 內建",
            "Tier 1 · Built-in Pure Rust"
        ),
        DriverTierSidecarNative => (
            "Tier 2 · 原生 Sidecar / JDBC 代理",
            "Tier 2 · 原生 Sidecar / JDBC 代理",
            "Tier 2 · Native Sidecar / JDBC Agent"
        ),
        DriverTierJdbcAgent => (
            "Tier 3 · 通用 JDBC 代理",
            "Tier 3 · 通用 JDBC 代理",
            "Tier 3 · Generic JDBC Agent"
        ),
        DriverTierBadgeNative => ("T1 原生", "T1 原生", "T1 Native"),
        DriverTierBadgeSidecarNative => ("T2 代理", "T2 代理", "T2 Agent"),
        DriverTierBadgeJdbcAgent => ("T3 JDBC", "T3 JDBC", "T3 JDBC"),

        // DriverMode labels
        DriverModeAuto => ("自动（推荐）", "自動（建議）", "Auto (Recommended)"),
        DriverModeNative => ("纯 Rust 原生", "純 Rust 原生", "Pure Rust Native"),
        DriverModeExternalAgent => ("独立原生 Agent", "獨立原生 Agent", "Standalone Native Agent"),
        DriverModeJdbcAgent => ("通用 JDBC Agent", "通用 JDBC Agent", "Generic JDBC Agent"),

        // DriverRuntimeStatus labels
        DriverStatusReady => ("已就绪", "已就緒", "Ready"),
        DriverStatusMissingRuntime => ("缺少 Java 运行时", "缺少 Java 執行階段", "Missing Java Runtime"),
        DriverStatusMissingAgent => ("缺少代理包", "缺少代理套件", "Missing Agent Package"),
        DriverStatusMissingDriverJar => ("缺少厂商驱动 JAR", "缺少廠商驅動 JAR", "Missing Vendor Driver JAR"),

        // JavaRuntimeSource labels
        JavaSourceEnvVar => ("环境变量覆盖", "環境變數覆寫", "Env Override"),
        JavaSourceManaged => ("ZQL 私有托管", "ZQL 私有託管", "ZQL Managed"),
        JavaSourceJavaHome => ("JAVA_HOME", "JAVA_HOME", "JAVA_HOME"),
        JavaSourcePath => ("系统 PATH", "系統 PATH", "System PATH"),

        // Environment labels
        EnvDev => ("开发", "開發", "Dev"),
        EnvTest => ("测试", "測試", "Test"),
        EnvProd => ("生产", "正式", "Prod"),

        // SchemaObjectKind labels
        ObjView => ("视图", "檢視表", "View"),
        ObjMaterializedView => ("物化视图", "實體化檢視表", "Materialized View"),
        ObjSequence => ("序列", "序列", "Sequence"),
        ObjTrigger => ("触发器", "觸發程序", "Trigger"),
        ObjProcedure => ("存储过程", "預存程序", "Procedure"),
        ObjFunction => ("函数", "函式", "Function"),

        // RestoreConflictMode labels
        RestoreConflictSafe => ("安全模式", "安全模式", "Safe Mode"),
        RestoreConflictAppend => ("追加模式", "附加模式", "Append Mode"),
        RestoreConflictOverwrite => ("覆盖模式", "覆寫模式", "Overwrite Mode"),

        // MigrationConflictMode labels
        MigrationConflictFail => ("遇冲突失败", "遇衝突即失敗", "Fail on Conflict"),
        MigrationConflictSkip => ("跳过已存在表", "略過已存在資料表", "Skip Existing Tables"),
        MigrationConflictTruncate => ("清空后导入", "清空後匯入", "Truncate & Import"),
        MigrationConflictRecreate => ("重建目标表", "重建目標資料表", "Recreate Target Table"),

        // ManagementGroup labels
        MgmtGroupOperations => ("连接与运维", "連線與維運", "Connections & Ops"),
        MgmtGroupData => ("数据与结构", "資料與結構", "Data & Schema"),
        MgmtGroupIntegrations => ("外部集成", "外部整合", "Integrations"),
        MgmtGroupGovernance => ("安全与治理", "安全與治理", "Security & Governance"),

        // ManagementSection labels (17)
        MgmtSectionConnections => ("连接管理", "連線管理", "Connections"),
        MgmtSectionBackups => ("备份与恢复", "備份與還原", "Backup & Restore"),
        MgmtSectionSessions => ("活动会话", "活動工作階段", "Active Sessions"),
        MgmtSectionServerInfo => ("服务端信息", "伺服器資訊", "Server Info"),
        MgmtSectionPool => ("连接池", "連線池", "Connection Pool"),
        MgmtSectionSchemaDiff => ("结构对比", "結構比對", "Schema Diff"),
        MgmtSectionSchemaSnapshots => ("结构快照", "結構快照", "Schema Snapshots"),
        MgmtSectionDataDiff => ("数据对比", "資料比對", "Data Diff"),
        MgmtSectionSchemaExport => ("对象导出", "物件匯出", "Object Export"),
        MgmtSectionScheduledExports => ("定时导出", "排程匯出", "Scheduled Exports"),
        MgmtSectionDataTransfer => ("数据传输", "資料傳輸", "Data Transfer"),
        MgmtSectionDatabaseMigration => ("数据库转换", "資料庫轉換", "Database Migration"),
        MgmtSectionDataSearch => ("数据检索", "資料搜尋", "Data Search"),
        MgmtSectionMcp => ("MCP Server", "MCP Server", "MCP Server"),
        MgmtSectionAudit => ("审计日志", "稽核日誌", "Audit Log"),
        MgmtSectionUsers => ("用户管理", "使用者管理", "Users"),
        MgmtSectionAccess => ("访问控制", "存取控制", "Access Control"),

        // Audit action labels
        AuditSqlExecute => ("执行 SQL", "執行 SQL", "Execute SQL"),
        AuditSqlQuery => ("只读 SQL 查询", "唯讀 SQL 查詢", "Read-only SQL Query"),
        AuditSqlExecuteScript => ("执行 SQL 脚本", "執行 SQL 指令碼", "Execute SQL Script"),
        AuditSqlQueryPage => ("查询结果翻页", "查詢結果分頁", "Paginate Query Result"),
        AuditSqlExplain => ("查看执行计划", "檢視執行計畫", "View Execution Plan"),
        AuditSqlExport => ("导出查询结果", "匯出查詢結果", "Export Query Result"),
        AuditSqlExportDownload => ("下载定时导出文件", "下載排程匯出檔案", "Download Scheduled Export"),
        AuditSqlUnscopedMutationConfirmed => (
            "确认执行无 WHERE 的写操作",
            "確認執行無 WHERE 的寫入操作",
            "Confirm Unscoped Write (No WHERE)"
        ),
        AuditSqlTransactionBegin => ("开启手动事务", "開啟手動交易", "Begin Manual Transaction"),
        AuditSqlTransactionCommit => ("提交手动事务", "提交手動交易", "Commit Manual Transaction"),
        AuditSqlTransactionRollback => ("回滚手动事务", "回滾手動交易", "Rollback Manual Transaction"),
        AuditSqlTransactionTimeout => (
            "手动事务空闲超时自动回滚",
            "手動交易閒置逾時自動回滾",
            "Auto-rollback Idle Transaction on Timeout"
        ),
        AuditSqlSnippetCreate => ("新建 SQL 片段", "新增 SQL 片段", "Create SQL Snippet"),
        AuditSqlSnippetUpdate => ("修改 SQL 片段", "修改 SQL 片段", "Update SQL Snippet"),
        AuditSqlSnippetDelete => ("删除 SQL 片段", "刪除 SQL 片段", "Delete SQL Snippet"),
        AuditScheduledQueryCreate => ("新建定时导出", "新增排程匯出", "Create Scheduled Export"),
        AuditScheduledQueryUpdate => ("修改定时导出", "修改排程匯出", "Update Scheduled Export"),
        AuditScheduledQueryDelete => ("删除定时导出", "刪除排程匯出", "Delete Scheduled Export"),
        AuditScheduledQueryRun => ("执行定时导出", "執行排程匯出", "Run Scheduled Export"),
        AuditSqlFileUpload => ("上传 SQL 文件", "上傳 SQL 檔案", "Upload SQL File"),
        AuditSqlFileStart => ("开始执行 SQL 文件", "開始執行 SQL 檔案", "Start SQL File Execution"),
        AuditSqlFileCancel => ("取消 SQL 文件执行", "取消 SQL 檔案執行", "Cancel SQL File Execution"),
        AuditSqlFileCancelled => ("SQL 文件执行取消", "SQL 檔案執行已取消", "SQL File Execution Cancelled"),
        AuditSqlFileSuccess => ("SQL 文件执行成功", "SQL 檔案執行成功", "SQL File Execution Succeeded"),
        AuditSqlFileFailed => ("SQL 文件执行失败", "SQL 檔案執行失敗", "SQL File Execution Failed"),
        AuditTableView => ("查看表数据", "檢視資料表資料", "View Table Data"),
        AuditDataCommit => ("提交表数据变更", "提交資料表資料變更", "Commit Table Data Changes"),
        AuditDataConflictRead => ("查看数据编辑冲突", "檢視資料編輯衝突", "Inspect Data Edit Conflict"),
        AuditDataImportUpload => ("上传 CSV 导入任务", "上傳 CSV 匯入任務", "Upload CSV Import Job"),
        AuditDataSearch => ("全库数据检索", "全庫資料搜尋", "Full-database Data Search"),
        AuditDataTransferRead => (
            "跨连接传输读取源数据",
            "跨連線傳輸讀取來源資料",
            "Read Source Data for Cross-connection Transfer"
        ),
        AuditDataTransferPrepare => (
            "准备跨连接传输任务",
            "準備跨連線傳輸任務",
            "Prepare Cross-connection Transfer"
        ),
        AuditSchemaSnapshotCapture => ("采集结构快照", "擷取結構快照", "Capture Schema Snapshot"),
        AuditSchemaSnapshotUnchanged => ("结构快照无变化", "結構快照無變化", "Schema Snapshot Unchanged"),
        AuditSchemaSnapshotDelete => ("删除结构快照", "刪除結構快照", "Delete Schema Snapshot"),
        AuditSchemaSnapshotTargetSave => (
            "保存结构快照采集任务",
            "儲存結構快照擷取任務",
            "Save Schema Snapshot Schedule"
        ),
        AuditSchemaSnapshotTargetDelete => (
            "删除结构快照采集任务",
            "刪除結構快照擷取任務",
            "Delete Schema Snapshot Schedule"
        ),
        AuditSchemaDrift => ("结构漂移对比", "結構漂移比對", "Schema Drift Comparison"),
        AuditObjectDdlExport => ("批量导出对象定义", "批次匯出物件定義", "Batch Export Object DDL"),
        AuditTablePropertiesUpdate => ("修改表属性", "修改資料表屬性", "Update Table Properties"),
        AuditTableDesignExecute => ("执行表结构变更", "執行資料表結構變更", "Execute Table Schema Changes"),
        AuditTableCreate => ("新建表", "建立資料表", "Create Table"),
        AuditTableRename => ("重命名表", "重新命名資料表", "Rename Table"),
        AuditTableDrop => ("删除表", "刪除資料表", "Drop Table"),
        AuditSchemaDiff => ("对比 Schema 结构", "比對 Schema 結構", "Compare Schema Structure"),
        AuditDataDiff => ("对比表数据", "比對資料表資料", "Compare Table Data"),
        AuditObjectInvoke => ("调用数据库对象", "呼叫資料庫物件", "Invoke Database Object"),
        AuditObjectInvokeFailed => ("调用数据库对象失败", "呼叫資料庫物件失敗", "Database Object Invocation Failed"),
        AuditConnectionCreate => ("新建连接", "新增連線", "Create Connection"),
        AuditConnectionUpdate => ("修改连接", "修改連線", "Update Connection"),
        AuditConnectionDelete => ("删除连接", "刪除連線", "Delete Connection"),
        AuditConnectionPoolClose => ("关闭连接池", "關閉連線池", "Close Connection Pool"),
        AuditConnectionPoolSettingsUpdate => (
            "调整连接池上限",
            "調整連線池上限",
            "Update Connection Pool Limits"
        ),
        AuditSessionKill => ("终止数据库会话", "終止資料庫工作階段", "Kill Database Session"),
        AuditConnectionArchiveExport => ("导出连接配置", "匯出連線設定", "Export Connection Archive"),
        AuditConnectionArchiveImport => ("导入连接配置", "匯入連線設定", "Import Connection Archive"),
        AuditConfigArchiveImport => ("导入配置归档", "匯入設定封存", "Import Configuration Archive"),
        AuditBackupTaskCreate => ("新建备份任务", "新增備份任務", "Create Backup Task"),
        AuditBackupTaskUpdate => ("修改备份任务", "修改備份任務", "Update Backup Task"),
        AuditBackupTaskDelete => ("删除备份任务", "刪除備份任務", "Delete Backup Task"),
        AuditBackupTaskRun => ("执行备份", "執行備份", "Run Backup"),
        AuditBackupTaskCancel => ("取消备份", "取消備份", "Cancel Backup"),
        AuditBackupTaskCancelled => ("备份已取消", "備份已取消", "Backup Cancelled"),
        AuditBackupHistoryDelete => ("删除备份历史", "刪除備份歷史", "Delete Backup History"),
        AuditBackupVerify => ("校验备份文件", "驗證備份檔案", "Verify Backup File"),
        AuditBackupDownload => ("下载备份", "下載備份", "Download Backup"),
        AuditBackupHistoryDownload => ("下载备份历史", "下載備份歷史", "Download Backup History"),
        AuditBackupUploadFailed => ("备份上传失败", "備份上傳失敗", "Backup Upload Failed"),
        AuditBackupUploadRetry => ("重试备份上传", "重試備份上傳", "Retry Backup Upload"),
        AuditBackupUploadRetrySuccess => (
            "备份上传重试成功",
            "備份上傳重試成功",
            "Backup Upload Retry Succeeded"
        ),
        AuditBackupUploadRetryFailed => (
            "备份上传重试失败",
            "備份上傳重試失敗",
            "Backup Upload Retry Failed"
        ),
        AuditRestoreStart => ("开始恢复", "開始還原", "Start Restore"),
        AuditRestoreCancel => ("取消恢复", "取消還原", "Cancel Restore"),
        AuditRestoreCancelled => ("恢复任务已取消", "還原任務已取消", "Restore Cancelled"),
        AuditRestoreSuccess => ("恢复任务完成", "還原任務完成", "Restore Completed"),
        AuditRestoreFailed => ("恢复任务失败", "還原任務失敗", "Restore Failed"),
        AuditRestoreCommitUnknown => (
            "恢复提交结果未知",
            "還原提交結果未知",
            "Restore Commit Outcome Unknown"
        ),
        AuditStorageProfileCreate => ("新建存储配置", "新增儲存設定", "Create Storage Profile"),
        AuditStorageProfileUpdate => ("修改存储配置", "修改儲存設定", "Update Storage Profile"),
        AuditStorageProfileDelete => ("删除存储配置", "刪除儲存設定", "Delete Storage Profile"),
        AuditStorageProfileTest => ("测试存储配置", "測試儲存設定", "Test Storage Profile"),
        AuditMcpToolCall => ("MCP 工具调用", "MCP 工具呼叫", "MCP Tool Call"),
        AuditMcpSqlQuery => ("MCP 查询", "MCP 查詢", "MCP Query"),
        AuditMcpSqlExplain => ("MCP 执行计划", "MCP 執行計畫", "MCP Execution Plan"),
        AuditMcpDbExecuteScript => ("MCP 执行脚本", "MCP 執行指令碼", "MCP Execute Script"),
        AuditMcpDbExecuteScriptFailed => (
            "MCP 脚本提交失败",
            "MCP 指令碼提交失敗",
            "MCP Script Submission Failed"
        ),
        AuditMcpDbListScriptTasks => (
            "MCP 查看脚本任务列表",
            "MCP 檢視指令碼任務列表",
            "MCP List Script Tasks"
        ),
        AuditMcpDbScriptStatus => ("MCP 查询脚本任务", "MCP 查詢指令碼任務", "MCP Query Script Task Status"),
        AuditMcpScriptUpload => ("MCP 上传脚本", "MCP 上傳指令碼", "MCP Upload Script"),
        AuditMcpAgentCreate => ("新建 MCP Agent", "新增 MCP Agent", "Create MCP Agent"),
        AuditMcpAgentUpdate => ("修改 MCP Agent", "修改 MCP Agent", "Update MCP Agent"),
        AuditMcpAgentDelete => ("删除 MCP Agent", "刪除 MCP Agent", "Delete MCP Agent"),
        AuditMcpAgentRotateKey => ("轮换 MCP 密钥", "輪換 MCP 金鑰", "Rotate MCP Key"),
        AuditMcpAgentFlagsUpdate => (
            "修改 MCP Agent 开关",
            "修改 MCP Agent 開關",
            "Update MCP Agent Flags"
        ),
        AuditMcpAgentGrantUpdate => (
            "修改 MCP Agent 连接授权",
            "修改 MCP Agent 連線授權",
            "Update MCP Agent Connection Grant"
        ),
        AuditMcpAgentProdGrant => (
            "授权 MCP Agent 访问生产连接",
            "授權 MCP Agent 存取正式連線",
            "Grant MCP Agent Production Access"
        ),
        AuditMcpConfigUpdate => ("修改 MCP 配置", "修改 MCP 設定", "Update MCP Settings"),
        AuditMcpStatusUpdate => ("切换 MCP 服务状态", "切換 MCP 服務狀態", "Update MCP Server Status"),
        AuditMigrationArtifactUpload => ("上传标准迁移制品", "上傳標準遷移產物", "Upload Migration Artifact"),
        AuditMigrationArtifactFromStorage => (
            "从存储导入迁移制品",
            "從儲存匯入遷移產物",
            "Import Migration Artifact from Storage"
        ),
        AuditMigrationArtifactDownload => ("下载标准迁移制品", "下載標準遷移產物", "Download Migration Artifact"),
        AuditMigrationArtifactDelete => ("删除标准迁移制品", "刪除標準遷移產物", "Delete Migration Artifact"),
        AuditMigrationAssess => ("评估数据库类型转换", "評估資料庫類型轉換", "Assess Database Migration"),
        AuditMigrationStart => ("启动数据库迁移转换", "啟動資料庫遷移轉換", "Start Database Migration"),
        AuditMigrationDirect => ("执行在线直连迁移", "執行線上直連遷移", "Run Online Direct Migration"),
        AuditMigrationExportArtifact => ("导出标准迁移制品", "匯出標準遷移產物", "Export Migration Artifact"),
        AuditMigrationImportArtifact => ("导入标准迁移制品", "匯入標準遷移產物", "Import Migration Artifact"),
        AuditMigrationRetry => (
            "断点重试数据库迁移",
            "斷點重試資料庫遷移",
            "Resume / Retry Database Migration"
        ),
        AuditMigrationRetryFailed => (
            "重试失败的迁移项",
            "重試失敗的遷移項目",
            "Retry Failed Migration Items"
        ),
        AuditMigrationCancelRequest => (
            "请求取消数据库迁移",
            "請求取消資料庫遷移",
            "Request Database Migration Cancellation"
        ),
        AuditMigrationVerify => (
            "校验数据库迁移一致性",
            "驗證資料庫遷移一致性",
            "Verify Database Migration Consistency"
        ),
        AuditMigrationExportSuccess => (
            "导出标准迁移制品完成",
            "匯出標準遷移產物完成",
            "Export Migration Artifact Completed"
        ),
        AuditMigrationCreateSchema => (
            "自动创建目标 Schema/库",
            "自動建立目標 Schema/資料庫",
            "Auto-create Target Schema/Database"
        ),
        AuditMigrationComplete => ("数据库迁移转换完成", "資料庫遷移轉換完成", "Database Migration Completed"),
        AuditMigrationCancelled => (
            "数据库迁移转换已取消",
            "資料庫遷移轉換已取消",
            "Database Migration Cancelled"
        ),
        AuditMigrationFailed => ("数据库迁移转换失败", "資料庫遷移轉換失敗", "Database Migration Failed"),
        AuditUserCreate => ("新建用户", "新增使用者", "Create User"),
        AuditUserUpdate => ("修改用户", "修改使用者", "Update User"),
        AuditUserDelete => ("删除用户", "刪除使用者", "Delete User"),
        AuditUserEnable => ("启用用户", "啟用使用者", "Enable User"),
        AuditUserDisable => ("停用用户", "停用使用者", "Disable User"),
        AuditUserPasswordReset => ("重置用户密码", "重設使用者密碼", "Reset User Password"),
        AuditUserRoleChange => ("修改用户角色", "修改使用者角色", "Change User Role"),
        AuditUserGroupCreate => ("新建用户组", "新增使用者群組", "Create User Group"),
        AuditUserGroupUpdate => ("修改用户组", "修改使用者群組", "Update User Group"),
        AuditUserGroupDelete => ("删除用户组", "刪除使用者群組", "Delete User Group"),
        AuditConnectionAccessUpdate => ("修改连接权限", "修改連線權限", "Update Connection Permissions"),
        AuditConnectionAccessDenied => ("连接访问被拒绝", "連線存取被拒絕", "Connection Access Denied"),
        AuditAuthLogin => ("用户登录", "使用者登入", "User Sign-in"),
        AuditAuthLoginFailed => ("登录失败", "登入失敗", "Sign-in Failed"),
        AuditAuthLogout => ("用户退出", "使用者登出", "User Sign-out"),
        AuditAccessTokenCreate => ("创建访问令牌", "建立存取權杖", "Create Access Token"),
        AuditAccessTokenUpdateScope => (
            "修改访问令牌连接范围",
            "修改存取權杖連線範圍",
            "Update Access Token Connection Scope"
        ),
        AuditAccessTokenRevoke => ("吊销访问令牌", "撤銷存取權杖", "Revoke Access Token"),
        AuditAuthorizationDenied => ("系统权限被拒绝", "系統權限被拒絕", "Authorization Denied"),
        AuditAuditExport => ("导出审计日志", "匯出稽核日誌", "Export Audit Log"),
        AuditAlertTest => ("测试审计告警推送", "測試稽核告警推播", "Test Audit Alert Webhook"),
        AuditAdminBootstrap => ("初始化管理员账号", "初始化管理員帳號", "Bootstrap Admin Account"),
        AuditDriverJarImport => ("导入 JDBC 驱动 JAR", "匯入 JDBC 驅動 JAR", "Import JDBC Driver JAR"),
        AuditDriverJreImport => (
            "导入 Java 运行时 (JRE)",
            "匯入 Java 執行階段 (JRE)",
            "Import Java Runtime (JRE)"
        ),
        AuditInterruptedJobsRecovered => (
            "恢复异常中断的后台任务",
            "復原異常中斷的背景任務",
            "Recover Interrupted Background Jobs"
        ),

        // Blocking chain / sessions
        ActiveSessionsUnsupported => (
            "当前数据库类型暂不支持查看活动会话",
            "目前資料庫類型暫不支援檢視活動工作階段",
            "Active session monitoring is not supported for this database type"
        ),

        // Codec token kinds
        TokenKindRowLocator => ("行定位", "列定位", "row locator"),
        TokenKindTableCursor => ("分页游标", "分頁游標", "pagination cursor"),

        // JOIN inference static labels
        JoinForeignKeyRelation => ("外键关联", "外鍵關聯", "Foreign key relation"),

        // SQL export static errors
        SqlExportTargetRequired => (
            "导出为 SQL 时必须指定目标表名。",
            "匯出為 SQL 時必須指定目標資料表名稱。",
            "A target table name is required when exporting as SQL."
        ),

        // XLSX static errors
        XlsxExportRowsExceeded => (
            "导出行数超过 Excel 单表上限。",
            "匯出列數超過 Excel 單一工作表上限。",
            "Export row count exceeds the Excel worksheet limit."
        ),
        XlsxDataRangeTooLarge => (
            "Excel 数据区域超过 400 万个单元格。",
            "Excel 資料區域超過 400 萬個儲存格。",
            "Excel data range exceeds 4,000,000 cells."
        ),
        XlsxXmlEntryTooLarge => (
            "Excel 解压后的单个 XML 文件超过 64 MiB。",
            "Excel 解壓縮後的單一 XML 檔案超過 64 MiB。",
            "Decompressed Excel XML entry exceeds 64 MiB."
        ),
        XlsxNoUsableWorksheet => (
            "Excel 文件缺少可用工作表（未找到任何 worksheet XML）。",
            "Excel 檔案缺少可用工作表（找不到任何 worksheet XML）。",
            "Excel file has no usable worksheet (no worksheet XML found)."
        ),
        XlsxRelPathEmpty => (
            "Excel 工作表关系路径为空。",
            "Excel 工作表關聯路徑為空。",
            "Excel worksheet relationship path is empty."
        ),
        XlsxPathTraversal => (
            "Excel 工作表路径包含非法越界引用。",
            "Excel 工作表路徑包含非法越界參照。",
            "Excel worksheet path contains an illegal path traversal reference."
        ),
        XlsxRelPathInvalid => (
            "Excel 工作表关系路径无效。",
            "Excel 工作表關聯路徑無效。",
            "Invalid Excel worksheet relationship path."
        ),
        XlsxImportLimitExceeded => (
            "Excel 列号或单元格内容超过导入限制。",
            "Excel 欄號或儲存格內容超過匯入限制。",
            "Excel column index or cell content exceeds import limits."
        ),
        XlsxMaxRowsExceeded => (
            "Excel 超过单表行数上限。",
            "Excel 超過單一工作表列數上限。",
            "Excel exceeds the single-worksheet row limit."
        ),

        // Lifted validation & driver artifact messages
        McpSettingsOutOfRange => (
            "MCP 限制配置数值超出允许的安全范围。",
            "MCP 限制設定數值超出允許的安全範圍。",
            "MCP settings limit values are outside the allowed safety bounds."
        ),
        McpMaxOriginsExceeded => (
            "最多允许配置 100 个 MCP Origin。",
            "最多允許設定 100 個 MCP Origin。",
            "At most 100 MCP allowed origins may be configured."
        ),
        McpOriginHttpOnly => (
            "允许来源只支持纯 http/https origin（禁止路径、查询参数、用户信息或通配符）。",
            "允許來源只支援純 http/https origin（禁止路徑、查詢參數、使用者資訊或萬用字元）。",
            "Allowed origins must be bare http/https origins without path, query, userinfo, or wildcards."
        ),
        DriverVendorLicense => (
            "厂商许可证",
            "廠商授權條款",
            "Vendor License"
        ),
    }
}

// ── Parameterized formatters for zql-core ────────────────────────────────────

pub(crate) fn format_unsupported_locale(raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("不支持的语言标识：{raw}"),
        Locale::ZhTw => format!("不支援的語言代碼：{raw}"),
        Locale::En => format!("Unsupported locale: {raw}"),
    }
}

pub(crate) fn format_unsupported_driver_mode(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的驱动模式：{other}"),
        Locale::ZhTw => format!("不支援的驅動程式模式：{other}"),
        Locale::En => format!("Unsupported driver mode: {other}"),
    }
}

pub(crate) fn format_unsupported_db_type(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的数据库类型：{other}"),
        Locale::ZhTw => format!("不支援的資料庫類型：{other}"),
        Locale::En => format!("Unsupported database type: {other}"),
    }
}

pub(crate) fn format_unsupported_export_format(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的导出格式：{other}"),
        Locale::ZhTw => format!("不支援的匯出格式：{other}"),
        Locale::En => format!("Unsupported export format: {other}"),
    }
}

pub(crate) fn format_unsupported_routine_param_mode(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的例程参数模式：{other}"),
        Locale::ZhTw => format!("不支援的常式參數模式：{other}"),
        Locale::En => format!("Unsupported routine parameter mode: {other}"),
    }
}

pub(crate) fn format_unsupported_restore_conflict_mode(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的恢复冲突策略：{other}"),
        Locale::ZhTw => format!("不支援的還原衝突策略：{other}"),
        Locale::En => format!("Unsupported restore conflict policy: {other}"),
    }
}

pub(crate) fn format_unsupported_migration_conflict_mode(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的迁移冲突策略：{other}"),
        Locale::ZhTw => format!("不支援的遷移衝突策略：{other}"),
        Locale::En => format!("Unsupported migration conflict policy: {other}"),
    }
}

pub(crate) fn format_unsupported_archive_conflict(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("不支持的配置归档冲突策略：{other}（仅支持 skip / rename / overwrite）")
        }
        Locale::ZhTw => {
            format!("不支援的設定封存衝突策略：{other}（僅支援 skip / rename / overwrite）")
        }
        Locale::En => format!(
            "Unsupported config archive conflict policy: {other} (supported: skip / rename / overwrite)"
        ),
    }
}

pub(crate) fn format_json_import_parse_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 JSON 导入文件失败：{err}"),
        Locale::ZhTw => format!("解析 JSON 匯入檔案失敗：{err}"),
        Locale::En => format!("Failed to parse JSON import file: {err}"),
    }
}

// ExecutionGuard messages
pub(crate) fn format_guard_readonly(connection_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("连接「{connection_name}」为只读连接，已拒绝写入或结构变更操作。"),
        Locale::ZhTw => format!("連線「{connection_name}」為唯讀連線，已拒絕寫入或結構變更操作。"),
        Locale::En => format!(
            "Connection \"{connection_name}\" is read-only; write and schema-change operations are rejected."
        ),
    }
}

pub(crate) fn format_guard_production(connection_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("当前连接「{connection_name}」属于生产环境，请输入完整连接名确认后再执行。")
        }
        Locale::ZhTw => {
            format!("目前連線「{connection_name}」屬於正式環境，請輸入完整連線名稱確認後再執行。")
        }
        Locale::En => format!(
            "Connection \"{connection_name}\" is a production environment; enter the exact connection name to confirm before executing."
        ),
    }
}

pub(crate) fn format_guard_unscoped_mutations(count: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("检测到 {count} 条不含顶层 WHERE 条件的 UPDATE/DELETE 语句，请确认后再执行。")
        }
        Locale::ZhTw => {
            format!("偵測到 {count} 條不含頂層 WHERE 條件的 UPDATE/DELETE 陳述式，請確認後再執行。")
        }
        Locale::En => format!(
            "Detected {count} UPDATE/DELETE {} without a top-level WHERE clause; confirm before executing.",
            en_plural(count, "statement", "statements")
        ),
    }
}

// Blocking chain / sessions formatters
pub(crate) fn format_duration_seconds(seconds: i64, locale: Locale) -> String {
    if seconds < 60 {
        match locale {
            Locale::ZhCn | Locale::ZhTw => format!("{seconds} 秒"),
            Locale::En => format!("{seconds}s"),
        }
    } else if seconds < 3600 {
        let m = seconds / 60;
        let s = seconds % 60;
        match locale {
            Locale::ZhCn | Locale::ZhTw => format!("{m} 分 {s} 秒"),
            Locale::En => format!("{m}m {s}s"),
        }
    } else {
        let h = seconds / 3600;
        let m = (seconds % 3600) / 60;
        match locale {
            Locale::ZhCn => format!("{h} 小时 {m} 分"),
            Locale::ZhTw => format!("{h} 小時 {m} 分"),
            Locale::En => format!("{h}h {m}m"),
        }
    }
}

pub(crate) fn format_idle_duration(duration: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("空闲 {duration}"),
        Locale::ZhTw => format!("閒置 {duration}"),
        Locale::En => format!("Idle {duration}"),
    }
}

pub(crate) fn format_session_summary_all_active(total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {total} 个会话，全部正在执行"),
        Locale::ZhTw => format!("共 {total} 個工作階段，全部正在執行"),
        Locale::En => match total {
            0 => "0 sessions".into(),
            1 => "1 session, active".into(),
            n => format!("{n} sessions, all active"),
        },
    }
}

pub(crate) fn format_session_summary_mixed(
    total: usize,
    active: usize,
    idle: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "共 {total} 个会话：{active} 个正在执行，{idle} 个空闲（多为各客户端连接池常驻的连接）"
        ),
        Locale::ZhTw => format!(
            "共 {total} 個工作階段：{active} 個正在執行，{idle} 個閒置（多為各用戶端連線池常駐的連線）"
        ),
        Locale::En => format!(
            "{total} {}: {active} active, {idle} idle (mostly persistent client connection-pool sessions)",
            en_plural(total, "session", "sessions")
        ),
    }
}

// Codec formatters
pub(crate) fn format_token_invalid_format(kind: CoreMsg) -> String {
    let locale = current_locale();
    let label = kind.get(locale);
    match locale {
        Locale::ZhCn => format!("无效的{label}令牌格式。"),
        Locale::ZhTw => format!("無效的{label}權杖格式。"),
        Locale::En => format!("Invalid {label} token format."),
    }
}

pub(crate) fn format_token_invalid_sig_encoding(kind: CoreMsg) -> String {
    let locale = current_locale();
    let label = kind.get(locale);
    match locale {
        Locale::ZhCn => format!("{label}令牌签名编码无效。"),
        Locale::ZhTw => format!("{label}權杖簽章編碼無效。"),
        Locale::En => format!("Invalid {label} token signature encoding."),
    }
}

pub(crate) fn format_token_sig_verify_failed(kind: CoreMsg) -> String {
    let locale = current_locale();
    let label = kind.get(locale);
    match locale {
        Locale::ZhCn => format!("{label}令牌签名校验失败。"),
        Locale::ZhTw => format!("{label}權杖簽章驗證失敗。"),
        Locale::En => format!("Failed to verify {label} token signature."),
    }
}

pub(crate) fn format_token_payload_decode_failed(kind: CoreMsg) -> String {
    let locale = current_locale();
    let label = kind.get(locale);
    match locale {
        Locale::ZhCn => format!("{label}令牌载荷解码失败。"),
        Locale::ZhTw => format!("{label}權杖酬載解碼失敗。"),
        Locale::En => format!("Failed to decode {label} token payload."),
    }
}

pub(crate) fn format_token_payload_invalid(kind: CoreMsg) -> String {
    let locale = current_locale();
    let label = kind.get(locale);
    match locale {
        Locale::ZhCn => format!("{label}令牌载荷结构无效。"),
        Locale::ZhTw => format!("{label}權杖酬載結構無效。"),
        Locale::En => format!("Invalid {label} token payload structure."),
    }
}

pub(crate) fn format_token_serialize_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化令牌失败：{err}"),
        Locale::ZhTw => format!("序列化權杖失敗：{err}"),
        Locale::En => format!("Failed to serialize token: {err}"),
    }
}

// Cron evaluation formatters
pub(crate) fn format_cron_invalid_date(part: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 cron 日期：{part}"),
        Locale::ZhTw => format!("無效的 cron 日期：{part}"),
        Locale::En => format!("Invalid cron day expression: {part}"),
    }
}

pub(crate) fn format_cron_invalid_expr(expr: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("cron 表达式不合法（需 5 或 6 个字段）：{expr}"),
        Locale::ZhTw => format!("cron 運算式無效（需 5 或 6 個欄位）：{expr}"),
        Locale::En => format!("Invalid cron expression (expected 5 or 6 fields): {expr}"),
    }
}

pub(crate) fn format_cron_unknown_timezone(tz: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法识别的时区：{tz}"),
        Locale::ZhTw => format!("無法辨識的時區：{tz}"),
        Locale::En => format!("Unrecognized timezone: {tz}"),
    }
}

pub(crate) fn format_cron_invalid_field(field: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 cron 字段：{field}"),
        Locale::ZhTw => format!("無效的 cron 欄位：{field}"),
        Locale::En => format!("Invalid cron field: {field}"),
    }
}

pub(crate) fn format_cron_invalid_step(seg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 cron 步长：{seg}"),
        Locale::ZhTw => format!("無效的 cron 間隔值：{seg}"),
        Locale::En => format!("Invalid cron step: {seg}"),
    }
}

pub(crate) fn format_cron_invalid_range(seg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 cron 范围：{seg}"),
        Locale::ZhTw => format!("無效的 cron 範圍：{seg}"),
        Locale::En => format!("Invalid cron range: {seg}"),
    }
}

pub(crate) fn format_cron_out_of_range(seg: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("cron 字段越界：{seg}"),
        Locale::ZhTw => format!("cron 欄位超出範圍：{seg}"),
        Locale::En => format!("Cron field value out of range: {seg}"),
    }
}

pub(crate) fn format_cron_empty_field(field: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("空的 cron 字段：{field}"),
        Locale::ZhTw => format!("空的 cron 欄位：{field}"),
        Locale::En => format!("Empty cron field: {field}"),
    }
}

pub(crate) fn format_cron_invalid_number(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 cron 数值：{raw}"),
        Locale::ZhTw => format!("無效的 cron 數值：{raw}"),
        Locale::En => format!("Invalid cron number: {raw}"),
    }
}

// JOIN inference formatters
pub(crate) fn format_join_same_name_pk(referrer: &str, ref_col: &str, owner: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{referrer}.{ref_col} 与 {owner} 的主键同名"),
        Locale::ZhTw => format!("{referrer}.{ref_col} 與 {owner} 的主鍵同名"),
        Locale::En => format!("{referrer}.{ref_col} matches primary key name of {owner}"),
    }
}

pub(crate) fn format_join_id_suffix(referrer: &str, col: &str, owner: &str, stem: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{referrer}.{col} 指向 {owner}（按 {stem}_id 命名推断）"),
        Locale::ZhTw => format!("{referrer}.{col} 指向 {owner}（依 {stem}_id 命名推斷）"),
        Locale::En => {
            format!("{referrer}.{col} references {owner} (inferred from {stem}_id naming)")
        }
    }
}

// SQL export formatters
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn format_export_create_dir_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建导出目录失败：{err}"),
        Locale::ZhTw => format!("建立匯出目錄失敗：{err}"),
        Locale::En => format!("Failed to create export directory: {err}"),
    }
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn format_export_create_tmp_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建导出临时文件失败：{err}"),
        Locale::ZhTw => format!("建立匯出暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to create temporary export file: {err}"),
    }
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn format_export_flush_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新导出文件缓冲区失败：{err}"),
        Locale::ZhTw => format!("重新整理匯出檔案緩衝區失敗：{err}"),
        Locale::En => format!("Failed to flush export file buffer: {err}"),
    }
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn format_export_finalize_tmp_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("落盘导出临时文件失败：{err}"),
        Locale::ZhTw => format!("寫入匯出暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to finalize temporary export file: {err}"),
    }
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn format_export_rename_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("原子写入导出文件失败：{err}"),
        Locale::ZhTw => format!("原子寫入匯出檔案失敗：{err}"),
        Locale::En => format!("Failed to atomically write export file: {err}"),
    }
}

pub(crate) fn format_export_write_data_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入导出数据失败：{err}"),
        Locale::ZhTw => format!("寫入匯出資料失敗：{err}"),
        Locale::En => format!("Failed to write export data: {err}"),
    }
}

pub(crate) fn format_export_json_write_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 导出写入失败：{err}"),
        Locale::ZhTw => format!("JSON 匯出寫入失敗：{err}"),
        Locale::En => format!("Failed to write JSON export: {err}"),
    }
}

pub(crate) fn format_export_json_key_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 键序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 鍵序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON key: {err}"),
    }
}

pub(crate) fn format_export_json_num_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 数值序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 數值序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON number: {err}"),
    }
}

pub(crate) fn format_export_json_float_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 浮点序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 浮點數序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON float: {err}"),
    }
}

pub(crate) fn format_export_json_str_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 字符串序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 字串序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON string: {err}"),
    }
}

// XLSX formatters
pub(crate) fn format_xlsx_write_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 xlsx 失败：{err}"),
        Locale::ZhTw => format!("寫入 xlsx 失敗：{err}"),
        Locale::En => format!("Failed to write xlsx: {err}"),
    }
}

pub(crate) fn format_xlsx_write_sheet_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 xlsx 工作表失败：{err}"),
        Locale::ZhTw => format!("寫入 xlsx 工作表失敗：{err}"),
        Locale::En => format!("Failed to write xlsx worksheet: {err}"),
    }
}

pub(crate) fn format_xlsx_write_data_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入 xlsx 数据失败：{err}"),
        Locale::ZhTw => format!("寫入 xlsx 資料失敗：{err}"),
        Locale::En => format!("Failed to write xlsx data: {err}"),
    }
}

pub(crate) fn format_xlsx_finish_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("封装 xlsx 失败：{err}"),
        Locale::ZhTw => format!("封裝 xlsx 失敗：{err}"),
        Locale::En => format!("Failed to finalize xlsx archive: {err}"),
    }
}

pub(crate) fn format_xlsx_open_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无法打开 Excel 文件：{err}"),
        Locale::ZhTw => format!("無法開啟 Excel 檔案：{err}"),
        Locale::En => format!("Failed to open Excel file: {err}"),
    }
}

pub(crate) fn format_xlsx_missing_sheet(sheet_path: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("Excel 文件缺少工作表 {sheet_path}。"),
        Locale::ZhTw => format!("Excel 檔案缺少工作表 {sheet_path}。"),
        Locale::En => format!("Excel file is missing worksheet {sheet_path}."),
    }
}

pub(crate) fn format_xlsx_parse_workbook_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 workbook.xml 失败：{err}"),
        Locale::ZhTw => format!("解析 workbook.xml 失敗：{err}"),
        Locale::En => format!("Failed to parse workbook.xml: {err}"),
    }
}

pub(crate) fn format_xlsx_parse_rels_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 workbook.xml.rels 失败：{err}"),
        Locale::ZhTw => format!("解析 workbook.xml.rels 失敗：{err}"),
        Locale::En => format!("Failed to parse workbook.xml.rels: {err}"),
    }
}

pub(crate) fn format_xlsx_parse_shared_strings_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 sharedStrings 失败：{err}"),
        Locale::ZhTw => format!("解析 sharedStrings 失敗：{err}"),
        Locale::En => format!("Failed to parse sharedStrings: {err}"),
    }
}

pub(crate) fn format_xlsx_parse_shared_strings_xml_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 sharedStrings XML 失败：{err}"),
        Locale::ZhTw => format!("解析 sharedStrings XML 失敗：{err}"),
        Locale::En => format!("Failed to parse sharedStrings XML: {err}"),
    }
}

pub(crate) fn format_xlsx_parse_styles_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 styles.xml 失败：{err}"),
        Locale::ZhTw => format!("解析 styles.xml 失敗：{err}"),
        Locale::En => format!("Failed to parse styles.xml: {err}"),
    }
}

pub(crate) fn format_xlsx_parse_cell_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析工作表单元格失败：{err}"),
        Locale::ZhTw => format!("解析工作表儲存格失敗：{err}"),
        Locale::En => format!("Failed to parse worksheet cell: {err}"),
    }
}

pub(crate) fn format_xlsx_parse_sheet_xml_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析工作表 XML 失败：{err}"),
        Locale::ZhTw => format!("解析工作表 XML 失敗：{err}"),
        Locale::En => format!("Failed to parse worksheet XML: {err}"),
    }
}
