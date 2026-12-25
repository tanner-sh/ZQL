use crate::{
    i18n::{
        ShellMsg,
        shell::{
            format_auto_delimiter_label, format_conn_a11y_label, format_conn_switcher_tooltip,
            format_fav_conns_heading, format_fav_conns_tooltip, format_toggle_fav_conn,
        },
    },
    primitives::{
        connection_avatar, connection_env_badge, inline_kbd_chip, is_staging_tags,
        readonly_short_badge,
    },
    state::{AppState, HeaderDockAction, WorkbenchEvent, default_sql_delimiter_label},
    theme::{
        BADGE_HEIGHT, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_SM, ICON_XS, SPACE_2XS, SPACE_MD,
        SPACE_SM, SPACE_XS, ThemeMode, ThemeTokens, WIDE_DOCK_BREAKPOINT,
    },
};
pub use crate::state::DockBadgeTone;
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Side, Sizable as _, Theme,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use zql_core::i18n::{Locale, current_locale};
use zql_core::{Environment, ManagementSection};

/// Resolve the semantic accent color for `HeaderDockState::badge_text` using [`DockBadgeTone`].
/// Falls back to checking the spinner glyph `'⟳'` when tone is [`DockBadgeTone::Default`] so
/// callers that haven't migrated to `set_header_dock_with_tone` yet retain running-state styling.
pub fn resolve_dock_badge_accent(
    tone: DockBadgeTone,
    badge: &str,
    tokens: &ThemeTokens,
) -> u32 {
    match tone {
        DockBadgeTone::Running => tokens.primary,
        DockBadgeTone::Warning => tokens.warning,
        DockBadgeTone::Danger => tokens.danger,
        DockBadgeTone::Default => {
            if badge.contains('⟳') {
                tokens.primary
            } else {
                tokens.warning
            }
        }
    }
}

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
    } else if low == "so.template" {
        Some(IconName::FileCode)
    } else if low == "so.enable" {
        Some(IconName::CircleCheck)
    } else if low == "so.disable" {
        Some(IconName::CircleX)
    } else if low == "obj.rename" {
        Some(IconName::Pencil)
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

fn normalize_delim_key(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        ";" | "semicolon" | "sql.delim.semicolon" => "semicolon",
        "go" | "sql.delim.go" => "go",
        "/" | "slash" | "sql.delim.slash" => "slash",
        _ => "auto",
    }
}

