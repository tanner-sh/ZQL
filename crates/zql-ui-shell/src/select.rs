//! Unified dual-track dropdown selection infrastructure for ZQL UI crates:
//!
//! - **Track A (32px forms & searchable long lists)**: [`SelectTone`], [`PlainSelectItem`],
//!   [`ToneSelectItem`], and [`styled_form_select`] built on `gpui-kit` `Select` / `SelectState`.
//! - **Track B (24px compact toolbars, dynamic rows & modals)**: declarative stateless
//!   [`DropdownSelect`] / [`DropdownOption`] / [`DropdownTone`] / [`DropdownSize`] built on
//!   `Button::outline().dropdown_caret(true).dropdown_menu_with_anchor(...)`.

use crate::{
    i18n::ShellMsg,
    layout::control_well_bg,
    primitives::matched_text,
    theme::{
        CONTROL_MD, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_SM, SPACE_2XS, SPACE_SM, SPACE_XS,
        ThemeMode, ThemeTokens,
    },
};
use gpui_kit::{
    Anchor, AnyElement, App, ElementId, Entity, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _, Theme,
        button::Button,
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        searchable_list::{SearchableListDelegate, SearchableListItem},
        select::{Select, SelectState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::rc::Rc;
use zql_core::i18n::{Locale, current_locale};

const DEFAULT_DROPDOWN_MENU_MIN_W: f32 = 184.0;
const DEFAULT_DROPDOWN_MENU_MAX_H: f32 = 320.0;
const AUTO_SCROLL_ITEM_THRESHOLD: usize = 10;

fn tokens_from_app(cx: &App) -> ThemeTokens {
    let mode = if Theme::global(cx).mode.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    ThemeTokens::for_mode(mode)
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle_lower)
}

// ============================================================================
// Track A: Form 32px / Searchable Long List (`gpui-kit` `Select`)
// ============================================================================

/// Semantic tone for [`ToneSelectItem`] rows and trigger display titles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectTone {
    /// Neutral foreground (`tokens.text`).
    #[default]
    Normal,
    /// Brand accent foreground (`tokens.primary`).
    Accent,
    /// Production / destructive warning tone (leading danger dot + `tokens.danger` foreground).
    Danger,
    /// Custom semantic tone with a leading colored status dot + calibrated foreground.
    SemanticDot(u32),
}

/// Shared plain-text [`SearchableListItem`] for standard enum and list `gpui-kit` `Select` controls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainSelectItem<T: Clone + PartialEq + 'static> {
    pub value: T,
    pub label: SharedString,
    pub disabled: bool,
}

impl<T: Clone + PartialEq + 'static> PlainSelectItem<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl<T: Clone + PartialEq + 'static> SearchableListItem for PlainSelectItem<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        contains_ci(&self.label, &q)
    }

    fn disabled(&self) -> bool {
        self.disabled
    }
}

/// Rich semantic [`SearchableListItem`] supporting optional leading status dot, icon, subtitle,
/// disabled state, and `PROD` / `Danger` warning highlights in both dropdown rows and trigger text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToneSelectItem<T: Clone + PartialEq + 'static> {
    pub value: T,
    pub label: SharedString,
    pub subtitle: Option<SharedString>,
    pub icon: Option<IconName>,
    pub tone: SelectTone,
    pub disabled: bool,
}

