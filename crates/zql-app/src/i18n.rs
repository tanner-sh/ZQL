//! Trilingual internationalization dictionary and typed formatters for `zql-app`.
//!
//! Covers native OS menus, system tray labels/tooltips, workbench shell chrome,
//! close/quit confirmation guards, update checker prompts, visual script labels,
//! and desktop runtime bootstrap errors.

use std::fmt;
use zql_core::ErrorCode;
use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum AppMsg {
        // ── Native OS menu bar (brand menu "ZQL" stays untranslated) ──
        MenuAboutZql => ("关于 ZQL", "關於 ZQL", "About ZQL"),
        MenuCheckUpdates => ("检查更新…", "檢查更新…", "Check for Updates…"),
        MenuSettings => ("系统设置…", "系統設定…", "Settings…"),
        MenuOpenDataDir => ("打开数据目录", "開啟資料目錄", "Open Data Folder"),
        MenuOpenLogsDir => ("打开日志目录", "開啟日誌目錄", "Open Logs Folder"),
        MenuInstallZqlCli => ("安装 zql CLI", "安裝 zql CLI", "Install zql CLI"),
        MenuHideZql => ("隐藏 ZQL", "隱藏 ZQL", "Hide ZQL"),
        MenuHideOthers => ("隐藏其他", "隱藏其他", "Hide Others"),
        MenuShowAll => ("全部显示", "全部顯示", "Show All"),
        MenuQuitZql => ("退出 ZQL", "結束 ZQL", "Quit ZQL"),

        MenuFile => ("文件", "檔案", "File"),
        MenuNewSqlTab => ("新建 SQL 标签", "新增 SQL 分頁", "New SQL Tab"),
        MenuNewCommandWindow => ("新建命令窗口", "新增命令視窗", "New Command Console"),
        MenuCloseTab => ("关闭标签", "關閉分頁", "Close Tab"),
        MenuCloseWindow => ("关闭窗口", "關閉視窗", "Close Window"),

        MenuEdit => ("编辑", "編輯", "Edit"),
        MenuUndo => ("撤销", "復原", "Undo"),
        MenuRedo => ("重做", "重做", "Redo"),
        MenuCut => ("剪切", "剪下", "Cut"),
        MenuCopy => ("复制", "複製", "Copy"),
        MenuPaste => ("粘贴", "貼上", "Paste"),
        MenuSelectAll => ("全选", "全選", "Select All"),
        MenuFind => ("查找…", "尋找…", "Find…"),
        MenuFindReplace => ("查找并替换…", "尋找與取代…", "Find and Replace…"),
        MenuToggleLineComment => ("切换行注释", "切換行註解", "Toggle Line Comment"),
        MenuToggleBlockComment => ("切换块注释", "切換區塊註解", "Toggle Block Comment"),
        MenuDuplicateLine => ("复制当前行 / 选区", "複製目前行 / 選取內容", "Duplicate Line / Selection"),
        MenuDeleteLine => ("删除当前行", "刪除目前行", "Delete Line"),
        MenuMoveLineUp => ("上移行", "上移行", "Move Line Up"),
        MenuMoveLineDown => ("下移行", "下移行", "Move Line Down"),
        MenuJoinLines => ("合并行", "合併行", "Join Lines"),
        MenuToggleCase => ("切换大小写", "切換大小寫", "Toggle Case"),

        MenuView => ("视图", "檢視", "View"),
        MenuToggleExplorer => ("切换资源浏览器", "切換資源瀏覽器", "Toggle Resource Explorer"),
        MenuToggleTheme => ("切换浅色 / 深色主题", "切換淺色 / 深色主題", "Toggle Light / Dark Theme"),
        MenuObjectSearch => ("对象搜索", "物件搜尋", "Object Search"),
        MenuCommandPalette => ("命令面板", "命令面板", "Command Palette"),

        MenuTools => ("工具", "工具", "Tools"),
        MenuToolConnections => ("连接管理", "連線管理", "Connections"),
        MenuToolDataSearch => ("全库数据检索", "全庫資料搜尋", "Database Data Search"),
        MenuToolCompareDrift => ("对比与漂移", "比對與漂移", "Compare & Drift"),
        MenuToolExportMigration => ("导出与迁移", "匯出與遷移", "Export & Migration"),
        MenuToolBackupRestore => ("备份与恢复", "備份與還原", "Backup & Restore"),
        MenuToolDiagnostics => ("运行诊断", "執行診斷", "Diagnostics"),
        MenuToolAuditLog => ("审计日志", "稽核日誌", "Audit Log"),
        MenuToolMcpServer => ("MCP Server", "MCP Server", "MCP Server"),

        MenuWindow => ("窗口", "視窗", "Window"),
        MenuMinimize => ("最小化", "縮到最小", "Minimize"),
        MenuZoom => ("缩放", "縮放", "Zoom"),

        // ── System tray ──
        TrayShowZql => ("显示 ZQL", "顯示 ZQL", "Show ZQL"),

        // ── CLI install helper ──
        CliResolveDirFailed => (
            "无法解析程序所在目录",
            "無法解析程式所在目錄",
            "Failed to resolve application directory"
        ),
        CliHomeNotSet => (
            "HOME 环境变量未设置",
            "未設定 HOME 環境變數",
            "HOME environment variable is not set"
        ),

        // ── Runtime / single-instance lock ──
        RuntimeAlreadyRunning => (
            "ZQL 已在当前数据目录运行中，请切换至已打开窗口或退出后再试。",
            "ZQL 已在目前資料目錄執行中，請切換至已開啟視窗或結束後再試。",
            "ZQL is already running in this data directory. Switch to the existing window or quit it before retrying."
        ),

        // ── Software updates ──
        UpdateParseFailed => (
            "无法解析发布信息。",
            "無法解析發佈資訊。",
            "Failed to parse release information."
        ),
        UpdateInvalidReleaseVersion => (
            "发布版本格式无效。",
            "發佈版本格式無效。",
            "Invalid release version format."
        ),
        UpdateInvalidCurrentVersion => (
            "当前版本格式无效。",
            "目前版本格式無效。",
            "Invalid current version format."
        ),
        UpdateInvalidDownloadUrl => (
            "下载页地址无效。",
            "下載頁面網址無效。",
            "Invalid download page URL."
        ),
        UpdateInvalidEndpoint => (
            "请配置有效的 HTTPS 更新地址。",
            "請設定有效的 HTTPS 更新網址。",
            "Please configure a valid HTTPS update URL."
        ),
        UpdateInitRequestFailed => (
            "无法初始化更新请求。",
            "無法初始化更新請求。",
            "Failed to initialize update request."
        ),
        UpdateConnectFailed => (
            "无法连接发布服务。",
            "無法連線至發佈服務。",
            "Failed to connect to the release service."
        ),
        UpdateIncompleteResponse => (
            "发布服务响应不完整。",
            "發佈服務回應不完整。",
            "Incomplete response from release service."
        ),
        UpdatePayloadTooLarge => (
            "发布信息超过 1 MiB。",
            "發佈資訊超過 1 MiB。",
            "Release payload exceeds 1 MiB."
        ),
        UpdateSourceUnconfigured => (
            "已通过 ZQL_UPDATE_URL 禁用联网检查更新。",
            "已透過 ZQL_UPDATE_URL 停用連線檢查更新。",
            "Online update checks are disabled via ZQL_UPDATE_URL."
        ),
        UpdateCheckFailed => (
            "检查更新失败。",
            "檢查更新失敗。",
            "Failed to check for updates."
        ),
        UpdateNoneAvailable => (
            "没有可用的稳定版更新。",
            "沒有可用的穩定版更新。",
            "No stable updates available."
        ),
        UpdateNoReleasePublished => (
            "暂无已发布的稳定版本。",
            "暫無已發佈的穩定版本。",
            "No stable release has been published yet."
        ),
        UpdateRateLimited => (
            "请求过于频繁（GitHub API 限流），请稍后重试。",
            "請求過於頻繁（GitHub API 限流），請稍後重試。",
            "GitHub API rate limit reached. Please try again later."
        ),
        UpdateDownloadCancelled => (
            "已取消更新下载。",
            "已取消更新下載。",
            "Update download cancelled."
        ),
        UpdateDownloadTooLarge => (
            "安装包体积超出安全上限（512 MiB）。",
            "安裝套件大小超出安全上限（512 MiB）。",
            "Update package exceeds the 512 MiB safety limit."
        ),
        UpdateChecksumMissing => (
            "SHA256SUMS.txt 中未找到该安装包的校验记录。",
            "SHA256SUMS.txt 中找不到該安裝套件的驗證記錄。",
            "Checksum entry for this package was not found in SHA256SUMS.txt."
        ),
        UpdateChecksumMismatch => (
            "安装包 SHA-256 校验不匹配，已自动删除不完整或异常文件。",
            "安裝套件 SHA-256 驗證不相符，已自動刪除不完整或異常檔案。",
            "Package SHA-256 checksum mismatch. The downloaded file was removed."
        ),
        UpdateChecksumFetchFailed => (
            "无法获取 SHA256SUMS.txt 校验文件。",
            "無法取得 SHA256SUMS.txt 驗證檔案。",
            "Failed to fetch SHA256SUMS.txt checksum manifest."
        ),
        UpdateExtractFailed => (
            "解压更新归档失败，请打开安装包手动安装。",
            "解壓縮更新封存檔失敗，請開啟安裝套件手動安裝。",
            "Failed to extract update archive. Open the downloaded package to install manually."
        ),
        UpdateBundleInvalid => (
            "更新归档中未找到有效的 ZQL.app 应用包。",
            "更新封存檔中找不到有效的 ZQL.app 應用程式套件。",
            "No valid ZQL.app bundle was found inside the update archive."
        ),
        UpdateCodesignInvalid => (
            "新版本应用包签名校验未通过，已中止自动替换。",
            "新版本應用程式套件簽章驗證未通過，已中止自動替換。",
            "Code signature verification failed for the new app bundle; auto-upgrade aborted."
        ),
        UpdateInstallerOpened => (
            "已打开更新安装包，请按提示完成安装。",
            "已開啟更新安裝套件，請依提示完成安裝。",
            "Opened the downloaded update package. Follow the prompt to finish installing."
        ),
        UpdateNoMatchingAsset => (
            "该版本未附带适用于当前平台的安装包，请前往发布页手动下载。",
            "該版本未附帶適用於目前平台的安裝套件，請前往發佈頁手動下載。",
            "No installer asset matches this platform. Please download from the release page."
        ),
        UpdateInstallConfirmTitle => (
            "安装更新并重启 ZQL？",
            "安裝更新並重新啟動 ZQL？",
            "Install Update and Restart ZQL?"
        ),
        UpdateInstallConfirmAction => (
            "放弃并重启升级",
            "捨棄並重啟升級",
            "Discard & Upgrade"
        ),
        UpdateButtonAck => ("知道了", "知道了", "OK"),
        UpdateButtonLater => ("稍后再说", "稍後再說", "Later"),
        UpdateButtonOpenDownload => ("打开下载页", "開啟下載頁面", "Open Download Page"),

        // ── Workbench chrome, tabs, confirmations & welcome view ──
        TabCommandWindow => ("命令窗口", "命令視窗", "Command Console"),
        VisualScriptTabTitle => ("视觉验收", "視覺驗收", "Visual Check"),
        StatusSqlDraftSaved => (
            "已保存当前 SQL 标签页草稿",
            "已儲存目前 SQL 分頁草稿",
            "Saved current SQL tab draft"
        ),
        CloseTabsSubmittingBusy => (
            "正在提交数据或切换事务状态，请在完成后关闭标签页",
            "正在提交資料或切換交易狀態，請在完成後關閉分頁",
            "Committing data or switching transaction state; please close tabs once finished"
        ),
        CloseTabsConfirmAction => ("放弃并关闭", "捨棄並關閉", "Discard & Close"),
        QuitConfirmTitle => ("确认退出 ZQL？", "確認結束 ZQL？", "Quit ZQL?"),
        QuitConfirmAction => ("确认退出", "確認結束", "Quit"),

        ErrSourceBootConnections => ("启动加载连接", "啟動載入連線", "Load Connections on Startup"),
        ErrSourceMetadataLoad => ("元数据加载", "中繼資料載入", "Metadata Load"),
        ErrSourceGenerateDdl => ("生成 DDL", "產生 DDL", "Generate DDL"),

        WelcomeNoConnTitle => (
            "尚未配置数据库连接",
            "尚未設定資料庫連線",
            "No Database Connections"
        ),
        WelcomeNoConnSubtitle => (
            "新建或导入连接后，自动打开 SQL 工作台",
            "新增或匯入連線後，自動開啟 SQL 工作台",
            "Create or import a connection to open the SQL workbench"
        ),
        WelcomeNewConn => ("新建数据库连接", "新增資料庫連線", "New Database Connection"),
        WelcomeCmdPalette => ("命令面板", "命令面板", "Command Palette"),
        WelcomeToggleSidebar => ("显示或隐藏侧栏", "顯示或隱藏側邊欄", "Toggle Sidebar"),
        WelcomeQuickConns => ("常用连接", "常用連線", "Your Connections"),
        WelcomeSubtitle => ("数据库工作台", "資料庫工作台", "Database Workbench"),
        WelcomeNewSql => ("新建 SQL 查询", "新增 SQL 查詢", "New SQL Query"),
        WelcomeJumpToObject => ("跳转到对象", "跳至物件", "Go to Object"),
        WelcomeConnMgmt => ("连接管理", "連線管理", "Manage Connections"),
    }
}

