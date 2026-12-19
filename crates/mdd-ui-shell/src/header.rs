use crate::{
    primitives::{db_type_badge, env_badge, readonly_badge, status_dot},
    state::{AppState, WorkbenchEvent},
    theme::{FONT_MD, FONT_SM, FONT_XS, HEADER_HEIGHT, ThemeTokens, WIDE_DOCK_BREAKPOINT},
};
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, px,
};
use mdd_core::{Environment, ManagementSection};

/// Top application header with Explorer toggle, brand title, wide-screen contextual `HeaderDock`,
/// searchable connection switcher, docked per-tab schema picker, background tasks indicator,
/// Management Drawer button, Light/Dark theme toggle, and Error Center badge.
pub struct AppHeaderView {
    app_state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl AppHeaderView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _subscriptions: vec![obs],
        }
    }
}

impl Render for AppHeaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w: f32 = window.viewport_size().width.into();
        let is_wide = viewport_w >= WIDE_DOCK_BREAKPOINT;

        let (
            tokens,
            explorer_collapsed,
            active_conn,
            sorted_conns,
            fav_conns,
            active_tab,
            schemas,
            header_dock,
            active_ops,
            error_count,
            is_dark,
        ) = {
            let state = self.app_state.read(cx);
            let schemas = state
                .active_catalog()
                .map(|c| c.schemas.clone())
                .unwrap_or_default();
            (
                state.tokens(),
                state.explorer_collapsed,
                state.active_connection().cloned(),
                state
                    .sorted_connections()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>(),
                state.favorite_connection_ids.clone(),
                state.active_tab().cloned(),
                schemas,
                state.header_dock.clone(),
                state.active_operations.clone(),
                state.error_logs.len(),
                state.theme_mode.is_dark(),
            )
        };

        let app_state_for_conn = self.app_state.clone();
        let app_state_for_schema = self.app_state.clone();
        let app_state_for_ops = self.app_state.clone();

        // Left: Explorer toggle + Brand
        let left_group = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0()
            .child(
                Button::new("header-toggle-explorer")
                    .ghost()
                    .small()
                    .icon(IconName::PanelLeft)
                    .tooltip(if explorer_collapsed {
                        "展开资源浏览器 (⌘B)"
                    } else {
                        "收起资源浏览器 (⌘B)"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.primary_soft))
                            .border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.primary, 0.25))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Database)
                                    .size(px(15.0))
                                    .text_color(ThemeTokens::color(tokens.primary)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("MyDataDev"),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("数据库工作台"),
                            ),
                    ),
            );

        // Center: wide-screen contextual HeaderDock (>= 1200px)
        let center_dock = if is_wide && (!header_dock.actions.is_empty() || header_dock.badge_text.is_some()) {
            let mut dock = div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .border_l_1()
                .border_color(ThemeTokens::color(tokens.border_subtle));
            for action in header_dock.actions {
                let action_id = action.id.clone();
                let mut btn = Button::new(SharedString::from(format!("dock-act-{action_id}")))
                    .small()
                    .label(action.label)
                    .disabled(action.disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = action_id.clone();
                        this.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::HeaderDockActionClicked(id));
                        });
                    }));
                if action.primary {
                    btn = btn.primary();
                } else if action.danger {
                    btn = btn.danger();
                } else {
                    btn = btn.ghost();
                }
                if let Some(sc) = action.shortcut {
                    btn = btn.tooltip(sc);
                }
                dock = dock.child(btn);
            }
            if let Some(badge) = header_dock.badge_text {
                dock = dock.child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(badge),
                );
            }
            dock
        } else {
            div()
        };

        // Connection Switcher dropdown button
        let conn_label = active_conn
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "选择数据库连接".to_string());
        let conn_dot_color = match active_conn.as_ref() {
            Some(c) if c.environment == Environment::Prod => tokens.danger,
            Some(_) => tokens.success,
            None => tokens.text_secondary,
        };

        let mut conn_trigger_row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(status_dot(conn_dot_color))
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(conn_label),
            );
        if let Some(ref c) = active_conn {
            conn_trigger_row = conn_trigger_row
                .child(db_type_badge(c.db_type, &tokens))
                .child(env_badge(c.environment, &tokens));
            if c.readonly {
                conn_trigger_row = conn_trigger_row.child(readonly_badge(&tokens));
            }
        }

        let active_conn_id = active_conn.as_ref().map(|c| c.id);
        let conn_switcher = Button::new("header-conn-switcher")
            .ghost()
            .small()
            .dropdown_caret(true)
            .child(conn_trigger_row)
            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                menu = menu.min_w(px(300.0)).max_h(px(380.0)).scrollable(true);
                if sorted_conns.is_empty() {
                    menu = menu.item(
                        PopupMenuItem::new("暂无连接 — 点击「管理」新建").disabled(true),
                    );
                } else {
                    for c in &sorted_conns {
                        let cid = c.id;
                        let selected = active_conn_id == Some(cid);
                        let is_fav = fav_conns.contains(&cid);
                        let prefix = if is_fav { "★ " } else { "" };
                        let env_suffix = if c.environment == Environment::Prod {
                            " [生产]"
                        } else if c.environment == Environment::Test {
                            " [测试]"
                        } else {
                            ""
                        };
                        let ro_suffix = if c.readonly { " [只读]" } else { "" };
                        let label = format!(
                            "{}{} ({}){}{}",
                            prefix,
                            c.name,
                            c.db_type.label(),
                            env_suffix,
                            ro_suffix
                        );
                        let state = app_state_for_conn.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(selected)
                                .on_click(move |_, _, cx| {
                                    state.update(cx, |s, cx| s.select_connection(cid, cx));
                                }),
                        );
                    }
                }
                let state_mgmt = app_state_for_conn.clone();
                menu.separator().item(
                    PopupMenuItem::new("管理数据库连接...")
                        .icon(IconName::Settings)
                        .on_click(move |_, _, cx| {
                            state_mgmt.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }),
                )
            });

        // Docked per-tab Schema selector (shown when active tab exists and schemas are loaded)
        let schema_selector = if let Some(ref tab) = active_tab {
            let current_schema = tab
                .execution_schema
                .clone()
                .unwrap_or_else(|| "默认 Schema".to_string());
            let tab_id = tab.id.clone();
            let schemas_clone = schemas.clone();
            Some(
                Button::new("header-tab-schema")
                    .ghost()
                    .small()
                    .icon(IconName::Layers)
                    .label(current_schema)
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                        menu = menu.min_w(px(200.0)).max_h(px(320.0)).scrollable(true);
                        if schemas_clone.is_empty() {
                            menu = menu.item(PopupMenuItem::new("暂无 Schema").disabled(true));
                        } else {
                            for sc in &schemas_clone {
                                let sc_val = sc.clone();
                                let tid = tab_id.clone();
                                let st = app_state_for_schema.clone();
                                menu = menu.item(PopupMenuItem::new(sc.clone()).on_click(
                                    move |_, _, cx| {
                                        st.update(cx, |s, cx| {
                                            s.set_tab_execution_schema(
                                                &tid,
                                                Some(sc_val.clone()),
                                                cx,
                                            );
                                        });
                                    },
                                ));
                            }
                        }
                        menu
                    }),
            )
        } else {
            None
        };

        // Far-right controls: Background tasks, Management drawer, Theme toggle, Error Center
        let mut right_group = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0()
            .child(conn_switcher);

        if let Some(sc_btn) = schema_selector {
            right_group = right_group.child(sc_btn);
        }

        // Running background tasks badge + dropdown
        if !active_ops.is_empty() {
            let task_count = active_ops.count();
            let tasks = active_ops.tasks.clone();
            right_group = right_group.child(
                Button::new("header-bg-tasks")
                    .ghost()
                    .small()
                    .icon(IconName::Clock)
                    .label(format!("任务 ({task_count})"))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                        menu = menu.min_w(px(280.0));
                        for t in &tasks {
                            let pct = t
                                .progress_pct
                                .map(|p| format!(" {p}%"))
                                .unwrap_or_default();
                            let lbl = format!("{} — {}{}", t.title, t.status_text, pct);
                            let section = management_section_for_task_kind(&t.kind);
                            let st = app_state_for_ops.clone();
                            menu = menu.item(PopupMenuItem::new(lbl).on_click(move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.open_management(section, cx);
                                });
                            }));
                            if t.cancellable {
                                let tid = t.task_id.clone();
                                let st_cancel = app_state_for_ops.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("  取消任务：{}", t.title)).on_click(
                                        move |_, _, cx| {
                                            st_cancel.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::CancelBackgroundTask(
                                                    tid.clone(),
                                                ));
                                            });
                                        },
                                    ),
                                );
                            }
                        }
                        menu
                    }),
            );
        }

        // Command palette quick button
        right_group = right_group
            .child(
                Button::new("header-cmd-palette")
                    .ghost()
                    .small()
                    .icon(IconName::Search)
                    .tooltip("命令面板 (⌘K)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.open_command_palette(cx));
                    })),
            )
            .child(
                Button::new("header-management-btn")
                    .ghost()
                    .small()
                    .icon(IconName::Settings)
                    .label("管理")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            let sec = s.management_section;
                            s.open_management(sec, cx);
                        });
                    })),
            )
            .child(
                Button::new("header-theme-toggle")
                    .ghost()
                    .small()
                    .icon(if is_dark { IconName::Sun } else { IconName::Moon })
                    .tooltip(if is_dark {
                        "切换为浅色主题"
                    } else {
                        "切换为深色主题"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
                    })),
            );

        if error_count > 0 {
            right_group = right_group.child(
                Button::new("header-error-center")
                    .danger()
                    .xsmall()
                    .icon(IconName::CircleAlert)
                    .label(format!("{error_count}"))
                    .tooltip("打开错误中心")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.error_center_open = true;
                            cx.notify();
                        });
                    })),
            );
        }

        div()
            .w_full()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .px(px(12.0))
            .bg(ThemeTokens::color(tokens.surface))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_w_0()
                    .child(left_group)
                    .child(center_dock),
            )
            .child(right_group)
    }
}

