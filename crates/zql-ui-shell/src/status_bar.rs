use crate::{
    state::AppState,
    theme::{FONT_XS, STATUS_BAR_HEIGHT, ThemeTokens},
};
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{Icon, IconName as ComponentIconName},
    div, px,
};
use zql_core::StatusKind;

/// Bottom `28px` workspace status bar living inside the right `.app-content` pane only
/// (`--surface-subtle` background, subtle error tint on error, concise trailing context).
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
        let (tokens, status, trailing, tab_count, active_schema, active_ops_count) = {
            let state = self.app_state.read(cx);
            let active_schema = state
                .active_tab()
                .and_then(|t| t.execution_schema.clone())
                .or_else(|| state.explorer_schema.clone());
            (
                state.tokens(),
                state.status.clone(),
                state.trailing_status.clone(),
                state.tabs.len(),
                active_schema,
                state.active_operations.count(),
            )
        };

        let is_error = status.kind == StatusKind::Error;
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
            .flex_1()
            .overflow_hidden()
            .child(
                status_icon
                    .size(px(12.0))
                    .text_color(ThemeTokens::color(status_color)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(if is_error {
                        tokens.danger
                    } else {
                        tokens.text
                    }))
                    .child(status.text),
            );
        if let Some(detail) = status.detail {
            left = left.child(
                div()
                    .truncate()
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

        if active_ops_count > 0 {
            right = right.child(
                div()
                    .text_color(ThemeTokens::color(tokens.primary))
                    .child(format!("后台任务 {active_ops_count}")),
            );
        }
        if let Some(schema) = active_schema {
            right = right.child(
                div()
                    .max_w(px(180.0))
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .child(format!("Schema: {schema}")),
            );
        }
        if tab_count > 0 {
            right = right.child(div().child(format!("{tab_count} 个标签")));
        }
        if let Some(t) = trailing {
            right = right.child(div().child(t));
        }

        let bar_bg = if is_error {
            ThemeTokens::color_alpha(tokens.danger, 0.06)
        } else {
            ThemeTokens::color(tokens.surface_subtle)
        };

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .px(px(10.0))
            .bg(bar_bg)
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
