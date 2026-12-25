use crate::{
    backup_panel::BackupPanelView,
    config_archive_panel::ConfigArchivePanelView,
    connections_panel::ConnectionsPanelView,
    data_panels::{
        DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
        SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
    },
    governance_panels::AuditLogPanelView,
    i18n::settings::{SettingsMsg, format_drawer_needs_conn_title},
    mcp_panel::McpPanelView,
    migration_panel::MigrationPanelView,
    ops_panels::{ServerInfoPanelView, SessionsPanelView},
    settings_panels::{
        AboutSettingsPanelView, AppearanceSettingsPanelView, GeneralSettingsPanelView,
        ShortcutsSettingsPanelView,
    },
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Icon,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use std::sync::Arc;
use zql_core::i18n::{Locale, current_locale};
use zql_core::{Environment, ManagementSection};
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, FONT_MD, FONT_SM, FONT_XL, ICON_LG, ICON_SM, PAGE_HEADER_HEIGHT, PanelEmpty,
    ROW_MENU, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, SettingsSection,
    ThemeTokens, WorkspaceToolKind, connection_avatar, connection_env_badge, readonly_badge_for,
    segmented_trough,
};

/// Width of the System Settings left navigation rail (`docs/agents/gpui.md` §1).
pub const MGMT_NAV_WIDTH: f32 = 184.0;

/// Width cap of the active-connection name shown in connection-scoped page headers.
const MGMT_HEADER_CONN_MAX_W: f32 = 200.0;

#[derive(Clone, Copy, Debug)]
pub struct NavEntrySpec {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: IconName,
    pub sections: &'static [ManagementSection],
}

#[derive(Clone, Copy, Debug)]
pub struct NavGroupSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub entries: &'static [NavEntrySpec],
}

/// Legacy compatibility table mapping the single `ManagementSection` hosted inside System Settings
/// (`Mcp`); operational & audit tools live in standalone `WorkspaceToolView` tabs.
pub const MANAGEMENT_NAV_GROUPS: &[NavGroupSpec] = &[NavGroupSpec {
    id: "integrations",
    label: SettingsMsg::NavGroupIntegrations.get(Locale::ZhCn),
    entries: &[NavEntrySpec {
        id: "mcp",
        label: "MCP Server",
        icon: IconName::Plug,
        sections: &[ManagementSection::Mcp],
    }],
}];

fn settings_section_icon(section: SettingsSection) -> IconName {
    match section {
        SettingsSection::General => IconName::Settings,
        SettingsSection::Appearance => IconName::Palette,
        SettingsSection::Mcp => IconName::Plug,
        SettingsSection::ConfigArchive => IconName::HardDrive,
        SettingsSection::Shortcuts => IconName::Keyboard,
        SettingsSection::About => IconName::Info,
    }
}

pub const fn section_label_for(section: ManagementSection, locale: Locale) -> &'static str {
    match section {
        ManagementSection::Connections => SettingsMsg::SecConnections.get(locale),
        ManagementSection::Backups => SettingsMsg::SecBackups.get(locale),
        ManagementSection::Sessions => SettingsMsg::SecSessions.get(locale),
        ManagementSection::ServerInfo => SettingsMsg::SecServerInfo.get(locale),
        ManagementSection::Pool => SettingsMsg::SecPool.get(locale),
        ManagementSection::SchemaDiff => SettingsMsg::SecSchemaDiff.get(locale),
        ManagementSection::SchemaSnapshots => SettingsMsg::SecSchemaSnapshots.get(locale),
        ManagementSection::DataDiff => SettingsMsg::SecDataDiff.get(locale),
        ManagementSection::SchemaExport => SettingsMsg::SecSchemaExport.get(locale),
        ManagementSection::ScheduledExports => SettingsMsg::SecScheduledExports.get(locale),
        ManagementSection::DataTransfer => SettingsMsg::SecDataTransfer.get(locale),
        ManagementSection::DatabaseMigration => SettingsMsg::SecDatabaseMigration.get(locale),
        ManagementSection::DataSearch => SettingsMsg::SecDataSearch.get(locale),
        ManagementSection::Mcp => SettingsMsg::SecMcp.get(locale),
        ManagementSection::Audit => SettingsMsg::SecAudit.get(locale),
        ManagementSection::Users => SettingsMsg::SecUsers.get(locale),
        ManagementSection::Access => SettingsMsg::SecAccess.get(locale),
    }
}