#[allow(dead_code)]
pub fn format_startup_failed(code: ErrorCode, message: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("ZQL 启动失败 [{code}]: {message}"),
        Locale::ZhTw => format!("ZQL 啟動失敗 [{code}]: {message}"),
        Locale::En => format!("ZQL failed to start [{code}]: {message}"),
    }
}

pub fn format_open_dir_failed(exit_code: Option<i32>, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("打开目录失败 (退出码 {exit_code:?})"),
        Locale::ZhTw => format!("開啟目錄失敗 (結束碼 {exit_code:?})"),
        Locale::En => format!("Failed to open folder (exit code {exit_code:?})"),
    }
}

pub fn format_open_dir_create_failed(path: &str, err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法创建目录 {path}: {err}"),
        Locale::ZhTw => format!("無法建立目錄 {path}: {err}"),
        Locale::En => format!("Failed to create folder {path}: {err}"),
    }
}

pub fn format_open_dir_not_directory(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("路径不是有效目录: {path}"),
        Locale::ZhTw => format!("路徑不是有效目錄: {path}"),
        Locale::En => format!("Path is not a valid folder: {path}"),
    }
}

pub fn format_launch_file_manager_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法启动文件管理器: {err}"),
        Locale::ZhTw => format!("無法啟動檔案管理員: {err}"),
        Locale::En => format!("Failed to launch file manager: {err}"),
    }
}

