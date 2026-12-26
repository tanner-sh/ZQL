use crate::{
    explain::ExplainInsightsView,
    i18n::{ResultGridMsg, result_grid as i18n_grid},
    style::guide_strip,
    workspace::ResultsPaneMode,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollEvent,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, GlobalState, Icon, IconName as ComponentIconName,
        IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
        table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
        tooltip::Tooltip,
    },
    div, px,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;
use zql_core::i18n::{Locale, current_locale};
use zql_core::{
    CellRows, CellValue, DbType, ErrorCode, FilterLogic, FilterOperator, MultiSqlResult,
    ResultColumn, SortDirection, SqlResult, StatusKind, TableFilterRule, TableQuery, TableSortRule,
    WorkspaceStatus,
    sql_export::{format_csv, format_json, format_markdown, format_sql_inserts_quoted},
};
use zql_engine::{
    DataChangeBatch, EngineHub, ExplainResponse, RowUpdateChange, SqlStatementResult,
};
use zql_ui_shell::{
    AppState, BADGE_HEIGHT, CONTROL_SM, CellViewerRequest, ConfirmationPrompt, ConflictCellDisplay,
    ConflictColumnRow, ConflictModalSpec, DocumentTabId, DropdownOption, DropdownSelect,
    DropdownTone, ErrorBanner, FONT_GRID, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_LG, ICON_SM,
    ICON_XS, MODAL_FORM_WIDTH, ModalShell, OverlayCloseCallback, PanelLoading, ROW_GRID, ROW_LIST,
    SLOW_QUERY_MS, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS,
    SegmentedControl, SegmentedOption, SegmentedTone, ThemeTokens, WorkbenchEvent,
    classify_conflict_column, elapsed_accent, hairline_v, inline_feedback_banner, null_pill,
    render_conflict_modal_for, stale_content_overlay, status_dot, sub_toolbar, tinted_badge,
    workspace_footer_bar, zql_icon_button,
};

pub type RetryCallback = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
pub type PageCallback = Arc<dyn Fn(usize, TableQuery, &mut Window, &mut App) + Send + Sync>;
pub type PageSizeCallback = Arc<dyn Fn(usize, &mut Window, &mut App) + Send + Sync>;
pub type ExportCallback = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
pub type EditCellCallback = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;
pub type ViewCellCallback = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;
pub type PushdownChangeCallback = Rc<dyn Fn(&mut Window, &mut App)>;
pub type PaneModeCallback = Rc<dyn Fn(ResultsPaneMode, &mut Window, &mut App)>;
pub type ToggleRowCallback = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;
pub type ToggleAllRowsCallback = Rc<dyn Fn(&mut Window, &mut App)>;
pub type CellMouseDownCallback =
    Rc<dyn Fn(usize, usize, bool, usize, Point<Pixels>, &mut Window, &mut App)>;
pub type StageCellCallback = Rc<dyn Fn(usize, usize, CellValue, &mut Window, &mut App)>;
pub type BatchSetNullCallback = Rc<dyn Fn(Vec<usize>, usize, &mut Window, &mut App)>;
pub type UndoCellEditCallback = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;

/// Outcome of staging a single inline cell edit on [`SqlResultTableDelegate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageEditOutcome {
    Staged,
    RevertedToOriginal,
    BlockedNotNull,
    BlockedOracleEmptyOnNotNull,
    BlockedNotEditable,
    StagedOracleEmptyHint,
}

fn is_oracle_empty_as_null(db_type: Option<DbType>) -> bool {
    db_type.is_some_and(|dt| dt.is_oracle_family())
}

pub const SQL_PAGE_SIZE_PRESETS: &[usize] = &[100, 200, 500, 1000, 2000, 5000];
const RESULT_LEAD_COL_WIDTH: f32 = 52.0;

/// 结果集剪贴板默认复制格式（支持单格、二维矩形框选与整行勾选统一按所选格式输出）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ResultCopyFormat {
    #[default]
    Tsv,
    Pipe,
    Markdown,
    InsertSql,
    Csv,
    Json,
}

impl ResultCopyFormat {
    pub const ALL: &'static [Self] = &[
        Self::Tsv,
        Self::Pipe,
        Self::Markdown,
        Self::InsertSql,
        Self::Csv,
        Self::Json,
    ];

    pub fn from_code(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pipe" => Self::Pipe,
            "markdown" => Self::Markdown,
            "insert" => Self::InsertSql,
            "csv" => Self::Csv,
            "json" => Self::Json,
            _ => Self::Tsv,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Tsv => "tsv",
            Self::Pipe => "pipe",
            Self::Markdown => "markdown",
            Self::InsertSql => "insert",
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }

    pub const fn short_label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::Tsv => "TSV",
            Self::Pipe => ResultGridMsg::CopyShortPipe.get(locale),
            Self::Markdown => ResultGridMsg::CopyShortMarkdown.get(locale),
            Self::InsertSql => "INSERT",
            Self::Csv => "CSV",
            Self::Json => "JSON",
        }
    }

    pub fn short_label(self) -> &'static str {
        self.short_label_for(current_locale())
    }

    pub const fn menu_label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::Tsv => ResultGridMsg::CopyMenuTsv.get(locale),
            Self::Pipe => ResultGridMsg::CopyMenuPipe.get(locale),
            Self::Markdown => ResultGridMsg::CopyMenuMarkdown.get(locale),
            Self::InsertSql => ResultGridMsg::CopyMenuInsertSql.get(locale),
            Self::Csv => ResultGridMsg::CopyMenuCsv.get(locale),
            Self::Json => ResultGridMsg::CopyMenuJson.get(locale),
        }
    }

    pub fn menu_label(self) -> &'static str {
        self.menu_label_for(current_locale())
    }
}

/// 推断复制为 `INSERT` 语句时的目标表名：优先采用可编辑结果表名，其次采用所选列唯一共同物理来源表，最后回退 `"query_result"`。
pub fn resolve_copy_insert_table(
    edit_table: Option<&str>,
    selected_cols: &[ResultColumn],
) -> String {
    if let Some(tbl) = edit_table.map(str::trim).filter(|s| !s.is_empty()) {
        return tbl.to_string();
    }
    let mut candidate: Option<&str> = None;
    for col in selected_cols {
        if let Some(src) = col
            .source_table
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match candidate {
                None => candidate = Some(src),
                Some(prev) if prev.eq_ignore_ascii_case(src) => {}
                Some(_) => return "query_result".to_string(),
            }
        }
    }
    candidate.unwrap_or("query_result").to_string()
}

/// 将任意尺寸的结果子矩阵（含 `1×1` 单格、`R×C` 矩形框选或整行选择）按指定格式编码为剪贴板文本。
pub fn format_selection_for_copy(
    format: ResultCopyFormat,
    db_type: Option<DbType>,
    target_table: &str,
    columns: &[ResultColumn],
    rows: &[Vec<CellValue>],
) -> String {
    match format {
        ResultCopyFormat::Tsv => format_rows_delimited(rows, "\t"),
        ResultCopyFormat::Pipe => format_rows_delimited(rows, "|"),
        ResultCopyFormat::Markdown => format_markdown(columns, rows)
            .trim_end_matches('\n')
            .to_string(),
        ResultCopyFormat::InsertSql => {
            format_sql_inserts_quoted(db_type, target_table, columns, rows)
                .trim_end_matches('\n')
                .to_string()
        }
        ResultCopyFormat::Csv => String::from_utf8_lossy(&format_csv(columns, rows, false))
            .trim_end_matches(['\r', '\n'])
            .to_string(),
        ResultCopyFormat::Json => format_json(columns, rows)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|_| "[]".to_string()),
    }
}

/// 二维单元格矩形框选区间（坐标均为 `(visible_row_ix, data_col_ix)`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRangeSelection {
    pub anchor: (usize, usize),
    pub focus: (usize, usize),
}

impl CellRangeSelection {
    pub fn single(vis_row: usize, data_col: usize) -> Self {
        Self {
            anchor: (vis_row, data_col),
            focus: (vis_row, data_col),
        }
    }

    pub fn normalized(&self) -> ((usize, usize), (usize, usize)) {
        let r0 = self.anchor.0.min(self.focus.0);
        let r1 = self.anchor.0.max(self.focus.0);
        let c0 = self.anchor.1.min(self.focus.1);
        let c1 = self.anchor.1.max(self.focus.1);
        ((r0, r1), (c0, c1))
    }

    pub fn contains(&self, vis_row: usize, data_col: usize) -> bool {
        let ((r0, r1), (c0, c1)) = self.normalized();
        vis_row >= r0 && vis_row <= r1 && data_col >= c0 && data_col <= c1
    }

    pub fn dimensions(&self) -> (usize, usize) {
        let ((r0, r1), (c0, c1)) = self.normalized();
        (r1 - r0 + 1, c1 - c0 + 1)
    }

    pub fn cell_count(&self) -> usize {
        let (r, c) = self.dimensions();
        r * c
    }
}

fn visual_text_width_px(s: &str, max_chars: usize) -> f32 {
    s.chars()
        .take(max_chars)
        .map(|ch| if ch.is_ascii() { 8.4 } else { 14.2 })
        .sum()
}

/// 根据列名完整字符长度与前 32 行抽样值估算结果列自适应初始宽度（`112px..=320px`），避免列名默认被截断。
pub fn estimate_result_column_width(
    col: &ResultColumn,
    rows: &CellRows,
    data_col: usize,
    show_readonly_lock: bool,
) -> f32 {
    let lock_px = if show_readonly_lock { 14.0 } else { 0.0 };
    let header_px = visual_text_width_px(&col.label, 64) + SPACE_MD * 2.0 + 28.0 + lock_px;
    let mut sample_max = 0.0f32;
    for row in rows.iter().take(32) {
        if let Some(cell) = row.get(data_col) {
            let w = match cell {
                CellValue::Null | CellValue::Bool(_) => 48.0,
                other => {
                    let txt = other.as_display_string();
                    let first_line = txt.lines().next().unwrap_or("");
                    (visual_text_width_px(first_line, 36) + SPACE_MD * 2.0 + 8.0).min(260.0)
                }
            };
            if w > sample_max {
                sample_max = w;
            }
        }
    }
    header_px.max(sample_max).clamp(112.0, 320.0)
}

/// 生成查询结果集列头悬停 Tooltip（包含字段名、真实数据类型、可空约束、物理来源表列与字段备注）。
pub fn format_result_column_tooltip_for(
    col: &ResultColumn,
    result_editable: bool,
    locale: Locale,
) -> String {
    let mut meta_parts = vec![col.label.clone()];
    if let Some(ty) = col
        .type_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        meta_parts.push(i18n_grid::format_col_type(ty, locale));
    } else {
        meta_parts.push(ResultGridMsg::ColTypeUndeclared.get(locale).to_string());
    }
    meta_parts.push(
        if col.nullable {
            ResultGridMsg::ColNullable.get(locale)
        } else {
            ResultGridMsg::ColNotNull.get(locale)
        }
        .to_string(),
    );
    if let Some(tbl) = col
        .source_table
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let src_col = col
            .source_column
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&col.label);
        meta_parts.push(i18n_grid::format_col_source(tbl, src_col, locale));
    }
    if result_editable && !col.editable {
        meta_parts.push(ResultGridMsg::ColReadonlyPk.get(locale).to_string());
    }
    let header_line = meta_parts.join(" · ");
    if let Some(rem) = col
        .remarks
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        i18n_grid::format_col_remarks(&header_line, rem, locale)
    } else {
        header_line
    }
}

pub fn format_result_column_tooltip(col: &ResultColumn, result_editable: bool) -> String {
    format_result_column_tooltip_for(col, result_editable, current_locale())
}

