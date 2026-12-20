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
pub const FONT_XL: f32 = 17.0;

/// Drawer width tiers (px).
pub const DRAWER_FORM_WIDTH: f32 = 480.0;
pub const DRAWER_BROWSE_WIDTH: f32 = 720.0;
pub const DRAWER_WORKSPACE_WIDTH: f32 = 1100.0;

/// Modal width tiers (px).
pub const MODAL_FORM_WIDTH: f32 = 640.0;
pub const MODAL_WIDE_WIDTH: f32 = 880.0;

/// Workbench layout dimensions (px).
pub const HEADER_HEIGHT: f32 = 48.0;
pub const TAB_STRIP_HEIGHT: f32 = 36.0;
pub const STATUS_BAR_HEIGHT: f32 = 28.0;
pub const WIDE_DOCK_BREAKPOINT: f32 = 1200.0;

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

/// Exact Light & Dark design tokens matching ZQL (`docs/ORIGINAL_SPEC.md` §4.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeTokens {
    pub mode: ThemeMode,
    pub app_bg: u32,
    pub surface: u32,
    pub surface_raised: u32,
    pub surface_subtle: u32,
    pub surface_hover: u32,
    pub border: u32,
    pub border_subtle: u32,
    pub text: u32,
    pub text_secondary: u32,
    pub primary: u32,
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
            app_bg: 0xeef2f7,
            surface: 0xffffff,
            surface_raised: 0xffffff,
            surface_subtle: 0xf6f8fb,
            surface_hover: 0xedf3ff,
            border: 0xd8dee8,
            border_subtle: 0xe8edf3,
            text: 0x172033,
            text_secondary: 0x596579,
            primary: 0x2769d3,
            primary_soft: 0xeaf2ff,
            success: 0x17834b,
            warning: 0xb76508,
            danger: 0xd73a49,
            code_keyword: 0x0550ae,
            code_string: 0x0a7c42,
            code_number: 0x9a3412,
            code_comment: 0x6b7280,
            code_operator: 0x57606a,
            code_function: 0x6639ba,
            code_type: 0xa35a07,
            chart_series: [
                0x2a78d6, 0xeb6834, 0x1baf7a, 0xeda100, 0xe87ba4, 0x008300, 0x4a3aa7, 0xe34948,
            ],
        }
    }

    pub const fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            app_bg: 0x0b0f15,
            surface: 0x111720,
            surface_raised: 0x171e29,
            surface_subtle: 0x0e141d,
            surface_hover: 0x1b2a42,
            border: 0x2c3645,
            border_subtle: 0x222b38,
            text: 0xe6eaf0,
            text_secondary: 0xadb8c8,
            primary: 0x69a1ff,
            primary_soft: 0x162946,
            success: 0x4fbd83,
            warning: 0xe9a34b,
            danger: 0xff6b77,
            code_keyword: 0x79b8ff,
            code_string: 0x7ee2a8,
            code_number: 0xffab70,
            code_comment: 0xb5c1d2,
            code_operator: 0xb8c2cf,
            code_function: 0xc8a5ff,
            code_type: 0xffc879,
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
            ThemeMode::Light => 0x2769d3,
            ThemeMode::Dark => 0x69a1ff,
        }
    }

    pub const fn primary_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x1f58b8,
            ThemeMode::Dark => 0x80b0ff,
        }
    }

    pub const fn primary_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x184799,
            ThemeMode::Dark => 0x528ff5,
        }
    }

    /// High-contrast foreground color paired with `primary` / `primary_button_bg`.
    pub const fn primary_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x0b1220,
        }
    }

    /// Danger button fill / hover / active / foreground colors (WCAG AA >= 4.5:1).
    pub const fn danger_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xd73a49,
            ThemeMode::Dark => 0xff6b77,
        }
    }

    pub const fn danger_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xc02c3b,
            ThemeMode::Dark => 0xff828c,
        }
    }

    pub const fn danger_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xa72230,
            ThemeMode::Dark => 0xe85662,
        }
    }

    pub const fn danger_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x16090b,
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

    pub fn radius_sm() -> Pixels {
        px(4.0)
    }

    pub fn radius_md() -> Pixels {
        px(6.0)
    }

    pub fn radius_lg() -> Pixels {
        px(10.0)
    }
}

/// Synchronize `gpui-kit`'s global `Theme` with ZQL's exact Light/Dark palette.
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

    Theme::update(cx, |theme| {
        theme.font_size = px(FONT_MD);
        theme.mono_font_size = px(FONT_SM);
        theme.radius = ThemeTokens::radius_md();
        theme.radius_lg = ThemeTokens::radius_lg();
        theme.colors.background = ThemeTokens::color(tokens.surface);
        theme.colors.foreground = ThemeTokens::color(tokens.text);
        theme.colors.border = ThemeTokens::color(tokens.border);
        theme.colors.muted = ThemeTokens::color(tokens.surface_subtle);
        theme.colors.muted_foreground = ThemeTokens::color(tokens.text_secondary);

        theme.colors.primary = primary_bg;
        theme.colors.primary_hover = primary_hover;
        theme.colors.primary_active = primary_active;
        theme.colors.primary_foreground = primary_fg;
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

        theme.colors.accent = ThemeTokens::color(tokens.surface_hover);
        theme.colors.accent_foreground = ThemeTokens::color(tokens.text);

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
        theme.colors.popover = ThemeTokens::color(tokens.surface_raised);
        theme.colors.popover_foreground = ThemeTokens::color(tokens.text);
        theme.colors.list = ThemeTokens::color(tokens.surface);
        theme.colors.list_hover = ThemeTokens::color(tokens.surface_hover);
        theme.colors.list_active = ThemeTokens::color(tokens.primary_soft);
        theme.colors.list_active_border = ThemeTokens::color(tokens.primary);
        theme.colors.list_even = ThemeTokens::color(tokens.surface_subtle);
        theme.colors.list_head = ThemeTokens::color(tokens.surface_subtle);
        theme.colors.ring = ThemeTokens::color(tokens.primary);
    });
}