pub fn format_cli_current_exe_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法获取程序路径: {err}"),
        Locale::ZhTw => format!("無法取得程式路徑: {err}"),
        Locale::En => format!("Failed to locate application executable: {err}"),
    }
}

pub fn format_cli_binary_not_found(dir: &str, cli_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("未在 {dir} 找到 {cli_name} 可执行文件，请先运行 `cargo build -p zql-cli`")
        }
        Locale::ZhTw => {
            format!("未在 {dir} 找到 {cli_name} 執行檔，請先執行 `cargo build -p zql-cli`")
        }
        Locale::En => {
            format!("Could not find {cli_name} in {dir}. Run `cargo build -p zql-cli` first.")
        }
    }
}

#[allow(dead_code)]
pub fn format_cli_create_dir_failed(dir: &str, err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法创建 {dir}: {err}"),
        Locale::ZhTw => format!("無法建立 {dir}: {err}"),
        Locale::En => format!("Failed to create {dir}: {err}"),
    }
}

#[allow(dead_code)]
pub fn format_cli_symlink_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("创建符号链接失败: {err}"),
        Locale::ZhTw => format!("建立符號連結失敗: {err}"),
        Locale::En => format!("Failed to create symlink: {err}"),
    }
}

#[allow(dead_code)]
pub fn format_cli_linked(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已将 zql CLI 链接到 {path} (请确保 ~/.local/bin 在 PATH 中)"),
        Locale::ZhTw => format!("已將 zql CLI 連結至 {path} (請確認 ~/.local/bin 已加入 PATH)"),
        Locale::En => format!("Linked zql CLI to {path} (make sure ~/.local/bin is in your PATH)"),
    }
}

