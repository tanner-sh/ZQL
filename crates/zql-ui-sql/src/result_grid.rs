use crate::{
    explain::ExplainInsightsView,
    style::{guide_strip, tool_button},
    workspace::ResultsPaneMode,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Render, SharedString, Stateful, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, GutterStyle, Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    },
    div, px,
};
use zql_core::{
    CellValue, ErrorCode, FilterLogic, FilterOperator, MultiSqlResult, ResultColumn, SortDirection,
    SqlResult, StatusKind, TableFilterRule, TableQuery, TableSortRule, WorkspaceStatus,
    sql_export::format_sql_inserts,
};
use zql_engine::{
    DataChangeBatch, EngineHub, ExplainResponse, RowUpdateChange, SqlStatementResult,
};
use zql_ui_shell::{
    AppState, BREADCRUMB_HEIGHT, CONTROL_SM, ConfirmationPrompt, ErrorBanner, FONT_GRID, FONT_LG,
    FONT_MD, FONT_SM, FONT_XS, ICON_LG, ICON_MD, ICON_SM, ICON_XS, MODAL_FORM_WIDTH,
    MODAL_WIDE_WIDTH, PaneResizer, PanelEmpty, PanelLoading, ROW_GRID, SPACE_2XL, SPACE_2XS,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, STATUS_BAR_HEIGHT, TOOLBAR_HEIGHT,
    ThemeTokens, hairline_v, null_pill, shortcuts::CloseModal, status_dot, tinted_badge,
    type_chip, workspace_footer_bar,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

pub type RetryCallback = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
pub type PageCallback = Arc<dyn Fn(usize, TableQuery, &mut Window, &mut App) + Send + Sync>;
pub type ExportCallback = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
pub type EditCellCallback = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;
pub type ViewCellCallback = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;
pub type PushdownChangeCallback = Rc<dyn Fn(&mut Window, &mut App)>;
pub type PaneModeCallback = Rc<dyn Fn(ResultsPaneMode, &mut Window, &mut App)>;
pub type ToggleRowCallback = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;
pub type ToggleAllRowsCallback = Rc<dyn Fn(&mut Window, &mut App)>;

pub const RESULT_FILTER_OPERATORS: &[(FilterOperator, &str, bool)] = &[
    (FilterOperator::Contains, "包含", true),
    (FilterOperator::NotContains, "不包含", true),
    (FilterOperator::Eq, "等于 (=)", true),
    (FilterOperator::Ne, "不等于 (!=)", true),
    (FilterOperator::Gt, "大于 (>)", true),
    (FilterOperator::Gte, "大于等于 (>=)", true),
    (FilterOperator::Lt, "小于 (<)", true),
    (FilterOperator::Lte, "小于等于 (<=)", true),
    (FilterOperator::StartsWith, "前缀匹配", true),
    (FilterOperator::EndsWith, "后缀匹配", true),
    (FilterOperator::IsNull, "为 NULL", false),
    (FilterOperator::IsNotNull, "非 NULL", false),
];

pub fn filter_operator_label(op: FilterOperator) -> &'static str {
    RESULT_FILTER_OPERATORS
        .iter()
        .find(|(o, _, _)| *o == op)
        .map(|(_, l, _)| *l)
        .unwrap_or("包含")
}

pub fn filter_operator_takes_value(op: FilterOperator) -> bool {
    !matches!(op, FilterOperator::IsNull | FilterOperator::IsNotNull)
}

/// Abbreviate verbose SQL type names (`CHARACTER VARYING(255)` -> `varchar`,
/// `TIMESTAMP WITH TIME ZONE` -> `timestamptz`) so result headers stay compact at `ROW_GRID = 28px`.
fn compact_column_type_tag(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let up = trimmed.to_ascii_uppercase();
    if up.starts_with("CHARACTER VARYING") || up.starts_with("NVARCHAR") || up.starts_with("VARCHAR")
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

/// Determine the semantic foreground color for a string cell value using column metadata and value shape.
pub(crate) fn classify_string_cell_accent(
    s: &str,
    col_type: Option<&str>,
    tokens: &ThemeTokens,
) -> u32 {
    if let Some(raw_t) = col_type {
        let up = raw_t.to_ascii_uppercase();
        if up.contains("JSON") || up.contains("XML") || up.ends_with("[]") {
            return tokens.data_json;
        }
        if up.contains("UUID") || up.contains("BYTEA") || up.contains("BLOB") || up == "RAW" {
            return tokens.data_uuid;
        }
        if up.contains("TIME") || up.contains("DATE") || up.contains("INTERVAL") {
            return tokens.data_temporal;
        }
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

fn render_bool_pill(val: bool, edited: bool, mono_font: SharedString, tokens: &ThemeTokens) -> gpui_kit::Div {
    let (fg, bg, border) = if edited {
        tokens.badge_tint(tokens.warning)
    } else if val {
        tokens.badge_tint(tokens.success)
    } else {
        (
            ThemeTokens::color(tokens.text_secondary),
            ThemeTokens::color(tokens.surface_inset),
            ThemeTokens::color(tokens.border_subtle),
        )
    };
    div()
        .px(px(SPACE_XS + 1.0))
        .py(px(0.5))
        .rounded(ThemeTokens::radius_xs())
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex_shrink_0()
        .font_family(mono_font)
        .text_size(px(FONT_XS))
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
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
                FilterOperator::Gt => cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val)) == std::cmp::Ordering::Greater,
                FilterOperator::Gte => matches!(
                    cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val)),
                    std::cmp::Ordering::Greater | std::cmp::Ordering::Equal
                ),
                FilterOperator::Lt => cmp_num().unwrap_or_else(|| cell_str.as_str().cmp(raw_val)) == std::cmp::Ordering::Less,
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
pub fn flatten_multi_sql_result(multi: MultiSqlResult) -> (Vec<SqlResult>, Vec<Option<String>>) {
    let elapsed_ms = multi.primary.elapsed_ms;
    let mut results = Vec::with_capacity(1 + multi.extra_result_sets.len());
    let mut labels = Vec::with_capacity(1 + multi.extra_result_sets.len());
    results.push(multi.primary);
    labels.push(None);
    for extra in multi.extra_result_sets {
        let row_count = extra.rows.len();
        labels.push(normalize_result_set_label(extra.name));
        results.push(SqlResult {
            columns: extra.columns,
            rows: extra.rows,
            row_locators: Vec::new(),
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
        });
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
            .unwrap_or_else(|_| CellValue::String(raw.to_string())),
        Some(CellValue::Float(_)) => raw
            .trim()
            .parse::<f64>()
            .map(CellValue::Float)
            .unwrap_or_else(|_| CellValue::String(raw.to_string())),
        Some(CellValue::Bool(_)) => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => CellValue::Bool(true),
            "false" | "0" | "no" | "off" => CellValue::Bool(false),
            _ => CellValue::String(raw.to_string()),
        },
        _ => CellValue::String(raw.to_string()),
    }
}

/// Virtualized GPUI `TableDelegate` for SQL result batches with row numbers, typed `NULL` badges,
/// pushdown/local filter & sort support, pending inline edits, and cell-aware right-click menus.
pub struct SqlResultTableDelegate {
    pub columns: Vec<ResultColumn>,
    pub all_rows: Vec<Vec<CellValue>>,
    pub visible_indices: Vec<usize>,
    pub row_locators: Vec<Option<String>>,
    pub edit_table: Option<String>,
    pub pageable: bool,
    pub editable: bool,
    pub pending_edits: HashMap<(usize, usize), CellValue>,
    /// Currently active inline row editor (`raw_row`) and per-column `InputState` handles.
    pub editing_row: Option<usize>,
    pub row_edit_inputs: HashMap<usize, Entity<InputState>>,
    pub filter_text: String,
    pub column_filters: Vec<TableFilterRule>,
    pub column_filter_logic: FilterLogic,
    pub sort_col: Option<(usize, SortDirection)>,
    /// Last interacted cell in table coordinates `(visible_row_ix, table_col_ix)` where `table_col_ix >= 1` is a data column.
    pub active_cell: Option<(usize, usize)>,
    /// Multi-row selection keyed by raw row index (`0..all_rows.len()`), plus anchor raw row index for Shift-click range selection.
    pub selected_raw_rows: HashSet<usize>,
    pub selection_anchor: Option<usize>,
    pub on_request_edit_cell: Option<EditCellCallback>,
    pub on_request_view_cell: Option<ViewCellCallback>,
    pub on_pushdown_change: Option<PushdownChangeCallback>,
    pub on_toggle_row: Option<ToggleRowCallback>,
    pub on_toggle_all_rows: Option<ToggleAllRowsCallback>,
    pub tokens: ThemeTokens,
}

type InlineEdits = HashMap<(usize, usize), CellValue>;

fn acknowledge_inline(
    baseline: &mut [Vec<CellValue>],
    visible: &mut [Vec<CellValue>],
    pending: &mut InlineEdits,
    submitted: InlineEdits,
) {
    for ((row, col), value) in submitted {
        if pending.get(&(row, col)) == Some(&value) {
            pending.remove(&(row, col));
        }
        for rows in [&mut *baseline, &mut *visible] {
            if let Some(cell) = rows.get_mut(row).and_then(|r| r.get_mut(col)) {
                *cell = value.clone();
            }
        }
    }
}

impl SqlResultTableDelegate {
    pub fn empty(tokens: ThemeTokens) -> Self {
        Self {
            columns: Vec::new(),
            all_rows: Vec::new(),
            visible_indices: Vec::new(),
            row_locators: Vec::new(),
            edit_table: None,
            pageable: false,
            editable: false,
            pending_edits: HashMap::new(),
            editing_row: None,
            row_edit_inputs: HashMap::new(),
            filter_text: String::new(),
            column_filters: Vec::new(),
            column_filter_logic: FilterLogic::And,
            sort_col: None,
            active_cell: None,
            selected_raw_rows: HashSet::new(),
            selection_anchor: None,
            on_request_edit_cell: None,
            on_request_view_cell: None,
            on_pushdown_change: None,
            on_toggle_row: None,
            on_toggle_all_rows: None,
            tokens,
        }
    }

    pub fn load(&mut self, result: &SqlResult, tokens: ThemeTokens) {
        self.load_with_options(result, tokens, false);
    }

