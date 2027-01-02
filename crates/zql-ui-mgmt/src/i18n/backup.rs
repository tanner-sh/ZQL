//! Trilingual i18n dictionary and typed formatters for `backup_panel.rs`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys for the Backup & Restore management panel.
    pub enum BackupMsg {
        // Sub-tabs & top toolbar
        TabTasks => ("备份任务", "備份任務", "Backup Tasks"),
        TabHistory => ("备份历史", "備份歷史", "Backup History"),
        TabRestore => ("恢复中心", "還原中心", "Restore Center"),
        TabStorage => ("文件服务", "檔案服務", "File Services"),
        TabNativeTools => ("原生工具", "原生工具", "Native Tools"),
        BtnRefresh => ("刷新", "重新整理", "Refresh"),

        // Storage protocol & readiness badges
        BadgeFtpPlain => ("FTP · 明文", "FTP · 明文", "FTP · Plain"),
        BadgeMountMode501 => (
            "挂载点模式 (未配直连 -> 501)",
            "掛載點模式 (未設直連 -> 501)",
            "Mount-only (no direct config -> 501)"
        ),
        BadgeReady => ("已就绪", "已就緒", "Ready"),
        BadgeConnError => ("连接异常", "連線異常", "Connection Error"),
        BadgeUntested => ("直连待测", "直連待測", "Untested"),
        BadgeSkipVerify => ("跳过校验", "略過驗證", "Skip Verify"),

        // Input & textarea placeholders (24 InputState + 1 TextareaState)
        PlaceholderRestoreFile => (
            "待恢复 .sql / .dump / .dmp 备份文件绝对路径…",
            "待還原 .sql / .dump / .dmp 備份檔案絕對路徑…",
            "Absolute path to .sql / .dump / .dmp backup file..."
        ),
        PlaceholderTaskName => (
            "例如 每日全库备份",
            "例如 每日全資料庫備份",
            "e.g. Daily Full Backup"
        ),
        PlaceholderTaskSchema => (
            "例如 public（可选）",
            "例如 public（選填）",
            "e.g. public (optional)"
        ),
        PlaceholderTaskTables => (
            "逗号分隔，如 orders, customers",
            "以逗號分隔，如 orders, customers",
            "Comma-separated, e.g. orders, customers"
        ),
        PlaceholderTaskCron => (
            "例如 0 2 * * *（留空仅手动触发）",
            "例如 0 2 * * *（留空僅手動觸發）",
            "e.g. 0 2 * * * (leave blank for manual only)"
        ),
        PlaceholderTaskTz => (
            "例如 Asia/Shanghai",
            "例如 Asia/Taipei",
            "e.g. UTC or Asia/Shanghai"
        ),
        PlaceholderTaskRetentionCount => (
            "保留份数",
            "保留份數",
            "Copies to keep"
        ),
        PlaceholderTaskRetentionDays => (
            "可选，如 30",
            "選填，如 30",
            "Optional, e.g. 30"
        ),
        PlaceholderTaskRemotePath => (
            "例如 daily/orders（可选）",
            "例如 daily/orders（選填）",
            "e.g. daily/orders (optional)"
        ),
        PlaceholderRestoreNsMap => (
            "例如 src_schema:dst_schema（可选）",
            "例如 src_schema:dst_schema（選填）",
            "e.g. src_schema:dst_schema (optional)"
        ),
        PlaceholderSpName => (
            "例如 归档备份服务器",
            "例如 封存備份伺服器",
            "e.g. Archive Backup Server"
        ),
        PlaceholderSpHost => (
            "例如 10.0.0.20 或 nas.local",
            "例如 10.0.0.20 或 nas.local",
            "e.g. 10.0.0.20 or nas.local"
        ),
        PlaceholderSpPort => ("默认端口", "預設連接埠", "Default port"),
        PlaceholderSpBasePath => (
            "例如 /backups/zql",
            "例如 /backups/zql",
            "e.g. /backups/zql"
        ),
        PlaceholderSpUser => ("登录用户名", "登入使用者名稱", "Login username"),
        PlaceholderSpPass => (
            "密码（编辑留空保留原值）",
            "密碼（編輯時留空保留原值）",
            "Password (leave blank when editing to keep)"
        ),
        PlaceholderSpPrivateKey => (
            "SSH 私钥 PEM 内容（编辑留空保留原值）",
            "SSH 私鑰 PEM 內容（編輯時留空保留原值）",
            "SSH private key PEM (leave blank when editing to keep)"
        ),
        PlaceholderSpPassphrase => (
            "私钥密语（可选）",
            "私鑰密碼片語（選填）",
            "Key passphrase (optional)"
        ),
        PlaceholderSpFingerprint => (
            "SHA256:...（可选）",
            "SHA256:...（選填）",
            "SHA256:... (optional)"
        ),
        PlaceholderSpShare => (
            "例如 db_backups",
            "例如 db_backups",
            "e.g. db_backups"
        ),
        PlaceholderSpDomain => (
            "例如 CORP（可选）",
            "例如 CORP（選填）",
            "e.g. CORP (optional)"
        ),
        PlaceholderSpExport => (
            "例如 /exports/backups",
            "例如 /exports/backups",
            "e.g. /exports/backups"
        ),
        PlaceholderSpUid => ("默认 65534", "預設 65534", "Default 65534"),
        PlaceholderSpGid => ("默认 65534", "預設 65534", "Default 65534"),
        PlaceholderSpGroups => (
            "例如 20,30（可选）",
            "例如 20,30（選填）",
            "e.g. 20,30 (optional)"
        ),

        // Validation & static status messages
        ErrRetentionDaysPositive => (
            "保留天数需为正整数。",
            "保留天數須為正整數。",
            "Retention days must be a positive integer."
        ),
        ErrRetentionCountPositive => (
            "保留份数需为大于 0 的整数。",
            "保留份數須為大於 0 的整數。",
            "Retention count must be a positive integer (> 0)."
        ),
        ErrStorageReenterCredentials => (
            "存储目标（协议 / 主机 / 端口 / 用户名 / 共享路径）已变更，请重新输入密码或私钥后再测试，禁止向新主机发送原存储凭据。",
            "儲存目標（通訊協定 / 主機 / 連接埠 / 使用者名稱 / 共用路徑）已變更，請重新輸入密碼或私鑰後再測試，禁止向新主機傳送原儲存憑證。",
            "Storage target (protocol, host, port, username, or share/export) changed. Re-enter password or private key before testing; stored credentials will not be sent to a different host."
        ),
        HintLegacyTaskMissingTimezone => (
            "旧任务未显式设置时区（原默认按 UTC 执行），保存前请确认目标 IANA 时区。",
            "舊任務未明確設定時區（原預設按 UTC 執行），儲存前請確認目標 IANA 時區。",
            "Legacy task has no explicit timezone (defaulted to UTC). Confirm the target IANA timezone before saving."
        ),
        BadgeMissingTimezone => (
            "未设时区 (UTC)",
            "未設時區 (UTC)",
            "No TZ (UTC)"
        ),
        UnknownRestoreBannerTitle => (
            "高危警告：存在提交结果不明 (UNKNOWN) 的恢复任务",
            "高風險警告：存在提交結果不明 (UNKNOWN) 的還原任務",
            "HIGH RISK: Restore Job Ended with UNKNOWN Commit Outcome"
        ),
        UnknownRestoreBannerDesc => (
            "恢复事务在 COMMIT 阶段发生异常或连接中断，目标库可能已经提交变更。请先人工核实目标数据库数据与表结构状态，切勿盲目重试恢复！",
            "還原交易在 COMMIT 階段發生異常或連線中斷，目標資料庫可能已經提交變更。請先人工核實目標資料庫資料與資料表結構狀態，切勿盲目重試還原！",
            "An error or disconnect occurred during COMMIT, so changes may already be committed on the target database. Manually inspect the target database first and do NOT blindly retry restore!"
        ),
        BtnCancelRestore => (
            "取消恢复",
            "取消還原",
            "Cancel Restore"
        ),
        StatusRestoreCancelRequested => (
            "已请求取消恢复任务",
            "已請求取消還原任務",
            "Restore cancellation requested"
        ),
        ConfirmDeleteTaskTitle => (
            "确认删除备份任务",
            "確認刪除備份任務",
            "Confirm Delete Backup Task"
        ),
        ConfirmDeleteHistoryTitle => (
            "确认删除备份历史记录",
            "確認刪除備份歷史記錄",
            "Confirm Delete Backup History"
        ),
        ConfirmDeleteStorageTitle => (
            "确认删除远程文件服务",
            "確認刪除遠端檔案服務",
            "Confirm Delete File Service"
        ),
        BtnConfirmDelete => (
            "确认删除",
            "確認刪除",
            "Delete"
        ),
        StatusCronValidPreview => (
            "Cron 计划表达式有效，已计算最近 5 次触发时间",
            "Cron 排程運算式有效，已計算最近 5 次觸發時間",
            "Cron expression is valid; computed the next 5 trigger times"
        ),
        StatusCancelRequested => (
            "已请求取消运行中的备份任务",
            "已請求取消執行中的備份任務",
            "Cancellation requested for the running backup task"
        ),
        StatusCancelUnavailable => (
            "该备份任务已结束或无法取消",
            "該備份任務已結束或無法取消",
            "This backup task has already finished or cannot be cancelled"
        ),
        ErrSelectActiveConn => (
            "请先选择活动连接。",
            "請先選擇目前連線。",
            "Please select an active connection first."
        ),
        ErrTaskNameEmpty => (
            "任务名称不能为空。",
            "任務名稱不能為空。",
            "Task name cannot be empty."
        ),
        ErrRetentionPolicyRequired => (
            "请先设置保留份数或保留天数后再执行清理。",
            "請先設定保留份數或保留天數後再執行清理。",
            "Configure retention count or retention days before pruning."
        ),
        ErrSelectRestoreTargetConn => (
            "请先选择恢复目标连接。",
            "請先選擇還原目標連線。",
            "Please select a target connection for restore first."
        ),
        ErrSelectRestoreFile => (
            "请填写待恢复文件路径或从备份历史中选择。",
            "請填寫待還原檔案路徑或從備份歷史中選擇。",
            "Enter a backup file path to restore or pick one from Backup History."
        ),
        ErrRestoreFileEmpty => (
            "待恢复文件路径不能为空。",
            "待還原檔案路徑不能為空。",
            "Restore file path cannot be empty."
        ),
        ErrStorageNameHostEmpty => (
            "文件服务名称和主机地址不能为空。",
            "檔案服務名稱與主機位址不能為空。",
            "File service name and host address cannot be empty."
        ),
        ErrPortRange => (
            "端口应在 1 到 65535 之间。",
            "連接埠應介於 1 到 65535 之間。",
            "Port must be between 1 and 65535."
        ),
        NativeCliFallback => ("原生 CLI", "原生 CLI", "Native CLI"),

        // Backup Tasks tab
        MethodLogicalSql => ("逻辑 SQL", "邏輯 SQL", "Logical SQL"),
        MethodBuiltinDialectBadge => (
            "当前方言内置",
            "目前方言內建",
            "Built-in for Dialect"
        ),
        ScopeFull => ("全库 FULL", "全資料庫 FULL", "Full DB"),
        ScopeSchema => ("指定 Schema", "指定 Schema", "Schema"),
        ScopeTables => ("指定表", "指定資料表", "Tables"),
        StorageLocalOnly => ("仅本地存储", "僅本機儲存", "Local Storage Only"),
        FormEditTaskTitle => ("编辑备份任务", "編輯備份任務", "Edit Backup Task"),
        FormNewTaskTitle => ("新建备份任务", "新建備份任務", "New Backup Task"),
        FieldTaskName => ("任务名称 *", "任務名稱 *", "Task Name *"),
        FieldBackupMethod => ("备份方式", "備份方式", "Backup Method"),
        FieldBackupScope => ("备份范围", "備份範圍", "Backup Scope"),
        FieldTargetStorage => ("目标存储位置", "目標儲存位置", "Target Storage"),
        FieldTargetSchema => ("目标 Schema", "目標 Schema", "Target Schema"),
        FieldTableList => (
            "表名清单（TABLES 模式，逗号分隔）",
            "資料表清單（TABLES 模式，以逗號分隔）",
            "Tables (TABLES mode, comma-separated)"
        ),
        FieldCronSchedule => ("定时计划 (Cron)", "排程計畫 (Cron)", "Schedule (Cron)"),
        BtnPreviewCron => ("预览触发时间", "預覽觸發時間", "Preview Schedule"),
        FieldScheduleZone => ("计划时区", "排程時區", "Schedule Timezone"),
        FieldRetentionCount => ("保留份数", "保留份數", "Keep Copies"),
        FieldRetentionDays => (
            "保留天数（可选）",
            "保留天數（選填）",
            "Retention Days (Optional)"
        ),
        FieldRemoteSubdir => (
            "远端存储子目录（可选）",
            "遠端儲存子目錄（選填）",
            "Remote Subdirectory (Optional)"
        ),
        BtnCancelEdit => ("取消编辑", "取消編輯", "Cancel Edit"),
        BtnUpdateTask => ("更新备份任务", "更新備份任務", "Update Task"),
        BtnSaveTask => ("保存备份任务", "儲存備份任務", "Save Task"),
        TasksEmptyHint => (
            "当前连接尚未配置定时或手动备份任务。",
            "目前連線尚未設定排程或手動備份任務。",
            "No scheduled or manual backup tasks configured for this connection."
        ),
        TooltipMoreActions => ("更多操作", "更多操作", "More Actions"),
        MenuDisableSchedule => ("停用定时计划", "停用排程計畫", "Disable Schedule"),
        MenuEnableSchedule => ("启用定时计划", "啟用排程計畫", "Enable Schedule"),
        MenuPruneExpired => (
            "按保留策略清理过期备份",
            "依保留策略清理過期備份",
            "Prune Expired Backups"
        ),
        MenuDeleteTask => ("删除备份任务", "刪除備份任務", "Delete Backup Task"),
        PillLastSuccess => ("上次成功", "上次成功", "Last Succeeded"),
        PillRunning => ("运行中", "執行中", "Running"),
        PillLastFailed => ("上次失败", "上次失敗", "Last Failed"),
        PillNeverRun => ("未运行", "未執行", "Never Run"),
        PillEnabled => ("已启用", "已啟用", "Enabled"),
        PillDisabled => ("已停用", "已停用", "Disabled"),
        ManualTriggerOnly => ("仅手动触发", "僅手動觸發", "Manual only"),
        BtnRunBackupNow => ("立即备份", "立即備份", "Backup Now"),
        BtnEdit => ("编辑", "編輯", "Edit"),

        // Backup History tab
        HistoryEmptyTitle => ("暂无备份历史记录", "暫無備份歷史記錄", "No Backup History"),
        HistoryEmptySubtitle => (
            "在「备份任务」中创建并执行备份后，产物将在此列出并支持 SHA-256 完整性校验。",
            "在「備份任務」中建立並執行備份後，備份產物將列於此處並支援 SHA-256 完整性驗證。",
            "Create and run a task in Backup Tasks to see artifacts here with SHA-256 integrity verification."
        ),
        MenuDownloadBackup => ("下载备份文件", "下載備份檔案", "Download Backup"),
        MenuRetryUpload => ("重试远程上传", "重試遠端上傳", "Retry Remote Upload"),
        MenuCopyArtifactPath => ("复制产物路径", "複製產物路徑", "Copy Artifact Path"),
        MenuDeleteHistory => ("删除历史记录", "刪除歷史記錄", "Delete History Entry"),
        StatusBackupDownloaded => ("备份文件已保存", "備份檔案已儲存", "Backup file saved"),
        StatusUploadRetried => ("已重新触发远程上传", "已重新觸發遠端上傳", "Remote upload retried"),
        StatusRestoreFileUploaded => ("备份文件已上传就绪", "備份檔案已上傳就緒", "Restore file uploaded and ready"),
        BtnCancelTask => ("取消任务", "取消任務", "Cancel Task"),
        BtnVerifySha256 => ("校验 SHA-256", "驗證 SHA-256", "Verify SHA-256"),
        BtnUseForRestore => ("用于恢复", "用於還原", "Use for Restore"),

        // Restore Center tab
        BtnChooseFile => ("选择文件…", "選擇檔案…", "Browse..."),
        PromptChooseRestoreFile => (
            "选择待恢复的备份文件 (.sql/.dump/.dmp)",
            "選擇待還原的備份檔案 (.sql/.dump/.dmp)",
            "Select a backup file to restore (.sql/.dump/.dmp)"
        ),
        FormatAutoDetect => ("自动检测", "自動偵測", "Auto-detect"),
        RestoreBinaryNativeNotice => (
            "二进制归档格式将自动调用对应本地原生 CLI 工具",
            "二進位封存格式將自動呼叫對應的本機原生 CLI 工具",
            "Binary archive formats automatically invoke the matching local native CLI tool"
        ),
        SwitchPreferNativeCli => (
            "优先使用本地原生 CLI 工具",
            "優先使用本機原生 CLI 工具",
            "Prefer local native CLI tool"
        ),
        FormRestoreConfigTitle => ("恢复配置", "還原設定", "Restore Configuration"),
        FormRestoreConfigDesc => (
            "建议在执行恢复前先运行「恢复预检」，核对语句数量、冲突表与隐式提交风险。",
            "建議在執行還原前先執行「還原預檢」，核對陳述式數量、衝突資料表與隱式提交風險。",
            "Run Restore Preflight before restoring to review statement count, conflicting tables, and implicit-commit risks."
        ),
        FieldRestoreFilePath => (
            "待恢复备份文件路径 *",
            "待還原備份檔案路徑 *",
            "Backup File Path *"
        ),
        FieldFormatOverride => ("文件格式覆盖", "檔案格式覆寫", "Format Override"),
        FieldConflictMode => (
            "表冲突处理策略",
            "資料表衝突處理策略",
            "Table Conflict Policy"
        ),
        FieldNamespaceMap => (
            "命名空间映射（可选）",
            "命名空間對應（選填）",
            "Namespace Mapping (Optional)"
        ),
        FieldExecutionEngine => ("执行引擎", "執行引擎", "Execution Engine"),
        BtnRestorePreflight => (
            "恢复预检 (Preflight)",
            "還原預檢 (Preflight)",
            "Restore Preflight"
        ),
        BtnRestoreBackground => ("后台提交恢复", "背景提交還原", "Run in Background"),
        BtnStartRestore => ("开始执行恢复", "開始執行還原", "Start Restore"),
        MetricStatementCount => ("解析语句数", "解析陳述式數", "Parsed Statements"),
        MetricTargetTables => ("涉及目标表", "涉及目標資料表", "Target Tables"),
        MetricConflictTables => ("冲突已存在表", "衝突既有資料表", "Conflicting Tables"),
        WarningImplicitDdlCommit => (
            "目标数据库方言中 DDL 会触发隐式事务提交，失败后可能无法完全回滚。",
            "目標資料庫方言中 DDL 會觸發隱式交易提交，失敗後可能無法完全回滾。",
            "DDL triggers implicit transaction commits in the target dialect; rollback may be incomplete on failure."
        ),
        RestoreJobsEmptyHint => (
            "暂无恢复任务执行记录。",
            "暫無還原任務執行記錄。",
            "No restore jobs recorded yet."
        ),

        // File Services (Storage) tab
        SftpAuthPassword => ("密码认证", "密碼驗證", "Password"),
        SftpAuthPrivateKey => ("私钥 + 密语", "私鑰 + 密碼片語", "Private Key"),
        FtpTlsNone => ("明文 FTP", "明文 FTP", "Plain FTP"),
        FtpTlsExplicit => ("显式 FTPS", "明確 FTPS", "Explicit FTPS"),
        FtpTlsImplicit => ("隐式 FTPS", "隱式 FTPS", "Implicit FTPS"),
        ProtocolDescSmb => (
            "SMB 默认端口 445。填写共享名后直连对应共享；留空时仅访问本机已挂载目录。",
            "SMB 預設連接埠 445。填寫共用名稱後直連對應共用；留空時僅存取本機已掛載目錄。",
            "SMB default port is 445. Enter a share name for direct access, or leave blank to use a locally mounted directory."
        ),
        ProtocolDescNfs => (
            "NFSv3 默认端口 2049。填写导出路径后直连对应导出；留空时仅访问本机已挂载目录。",
            "NFSv3 預設連接埠 2049。填寫匯出路徑後直連對應匯出；留空時僅存取本機已掛載目錄。",
            "NFSv3 default port is 2049. Enter an export path for direct access, or leave blank to use a locally mounted directory."
        ),
        FormEditStorageTitle => (
            "编辑远程文件服务",
            "編輯遠端檔案服務",
            "Edit Remote File Service"
        ),
        FormAddStorageTitle => (
            "添加远程文件服务",
            "新增遠端檔案服務",
            "Add Remote File Service"
        ),
        FieldStorageProtocol => ("存储协议", "儲存通訊協定", "Protocol"),
        FieldStorageName => ("文件服务名称 *", "檔案服務名稱 *", "Service Name *"),
        FieldHost => ("主机地址 *", "主機位址 *", "Host *"),
        FieldPort => ("端口", "連接埠", "Port"),
        FieldBasePath => ("基础路径", "基礎路徑", "Base Path"),
        FieldUsername => ("用户名", "使用者名稱", "Username"),
        FieldSftpAuthMode => ("SFTP 认证方式", "SFTP 驗證方式", "SFTP Auth Mode"),
        FieldPassword => ("密码", "密碼", "Password"),
        FieldHostFingerprint => (
            "主机指纹 (SHA256)",
            "主機指紋 (SHA256)",
            "Host Fingerprint (SHA256)"
        ),
        FieldSshPrivateKey => ("SSH 私钥 (PEM)", "SSH 私鑰 (PEM)", "SSH Private Key (PEM)"),
        FieldKeyPassphrase => (
            "私钥密语（可选）",
            "私鑰密碼片語（選填）",
            "Key Passphrase (Optional)"
        ),
        FieldHostSecurity => ("主机安全校验", "主機安全驗證", "Host Verification"),
        SwitchSkipSshVerify => (
            "跳过 SSH 主机指纹校验",
            "略過 SSH 主機指紋驗證",
            "Skip SSH host fingerprint verification"
        ),
        FieldFtpTlsMode => ("FTPS TLS 模式", "FTPS TLS 模式", "FTPS TLS Mode"),
        FieldCertVerify => ("证书校验", "憑證驗證", "Certificate Verification"),
        SwitchSkipTlsVerify => (
            "跳过 TLS 服务器证书校验",
            "略過 TLS 伺服器憑證驗證",
            "Skip TLS server certificate verification"
        ),
        FieldSmbShare => ("SMB 共享名", "SMB 共用名稱", "SMB Share"),
        FieldSmbDomain => (
            "域 (Domain，可选)",
            "網域 (Domain，選填)",
            "Domain (Optional)"
        ),
        FieldNfsExport => ("NFS 导出路径", "NFS 匯出路徑", "NFS Export Path"),
        FieldNfsGroups => (
            "附加组（逗号分隔，可选）",
            "附加群組（以逗號分隔，選填）",
            "Auxiliary Groups (Comma-separated, Optional)"
        ),
        BtnTestConnection => ("测试连接", "測試連線", "Test Connection"),
        BtnUpdateStorage => ("更新文件服务", "更新檔案服務", "Update Service"),
        BtnSaveStorage => ("保存文件服务", "儲存檔案服務", "Save Service"),
        StorageEmptyHint => (
            "尚未配置远端文件存储服务，备份产物默认保存于本地数据目录。",
            "尚未設定遠端檔案儲存服務，備份產物預設儲存於本機資料目錄。",
            "No remote file services configured. Backups are stored in the local data directory by default."
        ),
        MenuDeleteStorage => ("删除文件服务", "刪除檔案服務", "Delete File Service"),

        // Native Tools tab
        LoadingNativeTools => (
            "正在探测本地原生备份与恢复工具…",
            "正在探測本機原生備份與還原工具…",
            "Detecting local native backup & restore CLI tools..."
        ),
        NativeToolsTitle => (
            "本地原生 CLI 工具探测",
            "本機原生 CLI 工具探測",
            "Local Native CLI Tool Detection"
        ),
        NativeToolsDesc => (
            "自动扫描本机 PATH 中的 mysqldump、pg_dump、pg_restore、expdp/impdp 等工具版本。",
            "自動掃描本機 PATH 中的 mysqldump、pg_dump、pg_restore、expdp/impdp 等工具版本。",
            "Automatically scans your local PATH for mysqldump, pg_dump, pg_restore, expdp/impdp, and their versions."
        ),
        BtnRedetect => ("重新探测", "重新探測", "Re-detect"),
        ToolNotDetected => ("未检测到", "未偵測到", "Not detected"),
        ToolAvailable => ("可用", "可用", "Available"),
        ToolNotInstalled => ("未安装", "未安裝", "Not installed"),
    }
}

