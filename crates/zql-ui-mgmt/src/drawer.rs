use crate::{
    backup_panel::BackupPanelView,
    connections_panel::ConnectionsPanelView,
    data_panels::{
        DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
        SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
    },
    governance_panels::AuditLogPanelView,
    mcp_panel::McpPanelView,
    migration_panel::MigrationPanelView,
    ops_panels::{PoolPanelView, ServerInfoPanelView, SessionsPanelView},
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
        tooltip::Tooltip,
    },
    div, px,
};
use zql_core::{Environment, ManagementSection};
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, FONT_MD, FONT_SM, FONT_XL, FONT_XS, ICON_LG, ICON_SM, ICON_XS,
    PAGE_HEADER_HEIGHT, PanelEmpty, ROW_MENU, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
    SPACE_XS, ThemeMode, ThemeTokens, WorkspaceToolKind, connection_avatar, connection_env_badge,
    readonly_badge, segmented_trough,
};

/// Width of the management workspace left navigation rail (`docs/agents/gpui.md` §1).
pub const MGMT_NAV_WIDTH: f32 = 184.0;

/// Width cap of the active-connection name shown in connection-scoped page headers.
const MGMT_HEADER_CONN_MAX_W: f32 = 200.0;
use std::sync::Arc;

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

/// System Settings left-rail topology (strictly system-level settings: MCP integration,
/// connection pool tuning, audit governance + appearance theme cards; Connections and
/// operational/data tools live in standalone `WorkspaceToolView` tabs).
pub const MANAGEMENT_NAV_GROUPS: &[NavGroupSpec] = &[
    NavGroupSpec {
        id: "integrations",
        label: "外部集成",
        entries: &[NavEntrySpec {
            id: "mcp",
            label: "MCP Server",
            icon: IconName::Plug,
            sections: &[ManagementSection::Mcp],
        }],
    },
    NavGroupSpec {
        id: "performance",
        label: "性能与连接池",
        entries: &[NavEntrySpec {
            id: "pool",
            label: "连接池配置",
            icon: IconName::Server,
            sections: &[ManagementSection::Pool],
        }],
    },
    NavGroupSpec {
        id: "governance",
        label: "安全与治理",
        entries: &[NavEntrySpec {
            id: "audit",
            label: "审计日志",
            icon: IconName::FileText,
            sections: &[ManagementSection::Audit],
        }],
    },
];

pub fn section_label(section: ManagementSection) -> &'static str {
    match section {
        ManagementSection::Connections => "连接管理",
        ManagementSection::Backups => "备份与恢复",
        ManagementSection::Sessions => "活动会话与锁链",
        ManagementSection::ServerInfo => "服务器信息",
        ManagementSection::Pool => "连接池监控",
        ManagementSection::SchemaDiff => "结构对比",
        ManagementSection::SchemaSnapshots => "结构快照与漂移",
        ManagementSection::DataDiff => "数据对比",
        ManagementSection::SchemaExport => "Schema 批量导出",
        ManagementSection::ScheduledExports => "定时查询导出",
        ManagementSection::DataTransfer => "跨连接传输",
        ManagementSection::DatabaseMigration => "异构数据库迁移",
        ManagementSection::DataSearch => "全库数据检索",
        ManagementSection::Mcp => "MCP Server",
        ManagementSection::Audit => "审计日志",
        ManagementSection::Users => "用户管理",
        ManagementSection::Access => "访问策略与 PAT",
    }
}