    pub fn load_with_options(
        &mut self,
        result: &SqlResult,
        tokens: ThemeTokens,
        preserve_query: bool,
    ) {
        self.columns = result.columns.clone();
        self.all_rows = result.rows.clone();
        self.row_locators = result.row_locators.clone();
        self.edit_table = result.edit_table.clone();
        self.pageable = result.pageable;
        self.editable = result.editable && result.edit_table.is_some();
        self.pending_edits.clear();
        self.editing_row = None;
        self.row_edit_inputs.clear();
        self.selected_raw_rows.clear();
        self.selection_anchor = None;
        self.tokens = tokens;
        if !preserve_query {
            self.filter_text.clear();
            self.column_filters.clear();
            self.sort_col = None;
            self.active_cell = None;
        }
        if preserve_query && self.can_pushdown() {
            // Rows are already filtered/sorted on the server by `query_page`.
            self.visible_indices = (0..self.all_rows.len()).collect();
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
        self.editable
            && self
                .row_locators
                .get(raw_row)
                .and_then(|l| l.as_ref())
                .is_some()
            && self.columns.get(data_col).is_some_and(|c| c.editable)
    }

    pub fn can_edit_row(&self, raw_row: usize) -> bool {
        self.editable
            && self
                .row_locators
                .get(raw_row)
                .and_then(|l| l.as_ref())
                .is_some()
            && self.columns.iter().any(|c| c.editable)
    }

    pub fn rebuild_visible(&mut self) {
        let kw = self.filter_text.trim().to_ascii_lowercase();
        let col_idx_by_label: HashMap<String, usize> = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| (c.label.to_ascii_lowercase(), i))
            .collect();

        let mut indices: Vec<usize> = (0..self.all_rows.len())
            .filter(|&rix| {
                let row = &self.all_rows[rix];
                if !kw.is_empty()
                    && !row
                        .iter()
                        .any(|c| c.as_display_string().to_ascii_lowercase().contains(&kw))
                {
                    return false;
                }
                if !self.column_filters.is_empty() {
                    let mut eval_rule = |rule: &TableFilterRule| {
                        let Some(&ci) = col_idx_by_label.get(&rule.column.to_ascii_lowercase())
                        else {
                            return true;
                        };
                        let cell = row.get(ci).unwrap_or(&CellValue::Null);
                        cell_matches_filter_rule(cell, rule)
                    };
                    let ok = match self.column_filter_logic {
                        FilterLogic::And => self.column_filters.iter().all(&mut eval_rule),
                        FilterLogic::Or => self.column_filters.iter().any(&mut eval_rule),
                    };
                    if !ok {
                        return false;
                    }
                }
                true
            })
            .collect();

        if let Some((col_ix, dir)) = self.sort_col {
            indices.sort_by(|&a, &b| {
                let va = self.all_rows[a]
                    .get(col_ix)
                    .map(CellValue::as_display_string)
                    .unwrap_or_default();
                let vb = self.all_rows[b]
                    .get(col_ix)
                    .map(CellValue::as_display_string)
                    .unwrap_or_default();
                let ord = va.cmp(&vb);
                match dir {
                    SortDirection::Asc => ord,
                    SortDirection::Desc => ord.reverse(),
                }
            });
        }
        self.visible_indices = indices;
        self.prune_hidden_selected_rows();
    }

    pub fn prune_hidden_selected_rows(&mut self) {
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
        self.selected_raw_rows.clear();
        self.selected_raw_rows.insert(raw);
        self.selection_anchor = Some(raw);
    }

    pub fn select_all_visible(&mut self) {
        self.selected_raw_rows = self.visible_indices.iter().copied().collect();
        self.selection_anchor = self.visible_indices.first().copied();
    }

    pub fn clear_row_selection(&mut self) {
        self.selected_raw_rows.clear();
        self.selection_anchor = None;
    }

    pub fn toggle_select_all_visible(&mut self) {
        let total = self.visible_indices.len();
        if total > 0 && self.selected_raw_rows.len() == total {
            self.clear_row_selection();
        } else {
            self.select_all_visible();
        }
    }

