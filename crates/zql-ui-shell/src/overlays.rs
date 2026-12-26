//! Unified single-track `window_overlay` modal & drawer shells (`OVERLAY_WORKSPACE_PRIORITY <
//! OVERLAY_ROOT_PRIORITY < OVERLAY_CONFIRM_PRIORITY < 100`) plus shared business modal builders
//! for Export and Optimistic Concurrency Conflict Resolution.

use crate::{
    i18n::ModalMsg,
    layout::{action_bar, form_row, labeled_field},
    primitives::{
        OVERLAY_WORKSPACE_PRIORITY, animate_drawer_panel, animate_modal_card,
        inline_feedback_banner, null_pill, pill_badge, tinted_badge, window_overlay,
        zql_icon_button,
    },
    shortcuts::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, CloseActiveTab, CloseModal, ExecuteScript,
        ExecuteSql, FormatSql, GoToDefinition, NewSqlTab, OpenCommandPalette, OpenManagementCenter,
        OpenObjectSearch, RefreshExplorer, SaveActiveTab, TableRedo, TableUndo, ToggleExplorer,
        ToggleTheme, TriggerCompletion,
    },
    theme::{
        CONTROL_MD, DRAWER_FORM_WIDTH, FONT_LG, FONT_MD, FONT_SM, ICON_MD, MODAL_FORM_WIDTH,
        MODAL_WIDE_WIDTH, PAGE_HEADER_HEIGHT, ROW_MENU, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
        SPACE_XL, SPACE_XS, ThemeTokens, active_mono_font,
    },
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Deferred, Div, ElementId, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, RenderOnce, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window,
    assets::IconName,
    component::{
        Disableable as _, GlobalState, Icon, IconName as ComponentIconName,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::{cell::Cell, rc::Rc};
use zql_core::CellValue;
use zql_core::i18n::{Locale, current_locale};

/// Shared close/dismiss callback for [`ModalShell`] and [`DrawerShell`].
pub type OverlayCloseCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Optional extra `KeyDownEvent` handler attached to a guarded overlay backdrop (e.g. ↑/↓/Enter
/// navigation in palettes or confirmation modals). Executed only for non-`escape` keys when no
/// inner deferred popover/select/menu is currently open.
pub type OverlayKeyDownCallback = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;

/// Clamp a centered modal's width to the current window viewport with safe horizontal margins,
/// preserving normal wide-screen widths while preventing clipping on narrow viewports.
pub fn clamp_modal_width(requested: f32, viewport_w: f32) -> f32 {
    let base = if requested.is_finite() {
        requested.max(240.0)
    } else {
        MODAL_FORM_WIDTH
    };
    if !viewport_w.is_finite() || viewport_w <= 0.0 {
        return base;
    }
    let margin = if viewport_w >= 480.0 { 48.0 } else { 16.0 };
    let max_allowed = (viewport_w - margin).max(240.0_f32.min(viewport_w));
    base.clamp(240.0_f32.min(max_allowed), max_allowed)
}

/// Clamp a right-docked drawer's width to the current window viewport with a visible backdrop
/// gutter (or full width on ultra-narrow viewports) so it never overflows or clips off-screen.
pub fn clamp_drawer_width(requested: f32, viewport_w: f32) -> f32 {
    let base = if requested.is_finite() {
        requested.max(240.0)
    } else {
        DRAWER_FORM_WIDTH
    };
    if !viewport_w.is_finite() || viewport_w <= 0.0 {
        return base;
    }
    let gutter = if viewport_w >= 480.0 { 32.0 } else { 0.0 };
    let max_allowed = (viewport_w - gutter).max(240.0_f32.min(viewport_w));
    base.clamp(240.0_f32.min(max_allowed), max_allowed)
}

/// Clamp a centered modal's height or max-height to fit cleanly inside the window viewport.
pub fn clamp_modal_height(requested: f32, viewport_h: f32) -> f32 {
    let base = if requested.is_finite() {
        requested.max(160.0)
    } else {
        480.0
    };
    if !viewport_h.is_finite() || viewport_h <= 0.0 {
        return base;
    }
    let margin = if viewport_h >= 400.0 { 48.0 } else { 16.0 };
    let max_allowed = (viewport_h - margin).max(160.0_f32.min(viewport_h));
    base.clamp(160.0_f32.min(max_allowed), max_allowed)
}

/// Attach unified single-layer dismissal guards (`Esc` / `CloseModal` + outer backdrop click)
/// and workspace shortcut isolation to any `window_overlay` backdrop [`Stateful<Div>`]:
///
/// 1. `CloseModal` action and raw `"escape"` key-down return early when
///    [`GlobalState::is_in_deferred_context`] is `true`, so `Esc` closes only the active inner
///    `Select` / `DropdownSelect` / `PopupMenu` and never dismisses the enclosing overlay.
/// 2. `capture_any_mouse_down` snapshots `is_in_deferred_context(cx)` into a keyed `Cell<bool>`
///    BEFORE capture-phase `on_mouse_down_out` closes the inner popup; the subsequent backdrop
///    `on_click` resets the cell and skips dismissing the overlay (1st outside click closes the
///    popup, 2nd outside click closes the overlay).
/// 3. Blocks workspace-sensitive actions (`ExecuteSql`, `ExecuteScript`, `FormatSql`,
///    `SaveActiveTab`, `CloseActiveTab`, `NewSqlTab`, `ActivateTab1..9`, `ToggleExplorer`,
///    `OpenCommandPalette`, `OpenObjectSearch`, etc.) from bubbling through to underlying views.
///    Inner overlay cards that legitimately handle a shortcut (e.g. `ObjectSearchModal` handling
///    `ExecuteSql` for `⌘↵` or palettes handling `⌘K`/`⌘P`) attach `.on_action` on their inner card,
///    which runs before the outer backdrop blocker.
pub fn guard_overlay_backdrop(
    backdrop: Stateful<Div>,
    guard_id: impl Into<ElementId>,
    dismissible: bool,
    on_close: Option<OverlayCloseCallback>,
    extra_key_down: Option<OverlayKeyDownCallback>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let deferred_on_mouse_down = window
        .use_keyed_state(guard_id.into(), cx, |_, _| Rc::new(Cell::new(false)))
        .read(cx)
        .clone();

    let md_flag = deferred_on_mouse_down.clone();
    let mut backdrop = backdrop
        .capture_any_mouse_down(move |ev: &MouseDownEvent, _, cx| {
            if ev.button == MouseButton::Left {
                md_flag.set(GlobalState::is_in_deferred_context(cx));
            }
        })
        // Block workspace-sensitive shortcuts from leaking through open overlays to behind views.
        .on_action(|_: &ExecuteSql, _, _| {})
        .on_action(|_: &ExecuteScript, _, _| {})
        .on_action(|_: &FormatSql, _, _| {})
        .on_action(|_: &GoToDefinition, _, _| {})
        .on_action(|_: &TriggerCompletion, _, _| {})
        .on_action(|_: &TableUndo, _, _| {})
        .on_action(|_: &TableRedo, _, _| {})
        .on_action(|_: &SaveActiveTab, _, _| {})
        .on_action(|_: &NewSqlTab, _, _| {})
        .on_action(|_: &CloseActiveTab, _, _| {})
        .on_action(|_: &ToggleExplorer, _, _| {})
        .on_action(|_: &RefreshExplorer, _, _| {})
        .on_action(|_: &ToggleTheme, _, _| {})
        .on_action(|_: &OpenManagementCenter, _, _| {})
        .on_action(|_: &OpenCommandPalette, _, _| {})
        .on_action(|_: &OpenObjectSearch, _, _| {})
        .on_action(|_: &ActivateTab1, _, _| {})
        .on_action(|_: &ActivateTab2, _, _| {})
        .on_action(|_: &ActivateTab3, _, _| {})
        .on_action(|_: &ActivateTab4, _, _| {})
        .on_action(|_: &ActivateTab5, _, _| {})
        .on_action(|_: &ActivateTab6, _, _| {})
        .on_action(|_: &ActivateTab7, _, _| {})
        .on_action(|_: &ActivateTab8, _, _| {})
        .on_action(|_: &ActivateTab9, _, _| {});

    // Always capture `CloseModal` on the backdrop so non-dismissible overlays never leak `Esc`
    // down to `WorkbenchRootView::close_topmost_modal`.
    let close_for_action = on_close.clone();
    backdrop = backdrop.on_action(move |_: &CloseModal, window, cx| {
        if GlobalState::is_in_deferred_context(cx) {
            return;
        }
        if dismissible && let Some(ref cb) = close_for_action {
            cb(window, cx);
        }
    });

    if on_close.is_some() || extra_key_down.is_some() {
        let close_key = on_close.clone();
        backdrop = backdrop.on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                if GlobalState::is_in_deferred_context(cx) {
                    return;
                }
                cx.stop_propagation();
                if dismissible && let Some(ref cb) = close_key {
                    cb(window, cx);
                }
                return;
            }
            if GlobalState::is_in_deferred_context(cx) {
                return;
            }
            if let Some(ref extra) = extra_key_down {
                extra(ev, window, cx);
            }
        });
    }

    if let Some(cb) = on_close {
        let click_flag = deferred_on_mouse_down;
        backdrop = backdrop.on_click(move |_, window, cx| {
            if click_flag.replace(false) || GlobalState::is_in_deferred_context(cx) {
                return;
            }
            if dismissible {
                cb(window, cx);
            }
        });
    }

    backdrop
}