pub fn section_label(section: ManagementSection) -> &'static str {
    section_label_for(section, current_locale())
}

pub const fn section_subtitle_for(section: ManagementSection, locale: Locale) -> &'static str {
    match section {
        ManagementSection::Connections => SettingsMsg::SecConnectionsSub.get(locale),
        ManagementSection::Backups => SettingsMsg::SecBackupsSub.get(locale),
        ManagementSection::Sessions => SettingsMsg::SecSessionsSub.get(locale),
        ManagementSection::ServerInfo => SettingsMsg::SecServerInfoSub.get(locale),
        ManagementSection::Pool => SettingsMsg::SecPoolSub.get(locale),
        ManagementSection::SchemaDiff => SettingsMsg::SecSchemaDiffSub.get(locale),
        ManagementSection::SchemaSnapshots => SettingsMsg::SecSchemaSnapshotsSub.get(locale),
        ManagementSection::DataDiff => SettingsMsg::SecDataDiffSub.get(locale),
        ManagementSection::SchemaExport => SettingsMsg::SecSchemaExportSub.get(locale),
        ManagementSection::ScheduledExports => SettingsMsg::SecScheduledExportsSub.get(locale),
        ManagementSection::DataTransfer => SettingsMsg::SecDataTransferSub.get(locale),
        ManagementSection::DatabaseMigration => SettingsMsg::SecDatabaseMigrationSub.get(locale),
        ManagementSection::DataSearch => SettingsMsg::SecDataSearchSub.get(locale),
        ManagementSection::Mcp => SettingsMsg::SecMcpSub.get(locale),
        ManagementSection::Audit => SettingsMsg::SecAuditSub.get(locale),
        ManagementSection::Users => SettingsMsg::SecUsersSub.get(locale),
        ManagementSection::Access => SettingsMsg::SecAccessSub.get(locale),
    }
}

/// Whether a management section requires an active selected connection in `AppState`.
pub fn section_requires_active_connection(section: ManagementSection) -> bool {
    matches!(
        section,
        ManagementSection::Backups
            | ManagementSection::Sessions
            | ManagementSection::ServerInfo
            | ManagementSection::SchemaSnapshots
            | ManagementSection::SchemaExport
            | ManagementSection::ScheduledExports
    )
}

/// Sections whose panel renders edge-to-edge (own toolbar/sub-tab/pane padding, sticky action bars),
/// so the workspace body must not add its own padding around them.
fn section_manages_own_padding(section: ManagementSection) -> bool {
    matches!(
        section,
        ManagementSection::Connections | ManagementSection::Backups
    )
}

/// Look up the parent navigation entry for any `ManagementSection` hosted in System Settings.
pub fn nav_entry_for_section(section: ManagementSection) -> Option<&'static NavEntrySpec> {
    for g in MANAGEMENT_NAV_GROUPS {
        for e in g.entries {
            if e.sections.contains(&section) {
                return Some(e);
            }
        }
    }
    None
}

/// System Settings workspace hosting the 6 clean settings categories:
/// 【通用】【外观】【MCP Server】【配置与归档】【快捷键】【关于】.
pub struct ManagementDrawerView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,

    general_panel: Option<Entity<GeneralSettingsPanelView>>,
    appearance_panel: Option<Entity<AppearanceSettingsPanelView>>,
    mcp_panel: Option<Entity<McpPanelView>>,
    config_archive_panel: Option<Entity<ConfigArchivePanelView>>,
    shortcuts_panel: Option<Entity<ShortcutsSettingsPanelView>>,
    about_panel: Option<Entity<AboutSettingsPanelView>>,
    _app_state_sub: Subscription,
}