    pub fn effective_cell(&self, raw_row: usize, col_ix: usize) -> CellValue {
        if let Some(edited) = self.pending_edits.get(&(raw_row, col_ix)) {
            return edited.clone();
        }
        self.all_rows
            .get(raw_row)
            .and_then(|r| r.get(col_ix))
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
                .width(px(68.0))
                .min_width(px(60.0))
                .max_width(px(96.0))
                .p_0()
                .fixed_left()
                .resizable(false)
                .movable(false)
                .selectable(false);
        }
        let col = &self.columns[col_ix - 1];
        let mut c = Column::new(col.key.clone(), col.label.clone())
            .width(px(148.0))
            .min_width(px(72.0))
            .max_width(px(600.0))
            .p_0()
            .sortable()
            .resizable(true);
        if let Some((sc, dir)) = self.sort_col
            && sc == col_ix - 1
        {
            c = match dir {
                SortDirection::Asc => c.ascending(),
                SortDirection::Desc => c.descending(),
            };
        }
        c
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
        let mut tr = div().id(("sql-res-row", row_ix));
        let is_editing_row = self
            .visible_indices
            .get(row_ix)
            .is_some_and(|&rr| self.editing_row == Some(rr));
        if is_editing_row {
            let alpha = if self.tokens.mode.is_dark() { 0.20 } else { 0.12 };
            tr = tr.bg(ThemeTokens::color_alpha(self.tokens.primary, alpha));
        } else if self.is_visible_row_selected(row_ix) {
            let alpha = if self.tokens.mode.is_dark() { 0.16 } else { 0.09 };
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
            return div()
                .id("res-select-all-th")
                .w_full()
                .h_full()
                .px(px(SPACE_MD))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_XS))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    if let Some(ref cb) = on_toggle_all {
                        cb(window, cx);
                    }
                })
                .child(
                    div()
                        .w(px(ICON_SM))
                        .h(px(ICON_SM))
                        .flex_shrink_0()
                        .rounded(ThemeTokens::radius_xs())
                        .border_1()
                        .border_color(ThemeTokens::color(if active_box {
                            tokens.primary
                        } else {
                            tokens.border_strong
                        }))
                        .bg(if active_box {
                            ThemeTokens::color(tokens.primary)
                        } else {
                            ThemeTokens::color(tokens.surface)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(active_box.then(|| {
                            Icon::new(if all_sel {
                                IconName::Check
                            } else {
                                IconName::Minus
                            })
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.primary_foreground()))
                        })),
                )
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text_disabled))
                        .child("#"),
                )
                .into_any_element();
        }
        let col_meta = self.columns.get(col_ix - 1);
        let label = col_meta.map(|c| c.label.clone()).unwrap_or_default();
        let type_badge = col_meta
            .and_then(|c| c.type_name.as_deref())
            .map(|raw| {
                let short = compact_column_type_tag(raw);
                let accent = self.tokens.sql_type_accent(raw);
                (short, accent)
            })
            .filter(|(short, _)| !short.is_empty());
        let is_readonly_col = self.editable && col_meta.is_some_and(|c| !c.editable);

        let mut th = div()
            .w_full()
            .h_full()
            .min_w_0()
            .px(px(SPACE_MD))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(self.tokens.text))
                    .child(label),
            );
        if is_readonly_col || type_badge.is_some() {
            let mut trail = div().flex().items_center().gap(px(SPACE_2XS)).flex_shrink_0();
            if is_readonly_col {
                trail = trail.child(
                    Icon::new(IconName::Lock)
                        .size(px(10.0))
                        .text_color(ThemeTokens::color(self.tokens.readonly_accent)),
                );
            }
            if let Some((short, accent)) = type_badge {
                trail = trail.child(
                    div()
                        .px(px(SPACE_XS))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color_alpha(
                            accent,
                            if self.tokens.mode.is_dark() { 0.14 } else { 0.09 },
                        ))
                        .font_family("monospace")
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(accent))
                        .child(short),
                );
            }
            th = th.child(trail);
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
            let mut lead = div()
                .id(("res-sel-cell", row_ix))
                .relative()
                .w_full()
                .h_full()
                .px(px(SPACE_MD))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_XS))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(ref cb) = on_toggle_row {
                        cb(row_ix, ev.modifiers.shift, window, cx);
                    }
                });
            if selected {
                lead = lead.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(ThemeTokens::color(tokens.primary)),
                );
            }
            return lead
                .child(
                    div()
                        .w(px(ICON_SM))
                        .h(px(ICON_SM))
                        .flex_shrink_0()
                        .rounded(ThemeTokens::radius_xs())
                        .border_1()
                        .border_color(ThemeTokens::color(if selected {
                            tokens.primary
                        } else {
                            tokens.border_strong
                        }))
                        .bg(if selected {
                            ThemeTokens::color(tokens.primary)
                        } else {
                            ThemeTokens::color(tokens.surface)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(selected.then(|| {
                            Icon::new(IconName::Check)
                                .size(px(ICON_XS))
                                .text_color(ThemeTokens::color(tokens.primary_foreground()))
                        })),
                )
                .child(
                    div()
                        .text_right()
                        .font_family(mono_font)
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(if selected {
                            tokens.primary
                        } else {
                            tokens.text_disabled
                        }))
                        .child(format!("{}", raw_row + 1)),
                )
                .into_any_element();
        }
        let data_col = col_ix - 1;
        if self.editing_row == Some(raw_row)
            && let Some(inp) = self.row_edit_inputs.get(&data_col)
        {
            return div()
                .id(("sql-res-edit-cell", raw_row * 1024 + data_col))
                .w_full()
                .h_full()
                .px(px(SPACE_2XS))
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Input::new(inp).small().bordered(true))
                .into_any_element();
        }

        let is_edited = self.pending_edits.contains_key(&(raw_row, data_col));
        let val = self.effective_cell(raw_row, data_col);
        let col_type = self
            .columns
            .get(data_col)
            .and_then(|c| c.type_name.as_deref());

        let mut cell_wrap = div()
            .id(("sql-res-cell", raw_row * 1024 + data_col))
            .relative()
            .w_full()
            .h_full()
            .px(px(SPACE_MD))
            .flex()
            .items_center();

        if is_edited {
            cell_wrap = cell_wrap
                .bg(ThemeTokens::color(self.tokens.row_update_bg))
                .child(
                    div()
                        .absolute()
                        .right(px(1.0))
                        .top(px(1.0))
                        .size(px(5.0))
                        .rounded(px(1.5))
                        .bg(ThemeTokens::color(self.tokens.cell_dirty_corner)),
                );
        }

        let cell_content = if val.is_null() {
            cell_wrap.child(null_pill(is_edited, &self.tokens))
        } else if let CellValue::Bool(b) = val {
            cell_wrap.child(render_bool_pill(b, is_edited, mono_font, &self.tokens))
        } else {
            let is_numeric = matches!(val, CellValue::Int(_) | CellValue::Float(_));
            let text = val.as_display_string();
            if !is_numeric && text.is_empty() {
                cell_wrap.child(
                    div()
                        .font_family(mono_font)
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(if is_edited {
                            self.tokens.warning
                        } else {
                            self.tokens.text_disabled
                        }))
                        .child("\"\""),
                )
            } else {
                let text_color = if is_edited {
                    self.tokens.warning
                } else if is_numeric {
                    self.tokens.code_number
                } else {
                    classify_string_cell_accent(&text, col_type, &self.tokens)
                };
                let mut el = div()
                    .w_full()
                    .truncate()
                    .font_family(mono_font)
                    .text_size(px(FONT_GRID))
                    .text_color(ThemeTokens::color(text_color));
                if is_numeric {
                    el = el.text_right().font_weight(gpui_kit::FontWeight::MEDIUM);
                }
                cell_wrap.child(el.child(text))
            }
        };

        let table_ent = cx.entity().clone();
        cell_content
            .context_menu(move |menu: PopupMenu, _window, cx| {
                table_ent.update(cx, |st, _| {
                    st.delegate_mut().active_cell = Some((row_ix, col_ix));
                });
                let del = table_ent.read(cx).delegate();
                let col_label = del
                    .columns
                    .get(data_col)
                    .map(|c| c.label.clone())
                    .unwrap_or_else(|| format!("列 {}", data_col + 1));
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
                let row_tsv = row_vals
                    .iter()
                    .map(|c| {
                        if c.is_null() {
                            "NULL".to_string()
                        } else {
                            c.as_display_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\t");
                let insert_sql = format_sql_inserts(
                    del.edit_table.as_deref().unwrap_or("query_result"),
                    &del.columns,
                    std::slice::from_ref(&row_vals),
                );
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

                let selected_raw = del.ordered_selected_raw_rows();
                let selected_count = selected_raw.len();
                let on_view = del.on_request_view_cell.clone();
                let on_edit = del.on_request_edit_cell.clone();
                let can_edit_row = del.can_edit_row(raw_row);
                let can_edit_cell = del.can_edit_cell(raw_row, data_col);
                let has_pending_cell = del.pending_edits.contains_key(&(raw_row, data_col));
                let row_in_selection = del.selected_raw_rows.contains(&raw_row);

                let sel_copy_payload = if selected_count > 0 {
                    let sel_rows_vals: Vec<Vec<CellValue>> = selected_raw
                        .iter()
                        .map(|&r| {
                            (0..del.columns.len())
                                .map(|ci| del.effective_cell(r, ci))
                                .collect()
                        })
                        .collect();
                    let sel_tsv = sel_rows_vals
                        .iter()
                        .map(|vals| {
                            vals.iter()
                                .map(|c| {
                                    if c.is_null() {
                                        "NULL".to_string()
                                    } else {
                                        c.as_display_string()
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("\t")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let sel_sql = format_sql_inserts(
                        del.edit_table.as_deref().unwrap_or("query_result"),
                        &del.columns,
                        &sel_rows_vals,
                    );
                    Some((sel_tsv, sel_sql))
                } else {
                    None
                };

                let mut menu = menu
                    .item(
                        PopupMenuItem::new(format!("查看完整内容 / JSON ({col_label})"))
                            .icon(IconName::Braces)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cb) = on_view {
                                    cb(raw_row, data_col, window, cx);
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new(format!("复制单元格 ({col_label})"))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    active_cell_text.clone(),
                                ));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("复制整行 (TSV)")
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(row_tsv.clone()));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("复制为 INSERT")
                            .icon(IconName::FileCode)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    insert_sql.clone(),
                                ));
                            }),
                    );

                if let Some((sel_tsv, sel_sql)) = sel_copy_payload {
                    menu = menu
                        .separator()
                        .item(
                            PopupMenuItem::new(format!("复制已选 {selected_count} 行 (TSV)"))
                                .icon(IconName::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        sel_tsv.clone(),
                                    ));
                                }),
                        )
                        .item(
                            PopupMenuItem::new(format!("复制已选 {selected_count} 行为 INSERT"))
                                .icon(IconName::FileCode)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        sel_sql.clone(),
                                    ));
                                }),
                        );
                }

                menu = menu.item(
                    PopupMenuItem::new(format!("复制列「{col_label}」全部值"))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(col_values.clone()));
                        }),
                );

                if can_edit_row {
                    menu = menu.separator().item(
                        PopupMenuItem::new("编辑此行")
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
                    menu = menu.item(
                        PopupMenuItem::new("设为 NULL")
                            .icon(IconName::CircleSlash)
                            .on_click(move |_, _, cx| {
                                t_null.update(cx, |st, cx| {
                                    st.delegate_mut()
                                        .pending_edits
                                        .insert((raw_row, data_col), CellValue::Null);
                                    st.refresh(cx);
                                });
                            }),
                    );

                    if selected_count > 1 && row_in_selection {
                        let t_batch_null = table_ent.clone();
                        let batch_rows = selected_raw.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!(
                                "将已选 {selected_count} 行「{col_label}」设为 NULL"
                            ))
                            .icon(IconName::CircleSlash)
                            .on_click(move |_, _, cx| {
                                t_batch_null.update(cx, |st, cx| {
                                    for &r in &batch_rows {
                                        if st.delegate().can_edit_cell(r, data_col) {
                                            st.delegate_mut()
                                                .pending_edits
                                                .insert((r, data_col), CellValue::Null);
                                        }
                                    }
                                    st.refresh(cx);
                                });
                            }),
                        );
                    }

                    let t_empty = table_ent.clone();
                    menu = menu.item(
                        PopupMenuItem::new("设为空字符串")
                            .icon(IconName::Minus)
                            .on_click(move |_, _, cx| {
                                t_empty.update(cx, |st, cx| {
                                    st.delegate_mut().pending_edits.insert(
                                        (raw_row, data_col),
                                        CellValue::String(String::new()),
                                    );
                                    st.refresh(cx);
                                });
                            }),
                    );

                    if has_pending_cell {
                        let t_undo = table_ent.clone();
                        menu = menu.item(
                            PopupMenuItem::new("撤销此单元格修改")
                                .icon(IconName::Undo2)
                                .on_click(move |_, _, cx| {
                                    t_undo.update(cx, |st, cx| {
                                        st.delegate_mut()
                                            .pending_edits
                                            .remove(&(raw_row, data_col));
                                        st.refresh(cx);
                                    });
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

/// State for the inline result-grid concurrent edit conflict comparison modal.
#[derive(Clone, Debug)]
pub struct ResultConflictState {
    pub message: String,
    pub columns: Vec<String>,
    pub original: HashMap<String, CellValue>,
    pub mine: HashMap<String, CellValue>,
    pub latest: Option<HashMap<String, CellValue>>,
}

/// State for viewing long text / formatted JSON inside a result cell.
pub struct ResultCellViewerState {
    pub raw_row: usize,
    pub col_label: String,
    pub raw_text: String,
    pub is_null: bool,
    pub json_error: Option<String>,
    pub editor: Entity<EditorState>,
}

/// Results pane supporting multi-result tabs, Script Log tab, virtualized `DataTable`,
/// pushdown/local paging, per-column independent operator filters, cell JSON/long-text viewer,
/// inline cell editing & commit, stale-result Retry banner, and on-demand `ExplainInsightsView`.
pub struct ResultGridView {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    table_state: Entity<TableState<SqlResultTableDelegate>>,
    filter_input: Entity<InputState>,
    // Per-column independent filter builder state
    show_filter_builder: bool,
    draft_filter_col: usize,
    draft_filter_op: FilterOperator,
    draft_filter_val_input: Entity<InputState>,
    // Collapsible right-side cell/row vertical inspector (Winc Side Inspector style)
    inspector_open: bool,
    inspector_width: f32,
    resizing_inspector: bool,
    // Long-text / JSON cell viewer modal state
    cell_viewer: Option<ResultCellViewerState>,
    cell_viewer_focus: FocusHandle,
    conflict_focus: FocusHandle,
    conflict_focused: bool,
    pub conflict_modal: Option<ResultConflictState>,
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
    pub results: Vec<SqlResult>,
    pub result_labels: Vec<Option<String>>,
    pub result_sqls: Vec<Option<String>>,
    pub result_shared_elapsed: Vec<bool>,
    pub active_result_idx: usize,
    pub committing: bool,
    pub script_log: Vec<SqlStatementResult>,
    pub stale_error: Option<String>,
    pub loading: bool,
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub on_retry: Option<RetryCallback>,
    pub on_page: Option<PageCallback>,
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
        let tokens = app_state.read(cx).tokens();
        let this_weak = cx.weak_entity();
        let table_state = cx.new(|cx| {
            let mut delegate = SqlResultTableDelegate::empty(tokens);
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
            TableState::new(delegate, window, cx)
                .col_resizable(true)
                .sortable(true)
                .row_selectable(true)
                .cell_selectable(true)
                .row_header(false)
        });
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("筛选结果（回车查询）")
                .clean_on_escape()
        });
        let draft_filter_val_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入筛选值后按 Enter 添加...")
                .clean_on_escape()
        });
        let explain_view = cx.new(|cx| ExplainInsightsView::new(app_state.clone(), cx));

        let filter_sub =
            cx.subscribe_in(&filter_input, window, |this, input, ev: &InputEvent, window, cx| {
                match ev {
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
                }
            });

        let table_sub =
            cx.subscribe_in(&table_state, window, |this, st, ev: &TableEvent, window, cx| {
                match *ev {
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
                }
            });

        let draft_filter_sub = cx.subscribe_in(
            &draft_filter_val_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_column_filter_rule(window, cx);
                }
            },
        );
        let app_obs = cx.observe(&app_state, |this, state, cx| {
            let tokens = state.read(cx).tokens();
            this.table_state.update(cx, |st, cx| {
                st.delegate_mut().tokens = tokens;
                st.refresh(cx);
            });
            cx.notify();
        });

        Self {
            engine,
            app_state,
            table_state,
            filter_input,
            show_filter_builder: false,
            draft_filter_col: 0,
            draft_filter_op: FilterOperator::Contains,
            draft_filter_val_input,
            inspector_open: false,
            inspector_width: 300.0,
            resizing_inspector: false,
            cell_viewer: None,
            cell_viewer_focus: cx.focus_handle(),
            conflict_focus: cx.focus_handle(),
            conflict_focused: false,
            conflict_modal: None,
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
            loading: false,
            connection_id: 0,
            schema_name: None,
            on_retry: None,
            on_page: None,
            on_export: None,
            pane_mode: ResultsPaneMode::Normal,
            on_pane_mode: None,
            _subscriptions: vec![filter_sub, table_sub, draft_filter_sub, app_obs],
        }
    }

    pub fn has_pending_edits(&self, cx: &App) -> bool {
        self.committing
            || self.editing_row.is_some()
            || !self.table_state.read(cx).delegate().pending_edits.is_empty()
    }

    pub fn can_replace_results(&self, cx: &mut App) -> bool {
        if !self.has_pending_edits(cx) {
            return true;
        }
        self.app_state.update(cx, |s, cx| {
            s.set_status(WorkspaceStatus {
                kind: StatusKind::Info,
                text: "请先提交或放弃当前结果集的行内修改".into(),
                detail: None,
            }, cx);
        });
        false
    }

    pub fn active_result(&self) -> Option<&SqlResult> {
        self.results.get(self.active_result_idx)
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
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut().clear_row_selection();
            st.clear_selection(cx);
            st.refresh(cx);
        });
        cx.notify();
    }

    pub fn copy_selected_rows_tsv(&mut self, cx: &mut Context<Self>) {
        let rows = self.selected_row_values(cx);
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        let tsv = rows
            .into_iter()
            .map(|vals| {
                vals.into_iter()
                    .map(|c| {
                        if c.is_null() {
                            "NULL".to_string()
                        } else {
                            c.as_display_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(tsv));
        self.app_state.update(cx, |s, cx| {
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: format!("已复制已选 {count} 行 (TSV)"),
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
        let sql = {
            let del = self.table_state.read(cx).delegate();
            format_sql_inserts(
                del.edit_table.as_deref().unwrap_or("query_result"),
                &del.columns,
                &rows,
            )
        };
        cx.write_to_clipboard(ClipboardItem::new_string(sql));
        self.app_state.update(cx, |s, cx| {
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: format!("已复制已选 {count} 行 INSERT 语句"),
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
            let idx = self.draft_filter_col.min(del.columns.len().saturating_sub(1));
            del.columns.get(idx).map(|c| c.label.clone())
        };
        let Some(column) = col_label else {
            return;
        };
        let takes_val = filter_operator_takes_value(self.draft_filter_op);
        let raw_val = self.draft_filter_val_input.read(cx).value().trim().to_string();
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

    pub fn remove_column_filter_rule(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (col_label, val) = {
            let del = self.table_state.read(cx).delegate();
            let lbl = del
                .columns
                .get(data_col)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| format!("列 {}", data_col + 1));
            (lbl, del.effective_cell(raw_row, data_col))
        };
        let is_null = val.is_null();
        let raw_text = if is_null {
            "NULL".to_string()
        } else {
            val.as_display_string()
        };
        let trimmed = raw_text.trim();
        let is_json = (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'));
        let display_text = if is_json {
            serde_json::from_str::<serde_json::Value>(trimmed)
                .and_then(|v| serde_json::to_string_pretty(&v))
                .unwrap_or_else(|_| raw_text.clone())
        } else {
            raw_text.clone()
        };
        let lang = if is_json { "json" } else { "text" };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang)
                .line_number(true)
                .soft_wrap(true)
                .default_value(display_text)
        });
        self.cell_viewer = Some(ResultCellViewerState {
            raw_row,
            col_label,
            raw_text,
            is_null,
            json_error: None,
            editor,
        });
        cx.notify();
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
            let is_readonly = self
                .app_state
                .read(cx)
                .connection_by_id(self.connection_id)
                .is_some_and(|c| c.readonly);
            let msg = if is_readonly {
                "当前连接为只读模式，无法编辑查询结果"
            } else {
                "当前查询结果不可编辑（仅支持包含主键的单表查询）"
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
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: "主键或只读列不可修改，已进入该行可编辑字段".into(),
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
            let sub = cx.subscribe_in(&inp, window, move |this, _, ev: &InputEvent, _, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => {
                        this.apply_inline_row_edit(cx);
                    }
                    InputEvent::Focus => {
                        this.editing_focus_col = Some(col_ix);
                    }
                    _ => {}
                }
            });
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
            del.row_edit_inputs.clear();
            st.refresh(cx);
        });
    }

    pub fn apply_inline_row_edit(&mut self, cx: &mut Context<Self>) {
        let Some(raw_row) = self.editing_row else {
            return;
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
                .all_rows
                .get(raw_row)
                .and_then(|r| r.get(col_ix))
                .cloned();
            let parsed = parse_edited_cell_value(&raw_text, orig.as_ref());
            staged.push((col_ix, parsed));
        }
        self.clear_row_edit_state(cx);
        if !staged.is_empty() {
            self.table_state.update(cx, |st, cx| {
                let del = st.delegate_mut();
                for (col_ix, parsed) in staged {
                    let orig = del
                        .all_rows
                        .get(raw_row)
                        .and_then(|r| r.get(col_ix));
                    if orig == Some(&parsed) {
                        del.pending_edits.remove(&(raw_row, col_ix));
                    } else {
                        del.pending_edits.insert((raw_row, col_ix), parsed);
                    }
                }
                st.refresh(cx);
            });
        }
        cx.notify();
    }

    pub fn cancel_inline_row_edit(&mut self, cx: &mut Context<Self>) {
        if self.editing_row.is_none() {
            return;
        }
        self.clear_row_edit_state(cx);
        cx.notify();
    }

    fn focus_next_edit_col(
        &mut self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        if let Some(inp) = self.row_edit_inputs.get(&next_col).cloned() {
            inp.update(cx, |i, cx| i.focus(window, cx));
        }
        cx.notify();
    }

    pub fn stage_cell_value(
        &mut self,
        raw_row: usize,
        data_col: usize,
        val: CellValue,
        cx: &mut Context<Self>,
    ) {
        self.clear_row_edit_state(cx);
        self.table_state.update(cx, |st, cx| {
            st.delegate_mut()
                .pending_edits
                .insert((raw_row, data_col), val);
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
        self.loading = false;
        self.explain_loading = false;
        self.clear_row_edit_state(cx);
        self.script_log.clear();
        self.explain_view.update(cx, |v, cx| v.set_response(None, cx));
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
        self.loading = false;
        self.clear_row_edit_state(cx);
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
        self.loading = false;
        self.explain_loading = false;
        self.clear_row_edit_state(cx);
        self.explain_view.update(cx, |v, cx| v.set_response(None, cx));
        let mut results = Vec::new();
        let mut sqls = Vec::new();
        for stmt in &stmts {
            if let Some(res) = stmt.result.clone() {
                results.push(res);
                sqls.push(Some(stmt.sql.clone()));
            }
        }
        let len = results.len();
        self.results = results;
        self.result_labels = vec![None; len];
        self.result_sqls = sqls;
        self.result_shared_elapsed = vec![false; len];
        self.script_log = stmts;
        self.active_result_idx = 0;
        self.sub_tab = if self.results.is_empty()
            || self.script_log.iter().any(|s| s.status != "SUCCESS")
        {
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
        self.explain_view.update(cx, |v, cx| v.set_response(Some(resp), cx));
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
        let tokens = self.app_state.read(cx).tokens();
        let active = self.results.get(self.active_result_idx).cloned();
        if let Some(ref res) = active {
            self.table_state.update(cx, |st, cx| {
                st.delegate_mut()
                    .load_with_options(res, tokens, preserve_query);
                st.refresh(cx);
            });
        }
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
        let Some(res) = self.active_result().cloned() else {
            return;
        };
        let Some(table_name) = res.edit_table.clone() else {
            return;
        };
        let pending = self.table_state.read(cx).delegate().pending_edits.clone();
        if pending.is_empty() {
            return;
        }
        let mut by_row: HashMap<usize, HashMap<String, CellValue>> = HashMap::new();
        for (&(row_ix, col_ix), val) in &pending {
            let Some(name) = res.columns.get(col_ix)
                .filter(|col| col.editable)
                .and_then(|col| col.source_column.clone())
            else {
                self.set_error("列来源不明确，无法提交修改".into(), cx);
                return;
            };
            if !matches!(res.row_locators.get(row_ix), Some(Some(_))) {
                self.set_error("缺少行定位信息，无法提交修改".into(), cx);
                return;
            }
            by_row.entry(row_ix).or_default().insert(name, val.clone());
        }
        let updates: Vec<RowUpdateChange> = by_row
            .into_iter()
            .filter_map(|(rix, updates)| {
                let locator = res.row_locators.get(rix).and_then(|l| l.clone())?;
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
            return;
        }

        let conn_id = self.connection_id;
        let conn_name = self
            .app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let col_names: Vec<String> = res
            .columns
            .iter()
            .filter(|c| c.editable)
            .filter_map(|c| c.source_column.clone())
            .collect();
        struct ConflictCandidate {
            locator: String,
            original: HashMap<String, CellValue>,
            mine: HashMap<String, CellValue>,
        }
        let conflict_candidates: Vec<ConflictCandidate> = updates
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
        let edit_schema = res.edit_schema.or_else(|| self.schema_name.clone());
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
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        self.committing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let eng_commit = engine.clone();
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move { eng_commit.data_edit.commit_changes(&batch).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.committing = false;
                cx.notify();
            });
            match outcome {
                Ok(Ok(resp)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.conflict_modal = None;
                        let result = &mut this.results[this.active_result_idx];
                        this.table_state.update(cx, |st, cx| {
                            let delegate = st.delegate_mut();
                            acknowledge_inline(
                                &mut result.rows,
                                &mut delegate.all_rows,
                                &mut delegate.pending_edits,
                                pending,
                            );
                            st.refresh(cx);
                        });
                        app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format!("已提交行内修改 ({} 行受影响)", resp.updated),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        cx.notify();
                    });
                }
                Ok(Err(e)) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let prompt = ConfirmationPrompt::Production {
                        connection_name: e
                            .confirmation_text
                            .clone()
                            .unwrap_or_else(|| conn_name.clone()),
                        action_label: "提交结果集行内修改".to_string(),
                        detail: Some(e.message.clone()),
                    };
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |_, cx| {
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            this.commit_inline_edits_with_confirm(
                                Some(confirmed.typed_text),
                                cx,
                            );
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
                                    Some(live) => cand
                                        .original
                                        .iter()
                                        .any(|(k, v)| live.get(k) != Some(v)),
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
                            this.conflict_modal = Some(ResultConflictState {
                                message: e.message.clone(),
                                columns: col_names,
                                original,
                                mine,
                                latest,
                            });
                        } else {
                            this.set_error(format!("[{}] {}", e.code, e.message), cx);
                        }
                        app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Error,
                                    text: format!("检测到并发修改冲突：{}", e.message),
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
                        this.set_error(format!("提交失败: {e}"), cx);
                    });
                }
            }
        })
        .detach();
    }
}