/// Format one or more result rows using a column delimiter (`"\t"` for TSV, `"|"` for pipe-delimited).
pub fn format_rows_delimited(rows: &[Vec<CellValue>], sep: &str) -> String {
    rows.iter()
        .map(|vals| {
            vals.iter()
                .map(|c| {
                    if c.is_null() {
                        "NULL".to_string()
                    } else if sep == "|" {
                        c.as_display_string().replace(['\r', '\n'], " ")
                    } else {
                        c.as_display_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(sep)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub const RESULT_FILTER_OPERATOR_SPECS: &[(FilterOperator, ResultGridMsg, bool)] = &[
    (FilterOperator::Contains, ResultGridMsg::OpContains, true),
    (
        FilterOperator::NotContains,
        ResultGridMsg::OpNotContains,
        true,
    ),
    (FilterOperator::Eq, ResultGridMsg::OpEq, true),
    (FilterOperator::Ne, ResultGridMsg::OpNe, true),
    (FilterOperator::Gt, ResultGridMsg::OpGt, true),
    (FilterOperator::Gte, ResultGridMsg::OpGte, true),
    (FilterOperator::Lt, ResultGridMsg::OpLt, true),
    (FilterOperator::Lte, ResultGridMsg::OpLte, true),
    (
        FilterOperator::StartsWith,
        ResultGridMsg::OpStartsWith,
        true,
    ),
    (FilterOperator::EndsWith, ResultGridMsg::OpEndsWith, true),
    (FilterOperator::IsNull, ResultGridMsg::OpIsNull, false),
    (FilterOperator::IsNotNull, ResultGridMsg::OpIsNotNull, false),
];

pub fn filter_operator_label_for(op: FilterOperator, locale: Locale) -> &'static str {
    RESULT_FILTER_OPERATOR_SPECS
        .iter()
        .find(|(o, _, _)| *o == op)
        .map(|(_, msg, _)| msg.get(locale))
        .unwrap_or_else(|| ResultGridMsg::OpContains.get(locale))
}

pub fn filter_operator_label(op: FilterOperator) -> &'static str {
    filter_operator_label_for(op, current_locale())
}

pub fn filter_operator_takes_value(op: FilterOperator) -> bool {
    !matches!(op, FilterOperator::IsNull | FilterOperator::IsNotNull)
}

/// Abbreviate verbose SQL type names (`CHARACTER VARYING(255)` -> `varchar`,
/// `TIMESTAMP WITH TIME ZONE` -> `timestamptz`) for compact diagnostics/tests.
#[allow(dead_code)]
fn compact_column_type_tag(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let up = trimmed.to_ascii_uppercase();
    if up.starts_with("CHARACTER VARYING")
        || up.starts_with("NVARCHAR")
        || up.starts_with("VARCHAR")
    {
        return "varchar".to_string();
    }
    if up.starts_with("TIMESTAMP WITH TIME ZONE") || up == "TIMESTAMPTZ" {
        return "timestamptz".to_string();
    }
    if up.starts_with("TIMESTAMP") || up.starts_with("DATETIME") {
        return "timestamp".to_string();
    }
    if up == "DOUBLE PRECISION" {
        return "float8".to_string();
    }
    if up == "BIGINT" || up == "INT8" {
        return "int8".to_string();
    }
    if up == "INTEGER" || up == "INT" || up == "INT4" {
        return "int4".to_string();
    }
    if up == "SMALLINT" || up == "INT2" {
        return "int2".to_string();
    }
    if up == "BOOLEAN" || up == "BOOL" {
        return "bool".to_string();
    }
    let base = trimmed
        .split(['(', ' '])
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    if base.chars().count() > 10 {
        base.chars().take(10).collect()
    } else {
        base
    }
}

fn looks_like_uuid_str(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn looks_like_temporal_str(s: &str) -> bool {
    let b = s.as_bytes();
    // Match `YYYY-MM-DD...` or `HH:MM:SS...`
    if b.len() >= 10
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && (b[4] == b'-' || b[4] == b'/')
        && b[5].is_ascii_digit()
        && b[6].is_ascii_digit()
        && (b[7] == b'-' || b[7] == b'/')
        && b[8].is_ascii_digit()
        && b[9].is_ascii_digit()
    {
        return true;
    }
    b.len() >= 8
        && b.len() <= 18
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5] == b':'
        && b[6].is_ascii_digit()
        && b[7].is_ascii_digit()
}

fn looks_like_json_str(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 2
        && ((t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')))
}

/// Determine the semantic foreground color for a string cell value using a precomputed column hint
/// (eliminating per-cell `to_ascii_uppercase()` allocations on the `render_td` hot path).
pub(crate) fn classify_string_cell_accent_with_hint(
    s: &str,
    hint: zql_ui_shell::ColumnSemanticHint,
    tokens: &ThemeTokens,
) -> u32 {
    match hint {
        zql_ui_shell::ColumnSemanticHint::Json => return tokens.data_json,
        zql_ui_shell::ColumnSemanticHint::Uuid => return tokens.data_uuid,
        zql_ui_shell::ColumnSemanticHint::Temporal => return tokens.data_temporal,
        zql_ui_shell::ColumnSemanticHint::Plain => {}
    }
    let trimmed = s.trim();
    if looks_like_json_str(trimmed) {
        tokens.data_json
    } else if looks_like_uuid_str(trimmed) || (trimmed.starts_with("0x") && trimmed.len() >= 10) {
        tokens.data_uuid
    } else if looks_like_temporal_str(trimmed) {
        tokens.data_temporal
    } else {
        tokens.text
    }
}

/// Determine the semantic foreground color for a string cell value using column metadata and value shape.
#[cfg(test)]
pub(crate) fn classify_string_cell_accent(
    s: &str,
    col_type: Option<&str>,
    tokens: &ThemeTokens,
) -> u32 {
    classify_string_cell_accent_with_hint(
        s,
        zql_ui_shell::classify_column_type_hint(col_type),
        tokens,
    )
}

fn render_bool_pill(
    val: bool,
    edited: bool,
    mono_font: SharedString,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    // Plain text at rest (a filled pill per row turns boolean columns into noise); staged edits keep
    // the amber fill.
    if !edited {
        return div()
            .flex_shrink_0()
            .font_family(mono_font)
            .text_size(px(FONT_GRID))
            .text_color(ThemeTokens::color(if val {
                tokens.text
            } else {
                tokens.text_muted
            }))
            .child(if val { "true" } else { "false" });
    }
    let (fg, bg, _) = tokens.badge_tint(tokens.warning);
    div()
        .h(px(BADGE_HEIGHT - SPACE_2XS))
        .px(px(SPACE_XS + 1.0))
        .rounded(ThemeTokens::radius_xs())
        .bg(bg)
        .flex()
        .items_center()
        .flex_shrink_0()
        .font_family(mono_font)
        .text_size(px(FONT_XS))
        .line_height(px(BADGE_HEIGHT - SPACE_2XS))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(fg)
        .child(if val { "true" } else { "false" })
}

/// Evaluate a single per-column `TableFilterRule` locally against a `CellValue`.
pub fn cell_matches_filter_rule(cell: &CellValue, rule: &TableFilterRule) -> bool {
    match rule.operator {
        FilterOperator::IsNull => cell.is_null(),
        FilterOperator::IsNotNull => !cell.is_null(),
        op => {
            if cell.is_null() {
                return false;
            }
            let raw_val = rule.value.as_deref().unwrap_or("");
            let cell_str = cell.as_display_string();
            let cell_low = cell_str.to_ascii_lowercase();
            let target_low = raw_val.to_ascii_lowercase();
            let cmp_num = || -> Option<std::cmp::Ordering> {
                let a = cell_str.trim().parse::<f64>().ok()?;
                let b = raw_val.trim().parse::<f64>().ok()?;
                a.partial_cmp(&b)
            };
            match op {
                FilterOperator::Contains => cell_low.contains(&target_low),
                FilterOperator::NotContains => !cell_low.contains(&target_low),
                FilterOperator::StartsWith => cell_low.starts_with(&target_low),
                FilterOperator::EndsWith => cell_low.ends_with(&target_low),
                FilterOperator::Eq => {
                    cmp_num().is_some_and(|o| o == std::cmp::Ordering::Equal)
                        || cell_low == target_low
                }
                FilterOperator::Ne => {
                    cmp_num().map_or(cell_low != target_low, |o| o != std::cmp::Ordering::Equal)
                }
                FilterOperator::Gt => {
                    cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val))
                        == std::cmp::Ordering::Greater
                }
                FilterOperator::Gte => matches!(
                    cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val)),
                    std::cmp::Ordering::Greater | std::cmp::Ordering::Equal
                ),
                FilterOperator::Lt => {
                    cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val))
                        == std::cmp::Ordering::Less
                }
                FilterOperator::Lte => matches!(
                    cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val)),
                    std::cmp::Ordering::Less | std::cmp::Ordering::Equal
                ),
                _ => true,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultSubTab {
    Grid,
    Explain,
    ScriptLog,
}

/// Normalize driver-supplied result set names: strip blank labels and generic driver
/// placeholders (`ResultSet #2`, `ResultSet#2`, `ResultSet 2`) so multi-result tabs follow
/// the unified Chinese naming scheme (`结果 1`、`结果 2`), while preserving meaningful cursor names.
pub fn normalize_result_set_label(name: Option<String>) -> Option<String> {
    let trimmed = name?.trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("resultset") {
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('#').unwrap_or(rest).trim();
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    Some(trimmed)
}

/// Flatten a `MultiSqlResult` (primary result + any `extra_result_sets`) into independent
/// `SqlResult` tabs along with optional display names (e.g., cursor/named result set labels).
pub fn flatten_multi_sql_result(
    multi: MultiSqlResult,
) -> (Vec<Arc<SqlResult>>, Vec<Option<String>>) {
    let elapsed_ms = multi.primary.elapsed_ms;
    let mut results = Vec::with_capacity(1 + multi.extra_result_sets.len());
    let mut labels = Vec::with_capacity(1 + multi.extra_result_sets.len());
    results.push(Arc::new(multi.primary));
    labels.push(None);
    for extra in multi.extra_result_sets {
        let row_count = extra.rows.len();
        labels.push(normalize_result_set_label(extra.name));
        results.push(Arc::new(SqlResult {
            columns: extra.columns,
            rows: extra.rows,
            row_locators: Vec::new(),
            edit_pk_columns: Vec::new(),
            affected_rows: extra.affected_rows,
            elapsed_ms,
            has_more: extra.has_more,
            offset: 0,
            page_size: row_count.max(1),
            pageable: false,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        }));
    }
    (results, labels)
}

/// Convert user-edited text back into a `CellValue`, preserving numeric/boolean types when the
/// original cell had that type and the edited input parses cleanly.
pub fn parse_edited_cell_value(raw: &str, original: Option<&CellValue>) -> CellValue {
    match original {
        Some(CellValue::Int(_)) => raw
            .trim()
            .parse::<i64>()
            .map(CellValue::Int)
            .unwrap_or_else(|_| CellValue::from_string(raw)),
        Some(CellValue::Float(_)) => raw
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .map(CellValue::Float)
            .unwrap_or_else(|| CellValue::from_string(raw)),
        Some(CellValue::Bool(_)) => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => CellValue::Bool(true),
            "false" | "0" | "no" | "off" => CellValue::Bool(false),
            _ => CellValue::from_string(raw),
        },
        _ => CellValue::from_string(raw),
    }
}

/// Lightweight statement execution summary retained for the Script Log tab so full result rows
/// are never duplicated between `ResultGridView.results` and `script_log`.
#[derive(Clone, Debug)]
pub struct ScriptLogEntry {
    pub index: usize,
    pub sql: String,
    pub start_line: usize,
    pub end_line: usize,
    pub status: String,
    pub elapsed_ms: Option<u64>,
    pub error: Option<String>,
}

/// 估算单份 `SqlResult` 在堆内存中的驻留字节数（供跨标签页 LRU 内存预算决策，纯内存估算、零磁盘缓存）。
/// 精确反映 24B `CellValue` 与连续扁平 `CellRows` 布局（含全部 `Box<str>` 堆字节）。
pub fn estimate_sql_result_bytes(res: &SqlResult) -> usize {
    let mut bytes = std::mem::size_of::<SqlResult>()
        + res.columns.capacity() * std::mem::size_of::<ResultColumn>()
        + res.rows.heap_bytes()
        + res.row_locators.capacity() * std::mem::size_of::<Option<String>>();
    for loc in res.row_locators.iter().flatten() {
        bytes = bytes.saturating_add(loc.capacity());
    }
    bytes
}

/// 严格全序（`Ord`）比较 `i64` 与 `f64`，与 `f64::total_cmp` 完全一致（含 `-NaN`/`+NaN`/`-0.0`/`+0.0`/`±∞`），
/// 避免大整数转 `f64` 精度损失破坏传递性。
#[inline]
fn cmp_i64_f64(i: i64, f: f64) -> std::cmp::Ordering {
    if f.is_nan() {
        // 与 `f64::total_cmp` 一致：`-NaN < -∞ < ... < +∞ < +NaN`
        return if f.is_sign_negative() {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Less
        };
    }
    if f < i64::MIN as f64 {
        return std::cmp::Ordering::Greater;
    }
    // `i64::MAX as f64` 向上舍入到 `2^63`（精确表示为 `9223372036854775808.0`）。
    if f >= 9223372036854775808.0_f64 {
        return std::cmp::Ordering::Less;
    }
    let trunc = f.trunc() as i64;
    match i.cmp(&trunc) {
        std::cmp::Ordering::Equal => {
            let fract = f.fract();
            if fract == 0.0 {
                // 保持与 `f64::total_cmp` 一致：`-0.0 < Int(0) == +0.0`，而负整数 `-2.0 == Int(-2)`
                if i == 0 && f.is_sign_negative() {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            } else {
                0.0_f64.total_cmp(&fract)
            }
        }
        ord => ord,
    }
}

/// 零堆分配的类型感知单元格全序比较器：`Null < Numeric(Int/Float) < Bool < String`。
/// 彻底消除本地排序 `O(N log N)` 比较器中反复调用 `as_display_string()` 的海量 `String` 分配，
/// 并确保数值列按真实数值顺序排列。
#[inline]
fn cmp_cell_values(a: Option<&CellValue>, b: Option<&CellValue>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let rank = |v: Option<&CellValue>| -> u8 {
        match v {
            None | Some(CellValue::Null) => 0,
            Some(CellValue::Int(_) | CellValue::Float(_)) => 1,
            Some(CellValue::Bool(_)) => 2,
            Some(CellValue::String(_)) => 3,
        }
    };
    let ra = rank(a);
    let rb = rank(b);
    if ra != rb {
        return ra.cmp(&rb);
    }
    match (a, b) {
        (None | Some(CellValue::Null), None | Some(CellValue::Null)) => Ordering::Equal,
        (Some(CellValue::Int(x)), Some(CellValue::Int(y))) => x.cmp(y),
        (Some(CellValue::Float(x)), Some(CellValue::Float(y))) => x.total_cmp(y),
        (Some(CellValue::Int(x)), Some(CellValue::Float(y))) => cmp_i64_f64(*x, *y),
        (Some(CellValue::Float(x)), Some(CellValue::Int(y))) => cmp_i64_f64(*y, *x).reverse(),
        (Some(CellValue::Bool(x)), Some(CellValue::Bool(y))) => x.cmp(y),
        (Some(CellValue::String(x)), Some(CellValue::String(y))) => x.cmp(y),
        _ => Ordering::Equal,
    }
}

/// Virtualized GPUI `TableDelegate` for SQL result batches with row numbers, typed `NULL` badges,
/// pushdown/local filter & sort support, pending inline edits, and cell-aware right-click menus.
pub struct SqlResultTableDelegate {
    pub columns: Vec<ResultColumn>,
    pub col_initial_widths: Vec<f32>,
    pub col_semantic_hints: Vec<zql_ui_shell::ColumnSemanticHint>,
    pub backing: Option<Arc<SqlResult>>,
    pub visible_indices: Vec<usize>,
    pub edit_table: Option<String>,
    pub db_type: Option<DbType>,
    pub committing: bool,
    pub pageable: bool,
    pub editable: bool,
    pub pending_edits: HashMap<(usize, usize), CellValue>,
    /// Currently active inline row editor (`raw_row`), focused column, and per-column `InputState` handles.
    pub editing_row: Option<usize>,
    pub editing_focus_col: Option<usize>,
    pub row_edit_inputs: HashMap<usize, Entity<InputState>>,
    pub filter_text: String,
    pub column_filters: Vec<TableFilterRule>,
    pub column_filter_logic: FilterLogic,
    pub sort_col: Option<(usize, SortDirection)>,
    /// Last interacted cell in table coordinates `(visible_row_ix, table_col_ix)` where `table_col_ix >= 1` is a data column.
    pub active_cell: Option<(usize, usize)>,
    /// 2D rectangular cell range selection in `(visible_row_ix, data_col_ix)`.
    pub cell_range: Option<CellRangeSelection>,
    /// Multi-row selection keyed by raw row index (`0..rows().len()`), plus anchor raw row index for Shift-click range selection.
    pub selected_raw_rows: HashSet<usize>,
    pub selection_anchor: Option<usize>,
    pub on_request_edit_cell: Option<EditCellCallback>,
    pub on_request_view_cell: Option<ViewCellCallback>,
    pub on_pushdown_change: Option<PushdownChangeCallback>,
    pub on_toggle_row: Option<ToggleRowCallback>,
    pub on_toggle_all_rows: Option<ToggleAllRowsCallback>,
    pub on_cell_mouse_down: Option<CellMouseDownCallback>,
    pub on_stage_cell: Option<StageCellCallback>,
    pub on_batch_set_null: Option<BatchSetNullCallback>,
    pub on_undo_cell_edit: Option<UndoCellEditCallback>,
    pub tokens: ThemeTokens,
    pub locale: Locale,
}

type InlineEdits = HashMap<(usize, usize), CellValue>;

fn acknowledge_inline_rows(
    baseline: &mut CellRows,
    pending: &mut InlineEdits,
    submitted: InlineEdits,
) {
    for ((row, col), value) in submitted {
        if pending.get(&(row, col)) == Some(&value) {
            pending.remove(&(row, col));
        }
        if let Some(cell) = baseline.get_cell_mut(row, col) {
            *cell = value;
        }
    }
}

static EMPTY_CELL_ROWS: std::sync::LazyLock<CellRows> = std::sync::LazyLock::new(CellRows::new);

impl SqlResultTableDelegate {
    pub fn empty(tokens: ThemeTokens) -> Self {
        Self {
            columns: Vec::new(),
            col_initial_widths: Vec::new(),
            col_semantic_hints: Vec::new(),
            backing: None,
            visible_indices: Vec::new(),
            edit_table: None,
            db_type: None,
            committing: false,
            pageable: false,
            editable: false,
            pending_edits: HashMap::new(),
            editing_row: None,
            editing_focus_col: None,
            row_edit_inputs: HashMap::new(),
            filter_text: String::new(),
            column_filters: Vec::new(),
            column_filter_logic: FilterLogic::And,
            sort_col: None,
            active_cell: None,
            cell_range: None,
            selected_raw_rows: HashSet::new(),
            selection_anchor: None,
            on_request_edit_cell: None,
            on_request_view_cell: None,
            on_pushdown_change: None,
            on_toggle_row: None,
            on_toggle_all_rows: None,
            on_cell_mouse_down: None,
            on_stage_cell: None,
            on_batch_set_null: None,
            on_undo_cell_edit: None,
            tokens,
            locale: current_locale(),
        }
    }

    pub fn clear(&mut self) {
        self.columns.clear();
        self.col_initial_widths.clear();
        self.backing = None;
        self.visible_indices.clear();
        self.edit_table = None;
        self.pageable = false;
        self.editable = false;
        self.pending_edits.clear();
        self.editing_row = None;
        self.editing_focus_col = None;
        self.row_edit_inputs.clear();
        self.filter_text.clear();
        self.column_filters.clear();
        self.sort_col = None;
        self.active_cell = None;
        self.cell_range = None;
        self.selected_raw_rows.clear();
        self.selection_anchor = None;
    }

    #[inline]
    pub fn rows(&self) -> &CellRows {
        self.backing
            .as_deref()
            .map(|r| &r.rows)
            .unwrap_or(&EMPTY_CELL_ROWS)
    }

    fn row_has_locator(&self, raw_row: usize) -> bool {
        let Some(res) = self.backing.as_deref() else {
            return false;
        };
        if !res.row_locators.is_empty() {
            return res
                .row_locators
                .get(raw_row)
                .and_then(|l| l.as_ref())
                .is_some();
        }
        if !res.edit_pk_columns.is_empty()
            && let Some(row) = res.rows.get(raw_row)
        {
            return res
                .edit_pk_columns
                .iter()
                .all(|(_, ci)| row.get(*ci).is_some_and(|v| !v.is_null()));
        }
        false
    }

    pub fn load(&mut self, result: &SqlResult, tokens: ThemeTokens) {
        self.load_shared(Arc::new(result.clone()), tokens, false);
    }

    pub fn load_shared(
        &mut self,
        result: Arc<SqlResult>,
        tokens: ThemeTokens,
        preserve_query: bool,
    ) {
        self.columns = result.columns.clone();
        self.edit_table = result.edit_table.clone();
        self.pageable = result.pageable;
        self.editable = result.editable && result.edit_table.is_some();
        self.col_initial_widths = self
            .columns
            .iter()
            .enumerate()
            .map(|(idx, col)| {
                let show_lock = self.editable && !col.editable;
                estimate_result_column_width(col, &result.rows, idx, show_lock)
            })
            .collect();
        self.col_semantic_hints = self
            .columns
            .iter()
            .map(|col| zql_ui_shell::classify_column_type_hint(col.type_name.as_deref()))
            .collect();
        let row_len = result.rows.len();
        self.backing = Some(result);
        self.pending_edits.clear();
        self.editing_row = None;
        self.editing_focus_col = None;
        self.row_edit_inputs.clear();
        self.selected_raw_rows.clear();
        self.selection_anchor = None;
        self.cell_range = None;
        self.tokens = tokens;
        if !preserve_query {
            self.filter_text.clear();
            self.column_filters.clear();
            self.sort_col = None;
            self.active_cell = None;
        } else {
            self.active_cell = None;
        }
        if preserve_query && self.can_pushdown() {
            // Rows are already filtered/sorted on the server by `query_page`.
            self.visible_indices = (0..row_len).collect();
        } else {
            self.rebuild_visible();
        }
    }

    /// True when sort/filter can be pushed down to the database server via `SqlService::query_page`.
    pub fn can_pushdown(&self) -> bool {
        self.pageable && !self.has_duplicate_column_names() && !self.columns.is_empty()
    }

    /// Build a `TableQuery` representing the active per-column filters (or quick-filter) and sort
    /// state for server pushdown.
    pub fn build_pushdown_query(&self) -> TableQuery {
        let mut query = TableQuery {
            filter_logic: if !self.column_filters.is_empty() {
                self.column_filter_logic
            } else {
                FilterLogic::Or
            },
            filters: Vec::new(),
            sorts: Vec::new(),
        };
        if !self.column_filters.is_empty() {
            query.filters.extend(self.column_filters.iter().cloned());
        } else {
            let kw = self.filter_text.trim();
            if !kw.is_empty() {
                for col in &self.columns {
                    query.filters.push(TableFilterRule {
                        column: col.label.clone(),
                        operator: FilterOperator::Contains,
                        value: Some(kw.to_string()),
                        second_value: None,
                        values: Vec::new(),
                    });
                }
            }
        }
        if let Some((col_ix, direction)) = self.sort_col
            && let Some(col) = self.columns.get(col_ix)
        {
            query.sorts.push(TableSortRule {
                column: col.label.clone(),
                direction,
            });
        }
        query
    }

    pub fn can_edit_cell(&self, raw_row: usize, data_col: usize) -> bool {
        !self.committing
            && self.editable
            && self.row_has_locator(raw_row)
            && self.columns.get(data_col).is_some_and(|c| c.editable)
    }

    pub fn can_edit_row(&self, raw_row: usize) -> bool {
        !self.committing
            && self.editable
            && self.row_has_locator(raw_row)
            && self.columns.iter().any(|c| c.editable)
    }

    /// Stage a cell edit while enforcing `committing`, `NOT NULL`, Oracle empty-string semantics,
    /// and revert-to-original deduplication (`P2-8`, `P-10`).
    pub fn stage_edit(
        &mut self,
        raw_row: usize,
        data_col: usize,
        val: CellValue,
    ) -> StageEditOutcome {
        if !self.can_edit_cell(raw_row, data_col) {
            return StageEditOutcome::BlockedNotEditable;
        }
        let col_nullable = self.columns.get(data_col).is_none_or(|c| c.nullable);
        if val.is_null() && !col_nullable {
            return StageEditOutcome::BlockedNotNull;
        }
        let oracle_empty = matches!(&val, CellValue::String(s) if s.is_empty())
            && is_oracle_empty_as_null(self.db_type);
        if oracle_empty && !col_nullable {
            return StageEditOutcome::BlockedOracleEmptyOnNotNull;
        }
        let orig = self.rows().get(raw_row).and_then(|r| r.get(data_col));
        if orig == Some(&val) {
            self.pending_edits.remove(&(raw_row, data_col));
            return StageEditOutcome::RevertedToOriginal;
        }
        self.pending_edits.insert((raw_row, data_col), val);
        if oracle_empty {
            StageEditOutcome::StagedOracleEmptyHint
        } else {
            StageEditOutcome::Staged
        }
    }

    pub fn rebuild_visible(&mut self) {
        let kw = self.filter_text.trim().to_ascii_lowercase();
        // 重名列沿用原映射的最后一列，未知列仍视为匹配。
        let filters: Vec<_> = self
            .column_filters
            .iter()
            .map(|rule| {
                let index = self
                    .columns
                    .iter()
                    .rposition(|c| c.label.eq_ignore_ascii_case(&rule.column));
                (index, rule)
            })
            .collect();

        let all_rows = self
            .backing
            .as_deref()
            .map(|r| &r.rows)
            .unwrap_or(&EMPTY_CELL_ROWS);
        let indices = &mut self.visible_indices;
        indices.clear();
        indices.extend(0..all_rows.len());
        if !kw.is_empty() || !filters.is_empty() {
            let mut scratch = String::new();
            indices.retain(|&rix| {
                let row = &all_rows[rix];
                if !kw.is_empty()
                    && !row.iter().any(|cell| {
                        match cell {
                            CellValue::Null => return false,
                            CellValue::String(value) => {
                                scratch.clear();
                                scratch.push_str(value);
                            }
                            _ => {
                                scratch.clear();
                                write!(scratch, "{cell}").expect("writing to String cannot fail");
                            }
                        }
                        scratch.make_ascii_lowercase();
                        scratch.contains(&kw)
                    })
                {
                    return false;
                }
                let eval_rule = |(index, rule): &(Option<usize>, &TableFilterRule)| {
                    index.is_none_or(|ci| {
                        cell_matches_filter_rule(row.get(ci).unwrap_or(&CellValue::Null), rule)
                    })
                };
                filters.is_empty()
                    || match self.column_filter_logic {
                        FilterLogic::And => filters.iter().all(eval_rule),
                        FilterLogic::Or => filters.iter().any(eval_rule),
                    }
            });
        }

        if let Some((col_ix, dir)) = self.sort_col {
            indices.sort_by(|&a, &b| {
                let va = all_rows[a].get(col_ix);
                let vb = all_rows[b].get(col_ix);
                let ord = cmp_cell_values(va, vb);
                match dir {
                    SortDirection::Asc => ord,
                    SortDirection::Desc => ord.reverse(),
                }
            });
        }
        self.prune_hidden_selected_rows();
    }

    pub fn prune_hidden_selected_rows(&mut self) {
        if self.visible_indices.is_empty() {
            self.cell_range = None;
            self.active_cell = None;
        } else if let Some(range) = self.cell_range {
            let max_r = self.visible_indices.len() - 1;
            let max_c = self.columns.len().saturating_sub(1);
            self.cell_range = Some(CellRangeSelection {
                anchor: (range.anchor.0.min(max_r), range.anchor.1.min(max_c)),
                focus: (range.focus.0.min(max_r), range.focus.1.min(max_c)),
            });
        }
        if self.selected_raw_rows.is_empty() && self.selection_anchor.is_none() {
            return;
        }
        let visible_set: HashSet<usize> = self.visible_indices.iter().copied().collect();
        self.selected_raw_rows.retain(|r| visible_set.contains(r));
        if self
            .selection_anchor
            .is_some_and(|anchor| !visible_set.contains(&anchor))
        {
            self.selection_anchor = self.ordered_selected_raw_rows().first().copied();
        }
    }

    pub fn is_visible_row_selected(&self, visible_row_ix: usize) -> bool {
        self.visible_indices
            .get(visible_row_ix)
            .is_some_and(|raw| self.selected_raw_rows.contains(raw))
    }

    /// Return selected raw row indices ordered according to the currently displayed `visible_indices`.
    pub fn ordered_selected_raw_rows(&self) -> Vec<usize> {
        if self.selected_raw_rows.is_empty() {
            return Vec::new();
        }
        self.visible_indices
            .iter()
            .copied()
            .filter(|raw| self.selected_raw_rows.contains(raw))
            .collect()
    }

    /// Toggle a row (or extend range from `selection_anchor` when `range_extend` is true).
    pub fn toggle_select_visible_row(&mut self, visible_row_ix: usize, range_extend: bool) {
        let Some(&clicked_raw) = self.visible_indices.get(visible_row_ix) else {
            return;
        };
        self.cell_range = None;
        if range_extend
            && let Some(anchor_raw) = self.selection_anchor
            && let Some(anchor_vis) = self.visible_indices.iter().position(|&r| r == anchor_raw)
        {
            let lo = anchor_vis.min(visible_row_ix);
            let hi = anchor_vis.max(visible_row_ix);
            for &raw in &self.visible_indices[lo..=hi] {
                self.selected_raw_rows.insert(raw);
            }
            return;
        }
        if !self.selected_raw_rows.remove(&clicked_raw) {
            self.selected_raw_rows.insert(clicked_raw);
            self.selection_anchor = Some(clicked_raw);
        } else if self.selection_anchor == Some(clicked_raw) {
            self.selection_anchor = self.ordered_selected_raw_rows().first().copied();
        }
    }

    pub fn select_single_visible_row(&mut self, visible_row_ix: usize) {
        let Some(&raw) = self.visible_indices.get(visible_row_ix) else {
            return;
        };
        self.cell_range = None;
        self.selected_raw_rows.clear();
        self.selected_raw_rows.insert(raw);
        self.selection_anchor = Some(raw);
    }

    pub fn select_all_visible(&mut self) {
        self.cell_range = None;
        self.selected_raw_rows = self.visible_indices.iter().copied().collect();
        self.selection_anchor = self.visible_indices.first().copied();
    }

    pub fn clear_row_selection(&mut self) {
        self.selected_raw_rows.clear();
        self.selection_anchor = None;
    }

    pub fn clear_all_selections(&mut self) {
        self.clear_row_selection();
        self.cell_range = None;
    }

    /// 提取当前激活的选择区域（优先整行复选框，其次二维单元格框选，最后回退到当前单格），返回 `(选中列元数据, 选中子矩阵数据)`。
    pub fn extract_copy_selection(&self) -> Option<(Vec<ResultColumn>, Vec<Vec<CellValue>>)> {
        if self.columns.is_empty() || self.visible_indices.is_empty() {
            return None;
        }
        if !self.selected_raw_rows.is_empty() {
            let ordered = self.ordered_selected_raw_rows();
            if !ordered.is_empty() {
                let rows = ordered
                    .into_iter()
                    .map(|raw_row| {
                        (0..self.columns.len())
                            .map(|ci| self.effective_cell(raw_row, ci))
                            .collect()
                    })
                    .collect();
                return Some((self.columns.clone(), rows));
            }
        }
        if let Some(range) = self.cell_range {
            let ((r0, r1), (c0, c1)) = range.normalized();
            let max_r = self.visible_indices.len() - 1;
            let max_c = self.columns.len() - 1;
            let r0 = r0.min(max_r);
            let r1 = r1.min(max_r);
            let c0 = c0.min(max_c);
            let c1 = c1.min(max_c);
            let cols = self.columns[c0..=c1].to_vec();
            let mut rows = Vec::with_capacity(r1 - r0 + 1);
            for vis_r in r0..=r1 {
                if let Some(&raw_r) = self.visible_indices.get(vis_r) {
                    let row_slice = (c0..=c1).map(|ci| self.effective_cell(raw_r, ci)).collect();
                    rows.push(row_slice);
                }
            }
            if !rows.is_empty() {
                return Some((cols, rows));
            }
        }
        if let Some((vis_r, tbl_c)) = self.active_cell
            && tbl_c >= 1
        {
            let data_c = tbl_c - 1;
            if let (Some(&raw_r), Some(col)) =
                (self.visible_indices.get(vis_r), self.columns.get(data_c))
            {
                return Some((
                    vec![col.clone()],
                    vec![vec![self.effective_cell(raw_r, data_c)]],
                ));
            }
        }
        None
    }

    pub fn toggle_select_all_visible(&mut self) {
        let total = self.visible_indices.len();
        if total > 0 && self.selected_raw_rows.len() == total {
            self.clear_row_selection();
        } else {
            self.select_all_visible();
        }
    }

    /// 零拷贝借用指定单元格（优先返回已暂存的行内编辑值，否则借用底层 `Arc<SqlResult>` 行切片）。
    #[inline]
    pub fn effective_cell_ref(&self, raw_row: usize, col_ix: usize) -> Option<&CellValue> {
        if let Some(edited) = self.pending_edits.get(&(raw_row, col_ix)) {
            return Some(edited);
        }
        self.rows().get(raw_row).and_then(|r| r.get(col_ix))
    }

    pub fn effective_cell(&self, raw_row: usize, col_ix: usize) -> CellValue {
        self.effective_cell_ref(raw_row, col_ix)
            .cloned()
            .unwrap_or(CellValue::Null)
    }

    pub fn has_duplicate_column_names(&self) -> bool {
        let mut seen = HashSet::new();
        for c in &self.columns {
            if !seen.insert(c.label.to_ascii_lowercase()) {
                return true;
            }
        }
        false
    }

    /// Resolve the active data column index (0-based into `self.columns`) for context menus
    /// based on the clicked/selected cell, defaulting to 0 only when no data cell is active.
    pub fn active_data_col_for_row(&self, visible_row_ix: usize) -> usize {
        if let Some((r, table_col)) = self.active_cell
            && r == visible_row_ix
            && table_col >= 1
            && (table_col - 1) < self.columns.len()
        {
            return table_col - 1;
        }
        if let Some((_, table_col)) = self.active_cell
            && table_col >= 1
            && (table_col - 1) < self.columns.len()
        {
            return table_col - 1;
        }
        0
    }
}

impl TableDelegate for SqlResultTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        // Col 0 is row number `#`
        self.columns.len() + 1
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.visible_indices.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        if col_ix == 0 {
            return Column::new("__row_num__", "#")
                .width(px(RESULT_LEAD_COL_WIDTH))
                .min_width(px(46.0))
                .max_width(px(84.0))
                .p_0()
                .fixed_left()
                .resizable(false)
                .movable(false)
                .selectable(false);
        }
        let data_idx = col_ix - 1;
        let col = &self.columns[data_idx];
        let init_w = self
            .col_initial_widths
            .get(data_idx)
            .copied()
            .unwrap_or_else(|| {
                estimate_result_column_width(
                    col,
                    self.rows(),
                    data_idx,
                    self.editable && !col.editable,
                )
            });
        let mut c = Column::new(col.key.clone(), col.label.clone())
            .width(px(init_w))
            .min_width(px(84.0))
            .max_width(px(640.0))
            .p_0()
            .sortable()
            .resizable(true);
        if let Some((sc, dir)) = self.sort_col
            && sc == data_idx
        {
            c = match dir {
                SortDirection::Asc => c.ascending(),
                SortDirection::Desc => c.descending(),
            };
        }
        c
    }

    fn fit_column(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        if col_ix == 0 {
            return None;
        }
        let data_idx = col_ix - 1;
        let col = self.columns.get(data_idx)?;
        let lock_px = if self.editable && !col.editable {
            14.0
        } else {
            0.0
        };
        let mut max_w = visual_text_width_px(&col.label, 128) + SPACE_MD * 2.0 + 30.0 + lock_px;
        for &raw_row in self.visible_indices.iter().take(200) {
            let cell = self.effective_cell(raw_row, data_idx);
            let w = match cell {
                CellValue::Null | CellValue::Bool(_) => 52.0,
                other => {
                    let s = other.as_display_string();
                    let line = s.lines().next().unwrap_or("");
                    visual_text_width_px(line, 120) + SPACE_MD * 2.0 + 12.0
                }
            };
            if w > max_w {
                max_w = w;
            }
        }
        Some(px(max_w.clamp(84.0, 640.0)))
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if col_ix == 0 {
            return;
        }
        self.sort_col = match sort {
            ColumnSort::Ascending => Some((col_ix - 1, SortDirection::Asc)),
            ColumnSort::Descending => Some((col_ix - 1, SortDirection::Desc)),
            ColumnSort::Default => None,
        };
        if self.can_pushdown()
            && let Some(cb) = self.on_pushdown_change.clone()
        {
            cb(window, cx);
            cx.notify();
            return;
        }
        self.rebuild_visible();
        cx.notify();
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> Stateful<gpui_kit::Div> {
        let mut tr = div()
            .id(("sql-res-row", row_ix))
            .group(SharedString::from(format!("sql-res-tr-{row_ix}")));
        let is_editing_row = self
            .visible_indices
            .get(row_ix)
            .is_some_and(|&rr| self.editing_row == Some(rr));
        if is_editing_row {
            let alpha = if self.tokens.mode.is_dark() {
                0.16
            } else {
                0.08
            };
            tr = tr.bg(ThemeTokens::color_alpha(self.tokens.primary, alpha));
        } else if self.is_visible_row_selected(row_ix) {
            let alpha = if self.tokens.mode.is_dark() {
                0.16
            } else {
                0.09
            };
            tr = tr.bg(ThemeTokens::color_alpha(self.tokens.primary, alpha));
        }
        tr
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if col_ix == 0 {
            let total = self.visible_indices.len();
            let sel_count = self.selected_raw_rows.len();
            let all_sel = total > 0 && sel_count == total;
            let partial_sel = sel_count > 0 && !all_sel;
            let active_box = all_sel || partial_sel;
            let tokens = self.tokens.clone();
            let on_toggle_all = self.on_toggle_all_rows.clone();
            let th_group = SharedString::from("sql-res-th-0");
            let root = div()
                .id("res-select-all-th")
                .group(th_group.clone())
                .relative()
                .w(px(RESULT_LEAD_COL_WIDTH))
                .h_full()
                .mr(px(-8.0))
                .flex_shrink_0()
                .px(px(SPACE_SM))
                .flex()
                .items_center()
                .justify_end()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    if let Some(ref cb) = on_toggle_all {
                        cb(window, cx);
                    }
                });
            if active_box {
                return root
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(ICON_SM))
                                    .h(px(ICON_SM))
                                    .flex_shrink_0()
                                    .rounded(ThemeTokens::radius_xs())
                                    .bg(ThemeTokens::color(tokens.primary))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(if all_sel {
                                            IconName::Check
                                        } else {
                                            IconName::Minus
                                        })
                                        .size(px(ICON_XS))
                                        .text_color(
                                            ThemeTokens::color(tokens.primary_foreground()),
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element();
            }
            return root
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.line_number))
                        .group_hover(th_group.clone(), |s| s.opacity(0.0))
                        .child("#"),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.0)
                        .group_hover(th_group, |s| s.opacity(1.0))
                        .child(
                            div()
                                .w(px(ICON_SM))
                                .h(px(ICON_SM))
                                .rounded(ThemeTokens::radius_xs())
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_strong))
                                .bg(ThemeTokens::color(tokens.surface_raised)),
                        ),
                )
                .into_any_element();
        }
        let col_meta = self.columns.get(col_ix - 1);
        let label = col_meta.map(|c| c.label.clone()).unwrap_or_default();
        let is_readonly_col = self.editable && col_meta.is_some_and(|c| !c.editable);
        let align_right = zql_ui_shell::column_values_align_right(
            self.visible_indices
                .iter()
                .filter_map(|&raw| self.effective_cell_ref(raw, col_ix - 1)),
        );
        let tip_text = col_meta
            .map(|c| format_result_column_tooltip_for(c, self.editable, self.locale))
            .unwrap_or_else(|| label.clone());

        let mut th = div()
            .id(("sql-res-th", col_ix))
            .w_full()
            .h_full()
            .min_w_0()
            .px(px(SPACE_MD))
            .border_r_1()
            .border_color(ThemeTokens::color(self.tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_XS))
            .tooltip(move |window, cx| Tooltip::new(tip_text.clone()).build(window, cx));
        let mut label_el = div()
            .min_w_0()
            .flex_1()
            .truncate()
            .text_size(px(FONT_SM))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(ThemeTokens::color(self.tokens.text));
        if align_right {
            label_el = label_el.text_right();
        }
        th = th.child(label_el.child(label));
        if is_readonly_col {
            th = th.child(
                Icon::new(IconName::Lock)
                    .size(px(10.0))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(self.tokens.readonly_accent)),
            );
        }
        th.into_any_element()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(&raw_row) = self.visible_indices.get(row_ix) else {
            return div().into_any_element();
        };
        let mono_font = cx.theme().mono_font_family.clone();
        if col_ix == 0 {
            let selected = self.selected_raw_rows.contains(&raw_row);
            let tokens = self.tokens.clone();
            let on_toggle_row = self.on_toggle_row.clone();
            let tr_group = SharedString::from(format!("sql-res-tr-{row_ix}"));
            let lead = div()
                .id(("res-sel-cell", row_ix))
                .relative()
                .w_full()
                .h_full()
                .px(px(SPACE_SM))
                .border_r_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .justify_end()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(ref cb) = on_toggle_row {
                        cb(row_ix, ev.modifiers.shift, window, cx);
                    }
                });
            if selected {
                return lead
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(2.5))
                            .bg(ThemeTokens::color(tokens.primary)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(ICON_SM))
                                    .h(px(ICON_SM))
                                    .flex_shrink_0()
                                    .rounded(ThemeTokens::radius_xs())
                                    .bg(ThemeTokens::color(tokens.primary))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::Check).size(px(ICON_XS)).text_color(
                                            ThemeTokens::color(tokens.primary_foreground()),
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element();
            }
            return lead
                .child(
                    div()
                        .text_right()
                        .font_family(mono_font)
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.line_number))
                        .group_hover(tr_group.clone(), |s| s.opacity(0.0))
                        .child(format!("{}", raw_row + 1)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.0)
                        .group_hover(tr_group, |s| s.opacity(1.0))
                        .child(
                            div()
                                .w(px(ICON_SM))
                                .h(px(ICON_SM))
                                .rounded(ThemeTokens::radius_xs())
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_strong))
                                .bg(ThemeTokens::color(tokens.surface_raised)),
                        ),
                )
                .into_any_element();
        }
        let data_col = col_ix - 1;
        if self.editing_row == Some(raw_row)
            && let Some(inp) = self.row_edit_inputs.get(&data_col).cloned()
        {
            let is_focused_col = self.editing_focus_col == Some(data_col);
            if is_focused_col {
                return div()
                    .id(("sql-res-edit-cell", raw_row * 1024 + data_col))
                    .w_full()
                    .h_full()
                    .px(px(SPACE_2XS))
                    .border_r_1()
                    .border_color(ThemeTokens::color(self.tokens.border_subtle))
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(Input::new(&inp).small().bordered(true))
                    .into_any_element();
            }
            let draft_txt = inp.read(cx).value().to_string();
            return div()
                .id(("sql-res-edit-peer", raw_row * 1024 + data_col))
                .w_full()
                .h_full()
                .px(px(SPACE_MD))
                .border_r_1()
                .border_color(ThemeTokens::color(self.tokens.border_subtle))
                .flex()
                .items_center()
                .cursor_text()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    inp.update(cx, |i, cx| i.focus(window, cx));
                })
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(FONT_GRID))
                        .text_color(ThemeTokens::color(self.tokens.text))
                        .child(draft_txt),
                )
                .into_any_element();
        }

        let is_edited = self.pending_edits.contains_key(&(raw_row, data_col));
        let val = self
            .effective_cell_ref(raw_row, data_col)
            .unwrap_or(&CellValue::Null);
        let col_hint = self
            .col_semantic_hints
            .get(data_col)
            .copied()
            .unwrap_or_default();
        let range_edges = self.cell_range.and_then(|range| {
            let ((r0, r1), (c0, c1)) = range.normalized();
            (row_ix >= r0 && row_ix <= r1 && data_col >= c0 && data_col <= c1).then_some((
                row_ix == r0,
                row_ix == r1,
                data_col == c0,
                data_col == c1,
            ))
        });
        let on_cell_down = self.on_cell_mouse_down.clone();

        let mut cell_wrap = div()
            .id(("sql-res-cell", raw_row * 1024 + data_col))
            .relative()
            .w_full()
            .h_full()
            .px(px(SPACE_MD))
            .border_r_1()
            .border_color(ThemeTokens::color(self.tokens.border_subtle))
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if let Some(ref cb) = on_cell_down {
                    cb(
                        row_ix,
                        data_col,
                        ev.modifiers.shift,
                        ev.click_count,
                        ev.position,
                        window,
                        cx,
                    );
                }
            });

        if is_edited {
            cell_wrap = cell_wrap
                .bg(ThemeTokens::color(self.tokens.row_update_bg))
                .child(
                    div()
                        .absolute()
                        .right(px(2.0))
                        .top(px(2.0))
                        .size(px(5.0))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(self.tokens.cell_dirty_corner)),
                );
        } else if range_edges.is_some() {
            let sel_alpha = if self.tokens.mode.is_dark() {
                0.22
            } else {
                0.12
            };
            cell_wrap = cell_wrap.bg(ThemeTokens::color_alpha(self.tokens.primary, sel_alpha));
        }

        if let Some((top_edge, bottom_edge, left_edge, right_edge)) = range_edges {
            let border_c = ThemeTokens::color(self.tokens.primary);
            if top_edge {
                cell_wrap = cell_wrap.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .h(px(1.5))
                        .bg(border_c),
                );
            }
            if bottom_edge {
                cell_wrap = cell_wrap.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(1.5))
                        .bg(border_c),
                );
            }
            if left_edge {
                cell_wrap = cell_wrap.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(px(1.5))
                        .bg(border_c),
                );
            }
            if right_edge {
                cell_wrap = cell_wrap.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(1.5))
                        .bg(border_c),
                );
            }
        }

        let cell_content = if val.is_null() {
            cell_wrap.child(null_pill(is_edited, &self.tokens))
        } else if let CellValue::Bool(b) = *val {
            cell_wrap.child(render_bool_pill(b, is_edited, mono_font, &self.tokens))
        } else {
            let is_numeric = matches!(val, CellValue::Int(_) | CellValue::Float(_));
            if !is_numeric && matches!(val, CellValue::String(s) if s.is_empty()) {
                cell_wrap.child(
                    div()
                        .h(px(BADGE_HEIGHT - SPACE_2XS))
                        .px(px(SPACE_XS))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color(self.tokens.surface_inset))
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .font_family(mono_font)
                        .text_size(px(FONT_XS))
                        .line_height(px(BADGE_HEIGHT - SPACE_2XS))
                        .text_color(ThemeTokens::color(if is_edited {
                            self.tokens.warning
                        } else {
                            self.tokens.text_muted
                        }))
                        .child("\"\""),
                )
            } else {
                // 单行网格缩略展示：安全按 UTF-8 字符上限截断并折叠换行/制表，完整原文保留供双击查看器与复制导出。
                let display_cow = zql_ui_shell::format_cell_value_for_grid(val);
                let semantic_color = if is_numeric {
                    self.tokens.code_number
                } else {
                    classify_string_cell_accent_with_hint(
                        display_cow.as_ref(),
                        col_hint,
                        &self.tokens,
                    )
                };
                let use_mono = is_numeric || semantic_color != self.tokens.text;
                let text_color = if is_edited {
                    self.tokens.warning
                } else {
                    semantic_color
                };
                let mut el = div()
                    .w_full()
                    .truncate()
                    .text_size(px(FONT_GRID))
                    .text_color(ThemeTokens::color(text_color));
                if use_mono {
                    el = el.font_family(mono_font);
                }
                if is_numeric {
                    el = el.text_right();
                }
                cell_wrap.child(el.child(display_cow.into_owned()))
            }
        };

        let table_ent = cx.entity().clone();
        cell_content
            .context_menu(move |menu: PopupMenu, _window, cx| {
                table_ent.update(cx, |st, cx| {
                    let del = st.delegate_mut();
                    del.active_cell = Some((row_ix, col_ix));
                    let in_existing_range =
                        del.cell_range.is_some_and(|r| r.contains(row_ix, data_col));
                    if del.selected_raw_rows.is_empty() && !in_existing_range {
                        del.cell_range = Some(CellRangeSelection::single(row_ix, data_col));
                    }
                    cx.notify();
                });
                let del = table_ent.read(cx).delegate();
                let locale = del.locale;
                let col_label = del
                    .columns
                    .get(data_col)
                    .map(|c| c.label.clone())
                    .unwrap_or_else(|| i18n_grid::format_fallback_col_name(data_col + 1, locale));
                let row_vals: Vec<CellValue> = (0..del.columns.len())
                    .map(|ci| del.effective_cell(raw_row, ci))
                    .collect();
                let active_cell_text = row_vals
                    .get(data_col)
                    .map(|c| {
                        if c.is_null() {
                            "NULL".to_string()
                        } else {
                            c.as_display_string()
                        }
                    })
                    .unwrap_or_default();
                let selected_raw = del.ordered_selected_raw_rows();
                let selected_count = selected_raw.len();
                let range_selection = del.extract_copy_selection();
                let range_dims = del
                    .cell_range
                    .map(|r| r.dimensions())
                    .filter(|&(rc, cc)| rc > 1 || cc > 1);
                let on_view = del.on_request_view_cell.clone();
                let on_edit = del.on_request_edit_cell.clone();
                let on_stage = del.on_stage_cell.clone();
                let on_batch_null = del.on_batch_set_null.clone();
                let on_undo = del.on_undo_cell_edit.clone();
                let db_type = del.db_type;
                let col_nullable = del.columns.get(data_col).is_none_or(|c| c.nullable);
                let oracle_empty_blocked = is_oracle_empty_as_null(db_type) && !col_nullable;
                let can_edit_row = del.can_edit_row(raw_row);
                let can_edit_cell = del.can_edit_cell(raw_row, data_col);
                let has_pending_cell = del.pending_edits.contains_key(&(raw_row, data_col));
                let row_in_selection = del.selected_raw_rows.contains(&raw_row);
                let edit_tbl_name =
                    resolve_copy_insert_table(del.edit_table.as_deref(), &del.columns);
                let cols_for_menu = del.columns.clone();

                let t_row_tsv = row_vals.clone();
                let t_row_pipe = row_vals.clone();
                let t_row_ins = row_vals;
                let cols_row_ins = cols_for_menu.clone();
                let tbl_row_ins = edit_tbl_name.clone();
                let t_col_copy = table_ent.clone();

                let mut menu = menu
                    .min_w(px(260.0))
                    .item(
                        PopupMenuItem::new(i18n_grid::format_ctx_view_cell(&col_label, locale))
                            .icon(IconName::Braces)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cb) = on_view {
                                    cb(raw_row, data_col, window, cx);
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new(i18n_grid::format_ctx_copy_cell(&col_label, locale))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    active_cell_text.clone(),
                                ));
                            }),
                    );

                if let (Some((r_cnt, c_cnt)), Some((sel_cols, sel_rows))) =
                    (range_dims, range_selection)
                {
                    let sel_tbl = resolve_copy_insert_table(del.edit_table.as_deref(), &sel_cols);
                    let c1 = sel_cols.clone();
                    let r1 = sel_rows.clone();
                    let c2 = sel_cols.clone();
                    let r2 = sel_rows.clone();
                    let c3 = sel_cols.clone();
                    let r3 = sel_rows.clone();
                    let c4 = sel_cols;
                    let r4 = sel_rows;
                    menu = menu
                        .separator()
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_range_tsv(
                                r_cnt, c_cnt, locale,
                            ))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_selection_for_copy(
                                        ResultCopyFormat::Tsv,
                                        None,
                                        "query_result",
                                        &c1,
                                        &r1,
                                    ),
                                ));
                            }),
                        )
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_range_pipe(
                                r_cnt, c_cnt, locale,
                            ))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_selection_for_copy(
                                        ResultCopyFormat::Pipe,
                                        None,
                                        "query_result",
                                        &c2,
                                        &r2,
                                    ),
                                ));
                            }),
                        )
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_range_md(
                                r_cnt, c_cnt, locale,
                            ))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_selection_for_copy(
                                        ResultCopyFormat::Markdown,
                                        None,
                                        "query_result",
                                        &c3,
                                        &r3,
                                    ),
                                ));
                            }),
                        )
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_range_insert(
                                r_cnt, c_cnt, locale,
                            ))
                            .icon(IconName::FileCode)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_selection_for_copy(
                                        ResultCopyFormat::InsertSql,
                                        db_type,
                                        &sel_tbl,
                                        &c4,
                                        &r4,
                                    ),
                                ));
                            }),
                        )
                        .separator();
                }

                menu = menu
                    .item(
                        PopupMenuItem::new(ResultGridMsg::CtxCopyRowTsv.get(locale))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                let tsv =
                                    format_rows_delimited(std::slice::from_ref(&t_row_tsv), "\t");
                                cx.write_to_clipboard(ClipboardItem::new_string(tsv));
                            }),
                    )
                    .item(
                        PopupMenuItem::new(ResultGridMsg::CtxCopyRowPipe.get(locale))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                let pipe =
                                    format_rows_delimited(std::slice::from_ref(&t_row_pipe), "|");
                                cx.write_to_clipboard(ClipboardItem::new_string(pipe));
                            }),
                    )
                    .item(
                        PopupMenuItem::new(ResultGridMsg::CtxCopyRowInsert.get(locale))
                            .icon(IconName::FileCode)
                            .on_click(move |_, _, cx| {
                                let sql = format_sql_inserts_quoted(
                                    db_type,
                                    &tbl_row_ins,
                                    &cols_row_ins,
                                    std::slice::from_ref(&t_row_ins),
                                );
                                cx.write_to_clipboard(ClipboardItem::new_string(sql));
                            }),
                    );

                if selected_count > 0 {
                    let t_sel_tsv = table_ent.clone();
                    let sel_rows_1 = selected_raw.clone();
                    let t_sel_pipe = table_ent.clone();
                    let sel_rows_2 = selected_raw.clone();
                    let t_sel_sql = table_ent.clone();
                    let sel_rows_3 = selected_raw.clone();
                    let tbl_sel_ins = edit_tbl_name;
                    let cols_sel_ins = cols_for_menu;
                    menu = menu
                        .separator()
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_selected_tsv(
                                selected_count,
                                locale,
                            ))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                let del = t_sel_tsv.read(cx).delegate();
                                let vals: Vec<Vec<CellValue>> = sel_rows_1
                                    .iter()
                                    .map(|&r| {
                                        (0..del.columns.len())
                                            .map(|ci| del.effective_cell(r, ci))
                                            .collect()
                                    })
                                    .collect();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_rows_delimited(&vals, "\t"),
                                ));
                            }),
                        )
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_selected_pipe(
                                selected_count,
                                locale,
                            ))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                let del = t_sel_pipe.read(cx).delegate();
                                let vals: Vec<Vec<CellValue>> = sel_rows_2
                                    .iter()
                                    .map(|&r| {
                                        (0..del.columns.len())
                                            .map(|ci| del.effective_cell(r, ci))
                                            .collect()
                                    })
                                    .collect();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_rows_delimited(&vals, "|"),
                                ));
                            }),
                        )
                        .item(
                            PopupMenuItem::new(i18n_grid::format_ctx_copy_selected_insert(
                                selected_count,
                                locale,
                            ))
                            .icon(IconName::FileCode)
                            .on_click(move |_, _, cx| {
                                let del = t_sel_sql.read(cx).delegate();
                                let vals: Vec<Vec<CellValue>> = sel_rows_3
                                    .iter()
                                    .map(|&r| {
                                        (0..del.columns.len())
                                            .map(|ci| del.effective_cell(r, ci))
                                            .collect()
                                    })
                                    .collect();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    format_sql_inserts_quoted(
                                        db_type,
                                        &tbl_sel_ins,
                                        &cols_sel_ins,
                                        &vals,
                                    ),
                                ));
                            }),
                        );
                }

                menu = menu.item(
                    PopupMenuItem::new(i18n_grid::format_ctx_copy_column_all(&col_label, locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            let del = t_col_copy.read(cx).delegate();
                            let col_values = del
                                .visible_indices
                                .iter()
                                .map(|&r| {
                                    let c = del.effective_cell(r, data_col);
                                    if c.is_null() {
                                        "NULL".to_string()
                                    } else {
                                        c.as_display_string()
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            cx.write_to_clipboard(ClipboardItem::new_string(col_values));
                        }),
                );

                if can_edit_row {
                    menu = menu.separator().item(
                        PopupMenuItem::new(ResultGridMsg::CtxEditRow.get(locale))
                            .icon(IconName::Pencil)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cb) = on_edit {
                                    cb(raw_row, data_col, window, cx);
                                }
                            }),
                    );
                }

                if can_edit_cell {
                    let t_null = table_ent.clone();
                    let on_stage_null = on_stage.clone();
                    menu = menu.item(
                        PopupMenuItem::new(ResultGridMsg::CtxSetNull.get(locale))
                            .icon(IconName::CircleSlash)
                            .disabled(!col_nullable)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cb) = on_stage_null {
                                    cb(raw_row, data_col, CellValue::Null, window, cx);
                                } else {
                                    t_null.update(cx, |st, cx| {
                                        st.delegate_mut().stage_edit(
                                            raw_row,
                                            data_col,
                                            CellValue::Null,
                                        );
                                        st.refresh(cx);
                                    });
                                }
                            }),
                    );

                    if selected_count > 1 && row_in_selection {
                        let t_batch_null = table_ent.clone();
                        let batch_rows = selected_raw.clone();
                        let on_batch_cb = on_batch_null.clone();
                        menu = menu.item(
                            PopupMenuItem::new(i18n_grid::format_ctx_batch_set_null(
                                selected_count,
                                &col_label,
                                locale,
                            ))
                            .icon(IconName::CircleSlash)
                            .disabled(!col_nullable)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cb) = on_batch_cb {
                                    cb(batch_rows.clone(), data_col, window, cx);
                                } else {
                                    t_batch_null.update(cx, |st, cx| {
                                        for &r in &batch_rows {
                                            st.delegate_mut().stage_edit(
                                                r,
                                                data_col,
                                                CellValue::Null,
                                            );
                                        }
                                        st.refresh(cx);
                                    });
                                }
                            }),
                        );
                    }

                    let t_empty = table_ent.clone();
                    let on_stage_empty = on_stage.clone();
                    menu = menu.item(
                        PopupMenuItem::new(ResultGridMsg::CtxSetEmptyString.get(locale))
                            .icon(IconName::Minus)
                            .disabled(oracle_empty_blocked)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cb) = on_stage_empty {
                                    cb(raw_row, data_col, CellValue::from_string(""), window, cx);
                                } else {
                                    t_empty.update(cx, |st, cx| {
                                        st.delegate_mut().stage_edit(
                                            raw_row,
                                            data_col,
                                            CellValue::from_string(""),
                                        );
                                        st.refresh(cx);
                                    });
                                }
                            }),
                    );

                    if has_pending_cell {
                        let t_undo = table_ent.clone();
                        let on_undo_cb = on_undo.clone();
                        menu = menu.item(
                            PopupMenuItem::new(ResultGridMsg::CtxUndoCellEdit.get(locale))
                                .icon(IconName::Undo2)
                                .on_click(move |_, window, cx| {
                                    if let Some(ref cb) = on_undo_cb {
                                        cb(raw_row, data_col, window, cx);
                                    } else {
                                        t_undo.update(cx, |st, cx| {
                                            if !st.delegate().committing {
                                                st.delegate_mut()
                                                    .pending_edits
                                                    .remove(&(raw_row, data_col));
                                                st.refresh(cx);
                                            }
                                        });
                                    }
                                }),
                        );
                    }
                }

                menu
            })
            .into_any_element()
    }

    fn context_menu(
        &mut self,
        _row_ix: usize,
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        // Cell-level `.context_menu(...)` inside `render_td` owns all right-click actions so
        // `TableState::on_cell_right_click`'s `stop_propagation()` cannot block menu opening.
        menu
    }
}

