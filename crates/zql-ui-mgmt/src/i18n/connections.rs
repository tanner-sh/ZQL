//! Trilingual i18n dictionary and typed formatters for `connections_panel.rs`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message catalog for Connections CRUD, SSH Tunnel, and Driver Runtime UI.
    pub enum ConnectionsMsg {
        // Driver mode descriptions
        DriverModeDescAuto => (
            "内置原生优先，按需自动路由外置代理",
            "優先使用內建原生驅動，按需自動路由外部代理",
            "Prefer built-in native driver; route to external agent on demand"
        ),
        DriverModeDescNative => (
            "仅使用纯 Rust 内置驱动，不启动外部进程",
            "僅使用純 Rust 內建驅動，不啟動外部程序",
            "Use built-in pure Rust driver only; never spawn external processes"
        ),
        DriverModeDescExternalAgent => (
            "强制使用独立原生二进制代理插件",
            "強制使用獨立原生二進位代理外掛",
            "Force standalone native binary agent plugin"
        ),
        DriverModeDescJdbcAgent => (
            "强制经隔离 JVM 代理加载厂商 JDBC JAR",
            "強制透過隔離 JVM 代理載入廠商 JDBC JAR",
            "Force vendor JDBC JAR via isolated JVM agent"
        ),

        // Input placeholders
        SearchPlaceholder => (
            "搜索名称 / URL / 标签…",
            "搜尋名稱 / URL / 標籤…",
            "Search name / URL / tags…"
        ),
        GroupFilterPlaceholder => (
            "分组或标签筛选…",
            "分組或標籤篩選…",
            "Group or tag…"
        ),
        HostPlaceholder => (
            "主机地址，如 localhost",
            "主機位址，例如 localhost",
            "Host address, e.g. localhost"
        ),
        PortPlaceholder => ("端口", "連接埠", "Port"),
        DatabasePlaceholder => (
            "数据库名称或文件路径",
            "資料庫名稱或檔案路徑",
            "Database name or file path"
        ),
        NamePlaceholder => (
            "例如 prod-orders-pg",
            "例如 prod-orders-pg",
            "e.g. prod-orders-pg"
        ),
        UsernamePlaceholder => (
            "数据库用户名",
            "資料庫使用者名稱",
            "Database username"
        ),
        PasswordPlaceholder => (
            "密码（编辑留空不修改）",
            "密碼（編輯時留空不變更）",
            "Password (leave blank to keep)"
        ),
        GroupPlaceholder => (
            "例如 核心交易（可选）",
            "例如 核心交易（選填）",
            "e.g. Core Trading (optional)"
        ),
        TagsPlaceholder => (
            "英文逗号分隔，如 orders, core",
            "以半形逗號分隔，例如 orders, core",
            "Comma-separated, e.g. orders, core"
        ),
        DefaultSchemaPlaceholder => (
            "例如 public（可选）",
            "例如 public（選填）",
            "e.g. public (optional)"
        ),
        DescriptionPlaceholder => (
            "用途或责任团队说明（可选）",
            "用途或負責團隊說明（選填）",
            "Purpose or owner team (optional)"
        ),
        SshHostPlaceholder => (
            "跳板机主机地址",
            "跳板機主機位址",
            "Bastion / SSH host"
        ),
        SshUserPlaceholder => (
            "SSH 登录用户名",
            "SSH 登入使用者名稱",
            "SSH username"
        ),
        SshPasswordPlaceholder => ("SSH 密码", "SSH 密碼", "SSH password"),
        SshPrivateKeyPlaceholder => (
            "PEM / OpenSSH 私钥内容（编辑留空保留原值）",
            "PEM / OpenSSH 私鑰內容（編輯時留空保留原值）",
            "PEM / OpenSSH private key (leave blank to keep)"
        ),
        SshPassphrasePlaceholder => (
            "私钥口令（可选）",
            "私鑰密碼（選填）",
            "Key passphrase (optional)"
        ),
        SshFingerprintPlaceholder => (
            "SHA256:...（可选）",
            "SHA256:...（選填）",
            "SHA256:... (optional)"
        ),

        // Driver install & file picker runtime messages
        DriverCheckingComponents => (
            "正在检查组件…",
            "正在檢查元件…",
            "Checking components…"
        ),
        DriverInstallCancelled => ("已取消安装", "已取消安裝", "Installation cancelled"),
        DriverInstallInterrupted => (
            "安装任务意外中断",
            "安裝任務意外中斷",
            "Installation task interrupted unexpectedly"
        ),
        SelectJdbcDriverJarPrompt => (
            "选择 JDBC 驱动 JAR",
            "選擇 JDBC 驅動 JAR",
            "Select JDBC Driver JAR"
        ),
        SelectJreArchivePrompt => (
            "选择 JRE / JDK 压缩包（.tar.gz / .tgz / .zip）",
            "選擇 JRE / JDK 壓縮檔（.tar.gz / .tgz / .zip）",
            "Select JRE / JDK Archive (.tar.gz / .tgz / .zip)"
        ),
        SelectJreDirectoryPrompt => (
            "选择已解压的 JRE / JDK 根目录",
            "選擇已解壓縮的 JRE / JDK 根目錄",
            "Select Extracted JRE / JDK Root Directory"
        ),
        JreImportingChecking => (
            "正在准备导入 Java 运行时…",
            "正在準備匯入 Java 執行階段…",
            "Preparing Java runtime import…"
        ),
        JreImportTaskTitle => (
            "导入本地 Java 运行时 (JRE)",
            "匯入本機 Java 執行階段 (JRE)",
            "Import local Java runtime (JRE)"
        ),
        FilePickerUnavailable => (
            "无法打开文件选择器",
            "無法開啟檔案選擇器",
            "Unable to open file picker"
        ),

        // Validation
        ValidationNameRequired => (
            "连接名称不能为空。",
            "連線名稱不可為空。",
            "Connection name is required."
        ),
        ValidationUrlRequired => (
            "连接 URL 不能为空。",
            "連線 URL 不可為空。",
            "Connection URL is required."
        ),
        ErrConnectionHasActiveTasks => (
            "该连接当前有正在运行的后台任务，请先等待完成或取消后再修改连接配置。",
            "此連線目前有正在執行的背景任務，請先等待完成或取消後再修改連線設定。",
            "This connection has active background tasks; wait for them to finish or cancel them before modifying the connection."
        ),
        ErrReenterDbPasswordOnTargetChange => (
            "连接目标（类型 / URL / 用户名）已变更，请重新输入数据库密码后再测试，禁止向新主机发送原连接凭据。",
            "連線目標（類型 / URL / 使用者名稱）已變更，請重新輸入資料庫密碼後再測試，禁止向新主機傳送原連線憑證。",
            "Connection target (type, URL, or username) changed. Re-enter the database password before testing; stored credentials will not be sent to a different host."
        ),
        ErrReenterSshSecretOnTargetChange => (
            "SSH 跳板机目标（主机 / 端口 / 用户名）已变更，请重新输入 SSH 密码或私钥后再测试，禁止向新主机发送原凭据。",
            "SSH 跳板機目標（主機 / 連接埠 / 使用者名稱）已變更，請重新輸入 SSH 密碼或私鑰後再測試，禁止向新主機傳送原憑證。",
            "SSH bastion target (host, port, or username) changed. Re-enter the SSH password or private key before testing; stored credentials will not be sent to a different host."
        ),
        BtnClearSavedSecret => (
            "清除已存凭据",
            "清除已存憑證",
            "Clear saved"
        ),
        HintSecretMarkedForClear => (
            "已标记清除：保存后将删除已保存的凭据（输入新值可取消清除）",
            "已標記清除：儲存後將刪除已儲存的憑證（輸入新值可取消清除）",
            "Marked for removal: saved credential will be cleared on save (type a new value to replace)"
        ),
        HintUrlParamsPreserved => (
            "已保留原 URL 附加参数（如 TLS / SSL 选项），修改主机、端口或数据库时将自动保留",
            "已保留原 URL 附加參數（如 TLS / SSL 選項），修改主機、連接埠或資料庫時將自動保留",
            "Extra URL parameters (such as TLS/SSL options) are preserved automatically when editing host, port, or database"
        ),
        ConfirmDiscardDraftTitle => (
            "放弃未保存的连接修改？",
            "放棄未儲存的連線修改？",
            "Discard Unsaved Connection Changes?"
        ),
        ConfirmDiscardDraftDesc => (
            "当前连接表单存在未保存的编辑内容。继续切换将丢失这些修改。",
            "目前連線表單存在未儲存的編輯內容。繼續切換將遺失這些修改。",
            "The current connection form has unsaved edits. Switching now will discard them."
        ),
        ConfirmDiscardDraftBtn => (
            "放弃并切换",
            "放棄並切換",
            "Discard & Switch"
        ),

        // Connection row & context menu
        MoreActionsTooltip => ("更多操作", "更多操作", "More actions"),
        MenuSwitchAndConnect => (
            "切换并打开连接",
            "切換並開啟連線",
            "Switch & Connect"
        ),
        MenuTestConnection => ("测试连接", "測試連線", "Test Connection"),
        MenuEditConnection => ("编辑连接", "編輯連線", "Edit Connection"),
        MenuDuplicateConnection => ("复制连接", "複製連線", "Duplicate Connection"),
        MenuDeleteConnection => ("删除连接…", "刪除連線…", "Delete Connection…"),
        BadgeCurrent => ("当前", "目前", "Active"),
        RemoveFavoriteTooltip => ("取消收藏", "取消收藏", "Remove from favorites"),
        AddFavoriteTooltip => ("收藏连接", "收藏連線", "Add to favorites"),
        BtnTestShort => ("测试", "測試", "Test"),
        TooltipSwitchAndOpen => (
            "切换并打开此连接",
            "切換並開啟此連線",
            "Switch & open this connection"
        ),
        BtnActive => ("已激活", "使用中", "Active"),
        BtnConnect => ("连接", "連線", "Connect"),

        // List & master-detail filters / empty states
        EnvFilterAll => ("全部环境", "全部環境", "All Environments"),
        EnvFilterAllCompact => ("全部环境", "全部環境", "All Envs"),
        EnvDevFull => ("开发环境", "開發環境", "Development"),
        EnvTestFull => ("测试环境", "測試環境", "Testing"),
        EnvProdFull => ("生产环境", "正式環境", "Production"),
        EnvDevWithCode => ("开发环境 (DEV)", "開發環境 (DEV)", "Development (DEV)"),
        EnvTestWithCode => ("测试环境 (TEST)", "測試環境 (TEST)", "Testing (TEST)"),
        EnvProdWithCode => ("生产环境 (PROD)", "正式環境 (PROD)", "Production (PROD)"),
        BtnFavorites => ("收藏", "收藏", "Favorites"),
        TooltipRefreshList => ("刷新连接列表", "重新整理連線清單", "Refresh connections"),
        TooltipRefreshListAndPool => (
            "刷新连接列表与连接池状态",
            "重新整理連線清單與連線池狀態",
            "Refresh connections and pool status"
        ),
        EmptyListTitle => (
            "尚未配置数据库连接",
            "尚未設定資料庫連線",
            "No database connections configured"
        ),
        EmptyListHint => (
            "点击右上角「新建连接」添加第一个数据库连接。",
            "點擊右上角「新增連線」以建立第一個資料庫連線。",
            "Click \"New Connection\" in the top right to add your first database connection."
        ),
        EmptyMasterTitle => ("暂无连接", "暫無連線", "No connections"),
        EmptyMasterHint => (
            "在右侧填写并保存第一个数据库连接",
            "在右側填寫並儲存第一個資料庫連線",
            "Fill in the form on the right to save your first connection"
        ),

        // Form sections & labels
        SectionBasic => ("基本", "基本", "General"),
        FieldConnectionName => ("连接名称 *", "連線名稱 *", "Connection Name *"),
        FieldDbType => ("数据库类型", "資料庫類型", "Database Type"),
        FieldDriverMode => ("驱动模式", "驅動模式", "Driver Mode"),
        BtnManageDrivers => ("管理驱动", "管理驅動", "Manage Drivers"),
        BtnBrowse => ("浏览…", "瀏覽…", "Browse…"),
        SelectSqliteFilePrompt => (
            "选择 SQLite 数据库文件",
            "選擇 SQLite 資料庫檔案",
            "Select SQLite Database File"
        ),
        SwitchManualUrl => ("手动编辑 URL", "手動編輯 URL", "Edit URL manually"),
        HintManualUrlEnabled => (
            "已开启手动编辑：修改上方主机/端口/数据库不会覆盖当前自定义 URL",
            "已開啟手動編輯：修改上方主機/連接埠/資料庫不會覆寫目前的自訂 URL",
            "Manual edit enabled: changing host, port, or database above will not overwrite your custom URL"
        ),
        HintManualUrlAuto => (
            "修改主机、端口或数据库时自动同步生成 JDBC URL；直接编辑输入框将自动转为手动模式",
            "修改主機、連接埠或資料庫時自動同步產生 JDBC URL；直接編輯輸入框將自動切換為手動模式",
            "Auto-generated from host, port, and database; editing the URL directly switches to manual mode"
        ),
        SectionConnection => ("连接", "連線", "Connection"),
        FieldHost => ("主机 Host", "主機 Host", "Host"),
        FieldPort => ("端口 Port", "連接埠 Port", "Port"),
        FieldSqlitePath => ("数据库文件路径", "資料庫檔案路徑", "Database File Path"),
        FieldH2Target => ("H2 目标标识 / 路径", "H2 目標識別 / 路徑", "H2 Target / Path"),
        FieldDatabaseOrService => ("数据库 / 服务名", "資料庫 / 服務名稱", "Database / Service Name"),
        FieldDefaultSchema => ("默认 Schema", "預設 Schema", "Default Schema"),
        FieldJdbcUrl => (
            "连接 URL (JDBC URI) *",
            "連線 URL (JDBC URI) *",
            "Connection URL (JDBC URI) *"
        ),
        SectionAuth => ("认证", "驗證", "Authentication"),
        FieldUsername => ("用户名", "使用者名稱", "Username"),
        FieldPassword => ("密码", "密碼", "Password"),
        HintPasswordKeep => (
            "编辑已有连接时留空或保留掩码即不修改原密码",
            "編輯現有連線時留空或保留遮罩即不變更原密碼",
            "Leave blank or keep the mask unchanged to preserve the existing password"
        ),
        SectionSecurity => ("安全", "安全", "Security"),
        FieldEnvironment => ("运行环境", "執行環境", "Environment"),
        EnvSegmentDev => ("开发环境", "開發環境", "DEV"),
        EnvSegmentTest => ("测试环境", "測試環境", "TEST"),
        EnvSegmentProd => ("生产环境", "正式環境", "PROD"),
        HintProdConfirmation => (
            "生产环境执行写操作或 DDL 时需输入完整连接名二次确认",
            "正式環境執行寫入操作或 DDL 時須輸入完整連線名稱二次確認",
            "Writes and DDL in Production require typing the exact connection name to confirm"
        ),
        FieldReadonly => ("只读连接", "唯讀連線", "Read-only Connection"),
        SwitchReadonlyEnabled => ("已启用只读保护", "已啟用唯讀保護", "Read-only enabled"),
        SwitchReadonlyDisabled => ("未启用（允许写入）", "未啟用（允許寫入）", "Disabled (writable)"),
        HintReadonlyGuard => (
            "开启后由 ExecutionGuard 拦截一切写入与 DDL",
            "開啟後由 ExecutionGuard 攔截所有寫入與 DDL",
            "When enabled, ExecutionGuard blocks all writes and DDL"
        ),
        SectionOrganization => ("组织", "組織", "Organization"),
        FieldGroup => ("分组", "分組", "Group"),
        FieldTags => ("标签", "標籤", "Tags"),
        FieldDescription => ("备注描述", "備註說明", "Description"),
        FieldInitSql => (
            "初始化 SQL（新建物理连接时自动执行，可选）",
            "初始化 SQL（建立實體連線時自動執行，選填）",
            "Init SQL (runs automatically on new physical connection, optional)"
        ),

        // SSH Tunnel section
        SshAuthPassword => ("密码认证", "密碼驗證", "Password"),
        SshAuthPrivateKey => ("私钥认证", "私鑰驗證", "Private Key"),
        SectionSshTunnel => ("SSH 隧道", "SSH 通道", "SSH Tunnel"),
        PillSshActive => ("安全通道已启用", "安全通道已啟用", "Tunnel Enabled"),
        SwitchEnableSsh => ("启用 SSH 跳板隧道", "啟用 SSH 跳板通道", "Enable SSH tunnel"),
        HintSshEnable => (
            "开启右上角「启用 SSH 跳板隧道」后，连接将通过 SSH 端口转发建立。",
            "開啟右上角「啟用 SSH 跳板通道」後，連線將透過 SSH 連接埠轉發建立。",
            "Turn on \"Enable SSH tunnel\" above to connect through SSH port forwarding."
        ),
        FieldSshHost => ("SSH 主机", "SSH 主機", "SSH Host"),
        FieldSshPort => ("SSH 端口", "SSH 連接埠", "SSH Port"),
        FieldSshUsername => ("SSH 用户名", "SSH 使用者名稱", "SSH Username"),
        FieldSshAuthMode => ("SSH 认证方式", "SSH 驗證方式", "SSH Auth Method"),
        FieldSshPassword => ("SSH 密码", "SSH 密碼", "SSH Password"),
        FieldSshFingerprint => (
            "预期服务器指纹 (SHA256)",
            "預期伺服器指紋 (SHA256)",
            "Expected Host Fingerprint (SHA256)"
        ),
        FieldSshPrivateKey => (
            "PEM / OpenSSH 私钥内容",
            "PEM / OpenSSH 私鑰內容",
            "PEM / OpenSSH Private Key"
        ),
        FieldSshPassphrase => (
            "私钥口令 (Passphrase)",
            "私鑰密碼 (Passphrase)",
            "Key Passphrase"
        ),
        SwitchSshSkipHostKey => (
            "跳过 SSH 主机指纹校验（仅限受信任内网环境）",
            "略過 SSH 主機指紋驗證（僅限受信任內網環境）",
            "Skip SSH host key verification (trusted internal networks only)"
        ),
        WarningSshSkipHostKey => (
            "⚠ 已关闭 SSH 主机指纹核验：存在中间人攻击风险，生产跳板机建议填写 SHA256 指纹。",
            "⚠ 已關閉 SSH 主機指紋驗證：存在中間人攻擊風險，正式環境跳板機建議填寫 SHA256 指紋。",
            "⚠ SSH host key verification is disabled (MITM risk). Provide a SHA256 fingerprint for production bastions."
        ),

        // Form header & action bar
        FormTitleEditDatabase => ("编辑数据库连接", "編輯資料庫連線", "Edit Database Connection"),
        FormTitleNewDatabase => ("新建数据库连接", "新增資料庫連線", "New Database Connection"),
        BtnOpenInWorkbench => ("切入工作台", "切換至工作台", "Open in Workbench"),
        BtnCancel => ("取消", "取消", "Cancel"),
        BtnRevertChanges => ("还原修改", "還原變更", "Revert"),
        BtnReset => ("重置", "重設", "Reset"),
        BtnTestConnection => ("测试连接", "測試連線", "Test Connection"),
        BtnSaveConnection => ("保存连接", "儲存連線", "Save Connection"),

        // Drivers panel
        DriversLoading => (
            "正在检测本地驱动运行时…",
            "正在偵測本機驅動執行階段…",
            "Detecting local driver runtime…"
        ),
        JavaAutoDownloadHint => (
            "联网时按需自动下载 Java 17，或在断网内网导入本地 JRE 压缩包 / 已解压目录",
            "連線時按需自動下載 Java 17，或在離線內網匯入本機 JRE 壓縮檔 / 已解壓縮目錄",
            "Downloads Java 17 on demand when online, or import a local JRE archive / folder offline"
        ),
        PillJreNotInstalled => ("未安装", "未安裝", "Not Installed"),
        HintJavaEnvOverride => (
            "当前由环境变量 ZQL_JAVA_BIN 覆盖；导入的私有 JRE 将保存在 ZQL 托管目录中",
            "目前由環境變數 ZQL_JAVA_BIN 覆寫；匯入的私有 JRE 將儲存在 ZQL 託管目錄中",
            "Overridden by ZQL_JAVA_BIN; imported private JREs are saved under ZQL's managed directory"
        ),
        BtnImportJreArchive => ("导入 JRE 压缩包", "匯入 JRE 壓縮檔", "Import JRE Archive"),
        BtnImportJreDirectory => ("导入 JRE 目录", "匯入 JRE 目錄", "Import JRE Folder"),
        DirManagedJre => ("私有 JRE 目录", "私有 JRE 目錄", "Managed JRE Directory"),
        SqlServerOptionalJdbc => (
            "SQL Server（可选 JDBC）",
            "SQL Server（選用 JDBC）",
            "SQL Server (Optional JDBC)"
        ),
        PillDriverReady => ("已就绪", "已就緒", "Ready"),
        PillAgentUnavailable => ("代理不可用", "代理無法使用", "Agent Unavailable"),
        BtnRetryInstall => ("重试安装", "重試安裝", "Retry Install"),
        BtnInstallJavaRuntime => (
            "安装 Java 运行时",
            "安裝 Java 執行階段",
            "Install Java Runtime"
        ),
        BtnCompleteComponents => ("补全组件", "補全元件", "Complete Components"),
        BtnDownloadInstall => ("下载并安装", "下載並安裝", "Download & Install"),
        SectionRuntimeAndDirs => (
            "运行环境与组件目录",
            "執行環境與元件目錄",
            "Runtime & Component Directories"
        ),
        RowJavaRuntime => ("Java 运行时", "Java 執行階段", "Java Runtime"),
        RowIsolatedJdbcAgent => (
            "隔离 JDBC 代理 (zql-jdbc-agent)",
            "隔離 JDBC 代理 (zql-jdbc-agent)",
            "Isolated JDBC Agent (zql-jdbc-agent)"
        ),
        PillBundledWithApp => ("随应用内置", "隨應用程式內建", "Bundled"),
        DirJdbcDrivers => ("JDBC 驱动目录", "JDBC 驅動目錄", "JDBC Drivers Directory"),
        DirExternalAgents => (
            "独立原生 Agent 目录",
            "獨立原生 Agent 目錄",
            "Standalone Native Agents Directory"
        ),
        BtnCopyPath => ("复制路径", "複製路徑", "Copy Path"),
        SectionNativeDrivers => (
            "纯 Rust 内置驱动",
            "純 Rust 內建驅動",
            "Built-in Pure Rust Drivers"
        ),
        SectionNativeDriversSubtitle => (
            "零外部依赖开箱即用，默认优先路由至内置原生驱动。",
            "零外部相依開箱即用，預設優先路由至內建原生驅動。",
            "Zero external dependencies out of the box; routed to built-in native drivers by default."
        ),
        SectionExternalJdbcDrivers => (
            "按需外置 JDBC 驱动",
            "按需外部 JDBC 驅動",
            "On-demand External JDBC Drivers"
        ),
        SectionExternalJdbcDriversSubtitle => (
            "联网时按需自动下载组件；断网内网可在上方导入本地 JAR，并在下方「Java 运行时」导入本地 JRE 压缩包或已解压目录。",
            "連線時按需自動下載元件；離線內網可在上方匯入本機 JAR，並在下方「Java 執行階段」匯入本機 JRE 壓縮檔或已解壓縮目錄。",
            "Components download automatically when online; for offline intranets, import local JARs above and a JRE archive or folder under Java Runtime below."
        ),
        ErrMissingBundledJdbcAgent => (
            "缺少内置 JDBC 代理，请重新安装 ZQL。",
            "缺少內建 JDBC 代理，請重新安裝 ZQL。",
            "Missing bundled JDBC agent. Please reinstall ZQL."
        ),
        ErrUnrecognizedDriverJar => (
            "无法识别该 JDBC 驱动 JAR 所属的数据库类型，请确认文件名符合官方驱动规范。",
            "無法辨識該 JDBC 驅動 JAR 所屬的資料庫類型，請確認檔名符合官方驅動規範。",
            "Unable to recognize the database type for this JDBC driver JAR. Verify the file name matches an official driver artifact."
        ),

        // Feedback banner & top toolbars
        PillDriverDiagnostic => (
            "501 / 驱动诊断",
            "501 / 驅動診斷",
            "501 / Driver Diagnostic"
        ),
        BtnGoToDrivers => ("前往驱动管理", "前往驅動管理", "Open Drivers"),
        TooltipCopyError => ("复制错误详情", "複製錯誤詳情", "Copy error details"),
        BtnDrivers => ("驱动管理", "驅動管理", "Drivers"),
        BtnConfigArchive => ("配置归档", "設定封存", "Config Archive"),
        TooltipOpenConfigArchive => (
            "前往「系统设置 → 配置与归档」导出或导入加密配置",
            "前往「系統設定 → 設定與封存」匯出或匯入加密設定",
            "Open \"Settings -> Config & Archive\" to export or import encrypted config"
        ),
        BtnNewConnection => ("新建连接", "新增連線", "New Connection"),
        BtnBackToConnectionsList => ("返回连接列表", "返回連線清單", "Back to Connections"),
        TitleEditConnection => ("编辑连接", "編輯連線", "Edit Connection"),
        BtnBackToEditor => ("返回连接编辑", "返回連線編輯", "Back to Editor"),
        BtnBackToConnections => ("返回连接管理", "返回連線管理", "Back to Connections"),
        TitleDriverRuntime => (
            "驱动运行时管理",
            "驅動執行階段管理",
            "Driver Runtime"
        ),
        BtnImportLocalJar => ("导入本地 JAR", "匯入本機 JAR", "Import Local JAR"),
        BtnRefreshDetection => ("刷新检测", "重新偵測", "Refresh"),
    }
}

