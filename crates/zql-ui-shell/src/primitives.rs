use crate::db_icons::db_type_icon;
use crate::theme::{
    BADGE_HEIGHT, CONTROL_MD, CONTROL_SM, FONT_LG, FONT_MD, FONT_SM, FONT_XS, FOOTER_BAR_HEIGHT,
    ICON_LG, ICON_SM, KBD_HEIGHT, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeMode, ThemeTokens, active_mono_font,
};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, CursorStyle, Deferred, Div,
    ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement as _, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Window, WindowControlArea, anchored,
    assets::IconName,
    component::{
        Icon, Sizable as _, Theme,
        button::{Button, ButtonVariants as _},
        separator::Separator,
        spinner::Spinner,
    },
    deferred, div, ease_out_quint, point,
    prelude::FluentBuilder as _,
    px,
};
use std::{cell::Cell, rc::Rc, time::Duration};
use zql_core::{DbType, Environment, SchemaObjectKind};

/// 顶层延迟渲染层级：工作区子视图抽屉与弹窗（高于编辑器补全浮层 `0`，低于全局面板与安全确认）。
pub const OVERLAY_WORKSPACE_PRIORITY: usize = 4;

/// 顶层延迟渲染层级：工作台级全局弹窗与通知浮层（命令面板、对象跳转、单元格查看器、错误中心、通知中心）。
pub const OVERLAY_ROOT_PRIORITY: usize = 6;

/// 顶层延迟渲染层级：`TypedConfirmationModal` 安全确认门禁（压在所有业务抽屉/弹窗之上，同时 `< 100` 以保证内部下拉菜单与 Tooltip 正常浮出）。
pub const OVERLAY_CONFIRM_PRIORITY: usize = 9;

/// 将遮罩弹层或抽屉提升至整个窗口视口顶层渲染，避免被分栏容器、标签栏或局部 `overflow_hidden` 裁切。
pub fn window_overlay(
    window: &Window,
    priority: usize,
    content: impl IntoElement,
) -> Deferred {
    let vp = window.viewport_size();
    deferred(
        anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .w(vp.width)
                .h(vp.height)
                .relative()
                .overflow_hidden()
                .child(content),
        ),
    )
    .with_priority(priority)
}

/// 居中弹窗 / 命令面板卡片的 125ms `ease_out_quint` 轻盈入场过渡（自动遵循系统减少动态效果偏好）。
pub fn animate_modal_card<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    card: E,
) -> impl IntoElement {
    card.with_animation(
        id,
        Animation::new(Duration::from_millis(125)).with_easing(ease_out_quint()),
        |el, delta| {
            el.opacity(0.25 + 0.75 * delta)
                .mt(px((1.0 - delta) * -8.0))
        },
    )
}

/// 右侧滑出抽屉面板的 125ms `ease_out_quint` 入场过渡。
pub fn animate_drawer_panel<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    panel: E,
) -> impl IntoElement {
    panel.with_animation(
        id,
        Animation::new(Duration::from_millis(125)).with_easing(ease_out_quint()),
        |el, delta| {
            el.opacity(0.35 + 0.65 * delta)
                .mr(px((1.0 - delta) * -20.0))
        },
    )
}

/// 底部状态栏锚定浮层的 125ms `ease_out_quint` 入场过渡。
pub fn animate_popover_card<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    card: E,
) -> impl IntoElement {
    card.with_animation(
        id,
        Animation::new(Duration::from_millis(125)).with_easing(ease_out_quint()),
        |el, delta| {
            el.opacity(0.25 + 0.75 * delta)
                .mb(px((1.0 - delta) * -6.0))
        },
    )
}

