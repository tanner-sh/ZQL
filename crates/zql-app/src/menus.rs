use crate::i18n::{self, AppMsg};
use gpui_kit::{
    Action, App, KeyBinding, Menu, MenuItem, OsAction,
    component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo},
};
use zql_core::ManagementSection;
use zql_core::i18n::{Locale, current_locale};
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
        HideApp,
        HideOtherApps,
        ShowAllApps,
        MinimizeWindow,
        ZoomWindow,
        CloseWindow,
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

fn load_app_binding(keystroke: &str, action: Box<dyn Action>, cx: &App) -> Option<KeyBinding> {
    KeyBinding::load(
        keystroke,
        action,
        None,
        cfg!(target_os = "macos"),
        None,
        cx,
    )
    .ok()
}

/// Bind desktop/OS-level `zql_app::*` shortcuts (preserved across `zql_shell` shortcut reloads).
pub fn register_app_keybindings(cx: &mut App) {
    let mut bindings = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if let Some(b) = load_app_binding("cmd-q", Box::new(QuitApp), cx) {
            bindings.push(b);
        }
        if let Some(b) = load_app_binding("cmd-h", Box::new(HideApp), cx) {
            bindings.push(b);
        }
        if let Some(b) = load_app_binding("alt-cmd-h", Box::new(HideOtherApps), cx) {
            bindings.push(b);
        }
        if let Some(b) = load_app_binding("cmd-m", Box::new(MinimizeWindow), cx) {
            bindings.push(b);
        }
        if let Some(b) = load_app_binding("shift-cmd-w", Box::new(CloseWindow), cx) {
            bindings.push(b);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(b) = load_app_binding("ctrl-q", Box::new(QuitApp), cx) {
            bindings.push(b);
        }
        if let Some(b) = load_app_binding("ctrl-shift-w", Box::new(CloseWindow), cx) {
            bindings.push(b);
        }
    }
    if !bindings.is_empty() {
        cx.bind_keys(bindings);
    }
}

/// Build the localized native OS menu bar definition for `locale`.
/// Brand menu `"ZQL"` stays invariant across all locales.
pub(crate) fn build_menus(locale: Locale) -> Vec<Menu> {
    vec![
        Menu::new("ZQL").items(vec![
            MenuItem::action(AppMsg::MenuAboutZql.get(locale), AboutZql),
            MenuItem::action(AppMsg::MenuCheckUpdates.get(locale), CheckUpdates),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuSettings.get(locale), OpenManagementCenter),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuOpenDataDir.get(locale), OpenDataDir),
            MenuItem::action(AppMsg::MenuOpenLogsDir.get(locale), OpenLogsDir),
            MenuItem::action(AppMsg::MenuInstallZqlCli.get(locale), InstallZqlCli),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuHideZql.get(locale), HideApp),
            MenuItem::action(AppMsg::MenuHideOthers.get(locale), HideOtherApps),
            MenuItem::action(AppMsg::MenuShowAll.get(locale), ShowAllApps),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuQuitZql.get(locale), QuitApp),
        ]),
        Menu::new(AppMsg::MenuFile.get(locale)).items(vec![
            MenuItem::action(AppMsg::MenuNewSqlTab.get(locale), NewSqlTab),
            MenuItem::action(AppMsg::MenuNewCommandWindow.get(locale), NewCommandWindow),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuCloseTab.get(locale), CloseActiveTab),
            MenuItem::action(AppMsg::MenuCloseWindow.get(locale), CloseWindow),
        ]),
        Menu::new(AppMsg::MenuEdit.get(locale)).items(vec![
            MenuItem::os_action(AppMsg::MenuUndo.get(locale), Undo, OsAction::Undo),
            MenuItem::os_action(AppMsg::MenuRedo.get(locale), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(AppMsg::MenuCut.get(locale), Cut, OsAction::Cut),
            MenuItem::os_action(AppMsg::MenuCopy.get(locale), Copy, OsAction::Copy),
            MenuItem::os_action(AppMsg::MenuPaste.get(locale), Paste, OsAction::Paste),
            MenuItem::separator(),
            MenuItem::os_action(AppMsg::MenuSelectAll.get(locale), SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(AppMsg::MenuView.get(locale)).items(vec![
            MenuItem::action(AppMsg::MenuToggleExplorer.get(locale), ToggleExplorer),
            MenuItem::action(AppMsg::MenuToggleTheme.get(locale), ToggleTheme),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuObjectSearch.get(locale), OpenObjectSearch),
            MenuItem::action(AppMsg::MenuCommandPalette.get(locale), OpenCommandPalette),
        ]),
        Menu::new(AppMsg::MenuTools.get(locale)).items(vec![
            MenuItem::action(AppMsg::MenuToolConnections.get(locale), OpenConnectionsMgmt),
            MenuItem::action(AppMsg::MenuNewCommandWindow.get(locale), NewCommandWindow),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuToolDataSearch.get(locale), OpenDataSearchMgmt),
            MenuItem::action(AppMsg::MenuToolCompareDrift.get(locale), OpenSchemaDiffMgmt),
            MenuItem::action(AppMsg::MenuToolExportMigration.get(locale), OpenMigrationMgmt),
            MenuItem::action(AppMsg::MenuToolBackupRestore.get(locale), OpenBackupsMgmt),
            MenuItem::action(AppMsg::MenuToolDiagnostics.get(locale), OpenDiagnosticsMgmt),
            MenuItem::action(AppMsg::MenuToolAuditLog.get(locale), OpenAuditMgmt),
            MenuItem::separator(),
            MenuItem::action(AppMsg::MenuToolMcpServer.get(locale), OpenMcpMgmt),
        ]),
        Menu::new(AppMsg::MenuWindow.get(locale)).items(vec![
            MenuItem::action(AppMsg::MenuMinimize.get(locale), MinimizeWindow),
            MenuItem::action(AppMsg::MenuZoom.get(locale), ZoomWindow),
        ]),
    ]
}