#[allow(dead_code)]
pub fn format_cli_located(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("zql CLI 位于 {path}"),
        Locale::ZhTw => format!("zql CLI 位於 {path}"),
        Locale::En => format!("zql CLI is located at {path}"),
    }
}

#[allow(dead_code)]
pub fn format_tray_mcp_status(address: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("MCP 服务 · {address}/mcp"),
        Locale::ZhTw => format!("MCP 服務 · {address}/mcp"),
        Locale::En => format!("MCP Server · {address}/mcp"),
    }
}

#[allow(dead_code)]
pub fn format_tray_tooltip(address: &str, locale: Locale) -> String {
    format!("ZQL · {}", format_tray_mcp_status(address, locale))
}

pub fn format_runtime_open_lock_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法打开实例锁：{err}"),
        Locale::ZhTw => format!("無法開啟執行個體鎖定：{err}"),
        Locale::En => format!("Failed to open instance lock: {err}"),
    }
}

pub fn format_runtime_acquire_lock_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法获取实例锁：{err}"),
        Locale::ZhTw => format!("無法取得執行個體鎖定：{err}"),
        Locale::En => format!("Failed to acquire instance lock: {err}"),
    }
}

pub fn format_runtime_serialize_lock_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("序列化实例锁失败: {err}"),
        Locale::ZhTw => format!("序列化執行個體鎖定失敗: {err}"),
        Locale::En => format!("Failed to serialize instance lock: {err}"),
    }
}

