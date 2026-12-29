//! Trilingual i18n dictionary and typed formatters for System Settings (`settings_panels.rs`),
//! Config Archive (`config_archive_panel.rs`), Management Drawer / Workspace Tool shell
//! (`drawer.rs`), shared styles (`style.rs`), and runtime helpers (`runtime.rs`).

use zql_core::i18n::{LanguagePreference, Locale, en_plural};
use zql_store::ConfigArchiveImportSummary;

zql_core::define_messages! {
    pub enum SettingsMsg {
        // Shared / runtime / style
        RuntimeProdCancelled => (
            "已取消生产环境操作。",
            "已取消正式環境操作。",
            "Production operation cancelled."
        ),
        RuntimeBackgroundTaskFailed => (
            "后台任务执行异常终止，请查看日志并重试。",
            "背景任務執行異常終止，請查看日誌並重試。",
            "Background task terminated unexpectedly; check logs and retry."
        ),
        RuntimePasswordMinLen => (
            "新密码长度至少需要 12 位字符。",
            "新密碼長度至少需要 12 個字元。",
            "New password must be at least 12 characters."
        ),
        ArchiveOverwriteConfirmTitle => (
            "确认覆盖导入配置归档",
            "確認覆寫匯入設定封存",
            "Confirm Overwrite Archive Import"
        ),
        ArchiveOverwriteConfirmDesc => (
            "当前冲突策略为「覆盖已有」，同名数据库连接与授权配置将被归档内容直接覆盖。确认继续？",
            "目前衝突策略為「覆寫現有」，同名資料庫連線與授權設定將被封存內容直接覆寫。確認繼續？",
            "Conflict strategy is set to Overwrite. Existing connections and grants with matching names will be overwritten. Continue?"
        ),
        ArchiveOverwriteConfirmBtn => (
            "确认覆盖导入",
            "確認覆寫匯入",
            "Overwrite & Import"
        ),
        TaskKindBackupSnapshot => ("备份快照", "備份快照", "Backup & Snapshot"),
        TaskKindRestoreMigrate => ("恢复迁移", "還原遷移", "Restore & Migrate"),
        TaskKindDriver => ("驱动组件", "驅動元件", "Driver"),
        TaskKindDataTransfer => ("数据传输", "資料傳輸", "Data Transfer"),
        TaskKindBackground => ("后台任务", "背景任務", "Background Task"),

        // Drawer / Management sections
        NavGroupIntegrations => ("外部集成", "外部整合", "Integrations"),
        SecConnections => ("连接管理", "連線管理", "Connections"),
        SecBackups => ("备份与恢复", "備份與還原", "Backup & Restore"),
        SecSessions => ("活动会话与锁链", "活動工作階段與鎖鏈", "Sessions & Locks"),
        SecServerInfo => ("服务器信息", "伺服器資訊", "Server Info"),
        SecPool => ("连接池监控", "連線池監控", "Connection Pool"),
        SecSchemaDiff => ("结构对比", "結構比對", "Schema Diff"),
        SecSchemaSnapshots => ("结构快照与漂移", "結構快照與漂移", "Snapshots & Drift"),
        SecDataDiff => ("数据对比", "資料比對", "Data Diff"),
        SecSchemaExport => ("Schema 批量导出", "Schema 批次匯出", "Schema Export"),
        SecScheduledExports => ("定时查询导出", "排程查詢匯出", "Scheduled Exports"),
        SecDataTransfer => ("跨连接传输", "跨連線傳輸", "Data Transfer"),
        SecDatabaseMigration => ("异构数据库迁移", "異質資料庫遷移", "DB Migration"),
        SecDataSearch => ("全库数据检索", "全庫資料搜尋", "Data Search"),
        SecMcp => ("MCP Server", "MCP Server", "MCP Server"),
        SecAudit => ("审计日志", "稽核日誌", "Audit Log"),
        SecUsers => ("用户管理", "使用者管理", "Users"),
        SecAccess => ("访问策略与 PAT", "存取原則與 PAT", "Access & PAT"),

        SecConnectionsSub => (
            "管理数据库连接配置、SSH 隧道、分级驱动运行时与加密归档",
            "管理資料庫連線設定、SSH 通道、分級驅動執行階段與加密封存",
            "Manage database connections, SSH tunnels, tiered drivers, and encrypted archives"
        ),
        SecBackupsSub => (
            "配置定时备份策略、SHA-256 完整性校验、恢复预检与远程文件存储",
            "設定排程備份原則、SHA-256 完整性驗證、還原預檢與遠端檔案儲存",
            "Configure scheduled backups, SHA-256 verification, restore preflight, and remote storage"
        ),
        SecSessionsSub => (
            "查看实时活动会话、死锁环与锁等待阻塞链",
            "檢視即時活動工作階段、死鎖環與鎖等待阻塞鏈",
            "Inspect live active sessions, deadlock cycles, and lock blocking chains"
        ),
        SecServerInfoSub => (
            "探测目标数据库方言版本与可编程对象能力矩阵",
            "探測目標資料庫方言版本與可程式化物件能力矩陣",
            "Inspect target database version, driver runtime, and capability matrix"
        ),
        SecPoolSub => (
            "监控活跃连接池状态并调整全局单池上限",
            "監控活躍連線池狀態並調整全域單池上限",
            "Monitor active connection pools and adjust global per-pool limits"
        ),
        SecSchemaDiffSub => (
            "对比两个连接或 Schema 的表结构差异并生成迁移 DDL",
            "比對兩個連線或 Schema 的資料表結構差異並產生遷移 DDL",
            "Compare table structures across connections or schemas and generate migration DDL"
        ),
        SecSchemaSnapshotsSub => (
            "捕获去重结构快照、定时基线并诊断结构漂移",
            "擷取去重結構快照、排程基準並診斷結構漂移",
            "Capture deduplicated schema snapshots, scheduled baselines, and detect drift"
        ),
        SecDataDiffSub => (
            "基于主键哈希对比两张表的行级差异并生成同步脚本",
            "依據主鍵雜湊比對兩張資料表的列級差異並產生同步腳本",
            "Compare row-level differences by primary key hash and generate sync scripts"
        ),
        SecSchemaExportSub => (
            "按拓扑依赖顺序批量导出 Schema 对象 DDL",
            "依拓撲相依順序批次匯出 Schema 物件 DDL",
            "Batch-export Schema object DDL in topological dependency order"
        ),
        SecScheduledExportsSub => (
            "配置 Cron 定时查询导出任务与历史产物下载",
            "設定 Cron 排程查詢匯出任務與歷史產物下載",
            "Configure Cron scheduled query exports and download historical artifacts"
        ),
        SecDataTransferSub => (
            "跨连接流式表数据或查询结果传输与后台执行",
            "跨連線串流資料表資料或查詢結果傳輸與背景執行",
            "Stream table data or query results across connections in the background"
        ),
        SecDatabaseMigrationSub => (
            "11 种方言异构迁移评估、在线直迁与 .zqlpkg 迁移包",
            "11 種方言異質遷移評估、線上直遷與 .zqlpkg 遷移套件",
            "11-dialect migration assessment, live transfer, and .zqlpkg packages"
        ),
        SecDataSearchSub => (
            "在指定连接与 Schema 下检索匹配数据并一键钻取查询",
            "在指定連線與 Schema 下搜尋符合資料並一鍵鑽取查詢",
            "Search matching values across schemas and drill into rows with one click"
        ),
        SecMcpSub => (
            "配置嵌入式 Streamable HTTP MCP 服务、Agent 密钥与连接授权",
            "設定內嵌 Streamable HTTP MCP 服務、Agent 金鑰與連線授權",
            "Configure embedded Streamable HTTP MCP server, agent keys, and connection grants"
        ),
        SecAuditSub => (
            "检索不可篡改审计日志、校验 SHA-256 哈希链与导出 CSV",
            "搜尋不可竄改稽核日誌、驗證 SHA-256 雜湊鏈與匯出 CSV",
            "Search immutable audit logs, verify SHA-256 hash chains, and export CSV"
        ),
        SecUsersSub => (
            "管理本地系统用户与角色权限",
            "管理本機系統使用者與角色權限",
            "Manage local system users and role permissions"
        ),
        SecAccessSub => (
            "管理用户组、连接级细粒度访问策略与个人访问令牌",
            "管理使用者群組、連線級細粒度存取原則與個人存取權杖",
            "Manage user groups, fine-grained connection access policies, and personal access tokens"
        ),
        DrawerNeedsConnSubtitle => (
            "请先在「连接管理」中创建或切换到一个数据库连接。",
            "請先在「連線管理」中建立或切換到一個資料庫連線。",
            "Create or select a database connection in Connections first."
        ),
        DrawerOpenConnections => ("打开连接管理", "開啟連線管理", "Open Connections"),

        // General settings
        GeneralLanguageGroup => ("语言", "語言", "Language"),
        GeneralLanguageLabel => ("界面语言", "介面語言", "Interface Language"),
        GeneralQueryGroup => ("查询", "查詢", "Query"),
        GeneralPageSizeLabel => ("默认每页行数", "預設每頁筆數", "Default Rows per Page"),
        GeneralPageSizeSubtitle => (
            "用于新建的 SQL 标签页，可在结果底栏单独调整",
            "用於新建的 SQL 分頁，可在結果底欄個別調整",
            "For new SQL tabs; adjustable per result in the footer"
        ),
        GeneralSqlFormatGroup => ("SQL 风格", "SQL 風格", "SQL Style"),
        GeneralSqlFormatStyleLabel => ("排版风格", "排版風格", "Layout Style"),
        GeneralSqlFormatStyleStandard => (
            "层级缩进 (DataGrip)",
            "層級縮排 (DataGrip)",
            "Hierarchical (DataGrip)"
        ),
        GeneralSqlFormatStyleRiver => (
            "关键字右对齐 (PL/SQL)",
            "關鍵字右對齊 (PL/SQL)",
            "Right-Aligned (PL/SQL)"
        ),
        GeneralSqlFormatStyleCompact => ("紧凑模式", "精簡模式", "Compact"),
        GeneralSqlFormatIndentLabel => ("缩进方式", "縮排方式", "Indentation"),
        GeneralSqlFormatIndent4 => ("4 个空格", "4 個空格", "4 Spaces"),
        GeneralSqlFormatIndent2 => ("2 个空格", "2 個空格", "2 Spaces"),
        GeneralSqlFormatIndentTab => ("Tab 制表符", "Tab 定位字元", "Tab"),
        GeneralSqlFormatCaseLabel => ("关键字大小写", "關鍵字大小寫", "Keyword Case"),
        GeneralSqlFormatCaseUpper => ("全大写 (SELECT)", "全大寫 (SELECT)", "Uppercase (SELECT)"),
        GeneralSqlFormatCaseLower => ("全小写 (select)", "全小寫 (select)", "Lowercase (select)"),
        GeneralSqlFormatCasePreserve => ("保持原样", "保持原樣", "Preserve Original"),
        GeneralSqlFormatCommaLabel => ("逗号位置", "逗號位置", "Comma Placement"),
        GeneralSqlFormatCommaTrailing => ("行尾逗号 (a,)", "行尾逗號 (a,)", "Trailing (a,)"),
        GeneralSqlFormatCommaLeading => ("行首逗号 (, a)", "行首逗號 (, a)", "Leading (, a)"),
        GeneralSqlFormatIndentJoinsLabel => ("缩进 JOIN 子句", "縮排 JOIN 子句", "Indent JOIN Clauses"),
        GeneralSqlFormatBreakColsLabel => ("多列字段自动换行", "多欄位自動換行", "Wrap Multi-Column Lists"),
        GeneralSqlFormatPreviewLabel => ("预览", "預覽", "Preview"),
        GeneralFilesGroup => ("文件与目录", "檔案與目錄", "Files & Folders"),
        GeneralExportDirLabel => ("默认导出目录", "預設匯出目錄", "Default Export Folder"),
        GeneralPickDirBtn => ("更改…", "變更…", "Change…"),
        GeneralPickDirPrompt => ("选择默认导出目录", "選擇預設匯出目錄", "Choose Default Export Folder"),
        GeneralResetDefault => ("恢复默认", "恢復預設", "Reset Default"),
        GeneralDataDirLabel => ("数据目录", "資料目錄", "Data Folder"),
        GeneralDataDirSubtitle => (
            "元数据库与配置文件",
            "中繼資料庫與設定檔",
            "Metadata database and configuration files"
        ),
        GeneralLogsDirLabel => ("日志目录", "日誌目錄", "Logs Folder"),
        GeneralOpenDirBtn => ("打开", "開啟", "Open"),
        GeneralCopyPathBtn => ("复制路径", "複製路徑", "Copy Path"),
        GeneralCliGroup => ("命令行", "命令列", "Command Line"),
        GeneralCliLabel => ("zql 命令行工具", "zql 命令列工具", "zql Command-Line Tool"),
        GeneralCliSubtitle => (
            "安装后可在终端直接使用 zql 命令",
            "安裝後可在終端機直接使用 zql 命令",
            "Run zql directly from your terminal after installing"
        ),
        GeneralInstallCliBtn => ("安装", "安裝", "Install"),
        GeneralInstallCliTooltip => (
            "将 zql 符号链接到 ~/.local/bin/zql",
            "將 zql 符號連結至 ~/.local/bin/zql",
            "Symlinks zql to ~/.local/bin/zql"
        ),

        // Appearance settings
        AppearanceThemeTitle => ("外观主题", "外觀主題", "Appearance Theme"),
        AppearanceLightTitle => ("浅色极简", "淺色極簡", "Light Minimal"),
        AppearanceLightSubtitle => (
            "中性灰底座 · 清透白浮层",
            "中性灰底座 · 清透白浮層",
            "Neutral gray base · Crisp white surfaces"
        ),
        AppearanceDarkTitle => ("深色精密", "深色精密", "Dark Precision"),
        AppearanceDarkSubtitle => (
            "中性深灰浮层 · 低眩光对比",
            "中性深灰浮層 · 低眩光對比",
            "Neutral dark surfaces · Low-glare contrast"
        ),
        AppearanceFollowSystemTitle => ("跟随系统", "跟隨系統", "Follow System"),
        AppearanceFollowSystemSubtitle => (
            "随操作系统的浅色 / 深色外观自动切换；选择上方卡片即关闭",
            "隨作業系統的淺色 / 深色外觀自動切換；選擇上方卡片即關閉",
            "Switch with the OS light / dark appearance; picking a card above turns this off"
        ),
        AppearanceSidebarGroup => ("侧栏布局", "側邊欄版面", "Sidebar Layout"),
        AppearanceSidebarDefaultOpen => (
            "默认展开左侧资源栏",
            "預設展開左側資源欄",
            "Expand Resource Explorer by Default"
        ),
        AppearanceSidebarDefaultOpenSub => (
            "返回工作区标签页时保持左侧对象浏览器展开",
            "返回工作區分頁時保持左側物件瀏覽器展開",
            "Keep the left object browser open when returning to workspace tabs"
        ),
        AppearanceSidebarWidth => ("资源栏宽度", "資源欄寬度", "Explorer Width"),
        AppearanceSidebarWidthSub => (
            "可在侧栏右边缘拖拽调整，或在此一键恢复默认",
            "可在側邊欄右邊緣拖曳調整，或在此一鍵恢復預設",
            "Drag the right edge of the sidebar to resize, or reset to default here"
        ),
        AppearanceResetSidebarWidth => ("重置为 252px", "重設為 252px", "Reset to 252px"),
        AppearanceFontGroup => ("字体", "字體", "Typography"),
        AppearanceFontFamilyLabel => ("字体", "字體", "Font Family"),
        AppearanceFontFamilySub => (
            "应用于 SQL 编辑器、DDL 预览与命令控制台",
            "套用於 SQL 編輯器、DDL 預覽與命令主控台",
            "Applied to SQL editors, DDL previews, and command consoles"
        ),
        AppearanceSystemMono => ("系统默认等宽", "系統預設等寬", "System Monospace"),
        AppearanceFontSearchPlaceholder => (
            "筛选等宽字体…",
            "篩選等寬字體…",
            "Filter monospace fonts…"
        ),
        AppearanceFontSizeLabel => ("字号", "字體大小", "Font Size"),
        AppearanceLivePreview => ("实时预览", "即時預覽", "Live Preview"),

        // Shortcuts settings
        ShortcutsSearchPlaceholder => (
            "搜索快捷键名称或组合键...",
            "搜尋快捷鍵名稱或組合鍵...",
            "Search shortcut names or keybindings..."
        ),
        ShortcutsResetAll => ("全部恢复默认", "全部恢復預設", "Reset All Defaults"),
        ShortcutsResetAllDone => (
            "已恢复全部默认快捷键",
            "已恢復全部預設快捷鍵",
            "All default shortcuts restored"
        ),
        ShortcutsRecordingPrompt => (
            "请按下组合键 (Esc 取消)",
            "請按下組合鍵 (Esc 取消)",
            "Press key combination (Esc to cancel)"
        ),
        ShortcutsCancel => ("取消", "取消", "Cancel"),
        ShortcutsUnassigned => ("未设置", "未設定", "Unassigned"),
        ShortcutsEdit => ("修改", "修改", "Edit"),
        ShortcutsResetTooltip => ("恢复默认", "恢復預設", "Reset to default"),
        ShortcutsFixed => ("固定", "固定", "Fixed"),
        ShortcutsModified => ("已修改", "已修改", "Modified"),
        ShortcutsNoMatch => ("未找到匹配的快捷键", "找不到符合的快捷鍵", "No matching shortcuts found"),

        // About settings
        AboutTagline => (
            "纯 Rust 原生多数据库工作台 · 极简克制 · 安全可追溯",
            "純 Rust 原生多資料庫工作台 · 極簡克制 · 安全可追溯",
            "Pure Rust native multi-database workbench · Minimal · Auditable"
        ),
        AboutUpdatesGroup => ("更新", "更新", "Updates"),
        AboutUpdatesGroupSub => (
            "通过 GitHub Releases 检查稳定版更新，支持校验安装包并升级",
            "透過 GitHub Releases 檢查穩定版更新，支援驗證安裝套件並升級",
            "Check stable releases via GitHub Releases with SHA-256 verification and in-app upgrades"
        ),
        AboutAutoCheckLabel => ("自动检查更新", "自動檢查更新", "Check for Updates Automatically"),
        AboutAutoCheckSub => (
            "启动时静默检查稳定版发布，发现新版本时在状态栏提示",
            "啟動時靜默檢查穩定版發佈，發現新版本時於狀態列提示",
            "Silently check for stable releases on startup and show a status bar badge when available"
        ),
        AboutSoftwareUpdateLabel => ("软件更新", "軟體更新", "Software Update"),
        AboutCheckUpdatesBtn => ("检查更新", "檢查更新", "Check for Updates"),
        AboutRecheckUpdatesBtn => ("重新检查", "重新檢查", "Check Again"),
        AboutCheckingUpdates => ("正在检查更新…", "正在檢查更新…", "Checking for updates…"),
        AboutDownloadUpdateBtn => ("下载更新", "下載更新", "Download Update"),
        AboutDownloadAndUpgradeBtn => ("下载并升级", "下載並升級", "Download & Upgrade"),
        AboutInstallAndRestartBtn => ("安装并重启", "安裝並重新啟動", "Install & Restart"),
        AboutOpenInstallerBtn => ("打开安装包", "開啟安裝套件", "Open Installer"),
        AboutViewReleaseBtn => ("查看发布页", "檢視發佈頁", "View Release"),
        AboutCancelDownloadBtn => ("取消", "取消", "Cancel"),
        AboutRetryBtn => ("重试", "重試", "Retry"),
        AboutVerifyingLabel => (
            "正在校验安装包 SHA-256 完整性…",
            "正在驗證安裝套件 SHA-256 完整性…",
            "Verifying package SHA-256 checksum…"
        ),
        AboutInstallingLabel => (
            "正在应用更新并准备重启…",
            "正在套用更新並準備重新啟動…",
            "Applying update and preparing to restart…"
        ),
        AboutSha256VerifiedBadge => ("SHA-256 已校验", "SHA-256 已驗證", "SHA-256 verified"),
        AboutReleaseNotesHeading => ("更新说明", "更新說明", "Release Notes"),
        AboutLinksGroup => ("链接", "連結", "Links"),
        AboutChangelogTitle => ("更新日志", "更新日誌", "Changelog"),
        AboutChangelogDesc => (
            "查看各版本发布说明与变更记录",
            "檢視各版本發布說明與變更記錄",
            "View release notes and change history"
        ),
        AboutGithubDesc => (
            "访问 ZQL 开源代码仓库与问题反馈",
            "造訪 ZQL 開源程式碼儲存庫與問題回報",
            "Visit the ZQL open-source repository and issue tracker"
        ),
        AboutLicenseTitle => ("开源许可", "開源授權", "Open Source License"),

        // Config Archive panel
        ArchivePassphrasePlaceholder => (
            "归档加密/解密口令（至少 12 位）",
            "封存加密/解密密碼（至少 12 個字元）",
            "Archive passphrase (at least 12 characters)"
        ),
        ArchivePathPlaceholder => (
            "归档文件路径 (.json)",
            "封存檔案路徑 (.json)",
            "Archive file path (.json)"
        ),
        ArchiveBrowsePrompt => (
            "选择加密配置归档文件 (.json)",
            "選擇加密設定封存檔案 (.json)",
            "Select Encrypted Config Archive (.json)"
        ),
        ArchivePassphraseTooShort => (
            "归档加密口令长度至少需要 12 位字符。",
            "封存加密密碼長度至少需要 12 個字元。",
            "Archive passphrase must be at least 12 characters."
        ),
        ArchiveImportInvalidInput => (
            "请填写有效归档路径及至少 12 位解密口令。",
            "請填寫有效封存路徑及至少 12 個字元的解密密碼。",
            "Please provide a valid archive path and a passphrase of at least 12 characters."
        ),
        ArchiveExportNotifTitle => ("导出配置归档", "匯出設定封存檔", "Export Config Archive"),
        ArchiveConflictSkip => ("跳过同名", "略過同名", "Skip Existing"),
        ArchiveConflictRename => ("自动重命名", "自動重新命名", "Auto Rename"),
        ArchiveConflictOverwrite => ("覆盖原连接", "覆寫原連線", "Overwrite"),
        ArchiveIncludeMcp => (
            "包含 MCP 服务与 Agent 授权",
            "包含 MCP 服務與 Agent 授權",
            "Include MCP server & agent grants"
        ),
        ArchiveBrowseBtn => ("浏览…", "瀏覽…", "Browse…"),
        ArchiveSectionFileTitle => ("归档文件与加密口令", "封存檔案與加密密碼", "Archive File & Passphrase"),
        ArchiveSectionFileDesc => (
            "使用 PBKDF2-HMAC-SHA256 (210,000 次迭代) + AES-256-GCM 加密连接配置、凭据与可选 MCP 授权，口令至少 12 位字符。",
            "使用 PBKDF2-HMAC-SHA256 (210,000 次疊代) + AES-256-GCM 加密連線設定、憑證與可選 MCP 授權，密碼至少 12 個字元。",
            "Encrypts connections, credentials, and optional MCP grants with PBKDF2-HMAC-SHA256 (210,000 iterations) + AES-256-GCM. Passphrase must be at least 12 characters."
        ),
        ArchivePathLabel => ("归档文件路径 (.json) *", "封存檔案路徑 (.json) *", "Archive File Path (.json) *"),
        ArchivePassphraseLabel => (
            "加密 / 解密口令（至少 12 位） *",
            "加密 / 解密密碼（至少 12 個字元） *",
            "Passphrase (min 12 chars) *"
        ),
        ArchiveSectionScopeTitle => ("导出范围与导入策略", "匯出範圍與匯入原則", "Export Scope & Import Strategy"),
        ArchiveScopeAllDesc => (
            "未勾选特定连接时默认导出全部连接。",
            "未勾選特定連線時預設匯出全部連線。",
            "All connections are exported by default when none are selected."
        ),
        ArchiveSelectConnsLabel => (
            "选择要导出的连接（留空则导出全部）",
            "選擇要匯出的連線（留空則匯出全部）",
            "Select connections to export (leave empty to export all)"
        ),
        ArchiveClearSelection => ("清空选择", "清除選取", "Clear Selection"),
        ArchiveConflictLabel => ("导入同名连接冲突策略", "匯入同名連線衝突原則", "Conflict Strategy"),
        ArchiveExtraConfigLabel => ("附加系统配置", "附加系統設定", "Additional Settings"),
        ArchiveImportBtn => ("从文件导入归档", "從檔案匯入封存檔", "Import Archive"),
        ArchiveExportBtn => ("导出加密归档", "匯出加密封存檔", "Export Encrypted Archive"),
    }
}

