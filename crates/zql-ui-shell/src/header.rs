use crate::{
    primitives::connection_avatar,
    state::{AppState, HeaderDockAction, WorkbenchEvent},
    theme::{
        BADGE_HEIGHT, CONTROL_SM, FONT_MD, FONT_XS, ICON_XS, SPACE_2XS, SPACE_MD, SPACE_SM,
        SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT,
    },
};
use gpui_kit::{
    App, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, px,
};
use zql_core::{Environment, ManagementSection};

/// Wide-screen contextual `HeaderDock` rendered at the right end of the main panel's tab row
/// (`>= 1200px`, zero duplicate toolbars). The Winc shell has no standalone title bar: the
/// connection switcher lives in the sidebar head and global indicators live in the status bar.
pub struct HeaderDockView {
    app_state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl HeaderDockView {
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

/// Logical grouping for `HeaderDockView` actions ("secondary tools -> mode/state -> destructive -> primary"):
/// - Within the same group: tight `SPACE_2XS` rhythm, no vertical hairlines.
/// - Across adjacent groups: clean `SPACE_MD` group gap.
pub(crate) fn dock_action_group(action: &HeaderDockAction) -> u8 {
    let id = action.id.as_str();
    // SQL workspace: secondary tools -> transaction state -> run / cancel
    if matches!(
        id,
        "sql.format" | "sql.history" | "sql.more" | "sql.snippets" | "sql.files" | "sql.explain"
    ) {
        return 1;
    }
    if id.starts_with("sql.tx.") {
        return 2;
    }
    if matches!(id, "sql.cancel" | "sql.run") {
        return 3;
    }

    // Table data workspace: query/browse -> edit/structure -> undo/redo -> rollback/commit
    if matches!(id, "table.filter" | "table.export" | "table.refresh") {
        return 1;
    }
    if matches!(id, "table.insert" | "table.import" | "table.structure") {
        return 2;
    }
    if matches!(id, "table.undo" | "table.redo") {
        return 3;
    }
    if matches!(id, "table.rollback" | "table.commit") {
        return 4;
    }

    // Command console: secondary clear -> error mode -> stop/run
    if id == "cmd.clear" {
        return 1;
    }
    if id == "cmd.on_error" {
        return 2;
    }
    if matches!(id, "cmd.cancel" | "cmd.run") {
        return 3;
    }

    // ER diagram: navigation -> canvas tools
    if id == "er.back_sql" {
        return 1;
    }
    if id.starts_with("er.") {
        return 2;
    }

    // Object detail, programmable objects & generic workspaces:
    // secondary (1) -> state/mode (2) -> destructive danger (3) -> primary / cancel (4)
    if action.primary || id.ends_with(".cancel") || id.ends_with(".stop") {
        4
    } else if action.danger {
        3
    } else if matches!(id, "so.enable" | "so.disable")
        || id.ends_with(".on_error")
        || id.ends_with(".undo")
        || id.ends_with(".redo")
    {
        2
    } else {
        1
    }
}

impl Render for HeaderDockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w: f32 = window.viewport_size().width.into();
        let is_wide = viewport_w >= WIDE_DOCK_BREAKPOINT;
        let show_secondary_labels = viewport_w >= 1440.0;
        let show_secondary_keycaps = viewport_w >= 1640.0;
        let (tokens, header_dock) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.header_dock.clone())
        };

        let mut dock = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .flex_shrink_0();

        if is_wide && (!header_dock.actions.is_empty() || header_dock.badge_text.is_some()) {
            dock = dock.pl(px(SPACE_SM)).pr(px(SPACE_MD));
            if let Some(badge) = header_dock.badge_text {
                dock = dock.child(
                    div()
                        .h(px(BADGE_HEIGHT))
                        .px(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                        .flex()
                        .items_center()
                        .text_size(px(FONT_XS))
                        .line_height(px(BADGE_HEIGHT))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.warning))
                        .whitespace_nowrap()
                        .flex_shrink_0()
                        .child(badge),
                );
            }

            let mut current_group_id: Option<u8> = None;
            let mut current_group_els: Vec<gpui_kit::AnyElement> = Vec::new();
            let flush_group = |els: &mut Vec<gpui_kit::AnyElement>, dock: gpui_kit::Div| -> gpui_kit::Div {
                if els.is_empty() {
                    return dock;
                }
                let drained = std::mem::take(els);
                dock.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2XS))
                        .flex_shrink_0()
                        .children(drained),
                )
            };

            for action in header_dock.actions {
                let group_id = dock_action_group(&action);
                if let Some(pg) = current_group_id
                    && pg != group_id
                {
                    dock = flush_group(&mut current_group_els, dock);
                }
                current_group_id = Some(group_id);
                let action_id = action.id.clone();

                if action_id == "sql.more" {
                    let st_more = self.app_state.clone();
                    let mut more_btn = Button::new("dock-act-sql-more")
                        .ghost()
                        .small()
                        .icon(IconName::Ellipsis)
                        .dropdown_caret(true)
                        .disabled(action.disabled);
                    if show_secondary_labels {
                        more_btn = more_btn.label(action.label);
                    } else {
                        more_btn = more_btn.tooltip(action.label);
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
                    current_group_els.push(more_el.into_any_element());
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
                    .small()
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
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .text_color(label_fg)
                                    .child(action.label.clone()),
                            )
                            .child(
                                div()
                                    .px(px(SPACE_XS))
                                    .py(px(1.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(kbd_bg)
                                    .text_size(px(FONT_XS))
                                    .text_color(kbd_fg)
                                    .child(keycap),
                            ),
                    );
                } else if show_label {
                    btn = btn.label(action.label.clone());
                    if let Some(sc) = &action.shortcut {
                        btn = btn.tooltip(format!("{} ({sc})", action.label));
                    }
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
                        .small()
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
                    current_group_els.push(
                        div()
                            .h(px(CONTROL_SM))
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
                            .child(split_menu)
                            .into_any_element(),
                    );
                } else {
                    current_group_els.push(btn.into_any_element());
                }
            }
            dock = flush_group(&mut current_group_els, dock);
        }

        dock
    }
}

