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
use mdd_core::Environment;

/// Flat multi-connection horizontal scrollable document tab strip with left/right overflow buttons,
/// dirty markers, multi-connection prod badges, `+` new SQL tab button, and tab-list/closed-tab recovery menu.
pub struct DocumentTabStripView {
    app_state: Entity<AppState>,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl DocumentTabStripView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            scroll_handle: ScrollHandle::new(),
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

    fn scroll_by(&self, delta_x: f32) {
        let cur = self.scroll_handle.offset();
        let next_x: f32 = (f32::from(cur.x) + delta_x).min(0.0);
        self.scroll_handle.set_offset(point(px(next_x), cur.y));
    }
}

impl Render for DocumentTabStripView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

        let tabs_for_menu = tabs.clone();
        let closed_for_menu = closed_tabs.clone();
        let state_for_menu = self.app_state.clone();

        let tab_elements = tabs.into_iter().enumerate().map(|(ix, tab)| {
            let is_active = active_id.as_ref() == Some(&tab.id);
            let tid_activate = tab.id.clone();
            let tid_close = tab.id.clone();
            let bg = if is_active {
                ThemeTokens::color(tokens.surface)
            } else {
                ThemeTokens::color(tokens.surface_subtle)
            };
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            let text_color = if is_active {
                ThemeTokens::color(tokens.text)
            } else {
                ThemeTokens::color(tokens.text_secondary)
            };

            let mut item = div()
                .id(("doc-tab", ix))
                .relative()
                .h(px(TAB_STRIP_HEIGHT - 4.0))
                .px(px(10.0))
                .rounded_t(ThemeTokens::radius_sm())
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
                .child(
                    Icon::new(Self::tab_icon(&tab.id))
                        .size(px(13.0))
                        .text_color(if is_active {
                            ThemeTokens::color(tokens.primary)
                        } else {
                            ThemeTokens::color(tokens.text_secondary)
                        }),
                );

            if is_active {
                item = item.child(
                    div()
                        .absolute()
                        .top_0()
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
                    ThemeTokens::color(tokens.app_bg)
                };
                item = item.child(
                    div()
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
                    .text_size(px(FONT_SM))
                    .text_color(text_color)
                    .font_weight(if is_active {
                        gpui_kit::FontWeight::MEDIUM
                    } else {
                        gpui_kit::FontWeight::NORMAL
                    })
                    .child(tab.title),
            );

            if tab.dirty {
                item = item.child(status_dot(tokens.warning));
            }

            item.child(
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
            )
        });

        div()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT))
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .px(px(4.0))
            .flex()
            .items_end()
            .gap(px(2.0))
            .child(
                Button::new("tab-scroll-left")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronLeft)
                    .on_click(cx.listener(|this, _, _, _| this.scroll_by(160.0))),
            )
            .child(
                div()
                    .id("doc-tabs-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll_handle)
                    .flex()
                    .items_end()
                    .gap(px(2.0))
                    .children(tab_elements),
            )
            .child(
                Button::new("tab-scroll-right")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronRight)
                    .on_click(cx.listener(|this, _, _, _| this.scroll_by(-160.0))),
            )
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
                            menu = menu.item(PopupMenuItem::new("暂无打开的标签页").disabled(true));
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
            )
    }
}
