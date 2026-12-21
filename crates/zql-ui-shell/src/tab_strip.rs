use crate::{
    primitives::status_dot,
    state::{AppState, DocumentTabId, WorkbenchEvent},
    theme::{FONT_SM, FONT_XS, TAB_STRIP_HEIGHT, ThemeTokens},
};
use gpui_kit::{
    ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollEvent, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, point, px,
};
use zql_core::Environment;

/// Winc-inspired `32px` seamless flat precision document tab strip:
/// - `app_bg` trough with `1px` hairline vertical dividers
/// - Active tab seamlessly bridges the bottom `1px` border into `surface` canvas + crisp `2px` top accent line
///   (danger red when the tab targets a `PROD` connection!)
/// - Middle-click to close, mouse wheel horizontal scroll, right-click context menu (pin/duplicate/close others/close right)
/// - Same-slot dirty indicator (`●`) ↔ close (`×`) hover transition with hover-reveal on inactive tabs
pub struct DocumentTabStripView {
    app_state: Entity<AppState>,
    scroll_handle: ScrollHandle,
    last_scrolled_active_tab: Option<DocumentTabId>,
    last_tab_count: usize,
    pending_scroll_ix: Option<usize>,
    scroll_retry_frames: u8,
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
            DocumentTabId::ErDiagram { .. } => IconName::Sparkles,
            DocumentTabId::Management => IconName::SlidersHorizontal,
        }
    }

    fn tab_icon_color(id: &DocumentTabId, is_active: bool, tokens: &ThemeTokens) -> u32 {
        if !is_active {
            return tokens.text_muted;
        }
        match id {
            DocumentTabId::Sql(_) | DocumentTabId::CommandWindow(_) => tokens.primary,
            DocumentTabId::TableData { .. } => tokens.success,
            DocumentTabId::ObjectDetail { .. } | DocumentTabId::SchemaObject { .. } => {
                tokens.warning
            }
            DocumentTabId::ErDiagram { .. } | DocumentTabId::Management => tokens.primary,
        }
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
            tabs,
            active_id,
            pinned_ids,
            multi_conn,
            closed_tabs,
            active_conn_id,
            conn_map,
        ) = {
            let state = self.app_state.read(cx);
            let conn_map = state
                .connections
                .iter()
                .map(|c| (c.id, (c.name.clone(), c.environment)))
                .collect::<std::collections::HashMap<_, _>>();
            (
                state.tokens(),
                state.tabs.clone(),
                state.active_tab_id.clone(),
                state.pinned_tab_ids.clone(),
                state.has_multiple_tab_connections(),
                state.closed_tabs.clone(),
                state.active_connection_id,
                conn_map,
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
        let sql_tab_count = tabs
            .iter()
            .filter(|t| matches!(t.id, DocumentTabId::Sql(_)))
            .count();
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
            let title_ctx = tab.title.clone();
            let can_close = !is_pinned && !(is_sql && sql_tab_count <= 1);
            let has_others = total_tabs > 1;
            let has_right = ix + 1 < total_tabs;
            let is_prod_tab = tab.id.is_connection_scoped()
                && conn_map
                    .get(&tab.connection_id)
                    .is_some_and(|(_, env)| *env == Environment::Prod);

            let bg = if is_active {
                ThemeTokens::color(tokens.surface)
            } else {
                ThemeTokens::color(tokens.app_bg)
            };
            let hover_bg = if is_active {
                ThemeTokens::color(tokens.surface)
            } else {
                ThemeTokens::color(tokens.surface_hover)
            };
            let text_color = if is_active {
                ThemeTokens::color(tokens.text)
            } else {
                ThemeTokens::color(tokens.text_secondary)
            };
            let icon_color = Self::tab_icon_color(&tab.id, is_active, &tokens);
            let top_accent = if is_prod_tab {
                tokens.danger
            } else {
                tokens.primary
            };
            let group_name = SharedString::from(format!("doc-tab-g-{ix}"));

            let mut item = div()
                .id(("doc-tab", ix))
                .group(group_name.clone())
                .relative()
                .h_full()
                .min_w(px(if is_pinned { 72.0 } else { 88.0 }))
                .max_w(px(210.0))
                .px(px(10.0))
                .bg(bg)
                .border_r_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.activate_tab(&tid_activate, cx));
                    }),
                )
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
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(if is_pinned && is_active {
                        tokens.primary
                    } else {
                        icon_color
                    })),
                );

            // Crisp 2px TOP indicator bar + 1px bottom canvas bridge on active tab
            if is_active {
                item = item
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.0))
                            .bg(ThemeTokens::color(top_accent)),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(-1.0))
                            .left_0()
                            .right_0()
                            .h(px(1.5))
                            .bg(ThemeTokens::color(tokens.surface)),
                    );
            }

            // Compact connection prefix only when tabs span >1 connection
            if multi_conn
                && tab.id.is_connection_scoped()
                && let Some((cname, env)) = conn_map.get(&tab.connection_id)
            {
                let is_prod = *env == Environment::Prod;
                let badge_fg = if is_prod {
                    tokens.danger
                } else {
                    tokens.text_muted
                };
                item = item.child(
                    div()
                        .max_w(px(76.0))
                        .min_w_0()
                        .overflow_hidden()
                        .truncate()
                        .flex_shrink_0()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(badge_fg))
                        .child(format!("{cname}:")),
                );
            }

            item = item.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(156.0))
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(text_color)
                    .font_weight(if is_active {
                        gpui_kit::FontWeight::MEDIUM
                    } else {
                        gpui_kit::FontWeight::NORMAL
                    })
                    .child(tab.title.clone()),
            );

            // Winc/Zed-style single trailing slot: dirty amber dot swaps to `×` on hover;
            // clean inactive tabs reveal `×` smoothly on hover.
            if can_close || tab.dirty {
                let mut trailing = div()
                    .relative()
                    .w(px(18.0))
                    .h(px(18.0))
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
                        .child(status_dot(tokens.warning));
                    if can_close {
                        dot_wrap = dot_wrap.group_hover(group_name.clone(), |s| s.opacity(0.0));
                    }
                    trailing = trailing.child(dot_wrap);
                }

                if can_close {
                    let default_op = if tab.dirty {
                        0.0
                    } else if is_active {
                        0.72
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
                                    .xsmall()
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
                    PopupMenuItem::new(if is_pinned { "取消固定标签" } else { "固定标签" })
                        .icon(IconName::Pin)
                        .on_click(move |_, _, cx| {
                            s_pin.update(cx, |s, cx| s.toggle_pin_tab(&t_pin, cx));
                        }),
                );

                if is_sql {
                    let s_dup = st_ctx.clone();
                    let t_dup = tid_ctx.clone();
                    menu = menu.item(
                        PopupMenuItem::new("复制为新 SQL 标签")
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
                    PopupMenuItem::new("复制标签标题")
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
                        PopupMenuItem::new("关闭当前标签")
                            .icon(ComponentIconName::Close)
                            .on_click(move |_, _, cx| {
                                s_cl.update(cx, |s, cx| s.request_close_tab(t_cl.clone(), cx));
                            }),
                    );
                }
                if has_others {
                    let s_oth = st_ctx.clone();
                    let t_oth = tid_ctx.clone();
                    menu = menu.item(PopupMenuItem::new("关闭其他未固定标签").on_click(
                        move |_, _, cx| {
                            s_oth.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::RequestCloseOtherTabs(t_oth.clone()));
                            });
                        },
                    ));
                }
                if has_right {
                    let s_rt = st_ctx.clone();
                    let t_rt = tid_ctx.clone();
                    menu = menu.item(PopupMenuItem::new("关闭右侧未固定标签").on_click(
                        move |_, _, cx| {
                            s_rt.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::RequestCloseRightTabs(t_rt.clone()));
                            });
                        },
                    ));
                }
                menu
            })
        });

        let mut bar = div()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT))
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.app_bg))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center();

        if show_overflow_arrows {
            bar = bar.child(
                div()
                    .px(px(2.0))
                    .border_r_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .child(
                        Button::new("tab-scroll-left")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronLeft)
                            .tooltip("向左滚动标签")
                            .on_click(cx.listener(|this, _, _, _| this.scroll_by(160.0))),
                    ),
            );
        }

        bar = bar.child(
            div()
                .id("doc-tabs-scroll")
                .flex_1()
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
                .children(tab_elements),
        );

        if show_overflow_arrows {
            bar = bar.child(
                div()
                    .px(px(2.0))
                    .border_l_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .child(
                        Button::new("tab-scroll-right")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronRight)
                            .tooltip("向右滚动标签")
                            .on_click(cx.listener(|this, _, _, _| this.scroll_by(-160.0))),
                    ),
            );
        }

        bar.child(
            div()
                .px(px(6.0))
                .h_full()
                .border_l_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_shrink_0()
                .child(
                    Button::new("tab-new-sql")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("新建 SQL 标签页 (Alt+N)")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(cid) = active_conn_id {
                                this.app_state.update(cx, |s, cx| {
                                    s.open_new_sql_tab(cid, None, None, None, cx);
                                });
                            }
                        })),
                )
                .child(
                    Button::new("tab-list-menu")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .tooltip("全部标签页 / 恢复已关闭标签")
                        .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                            menu = menu.min_w(px(240.0)).max_h(px(360.0)).scrollable(true);
                            if tabs_for_menu.is_empty() {
                                menu =
                                    menu.item(PopupMenuItem::new("暂无打开的标签页").disabled(true));
                            } else {
                                menu = menu.label("已打开标签页");
                                for t in &tabs_for_menu {
                                    let tid = t.id.clone();
                                    let st = state_for_menu.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(t.title.clone())
                                            .checked(active_id.as_ref() == Some(&t.id))
                                            .on_click(move |_, _, cx| {
                                                st.update(cx, |s, cx| s.activate_tab(&tid, cx));
                                            }),
                                    );
                                }
                            }
                            if !closed_for_menu.is_empty() {
                                menu = menu.separator().label("最近关闭（点击恢复）");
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
                        }),
                ),
        )
    }
}