/// Shared badge frame: `BADGE_HEIGHT` tall, `FONT_XS` text vertically centred, 3px corners.
fn badge_frame() -> Div {
    div()
        .h(px(BADGE_HEIGHT))
        .px(px(SPACE_SM))
        .rounded(ThemeTokens::radius_xs())
        .flex()
        .items_center()
        .gap(px(SPACE_XS))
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

/// Semantic precision badge using `ThemeTokens::badge_tint` (high-contrast accent text +
/// calibrated translucent fill + 1px subtle border). Strictly `BADGE_HEIGHT` (18px).
pub fn tinted_badge(
    label: impl Into<SharedString>,
    accent_hex: u32,
    tokens: &ThemeTokens,
) -> Div {
    let (fg, bg, border) = tokens.badge_tint(accent_hex);
    badge_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(label.into())
}

/// Neutral inset `BADGE_HEIGHT` (18px) badge for non-semantic metadata tags.
pub fn neutral_badge(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    badge_frame()
        .bg(ThemeTokens::color(tokens.surface_inset))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(label.into())
}

/// Recessed monospace `BADGE_HEIGHT` (18px) code badge for Cron expressions, SHA-256 digests,
/// and token prefixes.
pub fn mono_code_badge(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    let well_bg = ThemeTokens::color(if tokens.mode.is_dark() {
        tokens.surface_inset
    } else {
        tokens.surface_raised
    });
    badge_frame()
        .bg(well_bg)
        .border_1()
        .border_color(ThemeTokens::color(tokens.border))
        .font_family(active_mono_font())
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(label.into())
}

/// Semantic `BADGE_HEIGHT` (18px) category badge for `BackgroundCoordinator` operation kinds.
pub fn task_kind_badge(kind: &str, tokens: &ThemeTokens) -> Div {
    let up = kind.trim().to_ascii_uppercase();
    let (lbl, hex) = if up.contains("BACKUP") || up.contains("SNAPSHOT") {
        ("备份快照", tokens.success)
    } else if up.contains("RESTORE") {
        ("数据恢复", tokens.warning)
    } else if up.contains("MIGRAT") {
        ("异构迁移", tokens.warning)
    } else if up.contains("DRIVER") {
        ("驱动组件", tokens.object_routine)
    } else if up.contains("SCHEDULED") || up.contains("EXPORT") {
        ("定时导出", tokens.env_test)
    } else if up.contains("TRANSFER") || up.contains("SQL") {
        ("数据传输", tokens.primary)
    } else if up.contains("COMMAND") {
        ("命令台", tokens.object_sequence)
    } else {
        ("后台任务", tokens.env_test)
    };
    tinted_badge(lbl, hex, tokens)
}

/// Returns `true` when connection tags indicate a `STAGING` / pre-production environment
/// (UI-derived visual badge without altering `zql_core::Environment`'s 3-variant storage contract).
pub fn is_staging_tags(tags: &[String]) -> bool {
    tags.iter().any(|t| {
        matches!(
            t.trim().to_ascii_lowercase().as_str(),
            "staging" | "stage" | "pre" | "preprod" | "pre-prod" | "uat"
        )
    })
}

/// Amber `STAGING` badge derived from connection tags.
pub fn staging_badge(tokens: &ThemeTokens) -> Div {
    let (fg, bg, border) = tokens.badge_tint(tokens.warning);
    badge_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .child("STAGING")
}

/// Environment tag (`PROD` danger badge, `TEST` cyan-blue badge, `DEV` cool-slate online badge).
pub fn env_badge(env: Environment, tokens: &ThemeTokens) -> Div {
    match env {
        Environment::Prod => {
            let (fg, bg, border) = tokens.badge_tint(tokens.danger);
            badge_frame()
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_color(fg)
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(
                    div()
                        .size(px(5.0))
                        .rounded(px(99.0))
                        .bg(fg)
                        .flex_shrink_0(),
                )
                .child("PROD")
        }
        Environment::Test => {
            let (fg, bg, border) = tokens.badge_tint(tokens.env_test);
            badge_frame()
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_color(fg)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .child("TEST")
        }
        Environment::Dev => badge_frame()
            .bg(ThemeTokens::color(tokens.surface_inset))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .text_color(ThemeTokens::color(tokens.text_secondary))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .child(
                div()
                    .size(px(5.0))
                    .rounded(px(99.0))
                    .bg(ThemeTokens::color(tokens.success))
                    .flex_shrink_0(),
            )
            .child("DEV"),
    }
}

/// Tag-aware 4-tier environment badge (`PROD` > `STAGING` via tags > `TEST` > `DEV`).
pub fn connection_env_badge(env: Environment, tags: &[String], tokens: &ThemeTokens) -> Div {
    if env != Environment::Prod && is_staging_tags(tags) {
        staging_badge(tokens)
    } else {
        env_badge(env, tokens)
    }
}

/// Indigo-violet `只读` lock badge for read-only connections (zero color collision with `TEST` / `STAGING`).
pub fn readonly_badge(tokens: &ThemeTokens) -> Div {
    let (fg, bg, border) = tokens.badge_tint(tokens.readonly_accent);
    badge_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(Icon::new(IconName::Lock).size(px(10.0)).flex_shrink_0())
        .child("只读")
}

/// Compact `RO` lock badge for status bars and dense headers.
pub fn readonly_short_badge(tokens: &ThemeTokens) -> Div {
    let (fg, bg, border) = tokens.badge_tint(tokens.readonly_accent);
    badge_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .child(Icon::new(IconName::Lock).size(px(10.0)).flex_shrink_0())
        .child("RO")
}

/// Dialect-tinted database type tag (`PostgreSQL`, `MySQL`, `SQLite`, etc. across all 11 dialects)
/// paired with its product vector icon.
pub fn db_type_badge(db_type: DbType, tokens: &ThemeTokens) -> Div {
    let accent = tokens.dialect_accent(db_type);
    let (fg, bg, border) = tokens.badge_tint(accent);
    badge_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(db_type_icon(db_type, 12.0, fg))
        .child(db_type.label())
}

/// 6-color semantic database object type badge (`TABLE`, `VIEW`, `MATVIEW`, `FUNCTION`, `TRIGGER`, `SEQUENCE`).
pub fn object_type_badge(
    kind: Option<SchemaObjectKind>,
    label: impl Into<SharedString>,
    tokens: &ThemeTokens,
) -> Div {
    tinted_badge(label, tokens.object_accent(kind), tokens)
}

/// Borderless Winc keycap (`⌘K`, `⌘↵`, `Esc`): cool-slate `kbd_bg` fill, 4px corners, system UI font
/// so macOS modifier glyphs (`⌘`, `⇧`, `⌥`, `↵`) and Latin letters share identical optical baseline
/// (strictly borderless per `docs/agents/gpui.md`).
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
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_size(px(FONT_XS))
        .line_height(px(KBD_HEIGHT))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .flex_shrink_0()
        .child(label.into())
}

