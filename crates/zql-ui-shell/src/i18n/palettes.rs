//! Command Palette and Object Search Palette trilingual messages, formatters, and
//! bilingual/trilingual search keywords.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum PaletteMsg {
        // Sections
        SecSqlWorkspace => ("SQL 工作区", "SQL 工作區", "SQL Workspace"),
        SecSqlTransaction => ("SQL 事务", "SQL 交易", "SQL Transaction"),
        SecNavigationView => ("导航与视图", "導覽與檢視", "Navigation & View"),
        SecManagement => ("管理中心", "管理中心", "Tools & Management"),
        SecSwitchConnection => ("切换连接", "切換連線", "Switch Connection"),
        SecAccount => ("账号与会话", "帳號與工作階段", "Account & Session"),

        // Disabled reasons & hints
        NeedConnection => ("请先选择数据库连接", "請先選擇資料庫連線", "Select a connection first"),
        NoClosedTabs => ("暂无最近关闭的标签页", "暫無最近關閉的分頁", "No recently closed tabs"),
        CurrentHint => ("当前", "目前", "Active"),
        RecentBadge => ("最近", "最近", "Recent"),

        // 34 static workbench commands
        CmdSqlNewTab => ("新建 SQL 查询标签页", "新增 SQL 查詢分頁", "New SQL Query Tab"),
        CmdSqlNewCmdWindow => ("新建命令窗口", "新增命令視窗", "New Command Console"),
        CmdSqlExecute => (
            "执行选中或光标所在当前语句",
            "執行選取或游標所在陳述式",
            "Execute Selection or Statement at Cursor"
        ),
        CmdSqlExecuteScript => ("执行全部 SQL 脚本", "執行全部 SQL 指令碼", "Execute Entire SQL Script"),
        CmdSqlFormat => ("格式化 SQL", "格式化 SQL", "Format SQL"),
        CmdSqlToggleComment => ("切换行注释 (--)", "切換行註解 (--)", "Toggle Line Comment (--)"),
        CmdSqlToggleBlockComment => (
            "切换块注释 (/* ... */)",
            "切換區塊註解 (/* ... */)",
            "Toggle Block Comment (/* ... */)"
        ),
        CmdSqlFind => ("页内查找", "頁內尋找", "Find in Editor"),
        CmdSqlFindReplace => ("查找并替换", "尋找與取代", "Find and Replace"),
        CmdSqlDuplicateLine => (
            "复制当前行或选区",
            "複製目前行或選取內容",
            "Duplicate Line or Selection"
        ),
        CmdSqlDeleteLine => ("删除当前行", "刪除目前行", "Delete Line"),
        CmdSqlMoveLineUp => ("上移当前行", "上移目前行", "Move Line Up"),
        CmdSqlMoveLineDown => ("下移当前行", "下移目前行", "Move Line Down"),
        CmdSqlJoinLines => ("合并行", "合併行", "Join Lines"),
        CmdSqlToggleCase => (
            "切换大小写 (UPPER / lower)",
            "切換大小寫 (UPPER / lower)",
            "Toggle Case (UPPER / lower)"
        ),
        CmdSqlExplain => ("查看执行计划 (EXPLAIN)", "檢視執行計畫 (EXPLAIN)", "Explain Query Plan (EXPLAIN)"),
        CmdSqlGotoDef => ("跳转到光标处对象定义", "跳轉至游標處物件定義", "Go to Object Definition"),
        CmdSqlHistory => ("打开 SQL 执行历史与统计", "開啟 SQL 執行歷史與統計", "SQL History & Statistics"),
        CmdSqlSnippets => ("打开 SQL 片段库", "開啟 SQL 片段庫", "SQL Snippets"),
        CmdSqlFiles => ("执行本地大 SQL 文件", "執行本機大型 SQL 檔案", "Execute Local SQL File"),
        CmdSqlTxBegin => ("开始手动事务 (BEGIN)", "開啟手動交易 (BEGIN)", "Begin Manual Transaction (BEGIN)"),
        CmdSqlTxCommit => ("提交当前手动事务 (COMMIT)", "提交目前手動交易 (COMMIT)", "Commit Manual Transaction (COMMIT)"),
        CmdSqlTxRollback => ("回滚当前手动事务 (ROLLBACK)", "回滾目前手動交易 (ROLLBACK)", "Rollback Manual Transaction (ROLLBACK)"),

        CmdViewObjectSearch => ("快速跳转数据库对象", "快速跳轉資料庫物件", "Jump to Database Object"),
        CmdViewToggleExplorer => ("切换左侧资源浏览器", "切換左側資源瀏覽器", "Toggle Resource Explorer"),
        CmdViewRefreshMetadata => ("刷新当前连接元数据", "重新整理目前連線中繼資料", "Refresh Connection Metadata"),
        CmdViewReopenClosedTab => ("找回最近关闭的标签页", "還原最近關閉的分頁", "Reopen Closed Tab"),
        CmdViewErrorCenter => ("打开错误中心", "開啟錯誤中心", "Open Error Center"),
        CmdViewToggleTheme => ("切换浅色 / 深色主题", "切換淺色 / 深色主題", "Toggle Light / Dark Theme"),
        CmdViewShortcuts => ("查看快捷键说明书", "檢視快捷鍵說明", "View Keyboard Shortcuts"),

        CmdMgmtConnections => ("连接管理", "連線管理", "Connections"),
        CmdMgmtBackups => ("备份与恢复中心", "備份與還原中心", "Backup & Restore"),
        CmdMgmtSessions => ("活动会话与锁链分析", "活動工作階段與鎖定分析", "Active Sessions & Lock Chains"),
        CmdMgmtServerInfo => ("服务器信息与能力诊断", "伺服器資訊與能力診斷", "Server Info & Capabilities"),
        CmdMgmtPool => ("连接池实时监控", "連線池即時監控", "Connection Pool Monitor"),
        CmdMgmtSchemaDiff => ("结构对比 (Schema Diff)", "結構比對 (Schema Diff)", "Schema Diff"),
        CmdMgmtSchemaSnapshots => ("结构快照与漂移", "結構快照與漂移", "Schema Snapshots & Drift"),
        CmdMgmtDataDiff => ("数据对比 (Data Diff)", "資料比對 (Data Diff)", "Data Diff"),
        CmdMgmtSchemaExport => ("Schema 批量导出", "Schema 批次匯出", "Batch Schema Export"),
        CmdMgmtScheduledExports => ("定时查询导出", "排程查詢匯出", "Scheduled Query Exports"),
        CmdMgmtDataTransfer => ("跨连接数据传输", "跨連線資料傳輸", "Cross-connection Data Transfer"),
        CmdMgmtMigration => ("异构数据库迁移", "異質資料庫遷移", "Heterogeneous Database Migration"),
        CmdMgmtDataSearch => ("全库数据检索", "全庫資料搜尋", "Full-database Data Search"),
        CmdMgmtMcp => ("MCP Server 与 Agent 权限", "MCP Server 與 Agent 權限", "MCP Server & Agent Permissions"),
        CmdMgmtAudit => ("审计日志与哈希链校验", "稽核日誌與雜湊鏈驗證", "Audit Log & Hash Chain Verification"),
        CmdAuthLogout => ("退出登录", "登出目前帳號", "Sign Out"),

        // Palette chrome & placeholders
        CommandPlaceholder => (
            "输入命令名称、连接名或关键词...",
            "輸入命令名稱、連線名稱或關鍵字...",
            "Type a command, connection, or keyword..."
        ),
        ObjectPlaceholder => (
            "快速跳转表、视图、存储过程、函数...",
            "快速跳轉資料表、檢視表、預存程序、函式...",
            "Jump to tables, views, procedures, functions..."
        ),
        NoMatchingCommands => ("未找到匹配命令", "找不到符合的命令", "No matching commands"),
        NoMatchingObjects => ("未找到匹配对象", "找不到符合的物件", "No matching objects"),
        BackToCommands => ("返回命令", "返回命令", "Back"),
        ShortcutsButton => ("快捷键", "快捷鍵", "Shortcuts"),
        FooterSelect => ("选择", "選擇", "Select"),
        FooterRun => ("执行", "執行", "Run"),
        FooterOpen => ("打开", "開啟", "Open"),
        FooterClose => ("关闭", "關閉", "Close"),
        FooterObjectSearch => ("对象检索", "物件搜尋", "Objects"),
        FooterStructureOrSource => ("结构/源码", "結構/原始碼", "Structure / Source"),
        RowSourceButton => ("源码", "原始碼", "Source"),
        RowStructureButton => ("结构", "結構", "Structure"),
        FilterAll => ("全部", "全部", "All"),
        FilterTables => ("表", "資料表", "Tables"),
        FilterViews => ("视图", "檢視表", "Views"),
        FilterRoutines => ("过程/函数", "程序/函式", "Routines"),
    }
}

