use gpui_kit::{
    App, BoxShadow, Hsla, Pixels, WindowAppearance,
    component::{Theme, ThemeColor, ThemeMode as GpuiThemeMode},
    point, px, rgb,
};
use serde::{Deserialize, Serialize};
use zql_core::{DbType, SchemaObjectKind};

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
/// System Settings rows: title only / title + one-line description.
pub const ROW_SETTING: f32 = 44.0;
pub const ROW_SETTING_TWO_LINE: f32 = 56.0;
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

/// Modal width tiers (px).
pub const MODAL_FORM_WIDTH: f32 = 600.0;
pub const MODAL_WIDE_WIDTH: f32 = 860.0;

/// Winc floating-panel shell dimensions (px).
/// `app_bg` base plate + `SHELL_INSET` gutters + two rounded panels (sidebar / main) + transparent status bar.
pub const SHELL_INSET: f32 = 6.0;
pub const SIDEBAR_HEAD_HEIGHT: f32 = 40.0;
pub const SIDEBAR_CONN_ROW_HEIGHT: f32 = 36.0;
/// Left safe area reserved for macOS traffic lights inside the first panel row. Other platforms
/// draw no controls there, so they only keep the regular row padding.
pub const TRAFFIC_LIGHT_SAFE_WIDTH: f32 = if cfg!(target_os = "macos") {
    82.0
} else {
    SPACE_MD
};

/// Resolve the left safe padding for the first panel row based on runtime platform capabilities.
/// In Web mode (`native_window_controls == false`), macOS traffic-light padding is omitted.
pub const fn traffic_light_safe_width(native_window_controls: bool) -> f32 {
    if native_window_controls {
        TRAFFIC_LIGHT_SAFE_WIDTH
    } else {
        SPACE_MD
    }
}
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
    /// Map an OS window appearance onto ZQL's two palettes.
    pub fn from_window_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
        }
    }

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

/// Precision neutral Light & Dark design tokens (near-achromatic gray base without a blue cast,
/// electric cobalt brand accent, 11-dialect brand tints, 6-object semantic spectrum).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeTokens {
    pub mode: ThemeMode,
    /// Base plate behind the floating panels (window background, gutters, transparent status bar).
    pub app_bg: u32,
    /// Main panel canvas (SQL editor, data grid, workspaces).
    pub surface: u32,
    /// Sidebar panel canvas (strictly equal to `surface`; hierarchy comes from `SHELL_INSET` gutter).
    pub panel: u32,
    /// Elevated popovers, command palette, modals, dropdown menus, segmented-control thumb.
    pub surface_raised: u32,
    /// Secondary strips inside panels (breadcrumb, table header, sub-toolbars, `settings_card`).
    pub surface_subtle: u32,
    /// Recessed wells (segmented-control trough, filter inputs, dark `control_well_bg`).
    pub surface_inset: u32,
    /// Neutral gray hover state.
    pub surface_hover: u32,
    /// Neutral gray selected/active state.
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
    /// Semantic staging, dirty corner & diff row tints.
    pub row_insert_bg: u32,
    pub row_update_bg: u32,
    pub row_delete_bg: u32,
    pub diff_add_bg: u32,
    pub diff_del_bg: u32,
    pub cell_dirty_corner: u32,
    /// Primary text and identifiers.
    pub text: u32,
    /// Secondary labels, command names, default icons.
    pub text_secondary: u32,
    /// Muted hints, NULL markers, metadata.
    pub text_muted: u32,
    /// Disabled items and decorative separators (never for text the user has to read).
    pub text_disabled: u32,
    /// Row / line numbers: quieter than `text_muted`, still >= 3:1 on grid and editor surfaces.
    pub line_number: u32,
    /// Electric cobalt brand & focus accent (aligned with `brand.rs`).
    pub primary: u32,
    /// Soft tint reserved for small badges, primary action rows & focus highlights.
    pub primary_soft: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    /// Dedicated cyan-blue `TEST` environment accent (decoupled from amber `warning` / `STAGING`).
    pub env_test: u32,
    /// Dedicated indigo-violet `RO` read-only lock accent (decoupled from `warning`).
    pub readonly_accent: u32,
    /// 6-object semantic icon & badge spectrum.
    pub object_table: u32,
    pub object_view: u32,
    pub object_matview: u32,
    pub object_routine: u32,
    pub object_trigger: u32,
    pub object_sequence: u32,
    /// SQL syntax & data-type semantic palette.
    pub code_keyword: u32,
    pub code_string: u32,
    pub code_number: u32,
    pub code_comment: u32,
    pub code_operator: u32,
    pub code_function: u32,
    pub code_type: u32,
    pub code_variable: u32,
    pub data_temporal: u32,
    pub data_json: u32,
    pub data_uuid: u32,
    /// Low-cost cool cyan bar for EXPLAIN plan heat meters.
    pub plan_heat_low: u32,
}