/// Sidebar connection switcher: Winc-style monogram avatar + connection name + caret, opening the
/// grouped (收藏 / PROD / TEST / DEV) connection menu.
pub fn connection_switcher(
    id: impl Into<gpui_kit::ElementId>,
    app_state: Entity<AppState>,
    tokens: &ThemeTokens,
    cx: &App,
) -> impl IntoElement {
    let (active_conn, sorted_conns, fav_conns) = {
        let state = app_state.read(cx);
        (
            state.active_connection().cloned(),
            state
                .sorted_connections()
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
            state.favorite_connection_ids.clone(),
        )
    };
    let app_state_for_conn = app_state;
    let active_conn_id = active_conn.as_ref().map(|c| c.id);
    let conn_label = active_conn
        .as_ref()
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "选择连接".to_string());
    let conn_tooltip = match active_conn.as_ref() {
        Some(c) => {
            let env_tag = match c.environment {
                Environment::Prod => " · PROD",
                Environment::Test => " · TEST",
                Environment::Dev => "",
            };
            let ro_tag = if c.readonly { " · 只读" } else { "" };
            format!(
                "{}（{}{}{}）— 点击切换连接",
                c.name,
                c.db_type.label(),
                env_tag,
                ro_tag
            )
        }
        None => "选择或管理数据库连接".to_string(),
    };

    let mut trigger = div()
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .min_w_0()
        .max_w_full()
        .overflow_hidden()
        .child(connection_avatar(
            active_conn.as_ref().map(|c| c.db_type),
            active_conn.as_ref().map(|c| c.environment),
            20.0,
            tokens,
        ))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(if active_conn.is_some() {
                    tokens.text
                } else {
                    tokens.text_secondary
                }))
                .child(conn_label),
        );
    if active_conn.as_ref().is_some_and(|c| c.readonly) {
        trigger = trigger.child(
            Icon::new(IconName::Lock)
                .size(px(ICON_XS))
                .flex_shrink_0()
                .text_color(ThemeTokens::color(tokens.warning)),
        );
    }

    Button::new(id)
        .ghost()
        .small()
        .compact()
        .max_w_full()
        .dropdown_caret(true)
        .tooltip(conn_tooltip)
        .child(trigger)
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
            })
}

/// Map a background task kind to the management section it belongs to.
pub fn management_section_for_task_kind(kind: &str) -> ManagementSection {
    match kind.to_ascii_uppercase().as_str() {
        "BACKUP" | "RESTORE" => ManagementSection::Backups,
        "SCHEDULED_QUERY" => ManagementSection::ScheduledExports,
        "DATA_TRANSFER" => ManagementSection::DataTransfer,
        "MIGRATION" => ManagementSection::DatabaseMigration,
        "DRIVER_INSTALL" => ManagementSection::Connections,
        "SCHEMA_DIFF" => ManagementSection::SchemaDiff,
        "DATA_DIFF" => ManagementSection::DataDiff,
        _ => ManagementSection::Sessions,
    }
}
