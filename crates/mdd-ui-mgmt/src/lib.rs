//! GPUI Unified 18-Section Management Drawer (4 groups, 1100px workspace tier) and all
//! administration, operational, data/schema, MCP, and governance panels + `AccessTokenModal`.

#![allow(clippy::result_large_err)]

pub mod backup_panel;
pub mod connections_panel;
pub mod data_panels;
pub mod drawer;
pub mod governance_panels;
pub mod mcp_panel;
pub mod migration_panel;
pub mod ops_panels;
pub mod runtime;

pub use backup_panel::{BackupPanelView, BackupSubTab};
pub use connections_panel::{
    ConnectionsPanelView, build_structured_jdbc_url, filter_connections,
};
pub use data_panels::{
    DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
    SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
    TableRelationsPanelView,
};
pub use drawer::{
    MANAGEMENT_NAV_GROUPS, ManagementDrawerView, NavEntrySpec, NavGroupSpec,
    nav_entry_for_section, section_label, section_requires_active_connection,
};
pub use governance_panels::{
    ALL_CONNECTION_PERMISSIONS, AccessManagementPanelView, AccessTokenModal, AuditLogPanelView,
    UserManagementPanelView, permission_template_grants,
};
pub use mcp_panel::{McpClientGuideKind, McpPanelView, build_mcp_client_guide_json};
pub use migration_panel::{
    MigrationPanelView, MigrationWizardMode, parse_column_type_overrides,
};
pub use ops_panels::{PoolPanelView, ServerInfoPanelView, SessionsPanelView};

pub use gpui_kit;
pub use mdd_core;
pub use mdd_engine;
pub use mdd_ops;
pub use mdd_store;
pub use mdd_ui_shell;
