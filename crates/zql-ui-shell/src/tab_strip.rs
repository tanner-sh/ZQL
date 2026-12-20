use crate::{
    primitives::status_dot,
    state::{AppState, DocumentTabId},
    theme::{FONT_SM, FONT_XS, TAB_STRIP_HEIGHT, ThemeTokens},
};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, point, px,
};
use zql_core::Environment;

/// Flat multi-connection horizontal scrollable document tab strip (`36px`) matching original
/// ZQL `.document-tab-bar`: raised folder tabs, `primary_soft` + `2px` bottom accent active
/// state, semantic icon colors, `数据`/`结构` kind pill badges, conditional overflow arrows, and
/// closed-tab recovery menu.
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
        }
    }

    fn tab_icon_color(id: &DocumentTabId, tokens: &ThemeTokens) -> u32 {
        match id {
            DocumentTabId::Sql(_) | DocumentTabId::CommandWindow(_) => tokens.primary,
            DocumentTabId::TableData { .. } => tokens.success,
            DocumentTabId::ObjectDetail { .. } | DocumentTabId::SchemaObject { .. } => {
                tokens.warning
            }
            DocumentTabId::ErDiagram { .. } => tokens.primary,
        }
    }

    fn tab_kind_badge(id: &DocumentTabId) -> Option<&'static str> {
        match id {
            DocumentTabId::TableData { .. } => Some("数据"),
            DocumentTabId::ObjectDetail { .. } => Some("结构"),
            DocumentTabId::SchemaObject { .. } => Some("对象"),
            DocumentTabId::CommandWindow(_) => Some("命令"),
            DocumentTabId::ErDiagram { .. } => Some("ER"),
            DocumentTabId::Sql(_) => None,
        }
    }

    fn scroll_by(&self, delta_x: f32) {
        let cur = self.scroll_handle.offset();
        let next_x: f32 = (f32::from(cur.x) + delta_x).min(0.0);
        self.scroll_handle.set_offset(point(px(next_x), cur.y));
    }
}

impl Render for DocumentTabStripView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, tabs, active_id, multi_conn, closed_tabs, active_conn_id, conn_map) = {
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
                // On the very first frame, child_bounds are populated during prepaint;
                // schedule one follow-up frame so scroll_to_active_item runs immediately.
                self.scroll_retry_frames += 1;
                window.request_animation_frame();
            } else {
                self.pending_scroll_ix = None;
                self.scroll_retry_frames = 0;
            }
        }

        let sql_tab_count = tabs
            .iter()
            .filter(|t| matches!(t.id, DocumentTabId::Sql(_)))
            .count();
        let show_overflow_arrows =
            tabs.len() > 6 || f32::from(self.scroll_handle.max_offset().x) > 1.0;

        let tabs_for_menu = tabs.clone();
        let closed_for_menu = closed_tabs.clone();
        let state_for_menu = self.app_state.clone();

        let tab_elements = tabs.into_iter().enumerate().map(|(ix, tab)| {
            let is_active = active_id.as_ref() == Some(&tab.id);
            let tid_activate = tab.id.clone();
            let tid_close = tab.id.clone();
            let can_close = !(matches!(tab.id, DocumentTabId::Sql(_)) && sql_tab_count <= 1);

            let bg = if is_active {
                ThemeTokens::color(tokens.primary_soft)
            } else {
                ThemeTokens::color(tokens.surface)
            };
            let border_color = if is_active {
                ThemeTokens::color_alpha(tokens.primary, 0.35)
            } else {
                ThemeTokens::color(tokens.border_subtle)
            };
            let hover_bg = if is_active {
                ThemeTokens::color(tokens.primary_soft)
            } else {
                ThemeTokens::color(tokens.surface_hover)
            };
            let text_color = if is_active {
                ThemeTokens::color(tokens.primary)
            } else {
                ThemeTokens::color(tokens.text)
            };
            let icon_color = Self::tab_icon_color(&tab.id, &tokens);
            let kind_badge = Self::tab_kind_badge(&tab.id);
            let display_title = tab
                .title
                .strip_suffix(" · 结构")
                .unwrap_or(&tab.title)
                .to_string();

            let mut item = div()
                .id(("doc-tab", ix))
                .relative()
                .h(px(TAB_STRIP_HEIGHT - 4.0))
                .px(px(10.0))
                .rounded_t(px(5.0))
                .bg(bg)
                .border_t_1()
                .border_l_1()
                .border_r_1()
                .border_color(border_color)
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
                .child(
                    Icon::new(Self::tab_icon(&tab.id))
                        .size(px(13.0))
                        .text_color(ThemeTokens::color(icon_color)),
                );

            // 2px BOTTOM primary accent bar matching original `.document-tab-item.is-active`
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

            // Show connection badge when open tabs span >1 connection (red for Prod)
            if multi_conn && let Some((cname, env)) = conn_map.get(&tab.connection_id) {
                let is_prod = *env == Environment::Prod;
                let badge_fg = if is_prod {
                    tokens.danger
                } else {
                    tokens.text_secondary
                };
                let badge_bg = if is_prod {
                    ThemeTokens::color_alpha(tokens.danger, 0.14)
                } else {
                    ThemeTokens::color(tokens.surface_subtle)
                };
                item = item.child(
                    div()
                        .max_w(px(120.0))
                        .min_w_0()
                        .overflow_hidden()
                        .truncate()
                        .flex_shrink_0()
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(badge_bg)
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(badge_fg))
                        .child(cname.clone()),
                );
            }

            item = item.child(
                div()
                    .max_w(px(160.0))
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(text_color)
                    .font_weight(if is_active {
                        gpui_kit::FontWeight::SEMIBOLD
                    } else {
                        gpui_kit::FontWeight::NORMAL
                    })
                    .child(display_title),
            );

            if let Some(kind_lbl) = kind_badge {
                item = item.child(
                    div()
                        .flex_shrink_0()
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(if is_active {
                            ThemeTokens::color_alpha(tokens.primary, 0.12)
                        } else {
                            ThemeTokens::color(tokens.surface_subtle)
                        })
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(if is_active {
                            tokens.primary
                        } else {
                            tokens.text_secondary
                        }))
                        .child(kind_lbl),
                );
            }

            if tab.dirty {
                item = item.child(status_dot(tokens.warning));
            }

            if can_close {
                item = item.child(
                    Button::new(("doc-tab-close", ix))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(ComponentIconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_state
                                .update(cx, |s, cx| s.close_tab(&tid_close, cx));
                        })),
                );
            }

            item
        });

        let mut bar = div()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT))
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .pt(px(3.0))
            .px(px(8.0))
            .flex()
            .items_end()
            .gap(px(4.0));

        if show_overflow_arrows {
            bar = bar.child(
                div().pb(px(3.0)).child(
                    Button::new("tab-scroll-left")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronLeft)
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
                .flex()
                .items_end()
                .gap(px(4.0))
                .children(tab_elements),
        );

        if show_overflow_arrows {
            bar = bar.child(
                div().pb(px(3.0)).child(
                    Button::new("tab-scroll-right")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronRight)
                        .on_click(cx.listener(|this, _, _, _| this.scroll_by(-160.0))),
                ),
            );
        }

        bar.child(
            div()
                .pb(px(3.0))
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
