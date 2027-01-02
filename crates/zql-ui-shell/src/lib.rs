//! GPUI workbench shell: exact Light/Dark theme tokens, shared `AppState` & `WorkbenchEvent` bus,
//! unified canonical UI primitives (`zql_icon_button`, `SegmentedControl`, `ModalShell`,
//! `DrawerShell`, shared layout/form/card/badge/modal builders), `TypedConfirmationModal`,
//! `CellViewerModal`, `HeaderDockView`, `DocumentTabStripView`, `ResourceExplorerView`,
//! `WorkspaceStatusBarView`, `CommandPaletteModal`, `ObjectSearchModal`, and global keybindings.

pub mod brand;
pub mod db_icons;
pub mod explorer;
pub mod grid_display;
pub mod header;
pub mod i18n;
pub mod layout;
pub mod modals;
pub mod noop_client;
pub mod overlays;
pub mod palettes;
pub mod primitives;
pub mod select;
pub mod shortcuts;
pub mod sql_editor_ops;
pub mod sql_highlighter;
pub mod state;
pub mod status_bar;
pub mod tab_strip;
pub mod theme;

pub use brand::{
    ZQL_BRAND_GLYPH_SVG, ZQL_BRAND_GLYPH_SVG_PATH, ZQL_BRAND_MARK_PNG, zql_brand_emblem,
    zql_brand_glyph, zql_brand_icon,
};
pub use db_icons::{
    ALL_DB_TYPE_SVG_ASSETS, db_type_icon, db_type_icon_path, load_db_type_svg,
};
pub use explorer::{ExplorerObjectKind, ResourceExplorerView, build_explorer_preview_select};
pub use gpui_kit;
pub use grid_display::{
    ColumnSemanticHint, MAX_GRID_CELL_DISPLAY_CHARS, classify_column_type_hint,
    column_values_align_right, format_cell_value_for_grid, format_grid_str_display,
    format_grid_str_display_with_limit,
};
pub use header::{
    BackgroundTaskTarget, ConnectionClearCallback, ConnectionSelectCallback,
    ConnectionSelectOptions, DockBadgeTone, HeaderDockView, background_task_target,
    connection_menu_item_for, connection_select_trigger, connection_switcher,
    favorite_connections_button, management_section_for_task_kind, populate_connection_menu_for,
    resolve_dock_badge_accent,
};
pub use i18n::ShortcutCategory;
pub use layout::{
    DiffLineKind, MGMT_CONTENT_MAX_W, action_bar, callout_box, callout_row, centered_content,
    control_well_bg, diff_line_row, field_label, flat_row, form_cell, form_row, format_byte_size,
    group_header, inline_field, labeled_field, labeled_field_with_action, list_row, metadata_row,
    panel_toolbar, progress_bar, readonly_field_box, section_card, section_group, segmented_meter,
    setting_row, setting_row_with_action, settings_card, settings_group, settings_list,
    sub_toolbar, subtle_card, table_head_strip, workspace_toolbar,
};
pub use modals::{
    CellViewerModal, TypedConfirmInputState, TypedConfirmationModal,
    compute_cell_viewer_dimensions, evaluate_confirmation_input,
};
pub use noop_client::{NoopPlatformBridge, NoopWorkbenchClient};
pub use overlays::{
    ConflictCellDisplay, ConflictColumnKind, ConflictColumnRow, ConflictModalSpec, DrawerShell,
    ExportBoolToggleCallback, ExportConfirmCallback, ExportModalSpec, ModalShell,
    OverlayCloseCallback, OverlayKeyDownCallback, clamp_drawer_width, clamp_modal_height,
    clamp_modal_width, classify_conflict_column, guard_overlay_backdrop, render_conflict_modal_for,
    render_export_modal_for,
};
pub use palettes::{
    CommandPaletteModal, ObjectSearchModal, default_workbench_commands_for,
    management_section_for_command,
};
pub use primitives::{
    ErrorBanner, OVERLAY_CONFIRM_PRIORITY, OVERLAY_ROOT_PRIORITY, OVERLAY_WORKSPACE_PRIORITY,
    PaneResizer, PanelEmpty, PanelLoading, SLOW_QUERY_MS, SegmentedClickCallback, SegmentedControl,
    SegmentedOption, SegmentedSize, SegmentedTone, animate_drawer_panel, animate_modal_card,
    animate_popover_card, connection_avatar, connection_avatar_with_dot, connection_env_badge,
    db_type_badge_for, db_type_monogram, elapsed_accent, env_badge, hairline_h_subtle, hairline_v,
    inline_feedback_banner, inline_kbd_chip, inline_spinner, is_connection_closed_error,
    is_staging_tags, kbd_chip, key_badge, matched_text, mono_code_badge, neutral_badge, null_pill,
    object_type_badge, pill_badge, readonly_badge_for, readonly_short_badge, selection_rail,
    staging_badge, stale_content_overlay, status_beacon, status_dot, task_kind_badge_for,
    tinted_badge, type_chip, window_drag_area, window_overlay, workspace_footer_bar,
    zql_icon_button, zql_tool_button,
};
pub use select::{
    DropdownOption, DropdownSelect, DropdownSelectCallback, DropdownSize, DropdownTone,
    PlainSelectItem, SelectTone, ToneSelectItem, plain_select_slot, styled_form_select,
    styled_plain_select,
};
pub use shortcuts::{
    ALL_SHORTCUT_DESCRIPTORS, ShortcutDescriptor, effective_shortcut_raw,
    effective_shortcut_raw_for, find_shortcut_conflict, format_keystroke_for_display,
    format_keystroke_for_display_for, keystroke_to_binding_str_for, normalize_binding_str,
    register_keybindings, register_keybindings_for_platform, register_keybindings_with_overrides,
    set_shortcut_display_is_mac, set_shortcut_web_mode, shortcut_descriptor,
    shortcut_display_is_mac, shortcut_web_mode, web_safe_alternate_binding,
};
pub use sql_editor_ops::{
    CaseTransform, EditorTextEdit, MoveLineDirection, apply_editor_text_edit,
    bind_sql_editor_actions, compute_delete_line, compute_duplicate_line_or_selection,
    compute_join_lines, compute_move_lines, compute_toggle_block_comment,
    compute_toggle_line_comment, compute_transform_case, focused_code_editor, open_editor_search,
    open_search_on_focused_input,
};
pub use sql_highlighter::{
    LineState, SqlHighlightHandle, SqlLexicalPolicy, ZqlSqlHighlighter, configure_sql_editor,
    sql_highlighter_factory,
};
pub use state::{
    ActiveOperations, ActiveTxStatus, AppState, AppUpdateState, AuthState, BackgroundTaskSummary,
    CatalogObjectItem, CellViewerRequest, ConfirmationPrompt, ConfirmationResult, DocumentTab,
    DocumentTabId, EditorCursorStatus, ErrorLogEntry, ExplorerColumnItem, HeaderDockAction,
    HeaderDockMenuItem, HeaderDockModel, HeaderDockState, NamespaceListState, NotificationEntry,
    NotificationKind, NotificationTab, PendingConfirmation, SchemaCatalog, SettingsSection,
    TableColumnCacheKey, TableColumnsEntry, UpdateAssetInfo, UpdateReleaseInfo, WorkbenchEvent,
    WorkspaceToolKind, default_sql_delimiter_label, is_system_schema, management_tab_title_for,
    normalize_schema_key, resolve_configured_default_schema, resolve_effective_default_schema,
    resolve_startup_locale,
};
pub use status_bar::{BackgroundTasksPopoverView, WorkspaceStatusBarView};
pub use tab_strip::{DocumentTabStripView, can_close_tab};
pub use theme::{
    BADGE_HEIGHT, BREADCRUMB_HEIGHT, CONTROL_MD, CONTROL_SM, DRAWER_BROWSE_WIDTH, DRAWER_FORM_WIDTH,
    FONT_GRID, FONT_LG, FONT_MD, FONT_MONO, FONT_SM, FONT_XL, FONT_XS, FOOTER_BAR_HEIGHT, ICON_LG, ICON_MD, ICON_SM, ICON_XS, KBD_HEIGHT, MODAL_FORM_WIDTH,
    MODAL_WIDE_WIDTH, PAGE_HEADER_HEIGHT, REM_BASE, ROW_GRID, ROW_LIST, ROW_LIST_TWO_LINE, ROW_MENU,
    ROW_SETTING, ROW_SETTING_TWO_LINE, ROW_TREE, SHELL_INSET, SHELL_VERTICAL_CHROME,
    SIDEBAR_CONN_ROW_HEIGHT, SIDEBAR_HEAD_HEIGHT, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, STATUS_BAR_HEIGHT, TAB_PILL_HEIGHT, TAB_STRIP_HEIGHT,
    TOOLBAR_HEIGHT, TRAFFIC_LIGHT_SAFE_WIDTH, TRAFFIC_LIGHT_X, TRAFFIC_LIGHT_Y, ThemeMode,
    ThemeTokens, WIDE_DOCK_BREAKPOINT, active_mono_font, apply_gpui_theme_state,
    apply_highlight_theme_tokens, apply_theme_colors, sync_gpui_theme, sync_gpui_theme_with_source,
    sync_gpui_theme_with_typography, traffic_light_safe_width,
};
pub use futures::channel::oneshot as confirmation_oneshot;
pub use zql_client;
pub use zql_core;