impl<T: Clone + PartialEq + 'static> ToneSelectItem<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            subtitle: None,
            icon: None,
            tone: SelectTone::Normal,
            disabled: false,
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn subtitle_opt(mut self, subtitle: Option<SharedString>) -> Self {
        self.subtitle = subtitle;
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn icon_opt(mut self, icon: Option<IconName>) -> Self {
        self.icon = icon;
        self
    }

    pub fn tone(mut self, tone: SelectTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn render_row(&self, query: Option<&str>, cx: &App) -> gpui_kit::Div {
        let tokens = tokens_from_app(cx);
        let (dot_hex, fg_hex, semibold) = resolve_select_tone(self.tone, &tokens);
        let fg = if self.disabled {
            ThemeTokens::color(tokens.text_disabled)
        } else {
            ThemeTokens::color(fg_hex)
        };
        let label_el: AnyElement = match query.map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) if !self.disabled => {
                matched_text(&self.label, q, fg_hex, &tokens, FONT_MD, semibold).into_any_element()
            }
            _ => div()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .text_size(px(FONT_MD))
                .when(semibold, |d| d.font_weight(gpui_kit::FontWeight::SEMIBOLD))
                .text_color(fg)
                .child(self.label.clone())
                .into_any_element(),
        };

        let mut row = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_SM));

        if let Some(dot) = dot_hex {
            let dot_color = if self.disabled {
                ThemeTokens::color(tokens.text_disabled)
            } else {
                ThemeTokens::color(dot)
            };
            row = row.child(
                div()
                    .size(px(6.0))
                    .rounded(px(99.0))
                    .bg(dot_color)
                    .flex_shrink_0(),
            );
        }
        if let Some(ic) = self.icon {
            row = row.child(Icon::new(ic).size(px(ICON_SM)).flex_shrink_0().text_color(
                if self.tone == SelectTone::Normal && !self.disabled {
                    ThemeTokens::color(tokens.text_secondary)
                } else {
                    fg
                },
            ));
        }
        row = row.child(label_el);
        if let Some(ref sub) = self.subtitle
            && !sub.is_empty()
        {
            row = row.child(
                div()
                    .min_w_0()
                    .flex_shrink(1.0)
                    .overflow_hidden()
                    .truncate()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(sub.clone()),
            );
        }
        row
    }
}

fn resolve_select_tone(tone: SelectTone, tokens: &ThemeTokens) -> (Option<u32>, u32, bool) {
    match tone {
        SelectTone::Normal => (None, tokens.text, false),
        SelectTone::Accent => (None, tokens.primary, true),
        SelectTone::Danger => (Some(tokens.danger), tokens.danger, true),
        SelectTone::SemanticDot(hex) => (Some(hex), hex, hex == tokens.danger),
    }
}

#[derive(IntoElement)]
struct ToneSelectDisplayTitle {
    label: SharedString,
    icon: Option<IconName>,
    tone: SelectTone,
    disabled: bool,
}

impl RenderOnce for ToneSelectDisplayTitle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = tokens_from_app(cx);
        let (dot_hex, _fg_hex, semibold) = resolve_select_tone(self.tone, &tokens);
        let fg = if self.disabled {
            ThemeTokens::color(tokens.text_disabled)
        } else {
            match self.tone {
                SelectTone::SemanticDot(hex) => tokens.badge_tint(hex).0,
                SelectTone::Danger => tokens.badge_tint(tokens.danger).0,
                SelectTone::Accent => tokens.badge_tint(tokens.primary).0,
                SelectTone::Normal => ThemeTokens::color(tokens.text),
            }
        };

        let mut row = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_XS));

        if let Some(dot) = dot_hex {
            row = row.child(
                div()
                    .size(px(5.5))
                    .rounded(px(99.0))
                    .bg(if self.disabled {
                        ThemeTokens::color(tokens.text_disabled)
                    } else {
                        ThemeTokens::color(dot)
                    })
                    .flex_shrink_0(),
            );
        }
        if let Some(ic) = self.icon {
            row = row.child(Icon::new(ic).size(px(ICON_SM)).flex_shrink_0().text_color(
                if self.tone == SelectTone::Normal && !self.disabled {
                    ThemeTokens::color(tokens.text_secondary)
                } else {
                    fg
                },
            ));
        }
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .when(semibold, |d| d.font_weight(gpui_kit::FontWeight::SEMIBOLD))
                .text_color(fg)
                .child(self.label),
        )
    }
}

impl<T: Clone + PartialEq + 'static> SearchableListItem for ToneSelectItem<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn display_title(&self) -> Option<AnyElement> {
        if self.tone == SelectTone::Normal && self.icon.is_none() {
            return None;
        }
        Some(
            ToneSelectDisplayTitle {
                label: self.label.clone(),
                icon: self.icon,
                tone: self.tone,
                disabled: self.disabled,
            }
            .into_any_element(),
        )
    }

    fn render(&self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.render_row(None, cx)
    }

    fn render_highlighted(
        &self,
        query: &str,
        _window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        self.render_row(Some(query), cx)
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        contains_ci(&self.label, &q)
            || self
                .subtitle
                .as_deref()
                .is_some_and(|sub| contains_ci(sub, &q))
    }

    fn disabled(&self) -> bool {
        self.disabled
    }
}