impl Render for HeaderDockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w: f32 = window.viewport_size().width.into();
        let is_wide = viewport_w >= WIDE_DOCK_BREAKPOINT;
        let (
            tokens,
            locale,
            header_dock,
            badge_tone,
            active_delim,
            default_delim_label,
            sql_run_sc,
            sql_fmt_sc,
        ) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.locale(),
                state.header_dock.clone(),
                state.header_dock_badge_tone,
                normalize_delim_key(&state.active_sql_delimiter),
                default_sql_delimiter_label(state.execution_connection().map(|c| c.db_type)),
                state.effective_shortcut_display("sql.execute"),
                state.effective_shortcut_display("sql.format"),
            )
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
                let accent = resolve_dock_badge_accent(badge_tone, &badge, &tokens);
                let (fg, bg, border) = tokens.badge_tint(accent);
                let badge_tip = badge.clone();
                dock = dock.child(
                    div()
                        .id("header-dock-badge")
                        .h(px(BADGE_HEIGHT))
                        .max_w(px(220.0))
                        .overflow_hidden()
                        .px(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .text_size(px(FONT_XS))
                        .line_height(px(BADGE_HEIGHT))
                        .text_color(fg)
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .flex_shrink_0()
                        .tooltip(move |window, cx| {
                            Tooltip::new(badge_tip.clone()).build(window, cx)
                        })
                        .child(div().min_w_0().truncate().child(badge)),
                );
            }

            let has_active_tx_pair = header_dock
                .actions
                .iter()
                .any(|a| a.id == "sql.tx.commit" || a.id == "sql.tx.rollback");

            let mut current_group_id: Option<u8> = None;
            let mut current_group_is_tx = false;
            let mut current_group_els: Vec<gpui_kit::AnyElement> = Vec::new();
            let flush_group = |els: &mut Vec<gpui_kit::AnyElement>,
                               is_tx_well: bool,
                               dock: gpui_kit::Div,
                               tokens: &ThemeTokens|
             -> gpui_kit::Div {
                if els.is_empty() {
                    return dock;
                }
                let drained = std::mem::take(els);
                let grp = div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2XS))
                    .flex_shrink_0()
                    .when(is_tx_well, |d| {
                        d.px(px(SPACE_2XS))
                            .py(px(1.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.warning, 0.30))
                    })
                    .children(drained);
                dock.child(grp)
            };

            for action in header_dock.actions {
                let group_id = dock_action_group(&action);
                if let Some(pg) = current_group_id
                    && pg != group_id
                {
                    dock = flush_group(
                        &mut current_group_els,
                        current_group_is_tx,
                        dock,
                        &tokens,
                    );
                }
                current_group_id = Some(group_id);
                current_group_is_tx = group_id == 2 && has_active_tx_pair && action.id.starts_with("sql.tx.");
                let action_id = action.id.clone();

                let icon = icon_for_dock_action(&action_id);
                let resolved_shortcut = match action_id.as_str() {
                    "sql.run" if !sql_run_sc.is_empty() => Some(sql_run_sc.clone()),
                    "sql.format" if !sql_fmt_sc.is_empty() => Some(sql_fmt_sc.clone()),
                    _ => action.shortcut.clone(),
                };
                // Plan 3A: secondary tools stay crisp icon-only buttons with tooltips across all
                // wide viewports; primary & danger actions keep icon + short label for safety.
                let show_label = action.primary || action.danger || icon.is_none();
                let show_keycap = action.primary && resolved_shortcut.is_some();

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
                    if !show_label {
                        btn = btn.compact().w(px(CONTROL_SM)).h(px(CONTROL_SM));
                    }
                    if action_id == "sql.tx.commit" {
                        btn = btn.text_color(ThemeTokens::color(tokens.success));
                    } else if action_id == "sql.tx.rollback" {
                        btn = btn.text_color(ThemeTokens::color(tokens.danger));
                    }
                }
                if let Some(ic) = icon {
                    btn = btn.icon(ic);
                }

                if show_label && show_keycap {
                    let keycap = resolved_shortcut.clone().unwrap_or_default();
                    let (label_fg, accent_fg) = if action.primary {
                        (
                            ThemeTokens::color(tokens.primary_foreground()),
                            Some(tokens.primary_foreground()),
                        )
                    } else if action.danger {
                        (
                            ThemeTokens::color(tokens.danger_foreground()),
                            Some(tokens.danger_foreground()),
                        )
                    } else {
                        (ThemeTokens::color(tokens.text), None)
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
                            .child(inline_kbd_chip(keycap, accent_fg, &tokens)),
                    );
                } else if show_label {
                    btn = btn.label(action.label.clone());
                    if let Some(sc) = &resolved_shortcut {
                        btn = btn.tooltip(format!("{} ({sc})", action.label));
                    }
                } else {
                    let tip = match &resolved_shortcut {
                        Some(sc) => format!("{} ({sc})", action.label),
                        None => action.label.clone(),
                    };
                    btn = btn.tooltip(tip);
                }

                if action_id == "sql.run" {
                    let st_exec_menu = self.app_state.clone();
                    let cur_delim = active_delim;
                    let auto_label = format_auto_delimiter_label(default_delim_label, locale);
                    let run_cmd_label = ShellMsg::HeaderRunInCommandWindow.get(locale);
                    let run_file_label = ShellMsg::HeaderRunLocalSqlFile.get(locale);
                    let delim_heading = ShellMsg::HeaderDelimiterLabel.get(locale);
                    let semicolon_label = ShellMsg::HeaderDelimiterSemicolon.get(locale);
                    let split_menu = Button::new("dock-act-sql-run-menu")
                        .primary()
                        .small()
                        .compact()
                        .rounded_l_none()
                        .icon(IconName::ChevronDown)
                        .disabled(action.disabled)
                        .tooltip(ShellMsg::HeaderRunMenuTooltip.get(locale))
                        .dropdown_menu(move |menu: PopupMenu, _, _| {
                            let s2 = st_exec_menu.clone();
                            let s3 = st_exec_menu.clone();
                            let d1 = st_exec_menu.clone();
                            let d2 = st_exec_menu.clone();
                            let d3 = st_exec_menu.clone();
                            let d4 = st_exec_menu.clone();
                            menu.min_w(px(240.0))
                                .item(
                                    PopupMenuItem::new(run_cmd_label)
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
                                    PopupMenuItem::new(run_file_label)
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
                                .label(delim_heading)
                                .item(
                                    PopupMenuItem::new(auto_label.clone())
                                        .checked(cur_delim == "auto")
                                        .on_click(move |_, _, cx| {
                                            d1.update(cx, |s, cx| {
                                                s.active_sql_delimiter = "auto".into();
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.delim.auto".into(),
                                                ));
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(semicolon_label)
                                        .checked(cur_delim == "semicolon")
                                        .on_click(move |_, _, cx| {
                                            d2.update(cx, |s, cx| {
                                                s.active_sql_delimiter = "semicolon".into();
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.delim.semicolon".into(),
                                                ));
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("T-SQL (GO)")
                                        .checked(cur_delim == "go")
                                        .on_click(move |_, _, cx| {
                                            d3.update(cx, |s, cx| {
                                                s.active_sql_delimiter = "go".into();
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.delim.go".into(),
                                                ));
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("PL/SQL (/)")
                                        .checked(cur_delim == "slash")
                                        .on_click(move |_, _, cx| {
                                            d4.update(cx, |s, cx| {
                                                s.active_sql_delimiter = "slash".into();
                                                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                                    "sql.delim.slash".into(),
                                                ));
                                                cx.notify();
                                            });
                                        }),
                                )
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
                                    .bg(ThemeTokens::color_alpha(
                                        tokens.primary_foreground(),
                                        0.26,
                                    ))
                                    .flex_shrink_0(),
                            )
                            .child(split_menu)
                            .into_any_element(),
                    );
                } else {
                    current_group_els.push(btn.into_any_element());
                }
            }
            dock = flush_group(
                &mut current_group_els,
                current_group_is_tx,
                dock,
                &tokens,
            );
        }

        dock
    }
}

/// Callback invoked when a connection is picked from a connection dropdown menu.
pub type ConnectionSelectCallback = std::rc::Rc<dyn Fn(i64, &mut Window, &mut App)>;

fn tokens_from_app(cx: &App) -> ThemeTokens {
    let mode = if Theme::global(cx).mode.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    ThemeTokens::for_mode(mode)
}

fn aligned_icon_menu_item(
    icon: IconName,
    accent_warning: bool,
    label: impl Into<SharedString>,
) -> PopupMenuItem {
    let label_str: SharedString = label.into();
    let a11y = label_str.clone();
    PopupMenuItem::element(move |_window, cx| {
        let tokens = tokens_from_app(cx);
        let icon_fg = if accent_warning {
            tokens.warning
        } else {
            tokens.text_secondary
        };
        div()
            .flex_1()
            .min_w_0()
            .py(px(SPACE_2XS))
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .size(px(18.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(icon)
                            .size(px(ICON_SM))
                            .text_color(ThemeTokens::color(icon_fg)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(label_str.clone()),
            )
    })
    .accessibility_label(a11y)
}

/// Build a connection picker `PopupMenuItem` in the requested [`Locale`].
pub fn connection_menu_item_for(
    conn: &zql_core::ConnectionProfile,
    is_favorite: bool,
    selected: bool,
    locale: Locale,
) -> PopupMenuItem {
    let db_type = conn.db_type;
    let db_label = db_type.label_for(locale);
    let env = conn.environment;
    let readonly = conn.readonly;
    let tags = conn.tags.clone();
    let name = conn.name.clone();
    let show_env_badge = env != Environment::Dev || is_staging_tags(&tags);
    let env_a11y = if env == Environment::Prod {
        " PROD"
    } else if is_staging_tags(&tags) {
        " STAGING"
    } else if env == Environment::Test {
        " TEST"
    } else {
        ""
    };
    let a11y_label = format_conn_a11y_label(&name, db_label, env_a11y, readonly, locale);

    PopupMenuItem::element(move |_window, cx| {
        let tokens = tokens_from_app(cx);
        let mut left = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(connection_avatar(Some(db_type), Some(env), 18.0, &tokens));
        if is_favorite {
            left = left.child(
                Icon::new(IconName::Star)
                    .size(px(ICON_XS))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(tokens.warning)),
            );
        }
        left = left.child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(px(196.0))
                .overflow_hidden()
                .truncate()
                .text_size(px(FONT_MD))
                .font_weight(if selected {
                    gpui_kit::FontWeight::MEDIUM
                } else {
                    gpui_kit::FontWeight::NORMAL
                })
                .text_color(ThemeTokens::color(tokens.text))
                .child(name.clone()),
        );

        let mut right = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(db_label),
            );
        if show_env_badge {
            right = right.child(connection_env_badge(env, &tags, &tokens));
        }
        if readonly {
            right = right.child(readonly_short_badge(&tokens));
        }

        div()
            .flex_1()
            .min_w_0()
            .py(px(SPACE_2XS))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(left)
            .child(right)
    })
    .accessibility_label(a11y_label)
    .checked(selected)
}

