use gpui_kit::{
    App, Hsla, Pixels, WindowAppearance,
    component::{Theme, ThemeMode as GpuiThemeMode},
    px, rgb,
};
use serde::{Deserialize, Serialize};

/// Typography scale (never < 11px for CJK legibility).
pub const FONT_XS: f32 = 11.0;
pub const FONT_SM: f32 = 12.0;
pub const FONT_MD: f32 = 13.0;
pub const FONT_LG: f32 = 14.0;
pub const FONT_XL: f32 = 16.0;

/// Drawer / panel width tiers (px).
pub const DRAWER_FORM_WIDTH: f32 = 460.0;
pub const DRAWER_BROWSE_WIDTH: f32 = 680.0;
pub const DRAWER_WORKSPACE_WIDTH: f32 = 1100.0;

/// Modal width tiers (px).
pub const MODAL_FORM_WIDTH: f32 = 600.0;
pub const MODAL_WIDE_WIDTH: f32 = 860.0;

/// Zed × Winc precision workbench layout dimensions (px).
pub const HEADER_HEIGHT: f32 = 38.0;
pub const TAB_STRIP_HEIGHT: f32 = 32.0;
pub const STATUS_BAR_HEIGHT: f32 = 24.0;
pub const FOOTER_BAR_HEIGHT: f32 = 28.0;
pub const ACTIVITY_RAIL_WIDTH: f32 = 36.0;
pub const BREADCRUMB_HEIGHT: f32 = 26.0;
pub const WIDE_DOCK_BREAKPOINT: f32 = 1200.0;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    #[default]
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
            "light" => Self::Light,
            _ => Self::Dark,
        }
    }
}

/// Precision Monochrome Light & Dark design tokens (Zed × Winc minimalist hardcore aesthetic).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeTokens {
    pub mode: ThemeMode,
    /// Outer workbench chrome (titlebar, activity rail, tab trough, status bar).
    pub app_bg: u32,
    /// Main workspace canvas (SQL editor, data grid, active tab surface).
    pub surface: u32,
    /// Elevated popovers, command palette, modals, dropdown menus.
    pub surface_raised: u32,
    /// Secondary panels (left dock, table header, sub-toolbars).
    pub surface_subtle: u32,
    /// Recessed input/search well surface for crisp tonal depth.
    pub surface_inset: u32,
    /// Crisp neutral hover state (no blue wash).
    pub surface_hover: u32,
    /// Crisp neutral selected/active row state.
    pub surface_active: u32,
    /// Subtle alternating zebra row tint for high-density data grids.
    pub table_stripe: u32,
    /// Primary 1px hairline pane separator.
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
    /// Secondary labels, default icons, metadata types.
    pub text_secondary: u32,
    /// Muted hints, NULL markers, line numbers, keycaps.
    pub text_muted: u32,
    /// Single restrained brand/focus accent.
    pub primary: u32,
    /// Soft tint reserved for small badges/focus highlights only.
    pub primary_soft: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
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
            app_bg: 0xf3f4f6,
            surface: 0xffffff,
            surface_raised: 0xffffff,
            surface_subtle: 0xf7f8fa,
            surface_inset: 0xeeeff2,
            surface_hover: 0xeceff3,
            surface_active: 0xe3e7ee,
            table_stripe: 0xf9fafb,
            border: 0xdcdfe4,
            border_strong: 0xc5cad3,
            border_subtle: 0xeaecef,
            row_insert_bg: 0xecfdf3,
            row_update_bg: 0xfffbeb,
            row_delete_bg: 0xfef2f2,
            diff_add_bg: 0xeafbf0,
            diff_del_bg: 0xfdeeee,
            text: 0x14171c,
            text_secondary: 0x525b69,
            text_muted: 0x8a93a2,
            primary: 0x2563eb,
            primary_soft: 0xebf2ff,
            success: 0x15803d,
            warning: 0xb45309,
            danger: 0xdc2626,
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
            app_bg: 0x0f1114,
            surface: 0x14161a,
            surface_raised: 0x1a1d23,
            surface_subtle: 0x111317,
            surface_inset: 0x0c0e11,
            surface_hover: 0x20242c,
            surface_active: 0x262b35,
            table_stripe: 0x171a20,
            border: 0x252a33,
            border_strong: 0x343b48,
            border_subtle: 0x1c2027,
            row_insert_bg: 0x13241c,
            row_update_bg: 0x261e12,
            row_delete_bg: 0x281518,
            diff_add_bg: 0x12261e,
            diff_del_bg: 0x2b1519,
            text: 0xe4e7ec,
            text_secondary: 0x8f98a8,
            text_muted: 0x5d6575,
            primary: 0x5b9bf8,
            primary_soft: 0x182436,
            success: 0x3fb97c,
            warning: 0xe3a042,
            danger: 0xe85d68,
            code_keyword: 0x7aa2f7,
            code_string: 0x9ece6a,
            code_number: 0xff9e64,
            code_comment: 0x565f89,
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

    /// Precision 4-step corner scale: 2 / 3 / 4 / 6 px (panes & dividers use 0px).
    pub fn radius_xs() -> Pixels {
        px(2.0)
    }

    pub fn radius_sm() -> Pixels {
        px(3.0)
    }

    pub fn radius_md() -> Pixels {
        px(4.0)
    }

    pub fn radius_lg() -> Pixels {
        px(6.0)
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
        theme.font_size = px(FONT_MD);
        theme.mono_font_size = px(FONT_SM);
        theme.radius = ThemeTokens::radius_md();
        theme.radius_lg = ThemeTokens::radius_lg();

        // Core surfaces & borders
        theme.colors.background = surface;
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
        theme.colors.overlay = ThemeTokens::color_alpha(0x000000, if mode.is_dark() { 0.52 } else { 0.28 });

        // Chrome bars & sidebar
        theme.colors.title_bar = app_bg;
        theme.colors.title_bar_border = border;
        theme.colors.status_bar = app_bg;
        theme.colors.status_bar_border = border;
        theme.colors.sidebar = surface_subtle;
        theme.colors.sidebar_border = border;
        theme.colors.sidebar_foreground = text;
        theme.colors.sidebar_accent = surface_active;
        theme.colors.sidebar_accent_foreground = text;
        theme.colors.tab_bar = app_bg;
        theme.colors.tab = app_bg;
        theme.colors.tab_foreground = text_secondary;
        theme.colors.tab_active = surface;
        theme.colors.tab_active_foreground = text;

        // Primary & danger buttons
        theme.colors.primary = primary_bg;
        theme.colors.primary_hover = primary_hover;
        theme.colors.primary_active = primary_active;
        theme.colors.primary_foreground = primary_fg;
        theme.colors.button = surface_subtle;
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

        // Lists & DataTables (precision neutral rows, hairline borders)
        theme.colors.list = surface;
        theme.colors.list_hover = surface_hover;
        theme.colors.list_active = surface_active;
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
        theme.colors.table_active = surface_active;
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
        let _ = text_muted;
    });
}