impl ThemeTokens {
    pub const fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            app_bg: 0xe3e4e7,
            surface: 0xfcfcfd,
            panel: 0xfcfcfd,
            surface_raised: 0xffffff,
            surface_subtle: 0xf4f4f5,
            surface_inset: 0xebebed,
            surface_hover: 0xeeeef0,
            surface_active: 0xe6e6e9,
            table_stripe: 0xf8f8f9,
            kbd_bg: 0xe7e7ea,
            border: 0xe0e0e4,
            border_strong: 0xcacbd1,
            border_subtle: 0xebebee,
            row_insert_bg: 0xe6f9ef,
            row_update_bg: 0xfef3c7,
            row_delete_bg: 0xfeecef,
            diff_add_bg: 0xe3f9ed,
            diff_del_bg: 0xfde8ea,
            cell_dirty_corner: 0xd97706,
            text: 0x18191c,
            text_secondary: 0x484b53,
            text_muted: 0x5f636b,
            text_disabled: 0x9d9fa6,
            line_number: 0x7c7f88,
            primary: 0x1f5eff,
            primary_soft: 0xe6eeff,
            success: 0x0d743e,
            warning: 0xa34806,
            danger: 0xc81e2f,
            env_test: 0x03669c,
            readonly_accent: 0x5b3ce6,
            object_table: 0x1e5bb8,
            object_view: 0x0277bd,
            object_matview: 0x0d7a8a,
            object_routine: 0x6d28d9,
            object_trigger: 0xc2570a,
            object_sequence: 0x127848,
            code_keyword: 0x1d4ed8,
            code_string: 0x116e35,
            code_number: 0xad3f09,
            code_comment: 0x5f636b,
            code_operator: 0x334155,
            code_function: 0x6d28d9,
            code_type: 0x0c6983,
            code_variable: 0x036094,
            data_temporal: 0x0c6983,
            data_json: 0x6d28d9,
            data_uuid: 0x475569,
            plan_heat_low: 0x0284c7,
        }
    }

    pub const fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            app_bg: 0x0e0f11,
            surface: 0x17181b,
            panel: 0x17181b,
            surface_raised: 0x232428,
            surface_subtle: 0x1d1e21,
            surface_inset: 0x111214,
            surface_hover: 0x26272b,
            surface_active: 0x2f3035,
            table_stripe: 0x1a1b1e,
            kbd_bg: 0x2a2b30,
            border: 0x2a2b30,
            border_strong: 0x42434a,
            border_subtle: 0x222327,
            row_insert_bg: 0x11281e,
            row_update_bg: 0x2e2210,
            row_delete_bg: 0x2d151a,
            diff_add_bg: 0x112a1f,
            diff_del_bg: 0x2f151b,
            cell_dirty_corner: 0xfbbf24,
            text: 0xececee,
            text_secondary: 0xb1b3ba,
            text_muted: 0x8a8d96,
            text_disabled: 0x54565e,
            line_number: 0x74777f,
            primary: 0x5c9dff,
            primary_soft: 0x192842,
            success: 0x3dd68c,
            warning: 0xf5a623,
            danger: 0xf87171,
            env_test: 0x38bdf8,
            readonly_accent: 0xa78bfa,
            object_table: 0x63a4ff,
            object_view: 0x38bdf8,
            object_matview: 0x2dd4bf,
            object_routine: 0xa78bfa,
            object_trigger: 0xfb923c,
            object_sequence: 0x4ade80,
            code_keyword: 0x7aa2f7,
            code_string: 0x9ece6a,
            code_number: 0xff9e64,
            code_comment: 0x878b96,
            code_operator: 0x89ddff,
            code_function: 0xbb9af7,
            code_type: 0x2dd4bf,
            code_variable: 0xe0af68,
            data_temporal: 0x2dd4bf,
            data_json: 0xc4b5fd,
            data_uuid: 0x94a3b8,
            plan_heat_low: 0x38bdf8,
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
            ThemeMode::Light => 0x1f5eff,
            ThemeMode::Dark => 0x5c9dff,
        }
    }

    pub const fn primary_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x184bd6,
            ThemeMode::Dark => 0x75adff,
        }
    }

    pub const fn primary_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x153eb5,
            ThemeMode::Dark => 0x478beb,
        }
    }

    /// High-contrast foreground color paired with `primary` / `primary_button_bg`.
    pub const fn primary_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x080d1a,
        }
    }

    /// Danger button fill / hover / active / foreground colors (WCAG AA >= 4.5:1).
    pub const fn danger_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xd92638,
            ThemeMode::Dark => 0xf05b69,
        }
    }

    pub const fn danger_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xb91c2c,
            ThemeMode::Dark => 0xf67480,
        }
    }

    pub const fn danger_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x991724,
            ThemeMode::Dark => 0xd94654,
        }
    }

    pub const fn danger_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x140608,
        }
    }

    /// Success button fill / hover / active / foreground colors (WCAG AA >= 4.5:1).
    pub const fn success_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x0d743e,
            ThemeMode::Dark => 0x3dd68c,
        }
    }

    pub const fn success_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x0a5e32,
            ThemeMode::Dark => 0x52dfa0,
        }
    }

    pub const fn success_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x084d29,
            ThemeMode::Dark => 0x2cc27a,
        }
    }

    pub const fn success_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x051a10,
        }
    }

    /// Warning button fill / hover / active / foreground colors (WCAG AA >= 4.5:1).
    pub const fn warning_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xa34806,
            ThemeMode::Dark => 0xf5a623,
        }
    }

    pub const fn warning_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x8c3d05,
            ThemeMode::Dark => 0xf7b648,
        }
    }

    pub const fn warning_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x753204,
            ThemeMode::Dark => 0xdc9118,
        }
    }

    pub const fn warning_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x1c1002,
        }
    }

    /// Info (`TEST` / cyan-blue) button fill / hover / active / foreground colors (WCAG AA >= 4.5:1).
    pub const fn info_button_bg(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x03669c,
            ThemeMode::Dark => 0x38bdf8,
        }
    }

    pub const fn info_button_hover(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x025582,
            ThemeMode::Dark => 0x5ccaf9,
        }
    }

    pub const fn info_button_active(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0x02466b,
            ThemeMode::Dark => 0x22a7e3,
        }
    }

    pub const fn info_foreground(&self) -> u32 {
        match self.mode {
            ThemeMode::Light => 0xffffff,
            ThemeMode::Dark => 0x041520,
        }
    }

    /// Distinct 11-dialect brand accent (WCAG AA >= 4.5:1 against `surface` in both themes).
    pub const fn dialect_accent(&self, db_type: DbType) -> u32 {
        match (self.mode, db_type) {
            (ThemeMode::Light, DbType::PostgreSql) => 0x1e56c8,
            (ThemeMode::Dark, DbType::PostgreSql) => 0x68a5ff,
            (ThemeMode::Light, DbType::MySql) => 0x03669c,
            (ThemeMode::Dark, DbType::MySql) => 0x38bdf8,
            (ThemeMode::Light, DbType::MariaDb) => 0x9a4a12,
            (ThemeMode::Dark, DbType::MariaDb) => 0xfbbf24,
            (ThemeMode::Light, DbType::Sqlite) => 0x0d6b63,
            (ThemeMode::Dark, DbType::Sqlite) => 0x2dd4bf,
            (ThemeMode::Light, DbType::ClickHouse) => 0x8a5800,
            (ThemeMode::Dark, DbType::ClickHouse) => 0xfacc15,
            (ThemeMode::Light, DbType::SqlServer) => 0xb5163a,
            (ThemeMode::Dark, DbType::SqlServer) => 0xfb7185,
            (ThemeMode::Light, DbType::Oracle) => 0xb82818,
            (ThemeMode::Dark, DbType::Oracle) => 0xfb923c,
            (ThemeMode::Light, DbType::Dameng) => 0x6d28d9,
            (ThemeMode::Dark, DbType::Dameng) => 0xa78bfa,
            (ThemeMode::Light, DbType::OceanBaseMySql) => 0x0a6c85,
            (ThemeMode::Dark, DbType::OceanBaseMySql) => 0x22d3ee,
            (ThemeMode::Light, DbType::OceanBaseOracle) => 0x4338ca,
            (ThemeMode::Dark, DbType::OceanBaseOracle) => 0x818cf8,
            (ThemeMode::Light, DbType::H2) => 0x126e39,
            (ThemeMode::Dark, DbType::H2) => 0x4ade80,
        }
    }

    /// Compact dialect monogram distinguishing all 11 `DbType` variants (including `OB·M` vs `OB·O`).
    pub const fn dialect_monogram(db_type: DbType) -> &'static str {
        match db_type {
            DbType::H2 => "H2",
            DbType::MySql => "MY",
            DbType::MariaDb => "MA",
            DbType::PostgreSql => "PG",
            DbType::Oracle => "OR",
            DbType::Dameng => "DM",
            DbType::OceanBaseMySql => "OB·M",
            DbType::OceanBaseOracle => "OB·O",
            DbType::SqlServer => "MS",
            DbType::Sqlite => "SL",
            DbType::ClickHouse => "CH",
        }
    }

    /// 6-object semantic accent color (`None` = Table).
    pub const fn object_accent(&self, kind: Option<SchemaObjectKind>) -> u32 {
        match kind {
            None => self.object_table,
            Some(SchemaObjectKind::View) => self.object_view,
            Some(SchemaObjectKind::MaterializedView) => self.object_matview,
            Some(SchemaObjectKind::Function | SchemaObjectKind::Procedure) => self.object_routine,
            Some(SchemaObjectKind::Trigger) => self.object_trigger,
            Some(SchemaObjectKind::Sequence) => self.object_sequence,
        }
    }

    /// Semantic accent for SQL data types and object type labels (`INT`, `VARCHAR`, `TIMESTAMPTZ`,
    /// `JSONB`, `UUID`, `BOOL`, or `TABLE`/`VIEW`/`FUNCTION`/etc.).
    pub fn sql_type_accent(&self, raw_type: &str) -> u32 {
        let up = raw_type.trim().to_ascii_uppercase();
        if up.is_empty() {
            return self.text_muted;
        }
        match up.as_str() {
            "TABLE" | "BASE TABLE" => return self.object_table,
            "VIEW" => return self.object_view,
            "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" | "MATVIEW" => return self.object_matview,
            "FUNCTION" | "PROCEDURE" | "ROUTINE" | "PACKAGE" => return self.object_routine,
            "TRIGGER" => return self.object_trigger,
            "SEQUENCE" => return self.object_sequence,
            _ => {}
        }
        if up.contains("JSON")
            || up.contains("XML")
            || up.ends_with("[]")
            || up.starts_with("ARRAY")
        {
            self.data_json
        } else if up.contains("UUID")
            || up.contains("BYTEA")
            || up.contains("BLOB")
            || up.contains("BINARY")
            || up == "RAW"
        {
            self.data_uuid
        } else if up.contains("TIME")
            || up.contains("DATE")
            || up.contains("INTERVAL")
            || up == "YEAR"
        {
            self.data_temporal
        } else if up.contains("BOOL") || up == "BIT" {
            self.primary
        } else if up.contains("INT")
            || up.contains("SERIAL")
            || up.contains("DEC")
            || up.contains("NUM")
            || up.contains("FLOAT")
            || up.contains("DOUBLE")
            || up.contains("REAL")
            || up.contains("MONEY")
        {
            self.code_number
        } else if up.contains("CHAR")
            || up.contains("TEXT")
            || up.contains("CLOB")
            || up.contains("STRING")
            || up.contains("ENUM")
        {
            self.code_string
        } else {
            self.code_type
        }
    }

    /// Unified semantic pill colors: returns `(fg, bg, border)` with theme-calibrated translucency.
    pub fn badge_tint(&self, accent_hex: u32) -> (Hsla, Hsla, Hsla) {
        let (bg_a, border_a) = if self.mode.is_dark() {
            (0.16, 0.34)
        } else {
            (0.11, 0.26)
        };
        (
            Self::color(accent_hex),
            Self::color_alpha(accent_hex, bg_a),
            Self::color_alpha(accent_hex, border_a),
        )
    }

    pub fn color(hex: u32) -> Hsla {
        rgb(hex).into()
    }

    pub fn color_alpha(hex: u32, alpha: f32) -> Hsla {
        let mut c: Hsla = rgb(hex).into();
        c.a = alpha.clamp(0.0, 1.0);
        c
    }

    /// Composite a translucent foreground hex color over an opaque background hex color, returning
    /// an opaque `Hsla` matching `color_alpha(fg_hex, alpha)` layered over `bg_hex` (useful for
    /// hover action trays that must occlude truncated text underneath without visible seams).
    pub fn blend_over(fg_hex: u32, alpha: f32, bg_hex: u32) -> Hsla {
        let a = alpha.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        let ch = |shift: u32| -> u32 {
            let fg = ((fg_hex >> shift) & 0xff) as f32;
            let bg = ((bg_hex >> shift) & 0xff) as f32;
            (fg * a + bg * inv).round().clamp(0.0, 255.0) as u32
        };
        let hex = (ch(16) << 16) | (ch(8) << 8) | ch(0);
        Self::color(hex)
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
        Self::color_alpha(0x08090a, if self.mode.is_dark() { 0.52 } else { 0.22 })
    }

    /// Fully transparent color (used for hover/scrim fade states).
    pub fn transparent() -> Hsla {
        Self::color_alpha(0x000000, 0.0)
    }

    /// Floating shell panel elevation: neutral specular hairline ring + 1px soft drop.
    pub fn panel_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.mode.is_dark();
        vec![
            BoxShadow {
                color: Self::color_alpha(
                    if dark { 0xffffff } else { 0x18191c },
                    if dark { 0.075 } else { 0.055 },
                ),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: false,
            },
            BoxShadow {
                color: Self::color_alpha(0x08090a, if dark { 0.36 } else { 0.05 }),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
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
                color: Self::color_alpha(
                    if dark { 0xffffff } else { 0x18191c },
                    if dark { 0.09 } else { 0.07 },
                ),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: false,
            },
            BoxShadow {
                color: Self::color_alpha(0x08090a, if dark { 0.50 } else { 0.12 }),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(-4.0),
                inset: false,
            },
        ]
    }

    /// Segmented-control & active tab thumb elevation.
    pub fn thumb_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.mode.is_dark();
        vec![BoxShadow {
            color: Self::color_alpha(0x08090a, if dark { 0.38 } else { 0.08 }),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    }

    /// Unified selected-row tint for trees, lists, palettes and navigation. Pair it with
    /// `selection_rail`; do not add extra borders or shadows on top.
    pub fn selection_bg(&self) -> Hsla {
        Self::color_alpha(self.primary, if self.mode.is_dark() { 0.16 } else { 0.10 })
    }

    /// Hover fill for items sitting on `surface_subtle` strips (tab strip, sub-toolbars), where
    /// `surface_hover` is nearly indistinguishable from the strip itself.
    pub fn strip_hover_bg(&self) -> Hsla {
        Self::color(if self.mode.is_dark() {
            self.surface_hover
        } else {
            self.surface_active
        })
    }

    /// Translucent active cell/row tint used by `DataTable` (`alpha = 0.09 / 0.15 <= 0.20` so the
    /// selection overlay painted above `render_td` never obscures colored cell text).
    pub fn table_active_tint(&self) -> Hsla {
        Self::color_alpha(self.primary, if self.mode.is_dark() { 0.15 } else { 0.09 })
    }
}

