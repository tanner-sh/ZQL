use crate::{
    primitives::{db_type_badge, env_badge, hairline_v, kbd_chip, readonly_badge, status_dot},
    state::{AppState, DocumentTabId, WorkbenchEvent},
    theme::{FONT_SM, FONT_XS, HEADER_HEIGHT, ThemeTokens, WIDE_DOCK_BREAKPOINT},
};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, px,
};
use zql_core::{Environment, ManagementSection};

/// Unified `38px` integrated transparent TitleBar (Zed × Winc precision chrome):
/// - Left: macOS traffic-light safe padding (via `TitleBar`) + Sidebar toggle + path-style `conn / schema` context switcher
/// - Center: Wide-screen contextual `HeaderDock` (`>= 1200px`, zero duplicate toolbars)
/// - Right: `⌘K` command trigger chip + Background Tasks + Error count + Theme toggle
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

fn icon_for_dock_action(id: &str) -> Option<IconName> {
    let low = id.to_ascii_lowercase();
    if low == "sql.run" || low.ends_with(".run") || low.ends_with(".execute") {
        Some(IconName::Play)
    } else if low == "sql.cancel" || low.ends_with(".cancel") || low.ends_with(".stop") {
        Some(IconName::Square)
    } else if low == "sql.format" || low.ends_with(".format") {
        Some(IconName::Sparkles)
    } else if low == "sql.history" || low.ends_with(".history") {
        Some(IconName::Clock)
    } else if low == "sql.more" || low.ends_with(".more") {
        Some(IconName::Ellipsis)
    } else if low == "sql.explain" || low.ends_with(".explain") {
        Some(IconName::Zap)
    } else if low == "sql.snippets" || low.ends_with(".snippets") {
        Some(IconName::BookOpen)
    } else if low == "sql.files" || low == "sql.script" || low.ends_with(".script") {
        Some(IconName::FileCode)
    } else if low == "sql.tx.begin" || low.contains("tx.begin") {
        Some(IconName::Lock)
    } else if low == "sql.tx.commit" || low.ends_with(".commit") || low.ends_with(".save") {
        Some(IconName::Save)
    } else if low == "sql.tx.rollback" || low.ends_with(".rollback") || low.ends_with(".undo") {
        Some(IconName::Undo2)
    } else if low.ends_with(".redo") {
        Some(IconName::Redo2)
    } else if low.contains("filter") || low.contains("query") {
        Some(IconName::Search)
    } else if low.contains("export") {
        Some(IconName::Download)
    } else if low.contains("import") {
        Some(IconName::Upload)
    } else if low.contains("refresh") || low.contains("reload") {
        Some(IconName::RefreshCw)
    } else if low.contains("add") || low.contains("new") || low.contains("insert") {
        Some(IconName::Plus)
    } else if low.contains("structure") || low.contains("design") {
        Some(IconName::Layers)
    } else if low.contains("data") || low.contains("browse") {
        Some(IconName::Table2)
    } else if low.contains("backup") {
        Some(IconName::HardDrive)
    } else if low.contains("back") || low.contains("return") {
        Some(IconName::ArrowLeft)
    } else if low.ends_with(".clear") {
        Some(IconName::Trash)
    } else if low.ends_with(".on_error") {
        Some(IconName::ShieldAlert)
    } else {
        None
    }
}

