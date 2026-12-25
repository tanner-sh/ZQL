use crate::{
    i18n::{ShellMsg, shell::format_shortcut_tooltip},
    primitives::{icon_button, status_dot, window_drag_area},
    state::{AppState, DocumentTabId, WorkbenchEvent, WorkspaceToolKind},
    theme::{
        CONTROL_SM, FONT_MD, FONT_SM, ICON_SM, SPACE_2XS, SPACE_MD, SPACE_SM, SPACE_XS,
        TAB_PILL_HEIGHT, TAB_STRIP_HEIGHT, TRAFFIC_LIGHT_SAFE_WIDTH, ThemeTokens,
    },
};
use gpui_kit::{
    ClipboardItem, Context, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollEvent, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    point, px,
};
use std::{cell::Cell, rc::Rc};
use zql_core::Environment;

/// Every unpinned workbench tab can be closed (including the last remaining tab,
/// which returns the main panel to the welcome empty state). Pinned tabs hide their
/// close affordances until unpinned to prevent accidental dismissal.
#[inline]
pub const fn can_close_tab(is_pinned: bool) -> bool {
    !is_pinned
}

/// Winc tab row at the top of the floating main panel (`TAB_STRIP_HEIGHT`, aligned with the traffic lights):
/// - Crisp semantic-tinted tab icons across all 7 workspace document types
/// - Elevated active pill (`surface_raised` / `surface_active` + hairline border + left semantic accent bar)
/// - Always-visible `+`, tab list dropdown `⌄`, app-owned window drag filler, and (when sidebar hidden)
///   a traffic-light safe area + sidebar toggle at the leading edge
pub struct DocumentTabStripView {
    app_state: Entity<AppState>,
    scroll_handle: ScrollHandle,
    last_scrolled_active_tab: Option<DocumentTabId>,
    last_tab_count: usize,
    pending_scroll_ix: Option<usize>,
    scroll_retry_frames: u8,
    drag_armed: Rc<Cell<bool>>,
    leading_drag_armed: Rc<Cell<bool>>,
    _subscriptions: Vec<Subscription>,
}

impl DocumentTabStripView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            scroll_handle: ScrollHandle::new(),
            last_scrolled_active_tab: None,
            last_tab_count: 0,
            pending_scroll_ix: None,
            scroll_retry_frames: 0,
            drag_armed: Rc::new(Cell::new(false)),
            leading_drag_armed: Rc::new(Cell::new(false)),
            _subscriptions: vec![obs],
        }
    }

    fn tab_icon(id: &DocumentTabId) -> IconName {
        match id {
            DocumentTabId::Sql(_) => IconName::FileCode,
            DocumentTabId::CommandWindow(_) => IconName::Terminal,
            DocumentTabId::TableData { .. } => IconName::Table2,
            DocumentTabId::ObjectDetail { .. } => IconName::Layers,
            DocumentTabId::SchemaObject { .. } => IconName::Code,
            DocumentTabId::Tool(kind) => match kind {
                WorkspaceToolKind::Connections => IconName::Database,
                WorkspaceToolKind::Backups => IconName::HardDrive,
                WorkspaceToolKind::Diagnostics => IconName::Server,
                WorkspaceToolKind::Compare => IconName::Layers,
                WorkspaceToolKind::ExportTransfer => IconName::Download,
                WorkspaceToolKind::DataSearch => IconName::Search,
                WorkspaceToolKind::Audit => IconName::ShieldCheck,
            },
            DocumentTabId::Management => IconName::SlidersHorizontal,
        }
    }

    fn tab_semantic_hex(id: &DocumentTabId, is_active: bool, tokens: &ThemeTokens) -> u32 {
        match id {
            DocumentTabId::Sql(_) => tokens.primary,
            DocumentTabId::CommandWindow(_) => tokens.object_sequence,
            DocumentTabId::TableData { .. } => tokens.object_table,
            DocumentTabId::ObjectDetail { .. } => tokens.warning,
            DocumentTabId::SchemaObject { kind, .. } => tokens.object_accent(Some(*kind)),
            DocumentTabId::Tool(kind) => match kind {
                WorkspaceToolKind::Connections => tokens.primary,
                WorkspaceToolKind::Backups => tokens.success,
                WorkspaceToolKind::Diagnostics => tokens.env_test,
                WorkspaceToolKind::Compare => tokens.object_matview,
                WorkspaceToolKind::ExportTransfer => tokens.object_routine,
                WorkspaceToolKind::DataSearch => tokens.object_view,
                WorkspaceToolKind::Audit => tokens.warning,
            },
            DocumentTabId::Management => {
                if is_active {
                    tokens.primary
                } else {
                    tokens.text_secondary
                }
            }
        }
    }

    fn tab_icon_color(id: &DocumentTabId, is_active: bool, tokens: &ThemeTokens) -> Hsla {
        let hex = Self::tab_semantic_hex(id, is_active, tokens);
        ThemeTokens::color_alpha(hex, if is_active { 1.0 } else { 0.66 })
    }

    fn scroll_by(&self, delta_x: f32) {
        let cur = self.scroll_handle.offset();
        let max_x: f32 = self.scroll_handle.max_offset().x.into();
        let next_x: f32 = (f32::from(cur.x) + delta_x).clamp(-max_x.max(0.0), 0.0);
        self.scroll_handle.set_offset(point(px(next_x), cur.y));
    }
}