/// Detect whether a failed connection test message represents an HTTP `501` capability boundary,
/// structured driver/runtime error code, or missing on-demand external JDBC driver across
/// `zh-CN` / `zh-TW` / `en`.
pub fn is_driver_or_501_diagnostic_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    const STRUCTURED_AND_ASCII_PATTERNS: &[&str] = &[
        "501",
        "not_implemented",
        "not implemented",
        "driver_missing",
        "missing_driver",
        "missing_runtime",
        "missing_agent",
        "jdbc_agent",
        "jdbc-agent",
        "external_agent",
        "external-agent",
        "jdbc",
        "jar",
        "java",
        "agent",
        "driver",
        "not installed",
        "not ready",
        "external",
    ];
    if STRUCTURED_AND_ASCII_PATTERNS
        .iter()
        .any(|pat| lower.contains(pat))
    {
        return true;
    }
    const CJK_PATTERNS: &[&str] = &[
        "驱动",
        "未安装",
        "未就绪",
        "外置",
        "驅動",
        "未安裝",
        "未就緒",
        "外部",
    ];
    CJK_PATTERNS.iter().any(|pat| message.contains(pat))
}

pub fn format_install_jdbc_driver_task(db_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("安装 {db_label} JDBC 驱动"),
        Locale::ZhTw => format!("安裝 {db_label} JDBC 驅動"),
        Locale::En => format!("Install {db_label} JDBC driver"),
    }
}