/// Bilingual/trilingual search keywords retained across all UI locales so users can find any
/// command by typing English, Simplified Chinese, or Traditional Chinese keywords.
pub fn palette_command_keywords(id: &str) -> &'static str {
    match id {
        "sql.new_tab" => "new query sql tab 新建查询 新增查詢",
        "sql.new_cmd_window" => "command console window terminal 命令窗口 命令視窗",
        "sql.execute" => "run execute current statement query 执行 執行",
        "sql.execute_script" => "run all script batch 全部脚本 全部指令碼",
        "sql.format" => "format beautify sql 格式化",
        "sql.toggle_comment" => "comment uncomment line batch -- 注释 批量注释 取消注释 註解 批次註解",
        "sql.toggle_block_comment" => "block comment uncomment /* */ 块注释 區塊註解",
        "sql.find" => "find search in editor 查找 搜索 尋找 搜尋",
        "sql.find_replace" => "find replace substitute 查找替换 替换 尋找取代 取代",
        "sql.duplicate_line" => "duplicate copy line selection 复制行 複製行",
        "sql.delete_line" => "delete remove line 删除行 刪除行",
        "sql.move_line_up" => "move line up 上移行 向上移动 向上移動",
        "sql.move_line_down" => "move line down 下移行 向下移动 向下移動",
        "sql.join_lines" => "join merge lines 合并行 合併行",
        "sql.toggle_case" => "upper lower uppercase lowercase toggle case 大小写 大写 小写 大小寫 大寫 小寫",
        "sql.explain" => "explain plan analyze 执行计划 執行計畫",
        "sql.goto_def" => "goto definition jump table 跳转定义 跳轉定義",
        "sql.history" => "history stats 历史统计 歷史統計",
        "sql.snippets" => "snippets templates 片段模板 片段範本",
        "sql.files" => "sql file stream import 大文件 大型檔案",
        "sql.tx.begin" => "transaction begin manual 手动事务 手動交易",
        "sql.tx.commit" => "transaction commit 提交事务 提交交易",
        "sql.tx.rollback" => "transaction rollback 回滚事务 回滾交易",
        "view.object_search" => "search table view object 对象检索 物件搜尋",
        "view.toggle_explorer" => "sidebar explorer tree 侧栏 側邊欄",
        "view.refresh_metadata" => "refresh reload catalog metadata 刷新元数据 重新整理中繼資料",
        "view.reopen_closed_tab" => "reopen closed tab restore 恢复标签 還原分頁",
        "view.error_center" => "errors logs diagnostics 错误中心 錯誤中心",
        "view.toggle_theme" => "theme light dark 主题 主題",
        "view.shortcuts" => "shortcuts keybindings help 快捷键 快捷鍵",
        "mgmt.connections" => "connections ssh driver 连接管理 連線管理",
        "mgmt.backups" => "backup restore dump sftp ftp smb nfs 备份恢复 備份還原",
        "mgmt.sessions" => "sessions locks deadlock kill 活动会话 活動工作階段",
        "mgmt.server_info" => "server info version capabilities 服务器信息 伺服器資訊",
        "mgmt.pool" => "pool connection pool monitor active idle evict 连接池 連線池 监控 監控",
        "mgmt.schema_diff" => "schema diff ddl compare 结构对比 結構比對",
        "mgmt.schema_snapshots" => "schema snapshot drift timeline 结构快照 結構快照",
        "mgmt.data_diff" => "data diff row compare pk hash 数据对比 資料比對",
        "mgmt.schema_export" => "schema export ddl topo 批量导出 批次匯出",
        "mgmt.scheduled_exports" => "scheduled exports cron csv xlsx 定时导出 排程匯出",
        "mgmt.data_transfer" => "data transfer cross connection 跨连接传输 跨連線傳輸",
        "mgmt.migration" => "migration zqlpkg transfer 异构迁移 異質遷移",
        "mgmt.data_search" => "data search full database 全库检索 全庫搜尋",
        "mgmt.mcp" => "mcp ai agent token 外部集成 外部整合",
        "mgmt.audit" => "audit log chain verify 审计日志 稽核日誌",
        "auth.logout" => "logout sign out exit account 退出登录 登出 注销 帳號",
        _ => "",
    }
}

pub fn format_switch_conn_title(name: &str, db_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("切换连接：{name} ({db_label})"),
        Locale::ZhTw => format!("切換連線：{name} ({db_label})"),
        Locale::En => format!("Switch Connection: {name} ({db_label})"),
    }
}

pub fn format_switch_conn_keywords(name: &str, db_code: &str) -> String {
    format!("switch connection 切换连接 切換連線 {name} {db_code}")
}

pub fn format_object_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 项"),
        Locale::ZhTw => format!("{count} 項"),
        Locale::En => format!("{count} {}", en_plural(count, "item", "items")),
    }
}