impl Render for ResultGridView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let mono_font = cx.theme().mono_font_family.clone();
        let active_res = self.active_result().cloned();
        let (
            can_pushdown,
            pending_edit_count,
            selected_editable_cell,
            selected_any_cell,
            selected_row_count,
            first_selected_raw_row,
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
            let ordered_sel = del.ordered_selected_raw_rows();
            (
                del.can_pushdown(),
                del.pending_edits.len(),
                sel_edit,
                sel_any,
                ordered_sel.len(),
                ordered_sel.first().copied(),
                del.column_filters.clone(),
                del.column_filter_logic,
                del.columns
                    .iter()
                    .map(|c| c.label.clone())
                    .collect::<Vec<_>>(),
            )
        };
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
                tool_button("res-pane-collapse", IconName::ChevronDown, None)
                    .tooltip("折叠结果区")
                    .on_click(move |_, window, cx| {
                        if let Some(ref cb) = on_mode_1 {
                            cb(ResultsPaneMode::Collapsed, window, cx);
                        }
                    }),
            )
            .child(
                tool_button("res-pane-normal", IconName::PanelBottom, None)
                    .tooltip("标准分屏")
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
                tool_button(
                    "res-pane-maximize",
                    if cur_mode == ResultsPaneMode::Maximized {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                    None,
                )
                .tooltip(if cur_mode == ResultsPaneMode::Maximized {
                    "还原分屏"
                } else {
                    "最大化结果区"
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

        // Winc light-capsule result sub-tab bar (TOOLBAR_HEIGHT, CONTROL_SM controls, ICON_MD icons)
        let mut tab_row = div()
            .w_full()
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_LG))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .overflow_hidden();

        let mut left_tabs = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .min_w_0()
            .overflow_hidden();

        type SubTabClickFn =
            Box<dyn Fn(&mut ResultGridView, &mut Window, &mut Context<ResultGridView>)>;
        let make_sub_tab = |id: SharedString,
                            icon: IconName,
                            icon_accent: u32,
                            label: String,
                            alert_dot: Option<u32>,
                            active: bool,
                            tokens: &ThemeTokens,
                            on_click: SubTabClickFn,
                            cx: &mut Context<ResultGridView>| {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            let hover_fg = ThemeTokens::color(tokens.text);
            let mut pill = div()
                .id(id)
                .relative()
                .h(px(CONTROL_SM))
                .px(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .bg(if active {
                    ThemeTokens::color(tokens.surface_raised)
                } else {
                    ThemeTokens::transparent()
                })
                .border_1()
                .border_color(if active {
                    ThemeTokens::color(tokens.border)
                } else {
                    ThemeTokens::transparent()
                })
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .flex_shrink_0()
                .cursor_pointer()
                .text_size(px(FONT_MD))
                .font_weight(if active {
                    gpui_kit::FontWeight::MEDIUM
                } else {
                    gpui_kit::FontWeight::NORMAL
                })
                .text_color(ThemeTokens::color(if active {
                    tokens.text
                } else {
                    tokens.text_secondary
                }))
                .hover(move |s| {
                    if active {
                        s.text_color(hover_fg)
                    } else {
                        s.bg(hover_bg).text_color(hover_fg)
                    }
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| on_click(this, window, cx)),
                )
                .child(
                    Icon::new(icon)
                        .size(px(ICON_SM))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(if active {
                            icon_accent
                        } else {
                            tokens.text_muted
                        })),
                )
                .child(label);
            if let Some(dot_hex) = alert_dot {
                pill = pill.child(status_dot(dot_hex));
            }
            pill
        };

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
                    .child("执行结果"),
            );
        } else {
            if self.results.is_empty() {
                left_tabs = left_tabs.child(make_sub_tab(
                    SharedString::from("res-tab-empty"),
                    IconName::Table2,
                    tokens.object_table,
                    "结果".to_string(),
                    None,
                    self.sub_tab == ResultSubTab::Grid,
                    &tokens,
                    Box::new(|this, _, cx| {
                        this.sub_tab = ResultSubTab::Grid;
                        cx.notify();
                    }),
                    cx,
                ));
            } else {
                for idx in 0..self.results.len() {
                    let active = self.sub_tab == ResultSubTab::Grid && self.active_result_idx == idx;
                    let custom_name = self
                        .result_labels
                        .get(idx)
                        .and_then(|opt| opt.as_deref());
                    let row_cnt = self.results[idx].rows.len();
                    let lbl = match custom_name {
                        Some(name) => format!("{name} ({row_cnt})"),
                        None if self.results.len() == 1 => format!("结果 ({row_cnt})"),
                        None => format!("结果 {} ({row_cnt})", idx + 1),
                    };
                    left_tabs = left_tabs.child(make_sub_tab(
                        SharedString::from(format!("res-tab-{idx}")),
                        IconName::Table2,
                        tokens.object_table,
                        lbl,
                        None,
                        active,
                        &tokens,
                        Box::new(move |this, _, cx| {
                            if this.active_result_idx != idx {
                                if !this.can_replace_results(cx) {
                                    return;
                                }
                                this.active_result_idx = idx;
                                this.sync_active_result_to_views(false, cx);
                            }
                            this.sub_tab = ResultSubTab::Grid;
                            this.clear_row_edit_state(cx);
                            cx.notify();
                        }),
                        cx,
                    ));
                }
            }

            let has_explain = self.has_explain(cx);
            let has_script_failure = self.script_log.iter().any(|s| s.error.is_some());
            left_tabs = left_tabs
                .children(has_explain.then(|| {
                    make_sub_tab(
                        SharedString::from("res-sub-explain"),
                        IconName::Zap,
                        tokens.warning,
                        "执行计划".to_string(),
                        None,
                        self.sub_tab == ResultSubTab::Explain,
                        &tokens,
                        Box::new(|this, _, cx| {
                            this.sub_tab = ResultSubTab::Explain;
                            cx.notify();
                        }),
                        cx,
                    )
                }))
                .children((!self.script_log.is_empty()).then(|| {
                    make_sub_tab(
                        SharedString::from("res-sub-log"),
                        IconName::FileText,
                        if has_script_failure {
                            tokens.danger
                        } else {
                            tokens.primary
                        },
                        format!("日志 ({})", self.script_log.len()),
                        has_script_failure.then_some(tokens.danger),
                        self.sub_tab == ResultSubTab::ScriptLog,
                        &tokens,
                        Box::new(|this, _, cx| {
                            this.sub_tab = ResultSubTab::ScriptLog;
                            cx.notify();
                        }),
                        cx,
                    )
                }));

            if let Some(ref res) = active_res
                && self.sub_tab == ResultSubTab::Grid
            {
                let speed_hex = if res.elapsed_ms >= 1000 {
                    tokens.warning
                } else {
                    tokens.success
                };
                let elapsed_prefix = if self.active_result_is_shared_elapsed() {
                    "总耗时 "
                } else {
                    ""
                };
                let summary = if res.columns.is_empty() {
                    format!(
                        "影响 {} 行 · {elapsed_prefix}{} ms",
                        res.affected_rows, res.elapsed_ms
                    )
                } else {
                    format!("{elapsed_prefix}{} ms", res.elapsed_ms)
                };
                left_tabs = left_tabs
                    .child(hairline_v(14.0, &tokens))
                    .child(
                        div()
                            .flex_shrink_0()
                            .pl(px(SPACE_XS))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(status_dot(speed_hex))
                            .child(
                                div()
                                    .font_family("monospace")
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(if res.elapsed_ms >= 1000 {
                                        tokens.warning
                                    } else {
                                        tokens.text_secondary
                                    }))
                                    .child(summary),
                            ),
                    );
            }
        }

        // Right toolbar: filter input, inline edit/commit, export, + 3 pane-mode icons (hidden when empty)
        let mut right_tools = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .flex_shrink_0();

        if let Some(ref res) = active_res
            && self.sub_tab == ResultSubTab::Grid
            && !res.columns.is_empty()
        {
            right_tools = right_tools.child(
                div()
                    .w(px(184.0))
                    .mr(px(SPACE_2XS))
                    .child(Input::new(&self.filter_input).small().cleanable(true)),
            );
            let filter_badge = if col_filters.is_empty() {
                "列筛选".to_string()
            } else {
                format!("列筛选 ({})", col_filters.len())
            };
            right_tools = right_tools.child(
                tool_button(
                    "res-toggle-col-filters",
                    IconName::ListFilter,
                    Some(filter_badge.into()),
                )
                .bg(if self.show_filter_builder || !col_filters.is_empty() {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::transparent()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_filter_builder = !this.show_filter_builder;
                    cx.notify();
                })),
            );

            if selected_row_count > 0 {
                let grid_ent = cx.entity().clone();
                right_tools = right_tools.child(
                    Button::new("res-copy-selected-rows")
                        .ghost()
                        .small()
                        .h(px(CONTROL_SM))
                        .px(px(SPACE_SM))
                        .bg(ThemeTokens::color(tokens.primary_soft))
                        .text_color(ThemeTokens::color(tokens.primary))
                        .icon(IconName::Copy)
                        .label(format!("已选 {selected_row_count} 行"))
                        .dropdown_caret(true)
                        .tooltip("复制或清空当前已选结果行 (⌘C 复制 / Esc 清空)")
                        .dropdown_menu(move |menu: PopupMenu, _, _| {
                            let g1 = grid_ent.clone();
                            let g2 = grid_ent.clone();
                            let g3 = grid_ent.clone();
                            menu.min_w(px(200.0))
                                .item(
                                    PopupMenuItem::new(format!(
                                        "复制已选 {selected_row_count} 行 (TSV)"
                                    ))
                                    .icon(IconName::Copy)
                                    .on_click(move |_, _, cx| {
                                        g1.update(cx, |this, cx| this.copy_selected_rows_tsv(cx));
                                    }),
                                )
                                .item(
                                    PopupMenuItem::new(format!(
                                        "复制已选 {selected_row_count} 行为 INSERT"
                                    ))
                                    .icon(IconName::FileCode)
                                    .on_click(move |_, _, cx| {
                                        g2.update(cx, |this, cx| this.copy_selected_rows_sql(cx));
                                    }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("清空行选择")
                                        .icon(ComponentIconName::Close)
                                        .on_click(move |_, _, cx| {
                                            g3.update(cx, |this, cx| this.clear_selected_rows(cx));
                                        }),
                                )
                        }),
                );
            }

            if self.editing_row.is_none()
                && let Some((raw_row, data_col)) = selected_editable_cell
            {
                right_tools = right_tools.child(
                    tool_button(
                        "res-inline-edit-btn",
                        IconName::Pencil,
                        Some("编辑行".into()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_row_edit(raw_row, data_col, window, cx);
                    })),
                );
            }

            if pending_edit_count > 0 {
                right_tools = right_tools
                    .child(
                        Button::new("res-inline-discard")
                            .ghost()
                            .small()
                            .label("放弃")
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
                            .label(format!("提交 ({pending_edit_count})"))
                            .disabled(self.committing || self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.commit_inline_edits(cx))),
                    );
            }

            let on_export = self.on_export.clone();
            right_tools = right_tools
                .child(
                    tool_button(
                        "res-toggle-inspector",
                        IconName::PanelRight,
                        Some("检视".into()),
                    )
                    .tooltip("切换右侧行/单元格垂直检视面板")
                    .bg(if self.inspector_open {
                        ThemeTokens::color(tokens.surface_active)
                    } else {
                        ThemeTokens::transparent()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_open = !this.inspector_open;
                        cx.notify();
                    })),
                )
                .child(
                    tool_button(
                        "res-export-btn",
                        IconName::Download,
                        Some("导出".into()),
                    )
                    .on_click(move |_, window, cx| {
                        if let Some(ref cb) = on_export {
                            cb(window, cx);
                        }
                    }),
                );
        }

        right_tools = right_tools.child(pane_mode_controls);
        tab_row = tab_row.child(left_tabs).child(right_tools);

        // Dedicated 34px bottom `.result-grid-pagination` bar when a tabular result is active
        let pagination_bar = active_res.as_ref().and_then(|res| {
            if self.sub_tab != ResultSubTab::Grid || res.columns.is_empty() {
                return None;
            }
            let page_size = res.page_size.max(1);
            let prev_off = res.offset.saturating_sub(page_size);
            let next_off = res.offset + page_size;
            let page_num = res.offset / page_size + 1;
            let disable_prev = res.offset == 0;
            let disable_next = !res.has_more;
            let speed_dot = if res.elapsed_ms >= 1000 {
                tokens.warning
            } else {
                tokens.success
            };
            let elapsed_prefix = if self.active_result_is_shared_elapsed() {
                "总耗时 "
            } else {
                ""
            };
            let range_text = if res.rows.is_empty() {
                "0 行".to_string()
            } else {
                format!(
                    "第 {}–{} 行（本页 {} 行）",
                    res.offset + 1,
                    res.offset + res.rows.len(),
                    res.rows.len()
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
                .child(tinted_badge(
                    format!("{elapsed_prefix}{} ms", res.elapsed_ms),
                    if res.elapsed_ms >= 1000 {
                        tokens.warning
                    } else {
                        tokens.code_type
                    },
                    &tokens,
                ));
            if is_local_fallback {
                left_meta = left_meta.child(tinted_badge(
                    "本地筛选/排序",
                    tokens.warning,
                    &tokens,
                ));
            }
            if selected_row_count > 0 {
                left_meta = left_meta.child(tinted_badge(
                    format!("已选 {selected_row_count} 行"),
                    tokens.primary,
                    &tokens,
                ));
            }
            // Live selected cell / column quick numeric stats in footer
            if let Some((raw_row, data_col)) = selected_any_cell
                && let Some(col_info) = res.columns.get(data_col)
            {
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
                let mut stat_pill = div()
                    .px(px(SPACE_SM))
                    .py(px(1.0))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.surface_inset))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(mono_font.clone())
                    .text_size(px(FONT_XS));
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

            let right_pager = div()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .flex_shrink_0()
                .child(
                    Button::new("res-page-prev")
                        .ghost()
                        .small()
                        .icon(IconName::ChevronLeft)
                        .label("上一页")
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
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(format!("第 {page_num} 页")),
                )
                .child(
                    Button::new("res-page-next")
                        .ghost()
                        .small()
                        .icon(IconName::ChevronRight)
                        .label("下一页")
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

        // Compact inline row-edit status bar while a row is in inline editing mode
        let edit_strip = self.editing_row.map(|raw_row| {
            let focus_col = self
                .editing_focus_col
                .or_else(|| self.row_edit_cols.first().copied());
            let col_hint = focus_col.and_then(|c| {
                self.table_state
                    .read(cx)
                    .delegate()
                    .columns
                    .get(c)
                    .map(|col| col.label.clone())
            });
            let heading = match col_hint {
                Some(col_label) => format!(
                    "正在编辑第 {} 行 · 当前字段「{col_label}」（Tab 切换列 · Enter 完成 · Esc 取消）",
                    raw_row + 1
                ),
                None => format!(
                    "正在编辑第 {} 行（Tab 切换列 · Enter 完成 · Esc 取消）",
                    raw_row + 1
                ),
            };
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.primary))
                        .child(heading),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .flex_shrink_0()
                        .children(focus_col.map(|dc| {
                            Button::new("res-row-edit-null")
                                .ghost()
                                .small()
                                .label("当前格设为 NULL")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_inline_row_edit(cx);
                                    this.stage_cell_value(raw_row, dc, CellValue::Null, cx);
                                }))
                        }))
                        .children(focus_col.map(|dc| {
                            Button::new("res-row-edit-empty")
                                .ghost()
                                .small()
                                .label("空字符串")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_inline_row_edit(cx);
                                    this.stage_cell_value(
                                        raw_row,
                                        dc,
                                        CellValue::String(String::new()),
                                        cx,
                                    );
                                }))
                        }))
                        .child(
                            Button::new("res-row-edit-apply")
                                .primary()
                                .small()
                                .label("完成编辑")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.apply_inline_row_edit(cx);
                                })),
                        )
                        .child(
                            Button::new("res-row-edit-cancel")
                                .ghost()
                                .small()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_inline_row_edit(cx);
                                })),
                        ),
                )
        });

        // Error overlay banner above stale results
        let error_strip = self.stale_error.clone().map(|err_msg| {
            let retry_cb = self.on_retry.clone();
            div().p(px(SPACE_SM)).child(ErrorBanner::render_with_title(
                "res-stale-retry",
                "SQL 执行失败",
                err_msg,
                retry_cb.map(|cb| {
                    move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                        cb(window, cx);
                    }
                }),
                &tokens,
            ))
        });

        let content = if self.loading {
            PanelLoading::render("正在执行查询...", &tokens).into_any_element()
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
                                            .children(s.result.as_ref().map(|r| {
                                                tinted_badge(
                                                    format!("{} ms", r.elapsed_ms),
                                                    if r.elapsed_ms >= 1000 {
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
                    if let Some(ref res) = active_res {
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
                                        .size(px(40.0))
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
                                        .child("语句执行完成"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(tinted_badge(
                                            format!("影响 {} 行", res.affected_rows),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            format!("耗时 {} ms", res.elapsed_ms),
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
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .child(
                                    DataTable::new(&self.table_state)
                                        .with_size(px(ROW_GRID))
                                        .header_row_height(px(ROW_GRID))
                                        .stripe(true)
                                        .bordered(false)
                                        .scrollbar_visible(true, true),
                                );

                            if self.inspector_open {
                                let inspect_target = selected_any_cell
                                    .or_else(|| {
                                        first_selected_raw_row.and_then(|rr| {
                                            (!res.columns.is_empty()).then_some((rr, 0))
                                        })
                                    })
                                    .or_else(|| {
                                        (!res.rows.is_empty() && !res.columns.is_empty())
                                            .then_some((0, 0))
                                    });
                                let inspector_body = if let Some((raw_row, data_col)) = inspect_target
                                {
                                    let del = self.table_state.read(cx).delegate();
                                    let sel_col = res.columns.get(data_col);
                                    let sel_val = del.effective_cell(raw_row, data_col);
                                    let raw_str = if sel_val.is_null() {
                                        "NULL".to_string()
                                    } else {
                                        sel_val.as_display_string()
                                    };
                                    let formatted_preview = serde_json::from_str::<serde_json::Value>(
                                        raw_str.trim(),
                                    )
                                    .ok()
                                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                                    .unwrap_or_else(|| raw_str.clone());
                                    let is_json = formatted_preview != raw_str;
                                    let copy_val = formatted_preview.clone();

                                    let mut kv_rows = div()
                                        .p(px(SPACE_XS))
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_2XS));
                                    for (c_ix, col) in res.columns.iter().enumerate() {
                                        let cv = del.effective_cell(raw_row, c_ix);
                                        let is_cur_col = c_ix == data_col;
                                        let cv_copy = if cv.is_null() {
                                            "NULL".to_string()
                                        } else {
                                            cv.as_display_string()
                                        };
                                        let hover_bg = ThemeTokens::color(tokens.surface_hover);
                                        kv_rows = kv_rows.child(
                                            div()
                                                .id(("res-insp-kv", c_ix))
                                                .px(px(SPACE_MD))
                                                .py(px(SPACE_SM))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(if is_cur_col {
                                                    ThemeTokens::color(tokens.surface_active)
                                                } else {
                                                    ThemeTokens::transparent()
                                                })
                                                .hover(move |s| s.bg(hover_bg))
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                cv_copy.clone(),
                                                            ),
                                                        );
                                                    },
                                                )
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_2XS))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap(px(SPACE_SM))
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(px(FONT_SM))
                                                                .font_weight(if is_cur_col {
                                                                    gpui_kit::FontWeight::SEMIBOLD
                                                                } else {
                                                                    gpui_kit::FontWeight::MEDIUM
                                                                })
                                                                .text_color(ThemeTokens::color(
                                                                    if is_cur_col {
                                                                        tokens.text
                                                                    } else {
                                                                        tokens.text_secondary
                                                                    },
                                                                ))
                                                                .child(col.label.clone()),
                                                        )
                                                        .children(col.type_name.clone().map(|t| {
                                                            type_chip(t, &tokens)
                                                        })),
                                                )
                                                .child(if cv.is_null() {
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .child(null_pill(false, &tokens))
                                                } else if let CellValue::Bool(b) = cv {
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .child(render_bool_pill(
                                                            b,
                                                            false,
                                                            mono_font.clone(),
                                                            &tokens,
                                                        ))
                                                } else {
                                                    let disp = cv.as_display_string();
                                                    let is_num = matches!(
                                                        cv,
                                                        CellValue::Int(_) | CellValue::Float(_)
                                                    );
                                                    if !is_num && disp.is_empty() {
                                                        div()
                                                            .font_family(mono_font.clone())
                                                            .text_size(px(FONT_XS))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_disabled,
                                                            ))
                                                            .child("\"\"")
                                                    } else {
                                                        let val_color = if is_num {
                                                            tokens.code_number
                                                        } else {
                                                            classify_string_cell_accent(
                                                                &disp,
                                                                col.type_name.as_deref(),
                                                                &tokens,
                                                            )
                                                        };
                                                        div()
                                                            .font_family(mono_font.clone())
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                val_color,
                                                            ))
                                                            .truncate()
                                                            .child(disp)
                                                    }
                                                }),
                                        );
                                    }

                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .p(px(SPACE_LG))
                                                .border_b_1()
                                                .border_color(ThemeTokens::color(tokens.border))
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap(px(SPACE_SM))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(SPACE_XS))
                                                                .min_w_0()
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_size(px(FONT_SM))
                                                                        .font_weight(
                                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(
                                                                            ThemeTokens::color(
                                                                                tokens.text,
                                                                            ),
                                                                        )
                                                                        .child(
                                                                            sel_col
                                                                                .map(|c| {
                                                                                    c.label.clone()
                                                                                })
                                                                                .unwrap_or_default(
                                                                                ),
                                                                        ),
                                                                )
                                                                .children(is_json.then(|| {
                                                                    tinted_badge(
                                                                        "JSON",
                                                                        tokens.data_json,
                                                                        &tokens,
                                                                    )
                                                                })),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(SPACE_2XS))
                                                                .flex_shrink_0()
                                                                .child(
                                                                    Button::new("res-insp-copy")
                                                                        .ghost()
                                                                        .small()
                                                                        .compact()
                                                                        .icon(IconName::Copy)
                                                                        .tooltip("复制当前单元格")
                                                                        .on_click(move |_, _, cx| {
                                                                            cx.write_to_clipboard(
                                                                                ClipboardItem::new_string(
                                                                                    copy_val.clone(),
                                                                                ),
                                                                            );
                                                                        }),
                                                                )
                                                                .child(
                                                                    Button::new("res-insp-expand")
                                                                        .ghost()
                                                                        .small()
                                                                        .compact()
                                                                        .icon(IconName::Maximize2)
                                                                        .tooltip("弹窗完整查看")
                                                                        .on_click(cx.listener(
                                                                            move |this,
                                                                                  _,
                                                                                  window,
                                                                                  cx| {
                                                                                this.open_cell_viewer(
                                                                                    raw_row,
                                                                                    data_col,
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        )),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("res-insp-preview-box")
                                                        .max_h(px(120.0))
                                                        .p(px(SPACE_MD))
                                                        .rounded(ThemeTokens::radius_md())
                                                        .bg(ThemeTokens::color(
                                                            tokens.surface_inset,
                                                        ))
                                                        .border_1()
                                                        .border_color(ThemeTokens::color(
                                                            tokens.border_subtle,
                                                        ))
                                                        .overflow_y_scrollbar()
                                                        .child(
                                                            div()
                                                                .font_family(mono_font.clone())
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    if sel_val.is_null() {
                                                                        tokens.text_muted
                                                                    } else if is_json {
                                                                        tokens.data_json
                                                                    } else if matches!(
                                                                        sel_val,
                                                                        CellValue::Int(_)
                                                                            | CellValue::Float(_)
                                                                    ) {
                                                                        tokens.code_number
                                                                    } else {
                                                                        classify_string_cell_accent(
                                                                            &raw_str,
                                                                            sel_col.and_then(|c| {
                                                                                c.type_name
                                                                                    .as_deref()
                                                                            }),
                                                                            &tokens,
                                                                        )
                                                                    },
                                                                ))
                                                                .child(formatted_preview),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .h(px(STATUS_BAR_HEIGHT))
                                                .flex_shrink_0()
                                                .px(px(SPACE_LG))
                                                .bg(ThemeTokens::color(tokens.surface))
                                                .border_b_1()
                                                .border_color(ThemeTokens::color(
                                                    tokens.border_subtle,
                                                ))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text_muted))
                                                .child(format!(
                                                    "第 {} 行 · {} 列",
                                                    raw_row + 1,
                                                    res.columns.len()
                                                ))
                                                .child("点击字段复制"),
                                        )
                                        .child(
                                            div()
                                                .id("res-insp-kv-scroll")
                                                .flex_1()
                                                .min_h_0()
                                                .overflow_y_scrollbar()
                                                .child(kv_rows),
                                        )
                                        .into_any_element()
                                } else {
                                    PanelEmpty::render(
                                        IconName::Braces,
                                        "点击任意单元格查看详情",
                                        None,
                                        &tokens,
                                    )
                                    .into_any_element()
                                };

                                let inspector_pane = div()
                                    .w(px(self.inspector_width))
                                    .h_full()
                                    .flex_shrink_0()
                                    .bg(ThemeTokens::color(tokens.surface))
                                    .flex()
                                    .flex_col()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h(px(BREADCRUMB_HEIGHT))
                                            .flex_shrink_0()
                                            .px(px(SPACE_LG))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
                                                    .child("行与单元格检视器"),
                                            )
                                            .child(
                                                Button::new("res-insp-close")
                                                    .ghost()
                                                    .small()
                                                    .compact()
                                                    .icon(ComponentIconName::Close)
                                                    .tooltip("关闭检视器")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.inspector_open = false;
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(inspector_body);

                                div()
                                    .size_full()
                                    .flex()
                                    .flex_row()
                                    .overflow_hidden()
                                    .child(grid_pane)
                                    .child(PaneResizer::vertical_state(
                                        "res-inspector-resizer",
                                        &tokens,
                                        self.resizing_inspector,
                                        cx.listener(|this, _, _, cx| {
                                            this.resizing_inspector = true;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(inspector_pane)
                                    .into_any_element()
                            } else {
                                grid_pane.into_any_element()
                            }
                        }
                    } else if self.stale_error.is_some() {
                        div().size_full().into_any_element()
                    } else {
                        guide_strip(
                            IconName::Table2,
                            "尚无执行结果",
                            "按 ⌘↵ 执行当前语句，或点击右上角「执行」运行查询",
                            &tokens,
                        )
                    }
                }
            }
        };

        let conflict_overlay = if let Some(ref conflict) = self.conflict_modal {
            if !self.conflict_focused {
                self.conflict_focused = true;
                window.focus(&self.conflict_focus, cx);
            }
            let conflict_clone = conflict.clone();
            let rows: Vec<_> = conflict_clone
                .columns
                .iter()
                .map(|col| {
                    let orig_val = conflict_clone.original.get(col);
                    let mine_val = conflict_clone.mine.get(col);
                    let live_val = conflict_clone.latest.as_ref().and_then(|m| m.get(col));
                    let orig = orig_val
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "NULL".into());
                    let mine = mine_val
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "NULL".into());
                    let live = live_val.map(ToString::to_string).unwrap_or_else(|| {
                        if conflict_clone.latest.is_none() {
                            "(行已删除)".into()
                        } else {
                            "NULL".into()
                        }
                    });
                    let mine_changed = mine != orig;
                    let live_changed = live != orig;
                    let true_conflict = mine_changed && live_changed && mine != live;
                    let orig_is_null = orig_val.is_none_or(CellValue::is_null);
                    let mine_is_null = mine_val.is_none_or(CellValue::is_null);
                    let live_is_null =
                        conflict_clone.latest.is_some() && live_val.is_none_or(CellValue::is_null);
                    div()
                        .w_full()
                        .px(px(SPACE_LG))
                        .py(px(SPACE_SM))
                        .bg(if true_conflict {
                            ThemeTokens::color_alpha(
                                tokens.danger,
                                if tokens.mode.is_dark() { 0.06 } else { 0.035 },
                            )
                        } else {
                            ThemeTokens::transparent()
                        })
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .text_size(px(FONT_SM))
                        .child(
                            div()
                                .w(px(120.0))
                                .flex_shrink_0()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .truncate()
                                .child(col.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(if orig_is_null {
                                    null_pill(false, &tokens).into_any_element()
                                } else {
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .truncate()
                                        .child(orig)
                                        .into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .px(px(SPACE_XS))
                                .py(px(1.0))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(if mine_changed {
                                    ThemeTokens::color(tokens.row_update_bg)
                                } else {
                                    ThemeTokens::transparent()
                                })
                                .child(if mine_is_null {
                                    null_pill(mine_changed, &tokens).into_any_element()
                                } else {
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_color(ThemeTokens::color(if mine_changed {
                                            tokens.warning
                                        } else {
                                            tokens.text
                                        }))
                                        .truncate()
                                        .child(mine)
                                        .into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .px(px(SPACE_XS))
                                .py(px(1.0))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(if live_changed {
                                    ThemeTokens::color(tokens.diff_del_bg)
                                } else {
                                    ThemeTokens::transparent()
                                })
                                .child(if live_is_null {
                                    null_pill(false, &tokens).into_any_element()
                                } else {
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_color(ThemeTokens::color(if live_changed {
                                            tokens.danger
                                        } else {
                                            tokens.text
                                        }))
                                        .truncate()
                                        .child(live)
                                        .into_any_element()
                                }),
                        )
                })
                .collect();

            let retry_cb = self.on_retry.clone();
            Some(
                div()
                    .id("res-conflict-backdrop")
                    .absolute()
                    .inset_0()
                    .track_focus(&self.conflict_focus)
                    .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                        this.conflict_modal = None;
                        this.conflict_focused = false;
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        if ev.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.conflict_modal = None;
                            this.conflict_focused = false;
                            cx.notify();
                        }
                    }))
                    .bg(tokens.overlay_scrim())
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.conflict_modal = None;
                            this.conflict_focused = false;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("res-conflict-card")
                            .w(px(MODAL_WIDE_WIDTH))
                            .max_h(px(560.0))
                            .rounded(ThemeTokens::radius_lg())
                            .bg(ThemeTokens::color(tokens.surface_raised))
                            .border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.55))
                            .shadow(tokens.popover_shadow())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .w_full()
                                    .h(px(3.0))
                                    .flex_shrink_0()
                                    .bg(ThemeTokens::color(tokens.danger)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .p(px(SPACE_XL))
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_LG))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_MD))
                                                    .child(
                                                        Icon::new(IconName::TriangleAlert)
                                                            .size(px(ICON_MD))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.danger,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_LG))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child("行内编辑并发冲突"),
                                                    ),
                                            )
                                            .child(
                                                Button::new("res-conflict-close-x")
                                                    .ghost()
                                                    .small()
                                                    .icon(ComponentIconName::Close)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.conflict_modal = None;
                                                        this.conflict_focused = false;
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.danger))
                                            .child(conflict_clone.message),
                                    )
                                    .child(
                                        div()
                                            .px(px(SPACE_LG))
                                            .py(px(SPACE_SM))
                                            .bg(ThemeTokens::color(tokens.surface_subtle))
                                            .rounded(ThemeTokens::radius_md())
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_MD))
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(div().w(px(120.0)).flex_shrink_0().child("列"))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .child("原始值"),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child("我的修改"),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .text_color(ThemeTokens::color(tokens.danger))
                                                    .child("线上最新"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("res-conflict-rows")
                                            .flex_1()
                                            .min_h_0()
                                            .max_h(px(300.0))
                                            .overflow_y_scrollbar()
                                            .child(div().flex().flex_col().children(rows)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                Button::new("res-conflict-dismiss")
                                                    .ghost()
                                                    .label("稍后处理")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.conflict_modal = None;
                                                        this.conflict_focused = false;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("res-conflict-refresh")
                                                    .primary()
                                                    .icon(IconName::RefreshCw)
                                                    .label("放弃修改并刷新最新行")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.conflict_modal = None;
                                                            this.conflict_focused = false;
                                                            this.clear_row_edit_state(cx);
                                                            this.table_state.update(cx, |st, cx| {
                                                                st.delegate_mut()
                                                                    .pending_edits
                                                                    .clear();
                                                                st.refresh(cx);
                                                            });
                                                            if let Some(ref cb) = retry_cb {
                                                                cb(window, cx);
                                                            }
                                                            cx.notify();
                                                        },
                                                    )),
                                            ),
                                    ),
                            ),
                    ),
            )
        } else {
            self.conflict_focused = false;
            None
        };

        // Per-column independent operator filter builder strip
        let col_filter_strip = (self.show_filter_builder
            && self.sub_tab == ResultSubTab::Grid
            && !col_labels.is_empty())
        .then(|| {
            let sel_col_ix = self.draft_filter_col.min(col_labels.len().saturating_sub(1));
            let sel_col_name = col_labels
                .get(sel_col_ix)
                .cloned()
                .unwrap_or_else(|| "选择列".into());
            let sel_op = self.draft_filter_op;
            let takes_val = filter_operator_takes_value(sel_op);
            let cols_for_menu = col_labels.clone();
            let this_ent_col = cx.entity().clone();
            let this_ent_op = cx.entity().clone();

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
                            Button::new("res-cf-logic")
                                .ghost()
                                .small()
                                .label(if col_filter_logic == FilterLogic::And {
                                    "逻辑: AND"
                                } else {
                                    "逻辑: OR"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let can_push =
                                        this.table_state.read(cx).delegate().can_pushdown();
                                    this.table_state.update(cx, |st, cx| {
                                        let next = match st.delegate().column_filter_logic {
                                            FilterLogic::And => FilterLogic::Or,
                                            FilterLogic::Or => FilterLogic::And,
                                        };
                                        st.delegate_mut().column_filter_logic = next;
                                        if !can_push {
                                            st.delegate_mut().rebuild_visible();
                                            st.refresh(cx);
                                        }
                                    });
                                    if can_push {
                                        this.trigger_pushdown(window, cx);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("res-cf-col-select")
                                .secondary()
                                .small()
                                .label(sel_col_name)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu = menu.min_w(px(160.0)).max_h(px(260.0)).scrollable(true);
                                    for (ix, name) in cols_for_menu.iter().enumerate() {
                                        let ent = this_ent_col.clone();
                                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                            move |_, _, cx| {
                                                ent.update(cx, |this, cx| {
                                                    this.draft_filter_col = ix;
                                                    cx.notify();
                                                });
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        )
                        .child(
                            Button::new("res-cf-op-select")
                                .secondary()
                                .small()
                                .label(filter_operator_label(sel_op))
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu = menu.min_w(px(150.0)).max_h(px(280.0)).scrollable(true);
                                    for &(op, lbl, _) in RESULT_FILTER_OPERATORS {
                                        let ent = this_ent_op.clone();
                                        menu = menu.item(PopupMenuItem::new(lbl).on_click(
                                            move |_, _, cx| {
                                                ent.update(cx, |this, cx| {
                                                    this.draft_filter_op = op;
                                                    cx.notify();
                                                });
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        )
                        .children(takes_val.then(|| {
                            div()
                                .w(px(180.0))
                                .child(Input::new(&self.draft_filter_val_input).small())
                        }))
                        .child(
                            Button::new("res-cf-add")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .label("添加条件")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.add_column_filter_rule(window, cx);
                                })),
                        )
                        .children((!col_filters.is_empty()).then(|| {
                            Button::new("res-cf-clear")
                                .ghost()
                                .small()
                                .label("清空全部")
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
                                    filter_operator_label(rule.operator),
                                    v
                                ),
                                None => format!(
                                    "{} {}",
                                    rule.column,
                                    filter_operator_label(rule.operator)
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
                                    Button::new(("res-cf-rm", ix))
                                        .ghost()
                                        .small()
                                        .compact()
                                        .icon(ComponentIconName::Close)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.remove_column_filter_rule(ix, window, cx);
                                        })),
                                )
                        })),
                );
            }
            row
        });

        // Cell long-text / JSON viewer modal
        let cell_viewer_overlay = self.cell_viewer.as_ref().map(|viewer| {
            let col_label = viewer.col_label.clone();
            let row_num = viewer.raw_row + 1;
            let raw_copy = viewer.raw_text.clone();
            let json_err = viewer.json_error.clone();
            let editor = viewer.editor.clone();
            let editor_copy = viewer.editor.clone();
            div()
                .id("res-cell-viewer-backdrop")
                .absolute()
                .inset_0()
                .track_focus(&self.cell_viewer_focus)
                .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                    this.cell_viewer = None;
                    cx.notify();
                }))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.cell_viewer = None;
                        cx.notify();
                    }
                }))
                .bg(tokens.overlay_scrim())
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.cell_viewer = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("res-cell-viewer-card")
                        .w(px(MODAL_FORM_WIDTH))
                        .h(px(460.0))
                        .rounded(ThemeTokens::radius_lg())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .shadow(tokens.popover_shadow())
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(px(SPACE_XL))
                                .py(px(SPACE_LG))
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Icon::new(IconName::Braces)
                                                .size(px(ICON_MD))
                                                .text_color(ThemeTokens::color(tokens.primary)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_LG))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!(
                                                    "单元格详情 — {col_label} (第 {row_num} 行)"
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(
                                            Button::new("res-cv-fmt-json")
                                                .ghost()
                                                .small()
                                                .icon(IconName::Sparkles)
                                                .label("格式化 JSON")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    if let Some(ref mut v) = this.cell_viewer {
                                                        let raw =
                                                            v.editor.read(cx).value().to_string();
                                                        match serde_json::from_str::<
                                                            serde_json::Value,
                                                        >(&raw)
                                                        .and_then(|val| {
                                                            serde_json::to_string_pretty(&val)
                                                        }) {
                                                            Ok(pretty) => {
                                                                v.json_error = None;
                                                                v.editor.update(cx, |st, cx| {
                                                                    st.set_value(
                                                                        pretty, window, cx,
                                                                    );
                                                                });
                                                            }
                                                            Err(e) => {
                                                                v.json_error = Some(format!(
                                                                    "非合法 JSON：{e}"
                                                                ));
                                                            }
                                                        }
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new("res-cv-close")
                                                .ghost()
                                                .small()
                                                .icon(ComponentIconName::Close)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cell_viewer = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .children(json_err.map(|e| {
                            div()
                                .px(px(SPACE_XL))
                                .py(px(SPACE_SM))
                                .bg(ThemeTokens::color_alpha(tokens.danger, 0.08))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(e)
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .p(px(SPACE_LG))
                                .child(
                                    Editor::new(&editor)
                                        .h_full()
                                        .bordered(true)
                                        .readonly(true)
                                        .gutter_style(
                                            GutterStyle::default()
                                                .with_line_number_color(ThemeTokens::color(
                                                    tokens.text_disabled,
                                                ))
                                                .with_active_line_number_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(SPACE_XL))
                                .py(px(SPACE_MD))
                                .border_t_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(SPACE_MD))
                                .child(
                                    Button::new("res-cv-copy-raw")
                                        .ghost()
                                        .icon(IconName::Copy)
                                        .label("复制原值")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                raw_copy.clone(),
                                            ));
                                        }),
                                )
                                .child(
                                    Button::new("res-cv-copy-formatted")
                                        .primary()
                                        .icon(IconName::Copy)
                                        .label("复制当前文本")
                                        .on_click(move |_, _, cx| {
                                            let txt = editor_copy.read(cx).value().to_string();
                                            cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                        }),
                                ),
                        ),
                )
        });

        let viewport_w: f32 = window.viewport_size().width.into();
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
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.editing_row.is_none()
                    || this.cell_viewer.is_some()
                    || this.conflict_modal.is_some()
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
                let text_entry_focused = this.filter_input.read(cx).focus_handle(cx).is_focused(window)
                    || this.editing_row.is_some()
                    || this
                        .draft_filter_val_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || this.cell_viewer.is_some()
                    || this.conflict_modal.is_some();
                if text_entry_focused || this.sub_tab != ResultSubTab::Grid {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                let modifier = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
                if modifier && key.eq_ignore_ascii_case("a") && !ev.keystroke.modifiers.shift {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.table_state.update(cx, |st, cx| {
                        st.delegate_mut().select_all_visible();
                        st.refresh(cx);
                    });
                    cx.notify();
                } else if modifier && key.eq_ignore_ascii_case("c") && !ev.keystroke.modifiers.shift {
                    let has_rows = !this
                        .table_state
                        .read(cx)
                        .delegate()
                        .selected_raw_rows
                        .is_empty();
                    if has_rows {
                        cx.stop_propagation();
                        window.prevent_default();
                        this.copy_selected_rows_tsv(cx);
                    } else if let Some((vis_r, tbl_c)) =
                        this.table_state.read(cx).delegate().active_cell
                        && tbl_c >= 1
                    {
                        let cell_txt = {
                            let del = this.table_state.read(cx).delegate();
                            del.visible_indices.get(vis_r).map(|&rr| {
                                let v = del.effective_cell(rr, tbl_c - 1);
                                if v.is_null() {
                                    "NULL".to_string()
                                } else {
                                    v.as_display_string()
                                }
                            })
                        };
                        if let Some(txt) = cell_txt {
                            cx.stop_propagation();
                            window.prevent_default();
                            cx.write_to_clipboard(ClipboardItem::new_string(txt));
                            this.app_state.update(cx, |s, cx| {
                                s.set_status(
                                    WorkspaceStatus {
                                        kind: StatusKind::Info,
                                        text: "已复制当前选中单元格".into(),
                                        detail: None,
                                    },
                                    cx,
                                );
                            });
                        }
                    }
                } else if key == "escape"
                    && !this
                        .table_state
                        .read(cx)
                        .delegate()
                        .selected_raw_rows
                        .is_empty()
                {
                    cx.stop_propagation();
                    this.clear_selected_rows(cx);
                }
            }))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.resizing_inspector {
                    let x: f32 = ev.position.x.into();
                    let next_w = (viewport_w - x).clamp(220.0, 520.0);
                    this.inspector_width = next_w;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing_inspector {
                        this.resizing_inspector = false;
                        cx.notify();
                    }
                }),
            )
            .child(tab_row)
            .children(col_filter_strip)
            .children(edit_strip)
            .children(error_strip)
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(content))
            .children(pagination_bar)
            .children(cell_viewer_overlay)
            .children(conflict_overlay)
    }
}