/// Compact inline keycap used inside buttons, headers, and guide strips (`FONT_XS`, system UI font
/// for uniform modifier-symbol baseline). When `accent_fg_hex` is `Some(fg)` (e.g. on a primary or
/// danger button), renders a calibrated translucent keycap against that foreground color.
pub fn inline_kbd_chip(
    label: impl Into<SharedString>,
    accent_fg_hex: Option<u32>,
    tokens: &ThemeTokens,
) -> Div {
    let (bg, fg) = match accent_fg_hex {
        Some(hex) => (
            ThemeTokens::color_alpha(hex, 0.18),
            ThemeTokens::color_alpha(hex, 0.92),
        ),
        None => (
            ThemeTokens::color(tokens.kbd_bg),
            ThemeTokens::color(tokens.text_secondary),
        ),
    };
    div()
        .h(px(BADGE_HEIGHT))
        .px(px(SPACE_XS + 1.0))
        .rounded(ThemeTokens::radius_sm())
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_size(px(FONT_XS))
        .line_height(px(BADGE_HEIGHT))
        .text_color(fg)
        .flex_shrink_0()
        .child(label.into())
}

/// Borderless recessed italic `NULL` micro-pill so SQL `NULL` is instantaneously distinguishable from `""`
/// (strictly borderless per `docs/agents/gpui.md`).
pub fn null_pill(edited: bool, tokens: &ThemeTokens) -> Div {
    let (bg, fg) = if edited {
        (
            ThemeTokens::color_alpha(tokens.warning, if tokens.mode.is_dark() { 0.22 } else { 0.16 }),
            ThemeTokens::color(tokens.warning),
        )
    } else {
        (
            ThemeTokens::color(tokens.surface_inset),
            ThemeTokens::color(tokens.text_muted),
        )
    };
    mark_frame()
        .bg(bg)
        .font_family(active_mono_font())
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .italic()
        .text_color(fg)
        .child("NULL")
}

/// Compact 5-color column constraint badge (`PK`, `FK`, `NN`, `UQ`, `AI`) for table headers,
/// table designers, and explorer column trees.
pub fn key_badge(kind: &str, tokens: &ThemeTokens) -> Div {
    let up = kind.trim().to_ascii_uppercase();
    let accent_opt = match up.as_str() {
        "PK" => Some(tokens.warning),
        "FK" => Some(tokens.primary),
        "NN" | "NOT NULL" => Some(tokens.danger),
        "UQ" | "UNIQUE" => Some(tokens.object_routine),
        "AI" | "AUTO" | "IDENTITY" => Some(tokens.object_matview),
        _ => None,
    };
    let (fg, bg, border) = match accent_opt {
        Some(hex) => tokens.badge_tint(hex),
        None => (
            ThemeTokens::color(tokens.text_muted),
            ThemeTokens::color(tokens.surface_inset),
            ThemeTokens::color(tokens.border_subtle),
        ),
    };
    mark_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .font_family(active_mono_font())
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(SharedString::from(kind.to_string()))
}