impl ManagementDrawerView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            focus_handle: cx.focus_handle(),
            general_panel: None,
            appearance_panel: None,
            mcp_panel: None,
            config_archive_panel: None,
            shortcuts_panel: None,
            about_panel: None,
            _app_state_sub,
        }
    }

    fn select_settings_section(&self, section: SettingsSection, cx: &mut Context<Self>) {
        self.app_state
            .update(cx, |s, cx| s.open_settings(Some(section), cx));
    }

    fn render_active_panel(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        match section {
            SettingsSection::General => self
                .general_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| GeneralSettingsPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::Appearance => self
                .appearance_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AppearanceSettingsPanelView::new(app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::Mcp => self
                .mcp_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| McpPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::ConfigArchive => self
                .config_archive_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ConfigArchivePanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::Shortcuts => self
                .shortcuts_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ShortcutsSettingsPanelView::new(app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::About => self
                .about_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AboutSettingsPanelView::new(app_state, window, cx))
                })
                .clone()
                .into_any_element(),
        }
    }
}

impl Render for ManagementDrawerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (section, tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.settings_section, st.tokens(), st.locale())
        };
        let is_dark = tokens.mode.is_dark();

        let active_pill_bg = if is_dark {
            ThemeTokens::color_alpha(tokens.primary, 0.14)
        } else {
            ThemeTokens::color(tokens.surface_raised)
        };
        let active_pill_border =
            ThemeTokens::color_alpha(tokens.primary, if is_dark { 0.32 } else { 0.24 });

        let nav_scroll = div()
            .id("mgmt-nav-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_SM))
            .py(px(SPACE_MD))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2XS))
                    .children(SettingsSection::ALL.into_iter().enumerate().map(|(ix, sec)| {
                        let is_active = sec == section;
                        let mut row = div()
                            .id(("settings-nav-item", ix))
                            .relative()
                            .w_full()
                            .min_w_0()
                            .h(px(ROW_MENU + 2.0))
                            .px(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(if is_active {
                                active_pill_bg
                            } else {
                                ThemeTokens::transparent()
                            })
                            .flex()
                            .items_center()
                            .gap(px(SPACE_MD))
                            .cursor_pointer()
                            .hover(|s| {
                                if is_active {
                                    s
                                } else {
                                    s.bg(ThemeTokens::color(tokens.surface_hover))
                                }
                            })
                            .active({
                                let press_bg = ThemeTokens::color(tokens.surface_active);
                                move |s| {
                                    if is_active {
                                        s
                                    } else {
                                        s.bg(press_bg)
                                    }
                                }
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_settings_section(sec, cx);
                            }));
                        if is_active {
                            row = row
                                .border_1()
                                .border_color(active_pill_border)
                                .shadow(tokens.thumb_shadow())
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(1.5))
                                        .top(px(6.0))
                                        .bottom(px(6.0))
                                        .w(px(3.0))
                                        .rounded(px(2.0))
                                        .bg(ThemeTokens::color(tokens.primary)),
                                );
                        }
                        row.child(
                            Icon::new(settings_section_icon(sec))
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(if is_active {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                })),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(if is_active {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(ThemeTokens::color(if is_active {
                                    tokens.text
                                } else {
                                    tokens.text_secondary
                                }))
                                .child(sec.label_for(locale)),
                        )
                    })),
            );

        let left_rail = div()
            .id("mgmt-nav-rail")
            .w(px(MGMT_NAV_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border))
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(nav_scroll);

        let section_bar = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .h(px(PAGE_HEADER_HEIGHT))
            .px(px(SPACE_XL))
            .bg(ThemeTokens::color(tokens.surface))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .flex()
                    .items_baseline()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FONT_XL))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(section.label_for(locale)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(section.subtitle_for(locale)),
                    ),
            );

        let panel_body = self.render_active_panel(section, window, cx);
        let body = if matches!(section, SettingsSection::ConfigArchive) {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(panel_body)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .px(px(SPACE_XL))
                .py(px(SPACE_LG))
                .child(panel_body)
        };

        div()
            .id("mgmt-workspace-root")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_row()
            .child(left_rail)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(section_bar)
                    .child(body),
            )
            .into_any_element()
    }
}

trait DrawerWhenExt: Sized {
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }
}

impl DrawerWhenExt for gpui_kit::Div {}
impl DrawerWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}