pub fn format_editing_backup_task(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("正在编辑备份任务「{name}」"),
        Locale::ZhTw => format!("正在編輯備份任務「{name}」"),
        Locale::En => format!("Editing backup task \"{name}\""),
    }
}

pub fn format_task_toggled(enabled: bool, name: &str, locale: Locale) -> String {
    if enabled {
        match locale {
            Locale::ZhCn => format!("已启用备份任务「{name}」"),
            Locale::ZhTw => format!("已啟用備份任務「{name}」"),
            Locale::En => format!("Enabled backup task \"{name}\""),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("已停用备份任务「{name}」"),
            Locale::ZhTw => format!("已停用備份任務「{name}」"),
            Locale::En => format!("Disabled backup task \"{name}\""),
        }
    }
}

pub fn format_native_backup_unsupported(db_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{db_label} 暂不支持原生 CLI 备份，请选择逻辑 SQL 备份。"),
        Locale::ZhTw => format!("{db_label} 暫不支援原生 CLI 備份，請選擇邏輯 SQL 備份。"),
        Locale::En => format!(
            "{db_label} does not support native CLI backup yet; choose Logical SQL backup instead."
        ),
    }
}

pub fn format_task_saved(updated: bool, name: &str, locale: Locale) -> String {
    if updated {
        match locale {
            Locale::ZhCn => format!("已更新备份任务「{name}」"),
            Locale::ZhTw => format!("已更新備份任務「{name}」"),
            Locale::En => format!("Updated backup task \"{name}\""),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("已创建备份任务「{name}」"),
            Locale::ZhTw => format!("已建立備份任務「{name}」"),
            Locale::En => format!("Created backup task \"{name}\""),
        }
    }
}