/// Concise locale display name embedded inside the `Follow System (...)` language option.
/// Kept compact so `Follow System (...)` fits cleanly within the 220px dropdown trigger without
/// clipping and contains zero CJK characters in English.
pub const fn system_locale_hint_name(system_locale: Locale, ui_locale: Locale) -> &'static str {
    match ui_locale {
        Locale::ZhCn => match system_locale {
            Locale::ZhCn => "简体中文",
            Locale::ZhTw => "繁体中文",
            Locale::En => "English",
        },
        Locale::ZhTw => match system_locale {
            Locale::ZhCn => "簡體中文",
            Locale::ZhTw => "繁體中文",
            Locale::En => "English",
        },
        Locale::En => match system_locale {
            Locale::ZhCn => "zh-CN",
            Locale::ZhTw => "zh-TW",
            Locale::En => "English",
        },
    }
}

/// Format an option label for the System Settings language dropdown:
/// - `System`: dynamically localized with the resolved OS locale in parentheses;
/// - Concrete languages (`ZhCn`, `ZhTw`, `En`): always display their native endonym.
pub fn format_language_preference_label(
    pref: LanguagePreference,
    ui_locale: Locale,
    system_locale: Locale,
) -> String {
    match pref {
        LanguagePreference::System => {
            let hint = system_locale_hint_name(system_locale, ui_locale);
            match ui_locale {
                Locale::ZhCn => format!("跟随系统（{hint}）"),
                Locale::ZhTw => format!("跟隨系統（{hint}）"),
                Locale::En => format!("Follow System ({hint})"),
            }
        }
        LanguagePreference::ZhCn => Locale::ZhCn.native_name().to_string(),
        LanguagePreference::ZhTw => Locale::ZhTw.native_name().to_string(),
        LanguagePreference::En => Locale::En.native_name().to_string(),
    }
}