fn hex_str(hex: u32) -> String {
    format!("#{:06x}", hex & 0xffffff)
}

/// Apply ZQL's SQL/JSON syntax & diagnostic status colors onto a `gpui-kit`
/// `HighlightThemeStyle` (whose nested `SyntaxColors`/`StatusColors` deserialize from Zed theme JSON).
pub fn apply_highlight_theme_tokens(
    style: &mut gpui_kit::component::highlighter::HighlightThemeStyle,
    tokens: &ThemeTokens,
) {
    let surface = ThemeTokens::color(tokens.surface);
    let text = ThemeTokens::color(tokens.text);
    style.editor_background = Some(surface);
    style.editor_gutter_background = Some(surface);
    style.editor_foreground = Some(text);
    style.editor_active_line = Some(ThemeTokens::color_alpha(
        tokens.primary,
        if tokens.mode.is_dark() { 0.09 } else { 0.055 },
    ));
    style.editor_line_number = Some(ThemeTokens::color(tokens.line_number));
    style.editor_active_line_number = Some(ThemeTokens::color(tokens.primary));
    style.editor_invisible = Some(ThemeTokens::color_alpha(tokens.text_disabled, 0.42));

    let kw = hex_str(tokens.code_keyword);
    let fn_c = hex_str(tokens.code_function);
    let str_c = hex_str(tokens.code_string);
    let num_c = hex_str(tokens.code_number);
    let typ_c = hex_str(tokens.code_type);
    let var_c = hex_str(tokens.code_variable);
    let op_c = hex_str(tokens.code_operator);
    let cmt_c = hex_str(tokens.code_comment);
    let pri_c = hex_str(tokens.primary);
    let txt_c = hex_str(tokens.text);
    let mut_c = hex_str(tokens.text_muted);

    let syntax_json = serde_json::json!({
        "keyword": { "color": kw, "font_weight": 600 },
        "function": { "color": fn_c },
        "constructor": { "color": fn_c },
        "string": { "color": str_c },
        "string.escape": { "color": var_c, "font_weight": 600 },
        "string.regex": { "color": str_c },
        "string.special": { "color": str_c },
        "string.special.symbol": { "color": var_c },
        "text.literal": { "color": str_c },
        "text.code.span": { "color": var_c },
        "number": { "color": num_c },
        "constant": { "color": num_c, "font_weight": 500 },
        "boolean": { "color": pri_c, "font_weight": 600 },
        "type": { "color": typ_c },
        "enum": { "color": typ_c },
        "variant": { "color": typ_c },
        "attribute": { "color": var_c },
        "variable": { "color": var_c },
        "variable.special": { "color": var_c, "font_weight": 600 },
        "label": { "color": var_c },
        "preproc": { "color": kw },
        "property": { "color": txt_c },
        "primary": { "color": txt_c },
        "title": { "color": kw, "font_weight": 600 },
        "tag": { "color": kw },
        "operator": { "color": op_c },
        "punctuation": { "color": op_c },
        "punctuation.bracket": { "color": op_c },
        "punctuation.delimiter": { "color": op_c },
        "punctuation.special": { "color": var_c },
        "comment": { "color": cmt_c, "font_style": "italic" },
        "comment.doc": { "color": cmt_c, "font_style": "italic" },
        "hint": { "color": mut_c, "font_style": "italic" },
        "predictive": { "color": mut_c, "font_style": "italic" },
        "emphasis": { "font_style": "italic" },
        "emphasis.strong": { "font_weight": 700 }
    });
    if let Ok(parsed_syntax) = serde_json::from_value(syntax_json) {
        style.syntax = parsed_syntax;
    }

    let err_c = hex_str(tokens.danger);
    let warn_c = hex_str(tokens.warning);
    let ok_c = hex_str(tokens.success);
    let status_json = serde_json::json!({
        "error": err_c,
        "error.border": err_c,
        "deleted": err_c,
        "warning": warn_c,
        "warning.border": warn_c,
        "modified": warn_c,
        "success": ok_c,
        "success.border": ok_c,
        "created": ok_c,
        "info": pri_c,
        "info.border": pri_c,
        "hint": typ_c,
        "hint.border": typ_c
    });
    if let Ok(parsed_status) = serde_json::from_value(status_json) {
        style.status = parsed_status;
    }
}