impl Render for DocumentTabStripView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            locale,
            tabs,
            active_id,
            pinned_ids,
            multi_conn,
            closed_tabs,
            active_conn_id,
            conn_map,
            explorer_collapsed,
            toggle_sidebar_sc,
            new_tab_sc,
        ) = {
            let state = self.app_state.read(cx);
            let conn_map = state
                .connections
                .iter()
                .map(|c| (c.id, (c.name.clone(), c.environment)))
                .collect::<std::collections::HashMap<_, _>>();
            (
                state.tokens(),
                state.locale(),
                state.tabs.clone(),
                state.active_tab_id.clone(),
                state.pinned_tab_ids.clone(),
                state.has_multiple_tab_connections(),
                state.closed_tabs.clone(),
                state.active_connection_id,
                conn_map,
                state.explorer_collapsed,
                state.effective_shortcut_display("view.toggle_explorer"),
                state.effective_shortcut_display("view.new_sql_tab"),
            )
        };

        // Ensure the active tab is scrolled into view on restore, activation, or tab list changes.
        let active_ix = active_id
            .as_ref()
            .and_then(|aid| tabs.iter().position(|t| &t.id == aid));
        if active_id != self.last_scrolled_active_tab || tabs.len() != self.last_tab_count {
            self.last_scrolled_active_tab = active_id.clone();
            self.last_tab_count = tabs.len();
            self.pending_scroll_ix = active_ix;
            self.scroll_retry_frames = 0;
        }
        if let Some(ix) = self.pending_scroll_ix {
            self.scroll_handle.scroll_to_item(ix);
            if self.scroll_handle.bounds_for_item(ix).is_some() {
                self.pending_scroll_ix = None;
                self.scroll_retry_frames = 0;
            } else if self.scroll_retry_frames < 2 {
                self.scroll_retry_frames += 1;
                window.request_animation_frame();
            } else {
                self.pending_scroll_ix = None;
                self.scroll_retry_frames = 0;
            }
        }

        let total_tabs = tabs.len();
        let has_any_tabs = total_tabs > 0;
        let has_menu_entries = has_any_tabs || !closed_tabs.is_empty();
        let show_overflow_arrows = f32::from(self.scroll_handle.max_offset().x) > 1.0;

        let tabs_for_menu = tabs.clone();
        let closed_for_menu = closed_tabs.clone();
        let state_for_menu = self.app_state.clone();

        let tab_elements = tabs.into_iter().enumerate().map(|(ix, tab)| {
            let is_active = active_id.as_ref() == Some(&tab.id);
            let is_pinned = pinned_ids.contains(&tab.id);
            let is_sql = matches!(tab.id, DocumentTabId::Sql(_));
            let tid_activate = tab.id.clone();
            let tid_middle = tab.id.clone();
            let tid_close = tab.id.clone();
            let tid_ctx = tab.id.clone();
            let display_title = match &tab.id {
                DocumentTabId::Management => ShellMsg::SettingsTitle.get(locale).to_string(),
                DocumentTabId::Tool(kind) => kind.label_for(locale).to_string(),
                _ => tab.title.clone(),
            };
            let title_ctx = display_title.clone();
            let tip_title = match conn_map.get(&tab.connection_id) {
                Some((cname, env)) if tab.id.is_connection_scoped() => {
                    let env_tag = match env {
                        Environment::Prod => " [PROD]",
                        Environment::Test => " [TEST]",
                        Environment::Dev => "",
                    };
                    let schema_suffix = tab
                        .execution_schema
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" / {s}"))
                        .unwrap_or_default();
                    format!("{display_title} — {cname}{schema_suffix}{env_tag}")
                }
                _ => display_title.clone(),
            };
            let can_close = can_close_tab(is_pinned);
            let has_others = total_tabs > 1;
            let has_right = ix + 1 < total_tabs;
            let tab_env = tab
                .id
                .is_connection_scoped()
                .then(|| conn_map.get(&tab.connection_id).map(|(_, env)| *env))
                .flatten();
            let is_prod_tab = tab_env == Some(Environment::Prod);

            let active_bg = ThemeTokens::color(tokens.surface_raised);
            let bg = if is_active {
                active_bg
            } else {
                ThemeTokens::transparent()
            };
            let hover_bg = if is_active {
                active_bg
            } else {
                ThemeTokens::color(tokens.surface_hover)
            };
            let active_border = if is_prod_tab {
                ThemeTokens::color_alpha(tokens.danger, 0.42)
            } else if tokens.mode.is_dark() {
                ThemeTokens::color(tokens.border_strong)
            } else {
                ThemeTokens::color(tokens.border)
            };
            let text_color = if is_active {
                ThemeTokens::color(tokens.text)
            } else {
                ThemeTokens::color(tokens.text_secondary)
            };
            let icon_color = Self::tab_icon_color(&tab.id, is_active, &tokens);
            let group_name = SharedString::from(format!("doc-tab-g-{ix}"));

            let mut item = div()
                .id(("doc-tab", ix))
                .group(group_name.clone())
                .relative()
                .h(px(TAB_PILL_HEIGHT))
                .min_w(px(if is_pinned { 64.0 } else { 84.0 }))
                .max_w(px(224.0))
                .pl(px(SPACE_MD))
                .pr(px(SPACE_XS))
                .rounded(ThemeTokens::radius_md())
                .bg(bg)
                .when(is_active, |d| {
                    d.border_1()
                        .border_color(active_border)
                        .shadow(tokens.thumb_shadow())
                })
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .flex_shrink_0()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip_title.clone()).build(window, cx))
                .hover(move |s| s.bg(hover_bg))
                .active({
                    let press_bg = if is_active {
                        active_bg
                    } else {
                        ThemeTokens::color(tokens.surface_active)
                    };
                    move |s| s.bg(press_bg)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab(&tid_activate, cx));
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| {
                        if can_close {
                            cx.stop_propagation();
                            this.app_state.update(cx, |s, cx| {
                                s.request_close_tab(tid_middle.clone(), cx);
                            });
                        }
                    }),
                )
                .child(
                    Icon::new(if is_pinned {
                        IconName::Pin
                    } else {
                        Self::tab_icon(&tab.id)
                    })
                    .size(px(ICON_SM))
                    .flex_shrink_0()
                    .text_color(icon_color),
                );

            // High-visibility PROD indicator dot without inner-corner straight rail collision.
            if is_prod_tab {
                item = item.child(status_dot(tokens.danger));
            }

            // Compact connection prefix only when tabs span >1 connection
            if multi_conn
                && tab.id.is_connection_scoped()
                && let Some((cname, env)) = conn_map.get(&tab.connection_id)
            {
                let badge_fg = match env {
                    Environment::Prod => tokens.danger,
                    Environment::Test => tokens.env_test,
                    Environment::Dev => tokens.text_muted,
                };
                item = item.child(
                    div()
                        .max_w(px(76.0))
                        .min_w_0()
                        .overflow_hidden()
                        .truncate()
                        .flex_shrink_0()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(badge_fg))
                        .child(format!("{cname}:")),
                );
            }

            item = item.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(160.0))
                    .truncate()
                    .text_size(px(FONT_MD))
                    .text_color(text_color)
                    .font_weight(if is_active {
                        gpui_kit::FontWeight::MEDIUM
                    } else {
                        gpui_kit::FontWeight::NORMAL
                    })
                    .child(display_title),
            );

            // Single trailing slot: dirty amber dot swaps to `×` on hover;
            // clean inactive tabs reveal `×` smoothly on hover.
            if can_close || tab.dirty {
                let mut trailing = div()
                    .relative()
                    .w(px(CONTROL_SM - SPACE_XS))
                    .h(px(CONTROL_SM - SPACE_XS))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center();

                if tab.dirty {
                    let mut dot_wrap = div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(status_dot(tokens.cell_dirty_corner));
                    if can_close {
                        dot_wrap = dot_wrap.group_hover(group_name.clone(), |s| s.opacity(0.0));
                    }
                    trailing = trailing.child(dot_wrap);
                }

                if can_close {
                    let default_op = if tab.dirty {
                        0.0
                    } else if is_active {
                        0.65
                    } else {
                        0.0
                    };
                    trailing = trailing.child(
                        div()
                            .opacity(default_op)
                            .group_hover(group_name.clone(), |s| s.opacity(1.0))
                            .child(
                                Button::new(("doc-tab-close", ix))
                                    .ghost()
                                    .small()
                                    .compact()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app_state.update(cx, |s, cx| {
                                            s.request_close_tab(tid_close.clone(), cx);
                                        });
                                    })),
                            ),
                    );
                }
                item = item.child(trailing);
            }

            let st_ctx = self.app_state.clone();
            item.context_menu(move |mut menu: PopupMenu, _window, _cx| {
                let s_pin = st_ctx.clone();
                let t_pin = tid_ctx.clone();
                menu = menu.item(
                    PopupMenuItem::new(if is_pinned {
                        ShellMsg::TabUnpin.get(locale)
                    } else {
                        ShellMsg::TabPin.get(locale)
                    })
                    .icon(IconName::Pin)
                    .on_click(move |_, _, cx| {
                        s_pin.update(cx, |s, cx| s.toggle_pin_tab(&t_pin, cx));
                    }),
                );

                if is_sql {
                    let s_dup = st_ctx.clone();
                    let t_dup = tid_ctx.clone();
                    menu = menu.item(
                        PopupMenuItem::new(ShellMsg::TabDuplicateSql.get(locale))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                s_dup.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::DuplicateSqlTab(t_dup.clone()));
                                });
                            }),
                    );
                }

                let title_copy = title_ctx.clone();
                menu = menu.item(
                    PopupMenuItem::new(ShellMsg::TabCopyTitle.get(locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(title_copy.clone()));
                        }),
                );

                menu = menu.separator();
                if can_close {
                    let s_cl = st_ctx.clone();
                    let t_cl = tid_ctx.clone();
                    menu = menu.item(
                        PopupMenuItem::new(ShellMsg::TabCloseCurrent.get(locale))
                            .icon(ComponentIconName::Close)
                            .on_click(move |_, _, cx| {
                                s_cl.update(cx, |s, cx| s.request_close_tab(t_cl.clone(), cx));
                            }),
                    );
                }
                if has_others {
                    let s_oth = st_ctx.clone();
                    let t_oth = tid_ctx.clone();
                    menu = menu.item(
                        PopupMenuItem::new(ShellMsg::TabCloseOthers.get(locale)).on_click(
                            move |_, _, cx| {
                                s_oth.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::RequestCloseOtherTabs(t_oth.clone()));
                                });
                            },
                        ),
                    );
                }
                if has_right {
                    let s_rt = st_ctx.clone();
                    let t_rt = tid_ctx.clone();
                    menu = menu.item(
                        PopupMenuItem::new(ShellMsg::TabCloseRight.get(locale)).on_click(
                            move |_, _, cx| {
                                s_rt.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::RequestCloseRightTabs(t_rt.clone()));
                                });
                            },
                        ),
                    );
                }
                menu
            })
        });

        let mut bar = div()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .pl(px(SPACE_SM))
            .gap(px(SPACE_2XS));

        // Sidebar hidden: reserve the traffic-light safe area and surface the sidebar toggle here.
        if explorer_collapsed {
            let show_sidebar_tip =
                format_shortcut_tooltip(ShellMsg::TabShowSidebar.get(locale), &toggle_sidebar_sc);
            bar = bar.child(
                window_drag_area("tab-strip-leading-drag", self.leading_drag_armed.clone())
                    .h_full()
                    .flex_shrink_0()
                    .pl(px(TRAFFIC_LIGHT_SAFE_WIDTH - SPACE_SM))
                    .pr(px(SPACE_SM))
                    .flex()
                    .items_center()
                    .child(
                        icon_button("tab-strip-show-sidebar", IconName::PanelLeft, &tokens)
                            .tooltip(move |window, cx| {
                                Tooltip::new(show_sidebar_tip.clone()).build(window, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                            })),
                    ),
            );
        }

        if show_overflow_arrows {
            bar = bar.child(
                Button::new("tab-scroll-left")
                    .ghost()
                    .small()
                    .icon(IconName::ChevronLeft)
                    .tooltip(ShellMsg::TabScrollLeft.get(locale))
                    .on_click(cx.listener(|this, _, _, _| this.scroll_by(160.0))),
            );
        }

        if has_any_tabs {
            bar = bar.child(
                div()
                    .id("doc-tabs-scroll")
                    .flex_shrink(1.0)
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll_handle)
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, _| {
                        let delta = ev.delta.pixel_delta(px(16.0));
                        let dx: f32 = delta.x.into();
                        let dy: f32 = delta.y.into();
                        let scroll = if dx.abs() > 0.5 { dx } else { dy };
                        if scroll.abs() > 0.5 {
                            this.scroll_by(scroll);
                        }
                    }))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .children(tab_elements),
            );
        }

        if show_overflow_arrows {
            bar = bar.child(
                Button::new("tab-scroll-right")
                    .ghost()
                    .small()
                    .icon(IconName::ChevronRight)
                    .tooltip(ShellMsg::TabScrollRight.get(locale))
                    .on_click(cx.listener(|this, _, _, _| this.scroll_by(-160.0))),
            );
        }

        let new_tab_tip = format_shortcut_tooltip(ShellMsg::TabNewSql.get(locale), &new_tab_sc);
        bar.child(
            icon_button("tab-new-sql", IconName::Plus, &tokens)
                .tooltip(move |window, cx| Tooltip::new(new_tab_tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(cid) = active_conn_id {
                        this.app_state.update(cx, |s, cx| {
                            s.open_new_sql_tab(cid, None, None, None, cx);
                        });
                    } else {
                        this.app_state.update(cx, |s, cx| {
                            s.open_tool(WorkspaceToolKind::Connections, None, cx);
                        });
                    }
                })),
        )
        .children(has_menu_entries.then(|| {
            Button::new("tab-list-menu")
                .ghost()
                .small()
                .compact()
                .h(px(CONTROL_SM))
                .w(px(CONTROL_SM))
                .icon(IconName::ChevronDown)
                .tooltip(ShellMsg::TabListMenuTooltip.get(locale))
                .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                    menu = menu.min_w(px(248.0)).max_h(px(360.0)).scrollable(true);
                    if tabs_for_menu.is_empty() {
                        menu = menu.item(
                            PopupMenuItem::new(ShellMsg::TabNoneOpen.get(locale)).disabled(true),
                        );
                    } else {
                        menu = menu.label(ShellMsg::TabOpenSection.get(locale));
                        for t in &tabs_for_menu {
                            let tid = t.id.clone();
                            let ic = Self::tab_icon(&t.id);
                            let st = state_for_menu.clone();
                            let menu_title = match &t.id {
                                DocumentTabId::Management => {
                                    ShellMsg::SettingsTitle.get(locale).to_string()
                                }
                                DocumentTabId::Tool(kind) => kind.label_for(locale).to_string(),
                                _ => t.title.clone(),
                            };
                            menu = menu.item(
                                PopupMenuItem::new(menu_title)
                                    .icon(ic)
                                    .checked(active_id.as_ref() == Some(&t.id))
                                    .on_click(move |_, _, cx| {
                                        st.update(cx, |s, cx| s.activate_tab(&tid, cx));
                                    }),
                            );
                        }
                    }
                    if !closed_for_menu.is_empty() {
                        menu = menu
                            .separator()
                            .label(ShellMsg::TabRecentlyClosedSection.get(locale));
                        for (idx, ct) in closed_for_menu.iter().take(10).enumerate() {
                            let st = state_for_menu.clone();
                            menu = menu.item(
                                PopupMenuItem::new(ct.title.clone())
                                    .icon(IconName::Clock)
                                    .on_click(move |_, _, cx| {
                                        st.update(cx, |s, cx| s.reopen_closed_tab(idx, cx));
                                    }),
                            );
                        }
                    }
                    menu
                })
        }))
        .child(
            window_drag_area("tab-strip-drag-filler", self.drag_armed.clone())
                .flex_1()
                .min_w(px(SPACE_MD * 3.0))
                .h_full(),
        )
    }
}
