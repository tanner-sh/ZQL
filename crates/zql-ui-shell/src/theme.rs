use gpui_kit::{
    App, BoxShadow, Hsla, Pixels, WindowAppearance,
    component::{Theme, ThemeMode as GpuiThemeMode},
    point, px, rgb,
};
use serde::{Deserialize, Serialize};

/// Typography scale (never < 11px for CJK legibility; interactive labels never < `FONT_SM`).
/// `FONT_XS` is reserved for badges and keycaps only; body text uses `FONT_MD`.
pub const FONT_XS: f32 = 11.0;
pub const FONT_SM: f32 = 13.0;
pub const FONT_MD: f32 = 14.0;
pub const FONT_LG: f32 = 15.0;
pub const FONT_XL: f32 = 18.0;
/// SQL editor / DDL / command console monospace size.
pub const FONT_MONO: f32 = 14.0;
/// Result grid & table data cell text.
pub const FONT_GRID: f32 = 13.0;

/// gpui-kit rem base. gpui-kit sizes every built-in component (`Button`, `Input`, `Select`, ...)
/// in rems and `Root` resets `rem_size` to `Theme::font_size` every frame, so this must stay at the
/// kit's design base of 16px: `.small()` => 14px text / 24px height, default => 14px / 32px.
/// Shrinking it (as the old 13px did) silently scales every kit control to 0.8125x (9.75px labels).
pub const REM_BASE: f32 = 16.0;

/// Spacing scale (px): 2 / 4 / 6 / 8 / 12 / 16 / 24.
pub const SPACE_2XS: f32 = 2.0;
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_SM: f32 = 6.0;
pub const SPACE_MD: f32 = 8.0;
pub const SPACE_LG: f32 = 12.0;
pub const SPACE_XL: f32 = 16.0;
pub const SPACE_2XL: f32 = 24.0;

/// Icon scale (px): inline mark / tree & menu & button / toolbar & status bar / empty state.
pub const ICON_XS: f32 = 12.0;
pub const ICON_SM: f32 = 14.0;
pub const ICON_MD: f32 = 16.0;
pub const ICON_LG: f32 = 20.0;

/// Row heights (px): object tree / menu items / command & list rows / two-line list rows.
pub const ROW_TREE: f32 = 26.0;
pub const ROW_MENU: f32 = 30.0;
pub const ROW_LIST: f32 = 36.0;
pub const ROW_LIST_TWO_LINE: f32 = 52.0;
/// Result grid / table data row height.
pub const ROW_GRID: f32 = 28.0;

/// Control heights (px), aligned with gpui-kit at `REM_BASE = 16`:
/// `CONTROL_SM` = toolbar / inline / icon buttons, segmented control, toolbar inputs (`.small()`);
/// `CONTROL_MD` = form inputs, selects and form buttons (kit default size).
pub const CONTROL_SM: f32 = 24.0;
pub const CONTROL_MD: f32 = 32.0;

/// Main-panel tab pill height inside `TAB_STRIP_HEIGHT` (text `FONT_MD`).
pub const TAB_PILL_HEIGHT: f32 = 28.0;
/// Badge / tag height (`FONT_XS` text, sits centred in 26–36px rows next to 14px body text).
pub const BADGE_HEIGHT: f32 = 18.0;
/// Borderless keycap height (`FONT_XS` text).
pub const KBD_HEIGHT: f32 = 20.0;

/// Drawer / panel width tiers (px).
pub const DRAWER_FORM_WIDTH: f32 = 460.0;
pub const DRAWER_BROWSE_WIDTH: f32 = 680.0;
pub const DRAWER_WORKSPACE_WIDTH: f32 = 1100.0;

/// Modal width tiers (px).
pub const MODAL_FORM_WIDTH: f32 = 600.0;
pub const MODAL_WIDE_WIDTH: f32 = 860.0;