use std::sync::{OnceLock, RwLock};

static DEFAULT_MONO_FONT_FAMILY: OnceLock<String> = OnceLock::new();
static ACTIVE_MONO_FONT_FAMILY: OnceLock<RwLock<gpui_kit::SharedString>> = OnceLock::new();

const fn platform_default_mono_font() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Menlo"
    }
    #[cfg(target_os = "windows")]
    {
        "Cascadia Mono"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "DejaVu Sans Mono"
    }
}

/// Active theme monospace font family synchronized with `Theme::mono_font_family` (honoring user
/// `Appearance` font overrides without requiring `&App` in stateless badge/cell helpers).
pub fn active_mono_font() -> gpui_kit::SharedString {
    let lock = ACTIVE_MONO_FONT_FAMILY
        .get_or_init(|| RwLock::new(gpui_kit::SharedString::from(platform_default_mono_font())));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| gpui_kit::SharedString::from(platform_default_mono_font()))
}

/// Populate **100% of `gpui-kit` `ThemeColor` slots (140/140)** from ZQL's neutral-gray &
/// 5-tier safety palette so no shadcn neutral gray leaks through any built-in component.
pub fn apply_theme_colors(colors: &mut ThemeColor, tokens: &ThemeTokens) {
    let dark = tokens.mode.is_dark();

    let app_bg = ThemeTokens::color(tokens.app_bg);
    let surface = ThemeTokens::color(tokens.surface);
    let panel = ThemeTokens::color(tokens.panel);
    let surface_subtle = ThemeTokens::color(tokens.surface_subtle);
    let surface_inset = ThemeTokens::color(tokens.surface_inset);
    let surface_raised = ThemeTokens::color(tokens.surface_raised);
    let surface_hover = ThemeTokens::color(tokens.surface_hover);
    let surface_active = ThemeTokens::color(tokens.surface_active);
    let border = ThemeTokens::color(tokens.border);
    let border_subtle = ThemeTokens::color(tokens.border_subtle);
    let border_strong = ThemeTokens::color(tokens.border_strong);
    let text = ThemeTokens::color(tokens.text);
    let text_secondary = ThemeTokens::color(tokens.text_secondary);

    let primary_bg = ThemeTokens::color(tokens.primary_button_bg());
    let primary_hover = ThemeTokens::color(tokens.primary_button_hover());
    let primary_active = ThemeTokens::color(tokens.primary_button_active());
    let primary_fg = ThemeTokens::color(tokens.primary_foreground());

    let danger_bg = ThemeTokens::color(tokens.danger_button_bg());
    let danger_hover = ThemeTokens::color(tokens.danger_button_hover());
    let danger_active = ThemeTokens::color(tokens.danger_button_active());
    let danger_fg = ThemeTokens::color(tokens.danger_foreground());

    let success_bg = ThemeTokens::color(tokens.success_button_bg());
    let success_hover = ThemeTokens::color(tokens.success_button_hover());
    let success_active = ThemeTokens::color(tokens.success_button_active());
    let success_fg = ThemeTokens::color(tokens.success_foreground());

    let warning_bg = ThemeTokens::color(tokens.warning_button_bg());
    let warning_hover = ThemeTokens::color(tokens.warning_button_hover());
    let warning_active = ThemeTokens::color(tokens.warning_button_active());
    let warning_fg = ThemeTokens::color(tokens.warning_foreground());

    let info_bg = ThemeTokens::color(tokens.info_button_bg());
    let info_hover = ThemeTokens::color(tokens.info_button_hover());
    let info_active = ThemeTokens::color(tokens.info_button_active());
    let info_fg = ThemeTokens::color(tokens.info_foreground());

    let active_selection_tint = tokens.table_active_tint();
    let soft_alpha = if dark { 0.22 } else { 0.14 };

    // Core surfaces & borders.
    // Dark-mode `gpui-component` `input_background()` evaluates `self.input.mix_oklab(transparent, 0.3)`
    // (= `input` RGB at `0.3 * input.a` alpha). Using `border_strong` at 0.62 alpha keeps crisp
    // neutral control borders across `surface` / `surface_subtle` / `surface_raised` while
    // yielding a tight ~0.186-alpha dark fill instead of washed-out translucent gray fog.
    colors.background = if dark { surface } else { surface_raised };
    colors.foreground = text;
    colors.border = border;
    colors.input = if dark {
        ThemeTokens::color_alpha(tokens.border_strong, 0.62)
    } else {
        border_strong
    };
    colors.muted = surface_subtle;
    colors.muted_foreground = text_secondary;
    colors.secondary = surface_subtle;
    colors.secondary_hover = surface_hover;
    colors.secondary_active = surface_active;
    // `Button::ghost()` rests at `secondary_foreground` and hovers to `accent_foreground`,
    // while filled `Button::secondary()` uses `button_secondary_foreground`.
    colors.secondary_foreground = text_secondary;
    colors.accent = surface_hover;
    colors.accent_foreground = text;
    colors.accordion = surface_subtle;
    colors.selection = ThemeTokens::color_alpha(tokens.primary, 0.22);
    colors.caret = ThemeTokens::color(tokens.primary);
    colors.ring = ThemeTokens::color(tokens.primary);
    colors.overlay = tokens.overlay_scrim();
    colors.window_border = border;
    colors.drag_border = ThemeTokens::color(tokens.primary);
    colors.drop_target = ThemeTokens::color_alpha(tokens.primary, if dark { 0.20 } else { 0.14 });

    // Chrome bars, sidebar & tabs
    colors.title_bar = app_bg;
    colors.title_bar_border = border;
    colors.status_bar = app_bg;
    colors.status_bar_border = border;
    colors.sidebar = panel;
    colors.sidebar_border = border;
    colors.sidebar_foreground = text;
    colors.sidebar_accent = surface_active;
    colors.sidebar_accent_foreground = text;
    colors.sidebar_primary = primary_bg;
    colors.sidebar_primary_foreground = primary_fg;
    colors.tab_bar = surface_subtle;
    colors.tab_bar_segmented = surface_inset;
    colors.tab = surface;
    colors.tab_foreground = text_secondary;
    colors.tab_active = surface_raised;
    colors.tab_active_foreground = text;

    // Semantic scales & complete button family (Default / Primary / Secondary / Danger / Warning / Success / Info)
    colors.primary = primary_bg;
    colors.primary_hover = primary_hover;
    colors.primary_active = primary_active;
    colors.primary_foreground = primary_fg;

    colors.button = if dark { surface_subtle } else { surface_raised };
    colors.button_hover = surface_hover;
    colors.button_active = surface_active;
    colors.button_foreground = text;

    colors.button_primary = primary_bg;
    colors.button_primary_hover = primary_hover;
    colors.button_primary_active = primary_active;
    colors.button_primary_foreground = primary_fg;

    // Secondary buttons mostly sit on `surface_subtle` cards, so they need a fill one step
    // stronger than the card; hover/press deepen it with the text color in both themes.
    colors.button_secondary = surface_active;
    colors.button_secondary_hover =
        ThemeTokens::blend_over(tokens.text, 0.05, tokens.surface_active);
    colors.button_secondary_active =
        ThemeTokens::blend_over(tokens.text, 0.10, tokens.surface_active);
    colors.button_secondary_foreground = text;

    colors.danger = danger_bg;
    colors.danger_hover = danger_hover;
    colors.danger_active = danger_active;
    colors.danger_foreground = danger_fg;
    colors.button_danger = danger_bg;
    colors.button_danger_hover = danger_hover;
    colors.button_danger_active = danger_active;
    colors.button_danger_foreground = danger_fg;

    colors.warning = warning_bg;
    colors.warning_hover = warning_hover;
    colors.warning_active = warning_active;
    colors.warning_foreground = warning_fg;
    colors.button_warning = warning_bg;
    colors.button_warning_hover = warning_hover;
    colors.button_warning_active = warning_active;
    colors.button_warning_foreground = warning_fg;

    colors.success = success_bg;
    colors.success_hover = success_hover;
    colors.success_active = success_active;
    colors.success_foreground = success_fg;
    colors.button_success = success_bg;
    colors.button_success_hover = success_hover;
    colors.button_success_active = success_active;
    colors.button_success_foreground = success_fg;

    colors.info = info_bg;
    colors.info_hover = info_hover;
    colors.info_active = info_active;
    colors.info_foreground = info_fg;
    colors.button_info = info_bg;
    colors.button_info_hover = info_hover;
    colors.button_info_active = info_active;
    colors.button_info_foreground = info_fg;

    // Popovers, switches, progress, sliders, description lists & group boxes
    colors.popover = surface_raised;
    colors.popover_foreground = text;
    colors.group_box = surface_subtle;
    colors.group_box_foreground = text;
    colors.description_list_label = surface_subtle;
    colors.description_list_label_foreground = text_secondary;
    colors.switch = border_strong;
    colors.switch_thumb = if dark { text } else { surface_raised };
    colors.progress_bar = ThemeTokens::color(tokens.primary);
    colors.slider_bar = ThemeTokens::color(tokens.primary);
    colors.slider_thumb = if dark { text } else { surface_raised };
    colors.skeleton = surface_hover;
    colors.link = ThemeTokens::color(tokens.primary);
    colors.link_hover = primary_hover;
    colors.link_active = primary_active;

    // Lists & DataTables (precision rows, hairline borders).
    // `DataTable` paints `table_active` as an overlay above `render_td` on selected cells,
    // so `table_active` and `list_active` stay translucent (`alpha <= 0.20`).
    colors.list = surface_raised;
    colors.list_hover = surface_hover;
    colors.list_active = active_selection_tint;
    colors.list_active_border = ThemeTokens::color(tokens.primary);
    colors.list_even = surface;
    colors.list_head = surface_subtle;
    colors.list_highlight_foreground = ThemeTokens::color(tokens.primary);

    colors.table = surface;
    colors.table_even = ThemeTokens::color(tokens.table_stripe);
    colors.table_head = surface_subtle;
    colors.table_head_foreground = text_secondary;
    colors.table_foot = surface_subtle;
    colors.table_foot_foreground = text_secondary;
    colors.table_hover = surface_hover;
    colors.table_active = active_selection_tint;
    colors.table_active_border = ThemeTokens::color(tokens.primary);
    colors.table_row_border = border_subtle;

    // Scrollbars (subtle, non-intrusive)
    colors.scrollbar = ThemeTokens::color_alpha(tokens.surface, 0.0);
    colors.scrollbar_thumb = ThemeTokens::color_alpha(tokens.text_muted, 0.36);
    colors.scrollbar_thumb_hover = ThemeTokens::color_alpha(tokens.text_secondary, 0.60);

    // Chart palette aligned to ZQL semantic accents
    colors.chart_1 = ThemeTokens::color(tokens.primary);
    colors.chart_2 = ThemeTokens::color(tokens.object_matview);
    colors.chart_3 = ThemeTokens::color(tokens.object_routine);
    colors.chart_4 = ThemeTokens::color(tokens.warning);
    colors.chart_5 = ThemeTokens::color(tokens.success);
    colors.chart_bullish = ThemeTokens::color(tokens.success);
    colors.chart_bearish = ThemeTokens::color(tokens.danger);
    colors.chart_grid = border_subtle;

    // Base named color spectrum (12 slots)
    colors.red = ThemeTokens::color(tokens.danger);
    colors.red_light = ThemeTokens::color(tokens.diff_del_bg);
    colors.green = ThemeTokens::color(tokens.success);
    colors.green_light = ThemeTokens::color(tokens.diff_add_bg);
    colors.blue = ThemeTokens::color(tokens.primary);
    colors.blue_light = ThemeTokens::color(tokens.primary_soft);
    colors.yellow = ThemeTokens::color(tokens.warning);
    colors.yellow_light = ThemeTokens::color(tokens.row_update_bg);
    colors.magenta = ThemeTokens::color(tokens.readonly_accent);
    colors.magenta_light = ThemeTokens::color_alpha(tokens.readonly_accent, soft_alpha);
    colors.cyan = ThemeTokens::color(tokens.env_test);
    colors.cyan_light = ThemeTokens::color_alpha(tokens.env_test, soft_alpha);
}