fn section_subtitle(section: ManagementSection) -> &'static str {
    match section {
        ManagementSection::Connections => "管理数据库连接配置、SSH 隧道、分级驱动运行时与加密归档",
        ManagementSection::Backups => "配置定时备份策略、SHA-256 完整性校验、恢复预检与远程文件存储",
        ManagementSection::Sessions => "查看实时活动会话、死锁环与锁等待阻塞链",
        ManagementSection::ServerInfo => "探测目标数据库方言版本与可编程对象能力矩阵",
        ManagementSection::Pool => "监控活跃连接池状态并调整全局单池上限",
        ManagementSection::SchemaDiff => "对比两个连接或 Schema 的表结构差异并生成迁移 DDL",
        ManagementSection::SchemaSnapshots => "捕获去重结构快照、定时基线并诊断结构漂移",
        ManagementSection::DataDiff => "基于主键哈希对比两张表的行级差异并生成同步脚本",
        ManagementSection::SchemaExport => "按拓扑依赖顺序批量导出 Schema 对象 DDL",
        ManagementSection::ScheduledExports => "配置 Cron 定时查询导出任务与历史产物下载",
        ManagementSection::DataTransfer => "跨连接流式表数据或查询结果传输与后台执行",
        ManagementSection::DatabaseMigration => "11 种方言异构迁移评估、在线直迁与 .zqlpkg 迁移包",
        ManagementSection::DataSearch => "在指定连接与 Schema 下检索匹配数据并一键钻取查询",
        ManagementSection::Mcp => "配置嵌入式 Streamable HTTP MCP 服务、Agent 密钥与连接授权",
        ManagementSection::Audit => "检索不可篡改审计日志、校验 SHA-256 哈希链与导出 CSV",
        ManagementSection::Users => "管理本地系统用户与角色权限",
        ManagementSection::Access => "管理用户组、连接级细粒度访问策略与个人访问令牌",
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

fn nav_group_accent(group_id: &str, tokens: &ThemeTokens) -> u32 {
    match group_id {
        "ops" | "performance" => tokens.primary,
        "data" => tokens.object_matview,
        "integrations" => tokens.object_routine,
        "governance" => tokens.warning,
        _ => tokens.primary,
    }
}

/// Top-level miniature UI preview card for Light / Dark theme switching (no outer `settings_card`
/// wrapper, strictly single-layer per `docs/agents/gpui.md` §1.1.3).
fn render_theme_preview_card(
    id: (&'static str, usize),
    target_mode: ThemeMode,
    label: &'static str,
    selected: bool,
    current_tokens: &ThemeTokens,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let preview = ThemeTokens::for_mode(target_mode);
    let ring_color = if selected {
        ThemeTokens::color(current_tokens.primary)
    } else {
        ThemeTokens::color(current_tokens.border)
    };
    let card_bg = if selected {
        ThemeTokens::color_alpha(
            current_tokens.primary,
            if current_tokens.mode.is_dark() {
                0.15
            } else {
                0.08
            },
        )
    } else {
        ThemeTokens::color(current_tokens.surface_raised)
    };
    let hover_border = ThemeTokens::color(current_tokens.primary);

    // Miniature 34px Winc dual-floating-panel window illustration using exact target ThemeTokens
    let mini_screen = div()
        .w_full()
        .h(px(34.0))
        .p(px(3.0))
        .rounded(ThemeTokens::radius_xs())
        .bg(ThemeTokens::color(preview.app_bg))
        .flex()
        .flex_row()
        .gap(px(2.5))
        .overflow_hidden()
        .child(
            // Mini sidebar panel
            div()
                .w(px(17.0))
                .h_full()
                .p(px(2.5))
                .rounded(px(2.0))
                .bg(ThemeTokens::color(preview.panel))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(2.5))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(preview.primary)),
                )
                .child(
                    div()
                        .w(px(11.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(preview.object_matview)),
                )
                .child(
                    div()
                        .w(px(8.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(preview.text_disabled)),
                ),
        )
        .child(
            // Mini main editor + result surface
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(2.5))
                .rounded(px(2.0))
                .bg(ThemeTokens::color(preview.surface))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .w(px(12.0))
                                .h(px(2.5))
                                .rounded(px(1.0))
                                .bg(ThemeTokens::color(preview.code_keyword)),
                        )
                        .child(
                            div()
                                .w(px(10.0))
                                .h(px(2.5))
                                .rounded(px(1.0))
                                .bg(ThemeTokens::color(preview.code_string)),
                        ),
                )
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(preview.code_number)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(5.0))
                        .rounded(px(1.5))
                        .bg(ThemeTokens::color(preview.surface_subtle)),
                ),
        );

    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .p(px(SPACE_XS))
        .rounded(ThemeTokens::radius_md())
        .bg(card_bg)
        .border_1()
        .border_color(ring_color)
        .cursor_pointer()
        .hover(move |s| s.border_color(hover_border))
        .flex()
        .flex_col()
        .gap(px(SPACE_XS))
        .child(mini_screen)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .px(px(SPACE_2XS))
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .font_weight(if selected {
                            gpui_kit::FontWeight::SEMIBOLD
                        } else {
                            gpui_kit::FontWeight::NORMAL
                        })
                        .text_color(ThemeTokens::color(if selected {
                            current_tokens.primary
                        } else {
                            current_tokens.text_secondary
                        }))
                        .child(label),
                )
                .when_some(selected.then_some(()), |d, _| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(current_tokens.primary)),
                    )
                }),
        )
}

/// Look up the parent navigation entry (and its merged sub-tabs) for any `ManagementSection`.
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