/// Canonical 32px form [`Select`] helper enforcing ZQL visual contract:
/// - Stretches to parent slot width (`w_full`), inheriting `Length::Auto` menu width (equal to trigger,
///   never hardcoding a narrow `menu_width`).
/// - Applies recessed `control_well_bg(tokens)` in dark mode.
/// - When `danger_selected` is `true` (e.g. `PROD` environment or destructive strategy), highlights
///   the trigger with a calibrated danger border, subtle rose tint, and danger foreground.
pub fn styled_form_select<D>(
    state: &Entity<SelectState<D>>,
    tokens: &ThemeTokens,
    danger_selected: bool,
) -> Select<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    let (danger_fg, danger_bg, danger_border) = tokens.badge_tint(tokens.danger);
    let dark_danger_bg = ThemeTokens::blend_over(tokens.danger, 0.14, tokens.surface_inset);
    Select::new(state)
        .w_full()
        .when(danger_selected, |s| {
            s.bg(if tokens.mode.is_dark() {
                dark_danger_bg
            } else {
                danger_bg
            })
            .border_color(danger_border)
            .text_color(danger_fg)
        })
        .when(!danger_selected && tokens.mode.is_dark(), |s| {
            s.bg(control_well_bg(tokens))
        })
}

/// Borderless variant of [`styled_form_select`] for System Settings rows: right-aligned value text
/// followed by an up/down chevron. The kit still paints its `ring` border while the control is
/// focused or open (that border is applied after caller styles), so keyboard focus stays visible.
pub fn styled_plain_select<D>(state: &Entity<SelectState<D>>, tokens: &ThemeTokens) -> Select<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    Select::new(state)
        .w_full()
        .pr(px(SPACE_XS))
        .icon(IconName::ChevronsUpDown)
        .bg(ThemeTokens::transparent())
        .border_color(ThemeTokens::transparent())
        .text_color(ThemeTokens::color(tokens.text_secondary))
        .text_right()
}

/// Fixed-width slot for [`styled_plain_select`]; the negative right margin cancels the trigger's
/// own right padding so its chevron lines up with switches and buttons in the same column.
pub fn plain_select_slot(select: impl IntoElement) -> AnyElement {
    div()
        .w(px(220.0))
        .mr(px(-SPACE_XS))
        .child(select)
        .into_any_element()
}

// ============================================================================
// Track B: 24px Compact Toolbars / Dynamic Rows / Modal Dropdowns
// ============================================================================

/// Height tier for [`DropdownSelect`], aligned with ZQL's two canonical control heights
/// (`CONTROL_SM = 24px` for toolbars/dynamic rows, `CONTROL_MD = 32px` for forms).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DropdownSize {
    /// Toolbar / inline height (`CONTROL_SM = 24px`, `FONT_SM = 13px`).
    #[default]
    Sm,
    /// Form height (`CONTROL_MD = 32px`, `FONT_MD = 14px`).
    Md,
}

/// Semantic tone for a [`DropdownOption`] inside [`DropdownSelect`], isomorphic to [`crate::SegmentedTone`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DropdownTone {
    /// Neutral foreground and default outline trigger.
    #[default]
    Normal,
    /// Brand accent foreground (`tokens.primary`).
    Accent,
    /// Production / destructive choice (highlighted in danger red on both menu item and selected trigger).
    Danger,
    /// Leading semantic status dot + calibrated tint (e.g. `DEV` / `TEST` / `PROD` environments).
    SemanticDot(u32),
    /// Tinted semantic foreground without leading dot (e.g. SQL `AND`/`OR`, `ASC`/`DESC`).
    Tinted(u32),
}

/// Callback invoked when a [`DropdownOption`] is selected.
pub type DropdownSelectCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Declarative option entry inside [`DropdownSelect`].
pub struct DropdownOption {
    pub id: SharedString,
    pub label: SharedString,
    pub subtitle: Option<SharedString>,
    pub icon: Option<IconName>,
    pub selected: bool,
    pub tone: DropdownTone,
    pub disabled: bool,
    pub on_select: Option<DropdownSelectCallback>,
}

