use crate::theme::{FONT_MD, FONT_SM, FONT_XS, ThemeTokens};
use gpui_kit::{
    AnyElement, App, ClickEvent, CursorStyle, Div, ElementId, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, SharedString, Styled as _,
    Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        spinner::Spinner,
    },
    div, px,
};
use zql_core::{DbType, Environment};

/// Small pill badge styled with subtle tinted background and crisp text.
pub fn pill_badge(label: impl Into<SharedString>, fg: u32, bg: u32) -> Div {
    div()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(ThemeTokens::radius_sm())
        .bg(ThemeTokens::color(bg))
        .text_color(ThemeTokens::color(fg))
        .text_size(px(FONT_XS))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .line_height(px(14.0))
        .flex_shrink_0()
        .child(label.into())
}

/// Environment tag (`开发` / `测试` / `生产`, red highlight for Prod).
pub fn env_badge(env: Environment, tokens: &ThemeTokens) -> Div {
    match env {
        Environment::Prod => div()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(ThemeTokens::radius_sm())
            .bg(ThemeTokens::color_alpha(tokens.danger, 0.14))
            .border_1()
            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.45))
            .text_color(ThemeTokens::color(tokens.danger))
            .text_size(px(FONT_XS))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .line_height(px(14.0))
            .flex_shrink_0()
            .child("生产"),
        Environment::Test => div()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(ThemeTokens::radius_sm())
            .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
            .text_color(ThemeTokens::color(tokens.warning))
            .text_size(px(FONT_XS))
            .line_height(px(14.0))
            .flex_shrink_0()
            .child("测试"),
        Environment::Dev => pill_badge("开发", tokens.primary, tokens.primary_soft),
    }
}

/// Orange `只读` badge for read-only connections.
pub fn readonly_badge(tokens: &ThemeTokens) -> Div {
    div()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(ThemeTokens::radius_sm())
        .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
        .border_1()
        .border_color(ThemeTokens::color_alpha(tokens.warning, 0.35))
        .text_color(ThemeTokens::color(tokens.warning))
        .text_size(px(FONT_XS))
        .line_height(px(14.0))
        .flex_shrink_0()
        .child("只读")
}

/// Database type tag (`PostgreSQL`, `MySQL`, `SQLite`, etc.).
pub fn db_type_badge(db_type: DbType, tokens: &ThemeTokens) -> Div {
    div()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(ThemeTokens::radius_sm())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .text_size(px(FONT_XS))
        .line_height(px(14.0))
        .flex_shrink_0()
        .child(db_type.label())
}

/// Small 7px circular status indicator dot.
pub fn status_dot(hex: u32) -> Div {
    div()
        .w(px(7.0))
        .h(px(7.0))
        .rounded(px(99.0))
        .bg(ThemeTokens::color(hex))
        .flex_shrink_0()
}

/// Centered empty-state placeholder panel.
pub struct PanelEmpty;

impl PanelEmpty {
    pub fn render(
        icon: IconName,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        tokens: &ThemeTokens,
    ) -> Div {
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .p(px(24.0))
            .child(
                Icon::new(icon)
                    .size(px(28.0))
                    .text_color(ThemeTokens::color(tokens.text_secondary)),
            )
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(title.into()),
            );
        if let Some(sub) = subtitle {
            root = root.child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(sub),
            );
        }
        root
    }
}

/// Centered loading-state placeholder panel with spinner.
pub struct PanelLoading;

impl PanelLoading {
    pub fn render(message: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .p(px(24.0))
            .child(Spinner::new().small())
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(message.into()),
            )
    }
}

/// Inline error alert banner with optional Retry action button.
pub struct ErrorBanner;

impl ErrorBanner {
    pub fn render(
        id: impl Into<ElementId>,
        message: impl Into<SharedString>,
        on_retry: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        tokens: &ThemeTokens,
    ) -> Div {
        let mut bar = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color_alpha(tokens.danger, 0.10))
            .border_1()
            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.35))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(15.0))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(tokens.danger)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.danger))
                            .child(message.into()),
                    ),
            );
        if let Some(handler) = on_retry {
            bar = bar.child(
                div().flex_shrink_0().child(
                    Button::new(id)
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label("重试")
                        .on_click(handler),
                ),
            );
        }
        bar
    }
}

/// Compact section header with title, optional subtitle, and right-aligned trailing slot.
pub struct SectionHeader;

impl SectionHeader {
    pub fn render(
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
        trailing: Option<AnyElement>,
        tokens: &ThemeTokens,
    ) -> Div {
        let mut left = div().flex().items_center().gap(px(8.0)).child(
            div()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        );
        if let Some(sub) = subtitle {
            left = left.child(
                div()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(sub),
            );
        }
        let mut row = div()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .child(left);
        if let Some(el) = trailing {
            row = row.child(el);
        }
        row
    }
}

/// Draggable split-pane divider handle (vertical or horizontal) matching original `.pane-resizer`.
pub struct PaneResizer;

impl PaneResizer {
    pub fn vertical(
        id: impl Into<ElementId>,
        tokens: &ThemeTokens,
        on_drag_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let track_bg = ThemeTokens::color(tokens.border_subtle);
        let hover_bg = ThemeTokens::color_alpha(tokens.primary, 0.16);
        let grip = ThemeTokens::color(tokens.border);
        let grip_hover = ThemeTokens::color(tokens.primary);
        div()
            .id(id)
            .w(px(5.0))
            .h_full()
            .flex_shrink_0()
            .bg(track_bg)
            .cursor(CursorStyle::ResizeLeftRight)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, on_drag_start)
            .hover(move |s| s.bg(hover_bg))
            .child(
                div()
                    .w(px(2.0))
                    .h(px(28.0))
                    .rounded(px(99.0))
                    .bg(grip)
                    .hover(move |s| s.bg(grip_hover)),
            )
    }

    pub fn horizontal(
        id: impl Into<ElementId>,
        tokens: &ThemeTokens,
        on_drag_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let track_bg = ThemeTokens::color(tokens.border_subtle);
        let hover_bg = ThemeTokens::color_alpha(tokens.primary, 0.16);
        let grip = ThemeTokens::color(tokens.border);
        let grip_hover = ThemeTokens::color(tokens.primary);
        div()
            .id(id)
            .h(px(5.0))
            .w_full()
            .flex_shrink_0()
            .bg(track_bg)
            .cursor(CursorStyle::ResizeUpDown)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, on_drag_start)
            .hover(move |s| s.bg(hover_bg))
            .child(
                div()
                    .h(px(2.0))
                    .w(px(28.0))
                    .rounded(px(99.0))
                    .bg(grip)
                    .hover(move |s| s.bg(grip_hover)),
            )
    }
}