/// Build a connection picker `PopupMenuItem` rendered with the database product vector icon avatar,
/// connection name, dialect product label, and semantic `PROD` / `STAGING` / `TEST` / `RO` badges
/// (without `[MY]` / `[OR]` text prefixes).
pub fn connection_menu_item(
    conn: &zql_core::ConnectionProfile,
    is_favorite: bool,
    selected: bool,
) -> PopupMenuItem {
    connection_menu_item_for(conn, is_favorite, selected, current_locale())
}

/// Populate a grouped (Favorites / PROD / TEST / DEV) connection selection `PopupMenu` in `locale`.
pub fn populate_connection_menu_for(
    mut menu: PopupMenu,
    sorted_conns: &[zql_core::ConnectionProfile],
    fav_conns: &std::collections::HashSet<i64>,
    selected_conn_id: Option<i64>,
    on_select: ConnectionSelectCallback,
    manage_state: Option<Entity<AppState>>,
    locale: Locale,
) -> PopupMenu {
    menu = menu
        .min_w(px(304.0))
        .max_h(px(380.0))
        .scrollable(true)
        .check_side(Side::Right);
    if sorted_conns.is_empty() {
        menu = menu.item(
            PopupMenuItem::new(ShellMsg::HeaderNoConnections.get(locale)).disabled(true),
        );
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
                let selected = selected_conn_id == Some(cid);
                let is_fav = fav_conns.contains(&cid);
                let cb = on_select.clone();
                m = m.item(
                    connection_menu_item_for(c, is_fav, selected, locale)
                        .on_click(move |_, window, cx| cb(cid, window, cx)),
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
            menu = append_group(menu, ShellMsg::HeaderGroupFavorites.get(locale), &fav_group, wrote);
            wrote = true;
        }
        if !prod_group.is_empty() {
            menu = append_group(menu, ShellMsg::HeaderGroupProd.get(locale), &prod_group, wrote);
            wrote = true;
        }
        if !test_group.is_empty() {
            menu = append_group(menu, ShellMsg::HeaderGroupTest.get(locale), &test_group, wrote);
            wrote = true;
        }
        if !dev_group.is_empty() {
            menu = append_group(menu, ShellMsg::HeaderGroupDev.get(locale), &dev_group, wrote);
        }
    }
    if let Some(state_mgmt) = manage_state {
        menu = menu.separator().item(
            aligned_icon_menu_item(
                IconName::Settings,
                false,
                ShellMsg::HeaderManageConnections.get(locale),
            )
            .on_click(move |_, _, cx| {
                state_mgmt.update(cx, |s, cx| {
                    s.open_management(ManagementSection::Connections, cx);
                });
            }),
        );
    }
    menu
}