#[derive(IntoElement)]
struct GuardedOverlayHost {
    id: SharedString,
    focus_handle: Option<FocusHandle>,
    dismissible: bool,
    on_close: Option<OverlayCloseCallback>,
    justify_end: bool,
    scrim: Hsla,
    child: AnyElement,
}

impl RenderOnce for GuardedOverlayHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let backdrop = div()
            .id(SharedString::from(format!("{}-backdrop", self.id)))
            .absolute()
            .inset_0()
            .bg(self.scrim)
            .flex()
            .when(self.justify_end, |d| d.justify_end())
            .when(!self.justify_end, |d| d.items_center().justify_center())
            .when_some(self.focus_handle, |d, fh| d.track_focus(&fh))
            .child(self.child);

        guard_overlay_backdrop(
            backdrop,
            SharedString::from(format!("{}-dismiss-guard", self.id)),
            self.dismissible,
            self.on_close,
            None,
            window,
            cx,
        )
    }
}

/// Single-track `window_overlay` centered modal shell enforcing ZQL's unified geometry:
/// - `PAGE_HEADER_HEIGHT` (`52px`) single-row header with icon, title, optional badges/actions & close `×`
/// - Flexible body slot (`flex_1().min_h_0()`)
/// - Optional `PAGE_HEADER_HEIGHT` (`52px`) sticky bottom action bar
/// - `125ms` `ease_out_quint` entrance animation (`animate_modal_card`)
/// - Backdrop click & `Esc` / `CloseModal` dismissal (gated by `dismissible`)
pub struct ModalShell {
    id: SharedString,
    priority: usize,
    width: f32,
    height: Option<f32>,
    max_height: Option<f32>,
    top_rail_color: Option<u32>,
    border_accent: Option<u32>,
    icon: IconName,
    icon_color: Option<u32>,
    title: SharedString,
    header_badges: Vec<AnyElement>,
    header_trailing: Vec<AnyElement>,
    banner: Option<AnyElement>,
    body: Option<AnyElement>,
    footer_left: Option<AnyElement>,
    footer_right: Option<AnyElement>,
    focus_handle: Option<FocusHandle>,
    on_close: Option<OverlayCloseCallback>,
    dismissible: bool,
    locale: Option<Locale>,
}