/// Unified 1100px Management Drawer hosting all 18 ZQL administrative & operational sections
/// across 4 navigation groups with merged top sub-tabs.
pub struct ManagementDrawerView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    cached_connection_id: Option<i64>,

    // Lazily instantiated panel entities (created on first visit for instant startup)
    connections_panel: Option<Entity<ConnectionsPanelView>>,
    backup_panel: Option<Entity<BackupPanelView>>,
    sessions_panel: Option<Entity<SessionsPanelView>>,
    server_info_panel: Option<Entity<ServerInfoPanelView>>,
    pool_panel: Option<Entity<PoolPanelView>>,
    schema_diff_panel: Option<Entity<SchemaDiffPanelView>>,
    schema_snapshots_panel: Option<Entity<SchemaSnapshotsPanelView>>,
    data_diff_panel: Option<Entity<DataDiffPanelView>>,
    schema_export_panel: Option<Entity<SchemaExportPanelView>>,
    scheduled_exports_panel: Option<Entity<ScheduledExportsPanelView>>,
    data_transfer_panel: Option<Entity<DataTransferPanelView>>,
    migration_panel: Option<Entity<MigrationPanelView>>,
    data_search_panel: Option<Entity<DataSearchPanelView>>,
    mcp_panel: Option<Entity<McpPanelView>>,
    audit_panel: Option<Entity<AuditLogPanelView>>,
    _app_state_sub: Subscription,
}

impl ManagementDrawerView {
    pub fn new(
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
            services,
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
            mcp_panel: None,
            audit_panel: None,
            _app_state_sub,
        }
    }

    /// Drop all connection-scoped cached panels whenever the active connection changes so they
    /// never display stale metadata/data from the previous connection.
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

    fn select_section(&self, section: ManagementSection, cx: &mut Context<Self>) {
        self.app_state
            .update(cx, |s, cx| s.open_settings(Some(section), cx));
    }

    fn render_active_panel(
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
            ManagementSection::Pool => self
                .pool_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| PoolPanelView::new(services, app_state, window, cx))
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
            ManagementSection::DataSearch => self
                .data_search_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| DataSearchPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Mcp => self
                .mcp_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| McpPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Audit | ManagementSection::Users | ManagementSection::Access => self
                .audit_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AuditLogPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
        }
    }
}

