//! Shared Winc minimalist layout, toolbar, segmented-control, and form primitives for `zql-ui-table`.

use gpui_kit::{
    AnyElement, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::Icon,
    div, px,
};
use zql_ui_shell::{
    BADGE_HEIGHT, CONTROL_MD, CONTROL_SM, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_MD, ICON_SM,
    ICON_XS, PAGE_HEADER_HEIGHT, ROW_GRID, ROW_LIST, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XL, SPACE_XS, TOOLBAR_HEIGHT, ThemeTokens, active_mono_font, tinted_badge,
};

/// Inline workspace toolbar (`TOOLBAR_HEIGHT = 36px`) used when viewport `< WIDE_DOCK_BREAKPOINT`
/// or for sub-view action bars. All child controls inside should use `.small()` (`CONTROL_SM = 24px`).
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

/// Compact `CONTROL_SM`-aligned segment item (`20px` thumb inside `segmented_trough`'s `2px` padding
/// = `24px` total height) so 2–4 item segmented controls align strictly with `.small()` toolbar controls.
pub fn segmented_sm_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    danger: bool,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_fg = ThemeTokens::color(tokens.text);
    let mut item = div()
        .id(id)
        .h(px(CONTROL_SM - SPACE_2XS * 2.0))
        .px(px(SPACE_MD))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(FONT_SM))
        .text_color(ThemeTokens::color(if selected {
            tokens.text
        } else {
            tokens.text_secondary
        }))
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
    } else {
        let active_bg = ThemeTokens::color(tokens.surface_active);
        item = item.active(move |s| s.bg(active_bg).text_color(hover_fg));
    }
    item
}

/// Compact `CONTROL_SM`-aligned segment item whose selected thumb highlights with a semantic accent
/// (tinted text + subtle accent border on raised thumb), used for `AND/OR`, `ASC/DESC`, `UQ`, `IN/OUT/INOUT`.
pub fn segmented_sm_tinted_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    accent_hex: Option<u32>,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_fg = ThemeTokens::color(tokens.text);
    let selected_fg = accent_hex
        .map(ThemeTokens::color)
        .unwrap_or_else(|| ThemeTokens::color(tokens.text));
    let mut item = div()
        .id(id)
        .h(px(CONTROL_SM - SPACE_2XS * 2.0))
        .px(px(SPACE_MD))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(FONT_SM))
        .text_color(if selected {
            selected_fg
        } else {
            ThemeTokens::color(tokens.text_secondary)
        })
        .hover(move |s| {
            if selected {
                s
            } else {
                s.text_color(hover_fg)
            }
        })
        .child(label.into());
    if selected {
        item = item
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .bg(ThemeTokens::color(tokens.surface_raised))
            .shadow(tokens.thumb_shadow());
        if let Some(hex) = accent_hex {
            let (_, _, border) = tokens.badge_tint(hex);
            item = item.border_1().border_color(border);
        }
    } else {
        let active_bg = ThemeTokens::color(tokens.surface_active);
        item = item.active(move |s| s.bg(active_bg).text_color(hover_fg));
    }
    item
}

/// Semantic capsule sub-tab item (`28px` height, `FONT_MD = 14px` text) with optional colored icon,
/// count micro-pill, dirty amber dot, and bottom `2px` semantic indicator bar when active.
#[allow(clippy::too_many_arguments)]
pub fn accent_sub_tab_pill(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    dirty_dot: bool,
    active: bool,
    accent_hex: u32,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let hover_bg = ThemeTokens::color(tokens.surface_hover);
    let (accent_fg, active_bg, active_border) = tokens.badge_tint(accent_hex);
    let icon_color = if active {
        accent_fg
    } else {
        ThemeTokens::color_alpha(accent_hex, if tokens.mode.is_dark() { 0.82 } else { 0.76 })
    };

    let mut pill = div()
        .id(id)
        .relative()
        .h(px(CONTROL_SM + SPACE_XS))
        .px(px(SPACE_MD))
        .rounded(ThemeTokens::radius_md())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(SPACE_XS))
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_size(px(FONT_MD))
        .font_weight(if active {
            gpui_kit::FontWeight::SEMIBOLD
        } else {
            gpui_kit::FontWeight::NORMAL
        })
        .bg(if active {
            active_bg
        } else {
            ThemeTokens::transparent()
        })
        .border_1()
        .border_color(if active {
            active_border
        } else {
            ThemeTokens::transparent()
        })
        .text_color(if active {
            ThemeTokens::color(tokens.text)
        } else {
            ThemeTokens::color(tokens.text_secondary)
        })
        .hover(move |s| s.bg(if active { active_bg } else { hover_bg }))
        .active({
            let press_bg = ThemeTokens::color(tokens.surface_active);
            move |s| s.bg(if active { active_bg } else { press_bg })
        });

    if let Some(ic) = icon {
        pill = pill.child(
            Icon::new(ic)
                .size(px(ICON_SM))
                .flex_shrink_0()
                .text_color(icon_color),
        );
    }
    pill = pill.child(div().child(label.into()));

    if let Some(n) = count {
        pill = pill.child(
            div()
                .h(px(BADGE_HEIGHT - SPACE_2XS))
                .px(px(SPACE_XS))
                .rounded(ThemeTokens::radius_xs())
                .bg(if active {
                    ThemeTokens::color_alpha(
                        accent_hex,
                        if tokens.mode.is_dark() { 0.24 } else { 0.16 },
                    )
                } else {
                    ThemeTokens::color(tokens.surface_inset)
                })
                .flex()
                .items_center()
                .font_family(active_mono_font())
                .text_size(px(FONT_XS))
                .line_height(px(BADGE_HEIGHT - SPACE_2XS))
                .text_color(if active {
                    accent_fg
                } else {
                    ThemeTokens::color(tokens.text_muted)
                })
                .child(n.to_string()),
        );
    }

    if dirty_dot {
        pill = pill.child(
            div()
                .size(px(6.0))
                .rounded(px(99.0))
                .bg(ThemeTokens::color(tokens.warning))
                .flex_shrink_0(),
        );
    }

    if active {
        pill = pill.child(
            div()
                .absolute()
                .left(px(SPACE_SM))
                .right(px(SPACE_SM))
                .bottom_0()
                .h(px(2.0))
                .rounded(px(1.0))
                .bg(accent_fg),
        );
    }
    pill
}

