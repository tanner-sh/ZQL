//! Caret-anchored SQL completion popup.
//!
//! The editor used to render this menu at a fixed offset from the editor root.
//! That made it cover the first lines of SQL regardless of the caret position.
//! This module keeps the menu in a deferred layer and resolves the current
//! caret geometry during prepaint, matching the editor's scroll position.

use super::CompletionItem;
use gpui_kit::component::input::EditorState;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, InteractiveElement as _, IntoElement, LayoutId, MouseButton,
    ParentElement as _, Pixels, Point, ScrollHandle, SharedString, Size,
    StatefulInteractiveElement as _, Style, Styled as _, WeakEntity, Window, deferred, div, px,
};
use std::rc::Rc;
use zql_ui_shell::{
    FONT_MD, FONT_SM, FONT_XS, ROW_MENU, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens,
};

const POPUP_GAP: Pixels = px(6.0);
const POPUP_WIDTH: Pixels = px(520.0);
const POPUP_MAX_HEIGHT: Pixels = px(300.0);
const VIEWPORT_INSET: Pixels = px(8.0);

type AcceptHandler = Rc<dyn Fn(&CompletionItem, &mut Window, &mut App)>;
type PopupBuilder = Box<dyn Fn(Point<Pixels>, &mut Window, &mut App) -> AnyElement>;

/// Build a completion popup anchored to the editor's current-frame caret.
pub(super) fn completion_popover(
    editor: WeakEntity<EditorState>,
    completions: Vec<CompletionItem>,
    selected_ix: usize,
    scroll_handle: ScrollHandle,
    tokens: ThemeTokens,
    on_accept: AcceptHandler,
) -> AnyElement {
    deferred(CaretAnchoredPopup::new(
        editor,
        move |anchor, window, _cx| {
            let right = window.viewport_size().width - VIEWPORT_INSET;
            let width = POPUP_WIDTH.min((right - anchor.x).max(px(220.0)));
            let items = completions.clone();
            let accept = on_accept.clone();
            div()
                .id("sql-completion-popover")
                .w(width)
                .max_h(POPUP_MAX_HEIGHT)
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
                        .h(px(36.0))
                        .flex_shrink_0()
                        .px(px(SPACE_LG))
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(format!("智能补全 · {} 项", items.len()))
                        .child("↑↓ 选择 · Tab/↵ 确认 · Esc 关闭"),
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
                        .children(items.into_iter().enumerate().map(move |(ix, item)| {
                            let accept = accept.clone();
                            let is_selected = ix == selected_ix;
                            let hover_bg = ThemeTokens::color(tokens.surface_hover);
                            let (kind_tag, kind_color) = match item.kind {
                                "TABLE" => ("TBL", tokens.success),
                                "OBJ" => ("OBJ", tokens.object_routine),
                                "SCHEMA" => ("SCH", tokens.object_view),
                                "COL" => ("COL", tokens.primary),
                                "JOIN" => ("JOIN", tokens.warning),
                                "FN" => ("FN", tokens.code_function),
                                _ => ("KW", tokens.text_muted),
                            };
                            let item_for_click = item.clone();
                            let mut row = div()
                                .id(SharedString::from(format!("sql-comp-{ix}")))
                                .h(px(ROW_MENU))
                                .px(px(SPACE_MD))
                                .rounded(ThemeTokens::radius_md())
                                .bg(if is_selected {
                                    ThemeTokens::color(tokens.surface_active)
                                } else {
                                    ThemeTokens::transparent()
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_MD))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cx.stop_propagation();
                                    accept(&item_for_click, window, cx);
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .min_w_0()
                                        .flex_1()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .w(px(42.0))
                                                .py(px(1.0))
                                                .rounded(ThemeTokens::radius_xs())
                                                .bg(ThemeTokens::color_alpha(kind_color, 0.14))
                                                .flex_shrink_0()
                                                .text_center()
                                                .text_size(px(FONT_XS))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(kind_color))
                                                .child(kind_tag),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .truncate()
                                                .text_size(px(FONT_MD))
                                                .font_weight(if is_selected {
                                                    gpui_kit::FontWeight::MEDIUM
                                                } else {
                                                    gpui_kit::FontWeight::NORMAL
                                                })
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(item.label),
                                        ),
                                );
                            if let Some(detail) = item.detail {
                                row = row.child(
                                    div()
                                        .max_w(px(180.0))
                                        .truncate()
                                        .flex_shrink_0()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(detail),
                                );
                            }
                            row
                        })),
                )
                .into_any_element()
        },
    ))
    .into_any_element()
}

struct CaretAnchoredPopup {
    editor: WeakEntity<EditorState>,
    build: PopupBuilder,
    content: Option<AnyElement>,
}

impl CaretAnchoredPopup {
    fn new(
        editor: WeakEntity<EditorState>,
        build: impl Fn(Point<Pixels>, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            editor,
            build: Box::new(build),
            content: None,
        }
    }
}

impl Element for CaretAnchoredPopup {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let Some(geometry) = editor.read(cx).prepaint_caret_geometry() else {
            return;
        };
        let caret = geometry.cursor_bounds();
        let mut anchor = Point::new(caret.origin.x - px(4.0), caret.bottom() + POPUP_GAP);
        let viewport = Bounds::new(Point::default(), window.viewport_size());
        let mut content = (self.build)(anchor, window, cx);
        let size = content.layout_as_root(
            Size {
                width: AvailableSpace::Definite(viewport.size.width),
                height: AvailableSpace::Definite(viewport.size.height),
            },
            window,
            cx,
        );
        if anchor.x + size.width > viewport.right() - VIEWPORT_INSET {
            anchor.x = (viewport.right() - size.width - VIEWPORT_INSET).max(VIEWPORT_INSET);
        }
        if anchor.y + size.height > viewport.bottom() - VIEWPORT_INSET {
            anchor.y = (caret.origin.y - size.height - POPUP_GAP).max(VIEWPORT_INSET);
        }
        content.prepaint_at(anchor, window, cx);
        self.content = Some(content);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(content) = self.content.as_mut() {
            content.paint(window, cx);
        }
    }
}