/// Page-size option label; the row title already says "per page".
pub fn format_rows_per_page(rows: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{rows} 行"),
        Locale::ZhTw => format!("{rows} 筆"),
        Locale::En => format!("{rows} {}", en_plural(rows, "row", "rows")),
    }
}

pub fn format_drawer_needs_conn_title(section_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("「{section_name}」需要先选择一个活动数据库连接"),
        Locale::ZhTw => format!("「{section_name}」需要先選擇一個活動資料庫連線"),
        Locale::En => format!("{section_name} requires an active database connection"),
    }
}

pub fn format_shortcut_conflict(
    binding_display: &str,
    conflict_label: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("「{binding_display}」已与「{conflict_label}」冲突，请更换其他组合键")
        }
        Locale::ZhTw => {
            format!("「{binding_display}」已與「{conflict_label}」衝突，請更換其他組合鍵")
        }
        Locale::En => format!(
            "\"{binding_display}\" conflicts with \"{conflict_label}\". Choose another keybinding."
        ),
    }
}

pub fn format_shortcut_updated(display: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已更新快捷键为 {display}，即时生效"),
        Locale::ZhTw => format!("已更新快捷鍵為 {display}，即時生效"),
        Locale::En => format!("Shortcut updated to {display} (active immediately)."),
    }
}