impl Render for ManagementDrawerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (raw_section, tokens, theme_mode, active_conn_id, active_conn) = {
            let st = self.app_state.read(cx);
            (
                st.management_section,
                st.tokens(),
                st.theme_mode,
                st.active_connection_id,
                st.active_connection().cloned(),
            )
        };
        let section = match raw_section {
            ManagementSection::Pool => ManagementSection::Pool,
            ManagementSection::Audit | ManagementSection::Users | ManagementSection::Access => {
                ManagementSection::Audit
            }
            _ => ManagementSection::Mcp,
        };
        self.invalidate_connection_scoped_panels(active_conn_id);

        let active_entry = nav_entry_for_section(section);
        let merged_sub_tabs = active_entry
            .filter(|e| e.sections.len() > 1)
            .map(|e| e.sections);

        let has_active_conn = active_conn.is_some();
        let is_dark = theme_mode == ThemeMode::Dark;

        // Winc 184px left navigation rail (`surface_subtle` rail tone, domain-colored group dots,
        // crisp cobalt-tinted active capsule with 1px ring + left rail, and top-level dual theme preview cards)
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
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_SM))
            .py(px(SPACE_MD))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_MD))
                    .children(MANAGEMENT_NAV_GROUPS.iter().enumerate().map(|(g_ix, group)| {
                        let group_accent = nav_group_accent(group.id, &tokens);
                        let mut grp = div().flex().flex_col().gap(px(SPACE_2XS));
                        if g_ix > 0 {
                            grp = grp
                                .pt(px(SPACE_SM))
                                .border_t_1()
                                .border_color(ThemeTokens::color(tokens.border));
                        }
                        grp.child(
                            div()
                                .px(px(SPACE_MD))
                                .py(px(SPACE_XS))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .size(px(5.0))
                                        .rounded(px(99.0))
                                        .bg(ThemeTokens::color(group_accent))
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(group.label),
                                ),
                        )
                        .children(group.entries.iter().map(|entry| {
                            let is_active = entry.sections.contains(&section);
                            let all_need_conn = entry
                                .sections
                                .iter()
                                .all(|s| section_requires_active_connection(*s));
                            let disabled = all_need_conn && !has_active_conn;
                            let target_sec = if !has_active_conn {
                                entry
                                    .sections
                                    .iter()
                                    .copied()
                                    .find(|s| !section_requires_active_connection(*s))
                                    .unwrap_or(entry.sections[0])
                            } else {
                                entry.sections[0]
                            };
                            let mut row = div()
                                .id(entry.id)
                                .relative()
                                .h(px(ROW_MENU))
                                .px(px(SPACE_MD))
                                .rounded(ThemeTokens::radius_md())
                                .bg(if is_active {
                                    active_pill_bg
                                } else {
                                    ThemeTokens::transparent()
                                })
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD));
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
                            if disabled {
                                row = row
                                    .opacity(0.45)
                                    .cursor_default()
                                    .tooltip(|window, cx| {
                                        Tooltip::new("请先在「连接管理」中选择活动数据库连接")
                                            .build(window, cx)
                                    });
                            } else {
                                row = row
                                    .cursor_pointer()
                                    .hover(|s| {
                                        if is_active {
                                            s
                                        } else {
                                            s.bg(ThemeTokens::color(tokens.surface_hover))
                                        }
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_section(target_sec, cx);
                                        }),
                                    );
                            }
                            row.child(
                                Icon::new(entry.icon)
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
                                    .child(entry.label),
                            )
                        }))
                    })),
            );

        let theme_footer = div()
            .w_full()
            .flex_shrink_0()
            .px(px(SPACE_SM))
            .py(px(SPACE_SM))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .px(px(SPACE_XS))
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child("外观主题"),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap(px(SPACE_XS))
                    .children(
                        [
                            (ThemeMode::Light, "浅色"),
                            (ThemeMode::Dark, "深色"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, (mode, lbl))| {
                            render_theme_preview_card(
                                ("mgmt-theme-card", ix),
                                mode,
                                lbl,
                                theme_mode == mode,
                                &tokens,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if this.app_state.read(cx).theme_mode != mode {
                                        this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
                                    }
                                }),
                            )
                        }),
                    ),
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
            .child(nav_scroll)
            .child(theme_footer);

        // Unified segmented trough sub-tabs (below the single-row page header) when an entry merges sections
        let sub_tabs_bar = merged_sub_tabs.map(|secs| {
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
                    segmented_trough(&tokens).children(secs.iter().enumerate().map(|(i, &sec)| {
                        let is_active = sec == section;
                        let disabled =
                            section_requires_active_connection(sec) && !has_active_conn;
                        let mut item = div()
                            .id(("mgmt-seg", i))
                            .h(px(ROW_MENU - 2.0))
                            .px(px(SPACE_LG))
                            .rounded(ThemeTokens::radius_sm())
                            .flex()
                            .items_center()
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
                                        this.select_section(sec, cx);
                                    }),
                                );
                        }
                        item.child(section_label(sec))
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
                    format!("「{}」需要先选择一个活动数据库连接", section_label(section)),
                    Some("请先在左侧「连接管理」中创建或切换到一个数据库连接。".into()),
                    &tokens,
                ))
                .child(
                    Button::new("mgmt-goto-conns")
                        .primary()
                        .label("前往连接管理")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.select_section(ManagementSection::Connections, cx);
                        })),
                )
                .into_any_element()
        } else {
            self.render_active_panel(section, window, cx)
        };

        // Single-row Winc page header (`PAGE_HEADER_HEIGHT`): FONT_XL title + same-line FONT_SM muted
        // subtitle (truncated), and — only for connection-scoped sections — the active connection.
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
                            .child(section_label(section)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(section_subtitle(section)),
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
                    pill = pill.child(readonly_badge(&tokens));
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
                    .when_some(sub_tabs_bar, |d, bar| d.child(bar))
                    .child(body.child(panel_body)),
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
        let (section, tokens, active_conn_id, active_conn) = {
            let st = self.app_state.read(cx);
            (
                st.active_tool_section(self.tool_kind),
                st.tokens(),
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
                    segmented_trough(&tokens).children(sections.iter().enumerate().map(|(i, &sec)| {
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
                        item.child(section_label(sec))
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
                    format!("「{}」需要先选择一个活动数据库连接", section_label(section)),
                    Some("请先在「连接管理」中创建或切换到一个数据库连接。".into()),
                    &tokens,
                ))
                .child(
                    Button::new("tool-goto-conns")
                        .primary()
                        .label("打开连接管理")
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
                            .child(section_label(section)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(section_subtitle(section)),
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
                    pill = pill.child(readonly_badge(&tokens));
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
    fn settings_and_standalone_tools_partition_all_15_desktop_sections() {
        assert_eq!(MANAGEMENT_NAV_GROUPS.len(), 3);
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
        assert_eq!(settings_secs.len(), 3);
        assert!(!settings_secs.contains(&ManagementSection::Connections));

        let all_tools = [
            WorkspaceToolKind::Connections,
            WorkspaceToolKind::Backups,
            WorkspaceToolKind::Diagnostics,
            WorkspaceToolKind::Compare,
            WorkspaceToolKind::ExportTransfer,
            WorkspaceToolKind::DataSearch,
        ];
        let mut combined = settings_secs;
        for kind in all_tools {
            for &sec in kind.sections() {
                assert!(combined.insert(sec), "duplicate section {sec:?}");
                assert_eq!(WorkspaceToolKind::from_section(sec), Some(kind));
                assert!(!section_label(sec).is_empty());
            }
        }
        assert_eq!(combined.len(), 15);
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
}