/// Standalone first-class workbench tool view hosted inside `DocumentTabId::Tool(WorkspaceToolKind)`.
/// Provides full-width space without the System Settings left rail; multi-panel tool families
/// (`Diagnostics`, `Compare`, `ExportTransfer`) render top segmented sub-tabs.
pub struct WorkspaceToolView {
    tool_kind: WorkspaceToolKind,
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    cached_connection_id: Option<i64>,

    connections_panel: Option<Entity<ConnectionsPanelView>>,
    backup_panel: Option<Entity<BackupPanelView>>,
    sessions_panel: Option<Entity<SessionsPanelView>>,
    server_info_panel: Option<Entity<ServerInfoPanelView>>,
    schema_diff_panel: Option<Entity<SchemaDiffPanelView>>,
    schema_snapshots_panel: Option<Entity<SchemaSnapshotsPanelView>>,
    data_diff_panel: Option<Entity<DataDiffPanelView>>,
    schema_export_panel: Option<Entity<SchemaExportPanelView>>,
    scheduled_exports_panel: Option<Entity<ScheduledExportsPanelView>>,
    data_transfer_panel: Option<Entity<DataTransferPanelView>>,
    migration_panel: Option<Entity<MigrationPanelView>>,
    data_search_panel: Option<Entity<DataSearchPanelView>>,
    audit_panel: Option<Entity<AuditLogPanelView>>,
    _app_state_sub: Subscription,
}

impl WorkspaceToolView {
    pub fn new(
        tool_kind: WorkspaceToolKind,
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_conn_id = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |this, app_state, cx| {
            let conn_id = app_state.read(cx).active_connection_id;
            this.invalidate_connection_scoped_panels(conn_id);
            cx.notify();
        });
        Self {
            tool_kind,
            services,
            app_state,
            focus_handle: cx.focus_handle(),
            cached_connection_id: initial_conn_id,
            connections_panel: None,
            backup_panel: None,
            sessions_panel: None,
            server_info_panel: None,
            schema_diff_panel: None,
            schema_snapshots_panel: None,
            data_diff_panel: None,
            schema_export_panel: None,
            scheduled_exports_panel: None,
            data_transfer_panel: None,
            migration_panel: None,
            data_search_panel: None,
            audit_panel: None,
            _app_state_sub,
        }
    }

    fn invalidate_connection_scoped_panels(&mut self, new_conn_id: Option<i64>) {
        if self.cached_connection_id != new_conn_id {
            self.cached_connection_id = new_conn_id;
            self.backup_panel = None;
            self.sessions_panel = None;
            self.server_info_panel = None;
            self.schema_snapshots_panel = None;
            self.schema_export_panel = None;
            self.scheduled_exports_panel = None;
        }
    }

    fn render_panel(
        &mut self,
        section: ManagementSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        match section {
            ManagementSection::Connections => self
                .connections_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ConnectionsPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Backups => self
                .backup_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| BackupPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Sessions => self
                .sessions_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SessionsPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::ServerInfo => self
                .server_info_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ServerInfoPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::SchemaDiff => self
                .schema_diff_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SchemaDiffPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::SchemaSnapshots => self
                .schema_snapshots_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SchemaSnapshotsPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::DataDiff => self
                .data_diff_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataDiffPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::SchemaExport => self
                .schema_export_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SchemaExportPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::ScheduledExports => self
                .scheduled_exports_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ScheduledExportsPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::DataTransfer => self
                .data_transfer_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataTransferPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::DatabaseMigration => self
                .migration_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| MigrationPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Audit => self
                .audit_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AuditLogPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            _ => self
                .data_search_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataSearchPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
        }
    }
}

