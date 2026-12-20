use crate::{
    backup_panel::BackupPanelView,
    connections_panel::ConnectionsPanelView,
    data_panels::{
        DataDiffPanelView, DataSearchPanelView, DataTransferPanelView, ScheduledExportsPanelView,
        SchemaDiffPanelView, SchemaExportPanelView, SchemaSnapshotsPanelView,
        TableRelationsPanelView,
    },
    governance_panels::{AccessManagementPanelView, AuditLogPanelView, UserManagementPanelView},
    mcp_panel::McpPanelView,
    migration_panel::MigrationPanelView,
    ops_panels::{PoolPanelView, ServerInfoPanelView, SessionsPanelView},
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::ManagementSection;
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, FONT_MD, FONT_SM, FONT_XS, PanelEmpty, ThemeTokens,
};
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

/// Exact 4-group, 10-nav-entry, 18-section Management Drawer topology (`ORIGINAL_SPEC.md` §2.6).
pub const MANAGEMENT_NAV_GROUPS: &[NavGroupSpec] = &[
    NavGroupSpec {
        id: "ops",
        label: "连接与运维",
        entries: &[
            NavEntrySpec {
                id: "connections",
                label: "连接管理",
                icon: IconName::Database,
                sections: &[ManagementSection::Connections],
            },
            NavEntrySpec {
                id: "backups",
                label: "备份与恢复",
                icon: IconName::Save,
                sections: &[ManagementSection::Backups],
            },
            NavEntrySpec {
                id: "status",
                label: "运行状态",
                icon: IconName::Server,
                sections: &[
                    ManagementSection::Sessions,
                    ManagementSection::ServerInfo,
                    ManagementSection::Pool,
                ],
            },
        ],
    },
    NavGroupSpec {
        id: "data",
        label: "数据与结构",
        entries: &[
            NavEntrySpec {
                id: "compare",
                label: "对比与漂移",
                icon: IconName::Layers,
                sections: &[
                    ManagementSection::SchemaDiff,
                    ManagementSection::SchemaSnapshots,
                    ManagementSection::DataDiff,
                ],
            },
            NavEntrySpec {
                id: "export-transfer",
                label: "导出与传输",
                icon: IconName::Download,
                sections: &[
                    ManagementSection::SchemaExport,
                    ManagementSection::ScheduledExports,
                    ManagementSection::DataTransfer,
                    ManagementSection::DatabaseMigration,
                ],
            },
            NavEntrySpec {
                id: "table-relations",
                label: "表关系",
                icon: IconName::Link,
                sections: &[ManagementSection::TableRelations],
            },
            NavEntrySpec {
                id: "data-search",
                label: "数据检索",
                icon: IconName::Search,
                sections: &[ManagementSection::DataSearch],
            },
        ],
    },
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
        id: "governance",
        label: "安全与治理",
        entries: &[
            NavEntrySpec {
                id: "audit",
                label: "审计日志",
                icon: IconName::FileText,
                sections: &[ManagementSection::Audit],
            },
            NavEntrySpec {
                id: "identity",
                label: "用户与权限",
                icon: IconName::Lock,
                sections: &[ManagementSection::Users, ManagementSection::Access],
            },
        ],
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
        ManagementSection::TableRelations => "表关系管理",
        ManagementSection::DataSearch => "全库数据检索",
        ManagementSection::Mcp => "MCP Server",
        ManagementSection::Audit => "审计日志",
        ManagementSection::Users => "用户管理",
        ManagementSection::Access => "访问策略与 PAT",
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
            | ManagementSection::TableRelations
            | ManagementSection::DataSearch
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
    table_relations_panel: Option<Entity<TableRelationsPanelView>>,
    data_search_panel: Option<Entity<DataSearchPanelView>>,
    mcp_panel: Option<Entity<McpPanelView>>,
    audit_panel: Option<Entity<AuditLogPanelView>>,
    users_panel: Option<Entity<UserManagementPanelView>>,
    access_panel: Option<Entity<AccessManagementPanelView>>,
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
            table_relations_panel: None,
            data_search_panel: None,
            mcp_panel: None,
            audit_panel: None,
            users_panel: None,
            access_panel: None,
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
            self.table_relations_panel = None;
            self.data_search_panel = None;
        }
    }

    fn select_section(&self, section: ManagementSection, cx: &mut Context<Self>) {
        self.app_state
            .update(cx, |s, cx| s.open_management(section, cx));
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
            ManagementSection::TableRelations => self
                .table_relations_panel
                .get_or_insert_with(|| cx.new(|cx| TableRelationsPanelView::new(services, app_state, cx)))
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
            ManagementSection::Audit => self
                .audit_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AuditLogPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Users => self
                .users_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| UserManagementPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
            ManagementSection::Access => self
                .access_panel
                .get_or_insert_with(|| {
                    cx.new(|cx| AccessManagementPanelView::new(services, app_state, window, cx))
                })
                .clone()
                .into_any_element(),
        }
    }
}