/// Populate a grouped (Favorites / PROD / TEST / DEV) connection selection `PopupMenu`.
pub fn populate_connection_menu(
    menu: PopupMenu,
    sorted_conns: &[zql_core::ConnectionProfile],
    fav_conns: &std::collections::HashSet<i64>,
    selected_conn_id: Option<i64>,
    on_select: ConnectionSelectCallback,
    manage_state: Option<Entity<AppState>>,
) -> PopupMenu {
    populate_connection_menu_for(
        menu,
        sorted_conns,
        fav_conns,
        selected_conn_id,
        on_select,
        manage_state,
        current_locale(),
    )
}

/// Sidebar connection switcher: dialect product vector icon avatar + connection name + caret, opening
/// the grouped (Favorites / PROD / TEST / DEV) connection menu.
pub fn connection_switcher(
    id: impl Into<gpui_kit::ElementId>,
    app_state: Entity<AppState>,
    tokens: &ThemeTokens,
    cx: &App,
) -> impl IntoElement {
    let (locale, active_conn, sorted_conns, fav_conns) = {
        let state = app_state.read(cx);
        (
            state.locale(),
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
        .unwrap_or_else(|| ShellMsg::HeaderSelectConnection.get(locale).to_string());
    let conn_tooltip = match active_conn.as_ref() {
        Some(c) => {
            let env_tag = if c.environment == Environment::Prod {
                " · PROD"
            } else if is_staging_tags(&c.tags) {
                " · STAGING"
            } else if c.environment == Environment::Test {
                " · TEST"
            } else {
                " · DEV"
            };
            format_conn_switcher_tooltip(
                &c.name,
                c.db_type.label_for(locale),
                env_tag,
                c.readonly,
                locale,
            )
        }
        None => ShellMsg::HeaderSelectConnectionTooltip.get(locale).to_string(),
    };

    let mut trigger = div()
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .min_w_0()
        .flex_1()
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
                .flex_1()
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
                .text_color(ThemeTokens::color(tokens.readonly_accent)),
        );
    }

    Button::new(id)
        .ghost()
        .small()
        .compact()
        .w_full()
        .max_w_full()
        .dropdown_caret(true)
        .tooltip(conn_tooltip)
        .child(trigger)
        .dropdown_menu(move |menu: PopupMenu, _window, _cx| {
            let st_sel = app_state_for_conn.clone();
            let on_select: ConnectionSelectCallback =
                std::rc::Rc::new(move |cid, _, cx| {
                    st_sel.update(cx, |s, cx| s.select_connection(cid, cx));
                });
            populate_connection_menu_for(
                menu,
                &sorted_conns,
                &fav_conns,
                active_conn_id,
                on_select,
                Some(app_state_for_conn.clone()),
                locale,
            )
        })
}