/// Apply ZQL typography, focus-ring policy, complete 140-slot color sync, and syntax highlight
/// theme onto a `gpui-kit` [`Theme`] (pure state mutator, directly unit-testable).
pub fn apply_gpui_theme_state(
    theme: &mut Theme,
    tokens: &ThemeTokens,
    mono_font_family: Option<&str>,
    mono_font_size: f32,
) {
    let clamped_mono_size = if mono_font_size.is_finite() {
        mono_font_size.clamp(12.0, 20.0)
    } else {
        FONT_MONO
    };
    let custom_mono_family = mono_font_family
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| gpui_kit::SharedString::from(s.to_string()));
    let default_mono = DEFAULT_MONO_FONT_FAMILY
        .get_or_init(|| theme.mono_font_family.to_string())
        .clone();

    // `font_size` doubles as the window rem base (see `REM_BASE`); body text size is set
    // explicitly on the workbench root via `FONT_MD`.
    theme.font_size = px(REM_BASE);
    theme.mono_font_size = px(clamped_mono_size);
    let resolved_mono =
        custom_mono_family.unwrap_or_else(|| gpui_kit::SharedString::from(default_mono));
    theme.mono_font_family = resolved_mono.clone();
    if let Ok(mut guard) = ACTIVE_MONO_FONT_FAMILY
        .get_or_init(|| RwLock::new(gpui_kit::SharedString::from(platform_default_mono_font())))
        .write()
    {
        *guard = resolved_mono;
    }

    theme.radius = ThemeTokens::radius_md();
    theme.radius_lg = ThemeTokens::radius_lg();
    // High-clipping Taffy containers (`.overflow_hidden()`) slice off 3px outer focus rings;
    // disabling `focus_ring` switches gpui-kit controls to clean 1px border/edge focus accents.
    theme.focus_ring = false;

    // `Theme::update` automatically runs `theme.tokens.reconcile(...)` for every field modified
    // on `theme.colors`, so no redundant `theme.tokens.*` dual writes are needed.
    apply_theme_colors(&mut theme.colors, tokens);

    // Bind SQL/JSON syntax palette, active line tint, and diagnostic wave colors.
    let mut ht = (*theme.highlight_theme).clone();
    apply_highlight_theme_tokens(&mut ht.style, tokens);
    theme.highlight_theme = std::sync::Arc::new(ht);
}