/// Compact semantic data-type / object-type label (`int8`, `varchar`, `timestamptz`, `jsonb`, `TABLE`, etc.).
pub fn type_chip(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    let text: SharedString = label.into();
    let accent = tokens.sql_type_accent(text.as_ref());
    let (fg, bg, border) = tokens.badge_tint(accent);
    mark_frame()
        .bg(bg)
        .border_1()
        .border_color(border)
        .font_family(active_mono_font())
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(fg)
        .child(text)
}

/// Case-insensitive UTF-8/CJK-safe substring highlight renderer for palettes, completion, and tree filtering.
/// Highlights the matched span in `tokens.primary` with a soft translucent cobalt backing.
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
            .px(px(1.5))
            .rounded(px(2.5))
            .bg(ThemeTokens::color_alpha(
                tokens.primary,
                if tokens.mode.is_dark() { 0.18 } else { 0.11 },
            ))
            .text_color(ThemeTokens::color(tokens.primary))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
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
    let (fg, bg, border) = tokens.badge_tint(color);
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex_shrink_0()
        .px(px(SPACE_LG))
        .py(px(SPACE_SM))
        .rounded(ThemeTokens::radius_md())
        .bg(bg)
        .border_1()
        .border_color(border)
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
            .text_color(fg),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .truncate()
                .text_size(px(FONT_SM))
                .text_color(fg)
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
        .bg(ThemeTokens::color(tokens.surface_subtle))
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

/// Dual-ring precision status beacon (outer soft halo + crisp solid core) for active services
/// (MCP loopback server, live connection pools, running operations).
pub fn status_beacon(hex: u32, outer_size_px: f32, tokens: &ThemeTokens) -> Div {
    let outer = outer_size_px.max(8.0);
    let inner = (outer * 0.5).clamp(4.0, outer - 2.0);
    let halo_alpha = if tokens.mode.is_dark() { 0.24 } else { 0.18 };
    div()
        .size(px(outer))
        .rounded(px(99.0))
        .bg(ThemeTokens::color_alpha(hex, halo_alpha))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(
            div()
                .size(px(inner))
                .rounded(px(99.0))
                .bg(ThemeTokens::color(hex)),
        )
}

/// 1px hairline vertical divider built on `gpui-kit` [`Separator`] for toolbars and status bars.
pub fn hairline_v(height_px: f32, tokens: &ThemeTokens) -> Separator {
    Separator::vertical()
        .relative()
        .w(px(1.0))
        .h(px(height_px))
        .color(ThemeTokens::color(tokens.border))
        .flex_shrink_0()
}

/// 1px hairline horizontal divider built on `gpui-kit` [`Separator`] (`tokens.border`).
pub fn hairline_h(tokens: &ThemeTokens) -> Separator {
    Separator::horizontal()
        .relative()
        .w_full()
        .h(px(1.0))
        .color(ThemeTokens::color(tokens.border))
        .flex_shrink_0()
}

/// Subtle 1px hairline horizontal divider built on `gpui-kit` [`Separator`] (`tokens.border_subtle`).
pub fn hairline_h_subtle(tokens: &ThemeTokens) -> Separator {
    Separator::horizontal()
        .relative()
        .w_full()
        .h(px(1.0))
        .color(ThemeTokens::color(tokens.border_subtle))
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
                div()
                    .size(px(36.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(icon)
                            .size(px(ICON_LG))
                            .text_color(ThemeTokens::color(tokens.text_muted)),
                    ),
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

/// Inline error alert strip with left danger rail, customizable title, and optional Retry action button.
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
        Self::render_with_title(id, headline, raw_message, on_retry, tokens)
    }

    pub fn render_with_title(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        on_retry: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
        tokens: &ThemeTokens,
    ) -> Div {
        let raw_message: SharedString = message.into();
        let disconnected = raw_message.contains("ORA-17008")
            || raw_message.contains("已关闭连接")
            || raw_message.contains("Connection is closed");
        let headline: SharedString = if disconnected {
            "数据库连接已断开".into()
        } else {
            title.into()
        };
        let mut bar = div()
            .relative()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .pl(px(SPACE_LG + 2.0))
            .pr(px(SPACE_LG))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color_alpha(
                tokens.danger,
                if tokens.mode.is_dark() { 0.12 } else { 0.08 },
            ))
            .border_1()
            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.24))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(ThemeTokens::color(tokens.danger)),
            )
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
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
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