pub fn format_retention_pruned(
    task_name: &str,
    pruned: usize,
    retention_days: Option<u32>,
    locale: Locale,
) -> String {
    match (locale, retention_days) {
        (Locale::ZhCn, Some(days)) => format!(
            "任务「{task_name}」保留策略清理完成：共删除 {pruned} 份过期备份，保留天数 {days} 天"
        ),
        (Locale::ZhCn, None) => {
            format!("任务「{task_name}」保留策略清理完成：共删除 {pruned} 份过期备份")
        }
        (Locale::ZhTw, Some(days)) => format!(
            "任務「{task_name}」保留策略清理完成：共刪除 {pruned} 份過期備份，保留天數 {days} 天"
        ),
        (Locale::ZhTw, None) => {
            format!("任務「{task_name}」保留策略清理完成：共刪除 {pruned} 份過期備份")
        }
        (Locale::En, Some(days)) => format!(
            "Retention cleanup completed for \"{task_name}\": deleted {pruned} expired {} (retention window: {days} {})",
            en_plural(pruned, "backup", "backups"),
            en_plural(days, "day", "days")
        ),
        (Locale::En, None) => format!(
            "Retention cleanup completed for \"{task_name}\": deleted {pruned} expired {}",
            en_plural(pruned, "backup", "backups")
        ),
    }
}