pub fn format_imported_jdbc_driver(db_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已导入 {db_label} JDBC 驱动"),
        Locale::ZhTw => format!("已匯入 {db_label} JDBC 驅動"),
        Locale::En => format!("Imported {db_label} JDBC driver"),
    }
}

pub fn format_imported_jre_runtime(version: Option<&str>, locale: Locale) -> String {
    match version.map(str::trim).filter(|s| !s.is_empty()) {
        Some(ver) => match locale {
            Locale::ZhCn => format!("已导入 Java 运行时：{ver}"),
            Locale::ZhTw => format!("已匯入 Java 執行階段：{ver}"),
            Locale::En => format!("Imported Java runtime: {ver}"),
        },
        None => match locale {
            Locale::ZhCn => "已导入 ZQL 私有 Java 运行时".to_string(),
            Locale::ZhTw => "已匯入 ZQL 私有 Java 執行階段".to_string(),
            Locale::En => "Imported ZQL private Java runtime".to_string(),
        },
    }
}

pub fn format_cloned_connection_name(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{name} (副本)"),
        Locale::ZhTw => format!("{name} (複本)"),
        Locale::En => format!("{name} (Copy)"),
    }
}

pub fn format_connection_saved(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已保存连接「{name}」"),
        Locale::ZhTw => format!("已儲存連線「{name}」"),
        Locale::En => format!("Saved connection \"{name}\""),
    }
}