/// Hairline 1px split-pane divider with generous 5px transparent hit target and centered pill grip.
/// Uses `group` + `group_hover` so hovering anywhere inside the 5px hit zone lights up the 2px accent bar
/// and grip, staying locked on `primary` while actively dragging.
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
            ThemeTokens::color(tokens.border_subtle)
        };
        let hover_line = ThemeTokens::color(tokens.primary);
        div()
            .id(id)
            .group("pane-resizer-v")
            .relative()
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
            ThemeTokens::color(tokens.border_subtle)
        };
        let hover_line = ThemeTokens::color(tokens.primary);
        div()
            .id(id)
            .group("pane-resizer-h")
            .relative()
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

/// Height tier for [`SegmentedControl`] and [`segmented_item`], aligned with ZQL's two control
/// heights (`CONTROL_SM = 24px` for toolbars/inline bars and `CONTROL_MD = 32px` for forms).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SegmentedSize {
    /// Toolbar / inline height: `20px` thumb inside `2px` trough padding = `CONTROL_SM` (24px), `FONT_SM` (13px).
    Sm,
    /// Form height: `28px` thumb inside `2px` trough padding = `CONTROL_MD` (32px), `FONT_MD` (14px).
    #[default]
    Md,
}

/// Visual tone for a selected segment thumb inside [`SegmentedControl`] / [`segmented_item`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SegmentedTone {
    /// Neutral elevated thumb (`surface_raised`, `text`, subtle `border`).
    #[default]
    Normal,
    /// Brand accent thumb (`primary` foreground + subtle primary border).
    Accent,
    /// Production / destructive choice (`danger` foreground + subtle danger border).
    Danger,
    /// Custom semantic tone with a leading status dot + tinted foreground & border
    /// (e.g. `DEV` / `TEST` / `PROD` environments or risk levels).
    SemanticDot(u32),
    /// Custom semantic tint without status dot (e.g. SQL `AND`/`OR`, `ASC`/`DESC`, `IN`/`OUT`).
    Tinted(u32),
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

/// Canonical segmented item inside [`segmented_trough`] unifying all height tiers (`Sm` / `Md`)
/// and semantic tones (`Normal` / `Accent` / `Danger` / `SemanticDot` / `Tinted`).
/// Callers should attach `.on_click(...)` (not `.on_mouse_down`) for consistent click-on-release feel,
/// or use [`SegmentedControl`] for built-in keyboard `track_focus` + Enter/Space activation.
pub fn segmented_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    size: SegmentedSize,
    tone: SegmentedTone,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let (item_h, pad_x, font_sz) = match size {
        SegmentedSize::Sm => (CONTROL_SM - SPACE_2XS * 2.0, SPACE_MD, FONT_SM),
        SegmentedSize::Md => (CONTROL_MD - SPACE_2XS * 2.0, SPACE_LG, FONT_MD),
    };
    let hover_fg = ThemeTokens::color(tokens.text);
    let active_bg = ThemeTokens::color(tokens.surface_active);

    let mut item = div()
        .id(id)
        .h(px(item_h))
        .px(px(pad_x))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(SPACE_XS))
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(font_sz))
        .text_color(ThemeTokens::color(if selected {
            tokens.text
        } else {
            tokens.text_secondary
        }));

    if selected {
        match tone {
            SegmentedTone::Normal => {
                item = item
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.thumb_shadow());
            }
            SegmentedTone::Accent => {
                let (fg, bg, border) = tokens.badge_tint(tokens.primary);
                item = item
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .bg(if tokens.mode.is_dark() {
                        bg
                    } else {
                        ThemeTokens::color(tokens.surface_raised)
                    })
                    .border_1()
                    .border_color(border)
                    .text_color(fg)
                    .shadow(tokens.thumb_shadow());
            }
            SegmentedTone::Danger => {
                let (fg, bg, border) = tokens.badge_tint(tokens.danger);
                item = item
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .bg(if tokens.mode.is_dark() {
                        bg
                    } else {
                        ThemeTokens::color(tokens.surface_raised)
                    })
                    .border_1()
                    .border_color(border)
                    .text_color(fg)
                    .shadow(tokens.thumb_shadow());
            }
            SegmentedTone::SemanticDot(hex) => {
                let (fg, bg, border) = tokens.badge_tint(hex);
                item = item
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .bg(if tokens.mode.is_dark() {
                        bg
                    } else {
                        ThemeTokens::color(tokens.surface_raised)
                    })
                    .border_1()
                    .border_color(border)
                    .text_color(fg)
                    .shadow(tokens.thumb_shadow())
                    .child(
                        div()
                            .size(px(5.5))
                            .rounded(px(99.0))
                            .bg(fg)
                            .flex_shrink_0(),
                    );
            }
            SegmentedTone::Tinted(hex) => {
                let (fg, bg, border) = tokens.badge_tint(hex);
                item = item
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .bg(if tokens.mode.is_dark() {
                        bg
                    } else {
                        ThemeTokens::color(tokens.surface_raised)
                    })
                    .border_1()
                    .border_color(border)
                    .text_color(fg)
                    .shadow(tokens.thumb_shadow());
            }
        }
    } else {
        item = item
            .hover(move |s| s.text_color(hover_fg))
            .active(move |s| s.bg(active_bg).text_color(hover_fg));
    }

    item.child(label.into())
}