pub fn format_runtime_clean_lock_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("清理实例信息失败：{err}"),
        Locale::ZhTw => format!("清理執行個體資訊失敗：{err}"),
        Locale::En => format!("Failed to clean up stale instance info: {err}"),
    }
}

pub fn format_runtime_write_lock_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("写入实例信息失败：{err}"),
        Locale::ZhTw => format!("寫入執行個體資訊失敗：{err}"),
        Locale::En => format!("Failed to write instance info: {err}"),
    }
}

pub fn format_runtime_tokio_init_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("启动 Tokio 运行时失败: {err}"),
        Locale::ZhTw => format!("啟動 Tokio 執行階段失敗: {err}"),
        Locale::En => format!("Failed to start Tokio runtime: {err}"),
    }
}

pub fn format_update_http_status(status: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("发布服务返回 HTTP {status}。"),
        Locale::ZhTw => format!("發佈服務回傳 HTTP {status}。"),
        Locale::En => format!("Release service returned HTTP {status}."),
    }
}

pub fn format_update_io_error(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("更新文件读写失败：{err}"),
        Locale::ZhTw => format!("更新檔案讀寫失敗：{err}"),
        Locale::En => format!("Failed to read or write update file: {err}"),
    }
}

pub fn format_update_launch_installer_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法打开安装包：{err}"),
        Locale::ZhTw => format!("無法開啟安裝套件：{err}"),
        Locale::En => format!("Failed to launch update installer: {err}"),
    }
}

pub fn format_close_guard_dirty(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个标签页包含未保存的修改，关闭将放弃这些修改"),
        Locale::ZhTw => format!("{count} 個分頁包含未儲存的修改，關閉將捨棄這些修改"),
        Locale::En => format!(
            "{count} {} unsaved changes; closing will discard them",
            en_plural(count, "tab has", "tabs have")
        ),
    }
}

pub fn format_close_guard_running(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个 SQL 查询正在执行，关闭将请求取消"),
        Locale::ZhTw => format!("{count} 個 SQL 查詢正在執行，關閉將請求取消"),
        Locale::En => format!(
            "{count} SQL {} running; closing will request cancellation",
            en_plural(count, "query is", "queries are")
        ),
    }
}

pub fn format_close_guard_transactions(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个未结束的手动 SQL 事务，关闭将回滚"),
        Locale::ZhTw => format!("{count} 個未結束的手動 SQL 交易，關閉將回滾"),
        Locale::En => format!(
            "{count} open manual SQL {}; closing will roll back",
            en_plural(count, "transaction", "transactions")
        ),
    }
}