impl DropdownOption {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            subtitle: None,
            icon: None,
            selected: false,
            tone: DropdownTone::Normal,
            disabled: false,
            on_select: None,
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn tone(mut self, tone: DropdownTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

/// Declarative stateless dropdown menu selector isomorphic to [`crate::SegmentedControl`].
///
/// Built on `Button::outline().dropdown_caret(true).dropdown_menu_with_anchor(...)` and wrapped
/// in `div().min_w_0().when(full_width, |d| d.w_full())` so callers can safely place it in flex
/// rows, dynamic filter/condition rows, and modals without `DropdownMenuPopover`'s missing `Styled`
/// implementation breaking width stretch or text truncation.
#[derive(IntoElement)]
pub struct DropdownSelect {
    id: ElementId,
    size: DropdownSize,
    full_width: bool,
    menu_min_width: f32,
    menu_max_height: Option<f32>,
    anchor: Anchor,
    scrollable: bool,
    disabled: bool,
    placeholder: Option<SharedString>,
    empty_label: Option<SharedString>,
    tooltip: Option<SharedString>,
    locale: Option<Locale>,
    items: Vec<DropdownOption>,
}

impl DropdownSelect {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: DropdownSize::Sm,
            full_width: false,
            menu_min_width: DEFAULT_DROPDOWN_MENU_MIN_W,
            menu_max_height: None,
            anchor: Anchor::TopLeft,
            scrollable: false,
            disabled: false,
            placeholder: None,
            empty_label: None,
            tooltip: None,
            locale: None,
            items: Vec::new(),
        }
    }

    /// Toolbar / inline height (`CONTROL_SM = 24px`).
    pub fn sm(mut self) -> Self {
        self.size = DropdownSize::Sm;
        self
    }

    /// Form height (`CONTROL_MD = 32px`).
    pub fn md(mut self) -> Self {
        self.size = DropdownSize::Md;
        self
    }

    pub fn size(mut self, size: DropdownSize) -> Self {
        self.size = size;
        self
    }

    /// Stretch trigger across full parent container width.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// Minimum width of the dropdown menu (clamped to `>= 184px` per ZQL UI contract).
    pub fn menu_min_width(mut self, width: f32) -> Self {
        self.menu_min_width = width.max(DEFAULT_DROPDOWN_MENU_MIN_W);
        self
    }

    /// Optional maximum height for scrollable dropdown menus (defaults to `320px` when scrollable).
    pub fn menu_max_height(mut self, height: f32) -> Self {
        self.menu_max_height = Some(height.max(120.0));
        self
    }