#[cfg(test)]
mod multi_result_tests {
    use super::*;
    use zql_core::ExtraResultSet;

    #[test]
    fn successful_inline_commit_rebases_only_the_sent_cells() {
        let mut baseline = vec![vec![CellValue::Int(1), CellValue::Null, CellValue::Null]];
        let mut visible = baseline.clone();
        let sent = HashMap::from([((0, 0), CellValue::Int(2)), ((0, 1), CellValue::Int(3))]);
        let mut pending = sent.clone();
        pending.insert((0, 0), CellValue::Int(4));
        pending.insert((0, 2), CellValue::Int(5));
        acknowledge_inline(&mut baseline, &mut visible, &mut pending, sent);
        assert_eq!(baseline, visible);
        assert_eq!(baseline[0], vec![CellValue::Int(2), CellValue::Int(3), CellValue::Null]);
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[&(0, 0)], CellValue::Int(4));
        assert_eq!(pending[&(0, 2)], CellValue::Int(5));
    }

    #[test]
    fn normalizes_generic_driver_result_set_placeholder_labels() {
        assert_eq!(normalize_result_set_label(Some("ResultSet #2".into())), None);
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
            }],
            rows: vec![vec![CellValue::Int(1)]],
            row_locators: Vec::new(),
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
                }],
                rows: vec![vec![CellValue::Float(99.5)], vec![CellValue::Float(12.0)]],
                affected_rows: 0,
                has_more: false,
            },
            ExtraResultSet {
                name: None,
                columns: Vec::new(),
                rows: Vec::new(),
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
            }],
            rows: vec![
                vec![CellValue::String("QS01-XLSX".into())],
                vec![CellValue::String("QS01-PDF".into())],
                vec![CellValue::String("QS02-CSV".into())],
                vec![CellValue::String("QS03-XML".into())],
            ],
            row_locators: Vec::new(),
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
}
