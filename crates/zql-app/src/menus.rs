use gpui_kit::{App, KeyBinding, Menu, MenuItem};
use zql_core::ManagementSection;
use zql_ui_shell::shortcuts::{
    CloseActiveTab, NewSqlTab, OpenCommandPalette, OpenManagementCenter, OpenObjectSearch,
    ToggleExplorer, ToggleTheme,
};
use std::path::{Path, PathBuf};

gpui_kit::actions!(
    zql_app,
    [
        AboutZql,
        CheckUpdates,
        OpenDataDir,
        OpenLogsDir,
        InstallZqlCli,
        QuitApp,
        NewCommandWindow,
        OpenConnectionsMgmt,
        OpenDataSearchMgmt,
        OpenBackupsMgmt,
        OpenDiagnosticsMgmt,
        OpenSchemaDiffMgmt,
        OpenMigrationMgmt,
        OpenMcpMgmt,
        OpenAuditMgmt,
    ]
);

/// Register native OS menu bar (macOS / cross-platform) and desktop-only shortcut bindings.
pub fn register_menus(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([KeyBinding::new("cmd-q", QuitApp, None)]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new("ctrl-q", QuitApp, None)]);

    cx.set_menus(vec![
        Menu::new("ZQL").items(vec![
            MenuItem::action("关于 ZQL", AboutZql),
            MenuItem::action("检查更新…", CheckUpdates),
            MenuItem::separator(),
            MenuItem::action("系统设置…", OpenManagementCenter),
            MenuItem::separator(),
            MenuItem::action("打开数据目录", OpenDataDir),
            MenuItem::action("打开日志目录", OpenLogsDir),
            MenuItem::action("安装 zql CLI", InstallZqlCli),
            MenuItem::separator(),
            MenuItem::action("退出 ZQL", QuitApp),
        ]),
        Menu::new("文件").items(vec![
            MenuItem::action("新建 SQL 标签", NewSqlTab),
            MenuItem::action("新建命令窗口", NewCommandWindow),
            MenuItem::separator(),
            MenuItem::action("关闭标签", CloseActiveTab),
        ]),
        Menu::new("视图").items(vec![
            MenuItem::action("切换资源浏览器", ToggleExplorer),
            MenuItem::action("切换浅色 / 深色主题", ToggleTheme),
            MenuItem::separator(),
            MenuItem::action("对象搜索", OpenObjectSearch),
            MenuItem::action("命令面板", OpenCommandPalette),
        ]),
        Menu::new("工具").items(vec![
            MenuItem::action("连接管理", OpenConnectionsMgmt),
            MenuItem::action("新建命令窗口", NewCommandWindow),
            MenuItem::separator(),
            MenuItem::action("全库数据检索", OpenDataSearchMgmt),
            MenuItem::action("对比与漂移", OpenSchemaDiffMgmt),
            MenuItem::action("导出与迁移", OpenMigrationMgmt),
            MenuItem::action("备份与恢复", OpenBackupsMgmt),
            MenuItem::action("运行诊断（会话 / 连接池）", OpenDiagnosticsMgmt),
            MenuItem::action("审计日志", OpenAuditMgmt),
            MenuItem::separator(),
            MenuItem::action("MCP Server", OpenMcpMgmt),
        ]),
    ]);
}

/// Open a local directory in the OS file manager (Finder / Explorer / xdg-open).
pub fn open_directory_in_os(path: &Path) -> Result<(), String> {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(path).status();
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("explorer").arg(path).status();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let status = std::process::Command::new("xdg-open").arg(path).status();

    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("打开目录失败 (退出码 {:?})", s.code())),
        Err(e) => Err(format!("无法启动文件管理器: {e}")),
    }
}

/// Locate the sibling `zql` CLI binary and symlink it into `~/.local/bin/zql` (or `/usr/local/bin/zql`).
pub fn install_zql_cli() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径: {e}"))?;
    let exe_dir = exe
        .parent()
        .ok_or_else(|| "无法解析程序所在目录".to_string())?;
    let cli_name = if cfg!(windows) { "zql.exe" } else { "zql" };
    let candidate = exe_dir.join(cli_name);
    if !candidate.exists() {
        return Err(format!(
            "未在 {} 找到 {cli_name} 可执行文件，请先运行 `cargo build -p zql-cli`",
            exe_dir.display()
        ));
    }

    #[cfg(unix)]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME 环境变量未设置".to_string())?;
        let target_dir = home.join(".local").join("bin");
        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("无法创建 {}: {e}", target_dir.display()))?;
        let link_path = target_dir.join("zql");
        if link_path.exists() || link_path.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&link_path);
        }
        std::os::unix::fs::symlink(&candidate, &link_path)
            .map_err(|e| format!("创建符号链接失败: {e}"))?;
        Ok(format!(
            "已将 zql CLI 链接到 {} (请确保 ~/.local/bin 在 PATH 中)",
            link_path.display()
        ))
    }
    #[cfg(not(unix))]
    {
        Ok(format!("zql CLI 位于 {}", candidate.display()))
    }
}

/// Parse `ZQL_OPEN_MGMT=<section>` into a `ManagementSection`.
pub fn parse_management_section(raw: &str) -> Option<ManagementSection> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "connections" => Some(ManagementSection::Connections),
        "backups" | "backup" => Some(ManagementSection::Backups),
        "sessions" => Some(ManagementSection::Sessions),
        "server-info" | "server_info" | "serverinfo" => Some(ManagementSection::ServerInfo),
        "pool" => Some(ManagementSection::Pool),
        "schema-diff" | "schema_diff" | "schemadiff" => Some(ManagementSection::SchemaDiff),
        "schema-snapshots" | "schema_snapshots" | "snapshots" => {
            Some(ManagementSection::SchemaSnapshots)
        }
        "data-diff" | "data_diff" | "datadiff" => Some(ManagementSection::DataDiff),
        "schema-export" | "schema_export" => Some(ManagementSection::SchemaExport),
        "scheduled-exports" | "scheduled_exports" => Some(ManagementSection::ScheduledExports),
        "data-transfer" | "data_transfer" => Some(ManagementSection::DataTransfer),
        "database-migration" | "database_migration" | "migration" => {
            Some(ManagementSection::DatabaseMigration)
        }
        "data-search" | "data_search" | "search" => Some(ManagementSection::DataSearch),
        "mcp" => Some(ManagementSection::Mcp),
        "audit" => Some(ManagementSection::Audit),
        _ => None,
    }
}
