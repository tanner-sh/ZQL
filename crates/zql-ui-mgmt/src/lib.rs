//! GPUI Unified Management Drawer (4 groups, 1100px workspace tier) and all
//! administration, operational, data/schema, MCP, and governance panels + `AccessTokenModal`.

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
pub mod runtime;
pub mod settings_panels;
mod style;

pub use backup_panel::{BackupPanelView, BackupSubTab};
pub use config_archive_panel::{
    ConfigArchivePanelView, format_archive_import_summary, format_archive_import_summary_for,
};
pub use connections_panel::{
    ConnectionsPanelView, build_structured_jdbc_url, filter_connections,
};
pub use data_panels::{
    DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
    SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
};
pub use drawer::{
    MANAGEMENT_NAV_GROUPS, ManagementDrawerView, NavEntrySpec, NavGroupSpec, WorkspaceToolView,
    nav_entry_for_section, section_label, section_label_for, section_requires_active_connection,
    section_subtitle_for,
};
pub use governance_panels::{
    ALL_CONNECTION_PERMISSIONS, AccessManagementPanelView, AccessTokenModal, AuditLogPanelView,
    UserManagementPanelView, permission_template_grants,
};
pub use mcp_clients::{
    DetectedMcpClient, McpClientConfigStatus, McpInstallReport, detect_installed_clients,
    install_mcp_client_config, uninstall_mcp_client_config,
};
pub use mcp_panel::{McpClientGuideKind, McpPanelView, build_mcp_client_guide_json};
pub use migration_panel::{
    MigrationPanelView, MigrationWizardMode, parse_column_type_overrides,
};
pub use ops_panels::{ServerInfoPanelView, SessionsPanelView};
pub use settings_panels::{
    AboutSettingsPanelView, AppearanceSettingsPanelView, GeneralSettingsPanelView,
    LanguageSelectItem, ShortcutsSettingsPanelView, build_language_select_items,
    language_select_index,
};

pub use gpui_kit;
pub use zql_core;
pub use zql_engine;
pub use zql_ops;
pub use zql_store;
pub use zql_ui_shell;
