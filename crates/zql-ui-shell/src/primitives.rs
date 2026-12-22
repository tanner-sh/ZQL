use crate::theme::{
    BADGE_HEIGHT, CONTROL_MD, CONTROL_SM, FONT_LG, FONT_MD, FONT_SM, FONT_XS, FOOTER_BAR_HEIGHT, ICON_LG,
    ICON_MD, ICON_SM, KBD_HEIGHT, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens,
};
use std::{cell::Cell, rc::Rc};
use gpui_kit::{
    AnyElement, App, ClickEvent, CursorStyle, Div, ElementId, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Stateful, Styled as _, Window, WindowControlArea,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        spinner::Spinner,
    },
    div, px,
};
use zql_core::{DbType, Environment};

/// Shared badge frame: `BADGE_HEIGHT` tall, `FONT_XS` text vertically centred, 3px corners.
fn badge_frame() -> Div {
    div()
        .h(px(BADGE_HEIGHT))
        .px(px(SPACE_SM))
        .rounded(ThemeTokens::radius_xs())
        .flex()
        .items_center()
        .text_size(px(FONT_XS))
        .line_height(px(BADGE_HEIGHT))
        .whitespace_nowrap()
        .flex_shrink_0()
}

/// Compact inline mark frame (`PK`/`FK`/type/`NULL`) for dense tree and grid rows.
fn mark_frame() -> Div {
    div()
        .h(px(BADGE_HEIGHT - SPACE_2XS))
        .px(px(SPACE_XS))
        .rounded(ThemeTokens::radius_xs())
        .flex()
        .items_center()
        .text_size(px(FONT_XS))
        .line_height(px(BADGE_HEIGHT - SPACE_2XS))
        .whitespace_nowrap()
        .flex_shrink_0()
}

/// Compact precision tag with crisp 3px corner radius.
pub fn pill_badge(label: impl Into<SharedString>, fg: u32, bg: u32) -> Div {
    badge_frame()
        .bg(ThemeTokens::color(bg))
        .text_color(ThemeTokens::color(fg))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(label.into())
}

/// Environment tag (`PROD` high-contrast danger badge, `TEST` amber, `DEV` subtle neutral).
pub fn env_badge(env: Environment, tokens: &ThemeTokens) -> Div {
    match env {
        Environment::Prod => badge_frame()
            .bg(ThemeTokens::color_alpha(tokens.danger, 0.16))
            .text_color(ThemeTokens::color(tokens.danger))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .child("PROD"),
        Environment::Test => badge_frame()
            .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
            .text_color(ThemeTokens::color(tokens.warning))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .child("TEST"),
        Environment::Dev => badge_frame()
            .bg(ThemeTokens::color(tokens.surface_inset))
            .text_color(ThemeTokens::color(tokens.text_secondary))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .child("DEV"),
    }
}

/// Amber `RO` / `只读` badge for read-only connections.
pub fn readonly_badge(tokens: &ThemeTokens) -> Div {
    badge_frame()
        .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
        .text_color(ThemeTokens::color(tokens.warning))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child("只读")
}

/// Database type tag (`PostgreSQL`, `MySQL`, `SQLite`, etc.).
pub fn db_type_badge(db_type: DbType, tokens: &ThemeTokens) -> Div {
    badge_frame()
        .bg(ThemeTokens::color(tokens.surface_inset))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .child(db_type.label())
}

/// Borderless Winc keycap (`⌘K`, `⌘↵`, `Esc`): flat `kbd_bg` fill, 4px corners.
pub fn kbd_chip(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    div()
        .h(px(KBD_HEIGHT))
        .min_w(px(KBD_HEIGHT))
        .px(px(SPACE_SM))
        .rounded(ThemeTokens::radius_sm())
        .bg(ThemeTokens::color(tokens.kbd_bg))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(px(FONT_XS))
        .line_height(px(KBD_HEIGHT))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .flex_shrink_0()
        .child(label.into())
}