pub fn format_delete_connection_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除连接 — {name}"),
        Locale::ZhTw => format!("刪除連線 — {name}"),
        Locale::En => format!("Delete Connection — {name}"),
    }
}

pub fn format_delete_connection_description(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("删除连接「{name}」将同时关闭其连接池。请输入连接名称确认：")
        }
        Locale::ZhTw => {
            format!("刪除連線「{name}」將同時關閉其連線池。請輸入連線名稱確認：")
        }
        Locale::En => format!(
            "Deleting connection \"{name}\" will also close its connection pool. Type the connection name to confirm:"
        ),
    }
}

pub fn format_connection_deleted(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除连接「{name}」"),
        Locale::ZhTw => format!("已刪除連線「{name}」"),
        Locale::En => format!("Deleted connection \"{name}\""),
    }
}

pub fn format_edit_connection_header(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("编辑连接 · {name}"),
        Locale::ZhTw => format!("編輯連線 · {name}"),
        Locale::En => format!("Edit Connection · {name}"),
    }
}

pub fn format_driver_jar_list(jars: &[String], locale: Locale) -> String {
    match locale {
        Locale::ZhCn | Locale::ZhTw => jars.join("、"),
        Locale::En => jars.join(", "),
    }
}

pub fn format_driver_missing_companions(
    jars: &[String],
    missing: &[&str],
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "{}（缺少字符集扩展 {}）",
            jars.join("、"),
            missing.join("、")
        ),
        Locale::ZhTw => format!(
            "{}（缺少字元集擴充 {}）",
            jars.join("、"),
            missing.join("、")
        ),
        Locale::En => format!(
            "{} (missing charset extension: {})",
            jars.join(", "),
            missing.join(", ")
        ),
    }
}