pub fn format_shortcut_customized_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已自定义 {count} 项"),
        Locale::ZhTw => format!("已自訂 {count} 項"),
        Locale::En => format!("{count} {}", en_plural(count, "custom", "custom")),
    }
}

pub fn format_shortcut_reset_single(label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已恢复「{label}」默认快捷键"),
        Locale::ZhTw => format!("已恢復「{label}」預設快捷鍵"),
        Locale::En => format!("Restored default shortcut for \"{label}\"."),
    }
}

pub fn format_about_current_version(version: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前版本 v{version}"),
        Locale::ZhTw => format!("目前版本 v{version}"),
        Locale::En => format!("Current version v{version}"),
    }
}

pub fn format_about_up_to_date(version: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已是最新版本（v{version}）"),
        Locale::ZhTw => format!("已是最新版本（v{version}）"),
        Locale::En => format!("Up to date (v{version})"),
    }
}

pub fn format_about_new_version(tag: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("发现新版本 {tag}"),
        Locale::ZhTw => format!("發現新版本 {tag}"),
        Locale::En => format!("New version available: {tag}"),
    }
}

pub fn format_about_downloading(
    downloaded: &str,
    total: Option<&str>,
    pct: Option<u8>,
    locale: Locale,
) -> String {
    match (locale, total, pct) {
        (Locale::ZhCn, Some(total), Some(pct)) => {
            format!("正在下载更新… {pct}%（{downloaded} / {total}）")
        }
        (Locale::ZhCn, _, _) => format!("正在下载更新…（已下载 {downloaded}）"),
        (Locale::ZhTw, Some(total), Some(pct)) => {
            format!("正在下載更新… {pct}%（{downloaded} / {total}）")
        }
        (Locale::ZhTw, _, _) => format!("正在下載更新…（已下載 {downloaded}）"),
        (Locale::En, Some(total), Some(pct)) => {
            format!("Downloading update… {pct}% ({downloaded} / {total})")
        }
        (Locale::En, _, _) => format!("Downloading update… ({downloaded})"),
    }
}

