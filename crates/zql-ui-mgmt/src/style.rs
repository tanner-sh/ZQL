//! Shared Winc minimalist layout & surface primitives for `zql-ui-mgmt` panels.

use crate::i18n::settings::SettingsMsg;
use gpui_kit::{
    AnyElement, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::Icon,
    div, px,
};
use zql_core::i18n::{Locale, current_locale};
use zql_ui_shell::{
    CONTROL_MD, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_SM, PAGE_HEADER_HEIGHT, ROW_LIST, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, active_mono_font,
};

/// Maximum readable width for form/detail management panels (Winc §4.10).
pub const MGMT_CONTENT_MAX_W: f32 = 880.0;

/// Centered column container for form/detail management content (`max-w: 880px`).
pub fn centered_content() -> Div {
    div()
        .w_full()
        .max_w(px(MGMT_CONTENT_MAX_W))
        .mx_auto()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_LG))
        .pb(px(SPACE_2XL))
}

/// Full-width column container for table/list/master-detail management content.
pub fn full_width_content() -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_LG))
        .pb(px(SPACE_2XL))
}

/// Winc section header with bottom hairline divider (replaces heavy boxed cards).
pub fn group_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    trailing: Option<AnyElement>,
    tokens: &ThemeTokens,
) -> Div {
    let mut left = div()
        .flex()
        .flex_col()
        .gap(px(SPACE_2XS))
        .min_w_0()
        .flex_1()
        .child(
            div()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text))
                .truncate()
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
        .min_w_0()
        .flex_shrink_0()
        .pb(px(SPACE_SM))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
        .child(left);
    if let Some(el) = trailing {
        row = row.child(div().flex_shrink_0().child(el));
    }
    row
}

/// Necessary card frame: `radius_lg` (8px), `border` 1px hairline, `surface_subtle` fill.
pub fn subtle_card(tokens: &ThemeTokens) -> Div {
    settings_card(tokens)
}

/// Unified sub-category grouped container: items belonging to the same settings group share a
/// soft `surface_subtle` background, `radius_lg` (8px) corners, and a 1px `border` hairline.
pub fn settings_card(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(SPACE_XL))
        .py(px(SPACE_LG))
        .rounded(ThemeTokens::radius_lg())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .flex_col()
        .gap(px(SPACE_LG))
}

/// Control well fill matching `Input`/`Select` inside `settings_card` / `form_section`
/// (`surface_raised` pure white in Light mode, `surface_inset` recessed dark slate well in Dark mode).
pub fn control_well_bg(tokens: &ThemeTokens) -> gpui_kit::Hsla {
    ThemeTokens::color(if tokens.mode.is_dark() {
        tokens.surface_inset
    } else {
        tokens.surface_raised
    })
}

/// Grouped list/data section block sharing the sub-category `surface_subtle` surface.
pub fn section_card(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(SPACE_XL))
        .py(px(SPACE_LG))
        .rounded(ThemeTokens::radius_lg())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .flex_col()
        .gap(px(SPACE_MD))
}

/// Hairline-separated list row container (`min_h = ROW_LIST`, crisp hover inside grouped cards, 6px rounded).
pub fn list_row(
    id: impl Into<ElementId>,
    selected: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_bg = if selected {
        ThemeTokens::color(tokens.surface_active)
    } else if tokens.mode.is_dark() {
        ThemeTokens::color(tokens.surface_hover)
    } else {
        ThemeTokens::color(tokens.surface_raised)
    };
    let active_bg = ThemeTokens::color(tokens.surface_active);
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .min_h(px(ROW_LIST))
        .px(px(SPACE_MD))
        .py(px(SPACE_MD))
        .rounded(ThemeTokens::radius_md())
        .bg(if selected {
            ThemeTokens::color(tokens.surface_active)
        } else {
            ThemeTokens::transparent()
        })
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_LG))
}

/// Non-interactive list item row with hairline bottom separator (`min_h = ROW_LIST`).
pub fn flat_row(tokens: &ThemeTokens) -> Div {
    let hover_bg = if tokens.mode.is_dark() {
        ThemeTokens::color(tokens.surface_hover)
    } else {
        ThemeTokens::color(tokens.surface_raised)
    };
    div()
        .w_full()
        .min_w_0()
        .min_h(px(ROW_LIST))
        .px(px(SPACE_MD))
        .py(px(SPACE_MD))
        .rounded(ThemeTokens::radius_md())
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_LG))
}

/// Label-over-control form field group (`FONT_SM` `text_secondary` label).
pub fn field_label(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    div()
        .text_size(px(FONT_SM))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .child(label.into())
}

/// Calibrated semantic status pill with `1px` hairline tint border (`radius_xs`, `FONT_XS`, WCAG AA).
pub fn soft_pill(label: impl Into<SharedString>, fg: u32, tokens: &ThemeTokens) -> Div {
    let (text_c, bg_c, border_c) = tokens.badge_tint(fg);
    div()
        .px(px(SPACE_SM))
        .py(px(SPACE_2XS))
        .rounded(ThemeTokens::radius_xs())
        .bg(bg_c)
        .border_1()
        .border_color(border_c)
        .text_color(text_c)
        .text_size(px(FONT_XS))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .line_height(px(14.0))
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(px(SPACE_XS))
        .flex_shrink_0()
        .child(label.into())
}