pub fn format_backup_run_done(
    status: &str,
    file_path: &str,
    pruned: usize,
    locale: Locale,
) -> String {
    if pruned > 0 {
        match locale {
            Locale::ZhCn => {
                format!("备份执行完成（{status}）：{file_path}（按保留策略清理 {pruned} 份旧备份）")
            }
            Locale::ZhTw => {
                format!("備份執行完成（{status}）：{file_path}（依保留策略清理 {pruned} 份舊備份）")
            }
            Locale::En => format!(
                "Backup finished ({status}): {file_path} (pruned {pruned} old {} by retention policy)",
                en_plural(pruned, "backup", "backups")
            ),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("备份执行完成（{status}）：{file_path}"),
            Locale::ZhTw => format!("備份執行完成（{status}）：{file_path}"),
            Locale::En => format!("Backup finished ({status}): {file_path}"),
        }
    }
}

pub fn format_preflight_native_summary(
    file_format: &str,
    native_tool: Option<&str>,
    locale: Locale,
) -> String {
    let tool = native_tool.unwrap_or_else(|| BackupMsg::NativeCliFallback.get(locale));
    match locale {
        Locale::ZhCn => format!("预检完成：格式 {file_format}，需要原生工具 {tool}"),
        Locale::ZhTw => format!("預檢完成：格式 {file_format}，需要原生工具 {tool}"),
        Locale::En => {
            format!("Preflight complete: format {file_format}, requires native tool {tool}")
        }
    }
}

