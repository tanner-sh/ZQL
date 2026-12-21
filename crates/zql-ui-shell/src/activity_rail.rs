use crate::{
    state::{AppState, DocumentTabId, LeftDockMode},
    theme::{ACTIVITY_RAIL_WIDTH, FONT_XS, ThemeTokens},
};
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    div, px,
};
use zql_core::ManagementSection;

/// Slim `36px` Winc-inspired vertical activity rail anchored to the far-left edge.
/// Every button exposes a native tooltip (with shortcut hint), active left accent bar,
/// and live micro-badges for errors / background operations.
pub struct ActivityRailView {
    app_state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl ActivityRailView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _subscriptions: vec![obs],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rail_button(
        id: &'static str,
        icon: IconName,
        tooltip_label: &'static str,
        active: bool,
        accent_color: Option<u32>,
        badge_count: Option<usize>,
        tokens: &ThemeTokens,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let icon_fg = if active {
            ThemeTokens::color(accent_color.unwrap_or(tokens.text))
        } else {
            ThemeTokens::color(tokens.text_secondary)
        };
        let active_bg = ThemeTokens::color(tokens.surface_active);
        let bar_color = ThemeTokens::color(accent_color.unwrap_or(tokens.primary));

        let mut slot = div()
            .relative()
            .w(px(ACTIVITY_RAIL_WIDTH))
            .h(px(32.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(if active {
                active_bg
            } else {
                ThemeTokens::color_alpha(tokens.app_bg, 0.0)
            })
            .child(
                Button::new(SharedString::from(id))
                    .ghost()
                    .xsmall()
                    .w(px(30.0))
                    .h(px(28.0))
                    .icon(icon)
                    .text_color(icon_fg)
                    .tooltip(tooltip_label)
                    .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx))),
            );

        if active {
            slot = slot.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(2.0))
                    .bg(bar_color),
            );
        }

        if let Some(count) = badge_count
            && count > 0
        {
            let badge_bg = ThemeTokens::color(accent_color.unwrap_or(tokens.primary));
            let badge_fg = ThemeTokens::color(if accent_color == Some(tokens.danger) {
                tokens.danger_foreground()
            } else {
                tokens.primary_foreground()
            });
            let text = if count > 9 {
                "9+".to_string()
            } else {
                count.to_string()
            };
            slot = slot.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(2.0))
                    .min_w(px(14.0))
                    .h(px(14.0))
                    .px(px(3.0))
                    .rounded(px(99.0))
                    .bg(badge_bg)
                    .text_color(badge_fg)
                    .text_size(px(FONT_XS - 1.0))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(text),
            );
        }

        slot
    }
}