#[derive(Clone, Debug)]
struct FilterColSelectItem {
    index: usize,
    label: SharedString,
}

impl SearchableListItem for FilterColSelectItem {
    type Value = usize;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_SM))
            .text_color(cx.theme().foreground)
            .child(self.label.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.index
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        q.is_empty() || self.label.to_ascii_lowercase().contains(&q)
    }
}

#[derive(Clone, Debug)]
struct FilterOpSelectItem {
    op: FilterOperator,
    label: &'static str,
}

impl FilterOpSelectItem {
    fn all(locale: Locale) -> Vec<Self> {
        RESULT_FILTER_OPERATOR_SPECS
            .iter()
            .map(|&(op, msg, _)| Self {
                op,
                label: msg.get(locale),
            })
            .collect()
    }

    fn index_of(op: FilterOperator) -> usize {
        RESULT_FILTER_OPERATOR_SPECS
            .iter()
            .position(|(candidate, _, _)| *candidate == op)
            .unwrap_or(0)
    }
}

impl SearchableListItem for FilterOpSelectItem {
    type Value = FilterOperator;

    fn title(&self) -> SharedString {
        self.label.into()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_SM))
            .text_color(cx.theme().foreground)
            .child(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.op
    }
}

struct PreparedCommitBatch {
    batch: DataChangeBatch,
    pending: InlineEdits,
    edit_schema: Option<String>,
    table_name: String,
    col_names: Vec<String>,
}

/// State for the inline result-grid pre-commit SQL preview & confirmation modal (`P-10`).
#[derive(Clone, Debug)]
pub struct ResultCommitPreviewState {
    pub statements: Vec<String>,
    pub update_count: usize,
    pub loading: bool,
    pub error: Option<String>,
}

/// State for the inline result-grid concurrent edit conflict comparison modal.
#[derive(Clone, Debug)]
pub struct ResultConflictState {
    pub message: String,
    pub columns: Vec<String>,
    pub original: HashMap<String, CellValue>,
    pub mine: HashMap<String, CellValue>,
    pub latest: Option<HashMap<String, CellValue>>,
}

/// Results pane supporting multi-result tabs, Script Log tab, virtualized `DataTable`,
/// pushdown/local paging, per-column independent operator filters, top-level cell viewer trigger,
/// inline cell editing & commit, stale-result Retry banner, and on-demand `ExplainInsightsView`.
pub struct ResultGridView {
    tab_id: Option<DocumentTabId>,
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    conflict_overlay_key: String,
    preview_overlay_key: String,
    table_state: Entity<TableState<SqlResultTableDelegate>>,
    filter_input: Entity<InputState>,
    // Per-column independent filter builder state
    show_filter_builder: bool,
    draft_filter_col: usize,
    draft_filter_op: FilterOperator,
    draft_filter_col_select: Entity<SelectState<SearchableVec<FilterColSelectItem>>>,
    draft_filter_op_select: Entity<SelectState<SearchableVec<FilterOpSelectItem>>>,
    filter_col_select_labels: Vec<String>,
    draft_filter_val_input: Entity<InputState>,
    conflict_focus: FocusHandle,
    conflict_focused: bool,
    pub conflict_modal: Option<ResultConflictState>,
    preview_focus: FocusHandle,
    preview_focused: bool,
    preview_generation: u64,
    pub preview_modal: Option<ResultCommitPreviewState>,
    /// Monotonic version counter + cached `(data_version, active_result_idx, data_col, num_count, num_sum)`
    /// avoiding O(N) `res.rows` scans on every render frame (`P2-4`).
    data_version: u64,
    col_stats_cache: Option<(u64, usize, usize, usize, f64)>,
    /// Currently open inline row editor target (`raw_row`), editable columns, inputs and snapshots.
    pub editing_row: Option<usize>,
    row_edit_cols: Vec<usize>,
    row_edit_inputs: HashMap<usize, Entity<InputState>>,
    row_edit_initial: HashMap<usize, (String, CellValue)>,
    row_edit_subs: Vec<Subscription>,
    editing_focus_col: Option<usize>,
    pub explain_view: Entity<ExplainInsightsView>,
    pub explain_loading: bool,
    pub sub_tab: ResultSubTab,
    pub results: Vec<Arc<SqlResult>>,
    pub result_labels: Vec<Option<String>>,
    pub result_sqls: Vec<Option<String>>,
    pub result_shared_elapsed: Vec<bool>,
    pub active_result_idx: usize,
    pub committing: bool,
    pub script_log: Vec<ScriptLogEntry>,
    pub stale_error: Option<String>,
    /// 非活跃标签页因跨标签结果集内存预算触发 LRU 释放时置 `true`，用于展示引导重新执行的三语提示。
    pub evicted_for_memory: bool,
    pub loading: bool,
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub configured_page_size: usize,
    editing_custom_page_size: bool,
    custom_page_size_input: Entity<InputState>,
    is_dragging_cells: bool,
    autoscroll_loop_running: bool,
    last_drag_pos: Option<Point<Pixels>>,
    pub on_retry: Option<RetryCallback>,
    /// Safe reload callback for conflict modal "Discard & Reload Latest" — reloads the original
    /// query bound to the active result rather than running arbitrary SQL under the editor cursor (`P2-8`).
    pub on_reload_result: Option<RetryCallback>,
    pub on_page: Option<PageCallback>,
    pub on_page_size_change: Option<PageSizeCallback>,
    pub on_export: Option<ExportCallback>,
    pub pane_mode: ResultsPaneMode,
    pub on_pane_mode: Option<PaneModeCallback>,
    _subscriptions: Vec<Subscription>,
}