pub fn format_preflight_sql_summary(
    file_format: &str,
    stmt_count: usize,
    target_tables: usize,
    conflict_tables: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "预检完成：格式 {file_format} · 约 {stmt_count} 条语句 · 目标表 {target_tables} 张 · 冲突表 {conflict_tables} 张"
        ),
        Locale::ZhTw => format!(
            "預檢完成：格式 {file_format} · 約 {stmt_count} 條陳述式 · 目標資料表 {target_tables} 張 · 衝突資料表 {conflict_tables} 張"
        ),
        Locale::En => format!(
            "Preflight complete: {file_format} · ~{stmt_count} {} · {target_tables} target {} · {conflict_tables} {}",
            en_plural(stmt_count, "statement", "statements"),
            en_plural(target_tables, "table", "tables"),
            en_plural(conflict_tables, "conflict", "conflicts")
        ),
    }
}

pub fn format_prod_restore_action(source_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行数据库恢复 ({source_name})"),
        Locale::ZhTw => format!("執行資料庫還原 ({source_name})"),
        Locale::En => format!("Execute database restore ({source_name})"),
    }
}

pub fn format_prod_restore_detail(
    file_format: &str,
    conflict_label: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("恢复格式 {file_format}，冲突策略 {conflict_label}，请谨慎核对预检结果。")
        }
        Locale::ZhTw => {
            format!("還原格式 {file_format}，衝突策略 {conflict_label}，請謹慎核對預檢結果。")
        }
        Locale::En => format!(
            "Format: {file_format}, conflict policy: {conflict_label}. Review preflight results carefully."
        ),
    }
}