/// Winc floating-panel shell dimensions (px).
/// `app_bg` base plate + `SHELL_INSET` gutters + two rounded panels (sidebar / main) + transparent status bar.
pub const SHELL_INSET: f32 = 6.0;
pub const SIDEBAR_HEAD_HEIGHT: f32 = 40.0;
pub const SIDEBAR_CONN_ROW_HEIGHT: f32 = 36.0;
/// Left safe area reserved for macOS traffic lights inside the first panel row.
pub const TRAFFIC_LIGHT_SAFE_WIDTH: f32 = 82.0;
/// macOS traffic-light origin (window coordinates), vertically centred in `SIDEBAR_HEAD_HEIGHT`.
pub const TRAFFIC_LIGHT_X: f32 = SHELL_INSET + 12.0;
pub const TRAFFIC_LIGHT_Y: f32 = SHELL_INSET + 14.0;
/// Equal to `SIDEBAR_HEAD_HEIGHT` so the tab row aligns with the traffic lights when the sidebar is hidden.
pub const TAB_STRIP_HEIGHT: f32 = SIDEBAR_HEAD_HEIGHT;
pub const STATUS_BAR_HEIGHT: f32 = 28.0;
pub const FOOTER_BAR_HEIGHT: f32 = 32.0;
pub const BREADCRUMB_HEIGHT: f32 = 32.0;
/// Inline (narrow-window) workspace toolbar height.
pub const TOOLBAR_HEIGHT: f32 = 36.0;
/// Management page header (title + primary actions) height.
pub const PAGE_HEADER_HEIGHT: f32 = 52.0;
pub const WIDE_DOCK_BREAKPOINT: f32 = 1200.0;
/// Vertical chrome outside the main panel content: top inset + tab strip + status bar.
pub const SHELL_VERTICAL_CHROME: f32 = SHELL_INSET + TAB_STRIP_HEIGHT + STATUS_BAR_HEIGHT;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_pref(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            _ => Self::Light,
        }
    }
}

/// Winc minimalist Light & Dark design tokens (floating-panel shell, neutral grayscale, restrained accent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeTokens {
    pub mode: ThemeMode,
    /// Base plate behind the floating panels (window background, gutters, transparent status bar).
    pub app_bg: u32,
    /// Main panel canvas (SQL editor, data grid, workspaces).
    pub surface: u32,
    /// Sidebar panel canvas (same tone as `surface`; hierarchy comes from the gutter, not tone).
    pub panel: u32,
    /// Elevated popovers, command palette, modals, dropdown menus, segmented-control thumb.
    pub surface_raised: u32,
    /// Secondary strips inside panels (table header, sub-toolbars).
    pub surface_subtle: u32,
    /// Recessed wells (segmented-control trough, inputs).
    pub surface_inset: u32,
    /// Neutral hover state (no blue wash).
    pub surface_hover: u32,
    /// Neutral selected/active state.
    pub surface_active: u32,
    /// Subtle alternating zebra row tint for high-density data grids.
    pub table_stripe: u32,
    /// Borderless keycap fill.
    pub kbd_bg: u32,
    /// Primary 1px hairline separator inside panels.
    pub border: u32,
    /// Emphasized hairline for interactive control frames & focused containers.
    pub border_strong: u32,
    /// Inner hairline (grid lines, list separators, subtle frames).
    pub border_subtle: u32,
    /// Semantic staging & diff row tints (insert / update / delete / diff add / diff del).
    pub row_insert_bg: u32,
    pub row_update_bg: u32,
    pub row_delete_bg: u32,
    pub diff_add_bg: u32,
    pub diff_del_bg: u32,
    /// Primary text and identifiers.
    pub text: u32,
    /// Secondary labels, command names, default icons.
    pub text_secondary: u32,
    /// Muted hints, NULL markers, metadata.
    pub text_muted: u32,
    /// Disabled items, system schemas, line numbers.
    pub text_disabled: u32,
    /// Single restrained brand/focus accent.
    pub primary: u32,
    /// Soft tint reserved for small badges/focus highlights only.
    pub primary_soft: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    /// Object-type icon accents (used sparingly as small icon tints only).
    pub object_view: u32,
    pub object_matview: u32,
    pub object_routine: u32,
    pub object_trigger: u32,
    pub object_sequence: u32,
    pub code_keyword: u32,
    pub code_string: u32,
    pub code_number: u32,
    pub code_comment: u32,
    pub code_operator: u32,
    pub code_function: u32,
    pub code_type: u32,
    /// Colorblind-safe 8-slot Result Chart palette (fixed order — do not reorder).
    pub chart_series: [u32; 8],
}