impl ModalShell {
    pub fn new(
        id: impl Into<SharedString>,
        icon: IconName,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            priority: OVERLAY_WORKSPACE_PRIORITY,
            width: MODAL_FORM_WIDTH,
            height: None,
            max_height: None,
            top_rail_color: None,
            border_accent: None,
            icon,
            icon_color: None,
            title: title.into(),
            header_badges: Vec::new(),
            header_trailing: Vec::new(),
            banner: None,
            body: None,
            footer_left: None,
            footer_right: None,
            focus_handle: None,
            on_close: None,
            dismissible: true,
            locale: None,
        }
    }

    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    pub fn max_height(mut self, max_height: f32) -> Self {
        self.max_height = Some(max_height);
        self
    }

    /// Optional `3px` semantic top accent rail (e.g. `tokens.warning` / `tokens.danger`).
    pub fn top_rail(mut self, hex: u32) -> Self {
        self.top_rail_color = Some(hex);
        self
    }

    /// Optional tinted outer card border accent.
    pub fn border_accent(mut self, hex: u32) -> Self {
        self.border_accent = Some(hex);
        self
    }

    pub fn icon_color(mut self, hex: u32) -> Self {
        self.icon_color = Some(hex);
        self
    }

    pub fn header_badge(mut self, badge: impl IntoElement) -> Self {
        self.header_badges.push(badge.into_any_element());
        self
    }

    pub fn header_trailing(mut self, el: impl IntoElement) -> Self {
        self.header_trailing.push(el.into_any_element());
        self
    }

    /// Optional inline banner rendered directly beneath the 52px header.
    pub fn banner(mut self, el: impl IntoElement) -> Self {
        self.banner = Some(el.into_any_element());
        self
    }

    pub fn body(mut self, el: impl IntoElement) -> Self {
        self.body = Some(el.into_any_element());
        self
    }

    pub fn footer(mut self, left: Option<AnyElement>, right: Option<AnyElement>) -> Self {
        self.footer_left = left;
        self.footer_right = right;
        self
    }

    pub fn focus_handle(mut self, focus_handle: FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle);
        self
    }

    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    pub fn on_close(mut self, on_close: OverlayCloseCallback) -> Self {
        self.on_close = Some(on_close);
        self
    }

    pub fn locale(mut self, locale: Locale) -> Self {
        self.locale = Some(locale);
        self
    }

    pub fn render(self, window: &Window, tokens: &ThemeTokens) -> Deferred {
        let id = self.id;
        let locale = self.locale.unwrap_or_else(current_locale);
        let dismissible = self.dismissible;
        let close_host = self.on_close.clone();
        let close_btn = self.on_close;

        let icon_hex = self.icon_color.unwrap_or(tokens.primary);
        let card_border = self
            .border_accent
            .map(|c| ThemeTokens::color_alpha(c, 0.45))
            .unwrap_or_else(|| ThemeTokens::color(tokens.border));

        let mut header_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .flex_shrink_0()
            .children(self.header_trailing);
        if let Some(cb) = close_btn {
            header_right = header_right.child(
                zql_icon_button(
                    SharedString::from(format!("{id}-close-x")),
                    ComponentIconName::Close,
                )
                .disabled(!dismissible)
                .tooltip(ModalMsg::CloseEscTooltip.get(locale))
                .on_click(move |_, window, cx| {
                    if dismissible {
                        cb(window, cx);
                    }
                }),
            );
        }

        let header = div()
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
                        Icon::new(self.icon)
                            .size(px(ICON_MD))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(icon_hex)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_LG))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(self.title),
                    )
                    .children(self.header_badges),
            )
            .child(header_right);

        let has_footer = self.footer_left.is_some() || self.footer_right.is_some();
        let footer_el = has_footer.then(|| {
            action_bar(tokens)
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .child(self.footer_left.unwrap_or_else(|| div().into_any_element()))
                .child(
                    self.footer_right
                        .unwrap_or_else(|| div().into_any_element()),
                )
        });

        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let clamped_w = clamp_modal_width(self.width, vp_w);
        let clamped_h = self.height.map(|h| clamp_modal_height(h, vp_h));
        let clamped_max_h = self
            .max_height
            .map(|mh| clamp_modal_height(mh, vp_h))
            .or_else(|| (vp_h.is_finite() && vp_h > 0.0).then(|| clamp_modal_height(vp_h, vp_h)));

        let card = div()
            .id(SharedString::from(format!("{id}-card")))
            .w(px(clamped_w))
            .min_w_0()
            .max_w_full()
            .when_some(clamped_h, |d, h| d.h(px(h)))
            .when_some(clamped_max_h, |d, mh| d.max_h(px(mh)))
            .rounded(ThemeTokens::radius_lg())
            .bg(ThemeTokens::color(tokens.surface_raised))
            .border_1()
            .border_color(card_border)
            .shadow(tokens.popover_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .when_some(self.top_rail_color, |d, rail_hex| {
                d.child(
                    div()
                        .w_full()
                        .h(px(3.0))
                        .flex_shrink_0()
                        .bg(ThemeTokens::color(rail_hex)),
                )
            })
            .child(header)
            .when_some(self.banner, |d, b| d.child(b))
            .when_some(self.body, |d, body| d.child(body))
            .when_some(footer_el, |d, f| d.child(f));

        let host = GuardedOverlayHost {
            id: id.clone(),
            focus_handle: self.focus_handle,
            dismissible,
            on_close: close_host,
            justify_end: false,
            scrim: tokens.overlay_scrim(),
            child: animate_modal_card(SharedString::from(format!("{id}-anim")), card)
                .into_any_element(),
        };
        window_overlay(window, self.priority, host)
    }
}