/// Neutral inset pill for non-semantic metadata tags (`radius_xs`, `FONT_XS`, 1px hairline border).
pub fn neutral_pill(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    div()
        .px(px(SPACE_SM))
        .py(px(SPACE_2XS))
        .rounded(ThemeTokens::radius_xs())
        .bg(ThemeTokens::color(tokens.surface_inset))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .text_size(px(FONT_XS))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .line_height(px(14.0))
        .whitespace_nowrap()
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(label.into())
}

/// Recessed monospace code micro-pill for Cron expressions, SHA-256 digests, and token prefixes.
pub fn mono_code_pill(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    div()
        .px(px(SPACE_SM))
        .py(px(SPACE_2XS))
        .rounded(ThemeTokens::radius_xs())
        .bg(control_well_bg(tokens))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border))
        .font_family(active_mono_font())
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .text_size(px(FONT_XS))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .line_height(px(14.0))
        .whitespace_nowrap()
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(label.into())
}

/// Semantic segmented-control item with optional accent tone (`Some(accent_hex)`) when selected,
/// used for environment (`DEV` / `TEST` / `PROD`) and risk-graded choices (`FONT_MD = 14px`).
pub fn segmented_tone_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    accent: Option<u32>,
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
        .gap(px(SPACE_XS))
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(FONT_MD))
        .text_color(ThemeTokens::color(if selected {
            tokens.text
        } else {
            tokens.text_secondary
        }))
        .hover(move |s| s.text_color(hover_fg));

    if selected {
        if let Some(hex) = accent {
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
        } else {
            item = item
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .bg(ThemeTokens::color(tokens.surface_raised))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border))
                .shadow(tokens.thumb_shadow());
        }
    } else {
        let active_bg = ThemeTokens::color(tokens.surface_active);
        item = item.active(move |s| s.bg(active_bg).text_color(hover_fg));
    }
    item.child(label.into())
}

/// Single-layer linear progress bar on a recessed `surface_inset` track (`pct` in `0.0..=100.0`).
pub fn progress_meter(pct: f32, accent_hex: u32, height_px: f32, tokens: &ThemeTokens) -> Div {
    let clamped = pct.clamp(0.0, 100.0);
    div()
        .w_full()
        .h(px(height_px))
        .rounded(px(height_px / 2.0))
        .bg(ThemeTokens::color(tokens.surface_inset))
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            div()
                .h_full()
                .w(gpui_kit::relative(clamped / 100.0))
                .bg(ThemeTokens::color(accent_hex)),
        )
}

/// Multi-segment capacity / completion meter (each tuple is `(fraction_0_to_1, color_hex)`).
pub fn segmented_meter(
    segments: &[(f32, u32)],
    height_px: f32,
    tokens: &ThemeTokens,
) -> Div {
    let mut used = 0.0_f32;
    let mut bar = div()
        .w_full()
        .h(px(height_px))
        .rounded(px(height_px / 2.0))
        .bg(ThemeTokens::color(tokens.surface_inset))
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_center();

    for &(frac, hex) in segments {
        if frac <= 0.0 || used >= 1.0 {
            continue;
        }
        let take = frac.min(1.0 - used);
        used += take;
        bar = bar.child(
            div()
                .h_full()
                .w(gpui_kit::relative(take))
                .bg(ThemeTokens::color(hex)),
        );
    }
    bar
}

/// Format raw byte counts concisely (`B` / `KB` / `MB` / `GB`) for backups, exports, and `.zqlpkg`.
pub fn format_byte_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Semantic category badge for `BackgroundCoordinator` operation kinds (explicit locale).
pub fn task_kind_badge_for(kind: &str, locale: Locale, tokens: &ThemeTokens) -> Div {
    let up = kind.trim().to_ascii_uppercase();
    let (msg, hex) = if up.contains("BACKUP") || up.contains("SNAPSHOT") {
        (SettingsMsg::TaskKindBackupSnapshot, tokens.success)
    } else if up.contains("RESTORE") || up.contains("MIGRAT") {
        (SettingsMsg::TaskKindRestoreMigrate, tokens.warning)
    } else if up.contains("DRIVER") {
        (SettingsMsg::TaskKindDriver, tokens.object_routine)
    } else if up.contains("TRANSFER") || up.contains("SQL") || up.contains("EXPORT") {
        (SettingsMsg::TaskKindDataTransfer, tokens.primary)
    } else {
        (SettingsMsg::TaskKindBackground, tokens.env_test)
    };
    soft_pill(msg.get(locale), hex, tokens)
}

/// Semantic category badge for `BackgroundCoordinator` operation kinds (uses current locale).
pub fn task_kind_badge(kind: &str, tokens: &ThemeTokens) -> Div {
    task_kind_badge_for(kind, current_locale(), tokens)
}