impl Render for ManagementDrawerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (section, tokens, active_conn_id, active_conn_name) = {
            let st = self.app_state.read(cx);
            (
                st.management_section,
                st.tokens(),
                st.active_connection_id,
                st.active_connection().map(|c| c.name.clone()),
            )
        };
        self.invalidate_connection_scoped_panels(active_conn_id);

        let active_entry = nav_entry_for_section(section);
        let merged_sub_tabs = active_entry
            .filter(|e| e.sections.len() > 1)
            .map(|e| e.sections);

        let has_active_conn = active_conn_name.is_some();

        // Precision 172px left navigation rail (Zed × Winc monochrome hierarchy)
        let left_rail = div()
            .id("mgmt-nav-rail")
            .w(px(172.0))
            .h_full()
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border))
            .min_h_0()
            .overflow_y_scrollbar()
            .py(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(MANAGEMENT_NAV_GROUPS.iter().map(|group| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(3.0))
                                    .text_size(px(FONT_XS))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(group.label),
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
                                    .h(px(28.0))
                                    .px(px(12.0))
                                    .bg(if is_active {
                                        ThemeTokens::color(tokens.surface_active)
                                    } else {
                                        ThemeTokens::color_alpha(0x000000, 0.0)
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0));
                                if disabled {
                                    row = row.opacity(0.45).cursor_default();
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
                                if is_active {
                                    row = row.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .top(px(4.0))
                                            .bottom(px(4.0))
                                            .w(px(2.0))
                                            .bg(ThemeTokens::color(tokens.primary)),
                                    );
                                }
                                row.child(
                                    Icon::new(entry.icon)
                                        .size(px(13.5))
                                        .text_color(ThemeTokens::color(if is_active {
                                            tokens.primary
                                        } else {
                                            tokens.text_secondary
                                        })),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .font_weight(if is_active {
                                            gpui_kit::FontWeight::MEDIUM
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

        // Flat precision inline sub-tabs when entry groups multiple sections
        let sub_tabs_bar = merged_sub_tabs.map(|secs| {
            div()
                .flex()
                .items_center()
                .h_full()
                .gap(px(2.0))
                .children(secs.iter().enumerate().map(|(i, &sec)| {
                    let is_active = sec == section;
                    let disabled =
                        section_requires_active_connection(sec) && !has_active_conn;
                    let mut item = div()
                        .id(("mgmt-seg", i))
                        .relative()
                        .h_full()
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .text_size(px(FONT_SM))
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
                    if disabled {
                        item = item.opacity(0.45).cursor_default();
                    } else {
                        item = item
                            .cursor_pointer()
                            .hover(|s| s.text_color(ThemeTokens::color(tokens.text)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.select_section(sec, cx);
                                }),
                            );
                    }
                    if is_active {
                        item = item.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(2.0))
                                .bg(ThemeTokens::color(tokens.primary)),
                        );
                    }
                    item.child(section_label(sec))
                }))
        });

        let needs_conn = section_requires_active_connection(section) && !has_active_conn;
        let panel_body = if needs_conn {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(PanelEmpty::render(
                    IconName::Database,
                    format!("「{}」需要先选择一个活动数据库连接", section_label(section)),
                    Some("请先在左侧「连接管理」中创建或切换到一个数据库连接。".into()),
                    &tokens,
                ))
                .child(
                    Button::new("mgmt-goto-conns")
                        .primary()
                        .small()
                        .label("前往连接管理")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.select_section(ManagementSection::Connections, cx);
                        })),
                )
                .into_any_element()
        } else {
            self.render_active_panel(section, window, cx)
        };

        let section_bar = div()
            .w_full()
            .h(px(34.0))
            .flex_shrink_0()
            .px(px(14.0))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Icon::new(active_entry.map_or(IconName::Settings, |e| e.icon))
                                    .size(px(13.5))
                                    .text_color(ThemeTokens::color(tokens.text_secondary)),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(section_label(section)),
                            ),
                    )
                    .when_some(sub_tabs_bar, |d, bar| d.child(bar)),
            )
            .when_some(active_conn_name, |d, cname| {
                d.child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("当前连接: {cname}")),
                )
            });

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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .p(px(14.0))
                            .child(panel_body),
                    ),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn nav_groups_cover_exact_18_sections_across_4_groups() {
        assert_eq!(MANAGEMENT_NAV_GROUPS.len(), 4);
        let mut seen = HashSet::new();
        for g in MANAGEMENT_NAV_GROUPS {
            for e in g.entries {
                for &sec in e.sections {
                    assert!(seen.insert(sec), "duplicate section {sec:?}");
                    assert!(nav_entry_for_section(sec).is_some());
                    assert!(!section_label(sec).is_empty());
                }
            }
        }
        assert_eq!(seen.len(), 18);
    }

    #[test]
    fn active_connection_gating_matches_spec() {
        assert!(!section_requires_active_connection(ManagementSection::Connections));
        assert!(!section_requires_active_connection(ManagementSection::Pool));
        assert!(!section_requires_active_connection(ManagementSection::Mcp));
        assert!(!section_requires_active_connection(ManagementSection::Audit));
        assert!(section_requires_active_connection(ManagementSection::Backups));
        assert!(section_requires_active_connection(ManagementSection::Sessions));
        assert!(section_requires_active_connection(ManagementSection::DataSearch));
    }
}