pub fn format_about_ready_to_install(
    tag: &str,
    can_auto_replace: bool,
    locale: Locale,
) -> String {
    match (locale, can_auto_replace) {
        (Locale::ZhCn, true) => format!("{tag} 已下载并就绪，可立即替换并重启应用"),
        (Locale::ZhCn, false) => format!("{tag} 安装包已下载就绪，点击打开安装"),
        (Locale::ZhTw, true) => format!("{tag} 已下載並就緒，可立即替換並重新啟動應用程式"),
        (Locale::ZhTw, false) => format!("{tag} 安裝套件已下載就緒，點擊開啟安裝"),
        (Locale::En, true) => format!("{tag} is ready — install and restart to finish upgrading"),
        (Locale::En, false) => format!("{tag} package downloaded — open the installer to upgrade"),
    }
}

pub fn format_about_asset_meta(
    name: &str,
    size: Option<&str>,
    published: Option<&str>,
    locale: Locale,
) -> String {
    let mut parts = vec![name.to_string()];
    if let Some(sz) = size {
        parts.push(sz.to_string());
    }
    if let Some(date) = published {
        let label = match locale {
            Locale::ZhCn => format!("发布于 {date}"),
            Locale::ZhTw => format!("發佈於 {date}"),
            Locale::En => format!("Published {date}"),
        };
        parts.push(label);
    }
    parts.join(" · ")
}