/// Recessed italic `NULL` micro-pill so SQL `NULL` is instantaneously distinguishable from `""`.
pub fn null_pill(edited: bool, tokens: &ThemeTokens) -> Div {
    let (bg, border, fg) = if edited {
        (
            ThemeTokens::color_alpha(tokens.warning, 0.14),
            ThemeTokens::color_alpha(tokens.warning, 0.42),
            ThemeTokens::color(tokens.warning),
        )
    } else {
        (
            ThemeTokens::color(tokens.surface_inset),
            ThemeTokens::color(tokens.border_subtle),
            ThemeTokens::color(tokens.text_muted),
        )
    };
    let _ = border;
    mark_frame().bg(bg).italic().text_color(fg).child("NULL")
}

/// Compact column key badge (`PK`, `FK`, `NN`) for table headers and explorer column trees.
pub fn key_badge(kind: &str, tokens: &ThemeTokens) -> Div {
    let (fg, bg, border) = match kind {
        "PK" => (
            ThemeTokens::color(tokens.warning),
            ThemeTokens::color_alpha(tokens.warning, 0.14),
            ThemeTokens::color_alpha(tokens.warning, 0.38),
        ),
        "FK" => (
            ThemeTokens::color(tokens.primary),
            ThemeTokens::color_alpha(tokens.primary, 0.14),
            ThemeTokens::color_alpha(tokens.primary, 0.36),
        ),
        _ => (
            ThemeTokens::color(tokens.text_muted),
            ThemeTokens::color(tokens.surface_inset),
            ThemeTokens::color(tokens.border_subtle),
        ),
    };
    let _ = border;
    mark_frame()
        .bg(bg)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(SharedString::from(kind.to_string()))
}

/// Compact subtle data-type label (`int8`, `varchar`, etc.).
pub fn type_chip(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    mark_frame()
        .bg(ThemeTokens::color(tokens.surface_inset))
        .text_color(ThemeTokens::color(tokens.text_muted))
        .child(label.into())
}

/// Case-insensitive UTF-8/CJK-safe substring highlight renderer for palettes and object tree filtering.
pub fn matched_text(
    text: &str,
    query: &str,
    base_color: u32,
    tokens: &ThemeTokens,
    font_size: f32,
    bold_base: bool,
) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .text_size(px(font_size))
        .text_color(ThemeTokens::color(base_color))
        .font_weight(if bold_base {
            gpui_kit::FontWeight::MEDIUM
        } else {
            gpui_kit::FontWeight::NORMAL
        });

    let q = query.trim();
    if q.is_empty() {
        return row.child(div().min_w_0().max_w_full().truncate().child(text.to_string()));
    }

    let text_chars: Vec<(usize, char)> = text.char_indices().collect();
    let lower_text: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
    let lower_q: Vec<char> = q.chars().flat_map(|c| c.to_lowercase()).collect();

    if lower_q.is_empty() || lower_q.len() > lower_text.len() || lower_text.len() != text_chars.len()
    {
        return row.child(div().min_w_0().max_w_full().truncate().child(text.to_string()));
    }

    let mut match_pos: Option<usize> = None;
    for start in 0..=lower_text.len() - lower_q.len() {
        if lower_text[start..start + lower_q.len()] == lower_q[..] {
            match_pos = Some(start);
            break;
        }
    }

    let Some(start_ci) = match_pos else {
        return row.child(div().min_w_0().max_w_full().truncate().child(text.to_string()));
    };
    let end_ci = start_ci + lower_q.len();
    let byte_start = text_chars[start_ci].0;
    let byte_end = if end_ci < text_chars.len() {
        text_chars[end_ci].0
    } else {
        text.len()
    };

    let prefix = &text[..byte_start];
    let hit = &text[byte_start..byte_end];
    let suffix = &text[byte_end..];

    if !prefix.is_empty() {
        row = row.child(div().flex_shrink_0().child(prefix.to_string()));
    }
    row = row.child(
        div()
            .flex_shrink_0()
            .text_color(ThemeTokens::color(tokens.text))
            .font_weight(gpui_kit::FontWeight::BOLD)
            .child(hit.to_string()),
    );
    if !suffix.is_empty() {
        row = row.child(div().min_w_0().truncate().child(suffix.to_string()));
    }
    row
}

