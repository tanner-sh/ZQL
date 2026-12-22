//! 在编辑器完成本帧预绘制后，使用同一帧的插入点定位补全菜单。

use super::CompletionItem;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, ScrollHandle, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, WeakEntity, Window, canvas,
    component::{input::EditorState, tooltip::Tooltip},
    deferred, div, point, px, relative, size,
};
use std::rc::Rc;
use zql_ui_shell::{
    FONT_MD, FONT_SM, FONT_XS, ROW_LIST, ROW_MENU, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XS, ThemeTokens,
};

const POPUP_WIDTH: Pixels = px(520.);
const MAX_ROWS: usize = 8;
const POPUP_GAP: Pixels = px(SPACE_SM);
const INSET: Pixels = px(SPACE_MD);
type AcceptHandler = Rc<dyn Fn(&CompletionItem, &mut Window, &mut App)>;

fn popup_bounds(
    caret: Bounds<Pixels>,
    viewport: Size<Pixels>,
    count: usize,
) -> Option<Bounds<Pixels>> {
    let width = POPUP_WIDTH.min(viewport.width - INSET * 2.);
    if width <= px(0.) {
        return None;
    }
    let x = (caret.left() - px(SPACE_XS)).clamp(INSET, viewport.width - INSET - width);
    let below = viewport.height - INSET - caret.bottom() - POPUP_GAP;
    let above = caret.top() - POPUP_GAP - INSET;
    // 按整行缩短列表，给标题、上下内边距和两条 1px 边框留出空间。
    let height = (1..=count.min(MAX_ROWS))
        .rev()
        .map(|n| {
            px(ROW_LIST + 2. * SPACE_XS + 2. + n as f32 * ROW_MENU + (n - 1) as f32 * SPACE_2XS)
        })
        .find(|&h| h <= below.max(above))?;
    let y = if height <= below {
        caret.bottom() + POPUP_GAP
    } else {
        caret.top() - POPUP_GAP - height
    };
    Some(Bounds::new(point(x, y), size(width, height)))
}

pub(super) fn positioned_popup(
    editor: &EditorState,
    viewport: Size<Pixels>,
    count: usize,
) -> Option<Bounds<Pixels>> {
    let geometry = editor.prepaint_caret_geometry()?;
    let mut caret = geometry.cursor_bounds();
    // GPUI 的插入点横坐标已包含水平滚动，纵向要以整行高度避让。
    caret.origin.y += geometry.scroll_offset().y;
    caret.size.height = geometry.line_height();
    if !geometry.input_bounds().intersects(&caret) {
        return None;
    }
    popup_bounds(caret, viewport, count)
}

pub(super) fn completion_popover(
    editor: WeakEntity<EditorState>,
    completions: Vec<CompletionItem>,
    selected_ix: usize,
    scroll_handle: ScrollHandle,
    tokens: ThemeTokens,
    on_accept: AcceptHandler,
) -> AnyElement {
    deferred(
        canvas(
            move |_, window, cx| {
                let count = completions.len();
                let bounds =
                    positioned_popup(editor.upgrade()?.read(cx), window.viewport_size(), count)?;
                let rows = completions.into_iter().enumerate().map(|(ix, item)| {
                    completion_row(ix, item, ix == selected_ix, &tokens, on_accept.clone())
                });
                let mut menu = div()
                    .id("sql-completion-popover")
                    .occlude()
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(ROW_LIST))
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .whitespace_nowrap()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(format!("智能补全 · {}/{}", selected_ix + 1, count))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child("↑↓ 选择 · Tab/↵ 确认 · Esc 关闭"),
                            ),
                    )
                    .child(
                        div()
                            .id("sql-completion-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&scroll_handle)
                            .flex()
                            .flex_col()
                            .p(px(SPACE_XS))
                            .gap(px(SPACE_2XS))
                            .children(rows),
                    )
                    .test_support()
                    .into_any_element();
                menu.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
                menu.prepaint_at(bounds.origin, window, cx);
                Some(menu)
            },
            |_, menu, window, cx| {
                if let Some(mut menu) = menu {
                    menu.paint(window, cx);
                }
            },
        )
        .absolute(),
    )
    .into_any_element()
}