pub fn format_close_guard_submitting(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个标签页正在提交数据或切换事务状态"),
        Locale::ZhTw => format!("{count} 個分頁正在提交資料或切換交易狀態"),
        Locale::En => format!(
            "{count} {} committing data or switching transaction state",
            en_plural(count, "tab is", "tabs are")
        ),
    }
}

pub fn format_quit_guard_active_ops(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("仍有 {count} 个后台任务正在运行"),
        Locale::ZhTw => format!("仍有 {count} 個背景任務正在執行"),
        Locale::En => format!(
            "{count} background {} still running",
            en_plural(count, "task is", "tasks are")
        ),
    }
}

pub fn format_quit_confirm_description(reasons: &[String], locale: Locale) -> String {
    let bullets = reasons.join("\n• ");
    match locale {
        Locale::ZhCn => format!(
            "检测到以下未完成操作：\n• {bullets}\n\n退出将中断正在运行的任务并回滚未提交事务。"
        ),
        Locale::ZhTw => format!(
            "偵測到以下未完成操作：\n• {bullets}\n\n結束將中斷正在執行的任務並回滾未提交交易。"
        ),
        Locale::En => format!(
            "The following unfinished operations were detected:\n• {bullets}\n\nQuitting will cancel running tasks and roll back uncommitted transactions."
        ),
    }
}

pub fn format_close_tabs_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("关闭 {count} 个标签页？"),
        Locale::ZhTw => format!("關閉 {count} 個分頁？"),
        Locale::En => format!("Close {count} {}?", en_plural(count, "tab", "tabs")),
    }
}

pub fn format_close_tabs_description(reasons: &[String], locale: Locale) -> String {
    let bullets = reasons.join("\n• ");
    match locale {
        Locale::ZhCn => format!("• {bullets}\n\n若要先提交修改，请取消并返回标签页提交。"),
        Locale::ZhTw => format!("• {bullets}\n\n若要先提交修改，請取消並返回分頁提交。"),
        Locale::En => {
            format!("• {bullets}\n\nTo commit changes first, cancel and return to the tab.")
        }
    }
}

pub fn format_metadata_task_error(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("元数据任务异常: {err}"),
        Locale::ZhTw => format!("中繼資料任務異常: {err}"),
        Locale::En => format!("Metadata task failed: {err}"),
    }
}

pub fn format_load_columns_failed(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("加载字段失败: {err}"),
        Locale::ZhTw => format!("載入欄位失敗: {err}"),
        Locale::En => format!("Failed to load columns: {err}"),
    }
}

pub fn format_task_error(err: impl fmt::Display, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("任务异常: {err}"),
        Locale::ZhTw => format!("任務異常: {err}"),
        Locale::En => format!("Task failed: {err}"),
    }
}

pub fn format_duplicate_tab_title(title: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{title} (副本)"),
        Locale::ZhTw => format!("{title} (複本)"),
        Locale::En => format!("{title} (Copy)"),
    }
}

pub fn format_copied_to_clipboard(text: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已复制「{text}」到剪贴板"),
        Locale::ZhTw => format!("已複製「{text}」至剪貼簿"),
        Locale::En => format!("Copied \"{text}\" to clipboard"),
    }
}

pub fn format_cmd_window_routine_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("命令窗口: {name}"),
        Locale::ZhTw => format!("命令視窗: {name}"),
        Locale::En => format!("Console: {name}"),
    }
}

pub fn strip_cmd_window_routine_prefix(title: &str) -> Option<&str> {
    title
        .strip_prefix("命令窗口: ")
        .or_else(|| title.strip_prefix("命令視窗: "))
        .or_else(|| title.strip_prefix("Console: "))
}