/// Unified precision inline feedback strip for management panels and forms.
pub fn inline_feedback_banner(
    ok: bool,
    message: impl Into<SharedString>,
    tokens: &ThemeTokens,
) -> Div {
    let color = if ok { tokens.success } else { tokens.danger };
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex_shrink_0()
        .px(px(SPACE_LG))
        .py(px(SPACE_SM))
        .rounded(ThemeTokens::radius_md())
        .bg(ThemeTokens::color_alpha(color, 0.08))
        .flex()
        .items_center()
        .gap(px(SPACE_MD))
        .child(
            Icon::new(if ok {
                IconName::CircleCheck
            } else {
                IconName::CircleAlert
            })
            .size(px(ICON_SM))
            .flex_shrink_0()
            .text_color(ThemeTokens::color(color)),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .truncate()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(color))
                .child(message.into()),
        )
}

/// Unified `FOOTER_BAR_HEIGHT` (32px) data workspace footer bar shared by SQL Result Grid and Table Workspace.
pub fn workspace_footer_bar(
    left: AnyElement,
    right: AnyElement,
    tokens: &ThemeTokens,
) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(px(FOOTER_BAR_HEIGHT))
        .flex_shrink_0()
        .overflow_hidden()
        .px(px(SPACE_LG))
        .bg(ThemeTokens::color(tokens.surface))
        .border_t_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
        .child(left)
        .child(right)
}

/// Small 6px circular status indicator dot.
pub fn status_dot(hex: u32) -> Div {
    div()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(99.0))
        .bg(ThemeTokens::color(hex))
        .flex_shrink_0()
}

/// 1px hairline vertical divider for compact toolbars and status bars.
pub fn hairline_v(height_px: f32, tokens: &ThemeTokens) -> Div {
    div()
        .w(px(1.0))
        .h(px(height_px))
        .bg(ThemeTokens::color(tokens.border))
        .flex_shrink_0()
}

/// Centered minimal empty-state placeholder panel.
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
            .gap(px(SPACE_SM))
            .p(px(SPACE_2XL))
            .child(
                Icon::new(icon)
                    .size(px(ICON_LG))
                    .text_color(ThemeTokens::color(tokens.text_disabled)),
            )
            .child(
                div()
                    .text_size(px(FONT_LG))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .text_center()
                    .child(title.into()),
            );
        if let Some(sub) = subtitle {
            root = root.child(
                div()
                    .text_center()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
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
            .gap(px(SPACE_MD))
            .p(px(SPACE_2XL))
            .child(Spinner::new())
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(message.into()),
            )
    }
}

/// Inline error alert strip with left danger rail and optional Retry action button.
pub struct ErrorBanner;