fn completion_row(
    ix: usize,
    item: CompletionItem,
    selected: bool,
    tokens: &ThemeTokens,
    accept: AcceptHandler,
) -> impl IntoElement {
    let (tag, color) = match item.kind {
        "TABLE" => ("TBL", tokens.success),
        "OBJ" => ("OBJ", tokens.object_routine),
        "SCHEMA" => ("SCH", tokens.object_view),
        "COL" => ("COL", tokens.primary),
        "JOIN" => ("JOIN", tokens.warning),
        "FN" => ("FN", tokens.code_function),
        _ => ("KW", tokens.text_muted),
    };
    let label = SharedString::from(item.label.clone());
    let detail = item.detail.as_ref().map(|text| {
        div()
            .max_w(relative(0.36))
            .truncate()
            .flex_shrink_0()
            .text_size(px(FONT_SM))
            .text_color(ThemeTokens::color(tokens.text_secondary))
            .child(text.replace(['\r', '\n'], " "))
    });
    let hover = ThemeTokens::color(if selected {
        tokens.surface_active
    } else {
        tokens.surface_hover
    });
    div()
        .id(SharedString::from(format!("sql-comp-{ix}")))
        .h(px(ROW_MENU))
        .flex_shrink_0()
        .px(px(SPACE_MD))
        .rounded(ThemeTokens::radius_md())
        .bg(if selected {
            ThemeTokens::color(tokens.surface_active)
        } else {
            ThemeTokens::transparent()
        })
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
            accept(&item, window, cx);
        })
        .child(
            div()
                .w(px(42.))
                .py(px(1.))
                .rounded(ThemeTokens::radius_xs())
                .bg(ThemeTokens::color_alpha(color, 0.14))
                .flex_shrink_0()
                .text_center()
                .text_size(px(FONT_XS))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(color))
                .child(tag),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_size(px(FONT_MD))
                .font_weight(if selected {
                    gpui_kit::FontWeight::MEDIUM
                } else {
                    gpui_kit::FontWeight::NORMAL
                })
                .text_color(ThemeTokens::color(tokens.text))
                .child(label.clone()),
        )
        .children(detail)
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .test_support()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_edge_keeps_menu_width_and_short_lists_fit_below() {
        let viewport = size(px(880.), px(480.));
        let caret = Bounds::new(point(px(870.), px(250.)), size(px(2.), px(20.)));
        let menu = popup_bounds(caret, viewport, 2).unwrap();
        assert_eq!(menu.right(), viewport.width - INSET);
        assert_eq!(menu.size.width, POPUP_WIDTH);
        assert_eq!(menu.top(), caret.bottom() + POPUP_GAP);
        assert!(menu.bottom() <= viewport.height - INSET);
    }

    #[test]
    fn small_viewports_never_push_menu_over_current_line() {
        let viewport = size(px(350.), px(350.));
        for y in 0..=330 {
            let caret = Bounds::new(point(px(2.), px(y as f32)), size(px(2.), px(20.)));
            let menu = popup_bounds(caret, viewport, 100).unwrap();
            assert_eq!(menu.left(), INSET);
            assert_eq!(menu.right(), viewport.width - INSET);
            assert!(menu.top() >= INSET && menu.bottom() <= viewport.height - INSET);
            assert!(
                menu.bottom() + POPUP_GAP <= caret.top()
                    || menu.top() >= caret.bottom() + POPUP_GAP
            );
        }
    }

    #[test]
    fn menu_scrolls_after_eight_rows_and_hides_if_even_one_cannot_fit() {
        let caret = Bounds::new(point(px(120.), px(60.)), size(px(2.), px(20.)));
        let viewport = size(px(520.), px(800.));
        let menu = popup_bounds(caret, viewport, 8).unwrap();
        assert_eq!(popup_bounds(caret, viewport, 64), Some(menu));
        assert_eq!(popup_bounds(caret, size(px(520.), px(140.)), 1), None);
    }
}