impl ResultGridView {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tokens, initial_locale, initial_page_size) = {
            let s = app_state.read(cx);
            (s.tokens(), s.locale(), s.sql_page_size.clamp(1, 10_000))
        };
        let conflict_overlay_key = format!("sql-conflict:{:?}", cx.entity_id());
        let preview_overlay_key = format!("sql-preview:{:?}", cx.entity_id());
        let this_weak = cx.weak_entity();
        let table_state = cx.new(|cx| {
            let mut delegate = SqlResultTableDelegate::empty(tokens);
            delegate.locale = initial_locale;
            let w_edit = this_weak.clone();
            delegate.on_request_edit_cell = Some(Rc::new(move |raw_row, data_col, window, cx| {
                let _ = w_edit.update(cx, |this, cx| {
                    this.begin_row_edit(raw_row, data_col, window, cx);
                });
            }));
            let w_view = this_weak.clone();
            delegate.on_request_view_cell = Some(Rc::new(move |raw_row, data_col, window, cx| {
                let _ = w_view.update(cx, |this, cx| {
                    this.open_cell_viewer(raw_row, data_col, window, cx);
                });
            }));
            let w_push = this_weak.clone();
            delegate.on_pushdown_change = Some(Rc::new(move |window, cx| {
                // 排序回调仍持有表格的可变借用，延后读取筛选与排序条件。
                let grid = w_push.clone();
                window.defer(cx, move |window, cx| {
                    let _ = grid.update(cx, |this, cx| this.trigger_pushdown(window, cx));
                });
            }));
            let w_toggle_row = this_weak.clone();
            delegate.on_toggle_row = Some(Rc::new(move |row_ix, shift, window, cx| {
                let grid = w_toggle_row.clone();
                window.defer(cx, move |window, cx| {
                    let _ = grid.update(cx, |this, cx| {
                        this.toggle_select_row(row_ix, shift, window, cx);
                    });
                });
            }));
            let w_toggle_all = this_weak.clone();
            delegate.on_toggle_all_rows = Some(Rc::new(move |window, cx| {
                let grid = w_toggle_all.clone();
                window.defer(cx, move |window, cx| {
                    let _ = grid.update(cx, |this, cx| {
                        this.toggle_select_all_rows(window, cx);
                    });
                });
            }));
            let w_cell_down = this_weak.clone();
            delegate.on_cell_mouse_down = Some(Rc::new(
                move |vis_row, data_col, shift, clicks, pos, window, cx| {
                    let grid = w_cell_down.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = grid.update(cx, |this, cx| {
                            this.handle_cell_mouse_down(
                                vis_row, data_col, shift, clicks, pos, window, cx,
                            );
                        });
                    });
                },
            ));
            let w_stage = this_weak.clone();
            delegate.on_stage_cell = Some(Rc::new(move |raw_row, data_col, val, window, cx| {
                let grid = w_stage.clone();
                window.defer(cx, move |_, cx| {
                    let _ = grid.update(cx, |this, cx| {
                        this.stage_cell_value(raw_row, data_col, val, cx);
                    });
                });
            }));
            let w_batch_null = this_weak.clone();
            delegate.on_batch_set_null = Some(Rc::new(move |rows, data_col, window, cx| {
                let grid = w_batch_null.clone();
                window.defer(cx, move |_, cx| {
                    let _ = grid.update(cx, |this, cx| {
                        this.stage_batch_set_null(rows, data_col, cx);
                    });
                });
            }));
            let w_undo = this_weak.clone();
            delegate.on_undo_cell_edit = Some(Rc::new(move |raw_row, data_col, window, cx| {
                let grid = w_undo.clone();
                window.defer(cx, move |_, cx| {
                    let _ = grid.update(cx, |this, cx| {
                        this.undo_cell_edit(raw_row, data_col, cx);
                    });
                });
            }));
            TableState::new(delegate, window, cx)
                .col_resizable(true)
                .sortable(true)
                .row_selectable(false)
                .cell_selectable(false)
                .row_header(false)
        });
        let custom_page_size_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ResultGridMsg::CustomPageSizePlaceholder.get(initial_locale))
                .default_value(initial_page_size.to_string())
                .clean_on_escape()
        });
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ResultGridMsg::QuickFilterPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let draft_filter_val_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ResultGridMsg::DraftFilterValPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let draft_filter_col_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::<FilterColSelectItem>::new(Vec::new()),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let draft_filter_op_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(FilterOpSelectItem::all(initial_locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let explain_view = cx.new(|cx| ExplainInsightsView::new(app_state.clone(), cx));

        let filter_sub = cx.subscribe_in(
            &filter_input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let q = input.read(cx).value().to_string();
                    let was_empty = q.trim().is_empty();
                    let can_push = this.table_state.read(cx).delegate().can_pushdown();
                    this.table_state.update(cx, |st, cx| {
                        st.delegate_mut().filter_text = q;
                        if !can_push {
                            st.delegate_mut().rebuild_visible();
                            st.refresh(cx);
                        }
                    });
                    if can_push && was_empty {
                        this.trigger_pushdown(window, cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let can_push = this.table_state.read(cx).delegate().can_pushdown();
                    if can_push {
                        this.trigger_pushdown(window, cx);
                    }
                }
                _ => {}
            },
        );

        let table_sub = cx.subscribe_in(
            &table_state,
            window,
            |this, st, ev: &TableEvent, window, cx| match *ev {
                TableEvent::SelectRow(row_ix) => {
                    st.update(cx, |st, _| {
                        let del = st.delegate_mut();
                        if !del.columns.is_empty()
                            && del.active_cell.is_none_or(|(r, _)| r != row_ix)
                        {
                            del.active_cell = Some((row_ix, 1));
                        }
                    });
                    cx.notify();
                }
                TableEvent::SelectCell(row_ix, col_ix) => {
                    st.update(cx, |st, _| {
                        st.delegate_mut().active_cell = Some((row_ix, col_ix));
                    });
                    cx.notify();
                }
                TableEvent::ClearSelection => {
                    st.update(cx, |st, _| {
                        st.delegate_mut().active_cell = None;
                    });
                    cx.notify();
                }
                TableEvent::RightClickedCell(row_ix, col_ix) => {
                    st.update(cx, |st, _| {
                        st.delegate_mut().active_cell = Some((row_ix, col_ix));
                    });
                }
                TableEvent::DoubleClickedCell(row_ix, col_ix) if col_ix >= 1 => {
                    let raw_row = st.read(cx).delegate().visible_indices.get(row_ix).copied();
                    if let Some(rr) = raw_row {
                        this.begin_row_edit(rr, col_ix - 1, window, cx);
                    }
                }
                _ => {}
            },
        );

        let draft_filter_sub = cx.subscribe_in(
            &draft_filter_val_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_column_filter_rule(window, cx);
                }
            },
        );
        let draft_col_sub = cx.subscribe_in(
            &draft_filter_col_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<FilterColSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(ix)) = ev {
                    this.draft_filter_col = *ix;
                    cx.notify();
                }
            },
        );
        let draft_op_sub = cx.subscribe_in(
            &draft_filter_op_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<FilterOpSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(op)) = ev {
                    this.draft_filter_op = *op;
                    cx.notify();
                }
            },
        );
        let custom_psz_sub = cx.subscribe_in(
            &custom_page_size_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    this.commit_custom_page_size(window, cx);
                }
                InputEvent::Blur if this.editing_custom_page_size => {
                    this.editing_custom_page_size = false;
                    cx.notify();
                }
                _ => {}
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.filter_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            ResultGridMsg::QuickFilterPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.draft_filter_val_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            ResultGridMsg::DraftFilterValPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.custom_page_size_input.update(cx, |i, cx| {
                        i.set_placeholder(
                            ResultGridMsg::CustomPageSizePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let op_items = FilterOpSelectItem::all(loc);
                    let op_ix = FilterOpSelectItem::index_of(this.draft_filter_op);
                    this.draft_filter_op_select.update(cx, |s, cx| {
                        s.set_items(SearchableVec::new(op_items), window, cx);
                        s.set_selected_index(Some(IndexPath::new(op_ix)), window, cx);
                    });
                    this.table_state.update(cx, |st, cx| {
                        st.delegate_mut().locale = loc;
                        st.refresh(cx);
                    });
                    cx.notify();
                }
            },
        );
        let mut last_observed = {
            let s = app_state.read(cx);
            (s.theme_mode, s.locale(), s.sql_page_size, None::<DbType>)
        };
        let app_obs = cx.observe(&app_state, move |this, state, cx| {
            let (theme_mode, tokens, locale, pref_psz, db_type) = {
                let s = state.read(cx);
                (
                    s.theme_mode,
                    s.tokens(),
                    s.locale(),
                    s.sql_page_size,
                    s.connection_by_id(this.connection_id).map(|c| c.db_type),
                )
            };
            let next_obs = (theme_mode, locale, pref_psz, db_type);
            if next_obs == last_observed {
                return;
            }
            let delegate_changed = theme_mode != last_observed.0
                || locale != last_observed.1
                || db_type != last_observed.3;
            last_observed = next_obs;
            this.configured_page_size = pref_psz;
            if delegate_changed {
                this.table_state.update(cx, |st, cx| {
                    let del = st.delegate_mut();
                    del.tokens = tokens;
                    del.locale = locale;
                    del.db_type = db_type;
                    cx.notify();
                });
            }
            cx.notify();
        });

        Self {
            tab_id: None,
            engine,
            app_state,
            conflict_overlay_key,
            preview_overlay_key,
            table_state,
            filter_input,
            show_filter_builder: false,
            draft_filter_col: 0,
            draft_filter_op: FilterOperator::Contains,
            draft_filter_col_select,
            draft_filter_op_select,
            filter_col_select_labels: Vec::new(),
            draft_filter_val_input,
            conflict_focus: cx.focus_handle(),
            conflict_focused: false,
            conflict_modal: None,
            preview_focus: cx.focus_handle(),
            preview_focused: false,
            preview_generation: 0,
            preview_modal: None,
            data_version: 0,
            col_stats_cache: None,
            editing_row: None,
            row_edit_cols: Vec::new(),
            row_edit_inputs: HashMap::new(),
            row_edit_initial: HashMap::new(),
            row_edit_subs: Vec::new(),
            editing_focus_col: None,
            explain_view,
            explain_loading: false,
            sub_tab: ResultSubTab::Grid,
            results: Vec::new(),
            result_labels: Vec::new(),
            result_sqls: Vec::new(),
            result_shared_elapsed: Vec::new(),
            active_result_idx: 0,
            committing: false,
            script_log: Vec::new(),
            stale_error: None,
            evicted_for_memory: false,
            loading: false,
            connection_id: 0,
            schema_name: None,
            configured_page_size: initial_page_size,
            editing_custom_page_size: false,
            custom_page_size_input,
            is_dragging_cells: false,
            autoscroll_loop_running: false,
            last_drag_pos: None,
            on_retry: None,
            on_reload_result: None,
            on_page: None,
            on_page_size_change: None,
            on_export: None,
            pane_mode: ResultsPaneMode::Normal,
            on_pane_mode: None,
            _subscriptions: vec![
                filter_sub,
                table_sub,
                draft_filter_sub,
                draft_col_sub,
                draft_op_sub,
                custom_psz_sub,
                lang_sub,
                app_obs,
            ],
        }
    }

    pub fn with_tab_id(mut self, tab_id: DocumentTabId) -> Self {
        self.tab_id = Some(tab_id);
        self
    }

    pub fn set_tab_id(&mut self, tab_id: DocumentTabId) {
        self.tab_id = Some(tab_id);
    }

    pub fn has_open_modal(&self) -> bool {
        self.conflict_modal.is_some() || self.preview_modal.is_some()
    }

    pub fn close_modals(&mut self, cx: &mut Context<Self>) {
        self.set_conflict_modal(None, cx);
        self.set_preview_modal(None, cx);
    }

    fn set_conflict_modal(&mut self, next: Option<ResultConflictState>, cx: &mut Context<Self>) {
        let active = next.is_some();
        self.conflict_modal = next;
        if !active {
            self.conflict_focused = false;
        }
        let key = self.conflict_overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    fn set_preview_modal(
        &mut self,
        next: Option<ResultCommitPreviewState>,
        cx: &mut Context<Self>,
    ) {
        let active = next.is_some();
        self.preview_modal = next;
        if !active {
            self.preview_focused = false;
            self.preview_generation = self.preview_generation.wrapping_add(1);
        }
        let key = self.preview_overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    fn set_committing(&mut self, committing: bool, cx: &mut Context<Self>) {
        self.committing = committing;
        self.table_state.update(cx, |st, _| {
            st.delegate_mut().committing = committing;
        });
    }

    fn bump_data_version(&mut self) {
        self.data_version = self.data_version.wrapping_add(1);
        self.col_stats_cache = None;
    }

    /// Cached per-column numeric statistics `(count, sum)` keyed by `(data_version, active_result_idx, data_col)`
    /// so `Render::render` never rescans all `res.rows` on every frame (`P2-4`).
    fn cached_col_numeric_stats(&mut self, data_col: usize, res: &SqlResult) -> (usize, f64) {
        if let Some((ver, ridx, col, cnt, sum)) = self.col_stats_cache
            && ver == self.data_version
            && ridx == self.active_result_idx
            && col == data_col
        {
            return (cnt, sum);
        }
        let mut num_count = 0usize;
        let mut num_sum = 0.0f64;
        for row in &res.rows {
            if let Some(cell) = row.get(data_col) {
                match cell {
                    CellValue::Int(n) => {
                        num_count += 1;
                        num_sum += *n as f64;
                    }
                    CellValue::Float(f) if f.is_finite() => {
                        num_count += 1;
                        num_sum += *f;
                    }
                    _ => {}
                }
            }
        }
        self.col_stats_cache = Some((
            self.data_version,
            self.active_result_idx,
            data_col,
            num_count,
            num_sum,
        ));
        (num_count, num_sum)
    }

    /// Clear all results, script logs, EXPLAIN output, stale errors, and inline edit state
    /// (called when the owning SQL tab switches to a different connection, `P1-4` / `UI-06`).
    pub fn clear_results(&mut self, cx: &mut Context<Self>) {
        self.stale_error = None;
        self.loading = false;
        self.explain_loading = false;
        self.clear_row_edit_state(cx);
        self.set_conflict_modal(None, cx);
        self.set_preview_modal(None, cx);
        self.results.clear();
        self.result_labels.clear();
        self.result_sqls.clear();
        self.result_shared_elapsed.clear();
        self.script_log.clear();
        self.active_result_idx = 0;
        self.sub_tab = ResultSubTab::Grid;
        self.explain_view
            .update(cx, |v, cx| v.set_response(None, cx));
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().clear();
            st.refresh(cx);
        });
        self.bump_data_version();
        cx.notify();
    }

    pub fn has_pending_edits(&self, cx: &App) -> bool {
        self.committing
            || self.editing_row.is_some()
            || !self
                .table_state
                .read(cx)
                .delegate()
                .pending_edits
                .is_empty()
    }

    /// 估算当前结果面板内存中驻留的结果集总字节数（用于跨标签 LRU 内存预算治理）。
    pub fn estimated_memory_bytes(&self) -> usize {
        self.results
            .iter()
            .map(|r| estimate_sql_result_bytes(r))
            .sum()
    }

    /// 仅当标签页无进行中查询、无未提交行内编辑且持有结果集时允许自动释放内存。
    pub fn can_evict_results(&self, cx: &App) -> bool {
        !self.loading
            && !self.explain_loading
            && !self.results.is_empty()
            && !self.has_pending_edits(cx)
    }

    /// 主动释放该非活跃标签页持有的结果集批次（纯内存释放、绝不落盘目标库业务数据），返回估算释放字节数。
    pub fn evict_results_for_memory(&mut self, cx: &mut Context<Self>) -> usize {
        if !self.can_evict_results(cx) {
            return 0;
        }
        let freed = self.estimated_memory_bytes();
        self.results.clear();
        self.result_labels.clear();
        self.result_sqls.clear();
        self.result_shared_elapsed.clear();
        self.active_result_idx = 0;
        self.evicted_for_memory = true;
        self.table_state.update(cx, |st, cx| {
            let del = st.delegate_mut();
            del.backing = None;
            del.columns.clear();
            del.col_initial_widths.clear();
            del.col_semantic_hints.clear();
            del.visible_indices.clear();
            del.selected_raw_rows.clear();
            del.selection_anchor = None;
            del.cell_range = None;
            del.active_cell = None;
            st.refresh(cx);
        });
        cx.notify();
        freed
    }

    pub fn can_replace_results(&self, cx: &mut App) -> bool {
        if !self.has_pending_edits(cx) {
            return true;
        }
        self.app_state.update(cx, |s, cx| {
            let locale = s.locale();
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: ResultGridMsg::PendingEditsWarning.get(locale).into(),
                    detail: None,
                },
                cx,
            );
        });
        false
    }

    pub fn active_result(&self) -> Option<&SqlResult> {
        self.results.get(self.active_result_idx).map(Arc::as_ref)
    }

    pub fn active_result_arc(&self) -> Option<Arc<SqlResult>> {
        self.results.get(self.active_result_idx).cloned()
    }

    pub fn active_result_sql(&self) -> Option<&str> {
        self.result_sqls
            .get(self.active_result_idx)
            .and_then(|s| s.as_deref())
    }

    fn active_result_is_shared_elapsed(&self) -> bool {
        self.result_shared_elapsed
            .get(self.active_result_idx)
            .copied()
            .unwrap_or(false)
    }

    /// Return effective cell values of all currently selected rows in visible display order.
    pub fn selected_row_values(&self, cx: &App) -> Vec<Vec<CellValue>> {
        let del = self.table_state.read(cx).delegate();
        let selected = del.ordered_selected_raw_rows();
        selected
            .into_iter()
            .map(|raw_row| {
                (0..del.columns.len())
                    .map(|ci| del.effective_cell(raw_row, ci))
                    .collect()
            })
            .collect()
    }

    pub fn toggle_select_row(
        &mut self,
        visible_row_ix: usize,
        range_extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let table_focus = self.table_state.read(cx).focus_handle(cx);
        window.focus(&table_focus, cx);
        self.table_state.update(cx, |st, cx| {
            let del = st.delegate_mut();
            del.toggle_select_visible_row(visible_row_ix, range_extend);
            if !del.columns.is_empty() && del.is_visible_row_selected(visible_row_ix) {
                let cur_col = del.active_cell.map(|(_, c)| c.max(1)).unwrap_or(1);
                del.active_cell = Some((visible_row_ix, cur_col));
            }
            st.refresh(cx);
        });
        cx.notify();
    }

    pub fn toggle_select_all_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let table_focus = self.table_state.read(cx).focus_handle(cx);
        window.focus(&table_focus, cx);
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().toggle_select_all_visible();
            st.refresh(cx);
        });
        cx.notify();
    }

    pub fn clear_selected_rows(&mut self, cx: &mut Context<Self>) {
        self.is_dragging_cells = false;
        self.last_drag_pos = None;
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().clear_all_selections();
            st.clear_selection(cx);
            cx.notify();
        });
        cx.notify();
    }

    pub fn active_copy_format(&self, cx: &App) -> ResultCopyFormat {
        ResultCopyFormat::from_code(&self.app_state.read(cx).result_copy_format)
    }

    pub fn set_active_copy_format(&mut self, fmt: ResultCopyFormat, cx: &mut Context<Self>) {
        self.app_state
            .update(cx, |s, cx| s.set_result_copy_format(fmt.code(), cx));
        cx.notify();
    }

    fn connection_db_type(&self, cx: &App) -> Option<DbType> {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
    }

    /// 按指定复制格式复制当前激活选区（整行选择 / 二维单元格框选 / 单格选择）。
    pub fn copy_selection_with_format(
        &mut self,
        fmt: ResultCopyFormat,
        cx: &mut Context<Self>,
    ) -> bool {
        let extracted = self
            .table_state
            .read(cx)
            .delegate()
            .extract_copy_selection();
        let Some((cols, rows)) = extracted else {
            return false;
        };
        let row_cnt = rows.len();
        let col_cnt = cols.len();
        let db_type = self.connection_db_type(cx);
        let target_table = {
            let del = self.table_state.read(cx).delegate();
            resolve_copy_insert_table(del.edit_table.as_deref(), &cols)
        };
        let text = format_selection_for_copy(fmt, db_type, &target_table, &cols, &rows);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.app_state.update(cx, |s, cx| {
            let locale = s.locale();
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: i18n_grid::format_copied_matrix_status(
                        fmt.short_label_for(locale),
                        row_cnt,
                        col_cnt,
                        locale,
                    ),
                    detail: None,
                },
                cx,
            );
        });
        true
    }

    /// 按当前选定的默认复制格式执行复制（供 `⌘C` / `Ctrl+C` 与快捷复制按钮调用）。
    pub fn copy_current_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let fmt = self.active_copy_format(cx);
        self.copy_selection_with_format(fmt, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_cell_mouse_down(
        &mut self,
        vis_row: usize,
        data_col: usize,
        shift_held: bool,
        click_count: usize,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let table_focus = self.table_state.read(cx).focus_handle(cx);
        window.focus(&table_focus, cx);

        if click_count >= 2 {
            self.is_dragging_cells = false;
            self.last_drag_pos = None;
            let raw_row = self
                .table_state
                .read(cx)
                .delegate()
                .visible_indices
                .get(vis_row)
                .copied();
            if let Some(rr) = raw_row {
                self.begin_row_edit(rr, data_col, window, cx);
            }
            return;
        }

        self.table_state.update(cx, |st, cx| {
            let del = st.delegate_mut();
            del.clear_row_selection();
            let next_range = if shift_held {
                if let Some(existing) = del.cell_range {
                    CellRangeSelection {
                        anchor: existing.anchor,
                        focus: (vis_row, data_col),
                    }
                } else if let Some((ar, ac)) = del.active_cell
                    && ac >= 1
                {
                    CellRangeSelection {
                        anchor: (ar, ac - 1),
                        focus: (vis_row, data_col),
                    }
                } else {
                    CellRangeSelection::single(vis_row, data_col)
                }
            } else {
                CellRangeSelection::single(vis_row, data_col)
            };
            del.cell_range = Some(next_range);
            del.active_cell = Some((vis_row, data_col + 1));
            cx.notify();
        });

        self.is_dragging_cells = true;
        self.last_drag_pos = Some(pos);
        self.ensure_drag_autoscroll_loop(cx);
        cx.notify();
    }

    fn update_drag_focus_from_point(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.is_dragging_cells {
            return;
        }
        let resolved = {
            let st = self.table_state.read(cx);
            let del = st.delegate();
            let vis_len = del.visible_indices.len();
            let col_len = del.columns.len();
            if vis_len == 0 || col_len == 0 {
                None
            } else {
                let v_ref = st.vertical_scroll_handle.0.borrow();
                let body_bounds = v_ref.base_handle.bounds();
                let v_off_y = v_ref.base_handle.offset().y;
                let target_row = if body_bounds.size.height > px(0.0) {
                    let clamped_y = pos
                        .y
                        .max(body_bounds.top())
                        .min((body_bounds.bottom() - px(1.0)).max(body_bounds.top()));
                    let content_y = f32::from((clamped_y - body_bounds.top()) - v_off_y).max(0.0);
                    ((content_y / ROW_GRID).floor() as usize).min(vis_len - 1)
                } else {
                    del.cell_range.map(|r| r.focus.0).unwrap_or(0)
                };
                drop(v_ref);

                let head_bounds = st.horizontal_scroll_handle.bounds();
                let h_off_x = st.horizontal_scroll_handle.offset().x;
                let target_col = if head_bounds.size.width > px(0.0) {
                    let clamped_x = pos
                        .x
                        .max(head_bounds.left())
                        .min((head_bounds.right() - px(1.0)).max(head_bounds.left()));
                    let content_x = (clamped_x - head_bounds.left()) - h_off_x;
                    let mut acc = px(0.0);
                    let mut found = col_len - 1;
                    for dc in 0..col_len {
                        let w = st.col_width(dc + 1).unwrap_or(px(148.0));
                        if acc + w > content_x {
                            found = dc;
                            break;
                        }
                        acc += w;
                    }
                    found
                } else {
                    del.cell_range.map(|r| r.focus.1).unwrap_or(0)
                };
                Some((target_row, target_col))
            }
        };

        if let Some((target_row, target_col)) = resolved {
            let changed = self.table_state.update(cx, |st, cx| {
                let del = st.delegate_mut();
                if let Some(mut range) = del.cell_range
                    && range.focus != (target_row, target_col)
                {
                    range.focus = (target_row, target_col);
                    del.cell_range = Some(range);
                    del.active_cell = Some((target_row, target_col + 1));
                    cx.notify();
                    return true;
                }
                false
            });
            if changed {
                cx.notify();
            }
        }
    }

    fn step_drag_autoscroll(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_dragging_cells {
            return false;
        }
        let Some(pos) = self.last_drag_pos else {
            return true;
        };

        let mut scrolled = false;
        self.table_state.update(cx, |st, cx| {
            let head_bounds = st.horizontal_scroll_handle.bounds();
            if head_bounds.size.width > px(0.0) {
                let edge_zone = px(36.0);
                let mut dx = 0.0f32;
                if pos.x > head_bounds.right() - edge_zone {
                    let over =
                        f32::from(pos.x - (head_bounds.right() - edge_zone)).clamp(2.0, 96.0);
                    dx = -(over * 0.55).max(6.0);
                } else if pos.x < head_bounds.left() + edge_zone {
                    let over = f32::from((head_bounds.left() + edge_zone) - pos.x).clamp(2.0, 96.0);
                    dx = (over * 0.55).max(6.0);
                }
                if dx != 0.0 {
                    let col_len = st.delegate().columns.len();
                    let mut total_scroll_w = px(0.0);
                    for dc in 0..col_len {
                        total_scroll_w += st.col_width(dc + 1).unwrap_or(px(148.0));
                    }
                    let max_x = st
                        .horizontal_scroll_handle
                        .max_offset()
                        .x
                        .max((total_scroll_w - head_bounds.size.width).max(px(0.0)));
                    let mut off = st.horizontal_scroll_handle.offset();
                    let next_x = (off.x + px(dx)).clamp(-max_x, px(0.0));
                    if next_x != off.x {
                        off.x = next_x;
                        st.horizontal_scroll_handle.set_offset(off);
                        scrolled = true;
                    }
                }
            }

            let v_ref = st.vertical_scroll_handle.0.borrow();
            let body_bounds = v_ref.base_handle.bounds();
            if body_bounds.size.height > px(0.0) {
                let v_zone = px(28.0);
                let mut dy = 0.0f32;
                if pos.y > body_bounds.bottom() - v_zone {
                    let over = f32::from(pos.y - (body_bounds.bottom() - v_zone)).clamp(2.0, 80.0);
                    dy = -(over * 0.45).max(5.0);
                } else if pos.y < body_bounds.top() + v_zone {
                    let over = f32::from((body_bounds.top() + v_zone) - pos.y).clamp(2.0, 80.0);
                    dy = (over * 0.45).max(5.0);
                }
                if dy != 0.0 {
                    let total_h = px(st.delegate().visible_indices.len() as f32 * ROW_GRID);
                    let max_y = v_ref
                        .base_handle
                        .max_offset()
                        .y
                        .max((total_h - body_bounds.size.height).max(px(0.0)));
                    let mut off = v_ref.base_handle.offset();
                    let next_y = (off.y + px(dy)).clamp(-max_y, px(0.0));
                    if next_y != off.y {
                        off.y = next_y;
                        v_ref.base_handle.set_offset(off);
                        scrolled = true;
                    }
                }
            }
            drop(v_ref);

            if scrolled {
                cx.notify();
            }
        });

        if scrolled {
            self.update_drag_focus_from_point(pos, cx);
            cx.notify();
        }
        true
    }

    fn ensure_drag_autoscroll_loop(&mut self, cx: &mut Context<Self>) {
        if self.autoscroll_loop_running {
            return;
        }
        self.autoscroll_loop_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(24))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        let alive = this.step_drag_autoscroll(cx);
                        if !alive {
                            this.autoscroll_loop_running = false;
                        }
                        alive
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn move_cell_selection_by_key(
        &mut self,
        dr: isize,
        dc: isize,
        extend_range: bool,
        cx: &mut Context<Self>,
    ) {
        let mut target_to_scroll = None;
        self.table_state.update(cx, |st, cx| {
            let del = st.delegate_mut();
            let vis_len = del.visible_indices.len();
            let col_len = del.columns.len();
            if vis_len == 0 || col_len == 0 {
                return;
            }
            let base = del.cell_range.unwrap_or_else(|| {
                if let Some((r, tc)) = del.active_cell
                    && tc >= 1
                {
                    CellRangeSelection::single(r.min(vis_len - 1), (tc - 1).min(col_len - 1))
                } else {
                    CellRangeSelection::single(0, 0)
                }
            });
            let next_r = (base.focus.0 as isize + dr).clamp(0, vis_len as isize - 1) as usize;
            let next_c = (base.focus.1 as isize + dc).clamp(0, col_len as isize - 1) as usize;
            del.clear_row_selection();
            del.cell_range = Some(if extend_range {
                CellRangeSelection {
                    anchor: base.anchor,
                    focus: (next_r, next_c),
                }
            } else {
                CellRangeSelection::single(next_r, next_c)
            });
            del.active_cell = Some((next_r, next_c + 1));
            target_to_scroll = Some((next_r, next_c + 1));
            cx.notify();
        });
        if let Some((r, tbl_c)) = target_to_scroll {
            self.table_state.update(cx, |st, cx| {
                st.scroll_to_row(r, cx);
                st.scroll_to_col(tbl_c, cx);
            });
            cx.notify();
        }
    }

    fn render_page_size_control(
        &self,
        id: &'static str,
        tooltip: &'static str,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let grid_ent = cx.entity().clone();
        let cur_psz = self.configured_page_size;
        if self.editing_custom_page_size {
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2XS))
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(ResultGridMsg::FooterPerPagePrefix.get(locale)),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .child(Input::new(&self.custom_page_size_input).small()),
                )
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(ResultGridMsg::FooterRowsSuffix.get(locale)),
                )
                .into_any_element()
        } else {
            Button::new(id)
                .ghost()
                .small()
                .label(i18n_grid::format_page_size_option(cur_psz, locale))
                .dropdown_caret(true)
                .tooltip(tooltip)
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    menu = menu.min_w(px(192.0));
                    for &sz in SQL_PAGE_SIZE_PRESETS {
                        let g = grid_ent.clone();
                        menu = menu.item(
                            PopupMenuItem::new(i18n_grid::format_page_size_option(sz, locale))
                                .checked(cur_psz == sz)
                                .on_click(move |_, window, cx| {
                                    g.update(cx, |this, cx| {
                                        this.apply_page_size(sz, window, cx);
                                    });
                                }),
                        );
                    }
                    let g_custom = grid_ent.clone();
                    menu.separator().item(
                        PopupMenuItem::new(ResultGridMsg::CustomPageSizeItem.get(locale))
                            .icon(IconName::Pencil)
                            .on_click(move |_, window, cx| {
                                g_custom.update(cx, |this, cx| {
                                    this.begin_custom_page_size_edit(window, cx);
                                });
                            }),
                    )
                })
                .into_any_element()
        }
    }

    fn apply_page_size(&mut self, next_size: usize, window: &mut Window, cx: &mut Context<Self>) {
        let clamped = next_size.clamp(1, 10_000);
        self.configured_page_size = clamped;
        self.editing_custom_page_size = false;
        self.custom_page_size_input
            .update(cx, |i, cx| i.set_value(clamped.to_string(), window, cx));
        if let Some(ref cb) = self.on_page_size_change {
            cb(clamped, window, cx);
        } else {
            self.app_state
                .update(cx, |s, cx| s.set_sql_page_size(clamped, cx));
        }
        cx.notify();
    }

    fn begin_custom_page_size_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_custom_page_size = true;
        let cur = self.configured_page_size.to_string();
        self.custom_page_size_input.update(cx, |i, cx| {
            i.set_value(cur, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    fn commit_custom_page_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .custom_page_size_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if let Ok(parsed) = raw.parse::<usize>()
            && parsed >= 1
        {
            self.apply_page_size(parsed.min(10_000), window, cx);
        } else {
            self.editing_custom_page_size = false;
            self.app_state.update(cx, |s, cx| {
                let locale = s.locale();
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Error,
                        text: ResultGridMsg::InvalidPageSizeError.get(locale).into(),
                        detail: None,
                    },
                    cx,
                );
            });
            cx.notify();
        }
    }

    pub fn copy_selected_rows_tsv(&mut self, cx: &mut Context<Self>) {
        let rows = self.selected_row_values(cx);
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        let tsv = format_rows_delimited(&rows, "\t");
        cx.write_to_clipboard(ClipboardItem::new_string(tsv));
        self.app_state.update(cx, |s, cx| {
            let locale = s.locale();
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: i18n_grid::format_copied_rows_tsv_status(count, locale),
                    detail: None,
                },
                cx,
            );
        });
    }

    pub fn copy_selected_rows_pipe(&mut self, cx: &mut Context<Self>) {
        let rows = self.selected_row_values(cx);
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        let piped = format_rows_delimited(&rows, "|");
        cx.write_to_clipboard(ClipboardItem::new_string(piped));
        self.app_state.update(cx, |s, cx| {
            let locale = s.locale();
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: i18n_grid::format_copied_rows_pipe_status(count, locale),
                    detail: None,
                },
                cx,
            );
        });
    }

    pub fn copy_selected_rows_sql(&mut self, cx: &mut Context<Self>) {
        let rows = self.selected_row_values(cx);
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        let db_type = self.connection_db_type(cx);
        let sql = {
            let del = self.table_state.read(cx).delegate();
            let target_table = resolve_copy_insert_table(del.edit_table.as_deref(), &del.columns);
            format_sql_inserts_quoted(db_type, &target_table, &del.columns, &rows)
        };
        cx.write_to_clipboard(ClipboardItem::new_string(sql));
        self.app_state.update(cx, |s, cx| {
            let locale = s.locale();
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: i18n_grid::format_copied_rows_insert_status(count, locale),
                    detail: None,
                },
                cx,
            );
        });
    }

    /// True once any query result, script log, EXPLAIN output, error, or active loading exists.
    pub fn has_output(&self, cx: &App) -> bool {
        self.loading
            || self.explain_loading
            || !self.results.is_empty()
            || !self.script_log.is_empty()
            || self.stale_error.is_some()
            || self.explain_view.read(cx).has_response()
    }

    pub fn has_explain(&self, cx: &App) -> bool {
        self.explain_loading || self.explain_view.read(cx).has_response()
    }

    pub fn begin_explain(&mut self, cx: &mut Context<Self>) {
        self.explain_loading = true;
        self.sub_tab = ResultSubTab::Explain;
        cx.notify();
    }

    pub fn current_pushdown_query(&self, cx: &App) -> TableQuery {
        let del = self.table_state.read(cx).delegate();
        if del.can_pushdown() {
            del.build_pushdown_query()
        } else {
            TableQuery::default()
        }
    }

    pub fn trigger_pushdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cb) = self.on_page.clone() {
            let query = self.current_pushdown_query(cx);
            cb(0, query, window, cx);
        }
    }

    pub fn add_column_filter_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let col_label = {
            let del = self.table_state.read(cx).delegate();
            let idx = self
                .draft_filter_col
                .min(del.columns.len().saturating_sub(1));
            del.columns.get(idx).map(|c| c.label.clone())
        };
        let Some(column) = col_label else {
            return;
        };
        let takes_val = filter_operator_takes_value(self.draft_filter_op);
        let raw_val = self
            .draft_filter_val_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if takes_val && raw_val.is_empty() {
            return;
        }
        let rule = TableFilterRule {
            column,
            operator: self.draft_filter_op,
            value: takes_val.then_some(raw_val),
            second_value: None,
            values: Vec::new(),
        };
        let can_push = self.table_state.read(cx).delegate().can_pushdown();
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().column_filters.push(rule);
            if !can_push {
                st.delegate_mut().rebuild_visible();
                st.refresh(cx);
            }
        });
        self.draft_filter_val_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        if can_push {
            self.trigger_pushdown(window, cx);
        }
        cx.notify();
    }

    pub fn remove_column_filter_rule(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let can_push = self.table_state.read(cx).delegate().can_pushdown();
        self.table_state.update(cx, |st, cx| {
            if idx < st.delegate().column_filters.len() {
                st.delegate_mut().column_filters.remove(idx);
            }
            if !can_push {
                st.delegate_mut().rebuild_visible();
                st.refresh(cx);
            }
        });
        if can_push {
            self.trigger_pushdown(window, cx);
        }
        cx.notify();
    }

    pub fn clear_column_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let can_push = self.table_state.read(cx).delegate().can_pushdown();
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().column_filters.clear();
            if !can_push {
                st.delegate_mut().rebuild_visible();
                st.refresh(cx);
            }
        });
        if can_push {
            self.trigger_pushdown(window, cx);
        }
        cx.notify();
    }

    pub fn open_cell_viewer(
        &mut self,
        raw_row: usize,
        data_col: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let (col_label, val) = {
            let del = self.table_state.read(cx).delegate();
            let lbl = del
                .columns
                .get(data_col)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| i18n_grid::format_fallback_col_name(data_col + 1, locale));
            (lbl, del.effective_cell(raw_row, data_col))
        };
        let is_null = val.is_null();
        let raw_text = if is_null {
            "NULL".to_string()
        } else {
            val.as_display_string()
        };
        self.app_state.update(cx, |s, cx| {
            s.open_cell_viewer(
                CellViewerRequest {
                    row_num: raw_row + 1,
                    col_label,
                    raw_text,
                    is_null,
                },
                cx,
            );
        });
    }

    pub fn begin_cell_edit(
        &mut self,
        raw_row: usize,
        data_col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_row_edit(raw_row, data_col, window, cx);
    }

    /// Enter inline row-editing mode for `raw_row`: every editable column in the row turns into
    /// an inline `Input` directly inside its cell, focusing `target_col` (or the first editable
    /// column if `target_col` is a primary key / read-only column).
    pub fn begin_row_edit(
        &mut self,
        raw_row: usize,
        target_col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.committing || self.loading {
            return;
        }
        if self.editing_row == Some(raw_row) {
            if let Some(inp) = self.row_edit_inputs.get(&target_col).cloned() {
                self.editing_focus_col = Some(target_col);
                inp.update(cx, |i, cx| i.focus(window, cx));
                cx.notify();
            }
            return;
        }
        if self.editing_row.is_some() {
            self.apply_inline_row_edit(cx);
        }

        let (can_edit_row, editable_cols, clicked_editable) = {
            let del = self.table_state.read(cx).delegate();
            if !del.can_edit_row(raw_row) {
                (false, Vec::new(), false)
            } else {
                let cols: Vec<(usize, CellValue)> = (0..del.columns.len())
                    .filter(|&c| del.can_edit_cell(raw_row, c))
                    .map(|c| (c, del.effective_cell(raw_row, c)))
                    .collect();
                let clicked_ok = del.can_edit_cell(raw_row, target_col);
                (true, cols, clicked_ok)
            }
        };

        if !can_edit_row || editable_cols.is_empty() {
            let (locale, is_readonly) = {
                let s = self.app_state.read(cx);
                (
                    s.locale(),
                    s.connection_by_id(self.connection_id)
                        .is_some_and(|c| c.readonly),
                )
            };
            let msg = if is_readonly {
                ResultGridMsg::ReadonlyCannotEdit.get(locale)
            } else {
                ResultGridMsg::ResultNotEditable.get(locale)
            };
            self.app_state.update(cx, |s, cx| {
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: msg.into(),
                        detail: None,
                    },
                    cx,
                );
            });
            return;
        }

        let focus_col = if clicked_editable {
            target_col
        } else {
            self.app_state.update(cx, |s, cx| {
                let locale = s.locale();
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: ResultGridMsg::ReadonlyColRedirected.get(locale).into(),
                        detail: None,
                    },
                    cx,
                );
            });
            editable_cols[0].0
        };

        let mut inputs = HashMap::with_capacity(editable_cols.len());
        let mut initial_map = HashMap::with_capacity(editable_cols.len());
        let mut cols_order = Vec::with_capacity(editable_cols.len());
        let mut subs = Vec::with_capacity(editable_cols.len());

        for (col_ix, cur_val) in editable_cols {
            let initial_text = if cur_val.is_null() {
                String::new()
            } else {
                cur_val.as_display_string()
            };
            let placeholder = if cur_val.is_null() { "NULL" } else { "" };
            let inp = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(initial_text.clone())
            });
            let sub = cx.subscribe_in(
                &inp,
                window,
                move |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::PressEnter { .. } => {
                        this.apply_inline_row_edit(cx);
                    }
                    InputEvent::Focus => {
                        this.editing_focus_col = Some(col_ix);
                        this.table_state.update(cx, |st, cx| {
                            st.delegate_mut().editing_focus_col = Some(col_ix);
                            st.refresh(cx);
                        });
                        cx.notify();
                    }
                    _ => {}
                },
            );
            cols_order.push(col_ix);
            initial_map.insert(col_ix, (initial_text, cur_val));
            inputs.insert(col_ix, inp);
            subs.push(sub);
        }

        let focus_input = inputs.get(&focus_col).cloned();
        self.editing_row = Some(raw_row);
        self.row_edit_cols = cols_order;
        self.row_edit_inputs = inputs.clone();
        self.row_edit_initial = initial_map;
        self.row_edit_subs = subs;
        self.editing_focus_col = Some(focus_col);

        self.table_state.update(cx, |st, cx| {
            let del = st.delegate_mut();
            del.editing_row = Some(raw_row);
            del.editing_focus_col = Some(focus_col);
            del.row_edit_inputs = inputs;
            st.refresh(cx);
        });
        if let Some(inp) = focus_input {
            inp.update(cx, |i, cx| i.focus(window, cx));
        }
        cx.notify();
    }

    fn clear_row_edit_state(&mut self, cx: &mut Context<Self>) {
        self.editing_row = None;
        self.row_edit_cols.clear();
        self.row_edit_inputs.clear();
        self.row_edit_initial.clear();
        self.row_edit_subs.clear();
        self.editing_focus_col = None;
        self.table_state.update(cx, |st, cx| {
            let del = st.delegate_mut();
            del.editing_row = None;
            del.editing_focus_col = None;
            del.row_edit_inputs.clear();
            st.refresh(cx);
        });
    }

    pub fn apply_inline_row_edit(&mut self, cx: &mut Context<Self>) {
        let _ = self.apply_inline_row_edit_checked(cx);
    }

    /// Flush active inline row edit inputs into `pending_edits`. Returns `false` if any modified
    /// cell was rejected by `NOT NULL` or Oracle-family empty-string rules (so callers such as
    /// `request_commit_preview` abort instead of opening a misleading preview).
    fn apply_inline_row_edit_checked(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(raw_row) = self.editing_row else {
            return true;
        };
        let mut staged: Vec<(usize, CellValue)> = Vec::new();
        for &col_ix in &self.row_edit_cols {
            let Some(inp) = self.row_edit_inputs.get(&col_ix) else {
                continue;
            };
            let raw_text = inp.read(cx).value().to_string();
            let Some((init_text, _)) = self.row_edit_initial.get(&col_ix) else {
                continue;
            };
            if &raw_text == init_text {
                continue;
            }
            let orig = self
                .table_state
                .read(cx)
                .delegate()
                .rows()
                .get(raw_row)
                .and_then(|r| r.get(col_ix))
                .cloned();
            let parsed = parse_edited_cell_value(&raw_text, orig.as_ref());
            staged.push((col_ix, parsed));
        }
        let mut rejected = false;
        if !staged.is_empty() {
            let mut oracle_hint = false;
            let mut oracle_not_null_err = false;
            let mut not_null_err = false;
            self.table_state.update(cx, |st, cx| {
                let del = st.delegate_mut();
                for (col_ix, parsed) in staged {
                    match del.stage_edit(raw_row, col_ix, parsed) {
                        StageEditOutcome::StagedOracleEmptyHint => oracle_hint = true,
                        StageEditOutcome::BlockedOracleEmptyOnNotNull => {
                            oracle_not_null_err = true;
                        }
                        StageEditOutcome::BlockedNotNull => not_null_err = true,
                        _ => {}
                    }
                }
                st.refresh(cx);
            });
            rejected = oracle_not_null_err || not_null_err;
            self.report_stage_outcome_status(
                if oracle_not_null_err {
                    StageEditOutcome::BlockedOracleEmptyOnNotNull
                } else if not_null_err {
                    StageEditOutcome::BlockedNotNull
                } else if oracle_hint {
                    StageEditOutcome::StagedOracleEmptyHint
                } else {
                    StageEditOutcome::Staged
                },
                cx,
            );
        }
        if !rejected {
            self.clear_row_edit_state(cx);
        }
        cx.notify();
        !rejected
    }

    pub fn cancel_inline_row_edit(&mut self, cx: &mut Context<Self>) {
        if self.editing_row.is_none() {
            return;
        }
        self.clear_row_edit_state(cx);
        cx.notify();
    }

    fn focus_next_edit_col(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.row_edit_cols.is_empty() {
            return;
        }
        let cur_idx = self
            .editing_focus_col
            .and_then(|c| self.row_edit_cols.iter().position(|&x| x == c))
            .unwrap_or(0);
        let len = self.row_edit_cols.len();
        let next_idx = if reverse {
            (cur_idx + len - 1) % len
        } else {
            (cur_idx + 1) % len
        };
        let next_col = self.row_edit_cols[next_idx];
        self.editing_focus_col = Some(next_col);
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().editing_focus_col = Some(next_col);
            st.refresh(cx);
        });
        if let Some(inp) = self.row_edit_inputs.get(&next_col).cloned() {
            inp.update(cx, |i, cx| i.focus(window, cx));
        }
        cx.notify();
    }

    fn report_stage_outcome_status(&self, outcome: StageEditOutcome, cx: &mut Context<Self>) {
        let msg = match outcome {
            StageEditOutcome::BlockedNotNull => {
                Some((StatusKind::Error, ResultGridMsg::NotNullCannotSetNull))
            }
            StageEditOutcome::BlockedOracleEmptyOnNotNull => Some((
                StatusKind::Error,
                ResultGridMsg::OracleEmptyStringNotNullError,
            )),
            StageEditOutcome::StagedOracleEmptyHint => {
                Some((StatusKind::Info, ResultGridMsg::OracleEmptyStringHint))
            }
            _ => None,
        };
        if let Some((kind, msg_key)) = msg {
            self.app_state.update(cx, |s, cx| {
                let locale = s.locale();
                s.set_status(
                    WorkspaceStatus {
                        kind,
                        text: msg_key.get(locale).into(),
                        detail: None,
                    },
                    cx,
                );
            });
        }
    }

    pub fn stage_cell_value(
        &mut self,
        raw_row: usize,
        data_col: usize,
        val: CellValue,
        cx: &mut Context<Self>,
    ) {
        if self.committing || self.loading {
            return;
        }
        self.clear_row_edit_state(cx);
        let outcome = self.table_state.update(cx, |st, cx| {
            let res = st.delegate_mut().stage_edit(raw_row, data_col, val);
            st.refresh(cx);
            res
        });
        self.report_stage_outcome_status(outcome, cx);
        cx.notify();
    }

    pub fn stage_batch_set_null(
        &mut self,
        rows: Vec<usize>,
        data_col: usize,
        cx: &mut Context<Self>,
    ) {
        if self.committing || self.loading {
            return;
        }
        self.clear_row_edit_state(cx);
        let mut blocked_not_null = false;
        self.table_state.update(cx, |st, cx| {
            for r in rows {
                if st.delegate_mut().stage_edit(r, data_col, CellValue::Null)
                    == StageEditOutcome::BlockedNotNull
                {
                    blocked_not_null = true;
                    break;
                }
            }
            st.refresh(cx);
        });
        if blocked_not_null {
            self.report_stage_outcome_status(StageEditOutcome::BlockedNotNull, cx);
        }
        cx.notify();
    }

    pub fn undo_cell_edit(&mut self, raw_row: usize, data_col: usize, cx: &mut Context<Self>) {
        if self.committing || self.loading {
            return;
        }
        self.clear_row_edit_state(cx);
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().pending_edits.remove(&(raw_row, data_col));
            st.refresh(cx);
        });
        cx.notify();
    }

    pub fn set_single_result(
        &mut self,
        connection_id: i64,
        schema_name: Option<String>,
        result: SqlResult,
        cx: &mut Context<Self>,
    ) {
        self.set_multi_result(connection_id, schema_name, MultiSqlResult::new(result), cx);
    }

    /// Display a single statement's primary result plus all `extra_result_sets` as independent tabs.
    pub fn set_multi_result(
        &mut self,
        connection_id: i64,
        schema_name: Option<String>,
        multi: MultiSqlResult,
        cx: &mut Context<Self>,
    ) {
        self.set_multi_result_with_sql(connection_id, schema_name, None, multi, cx);
    }

    /// Display a single statement's primary result plus all `extra_result_sets` and track source SQL.
    pub fn set_multi_result_with_sql(
        &mut self,
        connection_id: i64,
        schema_name: Option<String>,
        source_sql: Option<String>,
        multi: MultiSqlResult,
        cx: &mut Context<Self>,
    ) {
        self.connection_id = connection_id;
        self.schema_name = schema_name;
        self.stale_error = None;
        self.evicted_for_memory = false;
        self.loading = false;
        self.explain_loading = false;
        self.clear_row_edit_state(cx);
        self.script_log.clear();
        self.explain_view
            .update(cx, |v, cx| v.set_response(None, cx));
        let (results, labels) = flatten_multi_sql_result(multi);
        let shared = results.len() > 1;
        let mut sqls = vec![None; results.len()];
        if let Some(first) = sqls.first_mut() {
            *first = source_sql;
        }
        self.result_shared_elapsed = vec![shared; results.len()];
        self.result_sqls = sqls;
        self.results = results;
        self.result_labels = labels;
        self.active_result_idx = 0;
        self.sub_tab = ResultSubTab::Grid;
        self.sync_active_result_to_views(false, cx);
        cx.notify();
    }

    /// Update the active result batch from a server-side `query_page` response while preserving
    /// the current pushdown sort & filter UI state.
    pub fn set_page_result(
        &mut self,
        connection_id: i64,
        schema_name: Option<String>,
        result: SqlResult,
        cx: &mut Context<Self>,
    ) {
        self.connection_id = connection_id;
        self.schema_name = schema_name;
        self.stale_error = None;
        self.evicted_for_memory = false;
        self.loading = false;
        self.clear_row_edit_state(cx);
        let result = Arc::new(result);
        if let Some(slot) = self.results.get_mut(self.active_result_idx) {
            *slot = result;
            if let Some(shared) = self.result_shared_elapsed.get_mut(self.active_result_idx) {
                *shared = false;
            }
        } else {
            self.results = vec![result];
            self.result_labels = vec![None];
            self.result_sqls = vec![None];
            self.result_shared_elapsed = vec![false];
            self.active_result_idx = 0;
        }
        self.sub_tab = ResultSubTab::Grid;
        self.sync_active_result_to_views(true, cx);
        cx.notify();
    }

    pub fn set_script_results(
        &mut self,
        connection_id: i64,
        schema_name: Option<String>,
        stmts: Vec<SqlStatementResult>,
        cx: &mut Context<Self>,
    ) {
        self.connection_id = connection_id;
        self.schema_name = schema_name;
        self.stale_error = None;
        self.evicted_for_memory = false;
        self.loading = false;
        self.explain_loading = false;
        self.clear_row_edit_state(cx);
        self.explain_view
            .update(cx, |v, cx| v.set_response(None, cx));
        let mut results = Vec::new();
        let mut sqls = Vec::new();
        let mut log_entries = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            let elapsed_ms = stmt.result.as_ref().map(|r| r.elapsed_ms);
            if let Some(res) = stmt.result {
                results.push(Arc::new(res));
                sqls.push(Some(stmt.sql.clone()));
            }
            log_entries.push(ScriptLogEntry {
                index: stmt.index,
                sql: stmt.sql,
                start_line: stmt.start_line,
                end_line: stmt.end_line,
                status: stmt.status,
                elapsed_ms,
                error: stmt.error,
            });
        }
        let len = results.len();
        self.results = results;
        self.result_labels = vec![None; len];
        self.result_sqls = sqls;
        self.result_shared_elapsed = vec![false; len];
        self.script_log = log_entries;
        self.active_result_idx = 0;
        self.sub_tab =
            if self.results.is_empty() || self.script_log.iter().any(|s| s.status != "SUCCESS") {
                ResultSubTab::ScriptLog
            } else {
                ResultSubTab::Grid
            };
        self.sync_active_result_to_views(false, cx);
        cx.notify();
    }

    pub fn set_explain(&mut self, resp: ExplainResponse, cx: &mut Context<Self>) {
        self.stale_error = None;
        self.loading = false;
        self.explain_loading = false;
        self.explain_view
            .update(cx, |v, cx| v.set_response(Some(resp), cx));
        self.sub_tab = ResultSubTab::Explain;
        cx.notify();
    }

    pub fn set_error(&mut self, msg: String, cx: &mut Context<Self>) {
        self.loading = false;
        self.explain_loading = false;
        self.stale_error = Some(msg);
        if self.sub_tab == ResultSubTab::Explain && !self.explain_view.read(cx).has_response() {
            self.sub_tab = ResultSubTab::Grid;
        }
        cx.notify();
    }

    fn sync_active_result_to_views(&mut self, preserve_query: bool, cx: &mut Context<Self>) {
        let (tokens, db_type) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.connection_by_id(self.connection_id).map(|c| c.db_type),
            )
        };
        self.bump_data_version();
        if let Some(res) = self.active_result_arc() {
            self.table_state.update(cx, |st, cx| {
                let del = st.delegate_mut();
                del.db_type = db_type;
                del.committing = self.committing;
                del.load_shared(res, tokens, preserve_query);
                st.refresh(cx);
            });
        }
    }

    fn sync_active_result_tab_status(&self, cx: &mut Context<Self>) {
        let Some(ref tid) = self.tab_id else {
            return;
        };
        let Some(res) = self.active_result() else {
            return;
        };
        let rows = res.rows.len();
        let elapsed_ms = res.elapsed_ms;
        let tid = tid.clone();
        self.app_state.update(cx, |s, cx| {
            let locale = s.locale();
            s.set_tab_status(
                &tid,
                WorkspaceStatus {
                    kind: StatusKind::Success,
                    text: i18n_grid::format_tab_result_status(rows, elapsed_ms, locale),
                    detail: None,
                },
                cx,
            );
        });
    }

    fn build_pending_change_batch(
        &mut self,
        prod_confirm: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<PreparedCommitBatch> {
        let res = self.active_result_arc()?;
        let table_name = res.edit_table.clone()?;
        let edit_schema = res.edit_schema.clone().or_else(|| self.schema_name.clone());
        let conn_id = self.connection_id;
        let pending = self.table_state.read(cx).delegate().pending_edits.clone();
        if pending.is_empty() {
            return None;
        }
        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.db_type)
            .or_else(|| self.table_state.read(cx).delegate().db_type)
            .or_else(|| {
                self.engine
                    .store
                    .get_connection(conn_id)
                    .ok()
                    .map(|c| c.db_type)
            });
        let locator_cols: Vec<zql_core::ColumnInfo> = res
            .columns
            .iter()
            .enumerate()
            .map(|(ci, col)| zql_core::ColumnInfo {
                name: col.source_column.clone().unwrap_or_default(),
                type_name: col.type_name.clone().unwrap_or_default(),
                column_size: None,
                decimal_digits: None,
                nullable: col.nullable,
                default_value: None,
                primary_key: res.edit_pk_columns.iter().any(|(_, idx)| *idx == ci),
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            })
            .collect();
        let resolve_locator = |rix: usize| -> Option<String> {
            if let Some(Some(loc)) = res.row_locators.get(rix) {
                return Some(loc.clone());
            }
            let row = res.rows.get(rix)?;
            if let Some(db_type) = db_type {
                self.engine.data_edit.encode_row_locator_with_types(
                    db_type,
                    conn_id,
                    edit_schema.as_deref(),
                    &table_name,
                    &locator_cols,
                    row,
                    rix,
                    res.binary_cells.as_deref(),
                    &res.edit_pk_columns,
                )
            } else {
                self.engine.data_edit.encode_row_locator(
                    conn_id,
                    edit_schema.as_deref(),
                    &table_name,
                    row,
                    &res.edit_pk_columns,
                )
            }
        };
        let locale = self.app_state.read(cx).locale();
        let mut by_row: HashMap<usize, HashMap<String, CellValue>> = HashMap::new();
        for (&(row_ix, col_ix), val) in &pending {
            let Some(name) = res
                .columns
                .get(col_ix)
                .filter(|col| col.editable)
                .and_then(|col| col.source_column.clone())
            else {
                self.set_error(ResultGridMsg::UnknownColSourceError.get(locale).into(), cx);
                return None;
            };
            if resolve_locator(row_ix).is_none() {
                self.set_error(ResultGridMsg::MissingRowLocatorError.get(locale).into(), cx);
                return None;
            }
            by_row.entry(row_ix).or_default().insert(name, val.clone());
        }
        let updates: Vec<RowUpdateChange> = by_row
            .into_iter()
            .filter_map(|(rix, updates)| {
                let locator = resolve_locator(rix)?;
                let mut original_values = HashMap::new();
                if let Some(orig_row) = res.rows.get(rix) {
                    for (ci, col) in res.columns.iter().enumerate() {
                        if col.editable
                            && let (Some(name), Some(val)) = (&col.source_column, orig_row.get(ci))
                        {
                            original_values.insert(name.clone(), val.clone());
                        }
                    }
                }
                Some(RowUpdateChange {
                    row_locator: locator,
                    original_values,
                    updates,
                })
            })
            .collect();
        if updates.is_empty() {
            return None;
        }
        let col_names: Vec<String> = res
            .columns
            .iter()
            .filter(|c| c.editable)
            .filter_map(|c| c.source_column.clone())
            .collect();
        let batch = DataChangeBatch {
            connection_id: conn_id,
            schema_name: edit_schema.clone(),
            table_name: table_name.clone(),
            inserts: Vec::new(),
            updates,
            deletes: Vec::new(),
            production_confirmation: prod_confirm,
            actor: Some("desktop".to_string()),
        };
        Some(PreparedCommitBatch {
            batch,
            pending,
            edit_schema,
            table_name,
            col_names,
        })
    }

    /// Generate and show dialect SQL preview via `DataEditService::preview_changes` before
    /// committing pending inline edits (`P-10`). Flushes any open inline row editor first.
    pub fn request_commit_preview(&mut self, cx: &mut Context<Self>) {
        if self.committing || self.loading {
            return;
        }
        if self.editing_row.is_some() && !self.apply_inline_row_edit_checked(cx) {
            return;
        }
        let Some(prepared) = self.build_pending_change_batch(None, cx) else {
            return;
        };
        let batch = prepared.batch;
        let update_count = batch.updates.len();
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;
        self.set_preview_modal(
            Some(ResultCommitPreviewState {
                statements: Vec::new(),
                update_count,
                loading: true,
                error: None,
            }),
            cx,
        );
        cx.notify();

        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let Ok(rt_handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let outcome = rt_handle
                .spawn(async move { engine.data_edit.preview_changes(&batch).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.preview_generation != generation || this.preview_modal.is_none() {
                    return;
                }
                let locale = app_state.read(cx).locale();
                match outcome {
                    Ok(Ok(resp)) => {
                        this.preview_modal = Some(ResultCommitPreviewState {
                            statements: resp.statements,
                            update_count: resp.update_count,
                            loading: false,
                            error: None,
                        });
                    }
                    Ok(Err(e)) => {
                        this.preview_modal = Some(ResultCommitPreviewState {
                            statements: Vec::new(),
                            update_count,
                            loading: false,
                            error: Some(format!("[{}] {}", e.code, e.message)),
                        });
                    }
                    Err(e) => {
                        this.preview_modal = Some(ResultCommitPreviewState {
                            statements: Vec::new(),
                            update_count,
                            loading: false,
                            error: Some(i18n_grid::format_commit_preview_failed(
                                &e.to_string(),
                                locale,
                            )),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn commit_inline_edits(&mut self, cx: &mut Context<Self>) {
        self.commit_inline_edits_with_confirm(None, cx);
    }

    fn commit_inline_edits_with_confirm(
        &mut self,
        prod_confirm: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.committing || self.loading {
            return;
        }
        let Some(PreparedCommitBatch {
            batch,
            pending,
            edit_schema,
            table_name,
            col_names,
        }) = self.build_pending_change_batch(prod_confirm, cx)
        else {
            return;
        };
        let conn_id = batch.connection_id;
        let conn_name = self
            .app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        struct ConflictCandidate {
            locator: String,
            original: HashMap<String, CellValue>,
            mine: HashMap<String, CellValue>,
        }
        let conflict_candidates: Vec<ConflictCandidate> = batch
            .updates
            .iter()
            .map(|u| {
                let mut mine = u.original_values.clone();
                for (k, v) in &u.updates {
                    mine.insert(k.clone(), v.clone());
                }
                ConflictCandidate {
                    locator: u.row_locator.clone(),
                    original: u.original_values.clone(),
                    mine,
                }
            })
            .collect();
        let commit_data_version = self.data_version;
        let commit_result_idx = self.active_result_idx;
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        self.set_preview_modal(None, cx);
        self.set_committing(true, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let eng_commit = engine.clone();
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move { eng_commit.data_edit.commit_changes(&batch).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.set_committing(false, cx);
                cx.notify();
            });
            match outcome {
                Ok(Ok(resp)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.set_conflict_modal(None, cx);
                        if this.data_version == commit_data_version
                            && this.active_result_idx == commit_result_idx
                            && let Some(result_slot) = this.results.get_mut(commit_result_idx)
                        {
                            this.table_state.update(cx, |st, cx| {
                                let delegate = st.delegate_mut();
                                // 释放委托持有的共享引用，使 Arc::make_mut 在唯一持有时原地更新零拷贝。
                                delegate.backing = None;
                                let result_mut = Arc::make_mut(result_slot);
                                acknowledge_inline_rows(
                                    &mut result_mut.rows,
                                    &mut delegate.pending_edits,
                                    pending,
                                );
                                delegate.backing = Some(Arc::clone(result_slot));
                                st.refresh(cx);
                            });
                            this.bump_data_version();
                        }
                        app_state.update(cx, |s, cx| {
                            let cur_locale = s.locale();
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: i18n_grid::format_committed_inline_edits(
                                        resp.updated,
                                        cur_locale,
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        cx.notify();
                    });
                }
                Ok(Err(e)) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |_, cx| {
                        let cur_locale = app_state.read(cx).locale();
                        let prompt = ConfirmationPrompt::Production {
                            connection_name: e
                                .confirmation_text
                                .clone()
                                .unwrap_or_else(|| conn_name.clone()),
                            action_label: ResultGridMsg::ConfirmCommitInlineEditsAction
                                .get(cur_locale)
                                .to_string(),
                            detail: Some(e.message.clone()),
                        };
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            this.commit_inline_edits_with_confirm(Some(confirmed.typed_text), cx);
                        });
                    }
                }
                Ok(Err(e)) if e.code == ErrorCode::DataEditConflict => {
                    let eng_probe = engine.clone();
                    let sc_probe = edit_schema.clone();
                    let tbl_probe = table_name.clone();
                    let detail = e.data_edit_conflict_detail();
                    let target_locator = detail.as_ref().and_then(|d| {
                        d.key_token
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                            .or_else(|| {
                                d.change_index
                                    .and_then(|ci| conflict_candidates.get(ci))
                                    .map(|c| c.locator.clone())
                            })
                    });
                    let probed = tokio::runtime::Handle::current()
                        .spawn(async move {
                            if let Some(ref target_loc) = target_locator
                                && let Some(pos) = conflict_candidates
                                    .iter()
                                    .position(|c| &c.locator == target_loc)
                            {
                                let mut cands = conflict_candidates;
                                let cand = cands.swap_remove(pos);
                                let latest = eng_probe
                                    .data_edit
                                    .fetch_conflict_row(
                                        conn_id,
                                        sc_probe.as_deref(),
                                        &tbl_probe,
                                        &cand.locator,
                                        "desktop",
                                    )
                                    .await
                                    .ok()
                                    .flatten();
                                return Some((cand.original, cand.mine, latest));
                            }
                            let mut fallback = None;
                            for cand in conflict_candidates {
                                let latest = eng_probe
                                    .data_edit
                                    .fetch_conflict_row(
                                        conn_id,
                                        sc_probe.as_deref(),
                                        &tbl_probe,
                                        &cand.locator,
                                        "desktop",
                                    )
                                    .await
                                    .ok()
                                    .flatten();
                                let differs = match latest.as_ref() {
                                    None => true,
                                    Some(live) => {
                                        cand.original.iter().any(|(k, v)| live.get(k) != Some(v))
                                    }
                                };
                                if differs {
                                    return Some((cand.original, cand.mine, latest));
                                }
                                if fallback.is_none() {
                                    fallback = Some((cand.original, cand.mine, latest));
                                }
                            }
                            fallback
                        })
                        .await
                        .ok()
                        .flatten();

                    let _ = this.update(cx, |this, cx| {
                        this.conflict_focused = false;
                        if let Some((original, mine, latest)) = probed {
                            this.set_conflict_modal(
                                Some(ResultConflictState {
                                    message: e.message.clone(),
                                    columns: col_names,
                                    original,
                                    mine,
                                    latest,
                                }),
                                cx,
                            );
                        } else {
                            this.set_error(format!("[{}] {}", e.code, e.message), cx);
                        }
                        app_state.update(cx, |s, cx| {
                            let cur_locale = s.locale();
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Error,
                                    text: i18n_grid::format_conflict_detected(
                                        &e.message, cur_locale,
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        cx.notify();
                    });
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.set_error(format!("[{}] {}", e.code, e.message), cx);
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let cur_locale = app_state.read(cx).locale();
                        this.set_error(
                            i18n_grid::format_commit_failed(&e.to_string(), cur_locale),
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }
}

impl Render for ResultGridView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale())
        };
        if self.table_state.read(cx).delegate().locale != locale {
            self.table_state.update(cx, |st, _| {
                st.delegate_mut().locale = locale;
            });
        }
        let mono_font = cx.theme().mono_font_family.clone();
        let active_res = self.active_result();
        let (
            can_pushdown,
            pending_edit_count,
            selected_editable_cell,
            selected_any_cell,
            selected_row_count,
            selected_cell_range_dims,
            has_any_copy_target,
            col_filters,
            col_filter_logic,
            col_labels,
        ) = {
            let del = self.table_state.read(cx).delegate();
            let sel_any = del.active_cell.and_then(|(vis_row, tbl_col)| {
                if tbl_col < 1 {
                    return None;
                }
                let raw_row = *del.visible_indices.get(vis_row)?;
                let data_col = tbl_col - 1;
                (data_col < del.columns.len()).then_some((raw_row, data_col))
            });
            let sel_edit = sel_any.filter(|&(rr, dc)| del.can_edit_cell(rr, dc));
            let range_dims = del.cell_range.map(|r| r.dimensions());
            let has_copy =
                !del.selected_raw_rows.is_empty() || del.cell_range.is_some() || sel_any.is_some();
            (
                del.can_pushdown(),
                del.pending_edits.len(),
                sel_edit,
                sel_any,
                del.selected_raw_rows.len(),
                range_dims,
                has_copy,
                del.column_filters.clone(),
                del.column_filter_logic,
                if self.show_filter_builder && self.sub_tab == ResultSubTab::Grid {
                    del.columns
                        .iter()
                        .map(|c| c.label.clone())
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                },
            )
        };
        let active_copy_fmt = self.active_copy_format(cx);
        let is_local_fallback = active_res.is_some() && !can_pushdown;
        let is_empty_idle = !self.has_output(cx) && self.sub_tab == ResultSubTab::Grid;

        // 3 explicit pane-mode buttons (`折叠` / `还原` / `最大化`) on results header right edge
        let on_mode_1 = self.on_pane_mode.clone();
        let on_mode_2 = self.on_pane_mode.clone();
        let on_mode_3 = self.on_pane_mode.clone();
        let cur_mode = self.pane_mode;
        let pane_mode_controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2XS))
            .flex_shrink_0()
            .child(hairline_v(14.0, &tokens))
            .child(div().w(px(SPACE_2XS)))
            .child(
                zql_icon_button("res-pane-collapse", IconName::ChevronDown)
                    .tooltip(ResultGridMsg::PaneCollapseTooltip.get(locale))
                    .on_click(move |_, window, cx| {
                        if let Some(ref cb) = on_mode_1 {
                            cb(ResultsPaneMode::Collapsed, window, cx);
                        }
                    }),
            )
            .child(
                zql_icon_button("res-pane-normal", IconName::PanelBottom)
                    .tooltip(ResultGridMsg::PaneNormalTooltip.get(locale))
                    .bg(if cur_mode == ResultsPaneMode::Normal {
                        ThemeTokens::color(tokens.surface_active)
                    } else {
                        ThemeTokens::transparent()
                    })
                    .on_click(move |_, window, cx| {
                        if let Some(ref cb) = on_mode_2 {
                            cb(ResultsPaneMode::Normal, window, cx);
                        }
                    }),
            )
            .child(
                zql_icon_button(
                    "res-pane-maximize",
                    if cur_mode == ResultsPaneMode::Maximized {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                )
                .tooltip(if cur_mode == ResultsPaneMode::Maximized {
                    ResultGridMsg::PaneRestoreTooltip.get(locale)
                } else {
                    ResultGridMsg::PaneMaximizeTooltip.get(locale)
                })
                .bg(if cur_mode == ResultsPaneMode::Maximized {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::transparent()
                })
                .on_click(move |_, window, cx| {
                    if let Some(ref cb) = on_mode_3 {
                        let next = if cur_mode == ResultsPaneMode::Maximized {
                            ResultsPaneMode::Normal
                        } else {
                            ResultsPaneMode::Maximized
                        };
                        cb(next, window, cx);
                    }
                }),
            );

        // Unified sub-toolbar result tab bar (`sub_toolbar` + `SegmentedControl::sm()`)
        let mut tab_row = sub_toolbar(&tokens);

        let mut left_tabs = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .min_w_0()
            .overflow_hidden();

        if is_empty_idle {
            left_tabs = left_tabs.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(status_dot(tokens.text_disabled))
                    .child(ResultGridMsg::ResultsHeading.get(locale)),
            );
        } else {
            let mut sub_tab_opts: Vec<SegmentedOption> = Vec::new();
            if self.results.is_empty() {
                let weak_empty = cx.weak_entity();
                sub_tab_opts.push(
                    SegmentedOption::new("res-tab-empty", ResultGridMsg::TabResult.get(locale))
                        .icon(IconName::Table2)
                        .selected(self.sub_tab == ResultSubTab::Grid)
                        .on_select(move |_, cx| {
                            let _ = weak_empty.update(cx, |this, cx| {
                                this.sub_tab = ResultSubTab::Grid;
                                cx.notify();
                            });
                        }),
                );
            } else {
                for idx in 0..self.results.len() {
                    let active =
                        self.sub_tab == ResultSubTab::Grid && self.active_result_idx == idx;
                    let custom_name = self.result_labels.get(idx).and_then(|opt| opt.as_deref());
                    let row_cnt = self.results[idx].rows.len();
                    let lbl = match custom_name {
                        Some(name) => format!("{name} ({row_cnt})"),
                        None if self.results.len() == 1 => {
                            i18n_grid::format_result_tab_single(row_cnt, locale)
                        }
                        None => i18n_grid::format_result_tab_numbered(idx + 1, row_cnt, locale),
                    };
                    let weak_res = cx.weak_entity();
                    sub_tab_opts.push(
                        SegmentedOption::new(SharedString::from(format!("res-tab-{idx}")), lbl)
                            .icon(IconName::Table2)
                            .selected(active)
                            .on_select(move |_, cx| {
                                let _ = weak_res.update(cx, |this, cx| {
                                    if this.active_result_idx != idx {
                                        if !this.can_replace_results(cx) {
                                            return;
                                        }
                                        this.active_result_idx = idx;
                                        this.sync_active_result_to_views(false, cx);
                                        this.sync_active_result_tab_status(cx);
                                    }
                                    this.sub_tab = ResultSubTab::Grid;
                                    this.clear_row_edit_state(cx);
                                    cx.notify();
                                });
                            }),
                    );
                }
            }

            if self.has_explain(cx) {
                let weak_exp = cx.weak_entity();
                sub_tab_opts.push(
                    SegmentedOption::new("res-sub-explain", ResultGridMsg::TabExplain.get(locale))
                        .icon(IconName::Zap)
                        .selected(self.sub_tab == ResultSubTab::Explain)
                        .tone(SegmentedTone::Tinted(tokens.warning))
                        .on_select(move |_, cx| {
                            let _ = weak_exp.update(cx, |this, cx| {
                                this.sub_tab = ResultSubTab::Explain;
                                cx.notify();
                            });
                        }),
                );
            }
            if !self.script_log.is_empty() {
                let has_script_failure = self.script_log.iter().any(|s| s.error.is_some());
                let weak_log = cx.weak_entity();
                let log_label = if has_script_failure {
                    i18n_grid::format_script_log_tab_with_failure(self.script_log.len(), locale)
                } else {
                    i18n_grid::format_script_log_tab(self.script_log.len(), locale)
                };
                sub_tab_opts.push(
                    SegmentedOption::new("res-sub-log", log_label)
                        .icon(IconName::FileText)
                        .selected(self.sub_tab == ResultSubTab::ScriptLog)
                        .tone(if has_script_failure {
                            SegmentedTone::Danger
                        } else {
                            SegmentedTone::Normal
                        })
                        .on_select(move |_, cx| {
                            let _ = weak_log.update(cx, |this, cx| {
                                this.sub_tab = ResultSubTab::ScriptLog;
                                cx.notify();
                            });
                        }),
                );
            }

            left_tabs = left_tabs.child(
                SegmentedControl::new("res-sub-tabs")
                    .sm()
                    .items(sub_tab_opts),
            );
        }

        // Right toolbar: filter input, inline edit/commit, export, + 3 pane-mode icons (hidden when empty)
        let mut right_tools = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .flex_shrink_0();

        if let Some(res) = active_res
            && self.sub_tab == ResultSubTab::Grid
            && !res.columns.is_empty()
        {
            right_tools = right_tools.child(
                div()
                    .w(px(184.0))
                    .mr(px(SPACE_2XS))
                    .child(Input::new(&self.filter_input).small().cleanable(true)),
            );
            let filter_tip = if col_filters.is_empty() {
                ResultGridMsg::ColFilterTooltip.get(locale).to_string()
            } else {
                i18n_grid::format_col_filter_active_tooltip(col_filters.len(), locale)
            };
            let filter_active = self.show_filter_builder || !col_filters.is_empty();
            right_tools = right_tools.child(
                zql_icon_button("res-toggle-col-filters", IconName::ListFilter)
                    .tooltip(filter_tip)
                    .bg(if filter_active {
                        ThemeTokens::color(tokens.surface_active)
                    } else {
                        ThemeTokens::transparent()
                    })
                    .text_color(ThemeTokens::color(if !col_filters.is_empty() {
                        tokens.primary
                    } else {
                        tokens.text_secondary
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_filter_builder = !this.show_filter_builder;
                        cx.notify();
                    })),
            );

            let grid_ent = cx.entity().clone();
            let active_copy_short = active_copy_fmt.short_label_for(locale);
            let active_copy_menu = active_copy_fmt.menu_label_for(locale);
            let copy_btn_label = i18n_grid::format_copy_btn_label(active_copy_short, locale);
            let copy_tip = if selected_row_count > 0 {
                i18n_grid::format_copy_tip_rows(active_copy_menu, selected_row_count, locale)
            } else if let Some((rc, cc)) = selected_cell_range_dims {
                i18n_grid::format_copy_tip_range(active_copy_menu, rc, cc, locale)
            } else {
                i18n_grid::format_copy_tip_default(active_copy_menu, locale)
            };
            right_tools = right_tools.child(
                Button::new("res-copy-format-menu")
                    .ghost()
                    .small()
                    .h(px(CONTROL_SM))
                    .bg(if has_any_copy_target {
                        ThemeTokens::color(tokens.primary_soft)
                    } else {
                        ThemeTokens::transparent()
                    })
                    .text_color(ThemeTokens::color(if has_any_copy_target {
                        tokens.primary
                    } else {
                        tokens.text_secondary
                    }))
                    .icon(IconName::Copy)
                    .label(copy_btn_label)
                    .dropdown_caret(true)
                    .tooltip(copy_tip)
                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                        menu = menu.min_w(px(268.0));
                        if has_any_copy_target {
                            let g_now = grid_ent.clone();
                            menu = menu
                                .item(
                                    PopupMenuItem::new(i18n_grid::format_copy_now_menu_item(
                                        active_copy_short,
                                        locale,
                                    ))
                                    .icon(IconName::Copy)
                                    .on_click(
                                        move |_, _, cx| {
                                            g_now.update(cx, |this, cx| {
                                                this.copy_current_selection(cx);
                                            });
                                        },
                                    ),
                                )
                                .separator();
                        }
                        for &fmt in ResultCopyFormat::ALL {
                            let g_fmt = grid_ent.clone();
                            menu = menu.item(
                                PopupMenuItem::new(i18n_grid::format_default_copy_format_item(
                                    fmt.menu_label_for(locale),
                                    locale,
                                ))
                                .checked(active_copy_fmt == fmt)
                                .on_click(move |_, _, cx| {
                                    g_fmt.update(cx, |this, cx| {
                                        this.set_active_copy_format(fmt, cx);
                                    });
                                }),
                            );
                        }
                        if selected_row_count > 0 || selected_cell_range_dims.is_some() {
                            let g_clear = grid_ent.clone();
                            menu = menu.separator().item(
                                PopupMenuItem::new(
                                    ResultGridMsg::ClearSelectionMenuItem.get(locale),
                                )
                                .icon(ComponentIconName::Close)
                                .on_click(move |_, _, cx| {
                                    g_clear.update(cx, |this, cx| this.clear_selected_rows(cx));
                                }),
                            );
                        }
                        menu
                    }),
            );

            if self.editing_row.is_none()
                && let Some((raw_row, data_col)) = selected_editable_cell
            {
                right_tools = right_tools.child(
                    zql_icon_button("res-inline-edit-btn", IconName::Pencil)
                        .tooltip(ResultGridMsg::EditCurrentRowTooltip.get(locale))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.begin_row_edit(raw_row, data_col, window, cx);
                        })),
                );
            }

            if pending_edit_count > 0 {
                right_tools = right_tools
                    .child(
                        zql_icon_button("res-inline-discard", IconName::Undo2)
                            .tooltip(i18n_grid::format_discard_pending_tooltip(
                                pending_edit_count,
                                locale,
                            ))
                            .disabled(self.committing)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_row_edit_state(cx);
                                this.table_state.update(cx, |st, cx| {
                                    st.delegate_mut().pending_edits.clear();
                                    st.refresh(cx);
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("res-inline-commit")
                            .primary()
                            .small()
                            .icon(IconName::Save)
                            .label(i18n_grid::format_inline_commit_label(
                                pending_edit_count,
                                locale,
                            ))
                            .tooltip(i18n_grid::format_commit_pending_tooltip(
                                pending_edit_count,
                                locale,
                            ))
                            .disabled(self.committing || self.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_commit_preview(cx);
                            })),
                    );
            }

            let on_export = self.on_export.clone();
            right_tools = right_tools.child(
                zql_icon_button("res-export-btn", IconName::Download)
                    .tooltip(ResultGridMsg::ExportResultsTooltip.get(locale))
                    .on_click(move |_, window, cx| {
                        if let Some(ref cb) = on_export {
                            cb(window, cx);
                        }
                    }),
            );
        } else if is_empty_idle {
            right_tools = right_tools.child(self.render_page_size_control(
                "res-idle-page-size",
                ResultGridMsg::PageSizeIdleTooltip.get(locale),
                locale,
                &tokens,
                cx,
            ));
        }

        right_tools = right_tools.child(pane_mode_controls);
        tab_row = tab_row.child(left_tabs).child(right_tools);

        // Pre-compute cached column numeric stats before borrowing `self.results` immutably (`P2-4`).
        let cached_selected_stats = if self.sub_tab == ResultSubTab::Grid
            && let Some((_, data_col)) = selected_any_cell
            && let Some(res_arc) = self.active_result_arc()
            && !res_arc.columns.is_empty()
        {
            Some(self.cached_col_numeric_stats(data_col, &res_arc))
        } else {
            None
        };
        let active_res = self.active_result();

        // Dedicated 34px bottom `.result-grid-pagination` bar when a tabular result is active
        let pagination_bar = active_res.and_then(|res| {
            if self.sub_tab != ResultSubTab::Grid || res.columns.is_empty() {
                return None;
            }
            let page_size = res.page_size.max(1);
            let prev_off = res.offset.saturating_sub(page_size);
            let next_off = res.offset + page_size;
            let page_num = res.offset / page_size + 1;
            let disable_prev = res.offset == 0;
            let disable_next = !res.has_more;
            let speed_dot = elapsed_accent(res.elapsed_ms, &tokens);
            let elapsed_prefix = if self.active_result_is_shared_elapsed() {
                ResultGridMsg::SharedElapsedPrefix.get(locale)
            } else {
                ""
            };
            let range_text = if res.rows.is_empty() {
                ResultGridMsg::ZeroRows.get(locale).to_string()
            } else {
                i18n_grid::format_row_range(
                    res.offset + 1,
                    res.offset + res.rows.len(),
                    res.rows.len(),
                    locale,
                )
            };

            let mut left_meta = div()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .min_w_0()
                .overflow_hidden()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(status_dot(speed_dot))
                .child(range_text)
                .child(if res.elapsed_ms >= SLOW_QUERY_MS {
                    tinted_badge(
                        format!("{elapsed_prefix}{} ms", res.elapsed_ms),
                        tokens.warning,
                        &tokens,
                    )
                    .into_any_element()
                } else {
                    div()
                        .font_family(mono_font.clone())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("· {elapsed_prefix}{} ms", res.elapsed_ms))
                        .into_any_element()
                });
            if is_local_fallback {
                left_meta = left_meta.child(tinted_badge(
                    ResultGridMsg::LocalFilterSortBadge.get(locale),
                    tokens.warning,
                    &tokens,
                ));
            }
            if selected_row_count > 0 {
                left_meta = left_meta.child(tinted_badge(
                    i18n_grid::format_selected_rows_badge(selected_row_count, locale),
                    tokens.primary,
                    &tokens,
                ));
            } else if let Some((r_cnt, c_cnt)) = selected_cell_range_dims
                && (r_cnt > 1 || c_cnt > 1)
            {
                left_meta = left_meta.child(tinted_badge(
                    i18n_grid::format_selected_range_badge(r_cnt, c_cnt, locale),
                    tokens.primary,
                    &tokens,
                ));
            }
            // Live selected cell / column quick numeric stats in footer (cached O(1) per frame, P2-4)
            if let Some((raw_row, data_col)) = selected_any_cell
                && let Some(col_info) = res.columns.get(data_col)
            {
                let (num_count, num_sum) = cached_selected_stats.unwrap_or((0, 0.0));
                let mut stat_pill = div()
                    .h(px(BADGE_HEIGHT))
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.surface_inset))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(mono_font.clone())
                    .text_size(px(FONT_XS))
                    .line_height(px(BADGE_HEIGHT));
                stat_pill = stat_pill.child(
                    div()
                        .truncate()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(format!("R{} · {}", raw_row + 1, col_info.label)),
                );
                if num_count > 0 {
                    let avg = num_sum / (num_count as f64);
                    stat_pill = stat_pill.child(
                        div()
                            .flex_shrink_0()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.code_number))
                            .child(format!("Σ {num_sum:.2} · μ {avg:.2}")),
                    );
                }
                left_meta = left_meta.child(stat_pill);
            }

            let page_size_ctrl = self.render_page_size_control(
                "res-footer-page-size",
                ResultGridMsg::PageSizeFooterTooltip.get(locale),
                locale,
                &tokens,
                cx,
            );

            let right_pager = div()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .flex_shrink_0()
                .child(page_size_ctrl)
                .child(hairline_v(12.0, &tokens))
                .child(
                    zql_icon_button("res-page-prev", IconName::ChevronLeft)
                        .tooltip(ResultGridMsg::PrevPageTooltip.get(locale))
                        .disabled(disable_prev)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(cb) = this.on_page.clone() {
                                let q = this.current_pushdown_query(cx);
                                cb(prev_off, q, window, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .px(px(SPACE_XS))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(i18n_grid::format_page_number(page_num, locale)),
                )
                .child(
                    zql_icon_button("res-page-next", IconName::ChevronRight)
                        .tooltip(ResultGridMsg::NextPageTooltip.get(locale))
                        .disabled(disable_next)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(cb) = this.on_page.clone() {
                                let q = this.current_pushdown_query(cx);
                                cb(next_off, q, window, cx);
                            }
                        })),
                );

            Some(workspace_footer_bar(
                left_meta.into_any_element(),
                right_pager.into_any_element(),
                &tokens,
            ))
        });

        // Zero-jump 32px bottom footer bar: hosts inline cell-edit actions while editing, or pagination/summary at rest
        let footer_bar = if let Some(raw_row) = self.editing_row {
            let focus_col = self
                .editing_focus_col
                .or_else(|| self.row_edit_cols.first().copied());
            let (col_hint, focus_col_nullable) = focus_col
                .and_then(|c| {
                    self.table_state
                        .read(cx)
                        .delegate()
                        .columns
                        .get(c)
                        .map(|col| (Some(col.label.clone()), col.nullable))
                })
                .unwrap_or((None, true));
            let is_oracle = is_oracle_empty_as_null(self.connection_db_type(cx));
            let oracle_empty_blocked = is_oracle && !focus_col_nullable;
            let heading =
                i18n_grid::format_edit_bar_heading(raw_row + 1, col_hint.as_deref(), locale);
            let edit_left = div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .child(status_dot(tokens.primary))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.primary))
                        .child(heading),
                );
            let edit_right = div()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .flex_shrink_0()
                .children(focus_col.map(|dc| {
                    let mut btn = Button::new("res-row-edit-null")
                        .ghost()
                        .small()
                        .label(ResultGridMsg::EditBarSetNull.get(locale))
                        .disabled(!focus_col_nullable);
                    if !focus_col_nullable {
                        btn = btn.tooltip(ResultGridMsg::NotNullCannotSetNull.get(locale));
                    }
                    btn.on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_inline_row_edit(cx);
                        this.stage_cell_value(raw_row, dc, CellValue::Null, cx);
                    }))
                }))
                .children(focus_col.map(|dc| {
                    let mut btn = Button::new("res-row-edit-empty")
                        .ghost()
                        .small()
                        .label(ResultGridMsg::EditBarEmptyStr.get(locale))
                        .disabled(oracle_empty_blocked);
                    if oracle_empty_blocked {
                        btn = btn.tooltip(ResultGridMsg::OracleEmptyStringNotNullError.get(locale));
                    } else if is_oracle {
                        btn = btn.tooltip(ResultGridMsg::OracleEmptyStringHint.get(locale));
                    }
                    btn.on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_inline_row_edit(cx);
                        this.stage_cell_value(raw_row, dc, CellValue::from_string(""), cx);
                    }))
                }))
                .child(
                    Button::new("res-row-edit-cancel")
                        .ghost()
                        .small()
                        .label(ResultGridMsg::EditBarCancel.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_inline_row_edit(cx);
                        })),
                )
                .child(
                    Button::new("res-row-edit-apply")
                        .primary()
                        .small()
                        .label(ResultGridMsg::EditBarApply.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_inline_row_edit(cx);
                        })),
                );
            Some(workspace_footer_bar(
                edit_left.into_any_element(),
                edit_right.into_any_element(),
                &tokens,
            ))
        } else {
            pagination_bar
        };

        // Error overlay banner above stale results
        let error_strip = self.stale_error.clone().map(|err_msg| {
            let retry_cb = self.on_retry.clone();
            div()
                .p(px(SPACE_SM))
                .child(ErrorBanner::render_with_title_for(
                    "res-stale-retry",
                    ResultGridMsg::SqlExecFailedTitle.get(locale),
                    err_msg,
                    retry_cb.map(|cb| {
                        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                            cb(window, cx);
                        }
                    }),
                    locale,
                    &tokens,
                ))
        });

        // Re-runs and page turns keep the previous grid on screen (dimmed) instead of flashing a
        // full-panel spinner; the spinner is only for the very first result.
        let keep_stale_grid = self.loading
            && self.sub_tab == ResultSubTab::Grid
            && active_res.is_some_and(|r| !r.columns.is_empty());
        let content = if self.loading && !keep_stale_grid {
            PanelLoading::render(ResultGridMsg::LoadingQuery.get(locale), &tokens)
                .into_any_element()
        } else {
            match self.sub_tab {
                ResultSubTab::Explain if self.has_explain(cx) => {
                    self.explain_view.clone().into_any_element()
                }
                ResultSubTab::ScriptLog => div()
                    .id("script-log-scroll")
                    .size_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .children(self.script_log.iter().map(|s| {
                                let ok = s.error.is_none();
                                let rail = if ok { tokens.success } else { tokens.danger };
                                div()
                                    .relative()
                                    .pl(px(SPACE_LG + 2.5))
                                    .pr(px(SPACE_LG))
                                    .py(px(SPACE_MD))
                                    .bg(if ok {
                                        ThemeTokens::transparent()
                                    } else {
                                        ThemeTokens::color_alpha(
                                            tokens.danger,
                                            if tokens.mode.is_dark() { 0.09 } else { 0.05 },
                                        )
                                    })
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .top_0()
                                            .bottom_0()
                                            .w(px(2.5))
                                            .bg(ThemeTokens::color(rail)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(tinted_badge(
                                                        format!("#{}", s.index + 1),
                                                        rail,
                                                        &tokens,
                                                    ))
                                                    .child(tinted_badge(
                                                        s.status.clone(),
                                                        rail,
                                                        &tokens,
                                                    ))
                                                    .child(
                                                        div()
                                                            .font_family(mono_font.clone())
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_muted,
                                                            ))
                                                            .child(format!(
                                                                "L{}–{}",
                                                                s.start_line, s.end_line
                                                            )),
                                                    ),
                                            )
                                            .children(s.elapsed_ms.map(|ms| {
                                                tinted_badge(
                                                    format!("{ms} ms"),
                                                    if ms >= 1000 {
                                                        tokens.warning
                                                    } else {
                                                        tokens.code_type
                                                    },
                                                    &tokens,
                                                )
                                            })),
                                    )
                                    .child(
                                        div()
                                            .px(px(SPACE_SM))
                                            .py(px(SPACE_XS))
                                            .rounded(ThemeTokens::radius_sm())
                                            .bg(ThemeTokens::color(tokens.surface_subtle))
                                            .font_family(mono_font.clone())
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(s.sql.clone()),
                                    )
                                    .children(s.error.clone().map(|e| {
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.danger))
                                            .child(e)
                                    }))
                            })),
                    )
                    .into_any_element(),
                ResultSubTab::Grid | ResultSubTab::Explain => {
                    if let Some(res) = active_res {
                        if res.columns.is_empty() {
                            let (ok_fg, ok_bg, ok_border) = tokens.badge_tint(tokens.success);
                            div()
                                .size_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(SPACE_MD))
                                .p(px(SPACE_2XL))
                                .child(
                                    div()
                                        .size(px(ROW_LIST))
                                        .rounded(ThemeTokens::radius_lg())
                                        .bg(ok_bg)
                                        .border_1()
                                        .border_color(ok_border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Icon::new(IconName::CircleCheck)
                                                .size(px(ICON_LG))
                                                .text_color(ok_fg),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_LG))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(ResultGridMsg::StatementCompleted.get(locale)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(tinted_badge(
                                            i18n_grid::format_affected_rows_badge(
                                                res.affected_rows,
                                                locale,
                                            ),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            i18n_grid::format_elapsed_ms_badge(
                                                res.elapsed_ms,
                                                locale,
                                            ),
                                            tokens.code_type,
                                            &tokens,
                                        )),
                                )
                                .children((!res.warnings.is_empty()).then(|| {
                                    div()
                                        .text_center()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(res.warnings.join(" · "))
                                }))
                                .into_any_element()
                        } else {
                            let grid_pane = div()
                                .id("res-data-table-pane")
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                                    if !ev.modifiers.shift {
                                        return;
                                    }
                                    let delta = ev.delta.pixel_delta(px(ROW_GRID));
                                    if delta.x == px(0.0) && delta.y != px(0.0) {
                                        cx.stop_propagation();
                                        this.table_state.update(cx, |st, cx| {
                                            let head_bounds = st.horizontal_scroll_handle.bounds();
                                            let col_len = st.delegate().columns.len();
                                            let mut total_w = px(0.0);
                                            for dc in 0..col_len {
                                                total_w +=
                                                    st.col_width(dc + 1).unwrap_or(px(148.0));
                                            }
                                            let max_x =
                                                st.horizontal_scroll_handle.max_offset().x.max(
                                                    (total_w - head_bounds.size.width).max(px(0.0)),
                                                );
                                            let mut off = st.horizontal_scroll_handle.offset();
                                            let next_x = (off.x + delta.y).clamp(-max_x, px(0.0));
                                            if next_x != off.x {
                                                off.x = next_x;
                                                st.horizontal_scroll_handle.set_offset(off);
                                                cx.notify();
                                            }
                                        });
                                    }
                                }))
                                .child(
                                    DataTable::new(&self.table_state)
                                        .with_size(px(ROW_GRID))
                                        .header_row_height(px(ROW_GRID))
                                        .stripe(true)
                                        .bordered(false)
                                        .scrollbar_visible(true, true),
                                );

                            grid_pane.into_any_element()
                        }
                    } else if self.stale_error.is_some() {
                        div().size_full().into_any_element()
                    } else if self.evicted_for_memory {
                        guide_strip(
                            IconName::RefreshCw,
                            ResultGridMsg::EvictedResultsTitle.get(locale),
                            ResultGridMsg::EvictedResultsHint.get(locale),
                            &tokens,
                        )
                    } else {
                        guide_strip(
                            IconName::Table2,
                            ResultGridMsg::EmptyResultsTitle.get(locale),
                            ResultGridMsg::EmptyResultsHint.get(locale),
                            &tokens,
                        )
                    }
                }
            }
        };

        let current_offset = active_res.map(|r| r.offset).unwrap_or(0);
        let conflict_overlay = if let Some(ref conflict) = self.conflict_modal {
            if !self.conflict_focused {
                self.conflict_focused = true;
                window.focus(&self.conflict_focus, cx);
            }
            let deleted_remotely = conflict.latest.is_none();
            let rows: Vec<ConflictColumnRow> = conflict
                .columns
                .iter()
                .map(|col| {
                    let orig = conflict.original.get(col).unwrap_or(&CellValue::Null);
                    let mine = conflict.mine.get(col).unwrap_or(&CellValue::Null);
                    let latest_val = conflict
                        .latest
                        .as_ref()
                        .map(|m| m.get(col).unwrap_or(&CellValue::Null));
                    let kind = classify_conflict_column(orig, mine, latest_val);
                    ConflictColumnRow {
                        column: col.clone().into(),
                        kind,
                        original: ConflictCellDisplay::from_cell_value(
                            orig,
                            CellValue::as_display_string,
                        ),
                        mine: ConflictCellDisplay::from_cell_value(
                            mine,
                            CellValue::as_display_string,
                        ),
                        latest: latest_val.map(|v| {
                            ConflictCellDisplay::from_cell_value(v, CellValue::as_display_string)
                        }),
                    }
                })
                .collect();

            let close_weak = cx.weak_entity();
            let on_cancel: OverlayCloseCallback = Rc::new(move |_, cx| {
                let _ = close_weak.update(cx, |this, cx| {
                    this.set_conflict_modal(None, cx);
                    cx.notify();
                });
            });

            // P2-8: Reload the original query bound to the active result rather than invoking
            // `on_retry` (which executes arbitrary SQL under the editor cursor).
            let reload_cb = self.on_reload_result.clone();
            let page_cb = self.on_page.clone();
            let footer_actions = vec![
                Button::new("res-conflict-refresh")
                    .primary()
                    .icon(IconName::RefreshCw)
                    .label(ResultGridMsg::ConflictDiscardAndRefresh.get(locale))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_conflict_modal(None, cx);
                        this.clear_row_edit_state(cx);
                        this.table_state.update(cx, |st, cx| {
                            st.delegate_mut().pending_edits.clear();
                            st.refresh(cx);
                        });
                        if let Some(ref cb) = reload_cb {
                            cb(window, cx);
                        } else if let Some(ref cb) = page_cb {
                            let q = this.current_pushdown_query(cx);
                            cb(current_offset, q, window, cx);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            ];

            Some(render_conflict_modal_for(
                ConflictModalSpec {
                    id: "res-conflict".into(),
                    title: ResultGridMsg::ConflictModalTitle.get(locale).into(),
                    message: conflict.message.clone().into(),
                    deleted_remotely,
                    rows,
                    focus_handle: self.conflict_focus.clone(),
                    on_cancel,
                    footer_actions,
                },
                locale,
                window,
                &tokens,
            ))
        } else {
            self.conflict_focused = false;
            None
        };

        let preview_overlay = if let Some(ref preview) = self.preview_modal {
            if !self.preview_focused {
                self.preview_focused = true;
                window.focus(&self.preview_focus, cx);
            }
            let preview_loading = preview.loading;
            let preview_has_error = preview.error.is_some();
            let can_confirm =
                !preview_loading && !preview_has_error && !preview.statements.is_empty();
            let body = if preview_loading {
                div()
                    .p(px(SPACE_XL))
                    .child(PanelLoading::render(
                        ResultGridMsg::CommitPreviewLoading.get(locale),
                        &tokens,
                    ))
                    .into_any_element()
            } else if let Some(ref err) = preview.error {
                div()
                    .p(px(SPACE_XL))
                    .child(inline_feedback_banner(false, err.clone(), &tokens))
                    .into_any_element()
            } else {
                let sql_preview_text = preview.statements.join("\n");
                div()
                    .p(px(SPACE_XL))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(i18n_grid::format_commit_preview_summary(
                                preview.update_count,
                                locale,
                            )),
                    )
                    .child(
                        div()
                            .id("res-commit-preview-sql")
                            .max_h(px(280.0))
                            .overflow_y_scrollbar()
                            .p(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .font_family(mono_font.clone())
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(sql_preview_text),
                    )
                    .into_any_element()
            };
            let close_weak = cx.weak_entity();
            let on_close: OverlayCloseCallback = Rc::new(move |_, cx| {
                let _ = close_weak.update(cx, |this, cx| {
                    this.set_preview_modal(None, cx);
                    cx.notify();
                });
            });
            let footer_right = div()
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .child(
                    Button::new("res-preview-cancel")
                        .ghost()
                        .label(ResultGridMsg::CommitPreviewCancel.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_preview_modal(None, cx);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("res-preview-confirm")
                        .primary()
                        .icon(IconName::Save)
                        .label(ResultGridMsg::CommitPreviewConfirm.get(locale))
                        .disabled(!can_confirm || self.committing)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.commit_inline_edits(cx);
                        })),
                )
                .into_any_element();

            Some(
                ModalShell::new(
                    "res-commit-preview",
                    IconName::FileCode,
                    ResultGridMsg::CommitPreviewTitle.get(locale),
                )
                .locale(locale)
                .width(MODAL_FORM_WIDTH)
                .focus_handle(self.preview_focus.clone())
                .body(body)
                .footer(None, Some(footer_right))
                .on_close(on_close)
                .render(window, &tokens),
            )
        } else {
            self.preview_focused = false;
            None
        };

        // Per-column independent operator filter builder strip
        let col_filter_strip = if self.show_filter_builder
            && self.sub_tab == ResultSubTab::Grid
            && !col_labels.is_empty()
        {
            if self.filter_col_select_labels != col_labels {
                self.filter_col_select_labels = col_labels.clone();
                let items: Vec<FilterColSelectItem> = col_labels
                    .iter()
                    .enumerate()
                    .map(|(index, label)| FilterColSelectItem {
                        index,
                        label: label.clone().into(),
                    })
                    .collect();
                let sel_ix = self.draft_filter_col.min(items.len().saturating_sub(1));
                self.draft_filter_col = sel_ix;
                self.draft_filter_col_select.update(cx, |s, cx| {
                    s.set_items(SearchableVec::new(items), window, cx);
                    s.set_selected_index(Some(IndexPath::new(sel_ix)), window, cx);
                });
            }
            let sel_op = self.draft_filter_op;
            let takes_val = filter_operator_takes_value(sel_op);
            let weak_and = cx.weak_entity();
            let weak_or = cx.weak_entity();

            let mut row = div()
                .w_full()
                .flex_shrink_0()
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .bg(ThemeTokens::color(tokens.surface))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .flex_col()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .flex_wrap()
                        .child(
                            DropdownSelect::new("res-cf-logic-seg")
                                .sm()
                                .locale(locale)
                                .item(
                                    DropdownOption::new("res-cf-logic-and", "AND")
                                        .selected(col_filter_logic == FilterLogic::And)
                                        .tone(DropdownTone::Tinted(tokens.primary))
                                        .on_select(move |window, cx| {
                                            let _ = weak_and.update(cx, |this, cx| {
                                                let can_push = this
                                                    .table_state
                                                    .read(cx)
                                                    .delegate()
                                                    .can_pushdown();
                                                let changed =
                                                    this.table_state.update(cx, |st, cx| {
                                                        if st.delegate().column_filter_logic
                                                            == FilterLogic::And
                                                        {
                                                            return false;
                                                        }
                                                        st.delegate_mut().column_filter_logic =
                                                            FilterLogic::And;
                                                        if !can_push {
                                                            st.delegate_mut().rebuild_visible();
                                                            st.refresh(cx);
                                                        }
                                                        true
                                                    });
                                                if changed && can_push {
                                                    this.trigger_pushdown(window, cx);
                                                }
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    DropdownOption::new("res-cf-logic-or", "OR")
                                        .selected(col_filter_logic == FilterLogic::Or)
                                        .tone(DropdownTone::Tinted(tokens.warning))
                                        .on_select(move |window, cx| {
                                            let _ = weak_or.update(cx, |this, cx| {
                                                let can_push = this
                                                    .table_state
                                                    .read(cx)
                                                    .delegate()
                                                    .can_pushdown();
                                                let changed =
                                                    this.table_state.update(cx, |st, cx| {
                                                        if st.delegate().column_filter_logic
                                                            == FilterLogic::Or
                                                        {
                                                            return false;
                                                        }
                                                        st.delegate_mut().column_filter_logic =
                                                            FilterLogic::Or;
                                                        if !can_push {
                                                            st.delegate_mut().rebuild_visible();
                                                            st.refresh(cx);
                                                        }
                                                        true
                                                    });
                                                if changed && can_push {
                                                    this.trigger_pushdown(window, cx);
                                                }
                                                cx.notify();
                                            });
                                        }),
                                ),
                        )
                        .child(
                            div().w(px(164.0)).child(
                                Select::new(&self.draft_filter_col_select)
                                    .id("res-cf-col-select")
                                    .small()
                                    .menu_width(px(200.0)),
                            ),
                        )
                        .child(
                            div().w(px(164.0)).child(
                                Select::new(&self.draft_filter_op_select)
                                    .id("res-cf-op-select")
                                    .small()
                                    .menu_width(px(210.0)),
                            ),
                        )
                        .children(takes_val.then(|| {
                            div()
                                .w(px(210.0))
                                .child(Input::new(&self.draft_filter_val_input).small())
                        }))
                        .child(
                            Button::new("res-cf-add")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .label(ResultGridMsg::FilterAddRule.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.add_column_filter_rule(window, cx);
                                })),
                        )
                        .children((!col_filters.is_empty()).then(|| {
                            Button::new("res-cf-clear")
                                .ghost()
                                .small()
                                .label(ResultGridMsg::FilterClearAll.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_column_filters(window, cx);
                                }))
                        })),
                );

            if !col_filters.is_empty() {
                row = row.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .children(col_filters.iter().enumerate().map(|(ix, rule)| {
                            let summary = match &rule.value {
                                Some(v) => format!(
                                    "{} {} \"{}\"",
                                    rule.column,
                                    filter_operator_label_for(rule.operator, locale),
                                    v
                                ),
                                None => format!(
                                    "{} {}",
                                    rule.column,
                                    filter_operator_label_for(rule.operator, locale)
                                ),
                            };
                            div()
                                .px(px(SPACE_SM))
                                .py(px(SPACE_2XS))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(summary),
                                )
                                .child(
                                    zql_icon_button(("res-cf-rm", ix), ComponentIconName::Close)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.remove_column_filter_rule(ix, window, cx);
                                        })),
                                )
                        })),
                );
            }
            Some(row)
        } else {
            None
        };

        div()
            .id("res-grid-root")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if !this.is_dragging_cells {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.is_dragging_cells = false;
                    this.last_drag_pos = None;
                    return;
                }
                this.last_drag_pos = Some(ev.position);
                this.update_drag_focus_from_point(ev.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.is_dragging_cells = false;
                    this.last_drag_pos = None;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.is_dragging_cells = false;
                    this.last_drag_pos = None;
                }),
            )
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.editing_custom_page_size && ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.editing_custom_page_size = false;
                    cx.notify();
                    return;
                }
                if this.editing_row.is_none()
                    || this.app_state.read(cx).cell_viewer.is_some()
                    || this.conflict_modal.is_some()
                    || this.preview_modal.is_some()
                {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.cancel_inline_row_edit(cx);
                } else if key == "tab" {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.focus_next_edit_col(ev.keystroke.modifiers.shift, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let text_entry_focused = this
                    .filter_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                    || this.editing_row.is_some()
                    || this.editing_custom_page_size
                    || this
                        .custom_page_size_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .draft_filter_val_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .draft_filter_col_select
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this
                        .draft_filter_op_select
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this.app_state.read(cx).cell_viewer.is_some()
                    || this.conflict_modal.is_some()
                    || GlobalState::is_in_deferred_context(cx);
                if text_entry_focused || this.sub_tab != ResultSubTab::Grid {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                let modifier = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
                if modifier && key.eq_ignore_ascii_case("a") && !ev.keystroke.modifiers.shift {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.table_state.update(cx, |st, cx| {
                        let del = st.delegate_mut();
                        if !del.visible_indices.is_empty() && !del.columns.is_empty() {
                            del.clear_row_selection();
                            del.cell_range = Some(CellRangeSelection {
                                anchor: (0, 0),
                                focus: (del.visible_indices.len() - 1, del.columns.len() - 1),
                            });
                            del.active_cell = Some((0, 1));
                        }
                        cx.notify();
                    });
                    cx.notify();
                } else if modifier && key.eq_ignore_ascii_case("c") && !ev.keystroke.modifiers.shift
                {
                    if this.copy_current_selection(cx) {
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                } else if !modifier && matches!(key, "up" | "down" | "left" | "right") {
                    cx.stop_propagation();
                    window.prevent_default();
                    let (dr, dc) = match key {
                        "up" => (-1, 0),
                        "down" => (1, 0),
                        "left" => (0, -1),
                        "right" => (0, 1),
                        _ => (0, 0),
                    };
                    this.move_cell_selection_by_key(dr, dc, ev.keystroke.modifiers.shift, cx);
                } else if key == "escape" {
                    let has_sel = {
                        let del = this.table_state.read(cx).delegate();
                        !del.selected_raw_rows.is_empty() || del.cell_range.is_some()
                    };
                    if has_sel {
                        cx.stop_propagation();
                        this.clear_selected_rows(cx);
                    }
                }
            }))
            .child(tab_row)
            .children(col_filter_strip)
            .children(error_strip)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(content)
                    .children(
                        keep_stale_grid
                            .then(|| stale_content_overlay("res-stale-progress", &tokens)),
                    ),
            )
            .children(footer_bar)
            .children(conflict_overlay)
            .children(preview_overlay)
    }
}

