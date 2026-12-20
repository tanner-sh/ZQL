use crate::{
    state::{AppState, DocumentTabId, LeftDockMode},
    theme::{ACTIVITY_RAIL_WIDTH, ThemeTokens},
};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::Icon,
    div, px,
};
use zql_core::ManagementSection;

/// Slim `36px` Winc-inspired vertical activity rail anchored to the far-left edge.
/// Switches left-dock modes (Explorer / Quick Connections), creates SQL tabs, and opens
/// native Management workspace tabs without modal backdrop clutter.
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
        tokens: &ThemeTokens,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let icon_fg = if active {
            ThemeTokens::color(accent_color.unwrap_or(tokens.text))
        } else {
            ThemeTokens::color(tokens.text_secondary)
        };
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        let active_bg = ThemeTokens::color(tokens.surface_active);
        let bar_color = ThemeTokens::color(accent_color.unwrap_or(tokens.primary));

        let mut btn = div()
            .id(SharedString::from(id))
            .relative()
            .w(px(ACTIVITY_RAIL_WIDTH))
            .h(px(32.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if active {
                active_bg
            } else {
                ThemeTokens::color_alpha(tokens.app_bg, 0.0)
            })
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| on_click(this, window, cx)),
            )
            .child(Icon::new(icon).size(px(15.0)).text_color(icon_fg));

        if active {
            btn = btn.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(2.0))
                    .bg(bar_color),
            );
        }

        // Preserve tooltip via accessible title attribute if needed; compact gpui-kit Button tooltip wrapper
        let _ = tooltip_label;
        btn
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
            is_dark,
            error_count,
        ) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.explorer_collapsed,
                s.left_dock_mode,
                s.active_tab_id.clone(),
                s.management_section,
                s.active_connection_id,
                s.theme_mode.is_dark(),
                s.error_logs.len(),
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
                ManagementSection::Mcp
                    | ManagementSection::Audit
                    | ManagementSection::Users
                    | ManagementSection::Access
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
                "快速检索对象 (⌘P)",
                false,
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
                "MCP、审计与权限治理",
                is_security_mgmt,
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

        if error_count > 0 {
            bottom_group = bottom_group.child(Self::rail_button(
                "rail-error-center",
                IconName::CircleAlert,
                "打开错误中心",
                true,
                Some(tokens.danger),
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
                "rail-theme-toggle",
                if is_dark { IconName::Sun } else { IconName::Moon },
                "切换深/浅主题",
                false,
                None,
                &tokens,
                |this, _, cx| {
                    this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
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