impl Render for AppHeaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w: f32 = window.viewport_size().width.into();
        let is_wide = viewport_w >= WIDE_DOCK_BREAKPOINT;
        let show_secondary_labels = viewport_w >= 1340.0;
        let show_secondary_keycaps = viewport_w >= 1520.0;
        let show_db_type_tag = viewport_w >= 1660.0;
        let show_cmd_label = viewport_w >= 1140.0;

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

        // Left: Sidebar toggle + Zed-style inline path context (`● conn [PROD] / schema ▾`)
        let conn_label = active_conn
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "无连接".to_string());
        let conn_dot_color = match active_conn.as_ref() {
            Some(c) if c.environment == Environment::Prod => tokens.danger,
            Some(c) if c.environment == Environment::Test => tokens.warning,
            Some(_) => tokens.success,
            None => tokens.text_muted,
        };

        let mut conn_trigger_row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .child(status_dot(conn_dot_color))
            .child(
                div()
                    .max_w(px(160.0))
                    .truncate()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(if active_conn.is_some() {
                        tokens.text
                    } else {
                        tokens.text_secondary
                    }))
                    .child(conn_label),
            );
        if let Some(ref c) = active_conn {
            if show_db_type_tag {
                conn_trigger_row = conn_trigger_row.child(db_type_badge(c.db_type, &tokens));
            }
            if c.environment == Environment::Prod || c.environment == Environment::Test {
                conn_trigger_row = conn_trigger_row.child(env_badge(c.environment, &tokens));
            }
            if c.readonly {
                conn_trigger_row = conn_trigger_row.child(readonly_badge(&tokens));
            }
        }

        let active_conn_id = active_conn.as_ref().map(|c| c.id);
        let is_prod_active = active_conn
            .as_ref()
            .is_some_and(|c| c.environment == Environment::Prod);
        let conn_switcher = Button::new("header-conn-switcher")
            .ghost()
            .xsmall()
            .dropdown_caret(true)
            .child(conn_trigger_row)
            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                menu = menu.min_w(px(290.0)).max_h(px(380.0)).scrollable(true);
                if sorted_conns.is_empty() {
                    menu = menu.item(PopupMenuItem::new("暂无连接 — 打开连接管理新建").disabled(true));
                } else {
                    let append_group = |m: PopupMenu,
                                            heading: &str,
                                            items: &[&zql_core::ConnectionProfile],
                                            has_prev: bool|
                     -> PopupMenu {
                        if items.is_empty() {
                            return m;
                        }
                        let mut m = if has_prev { m.separator() } else { m };
                        m = m.label(heading.to_string());
                        for c in items {
                            let cid = c.id;
                            let selected = active_conn_id == Some(cid);
                            let is_fav = fav_conns.contains(&cid);
                            let prefix = if is_fav { "★ " } else { "" };
                            let env_suffix = match c.environment {
                                Environment::Prod => " [PROD]",
                                Environment::Test => " [TEST]",
                                Environment::Dev => "",
                            };
                            let ro_suffix = if c.readonly { " [只读]" } else { "" };
                            let label = format!(
                                "{}{} · {}{}{}",
                                prefix,
                                c.name,
                                c.db_type.label(),
                                env_suffix,
                                ro_suffix
                            );
                            let state = app_state_for_conn.clone();
                            m = m.item(
                                PopupMenuItem::new(label)
                                    .checked(selected)
                                    .on_click(move |_, _, cx| {
                                        state.update(cx, |s, cx| s.select_connection(cid, cx));
                                    }),
                            );
                        }
                        m
                    };

                    let fav_group: Vec<&zql_core::ConnectionProfile> = sorted_conns
                        .iter()
                        .filter(|c| fav_conns.contains(&c.id))
                        .collect();
                    let prod_group: Vec<&zql_core::ConnectionProfile> = sorted_conns
                        .iter()
                        .filter(|c| !fav_conns.contains(&c.id) && c.environment == Environment::Prod)
                        .collect();
                    let test_group: Vec<&zql_core::ConnectionProfile> = sorted_conns
                        .iter()
                        .filter(|c| !fav_conns.contains(&c.id) && c.environment == Environment::Test)
                        .collect();
                    let dev_group: Vec<&zql_core::ConnectionProfile> = sorted_conns
                        .iter()
                        .filter(|c| !fav_conns.contains(&c.id) && c.environment == Environment::Dev)
                        .collect();

                    let mut wrote = false;
                    if !fav_group.is_empty() {
                        menu = append_group(menu, "收藏连接", &fav_group, wrote);
                        wrote = true;
                    }
                    if !prod_group.is_empty() {
                        menu = append_group(menu, "生产环境 (PROD)", &prod_group, wrote);
                        wrote = true;
                    }
                    if !test_group.is_empty() {
                        menu = append_group(menu, "测试环境 (TEST)", &test_group, wrote);
                        wrote = true;
                    }
                    if !dev_group.is_empty() {
                        menu = append_group(menu, "开发环境 (DEV)", &dev_group, wrote);
                    }
                }
                let state_mgmt = app_state_for_conn.clone();
                menu.separator().item(
                    PopupMenuItem::new("管理数据库连接…")
                        .icon(IconName::Settings)
                        .on_click(move |_, _, cx| {
                            state_mgmt.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }),
                )
            });

        // SQL-only inline Schema selector styled as a path segment (`/ public ▾`)
        let schema_selector = active_tab.as_ref().and_then(|tab| {
            if !matches!(tab.id, DocumentTabId::Sql(_)) {
                return None;
            }
            if schemas.is_empty() && tab.execution_schema.is_none() {
                return None;
            }
            let current_schema = tab
                .execution_schema
                .clone()
                .unwrap_or_else(|| "default".to_string());
            let tab_id = tab.id.clone();
            let schemas_clone = schemas.clone();
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child("/"),
                    )
                    .child(
                        Button::new("header-tab-schema")
                            .ghost()
                            .xsmall()
                            .dropdown_caret(true)
                            .child(
                                div()
                                    .max_w(px(120.0))
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(current_schema),
                            )
                            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                                menu = menu.min_w(px(190.0)).max_h(px(300.0)).scrollable(true);
                                if schemas_clone.is_empty() {
                                    menu =
                                        menu.item(PopupMenuItem::new("暂无 Schema").disabled(true));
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
                    ),
            )
        });

        let mut left_group = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0()
            .child(
                Button::new("header-toggle-explorer")
                    .ghost()
                    .xsmall()
                    .icon(IconName::PanelLeft)
                    .tooltip(if explorer_collapsed {
                        "展开侧栏 (⌘B)"
                    } else {
                        "收起侧栏 (⌘B)"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                    })),
            )
            .child(hairline_v(14.0, &tokens))
            .child(conn_switcher);
        if let Some(sc_el) = schema_selector {
            left_group = left_group.child(sc_el);
        }

        // Center: Wide-screen contextual HeaderDock (`>= 1200px`, flat 26px precision buttons)
        let mut center_dock = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0));

        if is_wide && (!header_dock.actions.is_empty() || header_dock.badge_text.is_some()) {
            if let Some(badge) = header_dock.badge_text {
                center_dock = center_dock.child(
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                        .border_1()
                        .border_color(ThemeTokens::color_alpha(tokens.warning, 0.35))
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.warning))
                        .flex_shrink_0()
                        .child(badge),
                );
            }

            let mut prev_group: Option<u8> = None;
            for action in header_dock.actions {
                let action_id = action.id.clone();
                let group_id: u8 = if action_id.starts_with("sql.tx") {
                    1
                } else if matches!(
                    action_id.as_str(),
                    "sql.history" | "sql.more" | "sql.snippets" | "sql.files"
                ) {
                    2
                } else {
                    0
                };
                if let Some(pg) = prev_group
                    && pg != group_id
                {
                    center_dock = center_dock.child(hairline_v(14.0, &tokens));
                }
                prev_group = Some(group_id);

                if action_id == "sql.more" {
                    let st_more = self.app_state.clone();
                    let mut more_btn = Button::new("dock-act-sql-more")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Ellipsis)
                        .dropdown_caret(true)
                        .disabled(action.disabled);
                    if show_secondary_labels {
                        more_btn = more_btn.label(action.label);
                    }
                    let more_el = more_btn.dropdown_menu(move |menu: PopupMenu, _, _| {
                        let s1 = st_more.clone();
                        let s2 = st_more.clone();
                        let s3 = st_more.clone();
                        let s4 = st_more.clone();
                        menu.min_w(px(180.0))
                            .item(
                                PopupMenuItem::new("SQL 片段库")
                                    .icon(IconName::BookOpen)
                                    .on_click(move |_, _, cx| {
                                        s1.update(cx, |_, cx| {
                                            cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                "sql.snippets".into(),
                                            ));
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("查看执行计划 (EXPLAIN)")
                                    .icon(IconName::Zap)
                                    .on_click(move |_, _, cx| {
                                        s2.update(cx, |_, cx| {
                                            cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                "sql.explain".into(),
                                            ));
                                        });
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new("执行本地 SQL 文件…")
                                    .icon(IconName::FileCode)
                                    .on_click(move |_, _, cx| {
                                        s3.update(cx, |_, cx| {
                                            cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                "sql.files".into(),
                                            ));
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("在命令窗口执行")
                                    .icon(IconName::Terminal)
                                    .on_click(move |_, _, cx| {
                                        s4.update(cx, |_, cx| {
                                            cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                "sql.cmd_window".into(),
                                            ));
                                        });
                                    }),
                            )
                    });
                    center_dock = center_dock.child(more_el);
                    continue;
                }

                let icon = icon_for_dock_action(&action_id);
                let show_label =
                    action.primary || action.danger || show_secondary_labels || icon.is_none();
                let show_keycap =
                    action.shortcut.as_ref().is_some_and(|_| {
                        action.primary || show_secondary_keycaps
                    });

                let mut btn = Button::new(SharedString::from(format!("dock-act-{action_id}")))
                    .xsmall()
                    .disabled(action.disabled)
                    .on_click(cx.listener({
                        let id = action_id.clone();
                        move |this, _, _, cx| {
                            let id_clone = id.clone();
                            this.app_state.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(id_clone));
                            });
                        }
                    }));

                if action.primary {
                    btn = btn.primary();
                } else if action.danger {
                    btn = btn.danger();
                } else {
                    btn = btn.ghost();
                }
                if let Some(ic) = icon {
                    btn = btn.icon(ic);
                }

                if show_label && show_keycap {
                    let keycap = action.shortcut.clone().unwrap_or_default();
                    let label_fg = if action.primary {
                        ThemeTokens::color(tokens.primary_foreground())
                    } else if action.danger {
                        ThemeTokens::color(tokens.danger_foreground())
                    } else {
                        ThemeTokens::color(tokens.text)
                    };
                    let kbd_bg = if action.primary {
                        ThemeTokens::color_alpha(tokens.primary_foreground(), 0.16)
                    } else if action.danger {
                        ThemeTokens::color_alpha(tokens.danger_foreground(), 0.16)
                    } else {
                        ThemeTokens::color(tokens.surface_active)
                    };
                    let kbd_fg = if action.primary {
                        ThemeTokens::color_alpha(tokens.primary_foreground(), 0.88)
                    } else if action.danger {
                        ThemeTokens::color_alpha(tokens.danger_foreground(), 0.88)
                    } else {
                        ThemeTokens::color(tokens.text_secondary)
                    };
                    btn = btn.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(label_fg)
                                    .child(action.label.clone()),
                            )
                            .child(
                                div()
                                    .px(px(4.0))
                                    .py(px(0.5))
                                    .rounded(ThemeTokens::radius_xs())
                                    .bg(kbd_bg)
                                    .text_size(px(FONT_XS))
                                    .text_color(kbd_fg)
                                    .child(keycap),
                            ),
                    );
                } else if show_label {
                    btn = btn.label(action.label.clone());
                } else {
                    let tip = match &action.shortcut {
                        Some(sc) => format!("{} ({sc})", action.label),
                        None => action.label.clone(),
                    };
                    btn = btn.tooltip(tip);
                }

                if action_id == "sql.run" {
                    let st_exec_menu = self.app_state.clone();
                    let split_menu = Button::new("dock-act-sql-run-menu")
                        .primary()
                        .xsmall()
                        .compact()
                        .rounded_l_none()
                        .icon(IconName::ChevronDown)
                        .disabled(action.disabled)
                        .tooltip("更多执行方式与语句分隔符")
                        .dropdown_menu(move |menu: PopupMenu, _, _| {
                            let s1 = st_exec_menu.clone();
                            let s2 = st_exec_menu.clone();
                            let s3 = st_exec_menu.clone();
                            let d1 = st_exec_menu.clone();
                            let d2 = st_exec_menu.clone();
                            let d3 = st_exec_menu.clone();
                            let d4 = st_exec_menu.clone();
                            menu.min_w(px(200.0))
                                .item(
                                    PopupMenuItem::new("执行整个脚本")
                                        .icon(IconName::FileCode)
                                        .on_click(move |_, _, cx| {
                                            s1.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.script".into(),
                                                ));
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("在命令窗口执行")
                                        .icon(IconName::Terminal)
                                        .on_click(move |_, _, cx| {
                                            s2.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.cmd_window".into(),
                                                ));
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("执行本地 SQL 文件…")
                                        .icon(IconName::FolderOpen)
                                        .on_click(move |_, _, cx| {
                                            s3.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.files".into(),
                                                ));
                                            });
                                        }),
                                )
                                .separator()
                                .label("语句分隔符")
                                .item(PopupMenuItem::new("自动识别").on_click(move |_, _, cx| {
                                    d1.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                            "sql.delim.auto".into(),
                                        ));
                                    });
                                }))
                                .item(PopupMenuItem::new("分号 (;)").on_click(move |_, _, cx| {
                                    d2.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                            "sql.delim.semicolon".into(),
                                        ));
                                    });
                                }))
                                .item(PopupMenuItem::new("T-SQL (GO)").on_click(move |_, _, cx| {
                                    d3.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                            "sql.delim.go".into(),
                                        ));
                                    });
                                }))
                                .item(PopupMenuItem::new("PL/SQL (/)").on_click(move |_, _, cx| {
                                    d4.update(cx, |_, cx| {
                                        cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                            "sql.delim.slash".into(),
                                        ));
                                    });
                                }))
                        });
                    center_dock = center_dock.child(
                        div()
                            .flex()
                            .items_center()
                            .rounded(ThemeTokens::radius_md())
                            .overflow_hidden()
                            .bg(ThemeTokens::color(tokens.primary_button_bg()))
                            .flex_shrink_0()
                            .child(btn.rounded_r_none())
                            .child(
                                div()
                                    .w(px(1.0))
                                    .h(px(14.0))
                                    .bg(ThemeTokens::color_alpha(tokens.primary_foreground(), 0.25))
                                    .flex_shrink_0(),
                            )
                            .child(split_menu),
                    );
                } else {
                    center_dock = center_dock.child(btn);
                }
            }
        }

        // Right: Compact `⌘K` command trigger + Background Tasks + Errors + Theme toggle
        let mut right_group = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0()
            .pr(px(6.0));

        if !active_ops.is_empty() {
            let task_count = active_ops.count();
            let tasks = active_ops.tasks.clone();
            right_group = right_group.child(
                div()
                    .rounded(ThemeTokens::radius_sm())
                    .bg(ThemeTokens::color(tokens.primary_soft))
                    .border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.primary, 0.30))
                    .child(
                        Button::new("header-bg-tasks")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Clock)
                            .label(format!("{task_count}"))
                            .tooltip(format!("后台任务 ({task_count})"))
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
                                    menu = menu.item(PopupMenuItem::new(lbl).on_click(
                                        move |_, _, cx| {
                                            st.update(cx, |s, cx| {
                                                s.open_management(section, cx);
                                            });
                                        },
                                    ));
                                    if t.cancellable {
                                        let tid = t.task_id.clone();
                                        let st_cancel = app_state_for_ops.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(format!("  取消：{}", t.title))
                                                .on_click(move |_, _, cx| {
                                                    st_cancel.update(cx, |_, cx| {
                                                        cx.emit(
                                                            WorkbenchEvent::CancelBackgroundTask(
                                                                tid.clone(),
                                                            ),
                                                        );
                                                    });
                                                }),
                                        );
                                    }
                                }
                                menu
                            }),
                    ),
            );
        }

        // Minimal monochrome `⌘K` command trigger chip
        let cmd_hover = ThemeTokens::color(tokens.surface_hover);
        let mut cmd_chip = div()
            .id("header-cmd-palette-trigger")
            .h(px(24.0))
            .px(px(7.0))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(cmd_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.app_state
                        .update(cx, |s, cx| s.open_command_palette(cx));
                }),
            )
            .child(
                Icon::new(IconName::Search)
                    .size(px(12.0))
                    .text_color(ThemeTokens::color(tokens.text_secondary)),
            );
        if show_cmd_label {
            cmd_chip = cmd_chip.child(
                div()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child("命令"),
            );
        }
        cmd_chip = cmd_chip.child(kbd_chip("⌘K", &tokens));
        right_group = right_group.child(cmd_chip);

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

        right_group = right_group.child(
            Button::new("header-theme-toggle")
                .ghost()
                .xsmall()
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

        let mut bar_inner = div()
            .relative()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .overflow_hidden()
            .child(left_group)
            .child(center_dock)
            .child(right_group);

        if is_prod_active {
            bar_inner = bar_inner.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.0))
                    .bg(ThemeTokens::color(tokens.danger)),
            );
        }

        TitleBar::new()
            .h(px(HEADER_HEIGHT))
            .bg(ThemeTokens::color(tokens.app_bg))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .child(bar_inner)
    }
}

/// Map a background task kind to the management section it belongs to.
pub fn management_section_for_task_kind(kind: &str) -> ManagementSection {
    match kind.to_ascii_uppercase().as_str() {
        "BACKUP" | "RESTORE" => ManagementSection::Backups,
        "SCHEDULED_QUERY" => ManagementSection::ScheduledExports,
        "DATA_TRANSFER" => ManagementSection::DataTransfer,
        "MIGRATION" => ManagementSection::DatabaseMigration,
        "SCHEMA_DIFF" => ManagementSection::SchemaDiff,
        "DATA_DIFF" => ManagementSection::DataDiff,
        _ => ManagementSection::Sessions,
    }
}