#[cfg(all(test, not(target_family = "wasm")))]
mod interaction_tests;

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use zql_core::{ConnectionProfile, DbType, Environment, SshTunnelSummary};
    use zql_store::PreferencesStore;

    fn sample_profile(id: i64, name: &str, env: Environment) -> ConnectionProfile {
        ConnectionProfile {
            id,
            name: name.to_string(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://localhost:5432/demo".to_string(),
            username: "postgres".to_string(),
            environment: env,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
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
    fn execution_target_follows_tab_when_browsing_another_connection() {
        let mut state = AppState::new_noop();
        state.connections = vec![
            sample_profile(10, "A", Environment::Prod),
            sample_profile(20, "B", Environment::Test),
        ];
        let id = DocumentTabId::Sql("a".into());
        state.tabs.push(DocumentTab {
            id: id.clone(),
            title: "SQL".into(),
            connection_id: 10,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.active_tab_id = Some(id);
        state.active_connection_id = Some(20);
        assert_eq!(
            state.execution_connection().unwrap().environment,
            Environment::Prod
        );
        state.tabs[0].connection_id = 20;
        state.active_connection_id = Some(10);
        assert_eq!(
            state.execution_connection().unwrap().environment,
            Environment::Test
        );
        state.active_tab_id = None;
        assert_eq!(
            state.execution_connection().unwrap().environment,
            Environment::Prod
        );
    }

    #[test]
    fn theme_tokens_match_precision_monochrome_palette() {
        let light = ThemeTokens::light();
        assert_eq!(light.app_bg, 0xe3e4e7);
        assert_eq!(light.surface, 0xfcfcfd);
        assert_eq!(light.panel, light.surface);
        assert_eq!(light.primary, 0x1f5eff);
        assert_eq!(light.danger, 0xc81e2f);

        let dark = ThemeTokens::dark();
        assert_eq!(dark.app_bg, 0x0e0f11);
        assert_eq!(dark.surface, 0x17181b);
        assert_eq!(dark.panel, dark.surface);
        assert_eq!(dark.primary, 0x5c9dff);
        assert_eq!(dark.danger, 0xf87171);
        assert_eq!(ThemeMode::default(), ThemeMode::Light);
        assert_eq!(ThemeMode::from_pref("unknown"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_pref("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
    }

    /// 中性灰守卫：底色、表面、边框与正文灰阶的 RGB 通道差不得超过 12，防止整体再次偏蓝。
    #[test]
    fn neutral_surfaces_borders_and_text_stay_free_of_color_cast() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let t = ThemeTokens::for_mode(mode);
            for (name, hex) in [
                ("app_bg", t.app_bg),
                ("surface", t.surface),
                ("panel", t.panel),
                ("surface_raised", t.surface_raised),
                ("surface_subtle", t.surface_subtle),
                ("surface_inset", t.surface_inset),
                ("surface_hover", t.surface_hover),
                ("surface_active", t.surface_active),
                ("table_stripe", t.table_stripe),
                ("kbd_bg", t.kbd_bg),
                ("border", t.border),
                ("border_strong", t.border_strong),
                ("border_subtle", t.border_subtle),
                ("text", t.text),
                ("text_secondary", t.text_secondary),
                ("text_muted", t.text_muted),
                ("text_disabled", t.text_disabled),
                ("line_number", t.line_number),
            ] {
                let channels = [(hex >> 16) & 0xff, (hex >> 8) & 0xff, hex & 0xff];
                let spread = channels.iter().max().unwrap() - channels.iter().min().unwrap();
                assert!(
                    spread <= 12,
                    "mode={mode:?} {name}=#{hex:06x} has a visible color cast (spread {spread})"
                );
            }
        }
    }

    /// 可读性守卫：行号与 SQL 注释必须在各自底色上保持足够对比度，避免回退到置灰色。
    #[test]
    fn line_numbers_and_comments_stay_legible_in_both_themes() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let t = ThemeTokens::for_mode(mode);
            for bg in [t.surface, t.table_stripe] {
                assert!(
                    wcag_contrast(bg, t.line_number) >= 3.0,
                    "mode={mode:?} line number contrast too low"
                );
            }
            assert!(
                wcag_contrast(t.surface, t.code_comment) >= 4.5,
                "mode={mode:?} SQL comment contrast too low"
            );
        }
    }

    /// 「跟随系统」偏好以 `"system"` 落盘并可恢复；手动选择浅/深色后必须退出跟随。
    #[test]
    fn theme_follow_system_preference_round_trips() {
        let dir = std::env::temp_dir().join(format!("zql-shell-theme-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        assert!(!state.theme_follow_system);
        state.theme_follow_system = true;
        state.theme_mode = ThemeMode::Dark;
        state.persist_preferences();
        state.flush_preferences_sync();

        let mut reloaded = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        assert!(reloaded.theme_follow_system);
        reloaded.theme_follow_system = false;
        reloaded.theme_mode = ThemeMode::Dark;
        reloaded.persist_preferences();
        reloaded.flush_preferences_sync();

        let manual = AppState::new_with_desktop_prefs_store(prefs_store);
        assert!(!manual.theme_follow_system);
        assert_eq!(manual.theme_mode, ThemeMode::Dark);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn elapsed_accent_flags_only_queries_at_or_above_one_second() {
        let t = ThemeTokens::light();
        assert_eq!(elapsed_accent(0, &t), t.success);
        assert_eq!(elapsed_accent(120, &t), t.success);
        assert_eq!(elapsed_accent(SLOW_QUERY_MS, &t), t.warning);
    }

    #[test]
    fn app_state_sorted_connections_and_multi_connection_tab_detection() {
        let mut state = AppState::new_noop();
        state.connections = vec![
            sample_profile(1, "zeta-dev", Environment::Dev),
            sample_profile(2, "alpha-prod", Environment::Prod),
            sample_profile(3, "beta-test", Environment::Test),
        ];
        state.active_connection_id = Some(1);
        state.favorite_connection_ids.insert(3);

        let ordered: Vec<i64> = state
            .sorted_connections()
            .into_iter()
            .map(|c| c.id)
            .collect();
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
        let cmds_no_conn = default_workbench_commands_for(false, zql_core::i18n::Locale::ZhCn);
        assert!(
            cmds_no_conn
                .iter()
                .any(|c| c.id == "sql.execute" && c.disabled_reason.is_some())
        );
        assert!(
            cmds_no_conn
                .iter()
                .any(|c| c.id == "view.toggle_theme" && c.disabled_reason.is_none())
        );

        let cmds_with_conn = default_workbench_commands_for(true, zql_core::i18n::Locale::ZhCn);
        assert!(cmds_with_conn.iter().all(|c| c.disabled_reason.is_none()));
    }

    #[test]
    fn pending_confirmation_oneshot_resolves_cleanly() {
        let (tx, mut rx) = confirmation_oneshot::channel();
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
        let res = rx.try_recv().unwrap().flatten().unwrap();
        assert_eq!(res.typed_text, "prod-pg");
    }

    #[test]
    fn app_state_loads_and_persists_preferences() {
        let dir = std::env::temp_dir().join(format!("zql-shell-prefs-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        state.theme_mode = ThemeMode::Dark;
        state.explorer_collapsed = true;
        state.explorer_width = 320.0;
        state.active_connection_id = Some(9);
        state.persist_preferences();
        state.flush_preferences_sync();

        let reloaded = AppState::new_with_desktop_prefs_store(prefs_store);
        assert_eq!(reloaded.theme_mode, ThemeMode::Dark);
        assert!(reloaded.explorer_collapsed);
        assert_eq!(reloaded.explorer_width, 320.0);
        assert_eq!(reloaded.active_connection_id, Some(9));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn wcag_contrast(bg_hex: u32, fg_hex: u32) -> f64 {
        fn rel_lum(hex: u32) -> f64 {
            let lin = |c: u32| {
                let s = (c as f64) / 255.0;
                if s <= 0.03928 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin((hex >> 16) & 0xff)
                + 0.7152 * lin((hex >> 8) & 0xff)
                + 0.0722 * lin(hex & 0xff)
        }
        let (l1, l2) = {
            let a = rel_lum(bg_hex);
            let b = rel_lum(fg_hex);
            if a >= b { (a, b) } else { (b, a) }
        };
        (l1 + 0.05) / (l2 + 0.05)
    }

    #[test]
    fn primary_and_danger_button_colors_meet_wcag_aa_in_both_themes() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let t = ThemeTokens::for_mode(mode);
            assert!(
                wcag_contrast(t.primary_button_bg(), t.primary_foreground()) >= 4.5,
                "mode={mode:?} primary button contrast too low"
            );
            assert!(
                wcag_contrast(t.primary_button_hover(), t.primary_foreground()) >= 4.5,
                "mode={mode:?} primary hover contrast too low"
            );
            assert!(
                wcag_contrast(t.primary_button_active(), t.primary_foreground()) >= 4.5,
                "mode={mode:?} primary active contrast too low"
            );
            assert!(
                wcag_contrast(t.danger_button_bg(), t.danger_foreground()) >= 4.5,
                "mode={mode:?} danger button contrast too low"
            );
            assert!(
                wcag_contrast(t.danger_button_hover(), t.danger_foreground()) >= 4.5,
                "mode={mode:?} danger hover contrast too low"
            );
            assert!(
                wcag_contrast(t.danger_button_active(), t.danger_foreground()) >= 4.5,
                "mode={mode:?} danger active contrast too low"
            );
            assert!(
                wcag_contrast(t.success_button_bg(), t.success_foreground()) >= 4.5,
                "mode={mode:?} success button contrast too low"
            );
            assert!(
                wcag_contrast(t.success_button_hover(), t.success_foreground()) >= 4.5,
                "mode={mode:?} success hover contrast too low"
            );
            assert!(
                wcag_contrast(t.success_button_active(), t.success_foreground()) >= 4.5,
                "mode={mode:?} success active contrast too low"
            );
            assert!(
                wcag_contrast(t.warning_button_bg(), t.warning_foreground()) >= 4.5,
                "mode={mode:?} warning button contrast too low"
            );
            assert!(
                wcag_contrast(t.warning_button_hover(), t.warning_foreground()) >= 4.5,
                "mode={mode:?} warning hover contrast too low"
            );
            assert!(
                wcag_contrast(t.warning_button_active(), t.warning_foreground()) >= 4.5,
                "mode={mode:?} warning active contrast too low"
            );
            assert!(
                wcag_contrast(t.info_button_bg(), t.info_foreground()) >= 4.5,
                "mode={mode:?} info button contrast too low"
            );
            assert!(
                wcag_contrast(t.info_button_hover(), t.info_foreground()) >= 4.5,
                "mode={mode:?} info hover contrast too low"
            );
            assert!(
                wcag_contrast(t.info_button_active(), t.info_foreground()) >= 4.5,
                "mode={mode:?} info active contrast too low"
            );
            for &db in DbType::ALL {
                let accent = t.dialect_accent(db);
                assert!(
                    wcag_contrast(t.surface, accent) >= 4.5,
                    "mode={mode:?} dialect={db:?} contrast against surface too low"
                );
            }
        }
        assert_ne!(
            ThemeTokens::dialect_monogram(DbType::OceanBaseMySql),
            ThemeTokens::dialect_monogram(DbType::OceanBaseOracle)
        );
    }

    #[test]
    fn highlight_theme_tokens_bind_syntax_and_status_styles_in_both_themes() {
        use gpui_kit::component::highlighter::HighlightThemeStyle;
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let tokens = ThemeTokens::for_mode(mode);
            let mut style = HighlightThemeStyle::default();
            apply_highlight_theme_tokens(&mut style, &tokens);
            assert!(style.editor_active_line.is_some());
            assert_eq!(
                style.editor_active_line_number,
                Some(ThemeTokens::color(tokens.primary))
            );
            for capture in [
                "keyword", "function", "string", "number", "type", "variable", "operator",
                "comment", "boolean",
            ] {
                assert!(
                    style.syntax.style(capture).is_some(),
                    "mode={mode:?} missing syntax highlight for {capture}"
                );
            }
        }
    }

    #[test]
    fn close_tab_switches_active_connection_emits_activate_and_clears_dock_when_empty() {
        let mut state = AppState::new_noop();
        let t1 = DocumentTabId::Sql("sql-1".into());
        let t2 = DocumentTabId::Sql("sql-2".into());
        state.tabs.push(DocumentTab {
            id: t1.clone(),
            title: "SQL 1".into(),
            connection_id: 10,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: t2.clone(),
            title: "SQL 2".into(),
            connection_id: 20,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.active_tab_id = Some(t1.clone());
        state.active_connection_id = Some(10);
        state.header_dock = HeaderDockState {
            actions: vec![HeaderDockAction {
                id: "sql.run".into(),
                label: "执行".into(),
                shortcut: None,
                primary: true,
                danger: false,
                disabled: false,
            }],
            badge_text: None,
        };

        let events = state.apply_close_tab(&t1);
        assert_eq!(state.active_tab_id.as_ref(), Some(&t2));
        // Closing/switching tabs keeps the sidebar connection independent (decoupled browsing context).
        assert_eq!(state.active_connection_id, Some(10));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::CloseTab(id) if id == &t1))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::ActivateTab(id) if id == &t2))
        );

        let events_last = state.apply_close_tab(&t2);
        assert!(state.active_tab_id.is_none());
        assert!(state.header_dock.actions.is_empty());
        assert!(
            events_last
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::CloseTab(id) if id == &t2))
        );
        assert!(
            !events_last
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::ActivateTab(_)))
        );
    }

    #[test]
    fn sql_tab_dirty_baseline_ignores_initial_empty_and_clears_on_empty_or_save() {
        let mut state = AppState::new_noop();
        let t1 = DocumentTabId::Sql("sql-1".into());
        state.tabs.push(DocumentTab {
            id: t1.clone(),
            title: "SQL 1".into(),
            connection_id: 1,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });

        // Initial empty editor mount must NOT mark tab dirty (BUG-18).
        assert!(!state.apply_sql_tab_content(&t1, String::new()));
        assert!(!state.tabs[0].dirty);

        // Typing SQL marks tab dirty.
        assert!(state.apply_sql_tab_content(&t1, "SELECT 1".into()));
        assert!(state.tabs[0].dirty);

        // Clearing back to empty clears dirty flag.
        assert!(state.apply_sql_tab_content(&t1, String::new()));
        assert!(!state.tabs[0].dirty);

        // Editing again and saving updates baseline and clears dirty flag.
        assert!(state.apply_sql_tab_content(&t1, "SELECT 42".into()));
        assert!(state.tabs[0].dirty);
        assert!(state.apply_mark_sql_tab_saved(&t1));
        assert!(!state.tabs[0].dirty);

        // Changing and reverting to saved baseline clears dirty flag.
        assert!(state.apply_sql_tab_content(&t1, "SELECT 99".into()));
        assert!(state.tabs[0].dirty);
        assert!(state.apply_sql_tab_content(&t1, "SELECT 42".into()));
        assert!(!state.tabs[0].dirty);
    }

    #[test]
    fn set_catalog_backfills_missing_sql_tab_execution_schema() {
        let mut state = AppState::new_noop();
        state.active_connection_id = Some(1);
        let t_default = DocumentTabId::Sql("sql-default".into());
        let t_custom = DocumentTabId::Sql("sql-custom".into());
        state.tabs.push(DocumentTab {
            id: t_default.clone(),
            title: "SQL 1".into(),
            connection_id: 1,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: t_custom.clone(),
            title: "SQL 2".into(),
            connection_id: 1,
            execution_schema: Some("analytics".into()),
            dirty: false,
            initial_sql: None,
        });

        let events = state.apply_set_catalog(
            1,
            SchemaCatalog {
                schemas: vec!["main".into()],
                ..Default::default()
            },
        );
        assert_eq!(state.tabs[0].execution_schema.as_deref(), Some("main"));
        assert_eq!(state.tabs[1].execution_schema.as_deref(), Some("analytics"));
        assert!(events.iter().any(|e| matches!(
            e,
            WorkbenchEvent::SelectTabSchema { tab_id, schema }
                if tab_id == &t_default && schema.as_deref() == Some("main")
        )));
    }

    #[test]
    fn set_connections_cleans_ghost_tabs_and_explorer_width_min_is_200() {
        let dir = std::env::temp_dir().join(format!("zql-shell-ghost-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut prefs = prefs_store.load().unwrap_or_default();
        prefs.explorer_width = 140.0;
        prefs.sql_session_tabs = vec![zql_core::SqlSessionTab {
            id: "ghost".into(),
            title: "Ghost".into(),
            connection_id: Some(999),
            schema_name: None,
            sql: "SELECT 1".into(),
            pinned: false,
        }];
        prefs_store.save(&prefs).unwrap();

        let mut state = AppState::new_with_desktop_prefs_store(prefs_store);
        assert_eq!(state.explorer_width, 200.0);
        assert_eq!(state.tabs.len(), 1);
        state.header_dock.actions.push(HeaderDockAction {
            id: "sql.run".into(),
            label: "执行".into(),
            shortcut: None,
            primary: true,
            danger: false,
            disabled: false,
        });

        let events =
            state.apply_set_connections(vec![sample_profile(1, "valid", Environment::Dev)]);
        assert!(state.tabs.is_empty());
        assert!(state.active_tab_id.is_none());
        assert!(state.header_dock.actions.is_empty());
        assert_eq!(state.active_connection_id, Some(1));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::CloseTab(_)))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explorer_context_menu_filters_by_object_kind() {
        use crate::explorer::explorer_context_menu_capabilities;
        use zql_core::SchemaObjectKind;

        let table_caps = explorer_context_menu_capabilities(None);
        assert!(table_caps.can_open_data);
        assert!(table_caps.can_open_table_design);
        assert!(table_caps.can_manage_table);
        assert!(!table_caps.can_open_source);

        let view_caps = explorer_context_menu_capabilities(Some(SchemaObjectKind::View));
        assert!(view_caps.can_open_data);
        assert!(view_caps.can_open_source);
        assert!(!view_caps.can_open_table_design);
        assert!(!view_caps.can_manage_table);

        let fn_caps = explorer_context_menu_capabilities(Some(SchemaObjectKind::Function));
        assert!(fn_caps.can_open_source);
        assert!(!fn_caps.can_open_data);
        assert!(!fn_caps.can_open_table_design);
        assert!(!fn_caps.can_manage_table);
    }

    #[test]
    fn management_tab_survives_connection_reconcile_and_does_not_trigger_multi_conn() {
        let mut state = AppState::new_noop();
        state.active_connection_id = Some(1);
        state.tabs.push(DocumentTab {
            id: DocumentTabId::Sql("s1".into()),
            title: "SQL 1".into(),
            connection_id: 1,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: DocumentTabId::Management,
            title: management_tab_title_for(
                zql_core::ManagementSection::Connections,
                zql_core::i18n::Locale::ZhCn,
            ),
            connection_id: 0,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.active_tab_id = Some(DocumentTabId::Management);
        assert!(!state.has_multiple_tab_connections());

        // Reconciling connections must never drop the non-connection-scoped Management tab.
        let _ = state.apply_set_connections(vec![sample_profile(1, "dev-db", Environment::Dev)]);
        assert!(state.tabs.iter().any(|t| t.id == DocumentTabId::Management));
        assert_eq!(state.active_connection_id, Some(1));

        // Closing Management tab restores SQL tab and clears management_open.
        state.management_open = true;
        let _ = state.apply_close_tab(&DocumentTabId::Management);
        assert!(!state.management_open);
        assert_eq!(state.active_tab_id, Some(DocumentTabId::Sql("s1".into())));
        assert_eq!(state.active_connection_id, Some(1));
    }

    /// 管理页自动收起侧栏：进入时临时收起、离开时恢复，手动 ⌘B 在管理页内被尊重，且不写入偏好。
    #[test]
    fn management_tab_temporarily_collapses_sidebar_without_persisting() {
        let dir = std::env::temp_dir().join(format!("zql-shell-mgmt-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        assert!(!state.explorer_collapsed);
        assert_eq!(
            management_tab_title_for(
                zql_core::ManagementSection::Connections,
                zql_core::i18n::Locale::ZhCn
            ),
            "连接管理"
        );
        assert_eq!(
            management_tab_title_for(
                zql_core::ManagementSection::Connections,
                zql_core::i18n::Locale::ZhTw
            ),
            "連線管理"
        );
        assert_eq!(
            management_tab_title_for(
                zql_core::ManagementSection::Connections,
                zql_core::i18n::Locale::En
            ),
            "Connections"
        );
        state.tabs.push(DocumentTab {
            id: DocumentTabId::Sql("s1".into()),
            title: "SQL 1".into(),
            connection_id: 1,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: DocumentTabId::Management,
            title: management_tab_title_for(
                zql_core::ManagementSection::Connections,
                zql_core::i18n::Locale::ZhCn,
            ),
            connection_id: 0,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });

        // Entering management collapses the sidebar, but the persisted preference stays expanded.
        state.active_tab_id = Some(DocumentTabId::Management);
        assert!(state.sync_management_sidebar());
        assert!(state.explorer_collapsed);
        assert!(!state.preferred_explorer_collapsed());
        state.persist_preferences();
        state.flush_preferences_sync();
        assert!(!AppState::new_with_desktop_prefs_store(prefs_store.clone()).explorer_collapsed);

        // Manual ⌘B on the management page is honoured while staying there.
        state.explorer_collapsed = false;
        assert!(!state.sync_management_sidebar());
        assert!(!state.explorer_collapsed);

        // Leaving management restores the pre-management state (expanded).
        state.explorer_collapsed = true;
        let events = state.apply_close_tab(&DocumentTabId::Management);
        assert!(!state.explorer_collapsed);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::ToggleExplorer))
        );

        // A user who already hid the sidebar keeps it hidden after leaving management.
        state.explorer_collapsed = true;
        state.active_tab_id = Some(DocumentTabId::Management);
        assert!(!state.sync_management_sidebar());
        state.explorer_collapsed = false;
        state.active_tab_id = Some(DocumentTabId::Sql("s1".into()));
        assert!(state.sync_management_sidebar());
        assert!(state.explorer_collapsed);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_sql_tabs_persist_across_restart_and_omit_non_sql_tabs() {
        let dir = std::env::temp_dir().join(format!("zql-shell-closed-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        let sql_id = DocumentTabId::Sql("sql-recover-1".into());
        state.tabs.push(DocumentTab {
            id: sql_id.clone(),
            title: "账单分析".into(),
            connection_id: 7,
            execution_schema: Some("finance".into()),
            dirty: true,
            initial_sql: Some("SELECT * FROM invoices".into()),
        });
        state.active_tab_id = Some(sql_id.clone());

        let _ = state.apply_close_tab(&sql_id);
        state.flush_preferences_sync();
        assert_eq!(state.closed_tabs.len(), 1);

        let reloaded = AppState::new_with_desktop_prefs_store(prefs_store);
        assert_eq!(reloaded.closed_tabs.len(), 1);
        assert_eq!(reloaded.closed_tabs[0].title, "账单分析");
        assert_eq!(reloaded.closed_tabs[0].connection_id, 7);
        assert_eq!(
            reloaded.closed_tabs[0].execution_schema.as_deref(),
            Some("finance")
        );
        assert_eq!(
            reloaded.closed_tabs[0].initial_sql.as_deref(),
            Some("SELECT * FROM invoices")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_catalog_merge_page_appends_deduped_and_tracks_pagination() {
        let mut cat = SchemaCatalog::default();
        let make_tbl = |name: &str| CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: name.into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: None,
        };
        cat.merge_page(
            vec![make_tbl("users"), make_tbl("orders")],
            0,
            2,
            3,
            true,
            String::new(),
        );
        assert_eq!(cat.loaded_count(), 2);
        assert_eq!(cat.total_count, 3);
        assert!(cat.has_more);

        // Page 1 overlaps "orders" and adds "payments"
        cat.merge_page(
            vec![make_tbl("orders"), make_tbl("payments")],
            1,
            2,
            3,
            false,
            String::new(),
        );
        assert_eq!(cat.loaded_count(), 3);
        assert!(!cat.has_more);
        assert_eq!(cat.page, 1);
    }

    #[test]
    fn desktop_commands_cover_all_desktop_sections_and_exclude_users_access() {
        let cmds = default_workbench_commands_for(true, zql_core::i18n::Locale::ZhCn);
        let ids: std::collections::HashSet<&str> = cmds.iter().map(|c| c.id.as_str()).collect();
        for required in [
            "sql.new_tab",
            "sql.new_cmd_window",
            "sql.execute",
            "sql.execute_script",
            "sql.format",
            "sql.explain",
            "sql.history",
            "sql.snippets",
            "sql.files",
            "sql.tx.begin",
            "sql.tx.commit",
            "sql.tx.rollback",
            "view.refresh_metadata",
            "view.reopen_closed_tab",
            "view.shortcuts",
            "mgmt.connections",
            "mgmt.backups",
            "mgmt.sessions",
            "mgmt.server_info",
            "mgmt.pool",
            "mgmt.schema_diff",
            "mgmt.schema_snapshots",
            "mgmt.data_diff",
            "mgmt.schema_export",
            "mgmt.scheduled_exports",
            "mgmt.data_transfer",
            "mgmt.migration",
            "mgmt.data_search",
            "mgmt.mcp",
            "mgmt.audit",
        ] {
            assert!(ids.contains(required), "missing command {required}");
        }
        assert!(!ids.contains("mgmt.users"));
        assert!(!ids.contains("mgmt.access"));
        assert_eq!(
            management_section_for_command("mgmt.pool"),
            Some(zql_core::ManagementSection::Pool)
        );
        for cmd in cmds.iter().filter(|c| c.id.starts_with("mgmt.")) {
            assert!(
                management_section_for_command(&cmd.id).is_some(),
                "mgmt command `{}` must map to a ManagementSection",
                cmd.id
            );
        }
        assert_eq!(management_section_for_command("mgmt.users"), None);
        assert_eq!(management_section_for_command("mgmt.access"), None);
        assert!(!ALL_SHORTCUT_DESCRIPTORS.is_empty());
    }

    #[test]
    fn winc_polish_tokens_and_table_column_cache_key_normalize_cleanly() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let t = ThemeTokens::for_mode(mode);
            assert_ne!(t.surface_inset, t.surface);
            assert_ne!(t.border_strong, t.border_subtle);
            assert_ne!(t.row_insert_bg, t.row_delete_bg);
            assert_ne!(t.diff_add_bg, t.diff_del_bg);
            let active_tint = t.table_active_tint();
            assert!(
                active_tint.a > 0.0 && active_tint.a <= 0.20,
                "DataTable table_active tint must stay translucent so selected cells never blank out"
            );
        }
        assert_eq!(FOOTER_BAR_HEIGHT, 32.0);

        let k1 = TableColumnCacheKey::new(1, Some("Public".into()), "Users");
        let k2 = TableColumnCacheKey::new(1, Some("public".into()), "users");
        assert_eq!(k1, k2);
    }

    #[test]
    fn pinned_tabs_persist_across_reload_and_clear_on_close() {
        let dir = std::env::temp_dir().join(format!("zql-shell-pin-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        let t1 = DocumentTabId::Sql("sql-pin-1".into());
        state.tabs.push(DocumentTab {
            id: t1.clone(),
            title: "核心报表".into(),
            connection_id: 1,
            execution_schema: Some("public".into()),
            dirty: false,
            initial_sql: Some("SELECT 1".into()),
        });
        state.pinned_tab_ids.insert(t1.clone());
        state.persist_preferences();
        state.flush_preferences_sync();

        let mut reloaded = AppState::new_with_desktop_prefs_store(prefs_store);
        assert!(reloaded.is_tab_pinned(&t1));
        let _ = reloaded.apply_close_tab(&t1);
        assert!(!reloaded.is_tab_pinned(&t1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 宽屏 Dock 分组契约：`sql.format` 与 `sql.history`/`sql.more` 归于同一工具组，
    /// 事务状态单独成组，主操作与取消归于末尾执行组；表数据工作区按「浏览 → 写入/结构 → 撤销重做 → 提交」分组。
    #[test]
    fn header_dock_groups_sql_format_with_secondary_tools_and_separates_primary() {
        use crate::header::dock_action_group;
        let act = |id: &str, primary: bool, danger: bool| HeaderDockAction {
            id: id.into(),
            label: id.into(),
            shortcut: None,
            primary,
            danger,
            disabled: false,
        };
        let g_fmt = dock_action_group(&act("sql.format", false, false));
        let g_hist = dock_action_group(&act("sql.history", false, false));
        let g_snip = dock_action_group(&act("sql.snippets", false, false));
        let g_explain = dock_action_group(&act("sql.explain", false, false));
        let g_tx = dock_action_group(&act("sql.tx.begin", false, false));
        let g_cancel = dock_action_group(&act("sql.cancel", false, true));
        let g_run = dock_action_group(&act("sql.run", true, false));

        assert_eq!(g_fmt, g_hist);
        assert_eq!(g_hist, g_snip);
        assert_eq!(g_snip, g_explain);
        assert_ne!(g_fmt, g_tx);
        assert_ne!(g_tx, g_run);
        assert_eq!(g_cancel, g_run);

        let t_filter = dock_action_group(&act("table.filter", false, false));
        let t_export = dock_action_group(&act("table.export", false, false));
        let t_insert = dock_action_group(&act("table.insert", false, false));
        let t_undo = dock_action_group(&act("table.undo", false, false));
        let t_rollback = dock_action_group(&act("table.rollback", false, true));
        let t_commit = dock_action_group(&act("table.commit", true, false));

        assert_eq!(t_filter, t_export);
        assert_ne!(t_filter, t_insert);
        assert_ne!(t_insert, t_undo);
        assert_ne!(t_undo, t_commit);
        assert_eq!(t_rollback, t_commit);
    }

    /// 视觉刻度守卫：gpui-kit 按 16px rem 设计，`REM_BASE` 不得缩小；正文与控件刻度不得回退到旧的小字号。
    #[test]
    fn typography_scale_keeps_kit_rem_base_and_readable_sizes() {
        assert_eq!(REM_BASE, 16.0);
        assert_eq!(FONT_MD, 14.0);
        const {
            assert!(FONT_XS >= 11.0);
            assert!(FONT_SM >= 13.0);
            assert!(FONT_MONO >= FONT_MD);
            assert!(FONT_GRID >= FONT_SM);
            assert!(CONTROL_SM >= 24.0 && CONTROL_MD >= 32.0);
            assert!(ROW_TREE >= 26.0 && ROW_GRID >= 28.0);
        }
    }

    /// `xsmall` 档位在 rem=16 下为 12px/20px，属于被淘汰的过小档位；工具栏统一 `.small()`，表单使用默认尺寸。
    #[test]
    fn ui_crates_do_not_use_retired_xsmall_control_size() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut offenders = Vec::new();
        for krate in [
            "zql-ui-shell",
            "zql-ui-sql",
            "zql-ui-table",
            "zql-ui-mgmt",
            "zql-ui-workbench",
            "zql-app",
        ] {
            let mut stack = vec![root.join(krate).join("src")];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).expect("read src dir").flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "rs") {
                        let text = std::fs::read_to_string(&path).expect("read source");
                        let needle = [".x", "small()"].concat();
                        for (i, line) in text.lines().enumerate() {
                            if line.contains(&needle) {
                                offenders.push(format!("{}:{}", path.display(), i + 1));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "retired control size found:\n{}",
            offenders.join("\n")
        );
    }

    /// 等宽字体统一守卫：禁止在 UI crate 中硬编码通用 `"monospace"` 回退族，必须统一读取主题等宽字体或 `active_mono_font()`。
    #[test]
    fn ui_crates_do_not_hardcode_generic_monospace_font() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut offenders = Vec::new();
        let needle = ["font_family(\"", "monospace", "\")"].concat();
        for krate in [
            "zql-ui-shell",
            "zql-ui-sql",
            "zql-ui-table",
            "zql-ui-mgmt",
            "zql-ui-workbench",
            "zql-app",
        ] {
            let mut stack = vec![root.join(krate).join("src")];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).expect("read src dir").flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "rs") {
                        let text = std::fs::read_to_string(&path).expect("read source");
                        for (i, line) in text.lines().enumerate() {
                            if line.contains(&needle) {
                                offenders.push(format!("{}:{}", path.display(), i + 1));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "hardcoded generic monospace font found:\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn default_schema_resolution_prefers_explicit_then_url_db_then_dialect_and_skips_system() {
        // 1. Explicit default_schema wins and normalizes case against discovered schemas
        let mut pg = sample_profile(1, "pg-dev", Environment::Dev);
        pg.db_type = DbType::PostgreSql;
        pg.default_schema = Some("Analytics".into());
        assert_eq!(
            resolve_effective_default_schema(
                &pg,
                &["pg_catalog".into(), "analytics".into(), "public".into()]
            ),
            Some("analytics".into())
        );

        // 2. MySQL with empty default_schema extracts database name from JDBC URL instead of picking first alphabetical DB ("AAA")
        let mut mysql = sample_profile(2, "bip5", Environment::Dev);
        mysql.db_type = DbType::MySql;
        mysql.default_schema = None;
        mysql.jdbc_url = "jdbc:mysql://127.0.0.1:3306/i_fi_fi_qsjk_db?useUnicode=true".into();
        assert_eq!(
            resolve_configured_default_schema(&mysql).as_deref(),
            Some("i_fi_fi_qsjk_db")
        );
        assert_eq!(
            resolve_effective_default_schema(
                &mysql,
                &[
                    "AAA".into(),
                    "information_schema".into(),
                    "i_fi_fi_qsjk_db".into()
                ]
            ),
            Some("i_fi_fi_qsjk_db".into())
        );

        // 3. MySQL with neither default_schema nor URL db skips system schemas
        mysql.jdbc_url = "jdbc:mysql://127.0.0.1:3306/".into();
        assert_eq!(
            resolve_effective_default_schema(
                &mysql,
                &["information_schema".into(), "mysql".into(), "app_db".into()]
            ),
            Some("app_db".into())
        );

        // 4. PostgreSQL without default_schema defaults to `public` if present
        pg.default_schema = None;
        assert_eq!(
            resolve_effective_default_schema(
                &pg,
                &["aaa".into(), "pg_catalog".into(), "public".into()]
            ),
            Some("public".into())
        );
    }

    #[test]
    fn tab_connection_switch_is_independent_per_tab_and_leaves_sidebar_untouched() {
        let mut state = AppState::new_noop();
        let mut c1 = sample_profile(1, "conn-a", Environment::Dev);
        c1.default_schema = Some("schema_a".into());
        let mut c2 = sample_profile(2, "conn-b", Environment::Prod);
        c2.db_type = DbType::MySql;
        c2.default_schema = None;
        c2.jdbc_url = "jdbc:mysql://127.0.0.1:3306/db_b".into();
        state.connections = vec![c1, c2];
        state.active_connection_id = Some(1);
        state.explorer_schema = Some("schema_a".into());

        let t1 = DocumentTabId::Sql("sql-1".into());
        let t2 = DocumentTabId::Sql("sql-2".into());
        state.tabs.push(DocumentTab {
            id: t1.clone(),
            title: "查询 1".into(),
            connection_id: 1,
            execution_schema: Some("schema_a".into()),
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: t2.clone(),
            title: "查询 2".into(),
            connection_id: 1,
            execution_schema: Some("schema_a".into()),
            dirty: false,
            initial_sql: None,
        });
        state.active_tab_id = Some(t2.clone());

        // Switching t2 to connection 2 updates only t2 to conn 2 + its default schema `db_b`
        let ev = state
            .apply_set_tab_connection(&t2, 2, None)
            .expect("should emit SelectTabConnection");
        assert!(matches!(
            ev,
            WorkbenchEvent::SelectTabConnection {
                ref tab_id,
                connection_id: 2,
                ref schema,
            } if tab_id == &t2 && schema.as_deref() == Some("db_b")
        ));
        assert_eq!(state.tabs[0].connection_id, 1);
        assert_eq!(state.tabs[0].execution_schema.as_deref(), Some("schema_a"));
        assert_eq!(state.tabs[1].connection_id, 2);
        assert_eq!(state.tabs[1].execution_schema.as_deref(), Some("db_b"));
        // Sidebar browsing context remains completely decoupled
        assert_eq!(state.active_connection_id, Some(1));
        assert_eq!(state.explorer_schema.as_deref(), Some("schema_a"));
        // Execution connection follows active tab (t2 -> conn 2 PROD)
        assert_eq!(state.execution_connection().unwrap().id, 2);
        assert!(state.has_multiple_tab_connections());
    }

    #[test]
    fn workspace_tool_and_settings_partition_keeps_connections_diagnostics_and_audit_out_of_settings()
     {
        use zql_core::ManagementSection;
        assert_eq!(
            WorkspaceToolKind::from_section(ManagementSection::Connections),
            Some(WorkspaceToolKind::Connections)
        );
        assert_eq!(
            WorkspaceToolKind::from_section(ManagementSection::Sessions),
            Some(WorkspaceToolKind::Diagnostics)
        );
        assert_eq!(
            WorkspaceToolKind::from_section(ManagementSection::ServerInfo),
            Some(WorkspaceToolKind::Diagnostics)
        );
        assert_eq!(
            WorkspaceToolKind::from_section(ManagementSection::Pool),
            Some(WorkspaceToolKind::Diagnostics)
        );
        assert_eq!(
            WorkspaceToolKind::Diagnostics.sections(),
            &[
                ManagementSection::Sessions,
                ManagementSection::ServerInfo,
                ManagementSection::Pool,
            ]
        );
        assert_eq!(
            WorkspaceToolKind::from_section(ManagementSection::Audit),
            Some(WorkspaceToolKind::Audit)
        );
        assert!(WorkspaceToolKind::from_section(ManagementSection::Connections).is_some());
        assert!(WorkspaceToolKind::from_section(ManagementSection::DataSearch).is_some());
        assert!(WorkspaceToolKind::from_section(ManagementSection::SchemaDiff).is_some());
        assert!(WorkspaceToolKind::from_section(ManagementSection::Backups).is_some());
        assert!(WorkspaceToolKind::from_section(ManagementSection::Sessions).is_some());
        assert!(WorkspaceToolKind::from_section(ManagementSection::Pool).is_some());
        assert!(WorkspaceToolKind::from_section(ManagementSection::Mcp).is_none());
        assert_eq!(SettingsSection::ALL.len(), 7);
        assert!(SettingsSection::ALL.contains(&SettingsSection::SqlFormat));
        assert!(SettingsSection::ALL.contains(&SettingsSection::ConfigArchive));
        assert!(!DocumentTabId::Tool(WorkspaceToolKind::Connections).is_connection_scoped());
        assert!(!DocumentTabId::Tool(WorkspaceToolKind::Audit).is_connection_scoped());
        assert!(!DocumentTabId::Management.is_connection_scoped());
    }

    #[test]
    fn shortcut_override_conflict_detection_and_normalization_work() {
        let _lock = shortcuts::test_mode_lock();
        let mut overrides = std::collections::BTreeMap::new();
        assert_eq!(normalize_binding_str("Shift-Cmd-F"), "shift-cmd-f");
        let default_exec = effective_shortcut_raw("sql.execute", &overrides);
        assert!(find_shortcut_conflict("sql.format", &default_exec, &overrides).is_some());
        // TableUndo lives in `EditableTable` context, so it does not conflict with global context
        assert!(find_shortcut_conflict("table.undo", &default_exec, &overrides).is_none());
        overrides.insert("sql.format".into(), "cmd-alt-l".into());
        assert_eq!(
            effective_shortcut_raw("sql.format", &overrides),
            "alt-cmd-l"
        );
        assert!(find_shortcut_conflict("sql.execute", "alt-cmd-l", &overrides).is_some());
    }

    #[test]
    fn p0_editor_shortcuts_are_unique_customizable_and_conflict_checked() {
        let _lock = shortcuts::test_mode_lock();
        let empty = std::collections::BTreeMap::new();
        let mut seen = std::collections::HashMap::<(Option<&str>, String), &str>::new();
        for desc in ALL_SHORTCUT_DESCRIPTORS {
            let active = effective_shortcut_raw(desc.id, &empty);
            if active.is_empty() {
                continue;
            }
            assert_eq!(
                active,
                normalize_binding_str(&active),
                "effective default for {} must be canonical",
                desc.id
            );
            if let Some(prev) = seen.insert((desc.context, active.clone()), desc.id) {
                panic!(
                    "duplicate default shortcut `{active}` in context {:?} for `{prev}` and `{}`",
                    desc.context, desc.id
                );
            }
        }

        // Verify requested defaults and customizability
        for id in [
            "sql.toggle_comment",
            "sql.toggle_block_comment",
            "sql.find",
            "sql.find_replace",
            "sql.duplicate_line",
            "sql.delete_line",
            "sql.move_line_up",
            "sql.move_line_down",
            "sql.join_lines",
            "sql.toggle_case",
        ] {
            let desc = shortcut_descriptor(id).unwrap_or_else(|| panic!("missing descriptor {id}"));
            assert!(desc.customizable, "{id} must be customizable in Settings");
            assert_eq!(desc.category_kind, ShortcutCategory::SqlEditor);
        }
        assert_eq!(
            shortcut_descriptor("sql.find_replace")
                .unwrap()
                .default_macos,
            "alt-cmd-f"
        );
        assert_eq!(
            shortcut_descriptor("sql.duplicate_line")
                .unwrap()
                .default_macos,
            "shift-cmd-d"
        );
        assert_eq!(
            shortcut_descriptor("sql.toggle_comment")
                .unwrap()
                .default_macos,
            "cmd-/"
        );

        // Normalized default conflict detection catches `shift-cmd-f` vs `sql.format` (`cmd-shift-f`)
        let fmt_conflict = find_shortcut_conflict(
            "sql.find_replace",
            if cfg!(target_os = "macos") {
                "shift-cmd-f"
            } else {
                "ctrl-shift-f"
            },
            &empty,
        );
        assert_eq!(fmt_conflict.map(|d| d.id), Some("sql.format"));

        // Overriding find_replace frees old binding and registers the new one
        let mut custom = std::collections::BTreeMap::new();
        custom.insert("sql.find_replace".into(), "cmd-alt-r".into());
        assert_eq!(effective_shortcut_raw("sql.find_replace", &custom), "alt-cmd-r");
        assert!(find_shortcut_conflict("sql.duplicate_line", "alt-cmd-r", &custom).is_some());

        // Command palette exposes all P0 editing commands with trilingual searchability
        use zql_core::command_palette::filter_commands;
        use zql_core::i18n::Locale;
        let en_cmds = default_workbench_commands_for(true, Locale::En);
        assert!(
            filter_commands(&en_cmds, "批量注释", &[])
                .iter()
                .any(|c| c.command.id == "sql.toggle_comment")
        );
        assert!(
            filter_commands(&en_cmds, "replace", &[])
                .iter()
                .any(|c| c.command.id == "sql.find_replace")
        );
        assert!(
            filter_commands(&en_cmds, "复制行", &[])
                .iter()
                .any(|c| c.command.id == "sql.duplicate_line")
        );
    }

    #[test]
    fn export_dir_preference_persists_across_reload() {
        let dir = std::env::temp_dir().join(format!("zql-export-pref-{}", uuid::Uuid::new_v4()));
        let export_dir = dir.join("chosen_exports");
        std::fs::create_dir_all(&export_dir).unwrap();
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        state.last_export_dir = Some(export_dir.clone());
        state.persist_preferences();
        state.flush_preferences_sync();

        let reloaded = AppState::new_with_desktop_prefs_store(prefs_store);
        assert_eq!(reloaded.default_export_dir(), export_dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlay_priority_hierarchy_keeps_confirm_above_modals_and_below_popups() {
        const {
            assert!(OVERLAY_WORKSPACE_PRIORITY > 0);
            assert!(OVERLAY_ROOT_PRIORITY > OVERLAY_WORKSPACE_PRIORITY);
            assert!(OVERLAY_CONFIRM_PRIORITY > OVERLAY_ROOT_PRIORITY);
            // Must remain below gpui-kit POPUP_PRIORITY (100) and TOOLTIP_PRIORITY (200)
            // so Select/PopupMenu dropdowns and Tooltips inside modals never get occluded.
            assert!(OVERLAY_CONFIRM_PRIORITY < 100);
        }
    }

    #[test]
    fn unpinned_tabs_are_always_closable_even_when_single_sql_tab_remains() {
        assert!(can_close_tab(false));
        assert!(!can_close_tab(true));

        let mut state = AppState::new_noop();
        let sole_sql = DocumentTabId::Sql("sql-only".into());
        state.tabs.push(DocumentTab {
            id: sole_sql.clone(),
            title: "SQL 1".into(),
            connection_id: 1,
            execution_schema: None,
            dirty: false,
            initial_sql: Some("SELECT 1".into()),
        });
        state.active_tab_id = Some(sole_sql.clone());
        assert!(!state.is_tab_pinned(&sole_sql));
        assert!(can_close_tab(state.is_tab_pinned(&sole_sql)));

        let events = state.apply_close_tab(&sole_sql);
        assert!(state.tabs.is_empty());
        assert!(state.active_tab_id.is_none());
        assert_eq!(state.closed_tabs.len(), 1);
        assert_eq!(state.closed_tabs[0].id, sole_sql);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::CloseTab(id) if id == &sole_sql))
        );
    }

    #[test]
    fn connection_switchers_do_not_render_bracketed_db_monograms() {
        let header_src = include_str!("header.rs");
        assert!(
            !header_src.contains("db_type_monogram"),
            "header.rs connection menus must render product vector icons instead of monogram codes"
        );
        assert!(
            header_src.contains("connection_menu_item_for"),
            "header.rs connection menus must use icon-based connection_menu_item_for"
        );
    }

    /// 主题全量色槽同步守卫：序列化检测 `gpui-kit` `ThemeColor` 全部字段（140 个），
    /// 防止升级或改动时遗漏字段导致 shadcn 中性灰漏出。
    #[test]
    fn gpui_theme_colors_sync_covers_all_theme_color_fields_in_both_modes() {
        use gpui_kit::{Hsla, component::ThemeColor};

        let sentinel = Hsla {
            h: 0.31415,
            s: 0.27182,
            l: 0.61803,
            a: 0.777,
        };
        let sentinel_json = serde_json::to_value(sentinel).expect("serialize sentinel");
        let mut base_map = serde_json::to_value(ThemeColor::default())
            .expect("serialize default ThemeColor")
            .as_object()
            .expect("ThemeColor must serialize as object")
            .clone();
        assert!(
            base_map.len() >= 140,
            "expected at least 140 ThemeColor fields, got {}",
            base_map.len()
        );
        for v in base_map.values_mut() {
            *v = sentinel_json.clone();
        }
        let sentinel_colors: ThemeColor =
            serde_json::from_value(serde_json::Value::Object(base_map))
                .expect("deserialize sentinel ThemeColor");

        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let tokens = ThemeTokens::for_mode(mode);
            let mut colors = sentinel_colors;
            apply_theme_colors(&mut colors, &tokens);
            let after = serde_json::to_value(colors).expect("serialize synced ThemeColor");
            let missed: Vec<String> = after
                .as_object()
                .expect("object")
                .iter()
                .filter(|(_, val)| *val == &sentinel_json)
                .map(|(k, _)| k.clone())
                .collect();
            assert!(
                missed.is_empty(),
                "mode={mode:?} missed ThemeColor slots (would leak shadcn neutral defaults): {}",
                missed.join(", ")
            );
        }
    }

    /// 主题焦环与暗色 `input_background()` 校准守卫：
    /// 1. `theme.focus_ring` 必须为 `false`，避免 `.overflow_hidden()` 裁切 3px 外扩焦环；
    /// 2. 暗色 `input_background()` 必须保持克制的中性灰透明度（`a <= 0.22`），消除半透明灰雾；
    /// 3. `theme.rs` 不再保留冗余 `theme.tokens.*` 双写。
    #[test]
    fn gpui_theme_disables_outer_focus_ring_and_calibrates_dark_input_background() {
        use gpui_kit::component::{Theme, ThemeMode as GpuiThemeMode};

        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let tokens = ThemeTokens::for_mode(mode);
            let mut theme = Theme::default();
            theme.mode = match mode {
                ThemeMode::Light => GpuiThemeMode::Light,
                ThemeMode::Dark => GpuiThemeMode::Dark,
            };
            apply_gpui_theme_state(&mut theme, &tokens, None, FONT_MONO);
            assert!(
                !theme.focus_ring,
                "mode={mode:?} theme.focus_ring must be false so overflow_hidden containers never clip focus rings"
            );
            assert_eq!(theme.font_size, gpui_kit::px(REM_BASE));
            if mode.is_dark() {
                let dark_bg = theme.input_background();
                assert!(
                    dark_bg.a > 0.0 && dark_bg.a <= 0.22,
                    "dark input_background() alpha should stay subtle (<= 0.22), got {}",
                    dark_bg.a
                );
            } else {
                assert_eq!(
                    theme.input_background(),
                    ThemeTokens::color(tokens.surface_raised)
                );
            }
        }

        let theme_src = include_str!("theme.rs");
        let has_tokens_write = theme_src.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("//") && trimmed.contains("theme.tokens.")
        });
        assert!(
            !has_tokens_write,
            "theme.rs should not duplicate theme.tokens.* writes; Theme::update reconciles them from theme.colors"
        );
    }

    /// 禁止链式双 `.border_color()` 覆盖守卫（覆盖全仓 5 个 UI crate）：GPUI 单元素仅保存一个
    /// `border_color`，连续调用 `.border_color(a)...border_color(b)` 会把四边全染成后者的颜色。
    #[test]
    fn ui_crates_do_not_chain_duplicate_border_color_calls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut offenders = Vec::new();
        for krate in [
            "zql-ui-shell",
            "zql-ui-sql",
            "zql-ui-table",
            "zql-ui-mgmt",
            "zql-ui-workbench",
            "zql-app",
        ] {
            let mut stack = vec![root.join(krate).join("src")];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).expect("read src dir").flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "rs") {
                        let text = std::fs::read_to_string(&path).expect("read source");
                        let lines: Vec<&str> = text.lines().collect();
                        for (i, line) in lines.iter().enumerate() {
                            if !line.contains(".border_color(") {
                                continue;
                            }
                            // Inspect up to 4 following lines in the same builder chain.
                            for next in lines.iter().skip(i + 1).take(4) {
                                let trimmed = next.trim();
                                if trimmed.contains(".child(")
                                    || trimmed.contains(".children(")
                                    || trimmed.contains(".hover(")
                                    || trimmed.contains(".active(")
                                    || trimmed.contains(".group_hover(")
                                    || trimmed.contains(".when(")
                                    || trimmed.contains("div()")
                                    || trimmed.starts_with('}')
                                    || trimmed.starts_with("//")
                                {
                                    break;
                                }
                                if trimmed.contains(".border_color(") {
                                    offenders.push(format!("{}:{}", path.display(), i + 1));
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "chained duplicate .border_color() found (use an absolute inner rail instead):\n{}",
            offenders.join("\n")
        );
    }

    /// 全仓单轨浮层与统一规范控件守卫：
    /// 1. 严禁引入 `open_dialog(` / `open_sheet_at(` / `open_alert_dialog(`（防止与单轨
    ///    `window_overlay` 及 `TypedConfirmationModal` 安全门禁产生 z-order/焦点死锁）；
    /// 2. 禁止回流已淘汰的旧壳层原语（`segmented_text_item(`、`segmented_icon_item(`、旧裸
    ///    `icon_button(`；业务代码一律用 `SegmentedControl` 与 `zql_icon_button`/`zql_tool_button`）。
    #[test]
    fn ui_crates_enforce_single_track_window_overlay_and_canonical_controls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden_overlay = [
            ["open_", "dialog("].concat(),
            ["open_", "sheet_at("].concat(),
            ["open_", "alert_dialog("].concat(),
        ];
        let forbidden_retired = [
            ["segmented_", "text_item("].concat(),
            ["segmented_", "icon_item("].concat(),
        ];
        let legacy_icon_btn = ["icon_", "button("].concat();
        let canonical_icon_btn = ["zql_icon_", "button("].concat();
        let mut offenders = Vec::new();

        for krate in [
            "zql-ui-shell",
            "zql-ui-sql",
            "zql-ui-table",
            "zql-ui-mgmt",
            "zql-ui-workbench",
            "zql-app",
        ] {
            let mut stack = vec![root.join(krate).join("src")];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).expect("read src dir").flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "rs") {
                        let text = std::fs::read_to_string(&path).expect("read source");
                        // Strip `#[cfg(test)]` / `#[cfg(all(test, ...))]` tail so guard tests referencing forbidden needles don't self-match.
                        let test_split_pos = text
                            .find("#[cfg(test)]")
                            .into_iter()
                            .chain(text.find("#[cfg(all(test,"))
                            .min()
                            .unwrap_or(text.len());
                        let prod_text = &text[..test_split_pos];
                        for (i, line) in prod_text.lines().enumerate() {
                            let trimmed = line.trim();
                            if trimmed.starts_with("//") {
                                continue;
                            }
                            for pat in forbidden_overlay.iter().chain(forbidden_retired.iter()) {
                                if line.contains(pat.as_str()) {
                                    offenders.push(format!(
                                        "{}:{}: forbidden `{pat}`",
                                        path.display(),
                                        i + 1
                                    ));
                                }
                            }
                            if line.contains(legacy_icon_btn.as_str())
                                && !line.contains(canonical_icon_btn.as_str())
                            {
                                offenders.push(format!(
                                    "{}:{}: retired `{legacy_icon_btn}` (use `zql_icon_button`)",
                                    path.display(),
                                    i + 1
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "single-track overlay or canonical control guard violations:\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn blend_over_and_shared_layout_and_conflict_helpers_behave_cleanly() {
        let dark = ThemeTokens::dark();
        let blended = ThemeTokens::blend_over(dark.primary, 0.16, dark.panel);
        assert_eq!(blended.a, 1.0);
        assert_ne!(blended, ThemeTokens::color(dark.surface_active));

        let light = ThemeTokens::light();
        assert_ne!(
            control_well_bg(&light),
            ThemeTokens::color(light.surface_subtle)
        );
        assert_ne!(
            control_well_bg(&dark),
            ThemeTokens::color(dark.surface_subtle)
        );
        assert_eq!(format_byte_size(0), "0 B");
        assert_eq!(format_byte_size(2048), "2.0 KB");
        assert_eq!(format_byte_size(5 * 1024 * 1024), "5.0 MB");

        use zql_core::CellValue;
        let orig = CellValue::String("a".into());
        let same = CellValue::String("a".into());
        let mine = CellValue::String("b".into());
        let other = CellValue::String("c".into());
        assert_eq!(
            classify_conflict_column(&orig, &same, Some(&same)),
            ConflictColumnKind::Unchanged
        );
        assert_eq!(
            classify_conflict_column(&orig, &mine, Some(&same)),
            ConflictColumnKind::MineOnly
        );
        assert_eq!(
            classify_conflict_column(&orig, &same, Some(&other)),
            ConflictColumnKind::RemoteOnly
        );
        assert_eq!(
            classify_conflict_column(&orig, &mine, Some(&other)),
            ConflictColumnKind::TrueConflict
        );
        assert_eq!(
            classify_conflict_column(&orig, &mine, Some(&mine)),
            ConflictColumnKind::Unchanged
        );
        assert_eq!(
            classify_conflict_column(&orig, &mine, None),
            ConflictColumnKind::TrueConflict
        );
        assert_eq!(
            classify_conflict_column(&orig, &same, None),
            ConflictColumnKind::RemoteOnly
        );
    }

    #[test]
    fn connection_select_options_locale_tracks_default_placeholder_without_clobbering_custom() {
        use zql_core::i18n::Locale;

        let conns: Vec<ConnectionProfile> = Vec::new();
        let opts_en = ConnectionSelectOptions::new_for(None, &conns, Locale::En);
        assert_eq!(opts_en.locale, Locale::En);
        assert_eq!(opts_en.placeholder.as_ref(), "Select a database connection");

        let opts_switched =
            ConnectionSelectOptions::new_for(None, &conns, Locale::ZhCn).locale(Locale::ZhTw);
        assert_eq!(opts_switched.locale, Locale::ZhTw);
        assert_eq!(opts_switched.placeholder.as_ref(), "請選擇資料庫連線");

        let opts_custom = ConnectionSelectOptions::new_for(None, &conns, Locale::ZhCn)
            .placeholder("Custom Picker")
            .locale(Locale::En);
        assert_eq!(opts_custom.locale, Locale::En);
        assert_eq!(opts_custom.placeholder.as_ref(), "Custom Picker");
    }

    #[test]
    fn startup_locale_resolution_priority_and_non_zh_en_fallback() {
        use zql_core::i18n::{LanguagePreference, Locale};

        // 1. ZQL_LANG wins over persisted preference and OS locale
        assert_eq!(
            resolve_startup_locale(Some("zh-TW"), LanguagePreference::ZhCn, Locale::En),
            Locale::ZhTw
        );
        assert_eq!(
            resolve_startup_locale(Some("en_US.UTF-8"), LanguagePreference::ZhTw, Locale::ZhCn),
            Locale::En
        );

        // 2. Invalid/empty ZQL_LANG falls through to explicit persisted preference
        assert_eq!(
            resolve_startup_locale(Some(""), LanguagePreference::ZhTw, Locale::En),
            Locale::ZhTw
        );
        assert_eq!(
            resolve_startup_locale(Some("ja-JP"), LanguagePreference::ZhCn, Locale::En),
            Locale::ZhCn
        );

        // 3. System preference delegates to OS-detected system_locale (non-zh/en falls back to En)
        assert_eq!(
            resolve_startup_locale(None, LanguagePreference::System, Locale::ZhTw),
            Locale::ZhTw
        );
        let non_zh_en_system = Locale::resolve_system_tags(["ja-JP", "fr-FR"]);
        assert_eq!(non_zh_en_system, Locale::En);
        assert_eq!(
            resolve_startup_locale(None, LanguagePreference::System, non_zh_en_system),
            Locale::En
        );
    }

    #[test]
    fn app_state_language_preference_hot_switch_updates_status_tabs_and_persists() {
        use zql_core::i18n::{LanguagePreference, Locale};

        let dir = std::env::temp_dir().join(format!("zql-shell-lang-{}", uuid::Uuid::new_v4()));
        let prefs_store = PreferencesStore::new(dir.join("preferences.json"));
        let mut prefs = prefs_store.load().unwrap_or_default();
        prefs.language = "zh-CN".into();
        prefs_store.save(&prefs).unwrap();

        let mut state = AppState::new_with_desktop_prefs_store(prefs_store.clone());
        assert_eq!(state.locale(), Locale::ZhCn);
        assert_eq!(state.language_preference(), LanguagePreference::ZhCn);
        assert_eq!(state.status.text, "就绪");

        state.tabs.push(DocumentTab {
            id: DocumentTabId::Management,
            title: i18n::ShellMsg::SettingsTitle.get(Locale::ZhCn).into(),
            connection_id: 0,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: DocumentTabId::Tool(WorkspaceToolKind::Connections),
            title: WorkspaceToolKind::Connections
                .label_for(Locale::ZhCn)
                .into(),
            connection_id: 0,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        });

        // Switch to zh-TW: updates locale, ready status, tab titles, and persists
        let (changed, locale_changed) = state.apply_language_preference(LanguagePreference::ZhTw);
        assert!(changed);
        assert_eq!(locale_changed, Some(Locale::ZhTw));
        assert_eq!(state.locale(), Locale::ZhTw);
        assert_eq!(state.language_preference(), LanguagePreference::ZhTw);
        assert_eq!(state.status.text, "就緒");
        assert_eq!(state.tabs[0].title, "系統設定");
        assert_eq!(state.tabs[1].title, "連線管理");
        state.flush_preferences_sync();
        assert_eq!(prefs_store.load().unwrap().language, "zh-TW");

        // Switch to en
        let (changed, locale_changed) = state.apply_language_preference(LanguagePreference::En);
        assert!(changed);
        assert_eq!(locale_changed, Some(Locale::En));
        assert_eq!(state.locale(), Locale::En);
        assert_eq!(state.status.text, "Ready");
        assert_eq!(state.tabs[0].title, "Settings");
        assert_eq!(state.tabs[1].title, "Connections");

        // Repeating the same preference is a no-op
        let (changed, locale_changed) = state.apply_language_preference(LanguagePreference::En);
        assert!(!changed);
        assert_eq!(locale_changed, None);

        // Switching to System resolves to cached system_locale
        let sys_loc = state.system_locale();
        let (changed, locale_changed) = state.apply_language_preference(LanguagePreference::System);
        assert!(changed);
        assert_eq!(state.locale(), sys_loc);
        assert_eq!(state.language_preference(), LanguagePreference::System);
        if sys_loc != Locale::En {
            assert_eq!(locale_changed, Some(sys_loc));
        } else {
            assert_eq!(locale_changed, None);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explorer_watch_fingerprint_and_tree_cache_key_track_locale() {
        use zql_core::i18n::{LanguagePreference, Locale};

        let mut state = AppState::new_noop();
        let _ = state.apply_language_preference(LanguagePreference::ZhCn);
        let fp_cn = ResourceExplorerView::compute_watch_fingerprint(&state);
        let key_cn = ResourceExplorerView::build_tree_cache_key(&state, 1, &None, "", false, 0);
        assert_eq!(fp_cn.locale, Locale::ZhCn);
        assert_eq!(key_cn.locale, Locale::ZhCn);

        let _ = state.apply_language_preference(LanguagePreference::ZhTw);
        let fp_tw = ResourceExplorerView::compute_watch_fingerprint(&state);
        let key_tw = ResourceExplorerView::build_tree_cache_key(&state, 1, &None, "", false, 0);
        assert_ne!(fp_cn, fp_tw);
        assert_ne!(key_cn, key_tw);
        assert_eq!(fp_tw.locale, Locale::ZhTw);
        assert_eq!(key_tw.locale, Locale::ZhTw);

        let _ = state.apply_language_preference(LanguagePreference::En);
        let fp_en = ResourceExplorerView::compute_watch_fingerprint(&state);
        let key_en = ResourceExplorerView::build_tree_cache_key(&state, 1, &None, "", false, 0);
        assert_ne!(fp_tw, fp_en);
        assert_ne!(key_tw, key_en);
        assert_eq!(fp_en.locale, Locale::En);
        assert_eq!(key_en.locale, Locale::En);
    }

    #[test]
    fn dock_badge_tone_resolves_accent_without_chinese_substrings() {
        let tokens = ThemeTokens::light();
        assert_eq!(
            resolve_dock_badge_accent(DockBadgeTone::Running, "Running 1.2s", &tokens),
            tokens.primary
        );
        assert_eq!(
            resolve_dock_badge_accent(DockBadgeTone::Warning, "Tx (2)", &tokens),
            tokens.warning
        );
        assert_eq!(
            resolve_dock_badge_accent(DockBadgeTone::Danger, "Locked", &tokens),
            tokens.danger
        );
        // Legacy spinner glyph keeps primary running accent on Default tone
        assert_eq!(
            resolve_dock_badge_accent(DockBadgeTone::Default, "⟳ 0.4s", &tokens),
            tokens.primary
        );
        // Chinese substring "运行中" must NOT be relied upon on Default tone
        assert_eq!(
            resolve_dock_badge_accent(DockBadgeTone::Default, "运行中 0.4s", &tokens),
            tokens.warning
        );
    }

    #[test]
    fn esc_fallback_binding_is_ordered_before_preserved_and_custom_bindings_after() {
        use crate::shortcuts::{is_fallback_shortcut, merge_binding_layers};

        let fallback_ids: Vec<&str> = ALL_SHORTCUT_DESCRIPTORS
            .iter()
            .filter(|d| is_fallback_shortcut(d))
            .map(|d| d.id)
            .collect();
        assert_eq!(fallback_ids, vec!["view.close_modal"]);

        let shell_ids: Vec<&str> = ALL_SHORTCUT_DESCRIPTORS
            .iter()
            .filter(|d| !is_fallback_shortcut(d))
            .map(|d| d.id)
            .collect();
        assert!(shell_ids.contains(&"sql.execute"));
        assert!(shell_ids.contains(&"view.settings"));
        assert!(!shell_ids.contains(&"view.close_modal"));

        // Layer ordering: fallback (CloseModal Esc) < preserved (gpui-component Select/PopupMenu Esc) < shell
        let ordered = merge_binding_layers(
            vec!["zql_shell::CloseModal"],
            vec!["gpui_component::Cancel", "zql_app::Quit"],
            vec!["zql_shell::ExecuteSql", "zql_shell::OpenManagementCenter"],
        );
        let idx_close_modal = ordered
            .iter()
            .position(|x| *x == "zql_shell::CloseModal")
            .unwrap();
        let idx_popup_cancel = ordered
            .iter()
            .position(|x| *x == "gpui_component::Cancel")
            .unwrap();
        let idx_execute = ordered
            .iter()
            .position(|x| *x == "zql_shell::ExecuteSql")
            .unwrap();
        assert!(idx_close_modal < idx_popup_cancel);
        assert!(idx_popup_cancel < idx_execute);
    }

    #[test]
    fn trilingual_commands_and_status_formats_keep_compact_english_and_bilingual_search() {
        use zql_core::command_palette::filter_commands;
        use zql_core::i18n::Locale;

        // Compact English status bar formatting
        assert_eq!(
            i18n::status_bar::format_cursor_position(1, 1, 5, Locale::En),
            "Ln 1, Col 1 (Sel 5)"
        );
        assert_eq!(
            i18n::status_bar::format_cursor_position(12, 8, 0, Locale::En),
            "Ln 12, Col 8"
        );
        assert_eq!(
            i18n::status_bar::format_active_tx_badge(3, None, Locale::En),
            "Tx · 3"
        );
        assert_eq!(
            i18n::status_bar::format_active_tx_badge(3, Some("public"), Locale::En),
            "Tx · 3 (public)"
        );

        // Bilingual/trilingual search keywords work when UI is in English
        let en_cmds = default_workbench_commands_for(true, Locale::En);
        assert!(
            filter_commands(&en_cmds, "格式化", &[])
                .iter()
                .any(|c| c.command.id == "sql.format")
        );
        assert!(
            filter_commands(&en_cmds, "稽核", &[])
                .iter()
                .any(|c| c.command.id == "mgmt.audit")
        );
        assert!(
            filter_commands(&en_cmds, "format", &[])
                .iter()
                .any(|c| c.command.id == "sql.format")
        );

        // Localized shortcut descriptors (used dynamically by Shortcuts Guide & Settings) work across all 3 locales
        for &loc in Locale::ALL {
            assert!(!ALL_SHORTCUT_DESCRIPTORS.is_empty());
            for desc in ALL_SHORTCUT_DESCRIPTORS {
                assert!(!desc.category_for(loc).is_empty());
                assert!(!desc.label_for(loc).is_empty());
                if loc == Locale::En {
                    assert!(!zql_core::i18n::contains_cjk(desc.category_for(loc)));
                    assert!(!zql_core::i18n::contains_cjk(desc.label_for(loc)));
                }
            }
            for section in SettingsSection::ALL {
                assert!(!section.label_for(loc).is_empty());
                assert!(!section.subtitle_for(loc).is_empty());
                if loc == Locale::En {
                    assert!(!zql_core::i18n::contains_cjk(section.label_for(loc)));
                    assert!(!zql_core::i18n::contains_cjk(section.subtitle_for(loc)));
                }
            }
            for kind in ExplorerObjectKind::ALL {
                assert!(!kind.label_for(loc).is_empty());
                if loc == Locale::En {
                    assert!(!zql_core::i18n::contains_cjk(kind.label_for(loc)));
                }
            }
        }
    }

    #[test]
    fn explorer_width_transient_updates_memory_only_until_commit_or_drop() {
        let dir = std::env::temp_dir().join(format!("zql-width-trans-{}", uuid::Uuid::new_v4()));
        let store = PreferencesStore::new(dir.join("preferences.json"));
        {
            let mut state = AppState::new_with_desktop_prefs_store(store.clone());
            state.persist_preferences();
            state.flush_preferences_sync();
            assert_eq!(store.load().unwrap().explorer_width, 252.0);

            assert!(state.apply_explorer_width_transient(340.0));
            assert_eq!(state.explorer_width, 340.0);
            // Must NOT touch disk during mouse-move drag
            assert_eq!(store.load().unwrap().explorer_width, 252.0);

            // Same value is a no-op; non-finite is ignored; out-of-range clamps cleanly
            assert!(!state.apply_explorer_width_transient(340.0));
            assert!(!state.apply_explorer_width_transient(f32::NAN));
            assert!(state.apply_explorer_width_transient(999.0));
            assert_eq!(state.explorer_width, 560.0);
            assert_eq!(store.load().unwrap().explorer_width, 252.0);

            // Commit writes once to disk
            state.commit_explorer_width();
            state.flush_preferences_sync();
            assert_eq!(store.load().unwrap().explorer_width, 560.0);

            // Uncommitted transient change before Drop is safely flushed on Drop
            assert!(state.apply_explorer_width_transient(310.0));
            assert_eq!(store.load().unwrap().explorer_width, 560.0);
        }
        assert_eq!(store.load().unwrap().explorer_width, 310.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cell_viewer_cache_precomputes_metrics_and_matches_dimension_formula() {
        use crate::modals::CellViewerCachedContent;
        use std::time::Duration;
        use zql_client::time::Instant;

        // 1. JSON payload precomputes pretty text, line count, char count, and caches dimensions
        let json_req = CellViewerRequest {
            row_num: 1,
            col_label: "payload".into(),
            raw_text: r#"{"user":"张三","roles":["admin","dba"],"active":true}"#.into(),
            is_null: false,
        };
        let mut cached = CellViewerCachedContent::from_request(&json_req);
        assert!(cached.is_json);
        assert_eq!(cached.raw_char_count, json_req.raw_text.chars().count());
        assert!(cached.metrics.raw_lines > 1);
        assert_eq!(
            cached.dimensions(true, 1280.0, 800.0),
            compute_cell_viewer_dimensions(cached.displayed_text.as_str(), true, 1280.0, 800.0)
        );
        assert_eq!(
            cached.dimensions(false, 720.0, 500.0),
            compute_cell_viewer_dimensions(cached.displayed_text.as_str(), false, 720.0, 500.0)
        );

        // 2. Large (4 MiB) payload precomputes quickly and subsequent dimension lookups are O(1)
        let big = "a".repeat(4 * 1024 * 1024);
        let big_req = CellViewerRequest {
            row_num: 2,
            col_label: "blob_text".into(),
            raw_text: big,
            is_null: false,
        };
        let mut big_cached = CellViewerCachedContent::from_request(&big_req);
        assert!(!big_cached.is_json);
        assert_eq!(big_cached.raw_char_count, 4 * 1024 * 1024);
        assert_eq!(big_cached.metrics.raw_lines, 1);

        let start = Instant::now();
        for _ in 0..1_000 {
            let (w, h) = big_cached.dimensions(true, 1440.0, 900.0);
            assert_eq!(w, MODAL_WIDE_WIDTH);
            assert_eq!(h, 720.0);
        }
        assert!(
            start.elapsed() < Duration::from_millis(50),
            "cached dimension lookups must be O(1)"
        );
        // Unwrapped single long line keeps minimum height (not saturated height)
        let (_, unwrapped_h) = big_cached.dimensions(false, 1440.0, 900.0);
        assert_eq!(unwrapped_h, 220.0);
    }

    #[test]
    fn command_palette_grouped_display_order_aligns_keyboard_navigation() {
        use crate::palettes::grouped_display_commands;
        use zql_core::command_palette::{PaletteCommand, filter_commands, move_command_selection};

        let cmds = vec![
            PaletteCommand {
                id: "sql.a".into(),
                title: "alpha".into(),
                section: "SQL".into(),
                keywords: None,
                hint: None,
                disabled_reason: None,
            },
            PaletteCommand {
                id: "view.b".into(),
                title: "alpha view".into(),
                section: "View".into(),
                keywords: None,
                hint: None,
                disabled_reason: None,
            },
            PaletteCommand {
                id: "sql.c".into(),
                title: "my alpha sql".into(),
                section: "SQL".into(),
                keywords: None,
                hint: None,
                disabled_reason: None,
            },
            PaletteCommand {
                id: "sql.disabled".into(),
                title: "alpha disabled".into(),
                section: "SQL".into(),
                keywords: None,
                hint: None,
                disabled_reason: Some("disabled".into()),
            },
        ];

        // `filter_commands` interleaves SQL -> View -> SQL -> SQL(disabled)
        let scored = filter_commands(&cmds, "alpha", &[]);
        let raw_ids: Vec<&str> = scored.iter().map(|s| s.command.id.as_str()).collect();
        assert_eq!(raw_ids, vec!["sql.a", "view.b", "sql.c", "sql.disabled"]);

        // Grouped visual order puts all SQL items together BEFORE View!
        let (groups, visual_flat) = grouped_display_commands(&scored);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].section, "SQL");
        assert_eq!(groups[1].section, "View");
        let visual_ids: Vec<&str> = visual_flat.iter().map(|s| s.command.id.as_str()).collect();
        assert_eq!(visual_ids, vec!["sql.a", "sql.c", "sql.disabled", "view.b"]);

        // Down arrow walks strictly top-to-bottom across groups, skipping disabled items
        let i0 = move_command_selection(None, 1, &visual_flat);
        assert_eq!(i0, Some(0));
        assert_eq!(visual_flat[i0.unwrap()].command.id, "sql.a");
        let i1 = move_command_selection(i0, 1, &visual_flat);
        assert_eq!(i1, Some(1));
        assert_eq!(visual_flat[i1.unwrap()].command.id, "sql.c");
        let i2 = move_command_selection(i1, 1, &visual_flat);
        assert_eq!(i2, Some(3)); // skipped index 2 (sql.disabled)
        assert_eq!(visual_flat[i2.unwrap()].command.id, "view.b");
        let i3 = move_command_selection(i2, -1, &visual_flat);
        assert_eq!(i3, Some(1)); // Up skips disabled back to sql.c
    }

    #[test]
    fn typed_confirmation_unique_instance_ids_and_three_state_validation() {
        let prompt = ConfirmationPrompt::Production {
            connection_name: "prod-orders".into(),
            action_label: "执行 SQL".into(),
            detail: None,
        };
        let (tx1, _rx1) = confirmation_oneshot::channel();
        let (tx2, _rx2) = confirmation_oneshot::channel();
        let p1 = PendingConfirmation::new(prompt.clone(), tx1);
        let p2 = PendingConfirmation::new(prompt.clone(), tx2);
        assert!(p2.id > p1.id);
        assert_ne!(
            TypedConfirmationModal::prompt_key(&p1),
            TypedConfirmationModal::prompt_key(&p2)
        );

        assert_eq!(
            evaluate_confirmation_input(&prompt, ""),
            TypedConfirmInputState::Empty
        );
        assert_eq!(
            evaluate_confirmation_input(&prompt, "   \n\t "),
            TypedConfirmInputState::Empty
        );
        assert_eq!(
            evaluate_confirmation_input(&prompt, "prod-order"),
            TypedConfirmInputState::Mismatch
        );
        assert_eq!(
            evaluate_confirmation_input(&prompt, "PROD-ORDERS"),
            TypedConfirmInputState::Mismatch
        );
        assert_eq!(
            evaluate_confirmation_input(&prompt, "  prod-orders  "),
            TypedConfirmInputState::Matched
        );
    }

    #[test]
    fn explorer_preview_select_quotes_identifiers_and_adapts_limit_for_all_dialects() {
        assert_eq!(
            build_explorer_preview_select(
                Some(DbType::PostgreSql),
                Some("my\"sc"),
                "order items",
                100
            ),
            "SELECT * FROM \"my\"\"sc\".\"order items\"\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::MySql), Some("app`db"), "user`tbl", 100),
            "SELECT * FROM `app``db`.`user``tbl`\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::MariaDb), Some("shop"), "orders", 100),
            "SELECT * FROM `shop`.`orders`\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::OceanBaseMySql), Some("ob"), "t1", 100),
            "SELECT * FROM `ob`.`t1`\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(
                Some(DbType::ClickHouse),
                Some("analytics"),
                "events",
                100
            ),
            "SELECT * FROM `analytics`.`events`\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(
                Some(DbType::SqlServer),
                Some("dbo"),
                "Order]Details",
                100
            ),
            "SELECT TOP 100 * FROM [dbo].[Order]]Details];\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::Oracle), Some("HR"), "EMPLOYEES", 100),
            "SELECT * FROM \"HR\".\"EMPLOYEES\"\nFETCH FIRST 100 ROWS ONLY;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::OceanBaseOracle), Some("HR"), "EMP", 100),
            "SELECT * FROM \"HR\".\"EMP\"\nFETCH FIRST 100 ROWS ONLY;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::Dameng), Some("SYSDBA"), "T_ORDER", 100),
            "SELECT * FROM \"SYSDBA\".\"T_ORDER\"\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::Sqlite), None, "select", 100),
            "SELECT * FROM \"select\"\nLIMIT 100;\n"
        );
        assert_eq!(
            build_explorer_preview_select(Some(DbType::H2), Some("   "), "USERS", 100),
            "SELECT * FROM \"USERS\"\nLIMIT 100;\n"
        );
    }

    #[test]
    fn overlay_dimensions_preserve_wide_targets_and_clamp_narrow_viewports() {
        // Wide screen preserves design-tier widths
        assert_eq!(
            clamp_modal_width(MODAL_FORM_WIDTH, 1280.0),
            MODAL_FORM_WIDTH
        );
        assert_eq!(
            clamp_modal_width(MODAL_WIDE_WIDTH, 1280.0),
            MODAL_WIDE_WIDTH
        );
        assert_eq!(
            clamp_drawer_width(DRAWER_FORM_WIDTH, 1280.0),
            DRAWER_FORM_WIDTH
        );
        assert_eq!(
            clamp_drawer_width(DRAWER_BROWSE_WIDTH, 1280.0),
            DRAWER_BROWSE_WIDTH
        );

        // Narrow viewports clamp cleanly within viewport bounds
        assert_eq!(clamp_modal_width(MODAL_WIDE_WIDTH, 720.0), 720.0 - 48.0);
        assert_eq!(clamp_drawer_width(DRAWER_BROWSE_WIDTH, 600.0), 600.0 - 32.0);
        assert_eq!(clamp_modal_height(620.0, 500.0), 500.0 - 48.0);

        // Ultra-narrow viewport never overflows or produces negative sizes
        let tiny_w = clamp_modal_width(MODAL_WIDE_WIDTH, 320.0);
        assert!(tiny_w > 0.0 && tiny_w <= 320.0);
        let tiny_dw = clamp_drawer_width(DRAWER_BROWSE_WIDTH, 320.0);
        assert!(tiny_dw > 0.0 && tiny_dw <= 320.0);
    }

    #[test]
    fn app_state_blocking_overlay_and_running_guards_are_idempotent() {
        let mut state = AppState::new_noop();
        assert!(!state.has_blocking_overlay());
        assert!(!state.has_modal_blocking_palettes());

        // Palettes block workspace actions, but don't block palette-to-palette toggling
        state.command_palette_open = true;
        assert!(state.has_blocking_overlay());
        assert!(!state.has_modal_blocking_palettes());
        state.command_palette_open = false;

        // Local modals are keyed & idempotent
        assert!(state.set_local_modal_active("sql-params:t1", true));
        assert!(!state.set_local_modal_active("sql-params:t1", true));
        assert_eq!(state.active_local_modal_count(), 1);
        assert!(state.has_blocking_overlay());
        assert!(state.has_modal_blocking_palettes());

        assert!(state.set_local_modal_active("sql-export:t1", true));
        assert!(state.set_local_modal_active("table-lifecycle:t2", true));
        assert_eq!(state.clear_local_modals_with_prefix("sql-"), 2);
        assert_eq!(state.active_local_modal_count(), 1);
        state.clear_local_modals();
        assert!(!state.has_blocking_overlay());

        // Running close/quit guards for CommandWindow & RoutineInvoke
        let cmd_id = DocumentTabId::CommandWindow("cmd-1".into());
        assert!(!state.has_any_running_guard());
        assert!(state.set_tab_running_guard(&cmd_id, "command_window", true));
        assert!(!state.set_tab_running_guard(&cmd_id, "command_window", true));
        assert!(state.is_tab_running_guarded(&cmd_id));
        assert_eq!(state.running_guarded_tab_count([&cmd_id]), 1);
        assert!(state.has_any_running_guard());

        assert!(state.set_global_running_guard("routine:42", true));
        assert_eq!(state.global_running_guard_count(), 1);
        assert!(state.set_tab_running_guard(&cmd_id, "command_window", false));
        assert!(!state.is_tab_running_guarded(&cmd_id));
        assert!(state.has_any_running_guard());
        assert!(state.set_global_running_guard("routine:42", false));
        assert!(!state.has_any_running_guard());
    }

    #[test]
    fn close_tab_prefers_same_connection_neighbor_clears_cursor_tx_and_resets_status() {
        let mut state = AppState::new_noop();
        let c1_sql = DocumentTabId::Sql("c1-sql".into());
        let c1_tbl = DocumentTabId::TableData {
            connection_id: 1,
            schema: Some("public".into()),
            table: "users".into(),
        };
        let c2_sql = DocumentTabId::Sql("c2-sql".into());
        state.tabs = vec![
            DocumentTab {
                id: c1_sql.clone(),
                title: "SQL 1".into(),
                connection_id: 1,
                execution_schema: Some("public".into()),
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: c1_tbl.clone(),
                title: "users".into(),
                connection_id: 1,
                execution_schema: Some("public".into()),
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: c2_sql.clone(),
                title: "SQL 2".into(),
                connection_id: 2,
                execution_schema: Some("prod".into()),
                dirty: false,
                initial_sql: None,
            },
        ];
        state.active_tab_id = Some(c1_tbl.clone());
        state.editor_cursor = Some(EditorCursorStatus {
            line: 4,
            column: 9,
            selected_chars: 0,
            statement_count: 1,
        });
        state.active_tx_badge = Some(ActiveTxStatus {
            connection_id: 1,
            statement_count: 2,
            schema_name: Some("public".into()),
        });
        assert!(state.apply_set_tab_status(
            &c1_tbl,
            zql_core::WorkspaceStatus {
                kind: zql_core::StatusKind::Success,
                text: "Loaded 500 rows".into(),
                detail: None,
            }
        ));
        assert_eq!(state.status.text, "Loaded 500 rows");

        // Closing c1_tbl (index 1) prefers same-connection neighbor c1_sql (index 0) over c2_sql (index 2)!
        let events = state.apply_close_tab(&c1_tbl);
        assert_eq!(state.active_tab_id.as_ref(), Some(&c1_sql));
        assert!(state.editor_cursor.is_none());
        assert!(state.active_tx_badge.is_none());
        assert_eq!(state.status.text, state.default_ready_status().text);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::ActivateTab(id) if id == &c1_sql))
        );

        // Save per-tab status on c1_sql while c1_sql is active, and on c2_sql while c2_sql is inactive
        assert!(state.apply_set_tab_status(
            &c1_sql,
            zql_core::WorkspaceStatus {
                kind: zql_core::StatusKind::Success,
                text: "c1 query ok".into(),
                detail: None,
            }
        ));
        assert!(!state.apply_set_tab_status(
            &c2_sql,
            zql_core::WorkspaceStatus {
                kind: zql_core::StatusKind::Success,
                text: "c2 query ok".into(),
                detail: None,
            }
        ));
        assert_eq!(state.status.text, "c1 query ok");

        // Closing c1_sql activates c2_sql and restores c2_sql's cached status
        let _ = state.apply_close_tab(&c1_sql);
        assert_eq!(state.active_tab_id.as_ref(), Some(&c2_sql));
        assert_eq!(state.status.text, "c2 query ok");

        // Closing the last tab resets status to Ready and clears cursor/tx
        state.editor_cursor = Some(EditorCursorStatus {
            line: 1,
            column: 1,
            selected_chars: 0,
            statement_count: 1,
        });
        let _ = state.apply_close_tab(&c2_sql);
        assert!(state.active_tab_id.is_none());
        assert!(state.editor_cursor.is_none());
        assert!(state.active_tx_badge.is_none());
        assert_eq!(state.status.text, state.default_ready_status().text);
    }

    #[test]
    fn delete_connection_emits_select_connection_stashes_sql_drafts_and_prunes_caches() {
        let mut state = AppState::new_noop();
        let c1 = sample_profile(1, "old-db", Environment::Dev);
        let c2 = sample_profile(2, "next-db", Environment::Test);
        state.apply_set_connections(vec![c1, c2.clone()]);
        state.active_connection_id = Some(1);
        state.favorite_connection_ids.insert(1);
        state.apply_set_connection_namespaces(1, vec!["public".into()]);

        let sql_draft = DocumentTabId::Sql("sql-draft-1".into());
        let tbl_tab = DocumentTabId::TableData {
            connection_id: 1,
            schema: Some("public".into()),
            table: "orders".into(),
        };
        state.tabs = vec![
            DocumentTab {
                id: sql_draft.clone(),
                title: "重要草稿".into(),
                connection_id: 1,
                execution_schema: Some("public".into()),
                dirty: true,
                initial_sql: Some("SELECT * FROM important_report".into()),
            },
            DocumentTab {
                id: tbl_tab.clone(),
                title: "orders".into(),
                connection_id: 1,
                execution_schema: Some("public".into()),
                dirty: false,
                initial_sql: None,
            },
        ];
        state.active_tab_id = Some(sql_draft.clone());
        state.pinned_tab_ids.insert(sql_draft.clone());
        state.active_tx_badge = Some(ActiveTxStatus {
            connection_id: 1,
            statement_count: 1,
            schema_name: Some("public".into()),
        });

        assert_eq!(state.connection_tabs(1).len(), 2);
        assert_eq!(state.connection_dirty_tab_count(1), 1);
        assert!(state.connection_has_active_tx(1));
        assert!(state.has_unsaved_drafts_for_connection(1));

        let events = state.apply_set_connections(vec![c2]);
        assert_eq!(state.active_connection_id, Some(2));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::SelectConnection(2))),
            "deleting active connection must emit SelectConnection for the newly active connection"
        );
        assert!(state.tabs.is_empty());
        assert!(state.pinned_tab_ids.is_empty());
        assert!(!state.favorite_connection_ids.contains(&1));
        assert!(state.connection_namespaces(1).is_none());
        assert!(state.active_tx_badge.is_none());
        // Non-empty SQL draft was stashed into closed_tabs rebound to surviving connection 2
        assert_eq!(state.closed_tabs.len(), 1);
        assert_eq!(state.closed_tabs[0].id, sql_draft);
        assert_eq!(state.closed_tabs[0].connection_id, 2);
        assert_eq!(
            state.closed_tabs[0].initial_sql.as_deref(),
            Some("SELECT * FROM important_report")
        );
    }

    #[test]
    fn resolve_new_sql_tab_schema_prefers_same_conn_active_sql_tab_over_explorer_schema() {
        let mut state = AppState::new_noop();
        let mut c1 = sample_profile(1, "pg-1", Environment::Dev);
        c1.default_schema = Some("default_sc".into());
        let c2 = sample_profile(2, "pg-2", Environment::Test);
        state.connections = vec![c1, c2];
        state.active_connection_id = Some(1);
        state.explorer_schema = Some("explorer_sc".into());

        let sql_c1 = DocumentTabId::Sql("sql-1".into());
        let sql_c2 = DocumentTabId::Sql("sql-2".into());
        let tbl_c1 = DocumentTabId::TableData {
            connection_id: 1,
            schema: Some("tbl_sc".into()),
            table: "t".into(),
        };
        state.tabs = vec![
            DocumentTab {
                id: sql_c1.clone(),
                title: "SQL 1".into(),
                connection_id: 1,
                execution_schema: Some("analytics".into()),
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: sql_c2.clone(),
                title: "SQL 2".into(),
                connection_id: 2,
                execution_schema: Some("other_conn_sc".into()),
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: tbl_c1.clone(),
                title: "t".into(),
                connection_id: 1,
                execution_schema: Some("tbl_sc".into()),
                dirty: false,
                initial_sql: None,
            },
        ];

        // 1. Active tab is SQL on same connection -> inherits its execution_schema ("analytics")
        state.active_tab_id = Some(sql_c1);
        assert_eq!(
            state.resolve_new_sql_tab_schema(1, None).as_deref(),
            Some("analytics")
        );
        // Explicit schema still wins over inherited schema
        assert_eq!(
            state
                .resolve_new_sql_tab_schema(1, Some("explicit".into()))
                .as_deref(),
            Some("explicit")
        );

        // 2. Active tab is SQL on a DIFFERENT connection -> falls back to explorer_schema
        state.active_tab_id = Some(sql_c2);
        assert_eq!(
            state.resolve_new_sql_tab_schema(1, None).as_deref(),
            Some("explorer_sc")
        );

        // 3. Active tab is TableData (not SQL) -> falls back to explorer_schema
        state.active_tab_id = Some(tbl_c1);
        assert_eq!(
            state.resolve_new_sql_tab_schema(1, None).as_deref(),
            Some("explorer_sc")
        );

        // 4. Without explorer_schema -> falls back to configured default_schema
        state.explorer_schema = None;
        assert_eq!(
            state.resolve_new_sql_tab_schema(1, None).as_deref(),
            Some("default_sc")
        );
    }

    #[test]
    fn background_task_routing_distinguishes_sql_file_and_command_window() {
        use crate::status_bar::resolve_background_task_tab;
        use zql_core::ManagementSection;

        assert_eq!(
            background_task_target("SQL_FILE", "sqlfile:9"),
            BackgroundTaskTarget::SqlFileDrawer {
                task_id: "sqlfile:9".into()
            }
        );
        assert_eq!(
            background_task_target("command_window", "cmd:win-1"),
            BackgroundTaskTarget::CommandWindow {
                task_id: "cmd:win-1".into()
            }
        );
        assert_eq!(
            background_task_target("BACKUP", "bk-1"),
            BackgroundTaskTarget::Management(ManagementSection::Backups)
        );
        assert_eq!(
            background_task_target("MIGRATION", "mig-1"),
            BackgroundTaskTarget::Management(ManagementSection::DatabaseMigration)
        );

        let mut state = AppState::new_noop();
        state.connections = vec![
            sample_profile(1, "dev-db", Environment::Dev),
            sample_profile(2, "prod-db", Environment::Prod),
        ];
        let sql_2 = DocumentTabId::Sql("sql-2".into());
        let cmd_1 = DocumentTabId::CommandWindow("win-1".into());
        state.tabs = vec![
            DocumentTab {
                id: sql_2.clone(),
                title: "SQL 2".into(),
                connection_id: 2,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: cmd_1.clone(),
                title: "Command".into(),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
        ];

        assert_eq!(
            resolve_background_task_tab(
                &state,
                &BackgroundTaskTarget::CommandWindow {
                    task_id: "cmd:win-1".into()
                },
                None
            ),
            Some(cmd_1)
        );
        assert_eq!(
            resolve_background_task_tab(
                &state,
                &BackgroundTaskTarget::SqlFileDrawer {
                    task_id: "sqlfile:9".into()
                },
                Some("prod-db")
            ),
            Some(sql_2)
        );
    }

    #[test]
    fn rename_and_rekey_object_detail_tab_syncs_state_and_deduplicates_canonical_names() {
        let mut state = AppState::new_noop();
        let old_id = DocumentTabId::ObjectDetail {
            connection_id: 1,
            schema: Some("SCOTT".into()),
            name: "orders".into(),
            object_type: "TABLE".into(),
        };
        state.tabs.push(DocumentTab {
            id: old_id.clone(),
            title: "orders · 结构".into(),
            connection_id: 1,
            execution_schema: Some("SCOTT".into()),
            dirty: true,
            initial_sql: None,
        });
        state.active_tab_id = Some(old_id.clone());
        state.pinned_tab_ids.insert(old_id.clone());
        state.set_tab_running_guard(&old_id, "ddl", true);
        state.apply_set_tab_status(
            &old_id,
            zql_core::WorkspaceStatus {
                kind: zql_core::StatusKind::Info,
                text: "12 cols".into(),
                detail: None,
            },
        );

        // 1. In-place rename updates tab id, title, active_tab_id, pinned, status & guards, keeping dirty
        let events = state.apply_rename_object_detail_tab(1, Some("scott"), "orders", "orders_v2");
        let expected_new = DocumentTabId::ObjectDetail {
            connection_id: 1,
            schema: Some("SCOTT".into()),
            name: "orders_v2".into(),
            object_type: "TABLE".into(),
        };
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs[0].id, expected_new);
        assert!(state.tabs[0].title.contains("orders_v2"));
        assert!(state.tabs[0].dirty);
        assert_eq!(state.active_tab_id.as_ref(), Some(&expected_new));
        assert!(state.is_tab_pinned(&expected_new));
        assert!(!state.is_tab_pinned(&old_id));
        assert!(state.is_tab_running_guarded(&expected_new));
        assert_eq!(
            state.tab_status(&expected_new).map(|s| s.text.as_str()),
            Some("12 cols")
        );
        assert!(events.iter().any(|e| matches!(
            e,
            WorkbenchEvent::TabIdChanged { old_id: o, new_id: n } if o == &old_id && n == &expected_new
        )));

        // 2. Oracle canonical rekey merges duplicate lowercase tab into already-open uppercase tab
        let upper_id = DocumentTabId::ObjectDetail {
            connection_id: 1,
            schema: Some("SCOTT".into()),
            name: "USERS".into(),
            object_type: "TABLE".into(),
        };
        let lower_id = DocumentTabId::ObjectDetail {
            connection_id: 1,
            schema: Some("SCOTT".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
        };
        state.tabs.push(DocumentTab {
            id: upper_id.clone(),
            title: "USERS · 结构".into(),
            connection_id: 1,
            execution_schema: Some("SCOTT".into()),
            dirty: false,
            initial_sql: None,
        });
        state.tabs.push(DocumentTab {
            id: lower_id.clone(),
            title: "users · 结构".into(),
            connection_id: 1,
            execution_schema: Some("SCOTT".into()),
            dirty: true,
            initial_sql: None,
        });
        state.active_tab_id = Some(lower_id.clone());

        let rekey_events = state.apply_rekey_object_detail_tab(1, Some("SCOTT"), "users", "USERS");
        assert_eq!(state.tabs.len(), 2); // orders_v2 + USERS (no duplicate!)
        assert_eq!(state.active_tab_id.as_ref(), Some(&upper_id));
        assert!(state.tabs.iter().find(|t| t.id == upper_id).unwrap().dirty);
        assert!(
            rekey_events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::CloseTab(id) if id == &lower_id))
        );
        assert!(
            rekey_events
                .iter()
                .any(|e| matches!(e, WorkbenchEvent::ActivateTab(id) if id == &upper_id))
        );
    }

    #[test]
    fn command_window_tabs_persist_with_legacy_preferences_compatibility() {
        let dir = std::env::temp_dir().join(format!("zql-cmd-persist-{}", uuid::Uuid::new_v4()));
        let store = PreferencesStore::new(dir.join("preferences.json"));

        // 1. Legacy preferences.json with plain SQL tab IDs deserializes cleanly as Sql tabs
        let legacy_json = r#"{
            "version": 3,
            "sqlSessionTabs": [
                { "id": "legacy-sql-1", "title": "查询 1", "connectionId": 1, "schemaName": "main", "sql": "SELECT 1", "pinned": false }
            ],
            "activeSqlTabId": "legacy-sql-1"
        }"#;
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(store.path(), legacy_json).unwrap();
        let mut state = AppState::new_with_desktop_prefs_store(store.clone());
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs[0].id, DocumentTabId::Sql("legacy-sql-1".into()));

        // 2. Add a pinned CommandWindow tab, edit its buffer, activate it, and persist
        let cmd_id = DocumentTabId::CommandWindow("cmd-deploy-1".into());
        state.tabs.push(DocumentTab {
            id: cmd_id.clone(),
            title: "命令窗口".into(),
            connection_id: 1,
            execution_schema: Some("main".into()),
            dirty: false,
            initial_sql: None,
        });
        assert!(state.apply_sql_tab_content(
            &cmd_id,
            "CREATE TABLE t(id INT);\nINSERT INTO t VALUES (1);".into()
        ));
        assert!(state.tabs[1].dirty);
        assert!(state.apply_mark_sql_tab_saved(&cmd_id));
        assert!(!state.tabs[1].dirty);
        state.pinned_tab_ids.insert(cmd_id.clone());
        state.active_tab_id = Some(cmd_id.clone());
        state.persist_preferences();
        state.flush_preferences_sync();

        // 3. Reloading restores BOTH Sql and CommandWindow tabs, active tab, pinned state, and script
        let mut reloaded = AppState::new_with_desktop_prefs_store(store.clone());
        assert_eq!(reloaded.tabs.len(), 2);
        assert_eq!(
            reloaded.tabs[0].id,
            DocumentTabId::Sql("legacy-sql-1".into())
        );
        assert_eq!(reloaded.tabs[1].id, cmd_id);
        assert_eq!(reloaded.active_tab_id.as_ref(), Some(&cmd_id));
        assert!(reloaded.is_tab_pinned(&cmd_id));
        assert_eq!(
            reloaded.tabs[1].initial_sql.as_deref(),
            Some("CREATE TABLE t(id INT);\nINSERT INTO t VALUES (1);")
        );

        // 4. Closing CommandWindow tab persists it in recently_closed_tabs and restores after reload
        let _ = reloaded.apply_close_tab(&cmd_id);
        reloaded.flush_preferences_sync();
        let reloaded_closed = AppState::new_with_desktop_prefs_store(store);
        assert_eq!(reloaded_closed.closed_tabs.len(), 1);
        assert_eq!(reloaded_closed.closed_tabs[0].id, cmd_id);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_platform_capabilities_auth_state_traffic_light_and_alt_shortcuts() {
        use std::sync::Arc;
        use zql_core::{AuthMode, AuthStatus, ServerMode, WhoAmI};

        assert_eq!(traffic_light_safe_width(true), TRAFFIC_LIGHT_SAFE_WIDTH);
        assert_eq!(traffic_light_safe_width(false), SPACE_MD);

        let desktop = AppState::new_noop();
        assert!(!desktop.capabilities().is_web);
        assert!(desktop.capabilities().native_window_controls);
        assert!(desktop.capabilities().reveal_in_os);
        assert!(!desktop.auth_state().needs_login);
        assert_eq!(desktop.auth_state().auth_mode, AuthMode::Disabled);

        let web_bridge = NoopPlatformBridge::web(AuthMode::Local)
            .with_locales(vec!["zh-TW".to_string(), "en-US".to_string()]);
        let mut web_state = AppState::new_noop_with_platform(Arc::new(web_bridge), None);
        assert!(web_state.capabilities().is_web);
        assert!(!web_state.capabilities().native_window_controls);
        assert!(!web_state.capabilities().reveal_in_os);
        assert_eq!(web_state.capabilities().auth_mode, AuthMode::Local);
        assert!(web_state.auth_state().needs_login);
        assert!(web_state.auth_state().whoami.is_none());
        assert_eq!(web_state.system_locale(), zql_core::i18n::Locale::ZhTw);

        // Auth state transitions cleanly through AuthStatus -> WhoAmI -> logout
        let status = AuthStatus {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Local,
            enabled: true,
            authenticated: true,
            auth_type: "LOCAL".into(),
            username: Some("alice".into()),
            display_name: Some("Alice".into()),
            role: Some("ADMIN".into()),
            provider: "LOCAL".into(),
            password_login: true,
            login_url: Some("/login".into()),
            csrf_token: Some("csrf-1".into()),
            csrf_header_name: Some("X-CSRF-Token".into()),
            redirect_loopback_host: false,
        };
        web_state.auth_state.apply_status(&status);
        assert!(!web_state.auth_state().needs_login);
        assert_eq!(web_state.auth_state().auth_mode, AuthMode::Local);

        web_state.auth_state.apply_whoami(WhoAmI {
            authenticated: true,
            auth_type: "LOCAL".into(),
            username: Some("alice".into()),
            display_name: Some("Alice DBA".into()),
            role: Some("OPERATOR".into()),
            token_id: None,
            token_name: None,
            connection_scope: None,
            allowed_connection_ids: None,
        });
        assert!(!web_state.auth_state().needs_login);
        assert_eq!(
            web_state
                .auth_state()
                .whoami
                .as_ref()
                .and_then(|w| w.display_name.as_deref()),
            Some("Alice DBA")
        );
        assert_eq!(
            web_state
                .auth_state()
                .whoami
                .as_ref()
                .and_then(|w| w.role.as_deref()),
            Some("OPERATOR")
        );

        web_state.auth_state.mark_logged_out();
        assert!(web_state.auth_state().whoami.is_none());
        assert!(web_state.auth_state().needs_login);

        // Web-safe alternate shortcuts coexist without altering desktop defaults
        assert_eq!(web_safe_alternate_binding("view.settings"), Some("alt-,"));
        assert_eq!(web_safe_alternate_binding("view.close_tab"), Some("alt-w"));
        assert_eq!(
            web_safe_alternate_binding("view.toggle_theme"),
            Some("alt-shift-t")
        );
        assert_eq!(web_safe_alternate_binding("sql.execute"), None);
        let _lock = shortcuts::test_mode_lock();
        let empty = std::collections::BTreeMap::new();
        assert_eq!(
            effective_shortcut_raw("view.settings", &empty),
            if cfg!(target_os = "macos") {
                "cmd-,"
            } else {
                "ctrl-,"
            }
        );
        assert_eq!(
            effective_shortcut_raw("view.close_tab", &empty),
            if cfg!(target_os = "macos") {
                "cmd-w"
            } else {
                "ctrl-w"
            }
        );
    }
}