pub fn format_restore_job_status(
    background: bool,
    job_id: i64,
    status: &str,
    locale: Locale,
) -> String {
    if background {
        match locale {
            Locale::ZhCn => format!("已后台提交恢复任务 #{job_id}（状态：{status}）"),
            Locale::ZhTw => format!("已於背景提交還原任務 #{job_id}（狀態：{status}）"),
            Locale::En => {
                format!("Submitted background restore job #{job_id} (status: {status})")
            }
        }
    } else {
        match locale {
            Locale::ZhCn => format!("恢复任务 #{job_id} 状态：{status}"),
            Locale::ZhTw => format!("還原任務 #{job_id} 狀態：{status}"),
            Locale::En => format!("Restore job #{job_id} status: {status}"),
        }
    }
}

pub fn format_non_negative_int_error(field_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{field_label} 应为非负整数。"),
        Locale::ZhTw => format!("{field_label} 應為非負整數。"),
        Locale::En => format!("{field_label} must be a non-negative integer."),
    }
}

pub fn format_editing_storage_profile(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("正在编辑文件服务「{name}」"),
        Locale::ZhTw => format!("正在編輯檔案服務「{name}」"),
        Locale::En => format!("Editing file service \"{name}\""),
    }
}

pub fn format_storage_profile_saved(updated: bool, name: &str, locale: Locale) -> String {
    if updated {
        match locale {
            Locale::ZhCn => format!("已更新文件服务「{name}」"),
            Locale::ZhTw => format!("已更新檔案服務「{name}」"),
            Locale::En => format!("Updated file service \"{name}\""),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("已保存文件服务「{name}」"),
            Locale::ZhTw => format!("已儲存檔案服務「{name}」"),
            Locale::En => format!("Saved file service \"{name}\""),
        }
    }
}

pub fn format_draft_test_passed(detail: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("草稿连接测试通过：{detail}"),
        Locale::ZhTw => format!("草稿連線測試通過：{detail}"),
        Locale::En => format!("Draft connection test passed: {detail}"),
    }
}

pub fn format_cron_recent_triggers(runs: &[String], locale: Locale) -> String {
    let joined = runs.join(" · ");
    match locale {
        Locale::ZhCn => format!("最近触发：{joined}"),
        Locale::ZhTw => format!("最近觸發：{joined}"),
        Locale::En => format!("Next triggers: {joined}"),
    }
}

pub fn format_cron_next_triggers(runs: &[String], locale: Locale) -> String {
    let joined = runs.join("  ·  ");
    match locale {
        Locale::ZhCn => format!("后续 5 次触发：{joined}"),
        Locale::ZhTw => format!("後續 5 次觸發：{joined}"),
        Locale::En => format!("Next 5 triggers: {joined}"),
    }
}

pub fn format_tasks_list_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("备份任务列表 ({count})"),
        Locale::ZhTw => format!("備份任務清單 ({count})"),
        Locale::En => format!("Backup Tasks ({count})"),
    }
}

pub fn format_task_retention_summary(
    keep_count: i32,
    retention_days: Option<u32>,
    locale: Locale,
) -> String {
    let copies_u64 = keep_count.max(0) as u64;
    match (locale, retention_days) {
        (Locale::ZhCn, Some(days)) => format!("保留 {keep_count} 份 · 保留 {days} 天"),
        (Locale::ZhCn, None) => format!("保留 {keep_count} 份"),
        (Locale::ZhTw, Some(days)) => format!("保留 {keep_count} 份 · 保留 {days} 天"),
        (Locale::ZhTw, None) => format!("保留 {keep_count} 份"),
        (Locale::En, Some(days)) => format!(
            "Keep {keep_count} {} · Keep {days} {}",
            en_plural(copies_u64, "copy", "copies"),
            en_plural(days, "day", "days")
        ),
        (Locale::En, None) => format!(
            "Keep {keep_count} {}",
            en_plural(copies_u64, "copy", "copies")
        ),
    }
}

