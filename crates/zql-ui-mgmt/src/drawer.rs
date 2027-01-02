use crate::{
    backup_panel::BackupPanelView,
    config_archive_panel::ConfigArchivePanelView,
    connections_panel::ConnectionsPanelView,
    data_panels::{
        DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
        SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
    },
    governance_panels::AuditLogPanelView,
    i18n::governance::GovernanceMsg,
    i18n::settings::{SettingsMsg, format_drawer_needs_conn_title},
    mcp_panel::McpPanelView,
    migration_panel::MigrationPanelView,
    ops_panels::{ServerInfoPanelView, SessionsPanelView},
    pool_panel::PoolOverviewPanelView,
    rbac_panels::{PersonalTokensPanelView, RbacSubTab, UsersAccessPanelView},
    settings_panels::{
        AboutSettingsPanelView, AppearanceSettingsPanelView, GeneralSettingsPanelView,
        ShortcutsSettingsPanelView, SqlFormatSettingsPanelView,
    },
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::sync::Arc;
use zql_client::WorkbenchClient;
use zql_core::i18n::Locale;
use zql_core::{AuthMode, Environment, ManagementSection};
use zql_ui_shell::{
    AppState, CONTROL_MD, FONT_MD, FONT_SM, FONT_XL, ICON_LG, ICON_MD, MGMT_CONTENT_MAX_W,
    PAGE_HEADER_HEIGHT, PanelEmpty, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS,
    SegmentedControl, SegmentedOption, SettingsSection, ThemeTokens, WorkspaceToolKind,
    connection_avatar, connection_env_badge, readonly_badge_for,
};

/// Width of the System Settings left navigation rail (`docs/agents/gpui.md` §1).
pub const MGMT_NAV_WIDTH: f32 = 184.0;

/// Width cap of the active-connection name shown in connection-scoped page headers.
const MGMT_HEADER_CONN_MAX_W: f32 = 200.0;

fn settings_section_icon(section: SettingsSection) -> IconName {
    match section {
        SettingsSection::General => IconName::SlidersHorizontal,
        SettingsSection::Appearance => IconName::Palette,
        SettingsSection::SqlFormat => IconName::TextAlignStart,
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

/// Additional Web / Team-mode settings tabs surfaced in the left rail when authentication is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WebSettingsTab {
    PersonalTokens,
    UsersAccess,
}

impl WebSettingsTab {
    fn icon(self) -> IconName {
        match self {
            Self::PersonalTokens => IconName::Key,
            Self::UsersAccess => IconName::Users,
        }
    }

    fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::PersonalTokens => GovernanceMsg::PatTitle.get(locale),
            Self::UsersAccess => GovernanceMsg::RbacTitle.get(locale),
        }
    }

    fn subtitle_for(self, locale: Locale) -> &'static str {
        match self {
            Self::PersonalTokens => GovernanceMsg::PatSubtitle.get(locale),
            Self::UsersAccess => GovernanceMsg::RbacSubtitle.get(locale),
        }
    }
}

/// System Settings workspace hosting the 7 settings categories:
/// 【通用】【外观】【格式化】【MCP Server】【配置与归档】【快捷键】【关于】,
/// plus Web/Team-mode 【个人访问令牌 (PAT)】 and 【用户与权限】 tabs when authentication is active.
pub struct ManagementDrawerView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    web_tab_override: Option<WebSettingsTab>,

    general_panel: Option<Entity<GeneralSettingsPanelView>>,
    appearance_panel: Option<Entity<AppearanceSettingsPanelView>>,
    sql_format_panel: Option<Entity<SqlFormatSettingsPanelView>>,
    mcp_panel: Option<Entity<McpPanelView>>,
    config_archive_panel: Option<Entity<ConfigArchivePanelView>>,
    shortcuts_panel: Option<Entity<ShortcutsSettingsPanelView>>,
    about_panel: Option<Entity<AboutSettingsPanelView>>,
    pat_panel: Option<Entity<PersonalTokensPanelView>>,
    users_access_panel: Option<Entity<UsersAccessPanelView>>,
    _app_state_sub: Subscription,
}