/// Callback invoked when a [`SegmentedOption`] is activated by click or keyboard Enter/Space.
pub type SegmentedClickCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// One option inside [`SegmentedControl`].
pub struct SegmentedOption {
    pub id: ElementId,
    pub label: SharedString,
    pub icon: Option<IconName>,
    pub selected: bool,
    pub tone: SegmentedTone,
    pub disabled: bool,
    pub on_select: Option<SegmentedClickCallback>,
}

impl SegmentedOption {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            selected: false,
            tone: SegmentedTone::Normal,
            disabled: false,
            on_select: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn tone(mut self, tone: SegmentedTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

/// Unified Winc segmented control with two heights (`CONTROL_SM` 24px / `CONTROL_MD` 32px),
/// semantic tones (`Normal` / `Accent` / `Danger` / `SemanticDot` / `Tinted`), consistent
/// click-on-release interaction, and automatic keyed keyboard focus (`track_focus` + Enter/Space).
#[derive(IntoElement)]
pub struct SegmentedControl {
    id: ElementId,
    size: SegmentedSize,
    full_width: bool,
    items: Vec<SegmentedOption>,
}

impl SegmentedControl {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: SegmentedSize::Md,
            full_width: false,
            items: Vec::new(),
        }
    }

    /// Toolbar / inline height (`CONTROL_SM = 24px`).
    pub fn sm(mut self) -> Self {
        self.size = SegmentedSize::Sm;
        self
    }

    /// Form height (`CONTROL_MD = 32px`).
    pub fn md(mut self) -> Self {
        self.size = SegmentedSize::Md;
        self
    }

    pub fn size(mut self, size: SegmentedSize) -> Self {
        self.size = size;
        self
    }

    /// Stretch trough across full parent width and divide segments equally (`flex_1`).
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    pub fn item(mut self, option: SegmentedOption) -> Self {
        self.items.push(option);
        self
    }

