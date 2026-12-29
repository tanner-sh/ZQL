//! Shared Winc minimalist layout, card, form, toolbar, table-header, callout, and progress
//! primitives consolidated in `zql-ui-shell` for consumption by all workspace UI crates.

use crate::primitives::selection_rail;
use crate::theme::{
    CONTROL_MD, FONT_LG, FONT_MD, FONT_SM, ICON_MD, ICON_SM, PAGE_HEADER_HEIGHT, ROW_GRID,
    ROW_LIST, ROW_SETTING, ROW_SETTING_TWO_LINE, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, TOOLBAR_HEIGHT, ThemeTokens, active_mono_font,
};
use gpui_kit::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::{Icon, Sizable as _, Size, progress::Progress},
    div,
    prelude::FluentBuilder as _,
    px,
};

/// Maximum readable width for form/detail management panels (Winc §4.10).
pub const MGMT_CONTENT_MAX_W: f32 = 880.0;

/// Centered column container for form/detail management & settings content (`max-w: 880px`).
pub fn centered_content() -> Div {
    div()
        .w_full()
        .max_w(px(MGMT_CONTENT_MAX_W))
        .mx_auto()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_2XL))
        .pb(px(SPACE_2XL))
}

/// Full-width column container for table/list/master-detail management content.
pub fn full_width_content() -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_XL))
        .pb(px(SPACE_2XL))
}

/// Inline workspace toolbar (`TOOLBAR_HEIGHT = 36px`) used when viewport `< WIDE_DOCK_BREAKPOINT`
/// or for sub-view action bars. Child controls inside should use `.small()` (`CONTROL_SM = 24px`).
pub fn workspace_toolbar(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(px(TOOLBAR_HEIGHT))
        .flex_shrink_0()
        .overflow_hidden()
        .px(px(SPACE_LG))
        .bg(ThemeTokens::color(tokens.surface))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
}

/// Secondary strip inside a panel/tab (`TOOLBAR_HEIGHT = 36px`, `border_subtle` bottom hairline).
pub fn sub_toolbar(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(px(TOOLBAR_HEIGHT))
        .flex_shrink_0()
        .overflow_hidden()
        .px(px(SPACE_LG))
        .bg(ThemeTokens::color(tokens.surface))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
}

/// Panel-level action toolbar (first row of a management panel): left = filters / context text,
/// right = actions. Fixed `CONTROL_MD` min-height row, never shrinks.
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

/// Unified sub-category grouped container: borderless rounded surface (`surface_subtle`,
/// `radius_panel` 10px) relying on neutral tonal depth instead of nested outer borders.
pub fn settings_card(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(SPACE_XL))
        .py(px(SPACE_LG))
        .rounded(ThemeTokens::radius_panel())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .flex()
        .flex_col()
        .gap(px(SPACE_LG))
}

/// Unified section group: a quiet external caption (plus optional trailing action) above a
/// borderless rounded surface, with an optional quiet footnote beneath the surface.
pub fn section_group(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    trailing: Option<AnyElement>,
    content: impl IntoElement,
    tokens: &ThemeTokens,
) -> Div {
    let mut group = settings_group(title, trailing, content, tokens);
    if let Some(desc) = description {
        group = group.child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(desc),
        );
    }
    group
}

/// Unified settings/option row: title (+ optional muted description) on the left, one control on
/// the right, separated by a single `1px` `border` hairline except on the last row.
pub fn setting_row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    control: AnyElement,
    is_last: bool,
    tokens: &ThemeTokens,
) -> Div {
    setting_row_with_action(title, None, subtitle, control, is_last, tokens)
}

/// [`setting_row`] with a quiet inline action (e.g. "Reset Default") right after the title.
pub fn setting_row_with_action(
    title: impl Into<SharedString>,
    title_action: Option<AnyElement>,
    subtitle: Option<SharedString>,
    control: AnyElement,
    is_last: bool,
    tokens: &ThemeTokens,
) -> Div {
    let row_height = if subtitle.is_some() {
        ROW_SETTING_TWO_LINE
    } else {
        ROW_SETTING
    };
    let mut left = div().min_w_0().flex_1().flex().flex_col().child(
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(title.into()),
            )
            .children(title_action),
    );
    if let Some(sub) = subtitle {
        left = left.child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(sub),
        );
    }
    div()
        .w_full()
        .min_w_0()
        .min_h(px(row_height))
        .py(px(SPACE_XS))
        .when(!is_last, |d| {
            d.border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_XL))
        .child(left)
        .child(div().flex_shrink_0().child(control))
}

