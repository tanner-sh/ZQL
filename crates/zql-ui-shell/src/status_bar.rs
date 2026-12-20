use crate::{
    primitives::hairline_v,
    state::AppState,
    theme::{FONT_XS, STATUS_BAR_HEIGHT, ThemeTokens},
};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{Icon, IconName as ComponentIconName},
    div, px,
};
use zql_core::{Environment, ManagementSection, StatusKind};

/// Full-width `24px` precision bottom status bar (Zed × Winc style):
/// - Far-left high-contrast environment anchor (`PROD` solid danger block, `TEST` amber, `DEV` neutral) + `RO`
/// - Live execution status (clickable to open Error Center on errors)
/// - Right-aligned monospace metrics: background tasks, Schema, open tabs, MCP/CLI loopback port
pub struct WorkspaceStatusBarView {
    app_state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceStatusBarView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _subscriptions: vec![obs],
        }
    }
}

impl Render for WorkspaceStatusBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, active_conn, status, trailing, tab_count, active_schema, active_ops_count) = {
            let state = self.app_state.read(cx);
            let active_schema = state
                .active_tab()
                .and_then(|t| t.execution_schema.clone())
                .or_else(|| state.explorer_schema.clone());
            (
                state.tokens(),
                state.active_connection().cloned(),
                state.status.clone(),
                state.trailing_status.clone(),
                state.tabs.len(),
                active_schema,
                state.active_operations.count(),
            )
        };

        let is_error = status.kind == StatusKind::Error;
        let (status_color, status_icon): (u32, Icon) = match status.kind {
            StatusKind::Info => (tokens.text_secondary, Icon::new(IconName::Info)),
            StatusKind::Success => (tokens.success, Icon::new(IconName::CircleCheck)),
            StatusKind::Loading => (tokens.primary, Icon::new(ComponentIconName::LoaderCircle)),
            StatusKind::Error => (tokens.danger, Icon::new(IconName::CircleAlert)),
        };

        // Far-left environment anchor block (high-contrast solid danger red for PROD)
        let env_block = match active_conn {
            Some(ref conn) => {
                let (block_bg, block_fg, env_tag) = match conn.environment {
                    Environment::Prod => (
                        ThemeTokens::color(tokens.danger_button_bg()),
                        ThemeTokens::color(tokens.danger_foreground()),
                        "PROD",
                    ),
                    Environment::Test => (
                        ThemeTokens::color_alpha(tokens.warning, 0.22),
                        ThemeTokens::color(tokens.warning),
                        "TEST",
                    ),
                    Environment::Dev => (
                        ThemeTokens::color(tokens.surface_active),
                        ThemeTokens::color(tokens.text_secondary),
                        "DEV",
                    ),
                };
                let mut block = div()
                    .id("status-env-anchor")
                    .h_full()
                    .px(px(8.0))
                    .bg(block_bg)
                    .text_color(block_fg)
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }),
                    )
                    .child(env_tag)
                    .child(
                        div()
                            .max_w(px(140.0))
                            .truncate()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(conn.name.clone()),
                    );
                if conn.readonly {
                    block = block.child(
                        div()
                            .px(px(3.5))
                            .rounded(ThemeTokens::radius_xs())
                            .bg(ThemeTokens::color_alpha(0x000000, 0.22))
                            .child("RO"),
                    );
                }
                block
            }
            None => div()
                .id("status-env-empty")
                .h_full()
                .px(px(8.0))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .text_size(px(FONT_XS))
                .flex()
                .items_center()
                .gap(px(5.0))
                .flex_shrink_0()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.open_management(ManagementSection::Connections, cx);
                        });
                    }),
                )
                .child("未连接"),
        };

        let mut left = div()
            .id("status-bar-msg")
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .px(px(8.0))
            .child(
                status_icon
                    .size(px(11.5))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(status_color)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(if is_error {
                        tokens.danger
                    } else {
                        tokens.text_secondary
                    }))
                    .child(status.text),
            );
        if is_error {
            left = left.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.error_center_open = true;
                        cx.notify();
                    });
                }),
            );
        }
        if let Some(detail) = status.detail {
            left = left.child(
                div()
                    .truncate()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(detail),
            );
        }

        let mut right = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pr(px(10.0))
            .flex_shrink_0()
            .text_size(px(FONT_XS))
            .text_color(ThemeTokens::color(tokens.text_secondary));

        if active_ops_count > 0 {
            right = right
                .child(
                    div()
                        .text_color(ThemeTokens::color(tokens.primary))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .child(format!("后台 {active_ops_count}")),
                )
                .child(hairline_v(11.0, &tokens));
        }
        if let Some(schema) = active_schema {
            right = right
                .child(
                    div()
                        .max_w(px(160.0))
                        .min_w_0()
                        .overflow_hidden()
                        .truncate()
                        .child(format!("schema:{schema}")),
                )
                .child(hairline_v(11.0, &tokens));
        }
        if tab_count > 0 {
            right = right.child(
                div()
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(format!("{tab_count} tabs")),
            );
        }
        if let Some(t) = trailing {
            right = right.child(hairline_v(11.0, &tokens)).child(
                div()
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(t),
            );
        }

        let bar_bg = if is_error {
            ThemeTokens::color_alpha(tokens.danger, 0.08)
        } else {
            ThemeTokens::color(tokens.app_bg)
        };

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .bg(bar_bg)
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .child(env_block)
            .child(left)
            .child(right)
    }
}