impl ManagementDrawerView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            client,
            app_state,
            focus_handle: cx.focus_handle(),
            web_tab_override: None,
            general_panel: None,
            appearance_panel: None,
            sql_format_panel: None,
            mcp_panel: None,
            config_archive_panel: None,
            shortcuts_panel: None,
            about_panel: None,
            pat_panel: None,
            users_access_panel: None,
            _app_state_sub,
        }
    }

    fn select_settings_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.web_tab_override = None;
        self.app_state
            .update(cx, |s, cx| s.open_settings(Some(section), cx));
        cx.notify();
    }

    fn select_web_tab(&mut self, tab: WebSettingsTab, cx: &mut Context<Self>) {
        self.web_tab_override = Some(tab);
        cx.notify();
    }

    fn render_active_panel(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        if let Some(web_tab) = self.web_tab_override {
            return match web_tab {
                WebSettingsTab::PersonalTokens => self
                    .pat_panel
                    .get_or_insert_with(|| {
                        cx.new(|cx| PersonalTokensPanelView::new(client, app_state, window, cx))
                    })
                    .clone()
                    .into_any_element(),
                WebSettingsTab::UsersAccess => self
                    .users_access_panel
                    .get_or_insert_with(|| {
                        cx.new(|cx| {
                            UsersAccessPanelView::new(
                                client,
                                app_state,
                                RbacSubTab::Users,
                                window,
                                cx,
                            )
                        })
                    })
                    .clone()
                    .into_any_element(),
            };
        }
        match section {
            SettingsSection::General => self
                .general_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| GeneralSettingsPanelView::new(client, app_state, window, cx))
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
            SettingsSection::SqlFormat => self
                .sql_format_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SqlFormatSettingsPanelView::new(app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::Mcp => self
                .mcp_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| McpPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            SettingsSection::ConfigArchive => self
                .config_archive_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ConfigArchivePanelView::new(client, app_state, window, cx))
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
        let (section, tokens, locale, auth_enabled, is_admin) = {
            let st = self.app_state.read(cx);
            let auth_mode = if st.auth_state().auth_mode != AuthMode::Disabled {
                st.auth_state().auth_mode
            } else {
                st.platform().capabilities().auth_mode
            };
            let auth_enabled = auth_mode != AuthMode::Disabled;
            let is_admin = st
                .auth_state()
                .whoami
                .as_ref()
                .and_then(|w| w.role.as_deref())
                .is_none_or(|r| r.eq_ignore_ascii_case("ADMIN"));
            (
                st.settings_section,
                st.tokens(),
                st.locale(),
                auth_enabled,
                is_admin,
            )
        };
        if !auth_enabled {
            self.web_tab_override = None;
        } else if self.web_tab_override == Some(WebSettingsTab::UsersAccess) && !is_admin {
            self.web_tab_override = Some(WebSettingsTab::PersonalTokens);
        }
        let active_web_tab = self.web_tab_override;
        // Settings navigation is a static location list, so the current item only needs a neutral
        // fill; blue stays reserved for switches and focus inside the page.
        let active_pill_bg = ThemeTokens::color(tokens.surface_active);

        let mut web_tabs = Vec::new();
        if auth_enabled {
            web_tabs.push(WebSettingsTab::PersonalTokens);
            if is_admin {
                web_tabs.push(WebSettingsTab::UsersAccess);
            }
        }

        let nav_scroll = div()
            .id("mgmt-nav-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_MD))
            .py(px(SPACE_LG))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2XS))
                    .children(
                        SettingsSection::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(ix, sec)| {
                                let is_active = active_web_tab.is_none() && sec == section;
                                div()
                                    .id(("settings-nav-item", ix))
                                    .w_full()
                                    .min_w_0()
                                    .h(px(CONTROL_MD))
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
                                            if is_active { s } else { s.bg(press_bg) }
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_settings_section(sec, cx);
                                    }))
                                    .child(
                                        Icon::new(settings_section_icon(sec))
                                            .size(px(ICON_MD))
                                            .flex_shrink_0()
                                            .text_color(ThemeTokens::color(tokens.text)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .overflow_hidden()
                                            .truncate()
                                            .text_size(px(FONT_MD))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(sec.label_for(locale)),
                                    )
                            }),
                    )
                    .when(!web_tabs.is_empty(), |d| {
                        d.child(
                            div()
                                .my(px(SPACE_XS))
                                .h(px(1.0))
                                .w_full()
                                .bg(ThemeTokens::color(tokens.border_subtle)),
                        )
                        .children(web_tabs.into_iter().enumerate().map(|(ix, tab)| {
                            let is_active = active_web_tab == Some(tab);
                            div()
                                .id(("settings-web-nav-item", ix))
                                .w_full()
                                .min_w_0()
                                .h(px(CONTROL_MD))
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
                                        if is_active { s } else { s.bg(press_bg) }
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_web_tab(tab, cx);
                                }))
                                .child(
                                    Icon::new(tab.icon())
                                        .size(px(ICON_MD))
                                        .flex_shrink_0()
                                        .text_color(ThemeTokens::color(tokens.text)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .overflow_hidden()
                                        .truncate()
                                        .text_size(px(FONT_MD))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(tab.label_for(locale)),
                                )
                        }))
                    }),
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

        // The title shares the content column (`MGMT_CONTENT_MAX_W`, centered) so its left edge
        // lines up with the group captions and cards below at every window width.
        let (header_title, subtitle_tip) = match active_web_tab {
            Some(tab) => (tab.label_for(locale), tab.subtitle_for(locale)),
            None => (section.label_for(locale), section.subtitle_for(locale)),
        };
        let section_bar = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .h(px(PAGE_HEADER_HEIGHT))
            .px(px(SPACE_XL))
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .min_w_0()
                    .flex()
                    .child(
                        div()
                            .id("settings-page-title")
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_XL))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .tooltip(move |window, cx| Tooltip::new(subtitle_tip).build(window, cx))
                            .child(header_title),
                    ),
            );

        let panel_body = self.render_active_panel(section, window, cx);
        let body = if active_web_tab.is_none() && matches!(section, SettingsSection::ConfigArchive) {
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

/// Standalone first-class workbench tool view hosted inside `DocumentTabId::Tool(WorkspaceToolKind)`.
/// Provides full-width space without the System Settings left rail; multi-panel tool families
/// (`Diagnostics`, `Compare`, `ExportTransfer`) render top segmented sub-tabs.
pub struct WorkspaceToolView {
    tool_kind: WorkspaceToolKind,
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    cached_connection_id: Option<i64>,

    connections_panel: Option<Entity<ConnectionsPanelView>>,
    backup_panel: Option<Entity<BackupPanelView>>,
    sessions_panel: Option<Entity<SessionsPanelView>>,
    server_info_panel: Option<Entity<ServerInfoPanelView>>,
    pool_panel: Option<Entity<PoolOverviewPanelView>>,
    schema_diff_panel: Option<Entity<SchemaDiffPanelView>>,
    schema_snapshots_panel: Option<Entity<SchemaSnapshotsPanelView>>,
    data_diff_panel: Option<Entity<DataDiffPanelView>>,
    schema_export_panel: Option<Entity<SchemaExportPanelView>>,
    scheduled_exports_panel: Option<Entity<ScheduledExportsPanelView>>,
    data_transfer_panel: Option<Entity<DataTransferPanelView>>,
    migration_panel: Option<Entity<MigrationPanelView>>,
    data_search_panel: Option<Entity<DataSearchPanelView>>,
    audit_panel: Option<Entity<AuditLogPanelView>>,
    users_panel: Option<Entity<UsersAccessPanelView>>,
    access_panel: Option<Entity<UsersAccessPanelView>>,
    _app_state_sub: Subscription,
}

impl WorkspaceToolView {
    pub fn new(
        tool_kind: WorkspaceToolKind,
        client: Arc<dyn WorkbenchClient>,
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
            client,
            app_state,
            focus_handle: cx.focus_handle(),
            cached_connection_id: initial_conn_id,
            connections_panel: None,
            backup_panel: None,
            sessions_panel: None,
            server_info_panel: None,
            pool_panel: None,
            schema_diff_panel: None,
            schema_snapshots_panel: None,
            data_diff_panel: None,
            schema_export_panel: None,
            scheduled_exports_panel: None,
            data_transfer_panel: None,
            migration_panel: None,
            data_search_panel: None,
            audit_panel: None,
            users_panel: None,
            access_panel: None,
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
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        match section {
            ManagementSection::Connections => self
                .connections_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ConnectionsPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Backups => self
                .backup_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| BackupPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Sessions => self
                .sessions_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SessionsPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::ServerInfo => self
                .server_info_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ServerInfoPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Pool => self
                .pool_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| PoolOverviewPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::SchemaDiff => self
                .schema_diff_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SchemaDiffPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::SchemaSnapshots => self
                .schema_snapshots_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SchemaSnapshotsPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::DataDiff => self
                .data_diff_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataDiffPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::SchemaExport => self
                .schema_export_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| SchemaExportPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::ScheduledExports => self
                .scheduled_exports_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| ScheduledExportsPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::DataTransfer => self
                .data_transfer_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataTransferPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::DatabaseMigration => self
                .migration_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| MigrationPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Audit => self
                .audit_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AuditLogPanelView::new(client, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Users => self
                .users_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        UsersAccessPanelView::new(client, app_state, RbacSubTab::Users, window, cx)
                    })
                })
                .clone()
                .into_any_element(),
            ManagementSection::Access => self
                .access_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        UsersAccessPanelView::new(client, app_state, RbacSubTab::Access, window, cx)
                    })
                })
                .clone()
                .into_any_element(),
            _ => self
                .data_search_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataSearchPanelView::new(client, app_state, window, cx))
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
            let app_state_seg = self.app_state.clone();
            let seg =
                SegmentedControl::new("tool-seg-ctrl")
                    .md()
                    .items(sections.iter().enumerate().map(|(i, &sec)| {
                        let is_active = sec == section;
                        let disabled = section_requires_active_connection(sec) && !has_active_conn;
                        let st = app_state_seg.clone();
                        SegmentedOption::new(("tool-seg", i), section_label_for(sec, locale))
                            .selected(is_active)
                            .disabled(disabled)
                            .on_select(move |_, cx| {
                                st.update(cx, |s, cx| {
                                    s.set_tool_section(tool_kind, sec, cx);
                                });
                            })
                    }));
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .px(px(SPACE_XL))
                .pb(px(SPACE_MD))
                .bg(ThemeTokens::color(tokens.surface))
                .flex()
                .items_center()
                .child(seg)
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
        let subtitle_tip = section_subtitle_for(section, locale);
        let section_bar = div()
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
                    .child(
                        div()
                            .id("tool-page-title")
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_XL))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .tooltip(move |window, cx| Tooltip::new(subtitle_tip).build(window, cx))
                            .child(section_label_for(section, locale)),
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
                    .when(is_prod, |p| {
                        p.border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.38))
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
                    .child(connection_env_badge(conn.environment, &conn.tags, &tokens));
                if conn.readonly {
                    pill = pill.child(readonly_badge_for(locale, &tokens));
                }
                d.child(pill)
            });

        let own_padding = section_manages_own_padding(section) && !needs_conn;
        let mut body = div().flex_1().min_w_0().min_h_0().overflow_hidden();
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
    fn settings_and_standalone_tools_partition_all_15_desktop_sections() {
        assert_eq!(SettingsSection::ALL.len(), 7);
        assert!(SettingsSection::ALL.contains(&SettingsSection::SqlFormat));
        assert!(SettingsSection::ALL.contains(&SettingsSection::ConfigArchive));
        assert!(SettingsSection::ALL.contains(&SettingsSection::Mcp));
        assert!(
            WorkspaceToolKind::from_section(ManagementSection::Mcp).is_none(),
            "settings section Mcp must not be classified as a standalone tool"
        );

        let all_tools = [
            WorkspaceToolKind::Connections,
            WorkspaceToolKind::Backups,
            WorkspaceToolKind::Diagnostics,
            WorkspaceToolKind::Compare,
            WorkspaceToolKind::ExportTransfer,
            WorkspaceToolKind::DataSearch,
            WorkspaceToolKind::Audit,
        ];
        let mut combined = HashSet::from([ManagementSection::Mcp]);
        for kind in all_tools {
            for &sec in kind.sections() {
                assert!(combined.insert(sec), "duplicate section {sec:?}");
                assert_eq!(WorkspaceToolKind::from_section(sec), Some(kind));
                assert!(!section_label_for(sec, Locale::ZhCn).is_empty());
            }
        }
        assert_eq!(combined.len(), 15);
        assert!(combined.contains(&ManagementSection::Pool));
        assert!(!combined.contains(&ManagementSection::Users));
        assert!(!combined.contains(&ManagementSection::Access));
    }

    #[test]
    fn active_connection_gating_matches_spec() {
        assert!(!section_requires_active_connection(
            ManagementSection::Connections
        ));
        assert!(!section_requires_active_connection(ManagementSection::Pool));
        assert!(!section_requires_active_connection(ManagementSection::Mcp));
        assert!(!section_requires_active_connection(
            ManagementSection::Audit
        ));
        assert!(!section_requires_active_connection(
            ManagementSection::DataSearch
        ));
        assert!(section_requires_active_connection(
            ManagementSection::Backups
        ));
        assert!(section_requires_active_connection(
            ManagementSection::Sessions
        ));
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
