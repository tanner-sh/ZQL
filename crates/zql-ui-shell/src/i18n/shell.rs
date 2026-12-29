//! Core shell messages (`state`, `header`, `tab_strip`, `primitives`).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ShellMsg {
        // Default status
        StatusReady => ("就绪", "就緒", "Ready"),

        // Unified select / dropdown helpers
        SelectPlaceholder => ("请选择", "請選擇", "Select…"),
        SelectEmptyOptions => ("暂无可选项", "暫無可選項", "No options"),

        // Settings sections
        SettingsTitle => ("系统设置", "系統設定", "Settings"),
        SettingsGeneral => ("通用", "一般", "General"),
        SettingsAppearance => ("外观", "外觀", "Appearance"),
        SettingsSqlFormat => ("格式化", "格式化", "Formatting"),
        SettingsMcp => ("MCP Server", "MCP Server", "MCP Server"),
        SettingsConfigArchive => ("配置与归档", "設定與封存", "Config & Archive"),
        SettingsShortcuts => ("快捷键", "快捷鍵", "Shortcuts"),
        SettingsAbout => ("关于", "關於", "About"),
        SettingsGeneralSubtitle => (
            "语言偏好、默认导出目录与本地工作目录",
            "語言偏好設定、預設匯出目錄與本機工作目錄",
            "Language preference, default export folder, and local workspace paths"
        ),
        SettingsAppearanceSubtitle => (
            "浅色与深色主题、侧栏布局与编辑器等宽字体",
            "淺色與深色主題、側邊欄版面與編輯器等寬字體",
            "Light & dark themes, sidebar layout, and editor monospace font"
        ),
        SettingsSqlFormatSubtitle => (
            "SQL 编辑器「格式化」的排版风格与缩进规则",
            "SQL 編輯器「格式化」的排版風格與縮排規則",
            "Layout style and indentation rules used by Format SQL"
        ),
        SettingsMcpSubtitle => (
            "配置嵌入式 Streamable HTTP MCP 服务、Agent 密钥与本机客户端一键接入",
            "設定內嵌 Streamable HTTP MCP 服務、Agent 金鑰與本機用戶端一鍵接入",
            "Configure embedded Streamable HTTP MCP server, agent keys, and local clients"
        ),
        SettingsConfigArchiveSubtitle => (
            "加密导出或导入数据库连接配置与 MCP 授权归档",
            "加密匯出或匯入資料庫連線設定與 MCP 授權封存檔",
            "Export or import encrypted database connections and MCP authorization archives"
        ),
        SettingsShortcutsSubtitle => (
            "查看并自定义全部工作台与编辑器快捷键",
            "檢視並自訂全部工作台與編輯器快捷鍵",
            "View and customize workbench and editor shortcuts"
        ),
        SettingsAboutSubtitle => (
            "版本信息、软件更新与开源项目链接",
            "版本資訊、軟體更新與開源專案連結",
            "Version information, software updates, and open-source project links"
        ),

        // Workspace tool tab labels
        ToolConnections => ("连接管理", "連線管理", "Connections"),
        ToolBackups => ("备份与恢复", "備份與還原", "Backup & Restore"),
        ToolDiagnostics => ("运行诊断", "執行診斷", "Diagnostics"),
        ToolCompare => ("对比与漂移", "比對與漂移", "Compare & Drift"),
        ToolExportTransfer => ("导出与迁移", "匯出與遷移", "Export & Migration"),
        ToolDataSearch => ("数据检索", "資料搜尋", "Data Search"),
        ToolAudit => ("审计日志", "稽核日誌", "Audit Log"),

        // Management tab titles (17 ManagementSection variants)
        MgmtConnections => ("连接管理", "連線管理", "Connections"),
        MgmtBackups => ("备份与恢复", "備份與還原", "Backup & Restore"),
        MgmtSessions => ("活动会话", "活動工作階段", "Active Sessions"),
        MgmtServerInfo => ("服务器信息", "伺服器資訊", "Server Info"),
        MgmtPool => ("连接池", "連線池", "Connection Pool"),
        MgmtSchemaDiff => ("结构对比", "結構比對", "Schema Diff"),
        MgmtSchemaSnapshots => ("结构快照", "結構快照", "Schema Snapshots"),
        MgmtDataDiff => ("数据对比", "資料比對", "Data Diff"),
        MgmtSchemaExport => ("Schema 导出", "Schema 匯出", "Schema Export"),
        MgmtScheduledExports => ("定时导出", "排程匯出", "Scheduled Exports"),
        MgmtDataTransfer => ("跨连接传输", "跨連線傳輸", "Data Transfer"),
        MgmtDatabaseMigration => ("异构迁移", "異質遷移", "Database Migration"),
        MgmtDataSearch => ("数据检索", "資料搜尋", "Data Search"),
        MgmtMcp => ("MCP Server", "MCP Server", "MCP Server"),
        MgmtAudit => ("审计日志", "稽核日誌", "Audit Log"),
        MgmtUsers => ("用户管理", "使用者管理", "Users"),
        MgmtAccess => ("访问与 PAT", "存取與 PAT", "Access & PAT"),

        // Primitives
        BadgeReadonly => ("只读", "唯讀", "Read-only"),
        ErrorDbDisconnected => ("数据库连接已断开", "資料庫連線已中斷", "Database Connection Lost"),
        ErrorMetadataLoadFailed => ("元数据加载失败", "中繼資料載入失敗", "Failed to Load Metadata"),
        ActionRetry => ("重试", "重試", "Retry"),
        TaskKindBackupSnapshot => ("备份快照", "備份快照", "Backup / Snapshot"),
        TaskKindRestore => ("数据恢复", "資料還原", "Restore"),
        TaskKindMigration => ("异构迁移", "異質遷移", "Migration"),
        TaskKindDriver => ("驱动组件", "驅動元件", "Driver"),
        TaskKindScheduledExport => ("定时导出", "排程匯出", "Scheduled Export"),
        TaskKindDataTransfer => ("数据传输", "資料傳輸", "Data Transfer"),
        TaskKindSqlScript => ("SQL 脚本", "SQL 指令碼", "SQL Script"),
        TaskKindCommandConsole => ("命令台", "命令視窗", "Console"),
        TaskKindBackground => ("后台任务", "背景任務", "Background Task"),

        // Header dock & connection switchers
        HeaderRunMenuTooltip => (
            "更多执行方式与语句分隔符",
            "更多執行方式與陳述式分隔符號",
            "More run options & statement delimiters"
        ),
        HeaderRunInCommandWindow => ("在命令窗口执行", "在命令視窗執行", "Run in Command Console"),
        HeaderRunLocalSqlFile => ("执行本地 SQL 文件…", "執行本機 SQL 檔案…", "Execute Local SQL File…"),
        HeaderDelimiterLabel => ("语句分隔符", "陳述式分隔符號", "Statement Delimiter"),
        HeaderDelimiterSemicolon => ("分号 (;)", "分號 (;)", "Semicolon (;)"),
        HeaderNoConnections => (
            "暂无连接 — 打开连接管理新建",
            "暫無連線 — 開啟連線管理新增",
            "No connections — open Connections to create one"
        ),
        HeaderGroupFavorites => ("收藏连接", "收藏連線", "Favorite Connections"),
        HeaderGroupProd => ("生产环境 (PROD)", "正式環境 (PROD)", "Production (PROD)"),
        HeaderGroupTest => ("测试 / 预发环境 (TEST)", "測試 / 預發環境 (TEST)", "Test / Staging (TEST)"),
        HeaderGroupDev => ("开发环境 (DEV)", "開發環境 (DEV)", "Development (DEV)"),
        HeaderManageConnections => ("管理数据库连接…", "管理資料庫連線…", "Manage Connections…"),
        HeaderSelectConnection => ("选择连接", "選擇連線", "Select Connection"),
        HeaderSelectConnectionPlaceholder => (
            "请选择数据库连接",
            "請選擇資料庫連線",
            "Select a database connection"
        ),
        HeaderSelectConnectionTooltip => (
            "选择或管理数据库连接",
            "選擇或管理資料庫連線",
            "Select or manage database connections"
        ),
        HeaderFavEmptyTooltip => (
            "收藏的连接（暂无）— 点击收藏当前连接",
            "收藏的連線（暫無）— 點擊收藏目前連線",
            "Favorite connections (none) — click to star current connection"
        ),
        HeaderFavEmptyItem => (
            "暂无收藏连接 — 可先收藏当前连接或在连接管理中标星",
            "暫無收藏連線 — 可先收藏目前連線或在連線管理中標星",
            "No favorite connections — star the current one or mark favorites in Connections"
        ),

        // Document tab strip
        TabPin => ("固定标签", "釘選分頁", "Pin Tab"),
        TabUnpin => ("取消固定标签", "取消釘選分頁", "Unpin Tab"),
        TabDuplicateSql => ("复制为新 SQL 标签", "複製為新 SQL 分頁", "Duplicate as New SQL Tab"),
        TabCopyTitle => ("复制标签标题", "複製分頁標題", "Copy Tab Title"),
        TabCloseCurrent => ("关闭当前标签", "關閉目前分頁", "Close Tab"),
        TabCloseOthers => ("关闭其他未固定标签", "關閉其他未釘選分頁", "Close Other Unpinned Tabs"),
        TabCloseRight => ("关闭右侧未固定标签", "關閉右側未釘選分頁", "Close Unpinned Tabs to Right"),
        TabShowSidebar => ("展开侧栏", "展開側邊欄", "Show Sidebar"),
        TabScrollLeft => ("向左滚动标签", "向左捲動分頁", "Scroll Tabs Left"),
        TabScrollRight => ("向右滚动标签", "向右捲動分頁", "Scroll Tabs Right"),
        TabNewSql => ("新建 SQL 标签页", "新增 SQL 分頁", "New SQL Tab"),
        TabListMenuTooltip => (
            "全部标签页 / 恢复已关闭标签",
            "全部分頁 / 還原已關閉分頁",
            "All Tabs / Reopen Closed Tabs"
        ),
        TabNoneOpen => ("暂无打开的标签页", "暫無開啟的分頁", "No open tabs"),
        TabOpenSection => ("已打开标签页", "已開啟分頁", "Open Tabs"),
        TabRecentlyClosedSection => (
            "最近关闭（点击恢复）",
            "最近關閉（點擊還原）",
            "Recently Closed (Click to Reopen)"
        ),
    }
}