impl ThemeTokens {
    pub const fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            app_bg: 0xe9eaed,
            surface: 0xfafafc,
            panel: 0xfafafc,
            surface_raised: 0xffffff,
            surface_subtle: 0xf4f4f7,
            surface_inset: 0xefeff1,
            surface_hover: 0xf0f0f3,
            surface_active: 0xe8e8ec,
            table_stripe: 0xf5f5f8,
            kbd_bg: 0xe8e8ea,
            border: 0xe4e4e7,
            border_strong: 0xd4d4d8,
            border_subtle: 0xececef,
            row_insert_bg: 0xecfdf3,
            row_update_bg: 0xfffbeb,
            row_delete_bg: 0xfef2f2,
            diff_add_bg: 0xeafbf0,
            diff_del_bg: 0xfdeeee,
            text: 0x1b1c1f,
            text_secondary: 0x4a4b53,
            text_muted: 0x8b8d90,
            text_disabled: 0xa8aab0,
            primary: 0x2563eb,
            primary_soft: 0xe9effc,
            success: 0x15803d,
            warning: 0xb45309,
            danger: 0xdc2626,
            object_view: 0x2f6fde,
            object_matview: 0x0e8a9c,
            object_routine: 0x7c4fd6,
            object_trigger: 0xd9731a,
            object_sequence: 0x2f9461,
            code_keyword: 0x1d4ed8,
            code_string: 0x15803d,
            code_number: 0xc2410c,
            code_comment: 0x6b7280,
            code_operator: 0x475569,
            code_function: 0x7c3aed,
            code_type: 0xa16207,
            chart_series: [
                0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xe87ba4, 0x008300, 0x4a3aa7, 0xe34948,
            ],
        }
    }

    pub const fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            app_bg: 0x111113,
            surface: 0x1a1a1d,
            panel: 0x1a1a1d,
            surface_raised: 0x232327,
            surface_subtle: 0x1f1f23,
            surface_inset: 0x141416,
            surface_hover: 0x26262b,
            surface_active: 0x2e2e34,
            table_stripe: 0x1d1d21,
            kbd_bg: 0x2a2a2f,
            border: 0x2a2a2f,
            border_strong: 0x3a3a41,
            border_subtle: 0x222226,
            row_insert_bg: 0x13241c,
            row_update_bg: 0x261e12,
            row_delete_bg: 0x281518,
            diff_add_bg: 0x12261e,
            diff_del_bg: 0x2b1519,
            text: 0xe6e6e9,
            text_secondary: 0xb4b5bb,
            text_muted: 0x7c7d84,
            text_disabled: 0x56575d,
            primary: 0x5b9bf8,
            primary_soft: 0x1c2636,
            success: 0x3fb97c,
            warning: 0xe3a042,
            danger: 0xe85d68,
            object_view: 0x6aa1f5,
            object_matview: 0x3fb8c8,
            object_routine: 0xa78bfa,
            object_trigger: 0xf0a050,
            object_sequence: 0x5cc08a,
            code_keyword: 0x7aa2f7,
            code_string: 0x9ece6a,
            code_number: 0xff9e64,
            code_comment: 0x6b7089,
            code_operator: 0x89ddff,
            code_function: 0xbb9af7,
            code_type: 0xe0af68,
            chart_series: [
                0x3987e5, 0xd95926, 0x199e70, 0xc98500, 0xd55181, 0x008300, 0x9085e9, 0xe66767,
            ],
        }
    }

    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
        }
    }

    /// Primary button fill color (WCAG AA >= 4.5:1 against `primary_foreground`).
    pub const fn primary_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x2563eb,
            ThemeMode::Dark => 0x5b9bf8,
        }
    }

    pub const fn primary_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x1d4ed8,
            ThemeMode::Dark => 0x74abfa,
        }
    }

    pub const fn primary_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x1e40af,
            ThemeMode::Dark => 0x4889eb,
        }
    }

    /// High-contrast foreground color paired with `primary` / `primary_button_bg`.
    pub const fn primary_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x0a0e17,
        }
    }

    /// Danger button fill / hover / active / foreground colors (WCAG AA >= 4.5:1).
    pub const fn danger_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xdc2626,
            ThemeMode::Dark => 0xe85d68,
        }
    }

    pub const fn danger_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xb91c1c,
            ThemeMode::Dark => 0xf0757f,
        }
    }

    pub const fn danger_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x991b1b,
            ThemeMode::Dark => 0xd94854,
        }
    }

    pub const fn danger_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x140709,
        }
    }

    pub fn color(hex: u32) -> Hsla {
        rgb(hex).into()
    }

    pub fn color_alpha(hex: u32, alpha: f32) -> Hsla {
        let mut c: Hsla = rgb(hex).into();
        c.a = alpha.clamp(0.0, 1.0);
        c
    }

    /// Corner scale: badges 3 / keycaps & small buttons 4 / inputs, buttons & menu items 6 /
    /// popovers & modals 8 / shell panels 10.
    pub fn radius_xs() -> Pixels {
        px(3.0)
    }

    pub fn radius_sm() -> Pixels {
        px(4.0)
    }

    pub fn radius_md() -> Pixels {
        px(6.0)
    }

    pub fn radius_lg() -> Pixels {
        px(8.0)
    }

    pub fn radius_panel() -> Pixels {
        px(10.0)
    }

    /// Modal / palette backdrop scrim.
    pub fn overlay_scrim(&self) -> Hsla {
        Self::color_alpha(0x000000, if self.mode.is_dark() { 0.45 } else { 0.18 })
    }

    /// Fully transparent color (used for hover/scrim fade states).
    pub fn transparent() -> Hsla {
        Self::color_alpha(0x000000, 0.0)
    }

    /// Floating shell panel elevation: hairline ring + 1px soft drop.
    pub fn panel_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.mode.is_dark();
        vec![
            BoxShadow {
                color: Self::color_alpha(if dark { 0xffffff } else { 0x000000 }, if dark { 0.05 } else { 0.045 }),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: false,
            },
            BoxShadow {
                color: Self::color_alpha(0x000000, if dark { 0.30 } else { 0.04 }),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }

    /// Popover / palette / modal elevation (single tier, replaces `shadow_lg`).
    pub fn popover_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.mode.is_dark();
        vec![
            BoxShadow {
                color: Self::color_alpha(if dark { 0xffffff } else { 0x000000 }, if dark { 0.07 } else { 0.06 }),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: false,
            },
            BoxShadow {
                color: Self::color_alpha(0x000000, if dark { 0.45 } else { 0.10 }),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    }

    /// Segmented-control thumb elevation.
    pub fn thumb_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.mode.is_dark();
        vec![BoxShadow {
            color: Self::color_alpha(0x000000, if dark { 0.35 } else { 0.08 }),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    }

    /// Translucent active cell/row tint used by `DataTable` (`alpha <= 0.20` so the selection
    /// overlay painted above `render_td` never hides cell text).
    pub fn table_active_tint(&self) -> Hsla {
        Self::color_alpha(self.primary, if self.mode.is_dark() { 0.16 } else { 0.10 })
    }
}

/// Synchronize `gpui-kit`'s global `Theme` with ZQL's Precision Monochrome Light/Dark palette.
pub fn sync_gpui_theme(mode: ThemeMode, cx: &mut App) {
    let (gpui_mode, window_appearance) = match mode {
        ThemeMode::Light => (GpuiThemeMode::Light, WindowAppearance::Light),
        ThemeMode::Dark => (GpuiThemeMode::Dark, WindowAppearance::Dark),
    };
    cx.set_window_appearance(Some(window_appearance));
    Theme::change(gpui_mode, None, cx);

    let tokens = ThemeTokens::for_mode(mode);
    let primary_bg = ThemeTokens::color(tokens.primary_button_bg());
    let primary_hover = ThemeTokens::color(tokens.primary_button_hover());
    let primary_active = ThemeTokens::color(tokens.primary_button_active());
    let primary_fg = ThemeTokens::color(tokens.primary_foreground());
    let danger_bg = ThemeTokens::color(tokens.danger_button_bg());
    let danger_hover = ThemeTokens::color(tokens.danger_button_hover());
    let danger_active = ThemeTokens::color(tokens.danger_button_active());
    let danger_fg = ThemeTokens::color(tokens.danger_foreground());

    let app_bg = ThemeTokens::color(tokens.app_bg);
    let surface = ThemeTokens::color(tokens.surface);
    let surface_subtle = ThemeTokens::color(tokens.surface_subtle);
    let surface_raised = ThemeTokens::color(tokens.surface_raised);
    let surface_hover = ThemeTokens::color(tokens.surface_hover);
    let surface_active = ThemeTokens::color(tokens.surface_active);
    let border = ThemeTokens::color(tokens.border);
    let border_subtle = ThemeTokens::color(tokens.border_subtle);
    let text = ThemeTokens::color(tokens.text);
    let text_secondary = ThemeTokens::color(tokens.text_secondary);
    let text_muted = ThemeTokens::color(tokens.text_muted);

    Theme::update(cx, |theme| {
        // `font_size` doubles as the window rem base (see `REM_BASE`); body text size is set
        // explicitly on the workbench root via `FONT_MD`.
        theme.font_size = px(REM_BASE);
        theme.mono_font_size = px(FONT_MONO);
        theme.radius = ThemeTokens::radius_md();
        theme.radius_lg = ThemeTokens::radius_lg();

        // Core surfaces & borders (`Input`/`Select` use `background`, so pure `surface_raised`
        // in Light mode gives crisp contrast inside `surface_subtle` grouped settings cards).
        theme.colors.background = if mode.is_dark() {
            surface
        } else {
            surface_raised
        };
        theme.colors.foreground = text;
        theme.colors.border = border;
        theme.colors.input = ThemeTokens::color(tokens.border_strong);
        theme.colors.muted = surface_subtle;
        theme.colors.muted_foreground = text_secondary;
        theme.colors.secondary = surface_subtle;
        theme.colors.secondary_hover = surface_hover;
        theme.colors.secondary_active = surface_active;
        theme.colors.secondary_foreground = text;
        theme.colors.accent = surface_hover;
        theme.colors.accent_foreground = text;
        theme.colors.selection = ThemeTokens::color_alpha(tokens.primary, 0.24);
        theme.colors.caret = ThemeTokens::color(tokens.primary);
        theme.colors.ring = ThemeTokens::color(tokens.primary);
        theme.colors.overlay = tokens.overlay_scrim();

        // Chrome bars & sidebar
        theme.colors.title_bar = app_bg;
        theme.colors.title_bar_border = border;
        theme.colors.status_bar = app_bg;
        theme.colors.status_bar_border = border;
        theme.colors.sidebar = ThemeTokens::color(tokens.panel);
        theme.colors.sidebar_border = border;
        theme.colors.sidebar_foreground = text;
        theme.colors.sidebar_accent = surface_active;
        theme.colors.sidebar_accent_foreground = text;
        theme.colors.tab_bar = surface;
        theme.colors.tab = surface;
        theme.colors.tab_foreground = text_secondary;
        theme.colors.tab_active = surface;
        theme.colors.tab_active_foreground = text;

        // Primary & danger buttons
        theme.colors.primary = primary_bg;
        theme.colors.primary_hover = primary_hover;
        theme.colors.primary_active = primary_active;
        theme.colors.primary_foreground = primary_fg;
        theme.colors.button = ThemeTokens::color(tokens.surface_inset);
        theme.colors.button_hover = surface_hover;
        theme.colors.button_active = surface_active;
        theme.colors.button_foreground = text;
        theme.colors.button_primary = primary_bg;
        theme.colors.button_primary_hover = primary_hover;
        theme.colors.button_primary_active = primary_active;
        theme.colors.button_primary_foreground = primary_fg;
        theme.tokens.primary = primary_bg.into();
        theme.tokens.primary_hover = primary_hover.into();
        theme.tokens.primary_active = primary_active.into();
        theme.tokens.primary_foreground = primary_fg.into();
        theme.tokens.button_primary = primary_bg.into();
        theme.tokens.button_primary_hover = primary_hover.into();
        theme.tokens.button_primary_active = primary_active.into();
        theme.tokens.button_primary_foreground = primary_fg.into();

        theme.colors.danger = danger_bg;
        theme.colors.danger_hover = danger_hover;
        theme.colors.danger_active = danger_active;
        theme.colors.danger_foreground = danger_fg;
        theme.colors.button_danger = danger_bg;
        theme.colors.button_danger_hover = danger_hover;
        theme.colors.button_danger_active = danger_active;
        theme.colors.button_danger_foreground = danger_fg;
        theme.tokens.danger = danger_bg.into();
        theme.tokens.danger_hover = danger_hover.into();
        theme.tokens.danger_active = danger_active.into();
        theme.tokens.danger_foreground = danger_fg.into();
        theme.tokens.button_danger = danger_bg.into();
        theme.tokens.button_danger_hover = danger_hover.into();
        theme.tokens.button_danger_active = danger_active.into();
        theme.tokens.button_danger_foreground = danger_fg.into();

        theme.colors.warning = ThemeTokens::color(tokens.warning);
        theme.colors.success = ThemeTokens::color(tokens.success);
        theme.colors.popover = surface_raised;
        theme.colors.popover_foreground = text;

        // Lists & DataTables (precision neutral rows, hairline borders).
        // `DataTable` paints `table_active` as an overlay above `render_td` on selected cells,
        // so `table_active` and `list_active` must stay translucent (alpha <= 0.20) to keep
        // cell text legible while highlighting selected cells and rows.
        let active_selection_tint = tokens.table_active_tint();
        theme.colors.list = surface_raised;
        theme.colors.list_hover = surface_hover;
        theme.colors.list_active = active_selection_tint;
        theme.colors.list_active_border = ThemeTokens::color(tokens.primary);
        theme.colors.list_even = surface;
        theme.colors.list_head = surface_subtle;

        theme.colors.table = surface;
        theme.colors.table_even = ThemeTokens::color(tokens.table_stripe);
        theme.colors.table_head = surface_subtle;
        theme.colors.table_head_foreground = text_secondary;
        theme.colors.table_foot = surface_subtle;
        theme.colors.table_foot_foreground = text_secondary;
        theme.colors.table_hover = surface_hover;
        theme.colors.table_active = active_selection_tint;
        theme.colors.table_active_border = ThemeTokens::color(tokens.primary);
        theme.colors.table_row_border = border_subtle;

        // Scrollbars (subtle, non-intrusive)
        theme.colors.scrollbar = ThemeTokens::color_alpha(tokens.surface, 0.0);
        theme.colors.scrollbar_thumb = ThemeTokens::color_alpha(tokens.text_muted, 0.35);
        theme.colors.scrollbar_thumb_hover = ThemeTokens::color_alpha(tokens.text_secondary, 0.58);
        theme.colors.group_box = surface_subtle;
        theme.colors.group_box_foreground = text;
        theme.colors.skeleton = surface_hover;
        theme.colors.link = ThemeTokens::color(tokens.primary);
        theme.colors.link_hover = primary_hover;
        theme.colors.link_active = primary_active;

        // Align the SQL code editor's highlight surface with the floating panel surface
        let mut ht = (*theme.highlight_theme).clone();
        ht.style.editor_background = Some(surface);
        ht.style.editor_gutter_background = Some(surface);
        ht.style.editor_foreground = Some(text);
        ht.style.editor_active_line = Some(ThemeTokens::color_alpha(tokens.surface_hover, 0.55));
        ht.style.editor_line_number = Some(ThemeTokens::color(tokens.text_disabled));
        ht.style.editor_active_line_number = Some(text_secondary);
        theme.highlight_theme = std::sync::Arc::new(ht);
        let _ = text_muted;
    });
}