#[cfg(test)]
mod multi_result_tests {
    use super::*;
    use zql_core::ExtraResultSet;

    #[test]
    fn format_rows_delimited_supports_tsv_and_pipe_with_null_and_newline_sanitization() {
        let rows = vec![
            vec![
                CellValue::Int(1),
                CellValue::String("hello\nworld".into()),
                CellValue::Null,
            ],
            vec![
                CellValue::Int(2),
                CellValue::String("ok".into()),
                CellValue::Bool(true),
            ],
        ];
        assert_eq!(
            format_rows_delimited(&rows, "|"),
            "1|hello world|NULL\n2|ok|true"
        );
        assert_eq!(
            format_rows_delimited(&rows, "\t"),
            "1\thello\nworld\tNULL\n2\tok\ttrue"
        );
    }

    #[test]
    fn successful_inline_commit_rebases_only_the_sent_cells() {
        let mut baseline = CellRows::from(vec![vec![
            CellValue::Int(1),
            CellValue::Null,
            CellValue::Null,
        ]]);
        let sent = HashMap::from([((0, 0), CellValue::Int(2)), ((0, 1), CellValue::Int(3))]);
        let mut pending = sent.clone();
        pending.insert((0, 0), CellValue::Int(4));
        pending.insert((0, 2), CellValue::Int(5));
        acknowledge_inline_rows(&mut baseline, &mut pending, sent);
        assert_eq!(
            &baseline[0],
            &[CellValue::Int(2), CellValue::Int(3), CellValue::Null]
        );
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[&(0, 0)], CellValue::Int(4));
        assert_eq!(pending[&(0, 2)], CellValue::Int(5));
    }

    #[test]
    fn normalizes_generic_driver_result_set_placeholder_labels() {
        assert_eq!(
            normalize_result_set_label(Some("ResultSet #2".into())),
            None
        );
        assert_eq!(normalize_result_set_label(Some("ResultSet#3".into())), None);
        assert_eq!(normalize_result_set_label(Some("resultset 4".into())), None);
        assert_eq!(normalize_result_set_label(Some("   ".into())), None);
        assert_eq!(
            normalize_result_set_label(Some("cursor_orders".into())).as_deref(),
            Some("cursor_orders")
        );
    }

    #[test]
    fn flattens_primary_and_extra_result_sets_into_independent_tabs() {
        let primary = SqlResult {
            columns: vec![ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("INT".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            }],
            rows: CellRows::from(vec![vec![CellValue::Int(1)]]),
            row_locators: Vec::new(),
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 42,
            has_more: false,
            offset: 0,
            page_size: 500,
            pageable: true,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        };
        let multi = MultiSqlResult::new(primary).with_extra_result_sets(vec![
            ExtraResultSet {
                name: Some("cursor_orders".into()),
                columns: vec![ResultColumn {
                    key: "total".into(),
                    label: "total".into(),
                    type_name: Some("DECIMAL".into()),
                    nullable: true,
                    source_table: None,
                    source_column: None,
                    editable: false,
                    remarks: None,
                }],
                rows: CellRows::from(vec![
                    vec![CellValue::Float(99.5)],
                    vec![CellValue::Float(12.0)],
                ]),
                affected_rows: 0,
                has_more: false,
            },
            ExtraResultSet {
                name: None,
                columns: Vec::new(),
                rows: CellRows::new(),
                affected_rows: 3,
                has_more: false,
            },
        ]);

        let (results, labels) = flatten_multi_sql_result(multi);
        assert_eq!(results.len(), 3);
        assert_eq!(labels.len(), 3);
        assert_eq!(labels[0], None);
        assert_eq!(labels[1].as_deref(), Some("cursor_orders"));
        assert_eq!(labels[2], None);
        assert_eq!(results[1].rows.len(), 2);
        assert_eq!(results[1].elapsed_ms, 42);
        assert!(!results[1].pageable);
        assert_eq!(results[2].affected_rows, 3);
    }

    fn test_backing(rows: Vec<Vec<CellValue>>) -> Option<Arc<SqlResult>> {
        Some(Arc::new(SqlResult {
            columns: Vec::new(),
            rows: CellRows::from(rows),
            row_locators: Vec::new(),
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 0,
            has_more: false,
            offset: 0,
            page_size: 100,
            pageable: false,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        }))
    }

    #[test]
    fn local_sort_and_quick_filter_preserve_display_order_and_null_semantics() {
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::light());
        del.backing = test_backing(vec![
            vec![CellValue::Int(2)],
            vec![CellValue::Null],
            vec![CellValue::String("2".into())],
            vec![CellValue::Int(10)],
            vec![],
            vec![CellValue::String("项目AbC".into())],
            vec![CellValue::Bool(true)],
        ]);
        del.sort_col = Some((0, SortDirection::Asc));
        del.rebuild_visible();
        // 类型感知全序：Null/缺失 < 数值(2 < 10) < Bool < String("2" < "项目AbC")
        assert_eq!(del.visible_indices, vec![1, 4, 0, 3, 6, 2, 5]);
        del.filter_text = " 目aB ".into();
        del.rebuild_visible();
        assert_eq!(del.visible_indices, vec![5]);
        del.filter_text = "NULL".into();
        del.rebuild_visible();
        assert!(del.visible_indices.is_empty());
        del.filter_text = "2".into();
        del.rebuild_visible();
        assert_eq!(del.visible_indices, vec![0, 2]);
    }

    #[test]
    fn local_filters_resolve_duplicate_and_missing_column_labels() {
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::light());
        let column = |name: &str| ResultColumn {
            key: name.into(),
            label: name.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        };
        del.columns = vec![column("code"), column("CODE")];
        del.backing = test_backing(vec![
            vec![CellValue::Int(2), CellValue::Int(1)],
            vec![CellValue::Int(1), CellValue::Int(2)],
            vec![CellValue::Int(2)],
        ]);
        let rule = |name: &str| TableFilterRule {
            column: name.into(),
            operator: FilterOperator::Eq,
            value: Some("2".into()),
            second_value: None,
            values: Vec::new(),
        };
        del.column_filters = vec![rule("Code"), rule("missing")];
        del.column_filter_logic = FilterLogic::And;
        del.rebuild_visible();
        assert_eq!(del.visible_indices, vec![1]);
        del.column_filter_logic = FilterLogic::Or;
        del.rebuild_visible();
        assert_eq!(del.visible_indices, vec![0, 1, 2]);
    }

    #[test]
    fn row_selection_supports_toggle_shift_range_select_all_and_filter_pruning() {
        let res = SqlResult {
            columns: vec![ResultColumn {
                key: "code".into(),
                label: "code".into(),
                type_name: Some("VARCHAR".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            }],
            rows: CellRows::from(vec![
                vec![CellValue::String("QS01-XLSX".into())],
                vec![CellValue::String("QS01-PDF".into())],
                vec![CellValue::String("QS02-CSV".into())],
                vec![CellValue::String("QS03-XML".into())],
            ]),
            row_locators: Vec::new(),
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 12,
            has_more: false,
            offset: 0,
            page_size: 200,
            pageable: false,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        };
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::light());
        del.load(&res, ThemeTokens::light());

        // Single toggle + Shift range extension
        del.toggle_select_visible_row(0, false);
        assert_eq!(del.ordered_selected_raw_rows(), vec![0]);
        del.toggle_select_visible_row(2, true);
        assert_eq!(del.ordered_selected_raw_rows(), vec![0, 1, 2]);

        // Unselect middle row keeps remaining in display order
        del.toggle_select_visible_row(1, false);
        assert_eq!(del.ordered_selected_raw_rows(), vec![0, 2]);

        // Filtering prunes rows that are no longer visible
        del.filter_text = "QS01".into();
        del.rebuild_visible();
        assert_eq!(del.visible_indices, vec![0, 1]);
        assert_eq!(del.ordered_selected_raw_rows(), vec![0]);

        // Toggle select all operates only on currently visible rows
        del.toggle_select_all_visible();
        assert_eq!(del.ordered_selected_raw_rows(), vec![0, 1]);
        del.toggle_select_all_visible();
        assert!(del.ordered_selected_raw_rows().is_empty());
    }

    #[test]
    fn cell_semantic_classifier_distinguishes_json_temporal_uuid_and_type_headers() {
        let tokens = ThemeTokens::light();
        assert_eq!(compact_column_type_tag("CHARACTER VARYING(255)"), "varchar");
        assert_eq!(
            compact_column_type_tag("TIMESTAMP WITH TIME ZONE"),
            "timestamptz"
        );
        assert_eq!(compact_column_type_tag("BIGINT"), "int8");

        assert_eq!(
            classify_string_cell_accent("{\"id\":1}", None, &tokens),
            tokens.data_json
        );
        assert_eq!(
            classify_string_cell_accent("2026-04-12 09:30:00+08", None, &tokens),
            tokens.data_temporal
        );
        assert_eq!(
            classify_string_cell_accent("550e8400-e29b-41d4-a716-446655440000", None, &tokens),
            tokens.data_uuid
        );
        assert_eq!(
            classify_string_cell_accent("plain business label", Some("VARCHAR"), &tokens),
            tokens.text
        );
    }

    #[test]
    fn cell_range_selection_extracts_submatrix_and_formats_insert_pipe_and_single_cell() {
        let cols = vec![
            ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("bigint unsigned".into()),
                nullable: false,
                source_table: Some("bill_record".into()),
                source_column: Some("id".into()),
                editable: false,
                remarks: Some("主键 ID".into()),
            },
            ResultColumn {
                key: "customer_name".into(),
                label: "customer_name".into(),
                type_name: Some("varchar(64)".into()),
                nullable: false,
                source_table: Some("bill_record".into()),
                source_column: Some("customer_name".into()),
                editable: true,
                remarks: Some("客户名称".into()),
            },
            ResultColumn {
                key: "pay_amount".into(),
                label: "pay_amount".into(),
                type_name: Some("decimal(10,2)".into()),
                nullable: true,
                source_table: Some("bill_record".into()),
                source_column: Some("pay_amount".into()),
                editable: true,
                remarks: Some("实付金额（元）".into()),
            },
        ];
        let res = SqlResult {
            columns: cols,
            rows: CellRows::from(vec![
                vec![
                    CellValue::Int(101),
                    CellValue::String("张三".into()),
                    CellValue::Float(88.5),
                ],
                vec![
                    CellValue::Int(102),
                    CellValue::String("李四".into()),
                    CellValue::Null,
                ],
                vec![
                    CellValue::Int(103),
                    CellValue::String("王五".into()),
                    CellValue::Float(120.0),
                ],
            ]),
            row_locators: Vec::new(),
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 8,
            has_more: false,
            offset: 0,
            page_size: 200,
            pageable: true,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        };
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::light());
        del.load(&res, ThemeTokens::light());

        // 自适应初始列宽保证长列名不被 148px 截断，且 Tooltip 包含真实类型与备注（显式覆盖三语）
        assert!(del.col_initial_widths[1] >= 150.0);
        let tip_cn = format_result_column_tooltip_for(&del.columns[2], false, Locale::ZhCn);
        assert!(tip_cn.contains("pay_amount"));
        assert!(tip_cn.contains("类型: decimal(10,2)"));
        assert!(tip_cn.contains("来源: bill_record.pay_amount"));
        assert!(tip_cn.contains("备注: 实付金额（元）"));

        let tip_tw = format_result_column_tooltip_for(&del.columns[2], false, Locale::ZhTw);
        assert!(tip_tw.contains("pay_amount"));
        assert!(tip_tw.contains("類型: decimal(10,2)"));
        assert!(tip_tw.contains("來源: bill_record.pay_amount"));
        assert!(tip_tw.contains("備註: 实付金额（元）"));

        let tip_en = format_result_column_tooltip_for(&del.columns[2], false, Locale::En);
        assert!(tip_en.contains("pay_amount"));
        assert!(tip_en.contains("Type: decimal(10,2)"));
        assert!(tip_en.contains("Source: bill_record.pay_amount"));
        assert!(tip_en.contains("Comment: 实付金额（元）"));
        // Verify label prefixes (without business remarks) contain zero CJK in English
        let mut col_no_cjk_rem = del.columns[2].clone();
        col_no_cjk_rem.remarks = Some("Paid amount (USD)".into());
        let tip_en_pure = format_result_column_tooltip_for(&col_no_cjk_rem, true, Locale::En);
        assert!(!zql_core::i18n::contains_cjk(&tip_en_pure));

        // 反向框选（从右下角第 1 行第 2 列 拖到 左上角第 0 行第 1 列 -> 2 行 × 2 列子矩阵）
        del.cell_range = Some(CellRangeSelection {
            anchor: (1, 2),
            focus: (0, 1),
        });
        let (sel_cols, sel_rows) = del.extract_copy_selection().expect("2x2 selection");
        assert_eq!(sel_cols.len(), 2);
        assert_eq!(sel_cols[0].label, "customer_name");
        assert_eq!(sel_cols[1].label, "pay_amount");
        assert_eq!(sel_rows.len(), 2);

        let target_tbl = resolve_copy_insert_table(del.edit_table.as_deref(), &sel_cols);
        assert_eq!(target_tbl, "bill_record");

        let insert_out = format_selection_for_copy(
            ResultCopyFormat::InsertSql,
            Some(DbType::MySql),
            &target_tbl,
            &sel_cols,
            &sel_rows,
        );
        assert_eq!(
            insert_out,
            "INSERT INTO `bill_record` (`customer_name`, `pay_amount`) VALUES ('张三', 88.5);\n\
             INSERT INTO `bill_record` (`customer_name`, `pay_amount`) VALUES ('李四', NULL);"
        );

        let pg_insert = format_selection_for_copy(
            ResultCopyFormat::InsertSql,
            Some(DbType::PostgreSql),
            "public.bill_record",
            &sel_cols,
            &sel_rows[..1],
        );
        assert_eq!(
            pg_insert,
            "INSERT INTO \"public\".\"bill_record\" (\"customer_name\", \"pay_amount\") VALUES ('张三', 88.5);"
        );
        let mssql_insert = format_selection_for_copy(
            ResultCopyFormat::InsertSql,
            Some(DbType::SqlServer),
            "dbo.bill_record",
            &sel_cols,
            &sel_rows[..1],
        );
        assert_eq!(
            mssql_insert,
            "INSERT INTO [dbo].[bill_record] ([customer_name], [pay_amount]) VALUES (N'张三', 88.5);"
        );

        let pipe_out = format_selection_for_copy(
            ResultCopyFormat::Pipe,
            Some(DbType::MySql),
            &target_tbl,
            &sel_cols,
            &sel_rows,
        );
        assert_eq!(pipe_out, "张三|88.5\n李四|NULL");

        // 即使只选中 1×1 单个单元格，也严格按当前选定格式（如 INSERT 或 Markdown 管道表格）输出
        del.cell_range = Some(CellRangeSelection::single(2, 1));
        let (single_cols, single_rows) = del.extract_copy_selection().expect("1x1 selection");
        let single_insert = format_selection_for_copy(
            ResultCopyFormat::InsertSql,
            Some(DbType::MySql),
            &target_tbl,
            &single_cols,
            &single_rows,
        );
        assert_eq!(
            single_insert,
            "INSERT INTO `bill_record` (`customer_name`) VALUES ('王五');"
        );
        let single_md = format_selection_for_copy(
            ResultCopyFormat::Markdown,
            Some(DbType::MySql),
            &target_tbl,
            &single_cols,
            &single_rows,
        );
        assert_eq!(single_md, "| customer_name |\n| --- |\n| 王五 |");
    }

    #[test]
    fn result_delegate_precomputes_semantic_hints_and_borrows_cells_zero_copy() {
        let long_json = format!("{{\"payload\":\"{}\"}}", "x".repeat(4096));
        let res = SqlResult {
            columns: vec![
                ResultColumn {
                    key: "id".into(),
                    label: "id".into(),
                    type_name: Some("BIGINT".into()),
                    nullable: false,
                    source_table: None,
                    source_column: None,
                    editable: false,
                    remarks: None,
                },
                ResultColumn {
                    key: "doc".into(),
                    label: "doc".into(),
                    type_name: Some("jsonb".into()),
                    nullable: true,
                    source_table: None,
                    source_column: None,
                    editable: true,
                    remarks: None,
                },
                ResultColumn {
                    key: "created_at".into(),
                    label: "created_at".into(),
                    type_name: Some("timestamptz".into()),
                    nullable: true,
                    source_table: None,
                    source_column: None,
                    editable: false,
                    remarks: None,
                },
            ],
            rows: CellRows::from(vec![vec![
                CellValue::Int(42),
                CellValue::from_string(long_json.clone()),
                CellValue::String("2026-12-25 10:00:00".into()),
            ]]),
            row_locators: Vec::new(),
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 1,
            has_more: false,
            offset: 0,
            page_size: 200,
            pageable: false,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: Vec::new(),
            compilation_errors: Vec::new(),
            binary_cells: None,
        };
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::light());
        del.load(&res, ThemeTokens::light());
        assert_eq!(
            del.col_semantic_hints,
            vec![
                zql_ui_shell::ColumnSemanticHint::Plain,
                zql_ui_shell::ColumnSemanticHint::Json,
                zql_ui_shell::ColumnSemanticHint::Temporal,
            ]
        );
        // 零拷贝引用必须返回完整未截断值，供双击查看器与复制导出使用
        let cell_ref = del.effective_cell_ref(0, 1).expect("borrowed cell");
        assert_eq!(cell_ref.as_display_string().len(), long_json.len());
        // 单行网格展示值受安全上限截断
        let grid_display = zql_ui_shell::format_cell_value_for_grid(cell_ref);
        assert!(grid_display.chars().count() <= zql_ui_shell::MAX_GRID_CELL_DISPLAY_CHARS + 1);
        assert!(grid_display.ends_with('…'));
        // 暂存编辑优先生效
        del.pending_edits
            .insert((0, 1), CellValue::String("{\"ok\":1}".into()));
        assert_eq!(
            del.effective_cell_ref(0, 1),
            Some(&CellValue::String("{\"ok\":1}".into()))
        );
    }

    #[test]
    fn type_aware_local_sort_orders_numbers_numerically_and_estimates_result_bytes() {
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::light());
        let rows = vec![
            vec![CellValue::Int(100)],
            vec![CellValue::Float(2.5)],
            vec![CellValue::Int(2)],
            vec![CellValue::Int(-10)],
            vec![CellValue::Float(100.0)],
            vec![CellValue::Null],
            vec![CellValue::Int(10)],
        ];
        let backing = test_backing(rows).expect("test_backing produces Some");
        assert!(estimate_sql_result_bytes(&backing) >= backing.rows.heap_bytes());
        assert!(backing.rows.heap_bytes() > 0);
        del.backing = Some(backing);
        del.sort_col = Some((0, SortDirection::Asc));
        del.rebuild_visible();
        assert_eq!(del.visible_indices, vec![5, 3, 2, 1, 6, 0, 4]);

        // 严格全序（反对称 + 传递性）验证：覆盖 -NaN / -∞ / i64::MIN / -2.0 / -0.0 / +0.0 / i64::MAX / +∞ / +NaN
        let edge_vals = vec![
            CellValue::Null,
            CellValue::Float(-f64::NAN),
            CellValue::Float(f64::NEG_INFINITY),
            CellValue::Int(i64::MIN),
            CellValue::Float(-2.5),
            CellValue::Int(-2),
            CellValue::Float(-2.0),
            CellValue::Float(-0.0),
            CellValue::Int(0),
            CellValue::Float(0.0),
            CellValue::Int(2),
            CellValue::Float(2.5),
            CellValue::Int(i64::MAX),
            CellValue::Float(f64::INFINITY),
            CellValue::Float(f64::NAN),
            CellValue::Bool(false),
            CellValue::Bool(true),
            CellValue::String("a".into()),
            CellValue::String("b".into()),
        ];
        for a in &edge_vals {
            assert_eq!(cmp_cell_values(Some(a), Some(a)), std::cmp::Ordering::Equal);
            for b in &edge_vals {
                let ab = cmp_cell_values(Some(a), Some(b));
                let ba = cmp_cell_values(Some(b), Some(a));
                assert_eq!(ab, ba.reverse(), "antisymmetry violated for {a:?} vs {b:?}");
                for c in &edge_vals {
                    let bc = cmp_cell_values(Some(b), Some(c));
                    let ac = cmp_cell_values(Some(a), Some(c));
                    if ab != std::cmp::Ordering::Greater && bc != std::cmp::Ordering::Greater {
                        assert_ne!(
                            ac,
                            std::cmp::Ordering::Greater,
                            "transitivity violated: {a:?} <= {b:?} <= {c:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn p10_p2_8_stage_edit_dedups_revert_blocks_not_null_committing_and_oracle_empty_string() {
        let cols = vec![
            ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("INT".into()),
                nullable: false,
                source_table: Some("users".into()),
                source_column: Some("id".into()),
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "name".into(),
                label: "name".into(),
                type_name: Some("VARCHAR2".into()),
                nullable: false,
                source_table: Some("users".into()),
                source_column: Some("name".into()),
                editable: true,
                remarks: None,
            },
            ResultColumn {
                key: "note".into(),
                label: "note".into(),
                type_name: Some("VARCHAR2".into()),
                nullable: true,
                source_table: Some("users".into()),
                source_column: Some("note".into()),
                editable: true,
                remarks: None,
            },
        ];
        let mut del = SqlResultTableDelegate::empty(ThemeTokens::dark());
        del.db_type = Some(DbType::Oracle);
        del.load_shared(
            Arc::new(SqlResult {
                columns: cols,
                rows: CellRows::from(vec![vec![
                    CellValue::Int(1),
                    CellValue::String("alice".into()),
                    CellValue::String("hello".into()),
                ]]),
                row_locators: vec![Some("loc-1".into())],
                edit_pk_columns: Vec::new(),
                affected_rows: 0,
                elapsed_ms: 1,
                has_more: false,
                offset: 0,
                page_size: 100,
                pageable: false,
                editable: true,
                edit_schema: None,
                edit_table: Some("users".into()),
                warnings: Vec::new(),
                compilation_errors: Vec::new(),
                binary_cells: None,
            }),
            ThemeTokens::dark(),
            false,
        );

        // 1. NOT NULL column blocks setting NULL
        assert_eq!(
            del.stage_edit(0, 1, CellValue::Null),
            StageEditOutcome::BlockedNotNull
        );
        assert!(del.pending_edits.is_empty());

        // 2. Oracle empty string "" on NOT NULL column is blocked, and on nullable column returns Oracle hint
        assert_eq!(
            del.stage_edit(0, 1, CellValue::from_string("")),
            StageEditOutcome::BlockedOracleEmptyOnNotNull
        );
        assert_eq!(
            del.stage_edit(0, 2, CellValue::from_string("")),
            StageEditOutcome::StagedOracleEmptyHint
        );
        assert_eq!(del.pending_edits.len(), 1);

        // 3. Reverting back to original value removes the pending edit (deduplication!)
        assert_eq!(
            del.stage_edit(0, 2, CellValue::String("hello".into())),
            StageEditOutcome::RevertedToOriginal
        );
        assert!(del.pending_edits.is_empty());

        // 4. P2-8: committing flag blocks all cell edits
        del.committing = true;
        assert_eq!(
            del.stage_edit(0, 2, CellValue::String("blocked".into())),
            StageEditOutcome::BlockedNotEditable
        );
        assert!(del.pending_edits.is_empty());

        // 5. Dameng shares Oracle empty-string-as-NULL semantics via DbType::is_oracle_family()
        del.committing = false;
        del.db_type = Some(DbType::Dameng);
        assert_eq!(
            del.stage_edit(0, 1, CellValue::from_string("")),
            StageEditOutcome::BlockedOracleEmptyOnNotNull
        );
        assert_eq!(
            del.stage_edit(0, 2, CellValue::from_string("")),
            StageEditOutcome::StagedOracleEmptyHint
        );

        // 6. parse_edited_cell_value never emits non-finite CellValue::Float for NaN/inf/-inf
        for non_finite in ["NaN", "inf", "-inf", "infinity", "-Infinity"] {
            assert_eq!(
                parse_edited_cell_value(non_finite, Some(&CellValue::Float(1.0))),
                CellValue::from_string(non_finite),
                "{non_finite} must not parse as non-finite Float"
            );
        }
        assert_eq!(
            parse_edited_cell_value("3.25", Some(&CellValue::Float(1.0))),
            CellValue::Float(3.25)
        );
    }

    #[gpui_kit::test]
    fn p2_4_p2_8_p10_result_grid_caches_stats_guards_committing_previews_sql_and_reloads_safely(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, px, size, test::TestWindowExt as _};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use zql_core::{ConnectionRequest, DriverMode, Environment};
        use zql_dialects::DialectRegistry;
        use zql_store::Store;

        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt_guard = rt.enter();

        let dir = std::env::temp_dir().join(format!(
            "zql-ui-sql-grid-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_url = format!("jdbc:sqlite:{}", dir.join("grid.sqlite").display());
        let store = Arc::new(Store::open_in_memory("result-grid-regression-test").unwrap());
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "grid-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: db_url,
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let engine = Arc::new(EngineHub::new(store, Arc::new(DialectRegistry::default())));

        let res = rt.block_on(async {
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "CREATE TABLE items (id INTEGER PRIMARY KEY, price REAL);".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "INSERT INTO items VALUES (1, 10.5), (2, 20.0);".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        schema_name: Some("main".into()),
                        sql: "SELECT id, price FROM items ORDER BY id".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap()
        });

        let retry_calls = Arc::new(AtomicUsize::new(0));
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let retry_cb_cnt = retry_calls.clone();
        let reload_cb_cnt = reload_calls.clone();

        let mut grid_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1080.), px(640.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![conn.clone()];
                s
            });
            let grid = cx.new(|cx| {
                let mut g = ResultGridView::new(engine.clone(), state.clone(), window, cx);
                g.on_retry = Some(Arc::new(move |_, _| {
                    retry_cb_cnt.fetch_add(1, Ordering::SeqCst);
                }));
                g.on_reload_result = Some(Arc::new(move |_, _| {
                    reload_cb_cnt.fetch_add(1, Ordering::SeqCst);
                }));
                g
            });
            grid_slot = Some(grid.clone());
            state_slot = Some(state);
            Root::new(grid, window, cx)
        });
        let grid = grid_slot.unwrap();
        let state = state_slot.unwrap();

        cx.update(|cx| {
            grid.update(cx, |g, cx| {
                g.set_single_result(conn.id, Some("main".into()), res.clone(), cx);
                // P2-4: cached_col_numeric_stats computes and caches sum/count keyed by data_version
                let active = g.active_result_arc().unwrap();
                let (cnt, sum) = g.cached_col_numeric_stats(1, &active);
                assert_eq!(cnt, 2);
                assert!((sum - 30.5).abs() < 1e-6);
                assert!(g.col_stats_cache.is_some());
                let cached_ver = g.col_stats_cache.unwrap().0;
                assert_eq!(cached_ver, g.data_version);

                // P2-8: committing guard blocks stage_cell_value
                g.set_committing(true, cx);
                g.stage_cell_value(0, 1, CellValue::Float(99.0), cx);
                assert!(g.table_state.read(cx).delegate().pending_edits.is_empty());
                g.set_committing(false, cx);

                // Stage a valid edit and trigger P-10 pre-commit SQL preview modal
                g.stage_cell_value(0, 1, CellValue::Float(42.5), cx);
                assert!(g.has_pending_edits(cx));
                g.request_commit_preview(cx);
                assert!(g.has_open_modal());
            });
            assert!(state.read(cx).has_blocking_overlay());
        });

        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < std::time::Duration::from_secs(5) {
            cx.run_until_parked();
            let loaded = cx.update(|cx| {
                grid.read(cx)
                    .preview_modal
                    .as_ref()
                    .is_some_and(|p| !p.loading)
            });
            if loaded {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        cx.update_window(window.into(), |_, window, cx| {
            let preview = grid.read(cx).preview_modal.as_ref().unwrap();
            assert!(
                preview.error.is_none(),
                "preview error: {:?}",
                preview.error
            );
            assert_eq!(preview.update_count, 1);
            assert!(
                preview
                    .statements
                    .iter()
                    .any(|s| s.to_ascii_uppercase().contains("UPDATE")),
                "preview must contain generated UPDATE SQL, got {:?}",
                preview.statements
            );
            window.activate_window();
            window.render_frame(cx);
            // Flush open inline row edit automatically when clicking Commit Preview without pressing Enter
            grid.update(cx, |g, cx| {
                g.close_modals(cx);
                g.table_state.update(cx, |st, cx| {
                    st.delegate_mut().pending_edits.clear();
                    st.refresh(cx);
                });
                g.begin_row_edit(1, 1, window, cx);
                assert_eq!(g.editing_row, Some(1));
                if let Some(inp) = g.row_edit_inputs.get(&1).cloned() {
                    inp.update(cx, |i, cx| i.set_value("55.5", window, cx));
                }
                g.request_commit_preview(cx);
                assert!(
                    g.editing_row.is_none(),
                    "request_commit_preview must flush active inline edit"
                );
                assert!(
                    g.has_open_modal(),
                    "flushed inline edit must open preview modal"
                );
                assert_eq!(
                    g.table_state.read(cx).delegate().pending_edits.get(&(1, 1)),
                    Some(&CellValue::Float(55.5))
                );
                g.close_modals(cx);

                // If active inline edit is rejected (e.g., Dameng empty string on NOT NULL col),
                // request_commit_preview must abort without opening preview_modal or clearing editing_row!
                g.table_state.update(cx, |st, cx| {
                    let del = st.delegate_mut();
                    del.pending_edits.clear();
                    del.db_type = Some(DbType::Dameng);
                    if let Some(col) = del.columns.get_mut(1) {
                        col.nullable = false;
                    }
                    st.refresh(cx);
                });
                g.begin_row_edit(1, 1, window, cx);
                if let Some(inp) = g.row_edit_inputs.get(&1).cloned() {
                    inp.update(cx, |i, cx| i.set_value("", window, cx));
                }
                g.request_commit_preview(cx);
                assert!(
                    !g.has_open_modal(),
                    "rejected inline edit must abort commit preview"
                );
                assert_eq!(
                    g.editing_row,
                    Some(1),
                    "rejected inline edit must preserve editor state"
                );
                g.cancel_inline_row_edit(cx);
            });
            assert!(!state.read(cx).has_blocking_overlay());
            assert_eq!(retry_calls.load(Ordering::SeqCst), 0);
            assert_eq!(reload_calls.load(Ordering::SeqCst), 0);
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui_kit::test]
    fn result_grid_lazy_locator_preserves_sqlite_blob_pk_storage_class(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, px, size};
        use zql_core::{ConnectionRequest, DriverMode, Environment};
        use zql_dialects::DialectRegistry;
        use zql_store::Store;

        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt_guard = rt.enter();

        let dir = std::env::temp_dir().join(format!(
            "zql-ui-sql-blob-lazy-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_url = format!("jdbc:sqlite:{}", dir.join("blob_lazy.sqlite").display());
        let store = Arc::new(Store::open_in_memory("result-grid-blob-lazy-test").unwrap());
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "grid-blob-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: db_url,
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let engine = Arc::new(EngineHub::new(store, Arc::new(DialectRegistry::default())));

        let (script_resp, text_only_res) = rt.block_on(async {
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "CREATE TABLE pk_blob (k BLOB PRIMARY KEY, note TEXT)".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "INSERT INTO pk_blob VALUES ('0x1234', 'same'), (X'1234', 'same')"
                            .into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "CREATE TABLE text_pk_blob (k BLOB PRIMARY KEY, note TEXT)".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "INSERT INTO text_pk_blob VALUES ('0x1234', 'only-text')".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();

            let script = engine
                .sql
                .execute_script_lazy(&zql_engine::SqlScriptRequest {
                    connection_id: conn.id,
                    schema_name: Some("main".into()),
                    script: "SELECT k, note FROM pk_blob ORDER BY k;".into(),
                    ..Default::default()
                })
                .await
                .unwrap();
            let text_only = engine
                .sql
                .execute_multi_lazy(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        schema_name: Some("main".into()),
                        sql: "SELECT k, note FROM text_pk_blob ORDER BY k".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            (script, text_only.primary)
        });

        let first_res = script_resp.results[0].result.as_ref().unwrap();
        assert!(first_res.editable);
        assert!(
            first_res.row_locators.is_empty(),
            "lazy script execution must defer row_locators"
        );
        assert!(first_res.binary_cells.is_some());

        let mut grid_slot = None;
        let window = cx.open_window(size(px(1080.), px(640.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![conn.clone()];
                s
            });
            let grid = cx.new(|cx| ResultGridView::new(engine.clone(), state, window, cx));
            grid_slot = Some(grid.clone());
            Root::new(grid, window, cx)
        });
        let grid = grid_slot.unwrap();

        // 1. Edit row 1 (BLOB X'1234') in lazy script result and commit
        let blob_batch = cx.update(|cx| {
            grid.update(cx, |g, cx| {
                g.set_script_results(conn.id, Some("main".into()), script_resp.results, cx);
                g.stage_cell_value(1, 1, CellValue::from("blob-updated"), cx);
                g.build_pending_change_batch(None, cx).unwrap().batch
            })
        });
        let committed =
            rt.block_on(async { engine.data_edit.commit_changes(&blob_batch).await.unwrap() });
        assert_eq!(committed.updated, 1);

        let rows_after = rt.block_on(async {
            engine
                .sql
                .execute(
                    &zql_engine::SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "SELECT typeof(k), note FROM pk_blob ORDER BY k".into(),
                        ..Default::default()
                    },
                    true,
                )
                .await
                .unwrap()
                .rows
                .into_vec_rows()
        });
        assert_eq!(
            rows_after,
            vec![
                vec![CellValue::from("text"), CellValue::from("same")],
                vec![CellValue::from("blob"), CellValue::from("blob-updated")],
            ]
        );

        // 2. Edit single TEXT-in-BLOB-PK row in lazy execute_sql result (zero binary cells in page)
        let text_batch = cx.update(|cx| {
            grid.update(cx, |g, cx| {
                g.set_single_result(conn.id, Some("main".into()), text_only_res, cx);
                g.stage_cell_value(0, 1, CellValue::from("text-updated"), cx);
                g.build_pending_change_batch(None, cx).unwrap().batch
            })
        });
        let committed_text =
            rt.block_on(async { engine.data_edit.commit_changes(&text_batch).await.unwrap() });
        assert_eq!(committed_text.updated, 1);

        cx.update_window(window.into(), |_, window, _| {
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