impl Render for ActivityRailView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            explorer_collapsed,
            dock_mode,
            active_tab_id,
            mgmt_section,
            active_conn_id,
            error_count,
            bg_task_count,
        ) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.explorer_collapsed,
                s.left_dock_mode,
                s.active_tab_id.clone(),
                s.management_section,
                s.active_connection_id,
                s.error_logs.len(),
                s.active_operations.count(),
            )
        };

        let is_mgmt_tab = matches!(active_tab_id, Some(DocumentTabId::Management));
        let explorer_active = !explorer_collapsed && dock_mode == LeftDockMode::Explorer;
        let conns_dock_active = !explorer_collapsed && dock_mode == LeftDockMode::Connections;

        let is_conn_mgmt = is_mgmt_tab && mgmt_section == ManagementSection::Connections;
        let is_backup_mgmt = is_mgmt_tab && mgmt_section == ManagementSection::Backups;
        let is_compare_mgmt = is_mgmt_tab
            && matches!(
                mgmt_section,
                ManagementSection::SchemaDiff
                    | ManagementSection::SchemaSnapshots
                    | ManagementSection::DataDiff
                    | ManagementSection::SchemaExport
                    | ManagementSection::ScheduledExports
                    | ManagementSection::DataTransfer
                    | ManagementSection::DatabaseMigration
            );
        let is_monitor_mgmt = is_mgmt_tab
            && matches!(
                mgmt_section,
                ManagementSection::Sessions
                    | ManagementSection::ServerInfo
                    | ManagementSection::Pool
            );
        let is_security_mgmt = is_mgmt_tab
            && matches!(
                mgmt_section,
                ManagementSection::Mcp | ManagementSection::Audit
            );

        let rail_sep = || {
            div()
                .w(px(18.0))
                .h(px(1.0))
                .my(px(4.0))
                .bg(ThemeTokens::color(tokens.border))
                .flex_shrink_0()
        };

        let top_group = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(4.0))
            .gap(px(2.0))
            .child(Self::rail_button(
                "rail-explorer",
                IconName::FolderTree,
                "数据库对象树 (⌘B)",
                explorer_active,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.select_left_dock_mode(LeftDockMode::Explorer, cx));
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-connections-dock",
                IconName::Database,
                "快速切换连接",
                conns_dock_active,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.select_left_dock_mode(LeftDockMode::Connections, cx)
                    });
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-new-sql",
                IconName::FileCode,
                "新建 SQL 查询 (Alt+N)",
                false,
                None,
                None,
                &tokens,
                move |this, _, cx| {
                    if let Some(cid) = active_conn_id {
                        this.app_state.update(cx, |s, cx| {
                            s.open_new_sql_tab(cid, None, None, None, cx);
                        });
                    } else {
                        this.app_state.update(cx, |s, cx| {
                            s.open_management(ManagementSection::Connections, cx);
                        });
                    }
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-object-search",
                IconName::Search,
                "快速跳转对象 (⌘P)",
                false,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| s.open_object_search(cx));
                },
                cx,
            ))
            .child(rail_sep())
            .child(Self::rail_button(
                "rail-mgmt-connections",
                IconName::Plug,
                "连接与驱动管理",
                is_conn_mgmt,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Connections, cx);
                    });
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-mgmt-backups",
                IconName::HardDrive,
                "备份与恢复",
                is_backup_mgmt,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Backups, cx);
                    });
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-mgmt-compare",
                IconName::ArrowRightLeft,
                "对比、导出与异构迁移",
                is_compare_mgmt,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::SchemaDiff, cx);
                    });
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-mgmt-monitor",
                IconName::Activity,
                "活跃会话与连接池",
                is_monitor_mgmt,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Sessions, cx);
                    });
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-mgmt-security",
                IconName::ShieldCheck,
                "MCP Server 与审计日志",
                is_security_mgmt,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Mcp, cx);
                    });
                },
                cx,
            ));

        let mut bottom_group = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .pb(px(6.0))
            .gap(px(2.0));

        if bg_task_count > 0 {
            bottom_group = bottom_group.child(Self::rail_button(
                "rail-bg-tasks",
                IconName::Clock,
                "活跃后台任务",
                false,
                Some(tokens.primary),
                Some(bg_task_count),
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.bg_tasks_open = !s.bg_tasks_open;
                        cx.notify();
                    });
                },
                cx,
            ));
        }

        if error_count > 0 {
            bottom_group = bottom_group.child(Self::rail_button(
                "rail-error-center",
                IconName::CircleAlert,
                "错误中心",
                true,
                Some(tokens.danger),
                Some(error_count),
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.error_center_open = true;
                        cx.notify();
                    });
                },
                cx,
            ));
        }

        bottom_group = bottom_group
            .child(Self::rail_button(
                "rail-cmd-palette",
                IconName::Terminal,
                "命令面板与快捷键 (⌘K)",
                false,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.open_command_palette(cx));
                },
                cx,
            ))
            .child(Self::rail_button(
                "rail-settings",
                IconName::Settings,
                "管理中心",
                is_mgmt_tab
                    && !is_conn_mgmt
                    && !is_backup_mgmt
                    && !is_compare_mgmt
                    && !is_monitor_mgmt
                    && !is_security_mgmt,
                None,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        let sec = s.management_section;
                        s.open_management(sec, cx);
                    });
                },
                cx,
            ));

        div()
            .w(px(ACTIVITY_RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.app_bg))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(top_group)
            .child(bottom_group)
    }
}