pub fn format_archive_write_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("写入归档失败：{err}"),
        Locale::ZhTw => format!("寫入封存檔失敗：{err}"),
        Locale::En => format!("Failed to write archive: {err}"),
    }
}

pub fn format_archive_read_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取归档失败：{err}"),
        Locale::ZhTw => format!("讀取封存檔失敗：{err}"),
        Locale::En => format!("Failed to read archive: {err}"),
    }
}

pub fn format_archive_invalid_format(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("归档格式无效：{err}"),
        Locale::ZhTw => format!("封存檔格式無效：{err}"),
        Locale::En => format!("Invalid archive format: {err}"),
    }
}

pub fn format_archive_exported(path: &str, with_mcp: bool, locale: Locale) -> String {
    match (locale, with_mcp) {
        (Locale::ZhCn, true) => {
            format!("已导出加密配置归档（PBKDF2+AES-256-GCM，含 MCP 设置与 Agent 配置）至 {path}")
        }
        (Locale::ZhCn, false) => {
            format!("已导出加密配置归档（PBKDF2+AES-256-GCM）至 {path}")
        }
        (Locale::ZhTw, true) => {
            format!("已匯出加密設定封存檔（PBKDF2+AES-256-GCM，含 MCP 設定與 Agent 設定）至 {path}")
        }
        (Locale::ZhTw, false) => {
            format!("已匯出加密設定封存檔（PBKDF2+AES-256-GCM）至 {path}")
        }
        (Locale::En, true) => format!(
            "Exported encrypted config archive (PBKDF2+AES-256-GCM, including MCP & agent config) to {path}"
        ),
        (Locale::En, false) => {
            format!("Exported encrypted config archive (PBKDF2+AES-256-GCM) to {path}")
        }
    }
}

