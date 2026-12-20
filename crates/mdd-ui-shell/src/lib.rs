//! GPUI workbench shell: exact Light/Dark theme tokens, shared `AppState` & `WorkbenchEvent` bus,
//! reusable primitives, `TypedConfirmationModal`, `ErrorCenterModal`, `AppHeaderView`,
//! `DocumentTabStripView`, `ResourceExplorerView`, `WorkspaceStatusBarView`,
//! `CommandPaletteModal`, `ObjectSearchModal`, and global keybindings.

pub mod explorer;
pub mod header;
pub mod modals;
pub mod palettes;
pub mod primitives;
pub mod shortcuts;
pub mod state;
pub mod status_bar;
pub mod tab_strip;
pub mod theme;

pub use explorer::{ExplorerFilterTab, ExplorerObjectKind, ResourceExplorerView};
pub use gpui_kit;
pub use header::AppHeaderView;
pub use mdd_core;
pub use mdd_store;
pub use modals::{ErrorCenterModal, TypedConfirmationModal};
pub use palettes::{CommandPaletteModal, ObjectSearchModal, default_workbench_commands};
pub use primitives::{
    ErrorBanner, PaneResizer, PanelEmpty, PanelLoading, SectionHeader, db_type_badge, env_badge,
    pill_badge, readonly_badge, status_dot,
};
pub use shortcuts::register_keybindings;
pub use state::{
    ActiveOperations, AppState, BackgroundTaskSummary, CatalogObjectItem, ConfirmationPrompt,
    ConfirmationResult, DocumentTab, DocumentTabId, ErrorLogEntry, HeaderDockAction,
    HeaderDockState, PendingConfirmation, SchemaCatalog, WorkbenchEvent,
};
pub use status_bar::WorkspaceStatusBarView;
pub use tab_strip::DocumentTabStripView;
pub use theme::{
    DRAWER_BROWSE_WIDTH, DRAWER_FORM_WIDTH, DRAWER_WORKSPACE_WIDTH, FONT_LG, FONT_MD, FONT_SM,
    FONT_XL, FONT_XS, HEADER_HEIGHT, MODAL_FORM_WIDTH, MODAL_WIDE_WIDTH, STATUS_BAR_HEIGHT,
    TAB_STRIP_HEIGHT, ThemeMode, ThemeTokens, WIDE_DOCK_BREAKPOINT, sync_gpui_theme,
};

#[cfg(test)]
mod tests {
    use super::*;
    use mdd_core::{ConnectionProfile, DbType, Environment, SshTunnelSummary};
    use mdd_store::PreferencesStore;

    fn sample_profile(id: i64, name: &str, env: Environment) -> ConnectionProfile {
        ConnectionProfile {
            id,
            name: name.to_string(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://localhost:5432/demo".to_string(),
            username: "postgres".to_string(),
            environment: env,
            readonly: false,
            group_name: None,
            tags: Vec::new(),
            default_schema: Some("public".to_string()),
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn theme_tokens_match_original_spec_exact_hex_and_8_slot_palette() {
        let light = ThemeTokens::light();
        assert_eq!(light.app_bg, 0xeef2f7);
        assert_eq!(light.surface, 0xffffff);
        assert_eq!(light.primary, 0x2769d3);
        assert_eq!(light.danger, 0xd73a49);
        assert_eq!(
            light.chart_series,
            [0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xe87ba4, 0x008300, 0x4a3aa7, 0xe34948]
        );

        let dark = ThemeTokens::dark();
        assert_eq!(dark.app_bg, 0x0b0f15);
        assert_eq!(dark.surface, 0x111720);
        assert_eq!(dark.primary, 0x69a1ff);
        assert_eq!(dark.danger, 0xff6b77);
        assert_eq!(
            dark.chart_series,
            [0x3987e5, 0xd95926, 0x199e70, 0xc98500, 0xd55181, 0x008300, 0x9085e9, 0xe66767]
        );
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
    }

    #[test]
    fn app_state_sorted_connections_and_multi_connection_tab_detection() {
        let mut state = AppState::new(None);
        state.connections = vec![
            sample_profile(1, "zeta-dev", Environment::Dev),
            sample_profile(2, "alpha-prod", Environment::Prod),
            sample_profile(3, "beta-test", Environment::Test),
        ];
        state.active_connection_id = Some(1);
        state.favorite_connection_ids.insert(3);

        let ordered: Vec<i64> = state.sorted_connections().into_iter().map(|c| c.id).collect();
        // Selected first (1), then favorite (3), then alphabetical (2)
        assert_eq!(ordered, vec![1, 3, 2]);

        state.tabs.push(DocumentTab {
            id: DocumentTabId::Sql("t1".into()),
            title: "查询 1".into(),
            connection_id: 1,
            execution_schema: Some("public".into()),
            dirty: false,
            initial_sql: None,
        });
        assert!(!state.has_multiple_tab_connections());
        state.tabs.push(DocumentTab {
            id: DocumentTabId::Sql("t2".into()),
            title: "查询 2".into(),
            connection_id: 2,
            execution_schema: Some("public".into()),
            dirty: true,
            initial_sql: None,
        });
        assert!(state.has_multiple_tab_connections());
    }

    #[test]
    fn default_commands_disable_connection_commands_when_none_active() {
        let cmds_no_conn = default_workbench_commands(false);
        assert!(cmds_no_conn.iter().any(|c| c.id == "sql.execute" && c.disabled_reason.is_some()));
        assert!(cmds_no_conn.iter().any(|c| c.id == "view.toggle_theme" && c.disabled_reason.is_none()));

        let cmds_with_conn = default_workbench_commands(true);
        assert!(cmds_with_conn.iter().all(|c| c.disabled_reason.is_none()));
    }

    #[test]
    fn pending_confirmation_oneshot_resolves_cleanly() {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let pending = PendingConfirmation::new(
            ConfirmationPrompt::Production {
                connection_name: "prod-pg".into(),
                action_label: "执行 SQL".into(),
                detail: None,
            },
            tx,
        );
        pending.resolve(Some(ConfirmationResult {
            typed_text: "prod-pg".into(),
        }));
        let res = rx.try_recv().unwrap().unwrap();
        assert_eq!(res.typed_text, "prod-pg");
    }

    #[test]
    fn app_state_loads_and_persists_preferences() {
        let dir = std::env::temp_dir().join(format!("mdd-shell-prefs-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new(Some(prefs_store.clone()));
        state.theme_mode = ThemeMode::Dark;
        state.explorer_collapsed = true;
        state.explorer_width = 320.0;
        state.active_connection_id = Some(9);
        state.persist_preferences();

        let reloaded = AppState::new(Some(prefs_store));
        assert_eq!(reloaded.theme_mode, ThemeMode::Dark);
        assert!(reloaded.explorer_collapsed);
        assert_eq!(reloaded.explorer_width, 320.0);
        assert_eq!(reloaded.active_connection_id, Some(9));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