/// Map a background task kind to the management section it belongs to.
pub fn management_section_for_task_kind(kind: &str) -> ManagementSection {
    match kind.trim().to_ascii_lowercase().as_str() {
        "backup" | "restore" => ManagementSection::Backups,
        "migration" | "database-migration" | "database_migration" => {
            ManagementSection::DatabaseMigration
        }
        "scheduled-export" | "scheduled_export" | "scheduled-query" | "scheduled_query"
        | "export" => ManagementSection::ScheduledExports,
        "data-transfer" | "data_transfer" | "transfer" => ManagementSection::DataTransfer,
        "data-diff" | "data_diff" => ManagementSection::DataDiff,
        "schema-diff" | "schema_diff" => ManagementSection::SchemaDiff,
        "schema-snapshot" | "schema_snapshot" | "snapshot" => ManagementSection::SchemaSnapshots,
        "schema-export" | "schema_export" => ManagementSection::SchemaExport,
        "data-search" | "data_search" => ManagementSection::DataSearch,
        "session" | "sessions" => ManagementSection::Sessions,
        _ => ManagementSection::Connections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_kind_routes_to_expected_management_section() {
        assert_eq!(
            management_section_for_task_kind("backup"),
            ManagementSection::Backups
        );
        assert_eq!(
            management_section_for_task_kind("restore"),
            ManagementSection::Backups
        );
        assert_eq!(
            management_section_for_task_kind("migration"),
            ManagementSection::DatabaseMigration
        );
        assert_eq!(
            management_section_for_task_kind("scheduled-export"),
            ManagementSection::ScheduledExports
        );
        assert_eq!(
            management_section_for_task_kind("data-transfer"),
            ManagementSection::DataTransfer
        );
    }
}