pub fn format_archive_selected_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前已勾选 {count} 个连接用于导出。"),
        Locale::ZhTw => format!("目前已勾選 {count} 個連線用於匯出。"),
        Locale::En => format!(
            "{count} {} selected for export.",
            en_plural(count, "connection", "connections")
        ),
    }
}

pub fn format_archive_import_summary_text(
    summary: &ConfigArchiveImportSummary,
    locale: Locale,
) -> String {
    let imported = summary.imported;
    let updated = summary.updated;
    let renamed = summary.renamed;
    let skipped = summary.skipped;
    let mcp_settings_imported = summary.mcp_settings_imported;
    let mcp_origins_imported = summary.mcp_origins_imported;
    let mcp_agents_imported = summary.mcp_agents_imported;
    let mcp_agents_updated = summary.mcp_agents_updated;
    let mcp_agents_skipped = summary.mcp_agents_skipped;
    let mcp_agent_grants_remapped = summary.mcp_agent_grants_remapped;
    let conn_part = match locale {
        Locale::ZhCn => format!(
            "导入完成：连接新增 {imported}，更新 {updated}，重命名 {renamed}，跳过 {skipped}"
        ),
        Locale::ZhTw => format!(
            "匯入完成：連線新增 {imported}，更新 {updated}，重新命名 {renamed}，略過 {skipped}"
        ),
        Locale::En => format!(
            "Import complete: {imported} added, {updated} updated, {renamed} renamed, {skipped} skipped"
        ),
    };
    let has_mcp = mcp_settings_imported
        || mcp_origins_imported > 0
        || mcp_agents_imported > 0
        || mcp_agents_updated > 0
        || mcp_agents_skipped > 0
        || mcp_agent_grants_remapped > 0;
    if !has_mcp {
        return conn_part;
    }
    let mcp_part = match locale {
        Locale::ZhCn => format!(
            "MCP：设置{}，允许来源 {mcp_origins_imported}，Agent 新增 {mcp_agents_imported}/更新 {mcp_agents_updated}/跳过 {mcp_agents_skipped}，连接授权重映射 {mcp_agent_grants_remapped}",
            if mcp_settings_imported {
                "已导入"
            } else {
                "未变更"
            }
        ),
        Locale::ZhTw => format!(
            "MCP：設定{}，允許來源 {mcp_origins_imported}，Agent 新增 {mcp_agents_imported}/更新 {mcp_agents_updated}/略過 {mcp_agents_skipped}，連線授權重映射 {mcp_agent_grants_remapped}",
            if mcp_settings_imported {
                "已匯入"
            } else {
                "未變更"
            }
        ),
        Locale::En => format!(
            "MCP: settings {}, {mcp_origins_imported} allowed {}, agents +{mcp_agents_imported}/~{mcp_agents_updated}/={mcp_agents_skipped}, {mcp_agent_grants_remapped} {} remapped",
            if mcp_settings_imported {
                "imported"
            } else {
                "unchanged"
            },
            en_plural(mcp_origins_imported, "origin", "origins"),
            en_plural(mcp_agent_grants_remapped, "grant", "grants")
        ),
    };
    let sep = match locale {
        Locale::ZhCn | Locale::ZhTw => "；",
        Locale::En => "; ",
    };
    format!("{conn_part}{sep}{mcp_part}")
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(SettingsMsg::ALL, SettingsMsg::get);

    for &loc in Locale::ALL {
        let mut samples = vec![
            format_rows_per_page(1, loc),
            format_rows_per_page(500, loc),
            format_drawer_needs_conn_title("Sessions", loc),
            format_shortcut_conflict("⌘K", "Command Palette", loc),
            format_shortcut_updated("⌘⇧R", loc),
            format_shortcut_customized_count(1, loc),
            format_shortcut_customized_count(3, loc),
            format_shortcut_reset_single("Run SQL", loc),
            format_about_current_version("0.1.0", loc),
            format_about_up_to_date("0.1.0", loc),
            format_about_new_version("v0.2.0", loc),
            format_about_downloading("12.4 MB", Some("27.5 MB"), Some(45), loc),
            format_about_downloading("12.4 MB", None, None, loc),
            format_about_ready_to_install("v0.2.0", true, loc),
            format_about_ready_to_install("v0.2.0", false, loc),
            format_about_asset_meta("ZQL-0.2.0-macos-arm64.zip", Some("27.5 MB"), Some("2026-12-29"), loc),
            format_archive_write_failed("EACCES", loc),
            format_archive_read_failed("ENOENT", loc),
            format_archive_invalid_format("EOF", loc),
            format_archive_exported("/tmp/out.json", false, loc),
            format_archive_exported("/tmp/out.json", true, loc),
            format_archive_selected_count(1, loc),
            format_archive_selected_count(4, loc),
            format_archive_import_summary_text(
                &ConfigArchiveImportSummary {
                    imported: 2,
                    updated: 1,
                    renamed: 3,
                    skipped: 4,
                    ..Default::default()
                },
                loc,
            ),
            format_archive_import_summary_text(
                &ConfigArchiveImportSummary {
                    imported: 1,
                    updated: 0,
                    renamed: 1,
                    skipped: 0,
                    mcp_settings_imported: true,
                    mcp_origins_imported: 2,
                    mcp_agents_imported: 3,
                    mcp_agents_updated: 1,
                    mcp_agents_skipped: 0,
                    mcp_agent_grants_remapped: 5,
                },
                loc,
            ),
            format_archive_import_summary_text(
                &ConfigArchiveImportSummary {
                    imported: 1,
                    mcp_origins_imported: 1,
                    mcp_agent_grants_remapped: 1,
                    ..Default::default()
                },
                loc,
            ),
        ];
        for &sys_loc in Locale::ALL {
            samples.push(format_language_preference_label(
                LanguagePreference::System,
                loc,
                sys_loc,
            ));
        }
        for s in samples {
            assert!(
                !s.trim().is_empty(),
                "empty settings formatter output for {loc:?}"
            );
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&s),
                    "English settings formatter output contains CJK: {s:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_settings_i18n() {
        assert_all_valid();
    }
}