    /// Anchor corner for the dropdown popover (default [`Anchor::TopLeft`]).
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// Enable vertical scrolling inside the popup menu (also auto-enabled when options exceed 10).
    pub fn scrollable(mut self, scrollable: bool) -> Self {
        self.scrollable = scrollable;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    pub fn empty_label(mut self, empty_label: impl Into<SharedString>) -> Self {
        self.empty_label = Some(empty_label.into());
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn locale(mut self, locale: Locale) -> Self {
        self.locale = Some(locale);
        self
    }

    pub fn item(mut self, option: DropdownOption) -> Self {
        self.items.push(option);
        self
    }

    pub fn items(mut self, options: impl IntoIterator<Item = DropdownOption>) -> Self {
        self.items.extend(options);
        self
    }
}

impl RenderOnce for DropdownSelect {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = tokens_from_app(cx);
        let locale = self.locale.unwrap_or_else(current_locale);
        let full_width = self.full_width;
        let menu_min_w = self.menu_min_width.max(DEFAULT_DROPDOWN_MENU_MIN_W);
        let should_scroll = self.scrollable || self.items.len() > AUTO_SCROLL_ITEM_THRESHOLD;
        let menu_max_h = self.menu_max_height.unwrap_or(DEFAULT_DROPDOWN_MENU_MAX_H);
        let empty_label = self
            .empty_label
            .unwrap_or_else(|| SharedString::from(ShellMsg::SelectEmptyOptions.get(locale)));

        let selected_opt = self.items.iter().find(|opt| opt.selected);
        let is_placeholder = selected_opt.is_none();
        let display_label: SharedString = selected_opt
            .map(|opt| opt.label.clone())
            .or(self.placeholder)
            .unwrap_or_else(|| SharedString::from(ShellMsg::SelectPlaceholder.get(locale)));
        let selected_icon = selected_opt.and_then(|opt| opt.icon);
        let selected_tone = selected_opt
            .map(|opt| opt.tone)
            .unwrap_or(DropdownTone::Normal);

        let (height_px, font_sz) = match self.size {
            DropdownSize::Sm => (CONTROL_SM, FONT_SM),
            DropdownSize::Md => (CONTROL_MD, FONT_MD),
        };

        let (dot_hex, trigger_fg, trigger_bg, trigger_border, trigger_semibold) = if is_placeholder
        {
            (
                None,
                ThemeTokens::color(tokens.text_muted),
                tokens.mode.is_dark().then(|| control_well_bg(&tokens)),
                None,
                false,
            )
        } else {
            match selected_tone {
                DropdownTone::Normal => (
                    None,
                    ThemeTokens::color(tokens.text),
                    tokens.mode.is_dark().then(|| control_well_bg(&tokens)),
                    None,
                    false,
                ),
                DropdownTone::Accent => {
                    let (fg, _, border) = tokens.badge_tint(tokens.primary);
                    (
                        None,
                        fg,
                        tokens.mode.is_dark().then(|| control_well_bg(&tokens)),
                        Some(border),
                        true,
                    )
                }
                DropdownTone::Danger => {
                    let (fg, bg, border) = tokens.badge_tint(tokens.danger);
                    let resolved_bg = if tokens.mode.is_dark() {
                        ThemeTokens::blend_over(tokens.danger, 0.14, tokens.surface_inset)
                    } else {
                        bg
                    };
                    (
                        Some(tokens.danger),
                        fg,
                        Some(resolved_bg),
                        Some(border),
                        true,
                    )
                }
                DropdownTone::SemanticDot(hex) => {
                    let (fg, bg, border) = tokens.badge_tint(hex);
                    let is_danger = hex == tokens.danger;
                    let resolved_bg = if is_danger {
                        if tokens.mode.is_dark() {
                            ThemeTokens::blend_over(tokens.danger, 0.14, tokens.surface_inset)
                        } else {
                            bg
                        }
                    } else if tokens.mode.is_dark() {
                        control_well_bg(&tokens)
                    } else {
                        ThemeTokens::color(tokens.surface_raised)
                    };
                    (Some(hex), fg, Some(resolved_bg), Some(border), is_danger)
                }
                DropdownTone::Tinted(hex) => {
                    let (fg, _, border) = tokens.badge_tint(hex);
                    (
                        None,
                        fg,
                        tokens.mode.is_dark().then(|| control_well_bg(&tokens)),
                        Some(border),
                        true,
                    )
                }
            }
        };

        let mut trigger_inner = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_XS));

