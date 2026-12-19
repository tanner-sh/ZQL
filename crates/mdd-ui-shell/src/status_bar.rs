use crate::{
    primitives::status_dot,
    state::AppState,
    theme::{FONT_XS, STATUS_BAR_HEIGHT, ThemeTokens},
};
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{Icon, IconName as ComponentIconName},
    div, px,
};
use mdd_core::{Environment, StatusKind};

/// Bottom 26px workspace status bar with status icon/text on the left and active connection/schema/trailing context on the right.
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
        let (tokens, status, trailing, conn, active_schema, active_ops_count) = {
            let state = self.app_state.read(cx);
            let active_schema = state
                .active_tab()
                .and_then(|t| t.execution_schema.clone())
                .or_else(|| state.explorer_schema.clone());
            (
                state.tokens(),
                state.status.clone(),
                state.trailing_status.clone(),
                state.active_connection().cloned(),
                active_schema,
                state.active_operations.count(),
            )
        };

        let (status_color, status_icon): (u32, Icon) = match status.kind {
            StatusKind::Info => (tokens.primary, Icon::new(IconName::Info)),
            StatusKind::Success => (tokens.success, Icon::new(IconName::CircleCheck)),
            StatusKind::Loading => (tokens.primary, Icon::new(ComponentIconName::LoaderCircle)),
            StatusKind::Error => (tokens.danger, Icon::new(IconName::CircleAlert)),
        };

        let mut left = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .child(
                status_icon
                    .size(px(12.0))
                    .text_color(ThemeTokens::color(status_color)),
            )
            .child(
                div()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(if status.kind == StatusKind::Error {
                        tokens.danger
                    } else {
                        tokens.text
                    }))
                    .child(status.text),
            );
        if let Some(detail) = status.detail {
            left = left.child(
                div()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(detail),
            );
        }

        let mut right = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .flex_shrink_0()
            .text_size(px(FONT_XS))
            .text_color(ThemeTokens::color(tokens.text_secondary));

        if let Some(t) = trailing {
            right = right.child(div().child(t));
        }
        if active_ops_count > 0 {
            right = right.child(
                div()
                    .text_color(ThemeTokens::color(tokens.primary))
                    .child(format!("后台任务: {active_ops_count}")),
            );
        }
        if let Some(schema) = active_schema {
            right = right.child(div().child(format!("Schema: {schema}")));
        }
        if let Some(c) = conn {
            let dot = if c.environment == Environment::Prod {
                tokens.danger
            } else {
                tokens.success
            };
            let suffix = if c.readonly { " · 只读" } else { "" };
            right = right.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(status_dot(dot))
                    .child(format!("{} ({}){suffix}", c.name, c.db_type.label())),
            );
        }

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .px(px(12.0))
            .bg(ThemeTokens::color(tokens.surface))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(left)
            .child(right)
    }
}