/// Single-track `window_overlay` right-docked slide-over drawer shell enforcing ZQL's unified
/// geometry:
/// - Flush right-edge panel (`h_full`, `border_l_1`, `popover_shadow`, `125ms` `animate_drawer_panel`)
/// - `PAGE_HEADER_HEIGHT` (`52px`) single-row header + flexible body + optional `52px` sticky footer
/// - Backdrop click & `Esc` / `CloseModal` dismissal (gated by `dismissible`)
pub struct DrawerShell {
    id: SharedString,
    priority: usize,
    width: f32,
    icon: IconName,
    icon_color: Option<u32>,
    title: SharedString,
    header_badges: Vec<AnyElement>,
    header_trailing: Vec<AnyElement>,
    body: Option<AnyElement>,
    footer_left: Option<AnyElement>,
    footer_right: Option<AnyElement>,
    focus_handle: Option<FocusHandle>,
    on_close: Option<OverlayCloseCallback>,
    dismissible: bool,
    locale: Option<Locale>,
}

impl DrawerShell {
    pub fn new(
        id: impl Into<SharedString>,
        icon: IconName,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            priority: OVERLAY_WORKSPACE_PRIORITY,
            width: DRAWER_FORM_WIDTH,
            icon,
            icon_color: None,
            title: title.into(),
            header_badges: Vec::new(),
            header_trailing: Vec::new(),
            body: None,
            footer_left: None,
            footer_right: None,
            focus_handle: None,
            on_close: None,
            dismissible: true,
            locale: None,
        }
    }

    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn icon_color(mut self, hex: u32) -> Self {
        self.icon_color = Some(hex);
        self
    }

    pub fn header_badge(mut self, badge: impl IntoElement) -> Self {
        self.header_badges.push(badge.into_any_element());
        self
    }

    pub fn header_trailing(mut self, el: impl IntoElement) -> Self {
        self.header_trailing.push(el.into_any_element());
        self
    }

    pub fn body(mut self, el: impl IntoElement) -> Self {
        self.body = Some(el.into_any_element());
        self
    }

    pub fn footer(mut self, left: Option<AnyElement>, right: Option<AnyElement>) -> Self {
        self.footer_left = left;
        self.footer_right = right;
        self
    }

    pub fn focus_handle(mut self, focus_handle: FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle);
        self
    }

    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    pub fn on_close(mut self, on_close: OverlayCloseCallback) -> Self {
        self.on_close = Some(on_close);
        self
    }

    pub fn locale(mut self, locale: Locale) -> Self {
        self.locale = Some(locale);
        self
    }

    pub fn render(self, window: &Window, tokens: &ThemeTokens) -> Deferred {
        let id = self.id;
        let locale = self.locale.unwrap_or_else(current_locale);
        let dismissible = self.dismissible;
        let close_host = self.on_close.clone();
        let close_btn = self.on_close;

        let icon_hex = self.icon_color.unwrap_or(tokens.primary);

        let mut header_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .flex_shrink_0()
            .children(self.header_trailing);
        if let Some(cb) = close_btn {
            header_right = header_right.child(
                zql_icon_button(
                    SharedString::from(format!("{id}-close-x")),
                    ComponentIconName::Close,
                )
                .disabled(!dismissible)
                .tooltip(ModalMsg::CloseEscTooltip.get(locale))
                .on_click(move |_, window, cx| {
                    if dismissible {
                        cb(window, cx);
                    }
                }),
            );
        }

        let header = div()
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
                        Icon::new(self.icon)
                            .size(px(ICON_MD))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(icon_hex)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_LG))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(self.title),
                    )
                    .children(self.header_badges),
            )
            .child(header_right);

        let has_footer = self.footer_left.is_some() || self.footer_right.is_some();
        let footer_el = has_footer.then(|| {
            action_bar(tokens)
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .child(self.footer_left.unwrap_or_else(|| div().into_any_element()))
                .child(
                    self.footer_right
                        .unwrap_or_else(|| div().into_any_element()),
                )
        });

        let vp_w: f32 = window.viewport_size().width.into();
        let clamped_w = clamp_drawer_width(self.width, vp_w);

        let panel = div()
            .id(SharedString::from(format!("{id}-drawer")))
            .w(px(clamped_w))
            .min_w_0()
            .max_w_full()
            .h_full()
            .bg(ThemeTokens::color(tokens.surface_raised))
            .border_l_1()
            .border_color(ThemeTokens::color(tokens.border))
            .shadow(tokens.popover_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(header)
            .when_some(self.body, |d, body| d.child(body))
            .when_some(footer_el, |d, f| d.child(f));

        let host = GuardedOverlayHost {
            id: id.clone(),
            focus_handle: self.focus_handle,
            dismissible,
            on_close: close_host,
            justify_end: true,
            scrim: tokens.overlay_scrim(),
            child: animate_drawer_panel(SharedString::from(format!("{id}-anim")), panel)
                .into_any_element(),
        };
        window_overlay(window, self.priority, host)
    }
}