        if let Some(dot) = dot_hex {
            trigger_inner = trigger_inner.child(
                div()
                    .size(px(5.5))
                    .rounded(px(99.0))
                    .bg(ThemeTokens::color(dot))
                    .flex_shrink_0(),
            );
        }
        if let Some(ic) = selected_icon {
            trigger_inner =
                trigger_inner.child(Icon::new(ic).size(px(ICON_SM)).flex_shrink_0().text_color(
                    if selected_tone == DropdownTone::Normal {
                        ThemeTokens::color(tokens.text_secondary)
                    } else {
                        trigger_fg
                    },
                ));
        }
        trigger_inner = trigger_inner.child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .text_size(px(font_sz))
                .when(trigger_semibold, |d| {
                    d.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                })
                .text_color(trigger_fg)
                .child(display_label.clone()),
        );

        let mut btn = Button::new(self.id)
            .outline()
            .dropdown_caret(true)
            .disabled(self.disabled)
            .h(px(height_px))
            .accessibility_label(display_label)
            .when(self.size == DropdownSize::Sm, |b| b.small())
            .when(full_width, |b| b.w_full())
            .when_some(trigger_bg, |b, bg| b.bg(bg))
            .when_some(trigger_border, |b, border| b.border_color(border))
            .text_color(trigger_fg)
            .child(trigger_inner);

        if let Some(tip) = self.tooltip {
            btn = btn.tooltip(tip);
        }

        let items = Rc::new(self.items);
        let popover =
            btn.dropdown_menu_with_anchor(self.anchor, move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(menu_min_w));
                if should_scroll {
                    menu = menu.max_h(px(menu_max_h)).scrollable(true);
                }
                if items.is_empty() {
                    return menu.item(PopupMenuItem::new(empty_label.clone()).disabled(true));
                }
                for opt in items.iter() {
                    let on_select = opt.on_select.clone();
                    let disabled = opt.disabled;
                    let selected = opt.selected;
                    let has_custom_visual = opt.subtitle.is_some()
                        || matches!(
                            opt.tone,
                            DropdownTone::Accent
                                | DropdownTone::SemanticDot(_)
                                | DropdownTone::Tinted(_)
                        );

                    let mut menu_item = if !has_custom_visual {
                        let mut mi = PopupMenuItem::new(opt.label.clone())
                            .checked(selected)
                            .disabled(disabled);
                        if let Some(ic) = opt.icon {
                            mi = mi.icon(ic);
                        }
                        if opt.tone == DropdownTone::Danger {
                            mi = mi.danger();
                        }
                        mi
                    } else {
                        let lbl = opt.label.clone();
                        let sub = opt.subtitle.clone();
                        let ic = opt.icon;
                        let tone = opt.tone;
                        let a11y = opt.label.clone();
                        PopupMenuItem::element(move |_window, cx| {
                            let t = tokens_from_app(cx);
                            let (item_dot, item_fg, semibold) = match tone {
                                DropdownTone::Normal => (None, ThemeTokens::color(t.text), false),
                                DropdownTone::Accent => (None, t.badge_tint(t.primary).0, true),
                                DropdownTone::Danger => {
                                    (Some(t.danger), t.badge_tint(t.danger).0, true)
                                }
                                DropdownTone::SemanticDot(hex) => {
                                    (Some(hex), t.badge_tint(hex).0, hex == t.danger)
                                }
                                DropdownTone::Tinted(hex) => (None, t.badge_tint(hex).0, true),
                            };
                            let resolved_fg = if disabled {
                                ThemeTokens::color(t.text_disabled)
                            } else {
                                item_fg
                            };
                            let mut content = div()
                                .flex_1()
                                .min_w_0()
                                .py(px(SPACE_2XS))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM));
                            if let Some(dot) = item_dot {
                                content = content.child(
                                    div()
                                        .size(px(6.0))
                                        .rounded(px(99.0))
                                        .bg(if disabled {
                                            ThemeTokens::color(t.text_disabled)
                                        } else {
                                            ThemeTokens::color(dot)
                                        })
                                        .flex_shrink_0(),
                                );
                            }
                            if let Some(icon_name) = ic {
                                content = content.child(
                                    Icon::new(icon_name)
                                        .size(px(ICON_SM))
                                        .flex_shrink_0()
                                        .text_color(if tone == DropdownTone::Normal && !disabled {
                                            ThemeTokens::color(t.text_secondary)
                                        } else {
                                            resolved_fg
                                        }),
                                );
                            }
                            content = content.child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .when(semibold, |d| {
                                        d.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    })
                                    .text_color(resolved_fg)
                                    .child(lbl.clone()),
                            );
                            if let Some(ref sub_text) = sub
                                && !sub_text.is_empty()
                            {
                                content = content.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(t.text_muted))
                                        .child(sub_text.clone()),
                                );
                            }
                            content
                        })
                        .accessibility_label(a11y)
                        .checked(selected)
                        .disabled(disabled)
                    };

                    if !disabled && let Some(cb) = on_select {
                        menu_item = menu_item.on_click(move |_, window, cx| {
                            cb(window, cx);
                        });
                    }
                    menu = menu.item(menu_item);
                }
                menu
            });

        div()
            .min_w_0()
            .when(full_width, |d| d.w_full())
            .child(popover)
    }
}