pub fn format_verify_result_heading(
    history_id: i64,
    valid: bool,
    message: &str,
    locale: Locale,
) -> String {
    if valid {
        match locale {
            Locale::ZhCn => format!("校验结果 #{history_id} (通过)：{message}"),
            Locale::ZhTw => format!("驗證結果 #{history_id} (通過)：{message}"),
            Locale::En => format!("Verification #{history_id} (Passed): {message}"),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("校验结果 #{history_id} (失败)：{message}"),
            Locale::ZhTw => format!("驗證結果 #{history_id} (失敗)：{message}"),
            Locale::En => format!("Verification #{history_id} (Failed): {message}"),
        }
    }
}

pub fn format_verify_result_meta(checksum: &str, size_bytes: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "SHA-256: {checksum} · 大小: {size_bytes} B（文件级完整性校验，不等同于可恢复性证明）"
        ),
        Locale::ZhTw => format!(
            "SHA-256: {checksum} · 大小: {size_bytes} B（檔案級完整性驗證，不等同於可還原性證明）"
        ),
        Locale::En => format!(
            "SHA-256: {checksum} · Size: {size_bytes} B (file-level integrity check, not proof of recoverability)"
        ),
    }
}

pub fn format_history_list_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("备份历史记录 ({count})"),
        Locale::ZhTw => format!("備份歷史記錄 ({count})"),
        Locale::En => format!("Backup History ({count})"),
    }
}

pub fn format_detected_format_pill(fmt: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("识别格式：{fmt}"),
        Locale::ZhTw => format!("識別格式：{fmt}"),
        Locale::En => format!("Detected: {fmt}"),
    }
}

pub fn format_table_list_preview(tables: &[String], limit: usize, locale: Locale) -> String {
    let sep = match locale {
        Locale::ZhCn | Locale::ZhTw => "、",
        Locale::En => ", ",
    };
    if tables.len() > limit {
        let head = tables[..limit].join(sep);
        let total = tables.len();
        match locale {
            Locale::ZhCn => format!("{head} 等共 {total} 张表"),
            Locale::ZhTw => format!("{head} 等共 {total} 張資料表"),
            Locale::En => format!(
                "{head} ({total} {} total)",
                en_plural(total, "table", "tables")
            ),
        }
    } else {
        tables.join(sep)
    }
}

pub fn format_preflight_summary_title(target_db_type: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("恢复预检摘要 · 目标 {target_db_type}"),
        Locale::ZhTw => format!("還原預檢摘要 · 目標 {target_db_type}"),
        Locale::En => format!("Restore Preflight · Target {target_db_type}"),
    }
}

pub fn format_preflight_requires_native_pill(tool: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("需原生工具: {tool}"),
        Locale::ZhTw => format!("需原生工具: {tool}"),
        Locale::En => format!("Requires native tool: {tool}"),
    }
}

pub fn format_preflight_target_tables_line(count: usize, preview: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检测到的目标表 ({count})：{preview}"),
        Locale::ZhTw => format!("偵測到的目標資料表 ({count})：{preview}"),
        Locale::En => format!(
            "Detected target {} ({count}): {preview}",
            en_plural(count, "table", "tables")
        ),
    }
}

pub fn format_preflight_conflict_tables_line(
    count: usize,
    preview: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("冲突表清单 ({count})：{preview}"),
        Locale::ZhTw => format!("衝突資料表清單 ({count})：{preview}"),
        Locale::En => format!(
            "Conflicting {} ({count}): {preview}",
            en_plural(count, "table", "tables")
        ),
    }
}

pub fn format_restore_jobs_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("恢复任务历史 ({count})"),
        Locale::ZhTw => format!("還原任務歷史 ({count})"),
        Locale::En => format!("Restore History ({count})"),
    }
}

pub fn format_storage_list_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已配置文件服务 ({count})"),
        Locale::ZhTw => format!("已設定檔案服務 ({count})"),
        Locale::En => format!("Configured File Services ({count})"),
    }
}

pub fn format_native_tools_ready_count(ready: usize, total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已就绪 {ready} / {total}"),
        Locale::ZhTw => format!("已就緒 {ready} / {total}"),
        Locale::En => format!("Ready {ready} / {total}"),
    }
}

pub fn format_native_tool_meta(
    resolved_path: Option<&str>,
    version: Option<&str>,
    locale: Locale,
) -> String {
    let path_txt = resolved_path.unwrap_or_else(|| BackupMsg::ToolNotDetected.get(locale));
    let ver_txt = version.unwrap_or("-");
    match locale {
        Locale::ZhCn => format!("路径: {path_txt} · 版本: {ver_txt}"),
        Locale::ZhTw => format!("路徑: {path_txt} · 版本: {ver_txt}"),
        Locale::En => format!("Path: {path_txt} · Version: {ver_txt}"),
    }
}

pub fn format_confirm_delete_task_desc(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确定要删除备份任务「{name}」吗？此操作不可撤销。"),
        Locale::ZhTw => format!("確定要刪除備份任務「{name}」嗎？此操作無法復原。"),
        Locale::En => format!("Delete backup task \"{name}\"? This action cannot be undone."),
    }
}

pub fn format_task_deleted(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除备份任务「{name}」"),
        Locale::ZhTw => format!("已刪除備份任務「{name}」"),
        Locale::En => format!("Deleted backup task \"{name}\""),
    }
}

pub fn format_confirm_delete_history_desc(id: i64, file_path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确定要删除备份历史记录 #{id}（{file_path}）吗？"),
        Locale::ZhTw => format!("確定要刪除備份歷史記錄 #{id}（{file_path}）嗎？"),
        Locale::En => format!("Delete backup history entry #{id} ({file_path})?"),
    }
}