// ============================================================================
// Shared Business Modal Foundation #1: Data / Query Export Modal
// ============================================================================

/// Callback invoked when the CSV UTF-8 BOM [`Switch`] toggles inside [`render_export_modal`].
pub type ExportBoolToggleCallback = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// Callback invoked when the primary export action button is clicked.
pub type ExportConfirmCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Declarative specification for the shared Export Modal consumed by both `zql-ui-sql`
/// (`SqlExportModal`) and `zql-ui-table` (`TableWorkspaceView` export modal).
pub struct ExportModalSpec {
    pub id: SharedString,
    pub title: SharedString,
    pub format_label: SharedString,
    pub format_control: AnyElement,
    /// Optional right-column control paired with `format_control` in a 2-column `form_row`
    /// (e.g. SQL export scope or Table max-rows input).
    pub secondary_field: Option<(SharedString, AnyElement, Option<SharedString>)>,
    /// Show the unified `Switch`-backed CSV UTF-8 BOM toggle row.
    pub show_csv_bom: bool,
    pub csv_bom: bool,
    pub on_toggle_csv_bom: Option<ExportBoolToggleCallback>,
    /// Additional form rows (e.g. target SQL table name or output path picker).
    pub extra_fields: Vec<AnyElement>,
    pub status_message: Option<SharedString>,
    pub error_message: Option<SharedString>,
    pub footer_hint: Option<SharedString>,
    pub confirm_label: SharedString,
    pub exporting: bool,
    pub can_export: bool,
    pub focus_handle: Option<FocusHandle>,
    pub on_close: OverlayCloseCallback,
    pub on_confirm: ExportConfirmCallback,
}