/// Interactive `CONTROL_SM` (`24px`, `FONT_SM = 13px`) constraint toggle pill (`PK`, `NN`, `AI`, `NULL`)
/// with crisp semantic tinting when active and restrained cool-slate outline when inactive.
pub fn constraint_toggle_pill(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    active: bool,
    disabled: bool,
    accent_hex: u32,
    tokens: &ThemeTokens,
) -> Stateful<Div> {
    let (fg, bg, border) = if active {
        tokens.badge_tint(accent_hex)
    } else {
        (
            ThemeTokens::color(tokens.text_muted),
            ThemeTokens::transparent(),
            ThemeTokens::color(tokens.border_subtle),
        )
    };
    let hover_bg = if active {
        ThemeTokens::color_alpha(accent_hex, if tokens.mode.is_dark() { 0.24 } else { 0.16 })
    } else {
        ThemeTokens::color(tokens.surface_hover)
    };
    let hover_fg = if active {
        fg
    } else {
        ThemeTokens::color(tokens.text_secondary)
    };

    let mut el = div()
        .id(id)
        .w_full()
        .h(px(CONTROL_SM))
        .px(px(SPACE_SM))
        .rounded(ThemeTokens::radius_md())
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(SPACE_2XS))
        .whitespace_nowrap()
        .text_size(px(FONT_SM))
        .font_weight(if active {
            gpui_kit::FontWeight::SEMIBOLD
        } else {
            gpui_kit::FontWeight::NORMAL
        })
        .text_color(fg);

    if disabled {
        el = el.opacity(0.55).cursor_default();
    } else {
        let press_bg = ThemeTokens::color(tokens.surface_active);
        el = el
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .active(move |s| s.bg(press_bg).text_color(hover_fg));
    }

    if let Some(ic) = icon {
        el = el.child(Icon::new(ic).size(px(ICON_XS)).flex_shrink_0());
    }
    el.child(label.into())
}

/// SQL clause section header with `3px` semantic accent bar + monospace clause keyword badge.
pub fn clause_section_header(
    keyword: &'static str,
    title: impl Into<SharedString>,
    accent_hex: u32,
    trailing: Option<AnyElement>,
    tokens: &ThemeTokens,
) -> Div {
    let left = div()
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .min_w_0()
        .flex_1()
        .child(
            div()
                .w(px(3.0))
                .h(px(16.0))
                .rounded(px(1.5))
                .bg(ThemeTokens::color(accent_hex))
                .flex_shrink_0(),
        )
        .child(tinted_badge(keyword, accent_hex, tokens))
        .child(
            div()
                .text_size(px(FONT_MD))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text))
                .truncate()
                .child(title.into()),
        );

    let mut row = div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .pb(px(SPACE_SM))
        .border_b_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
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
    .child(
        div()
            .flex_1()
            .min_w_0()
            .text_color(fg)
            .child(text.into()),
    )
}

/// Single-row `PAGE_HEADER_HEIGHT` (`52px`) header for modals and slide-over drawers.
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
                        .text_color(ThemeTokens::color(tokens.text_secondary)),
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

/// Sticky bottom form/modal action bar (`PAGE_HEADER_HEIGHT = 52px`, top hairline `border`).
/// Left = secondary actions (e.g. 预览 DDL); Right = 取消 + single primary (or danger) action.
pub fn action_bar(tokens: &ThemeTokens) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .h(px(PAGE_HEADER_HEIGHT))
        .px(px(SPACE_XL))
        .border_t_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_MD))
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
        .border_color(ThemeTokens::color(tokens.border_subtle))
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

/// Soft-tinted semantic callout box (for destructive warnings or security notices).
pub fn callout_box(color: u32) -> Div {
    div()
        .w_full()
        .min_w_0()
        .p(px(SPACE_LG))
        .rounded(ThemeTokens::radius_lg())
        .bg(ThemeTokens::color_alpha(color, 0.08))
        .border_1()
        .border_color(ThemeTokens::color_alpha(color, 0.32))
        .flex()
        .flex_col()
        .gap(px(SPACE_SM))
}