/// Soft-tinted semantic callout box (for warnings, security notices, one-time key reveals).
pub fn callout_box(color: u32) -> Div {
    div()
        .w_full()
        .min_w_0()
        .p(px(SPACE_LG))
        .rounded(ThemeTokens::radius_lg())
        .bg(ThemeTokens::color_alpha(color, 0.08))
        .border_1()
        .border_color(ThemeTokens::color_alpha(color, 0.30))
        .flex()
        .flex_col()
        .gap(px(SPACE_SM))
}

/// Inline alert row with icon + message inside a soft-tinted rounded box.
pub fn callout_row(icon: IconName, color: u32, message: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(SPACE_LG))
        .py(px(SPACE_MD))
        .rounded(ThemeTokens::radius_lg())
        .bg(ThemeTokens::color_alpha(color, 0.10))
        .border_1()
        .border_color(ThemeTokens::color_alpha(color, 0.32))
        .flex()
        .items_center()
        .gap(px(SPACE_MD))
        .child(
            Icon::new(icon)
                .size(px(ICON_SM))
                .flex_shrink_0()
                .text_color(ThemeTokens::color(color)),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(color))
                .child(message.into()),
        )
}

/// Compact inline label + control wrapper for horizontal filter/parameter bars.
pub fn inline_field(label: impl Into<SharedString>, control: AnyElement, tokens: &ThemeTokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_XS))
        .flex_shrink_0()
        .child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(label.into()),
        )
        .child(control)
}

/// Panel-level action toolbar (first row of a management panel): left = filters / context text,
/// right = actions. Fixed `CONTROL_MD` row, never shrinks. Replaces ad-hoc hint rows.
pub fn panel_toolbar() -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .min_h(px(CONTROL_MD))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
}

/// Semantic form sub-category card: items of the same sub-category share one rounded
/// `surface_subtle` grouped surface with a `FONT_LG` semibold header (+ optional `FONT_SM`
/// description) and a subtle hairline rule above the grouped controls.
pub fn form_section(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    tokens: &ThemeTokens,
) -> Div {
    let mut head = div()
        .w_full()
        .min_w_0()
        .pb(px(SPACE_SM))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .flex_col()
        .gap(px(SPACE_2XS))
        .child(
            div()
                .text_size(px(FONT_LG))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        );
    if let Some(desc) = description {
        head = head.child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(desc),
        );
    }
    settings_card(tokens).child(head)
}

/// Two-column form grid row; every child should be a `form_cell()` (or a fixed-width cell).
pub fn form_row() -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(SPACE_LG))
}

/// Flexible cell inside [`form_row`].
pub fn form_cell() -> Div {
    div().flex_1().min_w_0().flex().flex_col().gap(px(SPACE_XS))
}

/// Label-over-control field (`FONT_SM` secondary label, optional `FONT_SM` muted hint below).
pub fn labeled_field(
    label: impl Into<SharedString>,
    control: AnyElement,
    hint: Option<SharedString>,
    tokens: &ThemeTokens,
) -> Div {
    let mut cell = form_cell().child(field_label(label, tokens)).child(control);
    if let Some(h) = hint {
        cell = cell.child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(h),
        );
    }
    cell
}

/// Label-over-control field with a trailing lightweight action/switch on the label row.
pub fn labeled_field_with_action(
    label: impl Into<SharedString>,
    trailing: AnyElement,
    control: AnyElement,
    hint: Option<(SharedString, u32)>,
    tokens: &ThemeTokens,
) -> Div {
    let label_row = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
        .child(field_label(label, tokens))
        .child(div().flex_shrink_0().child(trailing));
    let mut cell = form_cell().child(label_row).child(control);
    if let Some((h, color)) = hint {
        cell = cell.child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(color))
                .child(h),
        );
    }
    cell
}

/// Sticky form action bar (bottom of a form / detail pane): hairline top, `PAGE_HEADER_HEIGHT` tall,
/// left = secondary actions (e.g. 测试连接), right = 取消 + single primary action.
pub fn action_bar(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .h(px(PAGE_HEADER_HEIGHT))
        .px(px(SPACE_XL))
        .border_t_1()
        .border_color(ThemeTokens::color(tokens.border))
        .bg(ThemeTokens::color(tokens.surface))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_well_preserves_three_tier_surface_depth_in_both_modes() {
        let light = ThemeTokens::light();
        let dark = ThemeTokens::dark();
        assert_ne!(
            control_well_bg(&light),
            ThemeTokens::color(light.surface_subtle)
        );
        assert_ne!(
            control_well_bg(&dark),
            ThemeTokens::color(dark.surface_subtle)
        );
    }

    #[test]
    fn formats_byte_sizes_across_b_kb_mb_gb_boundaries() {
        assert_eq!(format_byte_size(0), "0 B");
        assert_eq!(format_byte_size(512), "512 B");
        assert_eq!(format_byte_size(2048), "2.0 KB");
        assert_eq!(format_byte_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_byte_size(2 * 1024 * 1024 * 1024), "2.00 GB");
    }
}