pub fn format_object_detail_parens_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{table}（结构）"),
        Locale::ZhTw => format!("{table}（結構）"),
        Locale::En => format!("{table} (Structure)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    #[test]
    fn app_dictionary_passes_trilingual_validation() {
        assert_messages_valid(AppMsg::ALL, AppMsg::get);
    }

    #[test]
    fn all_app_formatters_produce_clean_trilingual_output() {
        for &loc in Locale::ALL {
            let sample_reasons = vec![
                format_close_guard_dirty(1, loc),
                format_close_guard_running(2, loc),
            ];
            let samples = vec![
                format_startup_failed(ErrorCode::InternalError, "boom", loc),
                format_open_dir_failed(Some(1), loc),
                format_open_dir_failed(None, loc),
                format_open_dir_create_failed("/tmp/zql", "permission denied", loc),
                format_open_dir_not_directory("/tmp/zql/file.txt", loc),
                format_launch_file_manager_failed("io err", loc),
                format_cli_current_exe_failed("io err", loc),
                format_cli_binary_not_found("/tmp/bin", "zql", loc),
                format_cli_create_dir_failed("/tmp/bin", "perm", loc),
                format_cli_symlink_failed("exists", loc),
                format_cli_linked("/home/u/.local/bin/zql", loc),
                format_cli_located("C:\\zql\\zql.exe", loc),
                format_tray_mcp_status("http://127.0.0.1:15173", loc),
                format_tray_tooltip("http://127.0.0.1:15173", loc),
                format_runtime_open_lock_failed("io", loc),
                format_runtime_acquire_lock_failed("io", loc),
                format_runtime_serialize_lock_failed("json", loc),
                format_runtime_clean_lock_failed("io", loc),
                format_runtime_write_lock_failed("io", loc),
                format_runtime_tokio_init_failed("os", loc),
                format_update_http_status(503, loc),
                format_update_io_error("permission denied", loc),
                format_update_launch_installer_failed("not found", loc),
                format_close_guard_dirty(1, loc),
                format_close_guard_dirty(3, loc),
                format_close_guard_running(1, loc),
                format_close_guard_running(2, loc),
                format_close_guard_transactions(1, loc),
                format_close_guard_transactions(4, loc),
                format_close_guard_submitting(1, loc),
                format_close_guard_submitting(2, loc),
                format_quit_guard_active_ops(1, loc),
                format_quit_guard_active_ops(5, loc),
                format_quit_confirm_description(&sample_reasons, loc),
                format_close_tabs_title(1, loc),
                format_close_tabs_title(3, loc),
                format_close_tabs_description(&sample_reasons, loc),
                format_metadata_task_error("join", loc),
                format_load_columns_failed("join", loc),
                format_task_error("join", loc),
                format_duplicate_tab_title("Query 1", loc),
                format_copied_to_clipboard("orders", loc),
                format_cmd_window_routine_title("sp_sync", loc),
                format_object_detail_parens_title("orders", loc),
            ];
            for s in samples {
                assert!(!s.trim().is_empty(), "empty formatted output for {loc:?}");
                if loc == Locale::En {
                    assert!(
                        !contains_cjk(&s),
                        "English formatted output contains CJK: {s:?}"
                    );
                }
            }
        }

        // Verify English singular/plural grammar
        assert!(format_close_guard_dirty(1, Locale::En).contains("1 tab has"));
        assert!(format_close_guard_dirty(2, Locale::En).contains("2 tabs have"));
        assert!(format_close_guard_running(1, Locale::En).contains("1 SQL query is"));
        assert!(format_close_guard_running(3, Locale::En).contains("3 SQL queries are"));
        assert!(
            format_close_guard_transactions(1, Locale::En)
                .contains("1 open manual SQL transaction;")
        );
        assert!(
            format_close_guard_transactions(2, Locale::En)
                .contains("2 open manual SQL transactions;")
        );
        assert!(format_close_guard_submitting(1, Locale::En).contains("1 tab is"));
        assert!(format_close_guard_submitting(2, Locale::En).contains("2 tabs are"));
        assert!(format_quit_guard_active_ops(1, Locale::En).contains("1 background task is"));
        assert!(format_quit_guard_active_ops(2, Locale::En).contains("2 background tasks are"));
        assert_eq!(format_close_tabs_title(1, Locale::En), "Close 1 tab?");
        assert_eq!(format_close_tabs_title(3, Locale::En), "Close 3 tabs?");

        // Verify routine prefix extraction across all three locales
        for &loc in Locale::ALL {
            let formatted = format_cmd_window_routine_title("sp_demo", loc);
            assert_eq!(strip_cmd_window_routine_prefix(&formatted), Some("sp_demo"));
        }
    }
}