impl ErrorBanner {
    pub fn render(
        id: impl Into<ElementId>,
        message: impl Into<SharedString>,
        on_retry: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        tokens: &ThemeTokens,
    ) -> Div {
        let raw_message: SharedString = message.into();
        let disconnected = raw_message.contains("ORA-17008")
            || raw_message.contains("已关闭连接")
            || raw_message.contains("Connection is closed");
        let headline = if disconnected {
            "数据库连接已断开"
        } else {
            "元数据加载失败"
        };
        let mut bar = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color_alpha(tokens.danger, 0.08))
            .border_l_2()
            .border_color(ThemeTokens::color(tokens.danger))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(ICON_SM))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(tokens.danger)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .flex_col()
                            .gap(px(SPACE_2XS))
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .text_color(ThemeTokens::color(tokens.danger))
                                    .child(headline),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(raw_message),
                            ),
                    ),
            );
        if let Some(handler) = on_retry {
            bar = bar.child(
                div().flex_shrink_0().child(
                    Button::new(id)
                        .ghost()
                        .small()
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
        let mut left = div().flex().items_center().gap(px(SPACE_MD)).child(
            div()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        );
        if let Some(sub) = subtitle {
            left = left.child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(sub),
            );
        }
        let mut row = div()
            .w_full()
            .px(px(SPACE_LG))
            .py(px(SPACE_MD))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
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

/// Hairline 1px split-pane divider with generous 5px transparent hit target (Winc style).
/// Uses `group` + `group_hover` so hovering anywhere inside the 5px hit zone lights up the 2px accent bar,
/// and stays locked on `primary` while actively dragging.
pub struct PaneResizer;

impl PaneResizer {
    pub fn vertical(
        id: impl Into<ElementId>,
        tokens: &ThemeTokens,
        on_drag_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        Self::vertical_state(id, tokens, false, on_drag_start)
    }

    pub fn vertical_state(
        id: impl Into<ElementId>,
        tokens: &ThemeTokens,
        active: bool,
        on_drag_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let line = if active {
            ThemeTokens::color(tokens.primary)
        } else {
            ThemeTokens::color(tokens.border)
        };
        let hover_line = ThemeTokens::color(tokens.primary);
        div()
            .id(id)
            .group("pane-resizer-v")
            .w(px(5.0))
            .ml(px(-2.0))
            .mr(px(-2.0))
            .h_full()
            .flex_shrink_0()
            .cursor(CursorStyle::ResizeLeftRight)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, on_drag_start)
            .child(
                div()
                    .w(px(if active { 2.0 } else { 1.0 }))
                    .h_full()
                    .bg(line)
                    .group_hover("pane-resizer-v", move |s| s.w(px(2.0)).bg(hover_line)),
            )
    }

    pub fn horizontal(
        id: impl Into<ElementId>,
        tokens: &ThemeTokens,
        on_drag_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        Self::horizontal_state(id, tokens, false, on_drag_start)
    }

    pub fn horizontal_state(
        id: impl Into<ElementId>,
        tokens: &ThemeTokens,
        active: bool,
        on_drag_start: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let line = if active {
            ThemeTokens::color(tokens.primary)
        } else {
            ThemeTokens::color(tokens.border)
        };
        let hover_line = ThemeTokens::color(tokens.primary);
        div()
            .id(id)
            .group("pane-resizer-h")
            .h(px(5.0))
            .mt(px(-2.0))
            .mb(px(-2.0))
            .w_full()
            .flex_shrink_0()
            .cursor(CursorStyle::ResizeUpDown)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, on_drag_start)
            .child(
                div()
                    .h(px(if active { 2.0 } else { 1.0 }))
                    .w_full()
                    .bg(line)
                    .group_hover("pane-resizer-h", move |s| s.h(px(2.0)).bg(hover_line)),
            )
    }
}

/// App-owned window drag region (the window uses `app_owns_titlebar_drag`).
///
/// A left press that no child control claimed (`prevent_default`) followed by motion starts a native
/// window move; a double click zooms/minimizes per the macOS titlebar preference. The `armed` cell must
/// live on the owning view so the state survives frames.
pub fn window_drag_area(id: impl Into<ElementId>, armed: Rc<Cell<bool>>) -> Stateful<Div> {
    let down = armed.clone();
    let up = armed.clone();
    let mv = armed;
    div()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, move |_, window, _| {
            down.set(!window.default_prevented());
        })
        .on_mouse_up(MouseButton::Left, move |_, _, _| up.set(false))
        .on_mouse_move(move |ev: &MouseMoveEvent, window, cx| {
            if ev.pressed_button != Some(MouseButton::Left) {
                mv.set(false);
                return;
            }
            if mv.get() {
                mv.set(false);
                cx.stop_active_drag(window);
                window.start_window_move();
            }
        })
        .on_click(|ev, window, _| {
            if ev.click_count() >= 2 {
                window.titlebar_double_click();
            }
        })
}