/// Render the canonical Export Modal on top of [`ModalShell`] in the requested [`Locale`],
/// unifying layout, 2-column form grid, `gpui-kit` `Switch` for CSV UTF-8 BOM, inline feedback
/// banners, and 52px sticky footer.
pub fn render_export_modal_for(
    spec: ExportModalSpec,
    locale: Locale,
    window: &Window,
    tokens: &ThemeTokens,
) -> Deferred {
    let id = spec.id;
    let exporting = spec.exporting;
    let can_export = spec.can_export && !exporting;
    let close_cancel = spec.on_close.clone();

    let top_row = match spec.secondary_field {
        Some((sec_label, sec_control, sec_hint)) => form_row()
            .child(labeled_field(
                spec.format_label,
                spec.format_control,
                None,
                tokens,
            ))
            .child(labeled_field(sec_label, sec_control, sec_hint, tokens)),
        None => form_row().child(labeled_field(
            spec.format_label,
            spec.format_control,
            None,
            tokens,
        )),
    };

    let mut body = div()
        .p(px(SPACE_XL))
        .flex()
        .flex_col()
        .gap(px(SPACE_LG))
        .child(top_row);

    if spec.show_csv_bom {
        let on_toggle = spec.on_toggle_csv_bom;
        let bom_switch = Switch::new(SharedString::from(format!("{id}-csv-bom-switch")))
            .checked(spec.csv_bom)
            .disabled(exporting)
            .on_change(move |checked, window, cx| {
                if let Some(ref cb) = on_toggle {
                    cb(*checked, window, cx);
                }
            });
        body = body.child(
            div()
                .w_full()
                .min_w_0()
                .min_h(px(CONTROL_MD))
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2XS))
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(ModalMsg::ExportCsvBomTitle.get(locale)),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child(ModalMsg::ExportCsvBomHint.get(locale)),
                        ),
                )
                .child(div().flex_shrink_0().child(bom_switch)),
        );
    }

    for extra in spec.extra_fields {
        body = body.child(extra);
    }
    if let Some(msg) = spec.status_message {
        body = body.child(inline_feedback_banner(true, msg, tokens));
    }
    if let Some(err) = spec.error_message {
        body = body.child(inline_feedback_banner(false, err, tokens));
    }

    let footer_left = spec.footer_hint.map(|hint| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_SM))
            .text_color(ThemeTokens::color(tokens.text_muted))
            .child(hint)
            .into_any_element()
    });
    let on_confirm = spec.on_confirm;
    let footer_right = div()
        .flex()
        .items_center()
        .gap(px(SPACE_MD))
        .child(
            Button::new(SharedString::from(format!("{id}-cancel")))
                .ghost()
                .label(ModalMsg::CancelButton.get(locale))
                .disabled(exporting)
                .on_click(move |_, window, cx| close_cancel(window, cx)),
        )
        .child(
            Button::new(SharedString::from(format!("{id}-confirm")))
                .primary()
                .icon(IconName::Download)
                .label(spec.confirm_label)
                .loading(exporting)
                .disabled(!can_export)
                .on_click(move |ev, window, cx| on_confirm(ev, window, cx)),
        )
        .into_any_element();

    let mut shell = ModalShell::new(id, IconName::Download, spec.title)
        .locale(locale)
        .width(MODAL_FORM_WIDTH)
        .dismissible(!exporting)
        .body(body)
        .footer(footer_left, Some(footer_right))
        .on_close(spec.on_close);

    if let Some(fh) = spec.focus_handle {
        shell = shell.focus_handle(fh);
    }
    shell.render(window, tokens)
}

/// Render the canonical Export Modal on top of [`ModalShell`] using [`current_locale`].
pub fn render_export_modal(
    spec: ExportModalSpec,
    window: &Window,
    tokens: &ThemeTokens,
) -> Deferred {
    render_export_modal_for(spec, current_locale(), window, tokens)
}

// ============================================================================
// Shared Business Modal Foundation #2: Optimistic Concurrency 3-Way Conflict Modal
// ============================================================================

/// Three-way optimistic concurrency classification for a single column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictColumnKind {
    Unchanged,
    MineOnly,
    RemoteOnly,
    TrueConflict,
}