pub fn format_sql_tab_title(seq: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("查询 {seq}"),
        Locale::ZhTw => format!("查詢 {seq}"),
        Locale::En => format!("Query {seq}"),
    }
}

pub fn format_auto_delimiter_label(default_delim: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("自动识别（默认 {default_delim}）"),
        Locale::ZhTw => format!("自動偵測（預設 {default_delim}）"),
        Locale::En => format!("Auto-detect (default {default_delim})"),
    }
}

pub fn format_conn_a11y_label(
    name: &str,
    db_label: &str,
    env_a11y: &str,
    readonly: bool,
    locale: Locale,
) -> String {
    let ro_a11y = if readonly {
        match locale {
            Locale::ZhCn => " 只读",
            Locale::ZhTw => " 唯讀",
            Locale::En => " Read-only",
        }
    } else {
        ""
    };
    format!("{name} · {db_label}{env_a11y}{ro_a11y}")
}

pub fn format_conn_switcher_tooltip(
    name: &str,
    db_label: &str,
    env_tag: &str,
    readonly: bool,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            let ro = if readonly { " · 只读" } else { "" };
            format!("{name}（{db_label}{env_tag}{ro}）— 点击切换连接")
        }
        Locale::ZhTw => {
            let ro = if readonly { " · 唯讀" } else { "" };
            format!("{name}（{db_label}{env_tag}{ro}）— 點擊切換連線")
        }
        Locale::En => {
            let ro = if readonly { " · Read-only" } else { "" };
            format!("{name} ({db_label}{env_tag}{ro}) — Click to switch connection")
        }
    }
}