/// Winc segmented-control trough (`surface_inset`, 6px corners, 2px inner padding).
pub fn segmented_trough(tokens: &ThemeTokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_2XS))
        .p(px(SPACE_2XS))
        .rounded(ThemeTokens::radius_md())
        .bg(ThemeTokens::color(tokens.surface_inset))
        .flex_shrink_0()
}

/// One icon segment inside [`segmented_trough`]; the selected segment gets a raised thumb.
pub fn segmented_icon_item(
    id: impl Into<ElementId>,
    icon: IconName,
    selected: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_fg = ThemeTokens::color(tokens.text);
    let mut item = div()
        .id(id)
        .w(px(CONTROL_SM + SPACE_SM))
        .h(px(CONTROL_SM - SPACE_XS))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(ThemeTokens::color(if selected {
            tokens.text
        } else {
            tokens.text_muted
        }))
        .hover(move |s| s.text_color(hover_fg))
        .child(Icon::new(icon).size(px(ICON_SM)));
    if selected {
        item = item
            .bg(ThemeTokens::color(tokens.surface_raised))
            .shadow(tokens.thumb_shadow());
    }
    item
}

/// One text segment inside [`segmented_trough`] (2–4 mutually exclusive choices, e.g. environment,
/// driver mode). `danger` tints the selected thumb for production-like choices. Caller attaches
/// `on_click`. Height = `CONTROL_MD - 4` so a trough lines up with 32px form controls.
pub fn segmented_text_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    danger: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_fg = ThemeTokens::color(tokens.text);
    let mut item = div()
        .id(id)
        .h(px(CONTROL_MD - SPACE_XS))
        .px(px(SPACE_LG))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(FONT_MD))
        .text_color(ThemeTokens::color(if selected { tokens.text } else { tokens.text_secondary }))
        .hover(move |s| s.text_color(hover_fg))
        .child(label.into());
    if selected {
        item = item
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .bg(ThemeTokens::color(tokens.surface_raised))
            .shadow(tokens.thumb_shadow());
        if danger {
            item = item.text_color(ThemeTokens::color(tokens.danger));
        }
    }
    item
}

/// Square ghost icon button (`CONTROL_SM`, `ICON_MD`) used across the floating shell chrome.
pub fn icon_button(id: impl Into<ElementId>, icon: IconName, tokens: &ThemeTokens) -> Stateful<Div> {
    let hover_bg = ThemeTokens::color(tokens.surface_hover);
    let hover_fg = ThemeTokens::color(tokens.text);
    div()
        .id(id)
        .size(px(CONTROL_SM))
        .flex_shrink_0()
        .rounded(ThemeTokens::radius_md())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .child(Icon::new(icon).size(px(ICON_MD)))
}

/// Short database-type monogram for connection avatars (`PG`, `MY`, `SL` …).
pub fn db_type_monogram(db_type: DbType) -> &'static str {
    match db_type {
        DbType::H2 => "H2",
        DbType::MySql => "MY",
        DbType::MariaDb => "MA",
        DbType::PostgreSql => "PG",
        DbType::Oracle => "OR",
        DbType::Dameng => "DM",
        DbType::OceanBaseMySql | DbType::OceanBaseOracle => "OB",
        DbType::SqlServer => "MS",
        DbType::Sqlite => "SL",
        DbType::ClickHouse => "CH",
    }
}

/// Winc-style rounded monogram avatar for the active connection (env-tinted fill).
pub fn connection_avatar(
    db_type: Option<DbType>,
    env: Option<Environment>,
    size: f32,
    tokens: &ThemeTokens,
) -> Div {
    let (bg, fg) = match env {
        Some(Environment::Prod) => (tokens.danger, tokens.danger_foreground()),
        Some(Environment::Test) => (tokens.warning, tokens.primary_foreground()),
        Some(Environment::Dev) => (tokens.text_secondary, tokens.surface),
        None => (tokens.surface_active, tokens.text_muted),
    };
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded(ThemeTokens::radius_sm())
        .bg(ThemeTokens::color(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(FONT_XS))
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(ThemeTokens::color(fg))
        .child(db_type.map(db_type_monogram).unwrap_or("—"))
}