pub fn format_driver_missing_primary(jars: &[String], artifact_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{}（缺少主驱动 {}）", jars.join("、"), artifact_id),
        Locale::ZhTw => format!("{}（缺少主驅動 {}）", jars.join("、"), artifact_id),
        Locale::En => format!(
            "{} (missing primary driver: {})",
            jars.join(", "),
            artifact_id
        ),
    }
}

pub fn format_native_builtin_pill(db_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{db_label} 纯 Rust 内置"),
        Locale::ZhTw => format!("{db_label} 純 Rust 內建"),
        Locale::En => format!("{db_label} · Built-in Rust"),
    }
}

pub fn format_component_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个组件"),
        Locale::ZhTw => format!("{count} 個元件"),
        Locale::En => format!("{count} {}", en_plural(count, "component", "components")),
    }
}

pub fn format_copied_dir_path(dir_title: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已复制{dir_title}路径"),
        Locale::ZhTw => format!("已複製{dir_title}路徑"),
        Locale::En => format!("Copied {dir_title} path"),
    }
}

pub fn format_connection_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {count} 个连接"),
        Locale::ZhTw => format!("共 {count} 個連線"),
        Locale::En => format!("{count} {}", en_plural(count, "connection", "connections")),
    }
}

pub fn format_connection_subtitle(jdbc_url: &str, username: &str, locale: Locale) -> String {
    if username.trim().is_empty() {
        jdbc_url.to_string()
    } else {
        match locale {
            Locale::ZhCn => format!("{jdbc_url}  ·  用户: {username}"),
            Locale::ZhTw => format!("{jdbc_url}  ·  使用者: {username}"),
            Locale::En => format!("{jdbc_url}  ·  User: {username}"),
        }
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(ConnectionsMsg::ALL, ConnectionsMsg::get);

    let jars = vec!["ojdbc11.jar".to_string(), "orai18n.jar".to_string()];
    let missing = ["orai18n"];

    for &loc in Locale::ALL {
        let samples = vec![
            format_install_jdbc_driver_task("Oracle", loc),
            format_imported_jdbc_driver("Oracle", loc),
            format_imported_jre_runtime(Some(r#"openjdk version "17.0.15""#), loc),
            format_imported_jre_runtime(None, loc),
            format_cloned_connection_name("prod-pg", loc),
            format_connection_saved("prod-pg", loc),
            format_delete_connection_title("prod-pg", loc),
            format_delete_connection_description("prod-pg", loc),
            format_connection_deleted("prod-pg", loc),
            format_edit_connection_header("prod-pg", loc),
            format_driver_jar_list(&jars, loc),
            format_driver_missing_companions(&jars[..1], &missing, loc),
            format_driver_missing_primary(&jars[1..], "ojdbc11", loc),
            format_native_builtin_pill("PostgreSQL", loc),
            format_component_count(0, loc),
            format_component_count(1, loc),
            format_component_count(3, loc),
            format_copied_dir_path(ConnectionsMsg::DirJdbcDrivers.get(loc), loc),
            format_copied_dir_path(ConnectionsMsg::DirExternalAgents.get(loc), loc),
            format_connection_count(0, loc),
            format_connection_count(1, loc),
            format_connection_count(5, loc),
            format_connection_subtitle("jdbc:sqlite:/tmp/demo.db", "", loc),
            format_connection_subtitle("jdbc:postgresql://localhost:5432/app", "postgres", loc),
        ];

        for s in samples {
            assert!(
                !s.trim().is_empty(),
                "empty connections formatter output for {loc:?}"
            );
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&s),
                    "English connections formatter output contains CJK: {s:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_connections_i18n() {
        assert_all_valid();
    }
}