pub fn format_fav_conns_tooltip(count: usize, locale: Locale) -> String {
    if count == 0 {
        return ShellMsg::HeaderFavEmptyTooltip.get(locale).to_string();
    }
    match locale {
        Locale::ZhCn => format!("收藏的连接（{count} 个）— 点击快速筛选切换或收藏当前连接"),
        Locale::ZhTw => format!("收藏的連線（{count} 個）— 點擊快速篩選切換或收藏目前連線"),
        Locale::En => {
            format!("Favorite connections ({count}) — click to switch or star current connection")
        }
    }
}

pub fn format_toggle_fav_conn(name: &str, is_fav: bool, locale: Locale) -> String {
    match (locale, is_fav) {
        (Locale::ZhCn, true) => format!("取消收藏「{name}」"),
        (Locale::ZhCn, false) => format!("收藏当前连接「{name}」"),
        (Locale::ZhTw, true) => format!("取消收藏「{name}」"),
        (Locale::ZhTw, false) => format!("收藏目前連線「{name}」"),
        (Locale::En, true) => format!("Remove \"{name}\" from Favorites"),
        (Locale::En, false) => format!("Add \"{name}\" to Favorites"),
    }
}

pub fn format_fav_conns_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("收藏连接 ({count})"),
        Locale::ZhTw => format!("收藏連線 ({count})"),
        Locale::En => format!(
            "Favorite {} ({count})",
            en_plural(count, "Connection", "Connections")
        ),
    }
}

pub fn format_shortcut_tooltip(label: &str, shortcut: &str) -> String {
    if shortcut.is_empty() {
        label.to_string()
    } else {
        format!("{label} ({shortcut})")
    }
}