/// Compact sidebar star button that opens a favorites-only connection picker menu
/// and lets users star/unstar the active connection in one click.
pub fn favorite_connections_button(
    id: impl Into<gpui_kit::ElementId>,
    app_state: Entity<AppState>,
    tokens: &ThemeTokens,
    cx: &App,
) -> impl IntoElement {
    let (locale, active_conn, fav_list, fav_ids) = {
        let state = app_state.read(cx);
        let favs = state.favorite_connection_ids.clone();
        let list: Vec<zql_core::ConnectionProfile> = state
            .sorted_connections()
            .into_iter()
            .filter(|c| favs.contains(&c.id))
            .cloned()
            .collect();
        (state.locale(), state.active_connection().cloned(), list, favs)
    };
    let active_conn_id = active_conn.as_ref().map(|c| c.id);
    let active_is_fav = active_conn_id.is_some_and(|cid| fav_ids.contains(&cid));
    let fav_count = fav_list.len();
    let tip = format_fav_conns_tooltip(fav_count, locale);
    let icon_color = if active_is_fav {
        tokens.warning
    } else if fav_count > 0 {
        tokens.text_secondary
    } else {
        tokens.text_muted
    };

    Button::new(id)
        .ghost()
        .small()
        .compact()
        .w(px(CONTROL_SM))
        .h(px(CONTROL_SM))
        .flex_shrink_0()
        .icon(IconName::Star)
        .text_color(ThemeTokens::color(icon_color))
        .tooltip(tip)
        .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
            menu = menu
                .min_w(px(296.0))
                .max_h(px(360.0))
                .scrollable(true)
                .check_side(Side::Right);
            if let Some(ref cur) = active_conn {
                let cur_id = cur.id;
                let st_toggle = app_state.clone();
                let toggle_label = format_toggle_fav_conn(&cur.name, active_is_fav, locale);
                menu = menu
                    .item(
                        aligned_icon_menu_item(IconName::Star, active_is_fav, toggle_label)
                            .on_click(move |_, _, cx| {
                                st_toggle.update(cx, |s, cx| {
                                    s.toggle_favorite_connection(cur_id, cx);
                                });
                            }),
                    )
                    .separator();
            }

            menu = menu.label(format_fav_conns_heading(fav_count, locale));
            if fav_list.is_empty() {
                menu = menu.item(
                    PopupMenuItem::new(ShellMsg::HeaderFavEmptyItem.get(locale)).disabled(true),
                );
            } else {
                for c in &fav_list {
                    let cid = c.id;
                    let selected = active_conn_id == Some(cid);
                    let st_sel = app_state.clone();
                    menu = menu.item(connection_menu_item_for(c, true, selected, locale).on_click(
                        move |_, _, cx| {
                            st_sel.update(cx, |s, cx| s.select_connection(cid, cx));
                        },
                    ));
                }
            }

            let st_mgmt = app_state.clone();
            menu.separator().item(
                aligned_icon_menu_item(
                    IconName::Settings,
                    false,
                    ShellMsg::HeaderManageConnections.get(locale),
                )
                .on_click(move |_, _, cx| {
                    st_mgmt.update(cx, |s, cx| {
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