/// System Settings group: a muted caption (plus an optional quiet action) sitting *outside* its
/// content, so hierarchy comes from position and tone instead of nested borders and rules.
pub fn settings_group(
    title: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    content: impl IntoElement,
    tokens: &ThemeTokens,
) -> Div {
    let mut caption = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(title.into()),
        );
    if let Some(el) = trailing {
        caption = caption.child(div().flex_shrink_0().child(el));
    }
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_MD))
        .child(caption)
        .child(content)
}

/// Borderless rounded surface holding the rows of a [`settings_group`]. Rows bring their own
/// height and separators, so the surface adds horizontal padding only.
pub fn settings_list(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(SPACE_XL))
        .rounded(ThemeTokens::radius_panel())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .flex()
        .flex_col()
}

/// Alias of [`settings_card`] for general borderless soft card frames (`radius_panel`, `surface_subtle`).
pub fn subtle_card(tokens: &ThemeTokens) -> Div {
    settings_card(tokens)
}

/// Grouped list/data section block sharing the borderless `surface_subtle` (`radius_panel`)
/// surface with tighter vertical rhythm (`SPACE_MD` gap).
pub fn section_card(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(SPACE_XL))
        .py(px(SPACE_LG))
        .rounded(ThemeTokens::radius_panel())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .flex()
        .flex_col()
        .gap(px(SPACE_MD))
}

/// Control well fill matching `Input`/`Select` inside `settings_card` / `form_section`
/// (`surface_raised` pure white in Light mode, `surface_inset` recessed dark neutral well in Dark mode).
pub fn control_well_bg(tokens: &ThemeTokens) -> Hsla {
    ThemeTokens::color(if tokens.mode.is_dark() {
        tokens.surface_inset
    } else {
        tokens.surface_raised
    })
}

/// Semantic form sub-category card: borderless rounded `surface_subtle` surface with a quiet
/// header (prefer [`section_group`] + [`settings_card`] when placing captions outside the card).
pub fn form_section(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    tokens: &ThemeTokens,
) -> Div {
    let mut head = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_2XS))
        .child(
            div()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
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

/// Quiet inline section header (no heavy horizontal rule; hierarchy comes from tone and spacing).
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
                .font_weight(gpui_kit::FontWeight::MEDIUM)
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

/// Single-row `PAGE_HEADER_HEIGHT` (`52px`) header for modals, slide-over drawers, and sub-pages.
pub fn modal_header(
    icon: IconName,
    title: impl Into<SharedString>,
    trailing: AnyElement,
    tokens: &ThemeTokens,
) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(px(PAGE_HEADER_HEIGHT))
        .flex_shrink_0()
        .px(px(SPACE_XL))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .child(
                    Icon::new(icon)
                        .size(px(ICON_MD))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.primary)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(FONT_LG))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(title.into()),
                ),
        )
        .child(div().flex_shrink_0().child(trailing))
}

/// Sticky bottom form/modal/drawer action bar (`PAGE_HEADER_HEIGHT = 52px`, `surface` fill,
/// 1px `border` top hairline). Left = secondary actions; Right = Cancel + single primary/danger action.
pub fn action_bar(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .h(px(PAGE_HEADER_HEIGHT))
        .px(px(SPACE_XL))
        .bg(ThemeTokens::color(tokens.surface))
        .border_t_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
}

/// Soft-tinted semantic callout box (warnings, security notices, one-time secret reveals).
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

/// Two-column form grid row; every child should be a [`form_cell`] (or fixed-width cell).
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

/// Label-over-control form field label (`FONT_SM` `text_secondary`).
pub fn field_label(label: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    div()
        .text_size(px(FONT_SM))
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .child(label.into())
}

/// Label-over-control field (`FONT_SM` secondary label, `CONTROL_MD` control, optional `FONT_SM` hint).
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

/// Compact inline label + control wrapper for horizontal filter/parameter bars.
pub fn inline_field(
    label: impl Into<SharedString>,
    control: AnyElement,
    tokens: &ThemeTokens,
) -> Div {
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

/// Read-only `CONTROL_MD` (`32px`) recessed value box so read-only fields align in a 2-column form grid.
pub fn readonly_field_box(value: impl Into<SharedString>, tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(px(CONTROL_MD))
        .px(px(SPACE_LG))
        .rounded(ThemeTokens::radius_md())
        .bg(ThemeTokens::color(tokens.surface_inset))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .flex()
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(FONT_MD))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(value.into()),
        )
}

/// Hairline table column header strip (`ROW_GRID = 28px`, `surface_subtle`, `FONT_SM` medium).
pub fn table_head_strip(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .h(px(ROW_GRID))
        .flex_shrink_0()
        .px(px(SPACE_LG))
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .gap(px(SPACE_MD))
        .text_size(px(FONT_SM))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(ThemeTokens::color(tokens.text_secondary))
}