/// Synchronize the native OS menu bar against `locale` and the currently active keymap so every
/// menu item displays and triggers its effective shortcut (including after runtime language or
/// shortcut changes).
pub fn sync_menus(locale: Locale, cx: &mut App) {
    cx.set_menus(build_menus(locale));
}

/// Register desktop-only shortcut bindings and populate the native OS menu bar.
#[allow(dead_code)]
pub fn register_menus(locale: Locale, cx: &mut App) {
    register_app_keybindings(cx);
    sync_menus(locale, cx);
}

/// Open a local directory in the OS file manager (Finder / Explorer / xdg-open).
pub fn open_directory_in_os_for(path: &Path, locale: Locale) -> Result<(), String> {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(path).status();
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("explorer").arg(path).status();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let status = std::process::Command::new("xdg-open").arg(path).status();

    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(i18n::format_open_dir_failed(s.code(), locale)),
        Err(e) => Err(i18n::format_launch_file_manager_failed(e, locale)),
    }
}

#[allow(dead_code)]
pub fn open_directory_in_os(path: &Path) -> Result<(), String> {
    open_directory_in_os_for(path, current_locale())
}

/// Locate the sibling `zql` CLI binary and symlink it into `~/.local/bin/zql` (or `/usr/local/bin/zql`).
pub fn install_zql_cli_for(locale: Locale) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| i18n::format_cli_current_exe_failed(e, locale))?;
    let exe_dir = exe
        .parent()
        .ok_or_else(|| AppMsg::CliResolveDirFailed.get(locale).to_string())?;
    let cli_name = if cfg!(windows) { "zql.exe" } else { "zql" };
    let candidate = exe_dir.join(cli_name);
    if !candidate.exists() {
        return Err(i18n::format_cli_binary_not_found(
            &exe_dir.display().to_string(),
            cli_name,
            locale,
        ));
    }

    #[cfg(unix)]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| AppMsg::CliHomeNotSet.get(locale).to_string())?;
        let target_dir = home.join(".local").join("bin");
        std::fs::create_dir_all(&target_dir).map_err(|e| {
            i18n::format_cli_create_dir_failed(&target_dir.display().to_string(), e, locale)
        })?;
        let link_path = target_dir.join("zql");
        if link_path.exists() || link_path.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&link_path);
        }
        std::os::unix::fs::symlink(&candidate, &link_path)
            .map_err(|e| i18n::format_cli_symlink_failed(e, locale))?;
        Ok(i18n::format_cli_linked(
            &link_path.display().to_string(),
            locale,
        ))
    }
    #[cfg(not(unix))]
    {
        Ok(i18n::format_cli_located(
            &candidate.display().to_string(),
            locale,
        ))
    }
}

#[allow(dead_code)]
pub fn install_zql_cli() -> Result<String, String> {
    install_zql_cli_for(current_locale())
}

/// Parse `ZQL_OPEN_MGMT=<section>` into a `ManagementSection`.
pub fn parse_management_section(raw: &str) -> Option<ManagementSection> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "connections" => Some(ManagementSection::Connections),
        "backups" | "backup" => Some(ManagementSection::Backups),
        "sessions" => Some(ManagementSection::Sessions),
        "server-info" | "server_info" | "serverinfo" => Some(ManagementSection::ServerInfo),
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

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn native_menus_keep_brand_invariant_and_localize_all_groups_and_items() {
        for &loc in Locale::ALL {
            let menus = build_menus(loc);
            assert_eq!(menus.len(), 6, "expected 6 top-level menu groups");
            assert_eq!(menus[0].name.as_ref(), "ZQL", "brand menu must stay ZQL");

            let mut action_count = 0usize;
            for (idx, menu) in menus.iter().enumerate() {
                assert!(!menu.name.trim().is_empty());
                if idx > 0 && loc == Locale::En {
                    assert!(
                        !contains_cjk(menu.name.as_ref()),
                        "English menu title contains CJK: {:?}",
                        menu.name
                    );
                }
                for item in &menu.items {
                    if let MenuItem::Action { name, .. } = item {
                        action_count += 1;
                        assert!(!name.trim().is_empty());
                        if loc == Locale::En {
                            assert!(
                                !contains_cjk(name.as_ref()),
                                "English menu item contains CJK: {:?}",
                                name
                            );
                        }
                    }
                }
            }
            assert_eq!(action_count, 35, "expected 35 action items across 6 groups");
        }

        // Verify distinct localized group titles
        let cn = build_menus(Locale::ZhCn);
        let tw = build_menus(Locale::ZhTw);
        let en = build_menus(Locale::En);
        assert_eq!(cn[1].name.as_ref(), "文件");
        assert_eq!(tw[1].name.as_ref(), "檔案");
        assert_eq!(en[1].name.as_ref(), "File");
        assert_eq!(cn[5].name.as_ref(), "窗口");
        assert_eq!(tw[5].name.as_ref(), "視窗");
        assert_eq!(en[5].name.as_ref(), "Window");
    }
}