impl Render for WorkspaceToolView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (section, tokens, locale, active_conn_id, active_conn) = {
            let st = self.app_state.read(cx);
            (
                st.active_tool_section(self.tool_kind),
                st.tokens(),
                st.locale(),
                st.active_connection_id,
                st.active_connection().cloned(),
            )
        };
        self.invalidate_connection_scoped_panels(active_conn_id);

        let has_active_conn = active_conn.is_some();
        let sections = self.tool_kind.sections();
        let tool_kind = self.tool_kind;
        let sub_tabs_bar = (sections.len() > 1).then(|| {
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .px(px(SPACE_XL))
                .pb(px(SPACE_MD))
                .bg(ThemeTokens::color(tokens.surface))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .items_center()
                .child(
                    segmented_trough(&tokens)
                        .max_w_full()
                        .flex_wrap()
                        .children(sections.iter().enumerate().map(|(i, &sec)| {
                        let is_active = sec == section;
                        let disabled =
                            section_requires_active_connection(sec) && !has_active_conn;
                        let mut item = div()
                            .id(("tool-seg", i))
                            .h(px(ROW_MENU - 2.0))
                            .px(px(SPACE_LG))
                            .rounded(ThemeTokens::radius_sm())
                            .flex()
                            .items_center()
                            .whitespace_nowrap()
                            .text_size(px(FONT_MD))
                            .font_weight(if is_active {
                                gpui_kit::FontWeight::MEDIUM
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .text_color(ThemeTokens::color(if is_active {
                                tokens.text
                            } else {
                                tokens.text_secondary
                            }));
                        if is_active {
                            item = item
                                .bg(ThemeTokens::color(tokens.surface_raised))
                                .shadow(tokens.thumb_shadow());
                        }
                        if disabled {
                            item = item.opacity(0.45).cursor_default();
                        } else {
                            item = item
                                .cursor_pointer()
                                .hover(|s| {
                                    if is_active {
                                        s
                                    } else {
                                        s.text_color(ThemeTokens::color(tokens.text))
                                    }
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.app_state.update(cx, |s, cx| {
                                            s.set_tool_section(tool_kind, sec, cx);
                                        });
                                    }),
                                );
                        }
                        item.child(section_label_for(sec, locale))
                    })),
                )
        });

        let needs_conn = section_requires_active_connection(section) && !has_active_conn;
        let panel_body = if needs_conn {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(SPACE_LG))
                .child(PanelEmpty::render(
                    IconName::Database,
                    format_drawer_needs_conn_title(section_label_for(section, locale), locale),
                    Some(SettingsMsg::DrawerNeedsConnSubtitle.get(locale).into()),
                    &tokens,
                ))
                .child(
                    Button::new("tool-goto-conns")
                        .primary()
                        .label(SettingsMsg::DrawerOpenConnections.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_tool(WorkspaceToolKind::Connections, None, cx);
                            });
                        })),
                )
                .into_any_element()
        } else {
            self.render_panel(section, window, cx)
        };

        let show_conn_badge = section_requires_active_connection(section);
        let has_sub_tabs = sub_tabs_bar.is_some();
        let mut section_bar = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .h(px(PAGE_HEADER_HEIGHT))
            .px(px(SPACE_XL))
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .flex()
                    .items_baseline()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FONT_XL))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(section_label_for(section, locale)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(section_subtitle_for(section, locale)),
                    ),
            )
            .when_some(active_conn.filter(|_| show_conn_badge), |d, conn| {
                let is_prod = conn.environment == Environment::Prod;
                let mut pill = div()
                    .flex_shrink_0()
                    .px(px(SPACE_SM))
                    .py(px(SPACE_XS))
                    .rounded(ThemeTokens::radius_md())
                    .bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_1()
                    .border_color(if is_prod {
                        ThemeTokens::color_alpha(tokens.danger, 0.38)
                    } else {
                        ThemeTokens::color(tokens.border_subtle)
                    })
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(connection_avatar(
                        Some(conn.db_type),
                        Some(conn.environment),
                        ICON_LG,
                        &tokens,
                    ))
                    .child(
                        div()
                            .max_w(px(MGMT_HEADER_CONN_MAX_W))
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(conn.name),
                    )
                    .child(connection_env_badge(
                        conn.environment,
                        &conn.tags,
                        &tokens,
                    ));
                if conn.readonly {
                    pill = pill.child(readonly_badge_for(locale, &tokens));
                }
                d.child(pill)
            });

        let panel_renders_sub_tabs = section == ManagementSection::Backups && !needs_conn;
        if !has_sub_tabs && !panel_renders_sub_tabs {
            section_bar = section_bar
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border));
        }

        let own_padding = section_manages_own_padding(section) && !needs_conn;
        let mut body = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        if !own_padding {
            body = body.px(px(SPACE_XL)).py(px(SPACE_LG));
        }

        div()
            .id("tool-workspace-root")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .child(section_bar)
            .when_some(sub_tabs_bar, |d, bar| d.child(bar))
            .child(body.child(panel_body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn settings_and_standalone_tools_partition_all_14_desktop_sections() {
        assert_eq!(SettingsSection::ALL.len(), 6);
        assert!(SettingsSection::ALL.contains(&SettingsSection::ConfigArchive));
        assert_eq!(MANAGEMENT_NAV_GROUPS.len(), 1);
        let mut settings_secs = HashSet::new();
        for g in MANAGEMENT_NAV_GROUPS {
            for e in g.entries {
                for &sec in e.sections {
                    assert!(settings_secs.insert(sec), "duplicate settings section {sec:?}");
                    assert!(nav_entry_for_section(sec).is_some());
                    assert!(
                        WorkspaceToolKind::from_section(sec).is_none(),
                        "settings section {sec:?} must not be classified as a standalone tool"
                    );
                }
            }
        }
        assert_eq!(settings_secs.len(), 1);
        assert!(settings_secs.contains(&ManagementSection::Mcp));
        assert!(!settings_secs.contains(&ManagementSection::Connections));
        assert!(!settings_secs.contains(&ManagementSection::Pool));
        assert!(!settings_secs.contains(&ManagementSection::Audit));

        let all_tools = [
            WorkspaceToolKind::Connections,
            WorkspaceToolKind::Backups,
            WorkspaceToolKind::Diagnostics,
            WorkspaceToolKind::Compare,
            WorkspaceToolKind::ExportTransfer,
            WorkspaceToolKind::DataSearch,
            WorkspaceToolKind::Audit,
        ];
        let mut combined = settings_secs;
        for kind in all_tools {
            for &sec in kind.sections() {
                assert!(combined.insert(sec), "duplicate section {sec:?}");
                assert_eq!(WorkspaceToolKind::from_section(sec), Some(kind));
                assert!(!section_label(sec).is_empty());
            }
        }
        assert_eq!(combined.len(), 14);
        assert!(!combined.contains(&ManagementSection::Pool));
        assert!(!combined.contains(&ManagementSection::Users));
        assert!(!combined.contains(&ManagementSection::Access));
    }

    #[test]
    fn active_connection_gating_matches_spec() {
        assert!(!section_requires_active_connection(ManagementSection::Connections));
        assert!(!section_requires_active_connection(ManagementSection::Pool));
        assert!(!section_requires_active_connection(ManagementSection::Mcp));
        assert!(!section_requires_active_connection(ManagementSection::Audit));
        assert!(!section_requires_active_connection(ManagementSection::DataSearch));
        assert!(section_requires_active_connection(ManagementSection::Backups));
        assert!(section_requires_active_connection(ManagementSection::Sessions));
    }

    #[test]
    fn section_labels_and_subtitles_are_trilingual_with_zero_cjk_in_english() {
        use zql_core::i18n::contains_cjk;
        let all_sections = [
            ManagementSection::Connections,
            ManagementSection::Backups,
            ManagementSection::Sessions,
            ManagementSection::ServerInfo,
            ManagementSection::Pool,
            ManagementSection::SchemaDiff,
            ManagementSection::SchemaSnapshots,
            ManagementSection::DataDiff,
            ManagementSection::SchemaExport,
            ManagementSection::ScheduledExports,
            ManagementSection::DataTransfer,
            ManagementSection::DatabaseMigration,
            ManagementSection::DataSearch,
            ManagementSection::Mcp,
            ManagementSection::Audit,
            ManagementSection::Users,
            ManagementSection::Access,
        ];
        for sec in all_sections {
            for &loc in Locale::ALL {
                let lbl = section_label_for(sec, loc);
                let sub = section_subtitle_for(sec, loc);
                assert!(!lbl.is_empty());
                assert!(!sub.is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "EN label has CJK: {lbl}");
                    assert!(!contains_cjk(sub), "EN subtitle has CJK: {sub}");
                }
            }
        }
    }
}