pub fn format_history_deleted(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除备份历史记录 #{id}"),
        Locale::ZhTw => format!("已刪除備份歷史記錄 #{id}"),
        Locale::En => format!("Deleted backup history entry #{id}"),
    }
}

pub fn format_confirm_delete_storage_desc(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("确定要删除文件服务配置「{name}」吗？若仍有备份任务引用将拒绝删除。")
        }
        Locale::ZhTw => {
            format!("確定要刪除檔案服務設定「{name}」嗎？若仍有備份任務參照將拒絕刪除。")
        }
        Locale::En => format!(
            "Delete file service \"{name}\"? Deletion will be blocked if any backup task still references it."
        ),
    }
}

pub fn format_storage_deleted(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除文件服务「{name}」"),
        Locale::ZhTw => format!("已刪除檔案服務「{name}」"),
        Locale::En => format!("Deleted file service \"{name}\""),
    }
}

pub fn format_tz_local_label(tz: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{tz}（本机时区）"),
        Locale::ZhTw => format!("{tz}（本機時區）"),
        Locale::En => format!("{tz} (Local)"),
    }
}

pub fn format_restore_unknown_status(job_id: i64, detail: Option<&str>, locale: Locale) -> String {
    let suffix = detail
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!(" · {s}"))
        .unwrap_or_default();
    match locale {
        Locale::ZhCn => format!(
            "恢复任务 #{job_id} 提交结果不明 (UNKNOWN)：请先核实目标库状态，切勿盲目重试{suffix}"
        ),
        Locale::ZhTw => format!(
            "還原任務 #{job_id} 提交結果不明 (UNKNOWN)：請先核實目標資料庫狀態，切勿盲目重試{suffix}"
        ),
        Locale::En => format!(
            "Restore job #{job_id} ended with UNKNOWN commit status: verify target database state before taking any action; do NOT blindly retry{suffix}"
        ),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(BackupMsg::ALL, BackupMsg::get);

    let runs = vec![
        "2026-01-01 02:00".to_string(),
        "2026-01-02 02:00".to_string(),
    ];
    let short_tables = vec!["orders".to_string(), "users".to_string()];
    let long_tables: Vec<String> = (1..=25).map(|i| format!("tbl_{i}")).collect();

    for &loc in Locale::ALL {
        let samples = [
            format_editing_backup_task("daily-full", loc),
            format_task_toggled(true, "daily-full", loc),
            format_task_toggled(false, "daily-full", loc),
            format_native_backup_unsupported("SQLite", loc),
            format_task_saved(true, "daily-full", loc),
            format_task_saved(false, "daily-full", loc),
            format_retention_pruned("daily-full", 1, Some(1), loc),
            format_retention_pruned("daily-full", 3, Some(30), loc),
            format_retention_pruned("daily-full", 0, None, loc),
            format_backup_run_done("SUCCESS", "/tmp/backup.sql", 0, loc),
            format_backup_run_done("SUCCESS", "/tmp/backup.sql", 1, loc),
            format_backup_run_done("SUCCESS", "/tmp/backup.sql", 2, loc),
            format_preflight_native_summary("PG_DUMP", Some("pg_restore"), loc),
            format_preflight_native_summary("PG_DUMP", None, loc),
            format_preflight_sql_summary("SQL", 1, 1, 1, loc),
            format_preflight_sql_summary("SQL", 42, 5, 0, loc),
            format_prod_restore_action("daily.sql", loc),
            format_prod_restore_detail("SQL", "Safe Mode", loc),
            format_restore_job_status(true, 10, "QUEUED", loc),
            format_restore_job_status(false, 10, "SUCCESS", loc),
            format_non_negative_int_error("Port", loc),
            format_editing_storage_profile("nas-01", loc),
            format_storage_profile_saved(true, "nas-01", loc),
            format_storage_profile_saved(false, "nas-01", loc),
            format_draft_test_passed("ok", loc),
            format_cron_recent_triggers(&runs, loc),
            format_cron_next_triggers(&runs, loc),
            format_tasks_list_header(3, loc),
            format_task_retention_summary(1, Some(1), loc),
            format_task_retention_summary(10, Some(30), loc),
            format_task_retention_summary(10, None, loc),
            format_verify_result_heading(7, true, "OK", loc),
            format_verify_result_heading(7, false, "mismatch", loc),
            format_verify_result_meta("abc123", 4096, loc),
            format_history_list_header(4, loc),
            format_detected_format_pill("SQL", loc),
            format_table_list_preview(&short_tables, 20, loc),
            format_table_list_preview(&long_tables, 20, loc),
            format_preflight_summary_title("PostgreSQL", loc),
            format_preflight_requires_native_pill("pg_restore", loc),
            format_preflight_target_tables_line(1, "orders", loc),
            format_preflight_target_tables_line(3, "orders, users, items", loc),
            format_preflight_conflict_tables_line(1, "orders", loc),
            format_preflight_conflict_tables_line(2, "orders, users", loc),
            format_restore_jobs_header(2, loc),
            format_storage_list_header(2, loc),
            format_native_tools_ready_count(2, 5, loc),
            format_native_tool_meta(Some("/usr/bin/pg_dump"), Some("16.2"), loc),
            format_native_tool_meta(None, None, loc),
            format_confirm_delete_task_desc("daily-full", loc),
            format_task_deleted("daily-full", loc),
            format_confirm_delete_history_desc(42, "/tmp/a.sql", loc),
            format_history_deleted(42, loc),
            format_confirm_delete_storage_desc("nas-01", loc),
            format_storage_deleted("nas-01", loc),
            format_tz_local_label("Asia/Shanghai", loc),
            format_restore_unknown_status(9, Some("connection reset"), loc),
            format_restore_unknown_status(9, None, loc),
        ];

        for s in samples {
            assert!(
                !s.trim().is_empty(),
                "Empty backup formatter output for locale {loc:?}"
            );
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&s),
                    "English backup formatter output contains CJK: {s:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_backup_i18n() {
        assert_all_valid();
    }
}