/// Classify a column in a three-way optimistic concurrency diff (`original` vs `mine` vs `latest`).
pub fn classify_conflict_column(
    original: &CellValue,
    mine: &CellValue,
    latest: Option<&CellValue>,
) -> ConflictColumnKind {
    let mine_changed = mine != original;
    let Some(latest_val) = latest else {
        return if mine_changed {
            ConflictColumnKind::TrueConflict
        } else {
            ConflictColumnKind::RemoteOnly
        };
    };
    let remote_changed = latest_val != original;
    match (mine_changed, remote_changed) {
        (false, false) => ConflictColumnKind::Unchanged,
        (true, false) => ConflictColumnKind::MineOnly,
        (false, true) => ConflictColumnKind::RemoteOnly,
        (true, true) => {
            if mine == latest_val {
                ConflictColumnKind::Unchanged
            } else {
                ConflictColumnKind::TrueConflict
            }
        }
    }
}

/// Pre-formatted cell display payload for [`ConflictColumnRow`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictCellDisplay {
    pub is_null: bool,
    pub text: SharedString,
}

impl ConflictCellDisplay {
    pub fn null() -> Self {
        Self {
            is_null: true,
            text: SharedString::from("NULL"),
        }
    }

    pub fn text(value: impl Into<SharedString>) -> Self {
        Self {
            is_null: false,
            text: value.into(),
        }
    }

    pub fn from_cell_value(
        value: &CellValue,
        formatter: impl FnOnce(&CellValue) -> String,
    ) -> Self {
        if value.is_null() {
            Self::null()
        } else {
            Self::text(formatter(value))
        }
    }
}

/// One column row inside [`ConflictModalSpec`].
#[derive(Clone, Debug)]
pub struct ConflictColumnRow {
    pub column: SharedString,
    pub kind: ConflictColumnKind,
    pub original: ConflictCellDisplay,
    pub mine: ConflictCellDisplay,
    pub latest: Option<ConflictCellDisplay>,
}

/// Declarative specification for the shared 3-way Optimistic Concurrency Conflict Modal consumed
/// by both `zql-ui-sql` (`ResultGridView`) and `zql-ui-table` (`EditableTableView`).
pub struct ConflictModalSpec {
    pub id: SharedString,
    pub title: SharedString,
    pub message: SharedString,
    pub deleted_remotely: bool,
    pub rows: Vec<ConflictColumnRow>,
    pub focus_handle: FocusHandle,
    pub on_cancel: OverlayCloseCallback,
    pub footer_actions: Vec<AnyElement>,
}

fn render_conflict_cell_val(
    val: &ConflictCellDisplay,
    fg: u32,
    tokens: &ThemeTokens,
) -> AnyElement {
    if val.is_null {
        null_pill(false, tokens).into_any_element()
    } else {
        div()
            .min_w_0()
            .truncate()
            .font_family(active_mono_font())
            .text_color(ThemeTokens::color(fg))
            .child(val.text.clone())
            .into_any_element()
    }
}