    pub fn items(mut self, options: impl IntoIterator<Item = SegmentedOption>) -> Self {
        self.items.extend(options);
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mode = if Theme::global(cx).mode.is_dark() {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        let tokens = ThemeTokens::for_mode(mode);
        let size = self.size;
        let full_width = self.full_width;
        let base_id = self.id;

        let mut trough = segmented_trough(&tokens).when(full_width, |d| d.w_full());
        for (ix, opt) in self.items.into_iter().enumerate() {
            let focus_key: ElementId = (
                base_id.clone(),
                SharedString::from(format!("seg-focus-{ix}")),
            )
                .into();
            let fh = window
                .use_keyed_state(focus_key, cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone();
            let is_focused = fh.is_focused(window);
            let disabled = opt.disabled;
            let on_click_cb = opt.on_select.clone();
            let on_key_cb = opt.on_select;

            let (item_h, pad_x, font_sz) = match size {
                SegmentedSize::Sm => (CONTROL_SM - SPACE_2XS * 2.0, SPACE_MD, FONT_SM),
                SegmentedSize::Md => (CONTROL_MD - SPACE_2XS * 2.0, SPACE_LG, FONT_MD),
            };
            let hover_fg = ThemeTokens::color(tokens.text);
            let active_bg = ThemeTokens::color(tokens.surface_active);

            let mut seg = div()
                .id(opt.id)
                .h(px(item_h))
                .px(px(pad_x))
                .rounded(ThemeTokens::radius_sm())
                .flex()
                .items_center()
                .justify_center()
                .gap(px(SPACE_XS))
                .when(full_width, |d| d.flex_1().min_w_0())
                .when(!full_width, |d| d.flex_shrink_0())
                .whitespace_nowrap()
                .text_size(px(font_sz))
                .text_color(ThemeTokens::color(if opt.selected {
                    tokens.text
                } else {
                    tokens.text_secondary
                }));

            if opt.selected {
                match opt.tone {
                    SegmentedTone::Normal => {
                        seg = seg
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .bg(ThemeTokens::color(tokens.surface_raised))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .shadow(tokens.thumb_shadow());
                    }
                    SegmentedTone::Accent => {
                        let (fg, bg, border) = tokens.badge_tint(tokens.primary);
                        seg = seg
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .bg(if tokens.mode.is_dark() {
                                bg
                            } else {
                                ThemeTokens::color(tokens.surface_raised)
                            })
                            .border_1()
                            .border_color(border)
                            .text_color(fg)
                            .shadow(tokens.thumb_shadow());
                    }
                    SegmentedTone::Danger => {
                        let (fg, bg, border) = tokens.badge_tint(tokens.danger);
                        seg = seg
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .bg(if tokens.mode.is_dark() {
                                bg
                            } else {
                                ThemeTokens::color(tokens.surface_raised)
                            })
                            .border_1()
                            .border_color(border)
                            .text_color(fg)
                            .shadow(tokens.thumb_shadow());
                    }
                    SegmentedTone::SemanticDot(hex) => {
                        let (fg, bg, border) = tokens.badge_tint(hex);
                        seg = seg
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .bg(if tokens.mode.is_dark() {
                                bg
                            } else {
                                ThemeTokens::color(tokens.surface_raised)
                            })
                            .border_1()
                            .border_color(border)
                            .text_color(fg)
                            .shadow(tokens.thumb_shadow())
                            .child(
                                div()
                                    .size(px(5.5))
                                    .rounded(px(99.0))
                                    .bg(fg)
                                    .flex_shrink_0(),
                            );
                    }
                    SegmentedTone::Tinted(hex) => {
                        let (fg, bg, border) = tokens.badge_tint(hex);
                        seg = seg
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .bg(if tokens.mode.is_dark() {
                                bg
                            } else {
                                ThemeTokens::color(tokens.surface_raised)
                            })
                            .border_1()
                            .border_color(border)
                            .text_color(fg)
                            .shadow(tokens.thumb_shadow());
                    }
                }
            } else if !disabled {
                seg = seg
                    .hover(move |s| s.text_color(hover_fg))
                    .active(move |s| s.bg(active_bg).text_color(hover_fg));
            }

            if is_focused && !disabled {
                seg = seg
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.primary));
            }

            if let Some(ic) = opt.icon {
                seg = seg.child(Icon::new(ic).size(px(ICON_SM)).flex_shrink_0());
            }
            seg = seg.child(opt.label);

            if disabled {
                seg = seg.opacity(0.5).cursor_default();
            } else {
                seg = seg.cursor_pointer().track_focus(&fh);
                if let Some(cb) = on_click_cb {
                    seg = seg.on_click(move |_, window, cx| cb(window, cx));
                }
                if let Some(cb) = on_key_cb {
                    seg = seg.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                        if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            cb(window, cx);
                        }
                    });
                }
            }

            trough = trough.child(seg);
        }

        trough
    }
}

/// One icon segment inside [`segmented_trough`]; the selected segment gets a raised thumb and
/// cobalt primary icon accent.
pub fn segmented_icon_item(
    id: impl Into<ElementId>,
    icon: IconName,
    selected: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_fg = ThemeTokens::color(if selected {
        tokens.primary
    } else {
        tokens.text
    });
    let active_bg = ThemeTokens::color(tokens.surface_active);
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
            tokens.primary
        } else {
            tokens.text_muted
        }))
        .hover(move |s| s.text_color(hover_fg))
        .child(Icon::new(icon).size(px(ICON_SM)));
    if selected {
        item = item
            .bg(ThemeTokens::color(tokens.surface_raised))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .shadow(tokens.thumb_shadow());
    } else {
        item = item.active(move |s| s.bg(active_bg).text_color(hover_fg));
    }
    item
}

/// One text segment inside [`segmented_trough`] (`CONTROL_MD`, 32px form height).
/// Delegates to [`segmented_item`] for visual parity with [`SegmentedControl`].
pub fn segmented_text_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    danger: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    segmented_item(
        id,
        label,
        selected,
        SegmentedSize::Md,
        if danger {
            SegmentedTone::Danger
        } else {
            SegmentedTone::Normal
        },
        tokens,
    )
}

