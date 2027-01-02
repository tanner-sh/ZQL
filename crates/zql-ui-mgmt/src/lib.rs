//! GPUI System Settings workspace (`ManagementDrawerView`), standalone full-width
//! management & diagnostic tool tabs (`WorkspaceToolView`), and all administration,
//! operational, data/schema, MCP, and audit panels.

#![allow(clippy::result_large_err)]

pub mod backup_panel;
pub mod config_archive_panel;
pub mod connections_panel;
pub mod data_panels;
pub mod drawer;
pub mod governance_panels;
pub mod i18n;
pub mod mcp_clients;
pub mod mcp_panel;
pub mod migration_panel;
pub mod ops_panels;
pub mod pool_panel;
pub mod rbac_panels;
pub mod runtime;
mod select_item;
pub mod settings_panels;

pub use backup_panel::{BackupPanelView, BackupSubTab};
pub use config_archive_panel::{ConfigArchivePanelView, format_archive_import_summary_for};
pub use connections_panel::{ConnectionsPanelView, build_structured_jdbc_url, filter_connections};
pub use data_panels::{
    DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
    SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
};
pub use drawer::{
    ManagementDrawerView, WorkspaceToolView, section_label_for,
    section_requires_active_connection, section_subtitle_for,
};
pub use governance_panels::AuditLogPanelView;
pub use mcp_clients::{
    DetectedMcpClient, McpClientConfigStatus, McpInstallReport, detect_installed_clients_for,
    install_mcp_client_config_for, uninstall_mcp_client_config_for,
};
pub use mcp_panel::{McpClientGuideKind, McpPanelView, build_mcp_client_guide_json};
pub use migration_panel::{MigrationPanelView, MigrationWizardMode, parse_column_type_overrides};
pub use ops_panels::{ServerInfoPanelView, SessionsPanelView};
pub use pool_panel::PoolOverviewPanelView;
pub use rbac_panels::{PersonalTokensPanelView, RbacSubTab, UsersAccessPanelView};
pub use settings_panels::{
    AboutSettingsPanelView, AppearanceSettingsPanelView, GeneralSettingsPanelView,
    LanguageSelectItem, ShortcutsSettingsPanelView, SqlFormatSettingsPanelView,
    build_language_select_items, language_select_index,
};

pub use gpui_kit;
pub use zql_client;
pub use zql_core;
pub use zql_ui_shell;

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::path::Path;

    #[test]
    fn mgmt_ui_source_guards_enforce_unified_shell_primitives() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(
            !src_dir.join("style.rs").exists(),
            "crates/zql-ui-mgmt/src/style.rs should remain deleted; import shared primitives from zql_ui_shell"
        );

        let forbidden_tokens = [
            "crate::style",
            "soft_pill(",
            "neutral_pill(",
            "mono_code_pill(",
            "progress_meter(",
            "segmented_tone_item(",
            "toolbar_segmented_item(",
            "segmented_text_item(",
            "segmented_trough(",
            "data_empty_block(",
            "gov_empty_block(",
            "render_empty_block(",
            "mig_empty_block(",
            "conn_select_control(",
            "mig_conn_dropdown(",
            "WhenExt",
            "open_dialog(",
            "open_sheet_at(",
            "visible_limit",
            "on_mouse_down(",
            "CONTROL_SM +",
            "ROW_MENU +",
            "ROW_MENU -",
            "rusqlite::",
            "reqwest::",
            "prompt_for_paths",
            "prompt_for_new_path",
            "std::time::Instant",
        ];

        let mut violations = Vec::new();
        let mut all_source = String::new();

        for entry in std::fs::read_dir(&src_dir)
            .expect("read mgmt src")
            .flatten()
        {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            let text = std::fs::read_to_string(&path).expect("read rs file");
            all_source.push_str(&text);
            if file_name == "lib.rs" {
                continue;
            }
            for (line_idx, line) in text.lines().enumerate() {
                for pat in forbidden_tokens {
                    if line.contains(pat) {
                        violations.push(format!("{file_name}:{}: forbidden `{pat}`", line_idx + 1));
                    }
                }
            }

            // Ensure every Switch::new / Checkbox::new builder chain uses `.on_change` and default
            // Medium size (no `.on_click` or `.small()`).
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                if !line.contains("Switch::new(") && !line.contains("Checkbox::new(") {
                    continue;
                }
                for (offset, look) in lines[i..lines.len().min(i + 12)].iter().enumerate() {
                    if offset > 0 && (look.contains(".child(") || look.contains("Button::new(")) {
                        break;
                    }
                    if look.contains(".on_click(") {
                        violations.push(format!(
                            "{file_name}:{}: Switch/Checkbox must use `.on_change`, not `.on_click`",
                            i + offset + 1
                        ));
                    }
                    if look.contains(".small()") {
                        violations.push(format!(
                            "{file_name}:{}: Switch/Checkbox must use default Medium size, not `.small()`",
                            i + offset + 1
                        ));
                    }
                }
            }
        }

        assert!(
            violations.is_empty(),
            "zql-ui-mgmt source guard violations:\n{}",
            violations.join("\n")
        );

        // Verify all 5 required virtualized uniform_list ids exist.
        for list_id in [
            "\"dd-changes-list\"",
            "\"ds-hits-list\"",
            "\"audit-virtual-list\"",
            "\"sessions-virtual-list\"",
            "\"bk-history-virtual-list\"",
        ] {
            assert!(
                all_source.contains(list_id),
                "expected virtualized uniform_list {list_id} in zql-ui-mgmt"
            );
        }

        // Verify DrawerShell, Collapsible, and Textarea adoption.
        let mcp_src = std::fs::read_to_string(src_dir.join("mcp_panel.rs")).expect("mcp_panel");
        assert!(mcp_src.contains("DrawerShell::new("));
        let conn_src =
            std::fs::read_to_string(src_dir.join("connections_panel.rs")).expect("connections");
        assert!(conn_src.contains("Collapsible::new()"));
        assert!(conn_src.contains("Textarea::new(&self.ssh_key_input)"));
    }
}