/// Hairline metadata/property list row (`min_h = ROW_LIST = 36px`).
pub fn metadata_row(tokens: &ThemeTokens) -> Div {
    let hover_bg = ThemeTokens::color(tokens.surface_hover);
    div()
        .w_full()
        .min_w_0()
        .min_h(px(ROW_LIST))
        .px(px(SPACE_LG))
        .py(px(SPACE_XS))
        .bg(ThemeTokens::color(tokens.surface))
        .hover(move |s| s.bg(hover_bg))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .flex()
        .items_center()
        .gap(px(SPACE_MD))
        .text_size(px(FONT_MD))
}

/// Interactive hairline-separated list row container (`min_h = ROW_LIST`, 6px rounded).
pub fn list_row(id: impl Into<ElementId>, selected: bool, tokens: &ThemeTokens) -> Stateful<Div> {
    let hover_bg = if selected {
        tokens.selection_bg()
    } else if tokens.mode.is_dark() {
        ThemeTokens::color(tokens.surface_hover)
    } else {
        ThemeTokens::color(tokens.surface_raised)
    };
    let active_bg = if selected {
        tokens.selection_bg()
    } else {
        ThemeTokens::color(tokens.surface_active)
    };
    div()
        .id(id)
        .relative()
        .w_full()
        .min_w_0()
        .min_h(px(ROW_LIST))
        .px(px(SPACE_MD))
        .py(px(SPACE_MD))
        .rounded(ThemeTokens::radius_md())
        .bg(if selected {
            tokens.selection_bg()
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
        .when(selected, |d| d.child(selection_rail(tokens)))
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

/// Semantic kind of a DDL / data diff line rendered by [`diff_line_row`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Add,
    Remove,
    Context,
}

/// Single precision DDL / data diff line utilizing `diff_add_bg` / `diff_del_bg` and a `3px` leading rail.
pub fn diff_line_row(
    kind: DiffLineKind,
    text: impl Into<SharedString>,
    tokens: &ThemeTokens,
) -> Div {
    let (bg, rail, prefix, fg) = match kind {
        DiffLineKind::Add => (
            ThemeTokens::color(tokens.diff_add_bg),
            Some(ThemeTokens::color(tokens.success)),
            "+",
            ThemeTokens::color(tokens.text),
        ),
        DiffLineKind::Remove => (
            ThemeTokens::color(tokens.diff_del_bg),
            Some(ThemeTokens::color(tokens.danger)),
            "-",
            ThemeTokens::color(tokens.text),
        ),
        DiffLineKind::Context => (
            ThemeTokens::color(tokens.surface),
            None,
            " ",
            ThemeTokens::color(tokens.text_secondary),
        ),
    };
    let prefix_color = match kind {
        DiffLineKind::Add => ThemeTokens::color(tokens.success),
        DiffLineKind::Remove => ThemeTokens::color(tokens.danger),
        DiffLineKind::Context => ThemeTokens::color(tokens.text_muted),
    };

    let mut row = div()
        .relative()
        .w_full()
        .min_w_0()
        .min_h(px(26.0))
        .px(px(SPACE_MD))
        .py(px(SPACE_2XS))
        .bg(bg)
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .font_family(active_mono_font())
        .text_size(px(FONT_SM));

    if let Some(rc) = rail {
        row = row.child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.0))
                .bg(rc),
        );
    }

    row.child(
        div()
            .w(px(14.0))
            .flex_shrink_0()
            .text_center()
            .font_weight(gpui_kit::FontWeight::BOLD)
            .text_color(prefix_color)
            .child(prefix),
    )
    .child(div().flex_1().min_w_0().text_color(fg).child(text.into()))
}

/// Linear progress bar backed by `gpui-kit` [`Progress`] (`pct` in `0.0..=100.0`, or `None` for
/// indeterminate loading animation).
pub fn progress_bar(
    id: impl Into<ElementId>,
    pct: Option<f32>,
    accent_hex: u32,
    height_px: f32,
) -> Progress {
    let clamped = pct.unwrap_or(0.0).clamp(0.0, 100.0);
    Progress::new(id)
        .value(clamped)
        .loading(pct.is_none())
        .color(ThemeTokens::color(accent_hex))
        .with_size(Size::Size(px(height_px.max(2.0))))
}

/// Multi-segment capacity / completion meter (each tuple is `(fraction_0_to_1, color_hex)`).
pub fn segmented_meter(segments: &[(f32, u32)], height_px: f32, tokens: &ThemeTokens) -> Div {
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