/// Canonical compact square ghost icon button (`CONTROL_SM = 24px`, unified `ICON_SM = 14px`
/// glyph via `gpui-kit` `Button::ghost().small().compact()`).
///
/// Resting foreground uses `theme.colors.secondary_foreground` (`tokens.text_secondary`), hovering
/// transitions to `theme.colors.accent_foreground` (`tokens.text`), and keyboard focus/disabled/
/// Tooltip/dropdown states are handled uniformly by `gpui-kit`.
pub fn zql_icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .compact()
        .w(px(CONTROL_SM))
        .h(px(CONTROL_SM))
        .icon(icon.into())
}

/// Canonical toolbar ghost button (`CONTROL_SM = 24px`, unified `ICON_SM = 14px` glyph).
/// When `label` is `None`, delegates to [`zql_icon_button`].
pub fn zql_tool_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: Option<SharedString>,
) -> Button {
    match label {
        Some(lbl) => Button::new(id).ghost().small().icon(icon.into()).label(lbl),
        None => zql_icon_button(id, icon),
    }
}

/// Transition alias delegating to [`zql_icon_button`] (`Button::ghost().small().compact()`).
/// Prefer calling [`zql_icon_button`] directly in new code.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    _tokens: &ThemeTokens,
) -> Button {
    zql_icon_button(id, icon)
}

/// Short database-type code used for keyword search matching (`PG`, `MY`, `SL`, `OB·M`, `OB·O` …).
pub fn db_type_monogram(db_type: DbType) -> &'static str {
    ThemeTokens::dialect_monogram(db_type)
}

/// Dialect-branded product vector icon avatar with optional corner status dot (`PROD` solid danger alert,
/// `DEV`/`TEST` dialect-tinted fill + environment/online corner dot).
pub fn connection_avatar(
    db_type: Option<DbType>,
    env: Option<Environment>,
    size: f32,
    tokens: &ThemeTokens,
) -> Div {
    let status_dot_color = match env {
        Some(Environment::Prod) => Some(tokens.danger),
        Some(Environment::Test) => Some(tokens.env_test),
        Some(Environment::Dev) => Some(tokens.success),
        None => None,
    };
    connection_avatar_with_dot(db_type, env, status_dot_color, size, tokens)
}

/// Dialect-branded product icon avatar with explicit corner status indicator dot color
/// (e.g. live pool online `Some(tokens.success)` vs offline `None`).
pub fn connection_avatar_with_dot(
    db_type: Option<DbType>,
    env: Option<Environment>,
    dot_hex: Option<u32>,
    size: f32,
    tokens: &ThemeTokens,
) -> Div {
    let (bg, fg, border) = match (env, db_type) {
        (Some(Environment::Prod), _) => (
            ThemeTokens::color(tokens.danger_button_bg()),
            ThemeTokens::color(tokens.danger_foreground()),
            ThemeTokens::color_alpha(tokens.danger, 0.55),
        ),
        (_, Some(dt)) => {
            let (fg, bg, mut bdr) = tokens.badge_tint(tokens.dialect_accent(dt));
            if env == Some(Environment::Test) {
                bdr = ThemeTokens::color_alpha(tokens.env_test, 0.42);
            }
            (bg, fg, bdr)
        }
        (None, None) => (
            ThemeTokens::color(tokens.surface_inset),
            ThemeTokens::color(tokens.text_muted),
            ThemeTokens::color(tokens.border),
        ),
        (Some(_), None) => (
            ThemeTokens::color(tokens.surface_active),
            ThemeTokens::color(tokens.text_secondary),
            ThemeTokens::color(tokens.border),
        ),
    };

    let icon_size = (size * 0.70).clamp(11.0, 22.0);
    let inner: AnyElement = match db_type {
        Some(dt) => db_type_icon(dt, icon_size, fg).into_any_element(),
        None => Icon::new(IconName::Database)
            .size(px(icon_size))
            .text_color(fg)
            .into_any_element(),
    };

    let mut box_el = div()
        .relative()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(ThemeTokens::radius_sm())
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .child(inner);

    if size >= 18.0
        && let Some(d_hex) = dot_hex
    {
        box_el = box_el.child(
            div()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .size(px(6.5))
                .rounded(px(99.0))
                .bg(ThemeTokens::color(tokens.panel))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(4.5))
                        .rounded(px(99.0))
                        .bg(ThemeTokens::color(d_hex)),
                ),
        );
    }
    box_el
}
