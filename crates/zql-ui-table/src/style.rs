//! Table-domain Winc minimalist UI primitives for `zql-ui-table`.
//!
//! General layout, toolbar, card, form, segmented-control, modal/drawer shell, and diff primitives
//! live in `zql-ui-shell` and must be imported directly from `zql_ui_shell`.

use gpui_kit::{
    AnyElement, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::Icon,
    div, px,
};
use zql_ui_shell::{
    BADGE_HEIGHT, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_MD, ICON_SM, ICON_XS, SPACE_2XS,
    SPACE_MD, SPACE_SM, SPACE_XS, TAB_PILL_HEIGHT, ThemeTokens, active_mono_font, tinted_badge,
};

/// Semantic capsule sub-tab item (`TAB_PILL_HEIGHT = 28px`, `FONT_MD = 14px` text) with optional
/// colored icon, count micro-pill, dirty amber dot, and bottom `2px` semantic indicator bar when active.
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
        .h(px(TAB_PILL_HEIGHT))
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
                .size(px(SPACE_SM))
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
                .h(px(SPACE_2XS))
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
                .h(px(ICON_MD))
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