/// Synchronize `gpui-kit`'s global `Theme` with ZQL's neutral Light/Dark palette.
pub fn sync_gpui_theme(mode: ThemeMode, cx: &mut App) {
    sync_gpui_theme_with_typography(mode, None, FONT_MONO, cx);
}

/// Synchronize `gpui-kit`'s global `Theme` with ZQL's palette plus custom monospace font family and size.
pub fn sync_gpui_theme_with_typography(
    mode: ThemeMode,
    mono_font_family: Option<&str>,
    mono_font_size: f32,
    cx: &mut App,
) {
    sync_gpui_theme_with_source(mode, false, mono_font_family, mono_font_size, cx);
}

/// Same as [`sync_gpui_theme_with_typography`], but when `follow_system` is set the forced window
/// appearance is released so the OS keeps reporting its own light / dark changes.
pub fn sync_gpui_theme_with_source(
    mode: ThemeMode,
    follow_system: bool,
    mono_font_family: Option<&str>,
    mono_font_size: f32,
    cx: &mut App,
) {
    let (gpui_mode, window_appearance) = match mode {
        ThemeMode::Light => (GpuiThemeMode::Light, WindowAppearance::Light),
        ThemeMode::Dark => (GpuiThemeMode::Dark, WindowAppearance::Dark),
    };
    cx.set_window_appearance((!follow_system).then_some(window_appearance));
    Theme::change(gpui_mode, None, cx);

    let tokens = ThemeTokens::for_mode(mode);
    Theme::update(cx, |theme| {
        apply_gpui_theme_state(theme, &tokens, mono_font_family, mono_font_size);
    });
}