/// Render the canonical 3-way Optimistic Concurrency Conflict Modal on top of [`ModalShell`]
/// in the requested [`Locale`].
pub fn render_conflict_modal_for(
    spec: ConflictModalSpec,
    locale: Locale,
    window: &Window,
    tokens: &ThemeTokens,
) -> Deferred {
    let id = spec.id;
    let deleted_remotely = spec.deleted_remotely;
    let accent = if deleted_remotely {
        tokens.danger
    } else {
        tokens.warning
    };

    let diff_rows = spec.rows.into_iter().map(|entry| {
        let is_true_conflict = entry.kind == ConflictColumnKind::TrueConflict;

        let mine_box = {
            let mut b = div()
                .flex_1()
                .min_w_0()
                .px(px(SPACE_SM))
                .py(px(SPACE_2XS))
                .rounded(ThemeTokens::radius_xs())
                .overflow_hidden()
                .flex()
                .items_center();
            match entry.kind {
                ConflictColumnKind::TrueConflict => {
                    b = b
                        .bg(ThemeTokens::color(tokens.primary_soft))
                        .border_1()
                        .border_color(ThemeTokens::color_alpha(tokens.primary, 0.36))
                        .child(render_conflict_cell_val(
                            &entry.mine,
                            tokens.primary,
                            tokens,
                        ));
                }
                ConflictColumnKind::MineOnly => {
                    b = b.bg(ThemeTokens::color(tokens.diff_add_bg)).child(
                        render_conflict_cell_val(&entry.mine, tokens.success, tokens),
                    );
                }
                _ => {
                    b = b.child(render_conflict_cell_val(
                        &entry.mine,
                        tokens.text_secondary,
                        tokens,
                    ));
                }
            }
            b
        };

        let latest_box = {
            let mut b = div()
                .flex_1()
                .min_w_0()
                .px(px(SPACE_SM))
                .py(px(SPACE_2XS))
                .rounded(ThemeTokens::radius_xs())
                .overflow_hidden()
                .flex()
                .items_center();
            if deleted_remotely {
                b = b.bg(ThemeTokens::color(tokens.diff_del_bg)).child(
                    div()
                        .truncate()
                        .text_color(ThemeTokens::color(tokens.danger))
                        .child(ModalMsg::ConflictDeletedRemotely.get(locale)),
                );
            } else {
                let latest_val = entry.latest.unwrap_or_else(ConflictCellDisplay::null);
                match entry.kind {
                    ConflictColumnKind::TrueConflict => {
                        b = b
                            .bg(ThemeTokens::color(tokens.diff_del_bg))
                            .border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.36))
                            .child(render_conflict_cell_val(&latest_val, tokens.danger, tokens));
                    }
                    ConflictColumnKind::RemoteOnly => {
                        b = b.bg(ThemeTokens::color_alpha(tokens.warning, 0.14)).child(
                            render_conflict_cell_val(&latest_val, tokens.warning, tokens),
                        );
                    }
                    _ => {
                        b = b.child(render_conflict_cell_val(
                            &latest_val,
                            tokens.text_secondary,
                            tokens,
                        ));
                    }
                }
            }
            b
        };

        let mut row = div()
            .relative()
            .w_full()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .when(is_true_conflict, |d| {
                d.bg(ThemeTokens::color_alpha(tokens.danger, 0.05))
            })
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .text_size(px(FONT_SM));

        if is_true_conflict {
            row = row.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.0))
                    .bg(ThemeTokens::color(tokens.danger)),
            );
        }

        row.child(
            div()
                .w(px(140.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .overflow_hidden()
                .child(
                    div()
                        .min_w_0()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text))
                        .truncate()
                        .child(entry.column),
                )
                .when(is_true_conflict, |d| {
                    d.child(tinted_badge(
                        ModalMsg::ConflictBadge.get(locale),
                        tokens.danger,
                        tokens,
                    ))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(SPACE_SM))
                .overflow_hidden()
                .flex()
                .items_center()
                .child(render_conflict_cell_val(
                    &entry.original,
                    tokens.text_secondary,
                    tokens,
                )),
        )
        .child(mine_box)
        .child(latest_box)
    });

    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_shrink_0()
                .px(px(SPACE_XL))
                .py(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(spec.message),
        )
        .child(
            div()
                .flex_shrink_0()
                .mx(px(SPACE_XL))
                .h(px(ROW_MENU))
                .px(px(SPACE_LG))
                .rounded_t(ThemeTokens::radius_md())
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .child(ModalMsg::ConflictColName.get(locale)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .overflow_hidden()
                        .child(pill_badge(
                            "BASE",
                            tokens.text_secondary,
                            tokens.surface_inset,
                        ))
                        .child(ModalMsg::ConflictColOriginal.get(locale)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .overflow_hidden()
                        .child(tinted_badge("MINE", tokens.primary, tokens))
                        .child(ModalMsg::ConflictColMine.get(locale)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .overflow_hidden()
                        .child(tinted_badge(
                            if deleted_remotely {
                                "DELETED"
                            } else {
                                "LATEST"
                            },
                            accent,
                            tokens,
                        ))
                        .child(ModalMsg::ConflictColLatest.get(locale)),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id}-diff-scroll")))
                .mx(px(SPACE_XL))
                .mb(px(SPACE_LG))
                .flex_1()
                .min_h_0()
                .max_h(px(340.0))
                .border_x_1()
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .rounded_b(ThemeTokens::radius_md())
                .overflow_y_scrollbar()
                .child(div().flex().flex_col().children(diff_rows)),
        );

    let cancel_left = spec.on_cancel.clone();
    let footer_left = Button::new(SharedString::from(format!("{id}-cancel")))
        .ghost()
        .label(ModalMsg::CancelButton.get(locale))
        .on_click(move |_, window, cx| cancel_left(window, cx))
        .into_any_element();
    let footer_right = div()
        .flex()
        .items_center()
        .gap(px(SPACE_MD))
        .children(spec.footer_actions)
        .into_any_element();

    ModalShell::new(id, IconName::TriangleAlert, spec.title)
        .locale(locale)
        .width(MODAL_WIDE_WIDTH)
        .max_height(620.0)
        .top_rail(accent)
        .icon_color(accent)
        .focus_handle(spec.focus_handle)
        .body(body)
        .footer(Some(footer_left), Some(footer_right))
        .on_close(spec.on_cancel)
        .render(window, tokens)
}

/// Render the canonical 3-way Optimistic Concurrency Conflict Modal on top of [`ModalShell`]
/// using [`current_locale`].
pub fn render_conflict_modal(
    spec: ConflictModalSpec,
    window: &Window,
    tokens: &ThemeTokens,
) -> Deferred {
    render_conflict_modal_for(spec, current_locale(), window, tokens)
}
