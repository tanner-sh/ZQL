use crate::{
    editable_table::{
        ConflictModalState, EditableTableEvent, EditableTableView, SMALL_IMPORT_STAGE_LIMIT_BYTES,
        StagedSnapshot, parse_small_csv_for_staging, parse_small_json_for_staging,
        parse_typed_cell_input, render_conflict_resolution_modal_for,
    },
    i18n::{
        CommonMsg, TableWorkspaceMsg,
        object_detail::format_structure_tab_title,
        table_workspace::{
            format_badge_delete_count, format_badge_insert_count, format_badge_modify_count,
            format_badge_pending_delete_count, format_badge_total_sql, format_badge_update_count,
            format_commit_count, format_commit_error_source, format_commit_refresh_failed,
            format_committed_status, format_count_recalc_label, format_discard_prompt_title,
            format_dock_filter_count, format_export_download_success,
            format_export_download_truncated, format_export_modal_title, format_export_success,
            format_export_truncated, format_filter_invalid_val, format_filter_unknown_col,
            format_filtered_count_recalc_label, format_filtered_rows_status,
            format_import_file_too_large, format_import_modal_title, format_import_preview_ok,
            format_import_staged_status, format_import_stream_done_with_skipped,
            format_loaded_page_status, format_page_size_label, format_page_summary,
            format_prod_commit_action, format_prod_commit_detail, format_prod_count_action,
            format_prod_count_detail, format_prod_export_action, format_prod_export_detail,
            format_prod_import_action, format_prod_import_detail, format_short_filter_count,
            format_table_data_error_source, format_total_rows_status,
            format_validation_blocked_status,
        },
    },
    query_builder::TableQueryBuilderDrawer,
    runtime::{ensure_production_confirmation, request_confirmation, update_weak},
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
        switch::Switch,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;
use zql_client::{
    ExportOutcome, ExportTarget, FilePickOptions, PickedFile, PlatformBridge, SaveOutcome,
    WorkbenchClient,
};
use zql_core::{
    CellValue, ColumnInfo, DataEditConflictDetail, DataPreviewResponse, DbType, ErrorCode,
    ExportFormat, FilterLogic, FilterOperator, ImportConflictMode, ImportFormat, ImportRequest,
    SqlExecuteRequest, StatusKind, TableDataRequest, TableExportRequest, TableFilterRule,
    TableQuery, WorkspaceStatus, ZqlError, ZqlResult, i18n::Locale,
    sql_export::quote_sql_identifier_for_db,
};
use zql_ui_shell::{
    AppState, BADGE_HEIGHT, CONTROL_SM, ConfirmationPrompt, DockBadgeTone, DocumentTab,
    DocumentTabId, ErrorBanner, ExportModalSpec, FONT_SM, HeaderDockAction, HeaderDockState,
    ICON_XS, MODAL_FORM_WIDTH, MODAL_WIDE_WIDTH, ModalShell, PanelLoading, PlainSelectItem,
    ROW_GRID, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    WIDE_DOCK_BREAKPOINT, WorkbenchEvent, active_mono_font, elapsed_accent, form_row, hairline_v,
    inline_feedback_banner, kbd_chip, labeled_field, render_export_modal_for,
    shortcuts::{CloseModal, SaveActiveTab, TableRedo, TableUndo},
    stale_content_overlay, status_dot, styled_form_select, tinted_badge, workspace_footer_bar,
    workspace_toolbar, zql_icon_button, zql_tool_button,
};

pub const PAGE_SIZE_OPTIONS: &[usize] = &[50, 100, 200, 500];
/// Hard upper bound (100 MiB) on local files loaded into memory by the interactive table import modal (P2-05).
pub const MAX_IMPORT_FILE_BYTES: u64 = 100 * 1024 * 1024;

pub const ALL_EXPORT_FORMATS: &[(ExportFormat, &str)] = &[
    (ExportFormat::Csv, "CSV (.csv)"),
    (ExportFormat::Json, "JSON (.json)"),
    (ExportFormat::Sql, "SQL INSERT (.sql)"),
    (ExportFormat::Xml, "XML (.xml)"),
    (ExportFormat::Markdown, "Markdown (.md)"),
    (ExportFormat::Xlsx, "Excel (.xlsx)"),
];

pub const ALL_IMPORT_FORMATS: &[(ImportFormat, &str)] = &[
    (ImportFormat::Csv, "CSV"),
    (ImportFormat::Xlsx, "Excel (.xlsx)"),
    (ImportFormat::Json, "JSON"),
    (ImportFormat::Sql, "SQL (.sql)"),
];

pub const ALL_IMPORT_CONFLICT_MODES: &[ImportConflictMode] = &[
    ImportConflictMode::Insert,
    ImportConflictMode::Skip,
    ImportConflictMode::Upsert,
];

fn import_format_items() -> Vec<PlainSelectItem<ImportFormat>> {
    ALL_IMPORT_FORMATS
        .iter()
        .map(|&(format, label)| PlainSelectItem::new(format, label))
        .collect()
}

fn import_format_index(format: ImportFormat) -> usize {
    ALL_IMPORT_FORMATS
        .iter()
        .position(|&(f, _)| f == format)
        .unwrap_or(0)
}

fn import_format_from_extension(ext: Option<&str>) -> Option<ImportFormat> {
    match ext.map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("csv") => Some(ImportFormat::Csv),
        Some("xlsx") | Some("xls") => Some(ImportFormat::Xlsx),
        Some("json") => Some(ImportFormat::Json),
        Some("sql") => Some(ImportFormat::Sql),
        _ => None,
    }
}

fn import_conflict_mode_label(mode: ImportConflictMode, locale: Locale) -> &'static str {
    match mode {
        ImportConflictMode::Insert => TableWorkspaceMsg::ImportConflictInsert.get(locale),
        ImportConflictMode::Skip => TableWorkspaceMsg::ImportConflictSkip.get(locale),
        ImportConflictMode::Upsert => TableWorkspaceMsg::ImportConflictUpsert.get(locale),
    }
}

fn import_conflict_mode_items(locale: Locale) -> Vec<PlainSelectItem<ImportConflictMode>> {
    ALL_IMPORT_CONFLICT_MODES
        .iter()
        .map(|&mode| PlainSelectItem::new(mode, import_conflict_mode_label(mode, locale)))
        .collect()
}

fn import_conflict_mode_index(mode: ImportConflictMode) -> usize {
    ALL_IMPORT_CONFLICT_MODES
        .iter()
        .position(|&m| m == mode)
        .unwrap_or(0)
}

type PendingQueryMap = HashMap<(i64, String, String), TableQuery>;

/// Pending FK navigation queries keyed by `(connection_id, schema, table_lowercase)` so opening
/// a `DocumentTabId::TableData` tab from FK navigation automatically applies the target filter.
static PENDING_FK_QUERIES: OnceLock<Mutex<PendingQueryMap>> = OnceLock::new();

pub fn stash_pending_table_query(
    connection_id: i64,
    schema: Option<&str>,
    table: &str,
    query: TableQuery,
) {
    let map = PENDING_FK_QUERIES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        guard.insert(
            (
                connection_id,
                schema.unwrap_or("").to_lowercase(),
                table.to_lowercase(),
            ),
            query,
        );
    }
}

pub fn take_pending_table_query(
    connection_id: i64,
    schema: Option<&str>,
    table: &str,
) -> Option<TableQuery> {
    let map = PENDING_FK_QUERIES.get_or_init(|| Mutex::new(HashMap::new()));
    map.lock().ok().and_then(|mut guard| {
        guard.remove(&(
            connection_id,
            schema.unwrap_or("").to_lowercase(),
            table.to_lowercase(),
        ))
    })
}

struct ConflictCandidate {
    row_idx: usize,
    row_locator: String,
    is_delete: bool,
    columns: Vec<String>,
    original: HashMap<String, CellValue>,
    mine: HashMap<String, CellValue>,
}

/// Returns true when the live DB row was deleted or any column value differs from `original`.
pub fn is_row_conflicting(
    original: &HashMap<String, CellValue>,
    latest: Option<&HashMap<String, CellValue>>,
) -> bool {
    let Some(latest_map) = latest else {
        return true;
    };
    original.iter().any(|(col, orig_val)| {
        let latest_val = latest_map.get(col).unwrap_or(&CellValue::Null);
        orig_val != latest_val
    })
}

/// Resolve the exact conflicting row locator from a structured `409 DATA_EDIT_CONFLICT` detail:
/// prefers `key_token` directly, falling back to mapping `change_index` across
/// `inserts` -> `updates` -> `deletes`.
pub fn resolve_conflict_locator(
    inserts_len: usize,
    update_locators: &[String],
    delete_locators: &[String],
    detail: Option<&DataEditConflictDetail>,
) -> Option<String> {
    let detail = detail?;
    if let Some(tok) = detail
        .key_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(tok.to_string());
    }
    let idx = detail.change_index?;
    if idx < inserts_len {
        return None;
    }
    let after_inserts = idx - inserts_len;
    if after_inserts < update_locators.len() {
        return Some(update_locators[after_inserts].clone());
    }
    let del_idx = after_inserts - update_locators.len();
    delete_locators.get(del_idx).cloned()
}

struct PageRequest {
    query: TableQuery,
    page_size: usize,
    cursor: Option<String>,
    page_index: usize,
}

fn can_stage_import(format: ImportFormat, conflict: ImportConflictMode) -> bool {
    conflict == ImportConflictMode::Insert
        && matches!(format, ImportFormat::Csv | ImportFormat::Json)
}

struct CommitPreviewModalState {
    snapshot: StagedSnapshot,
    preview: DataPreviewResponse,
    editor: Entity<EditorState>,
    committing: bool,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ExportFormatSelectItem {
    format: ExportFormat,
    label: &'static str,
}

impl ExportFormatSelectItem {
    fn all() -> Vec<Self> {
        ALL_EXPORT_FORMATS
            .iter()
            .map(|&(format, label)| Self { format, label })
            .collect()
    }

    fn index_of(format: ExportFormat) -> usize {
        ALL_EXPORT_FORMATS
            .iter()
            .position(|&(f, _)| f == format)
            .unwrap_or(0)
    }
}

impl SearchableListItem for ExportFormatSelectItem {
    type Value = ExportFormat;

    fn title(&self) -> SharedString {
        SharedString::from(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.format
    }
}

struct ExportModalState {
    format: ExportFormat,
    format_select: Entity<SelectState<SearchableVec<ExportFormatSelectItem>>>,
    csv_bom: bool,
    max_rows_input: Entity<InputState>,
    exporting: bool,
    status_message: Option<String>,
    error: Option<String>,
    _format_sub: Subscription,
}

fn is_unquoted_numeric_literal(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    let body = t.strip_prefix('-').unwrap_or(t);
    if body.is_empty() {
        return false;
    }
    let (int_part, frac_part) = match body.split_once('.') {
        Some((a, b)) => {
            if b.is_empty() || !b.bytes().all(|ch| ch.is_ascii_digit()) {
                return false;
            }
            (a, Some(b))
        }
        None => (body, None),
    };
    if int_part.is_empty() || !int_part.bytes().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    if int_part.len() > 1 && int_part.starts_with('0') {
        return false;
    }
    let _ = frac_part;
    t.parse::<f64>().is_ok_and(|f| f.is_finite())
}

/// Strictly parse optional export `max_rows`: empty -> `Ok(None)`, positive integer -> `Ok(Some(n))`,
/// invalid/zero/negative text -> explicit `Err` (P2-05).
pub fn parse_export_max_rows(raw: &str, locale: Locale) -> Result<Option<usize>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<usize>() {
        Ok(n) if n >= 1 => Ok(Some(n)),
        _ => Err(TableWorkspaceMsg::ErrExportMaxRowsInvalid
            .get(locale)
            .into()),
    }
}

fn dialect_cast_to_text_expr(db_type: DbType, quoted_col: &str) -> String {
    match db_type {
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
            format!("CAST({quoted_col} AS CHAR)")
        }
        DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle => {
            format!("TO_CHAR({quoted_col})")
        }
        DbType::SqlServer => format!("CAST({quoted_col} AS NVARCHAR(MAX))"),
        DbType::ClickHouse => format!("toString({quoted_col})"),
        _ => format!("CAST({quoted_col} AS TEXT)"),
    }
}

fn dialect_like_escape(db_type: DbType) -> (char, &'static str) {
    match db_type {
        DbType::ClickHouse => ('\\', ""),
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => ('!', " ESCAPE '!'"),
        _ => ('\\', " ESCAPE '\\'"),
    }
}

fn escape_like_pattern(db_type: DbType, raw: &str) -> String {
    let (esc, _) = dialect_like_escape(db_type);
    let escape_brackets = db_type == DbType::SqlServer;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch == esc || ch == '%' || ch == '_' || (escape_brackets && ch == '[') {
            out.push(esc);
        }
        out.push(ch);
    }
    out
}

/// Build a dialect-aware parameterized `SELECT COUNT(*) FROM ... WHERE ...` query carrying all
/// active `TableQuery.filters` so `run_on_demand_count` respects active filters (P2-04 / P-11).
pub fn build_filtered_count_sql(
    db_type: DbType,
    schema: Option<&str>,
    table: &str,
    query: &TableQuery,
    columns: &[ColumnInfo],
    locale: Locale,
) -> ZqlResult<(String, HashMap<String, CellValue>)> {
    let qualified = match schema.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sc) => format!(
            "{}.{}",
            quote_sql_identifier_for_db(Some(db_type), sc),
            quote_sql_identifier_for_db(Some(db_type), table)
        ),
        None => quote_sql_identifier_for_db(Some(db_type), table),
    };
    if query.filters.is_empty() {
        return Ok((format!("SELECT COUNT(*) FROM {qualified}"), HashMap::new()));
    }

    let empty_is_null = db_type.is_oracle_family();
    let (_, like_escape_clause) = dialect_like_escape(db_type);
    let mut params: HashMap<String, CellValue> = HashMap::new();
    let mut next_param = |val: CellValue| -> String {
        let name = format!("p_{}", params.len());
        params.insert(name.clone(), val);
        format!(":{name}")
    };

    let parse_filter_typed =
        |col_opt: Option<&ColumnInfo>, col_name: &str, raw: &str| -> ZqlResult<Option<CellValue>> {
            let Some(col) = col_opt else {
                return Ok(None);
            };
            let ty = col.type_name.trim().to_ascii_uppercase();
            let base = ty.split('(').next().unwrap_or(&ty).trim();
            let is_typed =
                (base.contains("INT") && !base.contains("POINT") && !base.contains("INTERVAL"))
                    || base.contains("SERIAL")
                    || base.contains("FLOAT")
                    || base.contains("DOUBLE")
                    || base.contains("REAL")
                    || base.contains("DECIMAL")
                    || base.contains("NUMERIC")
                    || matches!(
                        base,
                        "DEC" | "FIXED" | "NUMBER" | "MONEY" | "SMALLMONEY" | "BIT" | "DATE"
                    )
                    || base.contains("BOOL")
                    || base.starts_with("DATETIME")
                    || base.starts_with("TIMESTAMP");
            if is_typed {
                if raw.trim().is_empty() {
                    return Ok(None);
                }
                let mut nullable_col = col.clone();
                nullable_col.nullable = true;
                return parse_typed_cell_input(raw, &nullable_col, db_type, false)
                    .map(Some)
                    .map_err(|_| {
                        ZqlError::bad_request(format_filter_invalid_val(col_name, raw, locale))
                    });
            }
            let is_textual = base.contains("CHAR")
                || base.contains("TEXT")
                || base.contains("CLOB")
                || base.contains("STRING");
            if is_textual {
                return Ok(Some(CellValue::from_string(raw)));
            }
            // Exotic / non-text types (INTERVAL, POINT, UUID, JSONB, INET, etc.) fall back to CAST(... AS TEXT)
            Ok(None)
        };

    let mut clauses = Vec::with_capacity(query.filters.len());
    for rule in &query.filters {
        let raw_col = rule.column.trim();
        if raw_col.is_empty() {
            return Err(ZqlError::bad_request(
                TableWorkspaceMsg::ErrFilterEmptyColumn.get(locale),
            ));
        }
        let col_opt = columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(raw_col));
        if !columns.is_empty() && col_opt.is_none() {
            return Err(ZqlError::bad_request(format_filter_unknown_col(
                raw_col, locale,
            )));
        }
        let canonical_col = col_opt.map(|c| c.name.as_str()).unwrap_or(raw_col);
        let col_q = quote_sql_identifier_for_db(Some(db_type), canonical_col);
        let text_expr = dialect_cast_to_text_expr(db_type, &col_q);
        let lower_expr = format!("LOWER({text_expr})");
        let is_strict_non_text = col_opt
            .is_some_and(|c| !crate::editable_table::supports_empty_string_value(&c.type_name));
        let val = rule.value.as_deref().unwrap_or("");

        let clause = match rule.operator {
            FilterOperator::IsNull => {
                if empty_is_null || is_strict_non_text {
                    format!("{col_q} IS NULL")
                } else {
                    format!("({col_q} IS NULL OR {text_expr} = '')")
                }
            }
            FilterOperator::IsNotNull => {
                if empty_is_null || is_strict_non_text {
                    format!("{col_q} IS NOT NULL")
                } else {
                    format!("({col_q} IS NOT NULL AND {text_expr} <> '')")
                }
            }
            FilterOperator::Contains => {
                let pat = format!("%{}%", escape_like_pattern(db_type, &val.to_lowercase()));
                let p = next_param(CellValue::from_string(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::NotContains => {
                let pat = format!("%{}%", escape_like_pattern(db_type, &val.to_lowercase()));
                let p = next_param(CellValue::from_string(pat));
                format!("({col_q} IS NULL OR {lower_expr} NOT LIKE {p}{like_escape_clause})")
            }
            FilterOperator::StartsWith => {
                let pat = format!("{}%", escape_like_pattern(db_type, &val.to_lowercase()));
                let p = next_param(CellValue::from_string(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::EndsWith => {
                let pat = format!("%{}", escape_like_pattern(db_type, &val.to_lowercase()));
                let p = next_param(CellValue::from_string(pat));
                format!("{lower_expr} LIKE {p}{like_escape_clause}")
            }
            FilterOperator::Eq => {
                if let Some(typed) = parse_filter_typed(col_opt, canonical_col, val)? {
                    let p = next_param(typed);
                    format!("{col_q} = {p}")
                } else {
                    let p = next_param(CellValue::from_string(val));
                    format!("{text_expr} = {p}")
                }
            }
            FilterOperator::Ne => {
                if let Some(typed) = parse_filter_typed(col_opt, canonical_col, val)? {
                    let p = next_param(typed);
                    format!("({col_q} IS NULL OR {col_q} <> {p})")
                } else {
                    let p = next_param(CellValue::from_string(val));
                    format!("({col_q} IS NULL OR {text_expr} <> {p})")
                }
            }
            FilterOperator::Gt => {
                if let Some(typed) = parse_filter_typed(col_opt, canonical_col, val)? {
                    let p = next_param(typed);
                    format!("{col_q} > {p}")
                } else {
                    let p = next_param(CellValue::from_string(val));
                    format!("{text_expr} > {p}")
                }
            }
            FilterOperator::Gte => {
                if let Some(typed) = parse_filter_typed(col_opt, canonical_col, val)? {
                    let p = next_param(typed);
                    format!("{col_q} >= {p}")
                } else {
                    let p = next_param(CellValue::from_string(val));
                    format!("{text_expr} >= {p}")
                }
            }
            FilterOperator::Lt => {
                if let Some(typed) = parse_filter_typed(col_opt, canonical_col, val)? {
                    let p = next_param(typed);
                    format!("{col_q} < {p}")
                } else {
                    let p = next_param(CellValue::from_string(val));
                    format!("{text_expr} < {p}")
                }
            }
            FilterOperator::Lte => {
                if let Some(typed) = parse_filter_typed(col_opt, canonical_col, val)? {
                    let p = next_param(typed);
                    format!("{col_q} <= {p}")
                } else {
                    let p = next_param(CellValue::from_string(val));
                    format!("{text_expr} <= {p}")
                }
            }
            FilterOperator::Between => {
                let v2 = rule.second_value.as_deref().unwrap_or("");
                let t1 = parse_filter_typed(col_opt, canonical_col, val)?;
                let t2 = parse_filter_typed(col_opt, canonical_col, v2)?;
                match (t1, t2) {
                    (Some(b1), Some(b2)) => {
                        let p1 = next_param(b1);
                        let p2 = next_param(b2);
                        format!("{col_q} BETWEEN {p1} AND {p2}")
                    }
                    _ => {
                        let p1 = next_param(CellValue::from_string(val));
                        let p2 = next_param(CellValue::from_string(v2));
                        format!("{text_expr} BETWEEN {p1} AND {p2}")
                    }
                }
            }
            FilterOperator::In => {
                let items: Vec<&str> = if !rule.values.is_empty() {
                    rule.values.iter().map(String::as_str).collect()
                } else {
                    val.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect()
                };
                if items.is_empty() {
                    return Err(ZqlError::bad_request(format_filter_invalid_val(
                        canonical_col,
                        val,
                        locale,
                    )));
                }
                let mut typed_items = Vec::with_capacity(items.len());
                let mut all_typed = true;
                for item in &items {
                    match parse_filter_typed(col_opt, canonical_col, item)? {
                        Some(tv) => typed_items.push(tv),
                        None => {
                            all_typed = false;
                            break;
                        }
                    }
                }
                if all_typed {
                    let ps: Vec<String> = typed_items.into_iter().map(&mut next_param).collect();
                    format!("{col_q} IN ({})", ps.join(", "))
                } else {
                    let ps: Vec<String> = items
                        .into_iter()
                        .map(|item| next_param(CellValue::from_string(item)))
                        .collect();
                    format!("{text_expr} IN ({})", ps.join(", "))
                }
            }
        };
        clauses.push(clause);
    }

    let joiner = match query.filter_logic {
        FilterLogic::And => " AND ",
        FilterLogic::Or => " OR ",
    };
    Ok((
        format!(
            "SELECT COUNT(*) FROM {qualified} WHERE {}",
            clauses.join(joiner)
        ),
        params,
    ))
}

fn filter_rule_syntax_parts(rule: &TableFilterRule) -> (&'static str, Option<(String, bool)>) {
    let op_str = match rule.operator {
        FilterOperator::Eq => "=",
        FilterOperator::Ne => "!=",
        FilterOperator::Contains => "LIKE",
        FilterOperator::NotContains => "NOT LIKE",
        FilterOperator::StartsWith => "PREFIX",
        FilterOperator::EndsWith => "SUFFIX",
        FilterOperator::Gt => ">",
        FilterOperator::Gte => ">=",
        FilterOperator::Lt => "<",
        FilterOperator::Lte => "<=",
        FilterOperator::Between => "BETWEEN",
        FilterOperator::In => "IN",
        FilterOperator::IsNull => "IS NULL",
        FilterOperator::IsNotNull => "IS NOT NULL",
    };
    let literal = match rule.operator {
        FilterOperator::IsNull | FilterOperator::IsNotNull => None,
        FilterOperator::Between => {
            let a = rule.value.as_deref().unwrap_or("");
            let b = rule.second_value.as_deref().unwrap_or("");
            let both_num = is_unquoted_numeric_literal(a) && is_unquoted_numeric_literal(b);
            if both_num {
                Some((format!("{a} .. {b}"), true))
            } else {
                Some((format!("'{a}' .. '{b}'"), false))
            }
        }
        FilterOperator::In => {
            let all_num = !rule.values.is_empty()
                && rule.values.iter().all(|v| is_unquoted_numeric_literal(v));
            Some((format!("({})", rule.values.join(", ")), all_num))
        }
        _ => rule.value.as_deref().map(|v| {
            if is_unquoted_numeric_literal(v) {
                (v.trim().to_string(), true)
            } else {
                (format!("'{v}'"), false)
            }
        }),
    };
    (op_str, literal)
}

enum ImportSource {
    LocalPath(PathBuf),
    PickedBytes { file_name: String, bytes: Vec<u8> },
    Inline(Vec<u8>),
}

async fn load_import_source_with_limit(
    source: ImportSource,
    platform: &dyn PlatformBridge,
    max_bytes: u64,
    locale: Locale,
) -> zql_core::ZqlResult<Vec<u8>> {
    let limit_mb = max_bytes.div_ceil(1024 * 1024).max(1);
    match source {
        ImportSource::Inline(bytes) => {
            if bytes.len() as u64 > max_bytes {
                let size_mb = (bytes.len() as u64).div_ceil(1024 * 1024).max(1);
                return Err(zql_core::ZqlError::bad_request(
                    format_import_file_too_large("<inline>", size_mb, limit_mb, locale),
                ));
            }
            Ok(bytes)
        }
        ImportSource::PickedBytes { file_name, bytes } => {
            if bytes.len() as u64 > max_bytes {
                let size_mb = (bytes.len() as u64).div_ceil(1024 * 1024).max(1);
                return Err(zql_core::ZqlError::bad_request(
                    format_import_file_too_large(&file_name, size_mb, limit_mb, locale),
                ));
            }
            Ok(bytes)
        }
        ImportSource::LocalPath(path) => {
            let buf = platform.read_file_bytes(path.clone(), max_bytes).await?;
            if buf.len() as u64 > max_bytes {
                let size_mb = (buf.len() as u64).div_ceil(1024 * 1024).max(1);
                return Err(zql_core::ZqlError::bad_request(
                    format_import_file_too_large(
                        &path.display().to_string(),
                        size_mb,
                        limit_mb,
                        locale,
                    ),
                ));
            }
            Ok(buf)
        }
    }
}

async fn load_import_source(
    source: ImportSource,
    platform: &dyn PlatformBridge,
    locale: Locale,
) -> zql_core::ZqlResult<Vec<u8>> {
    load_import_source_with_limit(source, platform, MAX_IMPORT_FILE_BYTES, locale).await
}

struct ImportModalState {
    format: ImportFormat,
    format_select: Entity<SelectState<SearchableVec<PlainSelectItem<ImportFormat>>>>,
    conflict_mode: ImportConflictMode,
    conflict_select: Entity<SelectState<SearchableVec<PlainSelectItem<ImportConflictMode>>>>,
    stage_small_locally: bool,
    picked_file: Option<PickedFile>,
    file_path_input: Entity<InputState>,
    inline_text_editor: Entity<EditorState>,
    preview_statements: Vec<String>,
    previewing: bool,
    preview_revision: u64,
    importing: bool,
    status_message: Option<String>,
    error: Option<String>,
    _format_sub: Subscription,
    _conflict_sub: Subscription,
    _file_input_sub: Subscription,
}

/// Full Table Data Workspace: cursor pagination, on-demand `COUNT(*)`, uneditable protection,
/// virtualized `EditableTableView`, `TableQueryBuilderDrawer`, `Cmd/Ctrl+S` SQL preview & commit,
/// optimistic conflict resolution modal, 6-format export modal, and staged/streamed import modal.
pub struct TableWorkspaceView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    instance_id: String,
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    focus_handle: FocusHandle,
    modal_focus: FocusHandle,

    editable_table: Entity<EditableTableView>,
    query_builder: Entity<TableQueryBuilderDrawer>,

    page_size: usize,
    page_index: usize,
    current_cursor: Option<String>,
    prev_cursor: Option<String>,
    next_cursor: Option<String>,
    has_more: bool,
    elapsed_ms: u64,
    query: TableQuery,

    loading: bool,
    page_revision: u64,
    load_error: Option<String>,

    counting_rows: bool,
    count_generation: u64,
    count_is_filtered: bool,
    exact_row_count: Option<i64>,
    row_count_error: Option<String>,

    previewing_commit: bool,
    commit_modal: Option<CommitPreviewModalState>,
    conflict_modal: Option<ConflictModalState>,
    export_modal: Option<ExportModalState>,
    import_modal: Option<ImportModalState>,

    _subs: Vec<Subscription>,
}

impl TableWorkspaceView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        table_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_query =
            take_pending_table_query(connection_id, schema_name.as_deref(), &table_name)
                .unwrap_or_default();
        Self::new_with_query(
            client,
            app_state,
            connection_id,
            schema_name,
            table_name,
            initial_query,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_query(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        table_name: String,
        initial_query: TableQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let modal_focus = cx.focus_handle();
        let editable_table = cx.new(|cx| EditableTableView::new(app_state.clone(), window, cx));
        let query_builder = cx.new(|cx| {
            let mut drawer = TableQueryBuilderDrawer::new(app_state.clone());
            drawer.ensure_app_state_observed(cx);
            drawer
        });

        let weak_self = cx.entity().downgrade();
        let weak_for_close = weak_self.clone();
        query_builder.update(cx, |drawer, _| {
            drawer.set_callbacks(
                Arc::new(move |new_query, window, cx| {
                    let _ = weak_self.update(cx, |this, cx| {
                        this.apply_query(new_query, window, cx);
                    });
                }),
                Arc::new(move |_, cx| {
                    let _ = weak_for_close.update(cx, |_, cx| cx.notify());
                }),
            );
        });

        let sub_table = cx.subscribe_in(
            &editable_table,
            window,
            |this, _, ev: &EditableTableEvent, window, cx| match ev {
                EditableTableEvent::StagedChanged => {
                    this.sync_dirty_flag(cx);
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                EditableTableEvent::SortChanged(sorts) => {
                    let mut q = this.query.clone();
                    q.sorts = sorts.clone();
                    this.apply_query(q, window, cx);
                }
                EditableTableEvent::FilterByValue { column, value } => {
                    let mut q = this.query.clone();
                    let rule = if value.is_null() {
                        TableFilterRule {
                            column: column.clone(),
                            operator: FilterOperator::IsNull,
                            value: None,
                            second_value: None,
                            values: Vec::new(),
                        }
                    } else {
                        TableFilterRule {
                            column: column.clone(),
                            operator: FilterOperator::Eq,
                            value: Some(value.as_display_string()),
                            second_value: None,
                            values: Vec::new(),
                        }
                    };
                    q.filters.push(rule);
                    this.apply_query(q, window, cx);
                }
                EditableTableEvent::NavigateForeignKey {
                    schema,
                    table,
                    query,
                } => {
                    this.open_fk_target_tab(schema.clone(), table.clone(), query.clone(), cx);
                }
                EditableTableEvent::StatusNotice(msg) => {
                    this.set_status(StatusKind::Success, msg.clone(), cx);
                }
            },
        );

        let sub_app = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(id) if *id == this.tab_id() => {
                    this.sync_header_dock(cx);
                    if let Some(q) = take_pending_table_query(
                        this.connection_id,
                        this.schema_name.as_deref(),
                        &this.table_name,
                    ) {
                        this.apply_query(q, window, cx);
                    }
                }
                WorkbenchEvent::CloseTab(id) if *id == this.tab_id() => {
                    let prefix = format!("table-ws:{}:", this.instance_id);
                    this.app_state.update(cx, |s, _| {
                        s.clear_local_modals_with_prefix(&prefix);
                    });
                    this.editable_table
                        .update(cx, |et, cx| et.clear_local_modal_guards(cx));
                    this.query_builder
                        .update(cx, |qb, cx| qb.clear_local_modal_guard(cx));
                }
                WorkbenchEvent::LanguageChanged(locale) => {
                    if let Some(ref modal) = this.export_modal {
                        modal.max_rows_input.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                TableWorkspaceMsg::ExportMaxRowsPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                    }
                    if let Some(ref modal) = this.import_modal {
                        let cur_format = modal.format;
                        let cur_conflict = modal.conflict_mode;
                        modal.format_select.update(cx, |sel, cx| {
                            sel.set_items(SearchableVec::new(import_format_items()), window, cx);
                            sel.set_selected_value(&cur_format, window, cx);
                        });
                        modal.conflict_select.update(cx, |sel, cx| {
                            sel.set_items(
                                SearchableVec::new(import_conflict_mode_items(*locale)),
                                window,
                                cx,
                            );
                            sel.set_selected_value(&cur_conflict, window, cx);
                        });
                        let file_ph = if this
                            .app_state
                            .read(cx)
                            .platform()
                            .capabilities()
                            .local_filesystem
                        {
                            TableWorkspaceMsg::ImportPathPlaceholder.get(*locale)
                        } else {
                            TableWorkspaceMsg::ImportWebFilePlaceholder.get(*locale)
                        };
                        modal.file_path_input.update(cx, |inp, cx| {
                            inp.set_placeholder(file_ph, window, cx);
                        });
                    }
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id)
                    if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id()) =>
                {
                    if this.commit_modal.is_some() || this.conflict_modal.is_some() {
                        return;
                    }
                    match action_id.as_str() {
                        "table.filter" => this.open_query_builder(window, cx),
                        "table.export" => this.open_export_modal(window, cx),
                        "table.refresh" => {
                            let cur = this.current_cursor.clone();
                            let idx = this.page_index;
                            this.load_page(cur, idx, window, cx);
                        }
                        "table.insert" => {
                            this.editable_table
                                .update(cx, |et, cx| et.insert_blank_row(cx));
                        }
                        "table.import" => this.open_import_modal(window, cx),
                        "table.structure" => this.open_object_detail_tab(cx),
                        "table.undo" => {
                            this.editable_table.update(cx, |et, cx| et.undo(cx));
                        }
                        "table.redo" => {
                            this.editable_table.update(cx, |et, cx| et.redo(cx));
                        }
                        "table.rollback" => {
                            this.editable_table.update(cx, |et, cx| et.discard_all(cx));
                        }
                        "table.commit" => this.open_commit_preview(window, cx),
                        _ => {}
                    }
                }
                _ => {}
            },
        );

        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());

        let mut view = Self {
            client,
            app_state,
            instance_id: Uuid::new_v4().simple().to_string(),
            connection_id,
            schema_name,
            table_name,
            focus_handle,
            modal_focus,
            editable_table,
            query_builder,
            page_size: 100,
            page_index: 1,
            current_cursor: None,
            prev_cursor: None,
            next_cursor: None,
            has_more: false,
            elapsed_ms: 0,
            query: initial_query,
            loading: false,
            page_revision: 0,
            load_error: None,
            counting_rows: false,
            count_generation: 0,
            count_is_filtered: false,
            exact_row_count: None,
            row_count_error: None,
            previewing_commit: false,
            commit_modal: None,
            conflict_modal: None,
            export_modal: None,
            import_modal: None,
            _subs: vec![sub_table, sub_app, sub_app_state],
        };
        view.sync_header_dock(cx);
        view.load_page(None, 1, window, cx);
        view
    }

    fn tab_id(&self) -> DocumentTabId {
        DocumentTabId::TableData {
            connection_id: self.connection_id,
            schema: self.schema_name.clone(),
            table: self.table_name.clone(),
        }
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        let locale = {
            let state = self.app_state.read(cx);
            if state.active_tab_id.as_ref() != Some(&self.tab_id()) {
                return;
            }
            state.locale()
        };
        let (editable, (ins_cnt, upd_cnt, del_cnt), can_undo, can_redo) =
            self.editable_table.read(cx).with_store(cx, |s| {
                (s.editable, s.pending_counts(), s.can_undo(), s.can_redo())
            });
        let total_changes = ins_cnt + upd_cnt + del_cnt;
        let query_rules = self.query.rule_count();

        let mut actions = vec![
            HeaderDockAction {
                id: "table.filter".into(),
                label: if query_rules > 0 {
                    format_dock_filter_count(query_rules, locale)
                } else {
                    TableWorkspaceMsg::DockFilter.get(locale).into()
                },
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "table.export".into(),
                label: TableWorkspaceMsg::ActionExport.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "table.refresh".into(),
                label: TableWorkspaceMsg::DockRefresh.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.loading,
            },
        ];
        if editable {
            actions.push(HeaderDockAction {
                id: "table.insert".into(),
                label: TableWorkspaceMsg::ActionAddRow.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
            actions.push(HeaderDockAction {
                id: "table.import".into(),
                label: TableWorkspaceMsg::ActionImport.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        actions.push(HeaderDockAction {
            id: "table.structure".into(),
            label: TableWorkspaceMsg::ActionStructure.get(locale).into(),
            shortcut: None,
            primary: false,
            danger: false,
            disabled: false,
        });
        if can_undo || can_redo {
            actions.push(HeaderDockAction {
                id: "table.undo".into(),
                label: TableWorkspaceMsg::ActionUndo.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: !can_undo,
            });
            actions.push(HeaderDockAction {
                id: "table.redo".into(),
                label: TableWorkspaceMsg::ActionRedo.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: !can_redo,
            });
        }
        if total_changes > 0 {
            actions.push(HeaderDockAction {
                id: "table.rollback".into(),
                label: TableWorkspaceMsg::ActionDiscardAll.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
            actions.push(HeaderDockAction {
                id: "table.commit".into(),
                label: format_commit_count(total_changes, locale),
                shortcut: Some("⌘S".into()),
                primary: true,
                danger: false,
                disabled: !editable || self.previewing_commit,
            });
        }

        let (badge_text, badge_tone) = if !editable && !self.loading {
            (
                Some(TableWorkspaceMsg::BadgeNotEditable.get(locale).into()),
                DockBadgeTone::Warning,
            )
        } else {
            (None, DockBadgeTone::Default)
        };

        self.app_state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(
                HeaderDockState {
                    actions,
                    badge_text,
                },
                badge_tone,
                cx,
            );
        });
    }

    fn sync_dirty_flag(&self, cx: &mut Context<Self>) {
        let dirty = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.has_pending_changes());
        let id = self.tab_id();
        self.app_state
            .update(cx, |s, cx| s.set_tab_dirty(&id, dirty, cx));
    }

    fn sync_local_modals(&self, cx: &mut Context<Self>) {
        let prefix = format!("table-ws:{}", self.instance_id);
        let commit_open = self.commit_modal.is_some();
        let conflict_open = self.conflict_modal.is_some();
        let export_open = self.export_modal.is_some();
        let import_open = self.import_modal.is_some();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(format!("{prefix}:commit"), commit_open);
            s.set_local_modal_active(format!("{prefix}:conflict"), conflict_open);
            s.set_local_modal_active(format!("{prefix}:export"), export_open);
            s.set_local_modal_active(format!("{prefix}:import"), import_open);
        });
    }

    fn invalidate_row_count(&mut self) {
        self.count_generation = self.count_generation.wrapping_add(1);
        self.counting_rows = false;
        self.exact_row_count = None;
        self.count_is_filtered = false;
        self.row_count_error = None;
    }

    fn set_status(&self, kind: StatusKind, text: impl Into<String>, cx: &mut Context<Self>) {
        let msg = text.into();
        let tab_id = self.tab_id();
        self.app_state.update(cx, |s, cx| {
            s.set_tab_status(
                &tab_id,
                WorkspaceStatus {
                    kind,
                    text: msg,
                    detail: None,
                },
                cx,
            );
        });
    }

    fn db_type(&self, cx: &Context<Self>) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite)
    }

    fn apply_query(&mut self, query: TableQuery, window: &mut Window, cx: &mut Context<Self>) {
        self.request_page(
            PageRequest {
                query,
                page_size: self.page_size,
                cursor: None,
                page_index: 1,
            },
            window,
            cx,
        );
    }

    pub fn load_page(
        &mut self,
        cursor: Option<String>,
        page_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_page(
            PageRequest {
                query: self.query.clone(),
                page_size: self.page_size,
                cursor,
                page_index,
            },
            window,
            cx,
        );
    }

    pub fn has_pending_edits(&self, cx: &gpui_kit::App) -> bool {
        let table = self.editable_table.read(cx);
        table.editing_cell(cx) || table.with_store(cx, |s| s.has_pending_changes())
    }

    pub fn is_committing(&self) -> bool {
        self.commit_modal
            .as_ref()
            .is_some_and(|modal| modal.committing)
    }

    fn request_page(&mut self, request: PageRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.commit_modal.is_some() || self.conflict_modal.is_some() {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.editable_table
            .update(cx, |et, cx| et.commit_inline_edit(cx));
        if self.editable_table.read(cx).editing_cell(cx) {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusFinishInlineEditFirst.get(locale),
                cx,
            );
            return;
        }
        if !self.has_pending_edits(cx) {
            self.fetch_page(request, None, false, window, cx);
            return;
        }
        let pending = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.snapshot());
        let app_state = self.app_state.clone();
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: format_discard_prompt_title(&self.table_name, locale),
            description: TableWorkspaceMsg::DiscardStagedDesc.get(locale).into(),
            confirm_label: TableWorkspaceMsg::DiscardStagedConfirm.get(locale).into(),
            danger: false,
        };
        cx.spawn_in(window, async move |this, cx| {
            if request_confirmation(app_state, prompt, cx).await.is_some() {
                update_weak(&this, cx, |this, window, cx| {
                    this.fetch_page(request, Some(pending), false, window, cx);
                });
            }
        })
        .detach();
    }

    fn fetch_page(
        &mut self,
        request: PageRequest,
        discarded: Option<StagedSnapshot>,
        after_commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PageRequest {
            query,
            page_size,
            cursor,
            page_index,
        } = request;
        self.loading = true;
        self.load_error = None;
        self.page_revision += 1;
        let revision = self.page_revision;
        self.sync_header_dock(cx);
        cx.notify();

        let client = self.client.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let next_cursor = cursor.clone();
        let next_query = query.clone();
        let db_type = self.db_type(cx);
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = async {
                let page = client
                    .table_data()
                    .browse_table(TableDataRequest {
                        connection_id: conn_id,
                        schema_name: schema.clone(),
                        table_name: table.clone(),
                        page_size: Some(page_size),
                        cursor,
                        offset: None,
                        query,
                        actor: None,
                    })
                    .await?;
                let fks = client
                    .metadata()
                    .object_detail(conn_id, schema, table)
                    .await
                    .map(|d| d.foreign_keys)
                    .unwrap_or_default();
                Ok::<_, zql_core::ZqlError>((page, fks))
            }
            .await;

            update_weak(&weak, cx, |this, _window, cx| {
                if this.page_revision != revision {
                    return;
                }
                this.loading = false;
                let table = this.editable_table.read(cx);
                let changed = table.editing_cell(cx)
                    || !table.with_store(cx, |s| s.can_replace_page(discarded.as_ref()));
                let status_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(_) if changed => {
                        this.set_status(
                            StatusKind::Info,
                            TableWorkspaceMsg::StatusKeptPendingOnLoad.get(status_locale),
                            cx,
                        );
                    }
                    Ok((page, fks)) => {
                        if this.query != next_query || after_commit {
                            this.invalidate_row_count();
                        }
                        this.query = next_query;
                        this.current_cursor = next_cursor;
                        this.page_index = page_index;
                        this.page_size = page_size;
                        this.prev_cursor = page.prev_cursor.clone();
                        this.next_cursor = page.next_cursor.clone();
                        this.has_more = page.has_more;
                        this.elapsed_ms = page.elapsed_ms;
                        let row_len = page.rows.len();
                        this.editable_table.update(cx, |et, cx| {
                            et.load_page(db_type, page, fks, cx);
                        });
                        this.set_status(
                            StatusKind::Success,
                            format_loaded_page_status(
                                &this.table_name,
                                this.page_index,
                                row_len,
                                this.elapsed_ms,
                                status_locale,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        let message = if after_commit {
                            format_commit_refresh_failed(&err.message, status_locale)
                        } else {
                            err.message
                        };
                        this.load_error = Some(message.clone());
                        let source_lbl =
                            format_table_data_error_source(&this.table_name, status_locale);
                        this.app_state.update(cx, |s, cx| {
                            s.push_error(source_lbl, Some(format!("{:?}", err.code)), message, cx);
                        });
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// On-demand `COUNT(*)` — NEVER auto-runs on page navigation; carries active `filters`,
    /// guards against stale responses with `count_generation`, and handles `RowCountTimeout` (P2-04 / P-11).
    fn run_on_demand_count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.counting_rows {
            return;
        }
        self.count_generation = self.count_generation.wrapping_add(1);
        let generation = self.count_generation;
        self.counting_rows = true;
        self.row_count_error = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let query = self.query.clone();
        let has_filters = !query.filters.is_empty();
        let columns = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.columns.clone());
        let db_type = self.db_type(cx);
        let req_locale = self.app_state.read(cx).locale();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = if has_filters {
                match ensure_production_confirmation(
                    app_state,
                    profile,
                    format_prod_count_action(&table, req_locale),
                    Some(format_prod_count_detail(&table, req_locale)),
                    cx,
                )
                .await
                {
                    Ok(c) => c,
                    Err(_) => {
                        update_weak(&weak, cx, |this, _, cx| {
                            if this.count_generation == generation {
                                this.counting_rows = false;
                                cx.notify();
                            }
                        });
                        return;
                    }
                }
            } else {
                None
            };

            let res = async {
                if !has_filters {
                    return client
                        .table_data()
                        .count_rows(conn_id, schema, table, Some(15))
                        .await;
                }
                let (sql, params) = build_filtered_count_sql(
                    db_type,
                    schema.as_deref(),
                    &table,
                    &query,
                    &columns,
                    req_locale,
                )?;
                let exec_res = client
                    .sql()
                    .execute(SqlExecuteRequest {
                        connection_id: conn_id,
                        schema_name: schema,
                        sql,
                        execution_id: None,
                        max_rows: Some(1),
                        timeout_secs: Some(15),
                        params: Some(params),
                        production_confirmation: prod_confirm,
                        unscoped_mutation_confirmed: false,
                        actor: None,
                    })
                    .await
                    .map_err(|e| {
                        if e.code == ErrorCode::SqlTimeout {
                            ZqlError::new(408, ErrorCode::RowCountTimeout, e.message)
                        } else {
                            e
                        }
                    })?;
                let count = exec_res
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|v| match v {
                        CellValue::Int(n) => Some(*n),
                        CellValue::Float(f) if f.is_finite() => Some(*f as i64),
                        CellValue::String(s) => s.trim().parse::<i64>().ok().or_else(|| {
                            s.trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|f| f.is_finite())
                                .map(|f| f as i64)
                        }),
                        _ => None,
                    })
                    .unwrap_or(0);
                Ok(count)
            }
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                if this.count_generation != generation {
                    return;
                }
                this.counting_rows = false;
                let status_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(cnt) => {
                        this.exact_row_count = Some(cnt);
                        this.count_is_filtered = has_filters;
                        this.row_count_error = None;
                        let msg = if has_filters {
                            format_filtered_rows_status(&this.table_name, cnt, status_locale)
                        } else {
                            format_total_rows_status(&this.table_name, cnt, status_locale)
                        };
                        this.set_status(StatusKind::Info, msg, cx);
                    }
                    Err(err) => {
                        let msg = if err.code == ErrorCode::RowCountTimeout
                            || err.code == ErrorCode::SqlTimeout
                        {
                            TableWorkspaceMsg::RowCountTimeoutErr
                                .get(status_locale)
                                .to_string()
                        } else {
                            err.message
                        };
                        this.row_count_error = Some(msg.clone());
                        this.set_status(StatusKind::Error, msg, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_query_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cols = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.columns.clone());
        let query = self.query.clone();
        self.query_builder.update(cx, |drawer, cx| {
            drawer.open_with(&cols, &query, window, cx);
        });
        cx.notify();
    }

    fn open_fk_target_tab(
        &self,
        schema: Option<String>,
        table: String,
        query: TableQuery,
        cx: &mut Context<Self>,
    ) {
        let target_schema = schema.or_else(|| self.schema_name.clone());
        stash_pending_table_query(self.connection_id, target_schema.as_deref(), &table, query);
        let tab = DocumentTab {
            id: DocumentTabId::TableData {
                connection_id: self.connection_id,
                schema: target_schema.clone(),
                table: table.clone(),
            },
            title: table,
            connection_id: self.connection_id,
            execution_schema: target_schema,
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| {
            s.open_or_activate_tab(tab, cx);
        });
    }

    fn open_object_detail_tab(&self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let tab = DocumentTab {
            id: DocumentTabId::ObjectDetail {
                connection_id: self.connection_id,
                schema: self.schema_name.clone(),
                name: self.table_name.clone(),
                object_type: "TABLE".into(),
            },
            title: format_structure_tab_title(&self.table_name, locale),
            connection_id: self.connection_id,
            execution_schema: self.schema_name.clone(),
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| {
            s.open_or_activate_tab(tab, cx);
        });
    }

    /// Preview staged changes (`Cmd/Ctrl+S`) via `TableDataApi::preview_changes`.
    /// First commits any active inline cell edit and guards against re-entrant preview spawns (P2-04).
    /// Row locators are always taken verbatim from server/backend `browse_table` responses.
    pub fn open_commit_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.previewing_commit || self.commit_modal.is_some() {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.editable_table
            .update(cx, |et, cx| et.commit_inline_edit(cx));
        if self.editable_table.read(cx).editing_cell(cx) {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusFinishInlineEditFirst.get(locale),
                cx,
            );
            return;
        }
        let mut validation_violations = Vec::new();
        self.editable_table.update(cx, |et, cx| {
            et.update_store(cx, |s| {
                validation_violations = s.validate_staged();
            });
        });
        if let Some(((r, _), msg)) = validation_violations.first() {
            let locale = self.app_state.read(cx).locale();
            self.set_status(
                StatusKind::Error,
                format_validation_blocked_status(r + 1, msg, validation_violations.len(), locale),
                cx,
            );
            return;
        }
        let (has_changes, editable, batch_res) = self.editable_table.read(cx).with_store(cx, |s| {
            (
                s.has_pending_changes(),
                s.editable,
                s.to_change_batch(self.connection_id, None),
            )
        });
        if !editable || !has_changes {
            return;
        }
        let batch = match batch_res {
            Ok(b) => b,
            Err(err) => {
                self.set_status(StatusKind::Error, err.message, cx);
                return;
            }
        };

        let snapshot = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.snapshot());
        let revision = self.page_revision;
        self.previewing_commit = true;
        self.sync_header_dock(cx);
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.table_data().preview_changes(batch).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.previewing_commit = false;
                this.sync_header_dock(cx);
                match res {
                    Ok(preview) => {
                        let still_same_snapshot = this
                            .editable_table
                            .read(cx)
                            .with_store(cx, |s| s.snapshot() == snapshot);
                        if revision != this.page_revision
                            || this.commit_modal.is_some()
                            || !still_same_snapshot
                        {
                            cx.notify();
                            return;
                        }
                        let sql_text = preview.statements.join("\n");
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(this.connection_id)
                            .map(|c| c.db_type);
                        let editor = cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                db_type,
                            )
                            .line_number(true)
                            .soft_wrap(true)
                            .default_value(sql_text)
                        });
                        this.commit_modal = Some(CommitPreviewModalState {
                            snapshot,
                            preview,
                            editor,
                            committing: false,
                            error: None,
                        });
                        this.sync_local_modals(cx);
                        window.focus(&this.modal_focus, cx);
                        cx.notify();
                    }
                    Err(err) => {
                        this.set_status(StatusKind::Error, err.message, cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Execute commit via `TableDataApi::commit_changes` with production confirmation
    /// and automatic `DataEditConflict` -> `fetch_conflict_row` side-by-side modal.
    fn execute_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let Some(modal) = self.commit_modal.as_mut() else {
            return;
        };
        if modal.committing {
            return;
        }
        let submitted = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.snapshot());
        if modal.snapshot != submitted {
            modal.error = Some(
                TableWorkspaceMsg::ErrStagedChangedReopenPreview
                    .get(locale)
                    .into(),
            );
            cx.notify();
            return;
        }
        modal.committing = true;
        modal.error = None;
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let batch_res = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.to_change_batch(self.connection_id, None));
        let mut batch = match batch_res {
            Ok(b) => b,
            Err(err) => {
                if let Some(ref mut m) = self.commit_modal {
                    m.committing = false;
                    m.error = Some(err.message);
                }
                cx.notify();
                return;
            }
        };

        let conflict_candidates: Vec<ConflictCandidate> =
            self.editable_table.read(cx).with_store(cx, |s| {
                let cols: Vec<String> = s.columns.iter().map(|c| c.name.clone()).collect();
                s.mutated_existing_rows()
                    .into_iter()
                    .map(|(row_idx, loc)| {
                        let mut orig = HashMap::new();
                        let mut mine = HashMap::new();
                        if let Some(r) = s.rows.get(row_idx) {
                            for (i, c) in s.columns.iter().enumerate() {
                                let ov = r.get(i).cloned().unwrap_or(CellValue::Null);
                                orig.insert(c.name.clone(), ov);
                                mine.insert(
                                    c.name.clone(),
                                    s.cell_value(s.inserts.len() + row_idx, i),
                                );
                            }
                        }
                        ConflictCandidate {
                            row_idx,
                            row_locator: loc,
                            is_delete: s.deletes.contains(&row_idx),
                            columns: cols.clone(),
                            original: orig,
                            mine,
                        }
                    })
                    .collect()
            });

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_commit_action(&table, locale),
                Some(format_prod_commit_detail(
                    &table,
                    batch.inserts.len(),
                    batch.updates.len(),
                    batch.deletes.len(),
                    locale,
                )),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.commit_modal {
                            m.committing = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            batch.production_confirmation = prod_confirm;

            let inserts_len = batch.inserts.len();
            let update_locators: Vec<String> = batch
                .updates
                .iter()
                .map(|u| u.row_locator.clone())
                .collect();
            let delete_locators: Vec<String> = batch
                .deletes
                .iter()
                .map(|d| d.row_locator.clone())
                .collect();

            let commit_res = client.table_data().commit_changes(batch).await;

            match commit_res {
                Ok(resp) => {
                    update_weak(&weak, cx, |this, window, cx| {
                        this.commit_modal = None;
                        this.conflict_modal = None;
                        this.sync_local_modals(cx);
                        // Reset exact row count immediately after inserts/deletes/updates (P-11).
                        this.invalidate_row_count();
                        this.editable_table.update(cx, |et, cx| {
                            et.update_store(cx, |s| s.acknowledge_commit(&submitted));
                        });
                        this.sync_dirty_flag(cx);
                        let status_locale = this.app_state.read(cx).locale();
                        this.set_status(
                            StatusKind::Success,
                            format_committed_status(
                                resp.inserted,
                                resp.updated,
                                resp.deleted,
                                resp.elapsed_ms,
                                status_locale,
                            ),
                            cx,
                        );
                        if !this
                            .editable_table
                            .read(cx)
                            .with_store(cx, |s| s.has_pending_changes())
                        {
                            let request = PageRequest {
                                query: this.query.clone(),
                                page_size: this.page_size,
                                cursor: this.current_cursor.clone(),
                                page_index: this.page_index,
                            };
                            this.fetch_page(request, None, true, window, cx);
                        }
                    });
                }
                Err(err) if err.code == ErrorCode::DataEditConflict => {
                    // Use structured `change_index` + `key_token` from `data_edit_conflict_detail()`
                    // to pinpoint the exact conflicting row first, falling back to full scan only
                    // when no structured conflict target was returned.
                    let conflict_detail = err.data_edit_conflict_detail();
                    let target_locator = resolve_conflict_locator(
                        inserts_len,
                        &update_locators,
                        &delete_locators,
                        conflict_detail.as_ref(),
                    );
                    let probed = async {
                        if let Some(ref target_loc) = target_locator
                            && let Some(pos) = conflict_candidates
                                .iter()
                                .position(|c| &c.row_locator == target_loc)
                        {
                            let mut cands = conflict_candidates;
                            let cand = cands.swap_remove(pos);
                            let latest = client
                                .table_data()
                                .fetch_conflict_row(
                                    conn_id,
                                    schema.clone(),
                                    table.clone(),
                                    cand.row_locator.clone(),
                                )
                                .await
                                .ok()
                                .flatten();
                            return Some((cand, latest));
                        }
                        let mut fallback: Option<(
                            ConflictCandidate,
                            Option<HashMap<String, CellValue>>,
                        )> = None;
                        for cand in conflict_candidates {
                            let latest = client
                                .table_data()
                                .fetch_conflict_row(
                                    conn_id,
                                    schema.clone(),
                                    table.clone(),
                                    cand.row_locator.clone(),
                                )
                                .await
                                .ok()
                                .flatten();
                            if is_row_conflicting(&cand.original, latest.as_ref()) {
                                return Some((cand, latest));
                            }
                            if fallback.is_none() {
                                fallback = Some((cand, latest));
                            }
                        }
                        fallback
                    }
                    .await;
                    update_weak(&weak, cx, |this, window, cx| {
                        this.commit_modal = None;
                        if let Some((cand, latest_row)) = probed {
                            this.conflict_modal = Some(ConflictModalState {
                                row_idx: cand.row_idx,
                                row_locator: cand.row_locator,
                                is_delete: cand.is_delete,
                                message: err.message,
                                columns: cand.columns,
                                original: cand.original,
                                mine: cand.mine,
                                latest: latest_row,
                            });
                            window.focus(&this.modal_focus, cx);
                        } else {
                            this.load_error = Some(err.message);
                        }
                        this.sync_local_modals(cx);
                        cx.notify();
                    });
                }
                Err(err) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.commit_modal {
                            m.committing = false;
                            m.error = Some(err.message.clone());
                        }
                        let status_locale = this.app_state.read(cx).locale();
                        let source_lbl =
                            format_commit_error_source(&this.table_name, status_locale);
                        this.app_state.update(cx, |s, cx| {
                            s.push_error(
                                source_lbl,
                                Some(format!("{:?}", err.code)),
                                err.message,
                                cx,
                            );
                        });
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn resolve_conflict(&mut self, keep_mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflict) = self.conflict_modal.take() else {
            return;
        };
        self.sync_local_modals(cx);
        let locale = self.app_state.read(cx).locale();
        let delete_already_gone = conflict.is_delete && conflict.latest.is_none();
        self.editable_table.update(cx, |et, cx| {
            et.update_store(cx, |s| {
                s.resolve_conflict(conflict.row_idx, conflict.latest.as_ref(), keep_mine);
            });
        });
        if delete_already_gone {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusConflictAlreadyDeleted.get(locale),
                cx,
            );
            let has_more_pending = self
                .editable_table
                .read(cx)
                .with_store(cx, |s| s.has_pending_changes());
            if has_more_pending {
                self.open_commit_preview(window, cx);
            } else {
                let cur = self.current_cursor.clone();
                let idx = self.page_index;
                self.load_page(cur, idx, window, cx);
            }
        } else if keep_mine {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusConflictRebaseMine.get(locale),
                cx,
            );
            self.open_commit_preview(window, cx);
        } else {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusConflictTookLatest.get(locale),
                cx,
            );
        }
        cx.notify();
    }

    // ------------------------------------------------------------------------
    // Export Modal (6 formats)
    // ------------------------------------------------------------------------

    fn open_export_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let initial_format = ExportFormat::Csv;
        let format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(ExportFormatSelectItem::all()),
                Some(IndexPath::new(ExportFormatSelectItem::index_of(
                    initial_format,
                ))),
                window,
                cx,
            )
        });
        let format_sub = cx.subscribe_in(
            &format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<ExportFormatSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev {
                    this.set_export_format(*fmt, cx);
                }
            },
        );
        let max_rows_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableWorkspaceMsg::ExportMaxRowsPlaceholder.get(locale))
                .default_value("10000")
        });
        self.export_modal = Some(ExportModalState {
            format: initial_format,
            format_select,
            csv_bom: true,
            max_rows_input,
            exporting: false,
            status_message: None,
            error: None,
            _format_sub: format_sub,
        });
        self.sync_local_modals(cx);
        window.focus(&self.modal_focus, cx);
        cx.notify();
    }

    fn set_export_format(&mut self, fmt: ExportFormat, cx: &mut Context<Self>) {
        if let Some(ref mut m) = self.export_modal {
            m.format = fmt;
            cx.notify();
        }
    }

    fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (format, csv_bom, max_rows_raw) = {
            let Some(ref modal) = self.export_modal else {
                return;
            };
            if modal.exporting {
                return;
            }
            (
                modal.format,
                modal.csv_bom,
                modal.max_rows_input.read(cx).value().to_string(),
            )
        };
        let max_rows = match parse_export_max_rows(&max_rows_raw, locale) {
            Ok(v) => v,
            Err(err_msg) => {
                if let Some(ref mut m) = self.export_modal {
                    m.error = Some(err_msg);
                }
                cx.notify();
                return;
            }
        };

        // Acquire re-entry lock BEFORE opening the native Save dialog (P2-05).
        if let Some(ref mut m) = self.export_modal {
            m.exporting = true;
            m.error = None;
            m.status_message = None;
        }
        cx.notify();

        let suggested = format!("{}.{}", self.table_name, format.extension());
        let platform = self.app_state.read(cx).platform().clone();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let app_state_notify = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let query = self.query.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let target = match platform.choose_export_target(&suggested).await {
                Ok(Some(t)) => t,
                Ok(None) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                        }
                        cx.notify();
                    });
                    return;
                }
                Err(err) => {
                    let err_msg = err.message.clone();
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                            m.error = Some(err_msg.clone());
                        }
                        this.set_status(StatusKind::Error, err_msg, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            if let ExportTarget::LocalFile(ref output_path) = target {
                app_state_notify.update(cx, |s, cx| s.remember_export_dir(output_path, cx));
            }

            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_export_action(&table, locale),
                Some(format_prod_export_detail(&table, locale)),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            let export_res = client
                .table_data()
                .export_table(
                    TableExportRequest {
                        connection_id: conn_id,
                        schema_name: schema,
                        table_name: table,
                        format,
                        query,
                        csv_bom,
                        max_rows,
                        production_confirmation: prod_confirm,
                        actor: None,
                    },
                    target,
                )
                .await;

            struct FinalizedTableExport {
                rows: Option<usize>,
                bytes: usize,
                label: String,
                reveal_path: Option<String>,
                truncated: bool,
                row_limit: Option<usize>,
            }

            // Finalize browser/in-memory artifacts through PlatformBridge::save_bytes.
            let finalized: ZqlResult<Option<FinalizedTableExport>> = match export_res {
                Ok(ExportOutcome::SavedToFile { path, summary }) => {
                    let path_str = path.display().to_string();
                    Ok(Some(FinalizedTableExport {
                        rows: Some(summary.row_count),
                        bytes: summary.byte_len as usize,
                        label: path_str.clone(),
                        reveal_path: Some(path_str),
                        truncated: summary.truncated,
                        row_limit: summary.row_limit,
                    }))
                }
                Ok(ExportOutcome::Artifact(artifact)) => {
                    let rows = (artifact.row_count > 0 || artifact.bytes.is_empty())
                        .then_some(artifact.row_count);
                    let bytes = artifact.bytes.len();
                    let truncated = artifact.truncated;
                    let row_limit = artifact.row_limit;
                    match platform
                        .save_bytes(&artifact.file_name, &artifact.content_type, artifact.bytes)
                        .await
                    {
                        Ok(SaveOutcome::Cancelled) => Ok(None),
                        Ok(SaveOutcome::SavedToPath(path)) => {
                            let path_str = path.display().to_string();
                            Ok(Some(FinalizedTableExport {
                                rows,
                                bytes,
                                label: path_str.clone(),
                                reveal_path: Some(path_str),
                                truncated,
                                row_limit,
                            }))
                        }
                        Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                            Ok(Some(FinalizedTableExport {
                                rows,
                                bytes,
                                label: file_name,
                                reveal_path: None,
                                truncated,
                                row_limit,
                            }))
                        }
                        Err(err) => Err(err),
                    }
                }
                Err(err) => Err(err),
            };

            // Always emit global notification via `app_state_notify`, even if the modal OR
            // the entire table tab was closed while the background export was in flight (P2-05).
            let status_locale = app_state_notify.read_with(cx, |s, _| s.locale());
            match finalized {
                Ok(None) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                        }
                        cx.notify();
                    });
                }
                Ok(Some(FinalizedTableExport {
                    rows: rows_opt,
                    label,
                    reveal_path,
                    truncated: true,
                    row_limit: limit,
                    ..
                })) => {
                    let msg = match rows_opt {
                        Some(rows) => format_export_truncated(
                            rows,
                            limit.unwrap_or(rows),
                            &label,
                            status_locale,
                        ),
                        None => format_export_download_truncated(limit, &label, status_locale),
                    };
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                            m.error = Some(msg.clone());
                        }
                        this.set_status(StatusKind::Info, msg.clone(), cx);
                        cx.notify();
                    });
                    app_state_notify.update(cx, |s, cx| {
                        s.push_notification(
                            zql_ui_shell::NotificationKind::Warning,
                            TableWorkspaceMsg::ExportNotifTitle.get(status_locale),
                            msg,
                            reveal_path,
                            cx,
                        );
                    });
                }
                Ok(Some(FinalizedTableExport {
                    rows: rows_opt,
                    bytes,
                    label,
                    reveal_path,
                    truncated: false,
                    ..
                })) => {
                    let msg = match rows_opt {
                        Some(rows) => format_export_success(rows, bytes, &label, status_locale),
                        None => format_export_download_success(bytes, &label, status_locale),
                    };
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                            m.status_message = Some(msg.clone());
                        }
                        this.set_status(StatusKind::Success, msg.clone(), cx);
                        cx.notify();
                    });
                    app_state_notify.update(cx, |s, cx| {
                        s.push_notification(
                            zql_ui_shell::NotificationKind::Success,
                            TableWorkspaceMsg::ExportNotifTitle.get(status_locale),
                            msg,
                            reveal_path,
                            cx,
                        );
                    });
                }
                Err(err) => {
                    let err_msg = err.message.clone();
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                            m.error = Some(err_msg.clone());
                        }
                        this.set_status(StatusKind::Error, err_msg.clone(), cx);
                        cx.notify();
                    });
                    app_state_notify.update(cx, |s, cx| {
                        s.push_error(
                            TableWorkspaceMsg::ExportNotifTitle.get(status_locale),
                            Some(format!("{:?}", err.code)),
                            err_msg,
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }

    // ------------------------------------------------------------------------
    // Import Modal (CSV / XLSX / JSON / SQL; <=10MB staging vs DataImportService)
    // ------------------------------------------------------------------------

    fn open_import_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let initial_format = ImportFormat::Csv;
        let initial_conflict = ImportConflictMode::Insert;
        let format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(import_format_items()),
                Some(IndexPath::new(import_format_index(initial_format))),
                window,
                cx,
            )
            .searchable(false)
        });
        let format_sub = cx.subscribe_in(
            &format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<ImportFormat>>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev {
                    this.set_import_format(*fmt, cx);
                }
            },
        );
        let conflict_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(import_conflict_mode_items(locale)),
                Some(IndexPath::new(import_conflict_mode_index(initial_conflict))),
                window,
                cx,
            )
            .searchable(false)
        });
        let conflict_sub = cx.subscribe_in(
            &conflict_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<PlainSelectItem<ImportConflictMode>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(cm)) = ev {
                    this.set_import_conflict_mode(*cm, cx);
                }
            },
        );
        let local_fs = self
            .app_state
            .read(cx)
            .platform()
            .capabilities()
            .local_filesystem;
        let file_ph = if local_fs {
            TableWorkspaceMsg::ImportPathPlaceholder.get(locale)
        } else {
            TableWorkspaceMsg::ImportWebFilePlaceholder.get(locale)
        };
        let file_path_input = cx.new(|cx| InputState::new(window, cx).placeholder(file_ph));
        let file_input_sub = cx.subscribe_in(
            &file_path_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(ref mut m) = this.import_modal
                {
                    let cur = inp.read(cx).value().to_string();
                    let matches_picked = match &m.picked_file {
                        Some(PickedFile::LocalPath(p)) => p.to_string_lossy() == cur,
                        Some(PickedFile::Bytes { file_name, .. }) => file_name == &cur,
                        None => false,
                    };
                    if !matches_picked {
                        m.picked_file = None;
                    }
                    cx.notify();
                }
            },
        );
        let inline_text_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .soft_wrap(false)
                .default_value("")
        });
        self.import_modal = Some(ImportModalState {
            format: initial_format,
            format_select,
            conflict_mode: initial_conflict,
            conflict_select,
            stage_small_locally: true,
            picked_file: None,
            file_path_input,
            inline_text_editor,
            preview_statements: Vec::new(),
            previewing: false,
            preview_revision: 0,
            importing: false,
            status_message: None,
            error: None,
            _format_sub: format_sub,
            _conflict_sub: conflict_sub,
            _file_input_sub: file_input_sub,
        });
        self.sync_local_modals(cx);
        window.focus(&self.modal_focus, cx);
        cx.notify();
    }

    fn set_import_format(&mut self, fmt: ImportFormat, cx: &mut Context<Self>) {
        if let Some(ref mut m) = self.import_modal {
            m.format = fmt;
            cx.notify();
        }
    }

    fn set_import_conflict_mode(&mut self, cm: ImportConflictMode, cx: &mut Context<Self>) {
        if let Some(ref mut m) = self.import_modal {
            m.conflict_mode = cm;
            cx.notify();
        }
    }

    fn collect_import_source(
        &self,
        modal: &ImportModalState,
        cx: &Context<Self>,
    ) -> Result<ImportSource, String> {
        if let Some(ref picked) = modal.picked_file {
            return Ok(match picked {
                PickedFile::LocalPath(p) => ImportSource::LocalPath(p.clone()),
                PickedFile::Bytes { file_name, bytes } => ImportSource::PickedBytes {
                    file_name: file_name.clone(),
                    bytes: bytes.clone(),
                },
            });
        }
        let local_fs = self
            .app_state
            .read(cx)
            .platform()
            .capabilities()
            .local_filesystem;
        let path = modal.file_path_input.read(cx).value().trim().to_string();
        if local_fs && !path.is_empty() {
            Ok(ImportSource::LocalPath(PathBuf::from(path)))
        } else {
            let text = modal.inline_text_editor.read(cx).value().to_string();
            if text.trim().is_empty() {
                let locale = self.app_state.read(cx).locale();
                return Err(TableWorkspaceMsg::ErrImportEmptySource.get(locale).into());
            }
            Ok(ImportSource::Inline(text.into_bytes()))
        }
    }

    fn preview_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (source, format, conflict_mode) = {
            let Some(ref modal) = self.import_modal else {
                return;
            };
            if modal.importing || modal.previewing {
                return;
            }
            match self.collect_import_source(modal, cx) {
                Ok(s) => (s, modal.format, modal.conflict_mode),
                Err(e) => {
                    if let Some(ref mut m) = self.import_modal {
                        m.error = Some(e);
                    }
                    cx.notify();
                    return;
                }
            }
        };
        let rev = if let Some(ref mut m) = self.import_modal {
            m.previewing = true;
            m.preview_revision = m.preview_revision.wrapping_add(1);
            m.error = None;
            m.preview_revision
        } else {
            return;
        };
        cx.notify();

        let client = self.client.clone();
        let platform = self.app_state.read(cx).platform().clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = async {
                let payload = load_import_source(source, platform.as_ref(), locale).await?;
                client
                    .table_data()
                    .preview_import_table(ImportRequest {
                        connection_id: conn_id,
                        schema_name: schema,
                        table_name: table,
                        format,
                        conflict_mode,
                        payload,
                        production_confirmation: None,
                        actor: None,
                    })
                    .await
            }
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                let status_locale = this.app_state.read(cx).locale();
                if let Some(ref mut m) = this.import_modal
                    && m.preview_revision == rev
                {
                    m.previewing = false;
                    match res {
                        Ok(preview) => {
                            m.error = None;
                            m.preview_statements =
                                preview.statements.into_iter().take(10).collect();
                            m.status_message =
                                Some(format_import_preview_ok(preview.row_count, status_locale));
                        }
                        Err(err) => m.error = Some(err.message),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (source, format, conflict_mode, stage_small) = {
            let Some(ref modal) = self.import_modal else {
                return;
            };
            if modal.importing || modal.previewing {
                return;
            }
            match self.collect_import_source(modal, cx) {
                Ok(s) => (
                    s,
                    modal.format,
                    modal.conflict_mode,
                    modal.stage_small_locally,
                ),
                Err(e) => {
                    if let Some(ref mut m) = self.import_modal {
                        m.error = Some(e);
                    }
                    cx.notify();
                    return;
                }
            }
        };
        let table_editable = self.editable_table.read(cx).with_store(cx, |s| s.editable);

        if let Some(ref mut m) = self.import_modal {
            m.importing = true;
            m.error = None;
            m.status_message = None;
        }
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let client = self.client.clone();
        let platform = self.app_state.read(cx).platform().clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let payload = match load_import_source(source, platform.as_ref(), locale).await {
                Ok(p) => p,
                Err(err) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.import_modal {
                            m.importing = false;
                            m.error = Some(err.message);
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            // Small (<=10MB) CSV or JSON can be staged directly into EditableTableView pending inserts!
            if stage_small
                && table_editable
                && can_stage_import(format, conflict_mode)
                && payload.len() <= SMALL_IMPORT_STAGE_LIMIT_BYTES
            {
                let parsed = match format {
                    ImportFormat::Csv => parse_small_csv_for_staging(&payload),
                    ImportFormat::Json => parse_small_json_for_staging(&payload),
                    _ => unreachable!(),
                };
                update_weak(&weak, cx, |this, _, cx| {
                    let status_locale = this.app_state.read(cx).locale();
                    match parsed {
                        Ok(rows) => {
                            let count = rows.len();
                            this.editable_table.update(cx, |et, cx| {
                                et.update_store(cx, |s| {
                                    s.stage_import_rows(rows);
                                });
                            });
                            this.import_modal = None;
                            this.sync_local_modals(cx);
                            this.set_status(
                                StatusKind::Success,
                                format_import_staged_status(count, status_locale),
                                cx,
                            );
                        }
                        Err(err) => {
                            if let Some(ref mut m) = this.import_modal {
                                m.importing = false;
                                m.error = Some(err.message);
                            }
                        }
                    }
                    cx.notify();
                });
                return;
            }

            // Larger files (>10MB), XLSX, SQL, or direct streaming mode -> TableDataApi::import_table
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_import_action(&table, locale),
                Some(format_prod_import_detail(
                    &format!("{conflict_mode:?}"),
                    &format!("{format:?}"),
                    locale,
                )),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.import_modal {
                            m.importing = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            let res = client
                .table_data()
                .import_table(ImportRequest {
                    connection_id: conn_id,
                    schema_name: schema,
                    table_name: table,
                    format,
                    conflict_mode,
                    payload,
                    production_confirmation: prod_confirm,
                    actor: None,
                })
                .await;

            update_weak(&weak, cx, |this, window, cx| {
                let status_locale = this.app_state.read(cx).locale();
                if let Some(ref mut m) = this.import_modal {
                    m.importing = false;
                }
                match res {
                    Ok(result) => {
                        let msg = format_import_stream_done_with_skipped(
                            result.rows_imported,
                            result.rows_skipped,
                            result.statements_executed,
                            status_locale,
                        );
                        this.import_modal = None;
                        this.sync_local_modals(cx);
                        this.invalidate_row_count();
                        this.set_status(StatusKind::Success, msg, cx);
                        this.load_page(None, 1, window, cx);
                    }
                    Err(err) => {
                        if let Some(ref mut m) = this.import_modal {
                            m.error = Some(err.message.clone());
                        }
                        this.set_status(StatusKind::Error, err.message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_commit_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.commit_modal.as_ref()?;
        let ins_c = modal.preview.insert_count;
        let upd_c = modal.preview.update_count;
        let del_c = modal.preview.delete_count;
        let stmt_c = modal.preview.statements.len();
        let editor = modal.editor.clone();
        let committing = modal.committing;
        let err = modal.error.clone();
        let dismissible = !committing && self.app_state.read(cx).pending_confirmation.is_none();

        let banner = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(SPACE_XL))
                    .py(px(SPACE_SM))
                    .bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(tinted_badge(
                        format_badge_insert_count(ins_c, locale),
                        tokens.success,
                        tokens,
                    ))
                    .child(tinted_badge(
                        format_badge_update_count(upd_c, locale),
                        tokens.warning,
                        tokens,
                    ))
                    .child(tinted_badge(
                        format_badge_delete_count(del_c, locale),
                        tokens.danger,
                        tokens,
                    ))
                    .child(tinted_badge(
                        format_badge_total_sql(stmt_c, locale),
                        tokens.primary,
                        tokens,
                    )),
            )
            .when_some(err, |d, msg| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .mx(px(SPACE_XL))
                        .mt(px(SPACE_SM))
                        .child(inline_feedback_banner(false, msg, tokens)),
                )
            });

        let body = div()
            .flex_1()
            .min_h_0()
            .bg(ThemeTokens::color(tokens.surface))
            .overflow_hidden()
            .child(
                Editor::new(&editor)
                    .h_full()
                    .appearance(false)
                    .bordered(false)
                    .readonly(true),
            );

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("commit-cancel-btn")
                    .ghost()
                    .label(CommonMsg::Cancel.get(locale))
                    .disabled(committing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.commit_modal = None;
                        this.sync_local_modals(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("commit-exec-btn")
                    .primary()
                    .icon(IconName::Check)
                    .label(TableWorkspaceMsg::BtnConfirmCommit.get(locale))
                    .loading(committing)
                    .disabled(committing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.execute_commit(window, cx);
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        Some(
            ModalShell::new(
                "table-commit-preview",
                IconName::Save,
                TableWorkspaceMsg::CommitModalTitle.get(locale),
            )
            .locale(locale)
            .width(MODAL_FORM_WIDTH)
            .height(480.0)
            .focus_handle(self.modal_focus.clone())
            .dismissible(dismissible)
            .banner(banner)
            .body(body)
            .footer(None, Some(footer_right))
            .on_close(Rc::new(move |_, cx| {
                let _ = weak_close.update(cx, |this, cx| {
                    if this.app_state.read(cx).pending_confirmation.is_none()
                        && this.commit_modal.as_ref().is_some_and(|m| !m.committing)
                    {
                        this.commit_modal = None;
                        this.sync_local_modals(cx);
                        cx.notify();
                    }
                });
            }))
            .render(window, tokens),
        )
    }

    fn render_export_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.export_modal.as_ref()?;
        let format = modal.format;
        let csv_bom = modal.csv_bom;
        let exporting = modal.exporting;
        let status_msg = modal.status_message.clone().map(SharedString::from);
        let err = modal.error.clone().map(SharedString::from);
        let max_rows_inp = modal.max_rows_input.clone();

        let format_control = Select::new(&modal.format_select)
            .id("exp-format-select")
            .disabled(exporting)
            .menu_width(px(278.0))
            .into_any_element();

        let weak_bom = cx.weak_entity();
        let weak_close = cx.weak_entity();
        let weak_go = cx.weak_entity();

        Some(render_export_modal_for(
            ExportModalSpec {
                id: SharedString::from("table-export"),
                title: SharedString::from(format_export_modal_title(&self.table_name, locale)),
                format_label: SharedString::from(TableWorkspaceMsg::ExportLabelFormat.get(locale)),
                format_control,
                secondary_field: Some((
                    SharedString::from(TableWorkspaceMsg::ExportLabelMaxRows.get(locale)),
                    Input::new(&max_rows_inp)
                        .disabled(exporting)
                        .into_any_element(),
                    None,
                )),
                show_csv_bom: format == ExportFormat::Csv,
                csv_bom,
                on_toggle_csv_bom: Some(Rc::new(move |checked, _, cx| {
                    let _ = weak_bom.update(cx, |this, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.csv_bom = checked;
                            cx.notify();
                        }
                    });
                })),
                extra_fields: Vec::new(),
                status_message: status_msg,
                error_message: err,
                footer_hint: Some(SharedString::from(
                    TableWorkspaceMsg::ExportFooterHint.get(locale),
                )),
                confirm_label: SharedString::from(
                    if self
                        .app_state
                        .read(cx)
                        .platform()
                        .capabilities()
                        .native_file_dialogs
                    {
                        TableWorkspaceMsg::BtnChoosePathAndExport.get(locale)
                    } else {
                        TableWorkspaceMsg::BtnDownloadExport.get(locale)
                    },
                ),
                exporting,
                can_export: !exporting,
                focus_handle: Some(self.modal_focus.clone()),
                on_close: Rc::new(move |_, cx| {
                    let _ = weak_close.update(cx, |this, cx| {
                        if this.app_state.read(cx).pending_confirmation.is_none()
                            && this.export_modal.as_ref().is_some_and(|m| !m.exporting)
                        {
                            this.export_modal = None;
                            this.sync_local_modals(cx);
                            cx.notify();
                        }
                    });
                }),
                on_confirm: Rc::new(move |_, window, cx| {
                    let _ = weak_go.update(cx, |this, cx| {
                        this.run_export(window, cx);
                    });
                }),
            },
            locale,
            window,
            tokens,
        ))
    }

    fn render_import_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.import_modal.as_ref()?;
        let format = modal.format;
        let conflict = modal.conflict_mode;
        let stage_small = modal.stage_small_locally;
        let previewing = modal.previewing;
        let importing = modal.importing;
        let busy = importing || previewing;
        let file_inp = modal.file_path_input.clone();
        let text_ed = modal.inline_text_editor.clone();
        let previews = modal.preview_statements.clone();
        let status_msg = modal.status_message.clone();
        let err = modal.error.clone();
        let dismissible = !busy && self.app_state.read(cx).pending_confirmation.is_none();

        let format_select = styled_form_select(&modal.format_select, tokens, false)
            .id("imp-format-select")
            .disabled(busy);

        let conflict_select = styled_form_select(&modal.conflict_select, tokens, false)
            .id("imp-conflict-select")
            .disabled(busy);

        let local_fs = self
            .app_state
            .read(cx)
            .platform()
            .capabilities()
            .local_filesystem;
        let has_selected_file =
            modal.picked_file.is_some() || !file_inp.read(cx).value().trim().is_empty();

        let file_picker_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&file_inp).disabled(busy || !local_fs)),
            )
            .when(has_selected_file, |d| {
                d.child(
                    zql_icon_button("imp-clear-file", ComponentIconName::Close)
                        .disabled(busy)
                        .tooltip(TableWorkspaceMsg::BtnClearFile.get(locale))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(ref mut m) = this.import_modal {
                                m.picked_file = None;
                                m.file_path_input
                                    .update(cx, |i, cx| i.set_value("", window, cx));
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                Button::new("imp-browse-file")
                    .secondary()
                    .icon(IconName::FolderOpen)
                    .label(TableWorkspaceMsg::BtnBrowseFile.get(locale))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let loc = this.app_state.read(cx).locale();
                        let platform = this.app_state.read(cx).platform().clone();
                        let opts = FilePickOptions::new(
                            TableWorkspaceMsg::PromptChooseImportFile.get(loc),
                        )
                        .with_extensions(["csv", "xlsx", "xls", "json", "sql"]);
                        let weak = cx.entity().downgrade();
                        cx.spawn_in(window, async move |_, cx| {
                            match platform.pick_file(opts).await {
                                Ok(Some(picked)) => {
                                    let (display_label, ext) = match &picked {
                                        PickedFile::LocalPath(p) => (
                                            p.to_string_lossy().to_string(),
                                            p.extension()
                                                .and_then(|e| e.to_str())
                                                .map(|e| e.to_ascii_lowercase()),
                                        ),
                                        PickedFile::Bytes { file_name, .. } => (
                                            file_name.clone(),
                                            Path::new(file_name)
                                                .extension()
                                                .and_then(|e| e.to_str())
                                                .map(|e| e.to_ascii_lowercase()),
                                        ),
                                    };
                                    update_weak(&weak, cx, |this, window, cx| {
                                        if let Some(ref mut m) = this.import_modal {
                                            m.file_path_input.update(cx, |i, cx| {
                                                i.set_value(display_label, window, cx);
                                            });
                                            m.picked_file = Some(picked);
                                            m.error = None;
                                            if let Some(detected) =
                                                import_format_from_extension(ext.as_deref())
                                            {
                                                m.format = detected;
                                                m.format_select.update(cx, |sel, cx| {
                                                    sel.set_selected_value(&detected, window, cx);
                                                });
                                            }
                                            cx.notify();
                                        }
                                    });
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    update_weak(&weak, cx, |this, _, cx| {
                                        if let Some(ref mut m) = this.import_modal {
                                            m.error = Some(err.message);
                                        }
                                        cx.notify();
                                    });
                                }
                            }
                        })
                        .detach();
                    })),
            );

        let body = div()
            .id("imp-body-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    .child(
                        form_row()
                            .child(labeled_field(
                                TableWorkspaceMsg::ImportLabelFormat.get(locale),
                                format_select.into_any_element(),
                                None,
                                tokens,
                            ))
                            .child(labeled_field(
                                TableWorkspaceMsg::ImportLabelConflict.get(locale),
                                conflict_select.into_any_element(),
                                None,
                                tokens,
                            )),
                    )
                    .child(labeled_field(
                        TableWorkspaceMsg::ImportLabelLocalFile.get(locale),
                        file_picker_row.into_any_element(),
                        None,
                        tokens,
                    ))
                    .when(conflict != ImportConflictMode::Insert, |d| {
                        d.child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.warning))
                                .child(TableWorkspaceMsg::ImportDirectNotice.get(locale)),
                        )
                    })
                    .when(can_stage_import(format, conflict), |d| {
                        d.child(
                            Switch::new("imp-stage-toggle")
                                .checked(stage_small)
                                .disabled(busy)
                                .label(TableWorkspaceMsg::ImportStageSwitchLabel.get(locale))
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(ref mut m) = this.import_modal
                                        && !m.importing
                                        && !m.previewing
                                    {
                                        m.stage_small_locally = *checked;
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .child(labeled_field(
                        TableWorkspaceMsg::ImportLabelInlinePaste.get(locale),
                        div()
                            .h(px(136.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .overflow_hidden()
                            .child(
                                Editor::new(&text_ed)
                                    .h_full()
                                    .appearance(false)
                                    .bordered(false)
                                    .readonly(busy),
                            )
                            .into_any_element(),
                        None,
                        tokens,
                    ))
                    .when(!previews.is_empty(), |d| {
                        d.child(
                            div()
                                .id("imp-sql-preview")
                                .min_h_0()
                                .max_h(px(110.0))
                                .p(px(SPACE_MD))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .overflow_y_scrollbar()
                                .child(div().flex().flex_col().gap(px(SPACE_XS)).children(
                                    previews.into_iter().map(|s| {
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(s)
                                    }),
                                )),
                        )
                    })
                    .when_some(status_msg, |d, msg| {
                        d.child(inline_feedback_banner(true, msg, tokens))
                    })
                    .when_some(err, |d, msg| {
                        d.child(inline_feedback_banner(false, msg, tokens))
                    }),
            );

        let footer_left = Button::new("imp-preview-btn")
            .secondary()
            .icon(IconName::Eye)
            .label(TableWorkspaceMsg::BtnPreviewImportSql.get(locale))
            .loading(previewing)
            .disabled(busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.preview_import(window, cx);
            }))
            .into_any_element();

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("imp-cancel")
                    .ghost()
                    .label(CommonMsg::Cancel.get(locale))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.import_modal = None;
                        this.sync_local_modals(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("imp-go")
                    .primary()
                    .icon(IconName::Upload)
                    .label(TableWorkspaceMsg::BtnRunImport.get(locale))
                    .loading(importing)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_import(window, cx);
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        Some(
            ModalShell::new(
                "table-import",
                IconName::Upload,
                format_import_modal_title(&self.table_name, locale),
            )
            .locale(locale)
            .width(MODAL_WIDE_WIDTH)
            .max_height(640.0)
            .focus_handle(self.modal_focus.clone())
            .dismissible(dismissible)
            .body(body)
            .footer(Some(footer_left), Some(footer_right))
            .on_close(Rc::new(move |_, cx| {
                let _ = weak_close.update(cx, |this, cx| {
                    if this.app_state.read(cx).pending_confirmation.is_none()
                        && this
                            .import_modal
                            .as_ref()
                            .is_some_and(|m| !m.importing && !m.previewing)
                    {
                        this.import_modal = None;
                        this.sync_local_modals(cx);
                        cx.notify();
                    }
                });
            }))
            .render(window, tokens),
        )
    }
}

impl Render for TableWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, save_sc) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.locale(),
                state.effective_shortcut_display("sql.save"),
            )
        };
        let (
            editable,
            edit_disabled_reason,
            (ins_cnt, upd_cnt, del_cnt),
            can_undo,
            can_redo,
            row_count_loaded,
        ) = self.editable_table.read(cx).with_store(cx, |s| {
            (
                s.editable,
                s.edit_disabled_reason.clone(),
                s.pending_counts(),
                s.can_undo(),
                s.can_redo(),
                s.rows.len(),
            )
        });
        let has_changes = ins_cnt + upd_cnt + del_cnt > 0;
        let query_rules = self.query.rule_count();
        let entity = cx.entity().clone();
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let total_changes = ins_cnt + upd_cnt + del_cnt;

        // Top toolbar (hidden on wide screens >= 1200px because actions dock into HeaderDock).
        // On narrow screens (< 1200px), secondary actions collapse to icon + tooltip and primary
        // labels stay ultra-compact so `overflow_hidden` never clips English or CJK controls.
        let toolbar = (!is_docked).then(|| {
            let ro_tooltip = edit_disabled_reason.clone().unwrap_or_else(|| {
                TableWorkspaceMsg::FallbackNotEditableReason
                    .get(locale)
                    .into()
            });
            workspace_toolbar(&tokens)
                // Left: compact browse/edit actions
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            zql_tool_button(
                                "tw-query-builder",
                                IconName::ListFilter,
                                Some(
                                    if query_rules > 0 {
                                        format_short_filter_count(query_rules, locale)
                                    } else {
                                        TableWorkspaceMsg::ShortFilter.get(locale).to_string()
                                    }
                                    .into(),
                                ),
                            )
                            .tooltip(TableWorkspaceMsg::TooltipFilterSort.get(locale))
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_query_builder(window, cx);
                                },
                            )),
                        )
                        .child(
                            zql_icon_button("tw-export", IconName::Download)
                                .tooltip(TableWorkspaceMsg::ActionExport.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_export_modal(window, cx);
                                })),
                        )
                        .child(
                            zql_icon_button("tw-refresh", IconName::RefreshCw)
                                .tooltip(TableWorkspaceMsg::DockRefresh.get(locale))
                                .disabled(self.loading)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let cur = this.current_cursor.clone();
                                    let idx = this.page_index;
                                    this.load_page(cur, idx, window, cx);
                                })),
                        )
                        .when(editable, |d| {
                            d.child(hairline_v(14.0, &tokens))
                                .child(
                                    zql_tool_button(
                                        "tw-add-row",
                                        IconName::Plus,
                                        Some(TableWorkspaceMsg::ShortAddRow.get(locale).into()),
                                    )
                                    .tooltip(TableWorkspaceMsg::ActionAddRow.get(locale))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.editable_table
                                                .update(cx, |et, cx| et.insert_blank_row(cx));
                                        },
                                    )),
                                )
                                .child(
                                    zql_icon_button("tw-import", IconName::Upload)
                                        .tooltip(TableWorkspaceMsg::ActionImport.get(locale))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_import_modal(window, cx);
                                        })),
                                )
                        })
                        .child(hairline_v(14.0, &tokens))
                        .child(
                            zql_icon_button("tw-structure", IconName::TableProperties)
                                .tooltip(TableWorkspaceMsg::ActionStructure.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_object_detail_tab(cx);
                                })),
                        )
                        .when(!editable && !self.loading, |d| {
                            d.child(
                                div()
                                    .id("tw-ro-badge")
                                    .flex_shrink_0()
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(ro_tooltip.clone()).build(window, cx)
                                    })
                                    .child(tinted_badge(
                                        TableWorkspaceMsg::BadgeNotEditable.get(locale),
                                        tokens.warning,
                                        &tokens,
                                    )),
                            )
                        }),
                )
                // Right: staged edit actions (only visible when undo/redo or pending changes exist)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .when(can_undo || can_redo, |d| {
                            d.child(
                                zql_icon_button("tw-undo", IconName::Undo)
                                    .tooltip(TableWorkspaceMsg::ActionUndo.get(locale))
                                    .disabled(!can_undo)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editable_table.update(cx, |et, cx| et.undo(cx));
                                    })),
                            )
                            .child(
                                zql_icon_button("tw-redo", IconName::Redo)
                                    .tooltip(TableWorkspaceMsg::ActionRedo.get(locale))
                                    .disabled(!can_redo)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editable_table.update(cx, |et, cx| et.redo(cx));
                                    })),
                            )
                        })
                        .when((can_undo || can_redo) && has_changes, |d| {
                            d.child(hairline_v(14.0, &tokens))
                        })
                        .when(has_changes, |d| {
                            d.child(
                                Button::new("tw-discard")
                                    .ghost()
                                    .small()
                                    .label(TableWorkspaceMsg::ActionDiscardAll.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editable_table.update(cx, |et, cx| et.discard_all(cx));
                                    })),
                            )
                            .child(
                                Button::new("tw-commit")
                                    .primary()
                                    .small()
                                    .icon(IconName::Save)
                                    .label(format_commit_count(total_changes, locale))
                                    .tooltip(TableWorkspaceMsg::TooltipCommitChanges.get(locale))
                                    .disabled(!editable)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_commit_preview(window, cx);
                                    })),
                            )
                        }),
                )
        });

        // Pagination + on-demand COUNT(*) footer bar
        let has_active_filters = !self.query.filters.is_empty();
        let count_label: SharedString = if self.counting_rows {
            TableWorkspaceMsg::CountingRows.get(locale).into()
        } else if let Some(cnt) = self.exact_row_count {
            if self.count_is_filtered {
                format_filtered_count_recalc_label(cnt, locale).into()
            } else {
                format_count_recalc_label(cnt, locale).into()
            }
        } else if has_active_filters {
            TableWorkspaceMsg::BtnCountFilteredRows.get(locale).into()
        } else {
            TableWorkspaceMsg::BtnCountRows.get(locale).into()
        };

        let elapsed_dot_color = elapsed_accent(self.elapsed_ms, &tokens);

        // Same reading order as the SQL result grid: facts on the left, paging on the right.
        let footer = workspace_footer_bar(
            div()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(status_dot(elapsed_dot_color))
                .child(div().flex_shrink_0().child(format_page_summary(
                    self.page_index,
                    row_count_loaded,
                    locale,
                )))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(active_mono_font())
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("· {} ms", self.elapsed_ms)),
                )
                .child(
                    Button::new("tw-count-rows")
                        .ghost()
                        .small()
                        .icon(IconName::Hash)
                        .label(count_label)
                        .loading(self.counting_rows)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_on_demand_count(window, cx);
                        })),
                )
                .when_some(self.row_count_error.clone(), |d, err| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(ThemeTokens::color(tokens.warning))
                            .child(err),
                    )
                })
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .flex_shrink_0()
                .child(
                    Button::new("tw-page-size")
                        .ghost()
                        .small()
                        .label(format_page_size_label(self.page_size, locale))
                        .dropdown_caret(true)
                        .dropdown_menu({
                            let current_size = self.page_size;
                            move |mut menu: PopupMenu, _, _| {
                                for &sz in PAGE_SIZE_OPTIONS {
                                    let e = entity.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(format_page_size_label(sz, locale))
                                            .checked(current_size == sz)
                                            .on_click(move |_, window, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.request_page(
                                                        PageRequest {
                                                            query: this.query.clone(),
                                                            page_size: sz,
                                                            cursor: None,
                                                            page_index: 1,
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    );
                                }
                                menu
                            }
                        }),
                )
                .child(hairline_v(12.0, &tokens))
                .when(self.page_index > 1, |d| {
                    d.child(
                        Button::new("tw-first-page")
                            .ghost()
                            .small()
                            .label(TableWorkspaceMsg::BtnFirstPage.get(locale))
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.load_page(None, 1, window, cx);
                            })),
                    )
                })
                .child(
                    zql_icon_button("tw-prev-page", IconName::ChevronLeft)
                        .tooltip(TableWorkspaceMsg::BtnPrevPage.get(locale))
                        .disabled(self.prev_cursor.is_none() || self.loading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(prev) = this.prev_cursor.clone() {
                                let idx = this.page_index.saturating_sub(1).max(1);
                                this.load_page(Some(prev), idx, window, cx);
                            }
                        })),
                )
                .child(
                    zql_icon_button("tw-next-page", IconName::ChevronRight)
                        .tooltip(TableWorkspaceMsg::BtnNextPage.get(locale))
                        .disabled(!self.has_more || self.next_cursor.is_none() || self.loading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(next) = this.next_cursor.clone() {
                                let idx = this.page_index + 1;
                                this.load_page(Some(next), idx, window, cx);
                            }
                        })),
                )
                .into_any_element(),
            &tokens,
        );

        // ROW_GRID (28px) status-only Staging Strip (no duplicate primary button — honors wide HeaderDock contract)
        let staging_strip = has_changes.then(|| {
            let rail_accent = if del_cnt > 0 {
                tokens.danger
            } else if upd_cnt > 0 {
                tokens.warning
            } else {
                tokens.success
            };
            div()
                .id("tw-staging-strip")
                .relative()
                .w_full()
                .min_w_0()
                .h(px(ROW_GRID))
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(SPACE_LG))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(ThemeTokens::color(rail_accent)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .when(ins_cnt > 0, |d| {
                            d.child(tinted_badge(
                                format_badge_insert_count(ins_cnt, locale),
                                tokens.success,
                                &tokens,
                            ))
                        })
                        .when(upd_cnt > 0, |d| {
                            d.child(tinted_badge(
                                format_badge_modify_count(upd_cnt, locale),
                                tokens.warning,
                                &tokens,
                            ))
                        })
                        .when(del_cnt > 0, |d| {
                            d.child(tinted_badge(
                                format_badge_pending_delete_count(del_cnt, locale),
                                tokens.danger,
                                &tokens,
                            ))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(TableWorkspaceMsg::StagingStripHint.get(locale)),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            zql_tool_button(
                                "tw-staging-preview-link",
                                IconName::Eye,
                                Some(TableWorkspaceMsg::BtnSqlChangePreview.get(locale).into()),
                            )
                            .disabled(!editable)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_commit_preview(window, cx);
                                },
                            )),
                        )
                        .when(!save_sc.is_empty(), |d| d.child(kbd_chip(save_sc, &tokens))),
                )
        });

        // Syntax-highlighted active WHERE / ORDER BY pill strip (`CONTROL_SM = 24px` equal-height chips)
        let active_query_strip = (!self.query.filters.is_empty() || !self.query.sorts.is_empty())
            .then(|| {
                let hover_bg = ThemeTokens::color(tokens.surface_hover);
                let is_or = self.query.filter_logic == zql_core::FilterLogic::Or;
                let logic_label = if is_or { "OR" } else { "AND" };
                let logic_color = if is_or {
                    tokens.warning
                } else {
                    tokens.code_keyword
                };

                let mut pills = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_1()
                    .min_w_0();

                if !self.query.filters.is_empty() {
                    pills = pills.child(tinted_badge("WHERE", tokens.object_trigger, &tokens));
                }
                for (ix, rule) in self.query.filters.iter().enumerate() {
                    if ix > 0 {
                        pills = pills.child(tinted_badge(logic_label, logic_color, &tokens));
                    }
                    let (op_str, lit_opt) = filter_rule_syntax_parts(rule);
                    let is_null_op = matches!(
                        rule.operator,
                        FilterOperator::IsNull | FilterOperator::IsNotNull
                    );

                    let mut chip_content = div()
                        .max_w(px(280.0))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .text_size(px(FONT_SM))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(rule.column.clone()),
                        )
                        .child({
                            let mut op_el = div()
                                .flex_shrink_0()
                                .font_family(active_mono_font())
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(if is_null_op {
                                    tokens.warning
                                } else {
                                    tokens.code_keyword
                                }))
                                .child(op_str);
                            if is_null_op {
                                op_el = op_el.italic();
                            }
                            op_el
                        });

                    if let Some((lit, is_num)) = lit_opt {
                        chip_content = chip_content.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(active_mono_font())
                                .text_color(ThemeTokens::color(if is_num {
                                    tokens.code_number
                                } else {
                                    tokens.code_string
                                }))
                                .child(lit),
                        );
                    }

                    pills = pills.child(
                        div()
                            .h(px(CONTROL_SM))
                            .pl(px(SPACE_MD))
                            .pr(px(SPACE_2XS))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(chip_content)
                            .child(
                                div()
                                    .id(("tw-rm-filter", ix))
                                    .size(px(BADGE_HEIGHT))
                                    .rounded(ThemeTokens::radius_sm())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(ThemeTokens::color(tokens.text))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if ix < this.query.filters.len() {
                                            let mut query = this.query.clone();
                                            query.filters.remove(ix);
                                            this.apply_query(query, window, cx);
                                        }
                                    }))
                                    .child(Icon::new(ComponentIconName::Close).size(px(ICON_XS))),
                            ),
                    );
                }

                if !self.query.sorts.is_empty() {
                    if !self.query.filters.is_empty() {
                        pills = pills.child(hairline_v(14.0, &tokens));
                    }
                    pills = pills.child(tinted_badge("ORDER BY", tokens.object_sequence, &tokens));
                }
                for (ix, sort) in self.query.sorts.iter().enumerate() {
                    let (dir_str, dir_accent) = match sort.direction {
                        zql_core::SortDirection::Asc => ("↑ ASC", tokens.primary),
                        zql_core::SortDirection::Desc => ("↓ DESC", tokens.object_routine),
                    };
                    let (dfg, dbg, dborder) = tokens.badge_tint(dir_accent);
                    pills = pills.child(
                        div()
                            .h(px(CONTROL_SM))
                            .pl(px(SPACE_MD))
                            .pr(px(SPACE_2XS))
                            .rounded(ThemeTokens::radius_md())
                            .bg(dbg)
                            .border_1()
                            .border_color(dborder)
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .max_w(px(220.0))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .text_size(px(FONT_SM))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(sort.column.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(active_mono_font())
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(dfg)
                                            .child(dir_str),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("tw-rm-sort", ix))
                                    .size(px(BADGE_HEIGHT))
                                    .rounded(ThemeTokens::radius_sm())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(dfg)
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(ThemeTokens::color(tokens.text))
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if ix < this.query.sorts.len() {
                                            let mut query = this.query.clone();
                                            query.sorts.remove(ix);
                                            this.apply_query(query, window, cx);
                                        }
                                    }))
                                    .child(Icon::new(ComponentIconName::Close).size(px(ICON_XS))),
                            ),
                    );
                }
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px(px(SPACE_LG))
                    .py(px(SPACE_SM))
                    .bg(ThemeTokens::color(tokens.surface))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_MD))
                    .child(pills)
                    .child(
                        Button::new("tw-clear-all-query")
                            .ghost()
                            .small()
                            .label(TableWorkspaceMsg::BtnClearAllQuery.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let mut query = this.query.clone();
                                query.filters.clear();
                                query.sorts.clear();
                                this.apply_query(query, window, cx);
                            })),
                    )
            });

        // Page turns keep the previous rows on screen (dimmed); the full-panel spinner is only for the
        // first load, when there is nothing to keep.
        let has_page = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| !s.columns.is_empty());
        let keep_stale_page = self.loading && has_page;
        let body =
            if self.loading && !has_page {
                PanelLoading::render(TableWorkspaceMsg::LoadingTableData.get(locale), &tokens)
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .when_some(self.load_error.clone(), |d, err| {
                        d.child(div().flex_shrink_0().p(px(SPACE_MD)).child(
                            ErrorBanner::render_for(
                                "tw-retry-load",
                                err,
                                Some(cx.listener(|this, _, window, cx| {
                                    let cur = this.current_cursor.clone();
                                    let idx = this.page_index;
                                    this.load_page(cur, idx, window, cx);
                                })),
                                locale,
                                &tokens,
                            ),
                        ))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.editable_table.clone())
                            .when(keep_stale_page, |d| {
                                d.child(stale_content_overlay("tw-stale-progress", &tokens))
                            }),
                    )
                    .into_any_element()
            };

        let commit_modal = self.render_commit_modal(window, &tokens, locale, cx);
        let export_modal = self.render_export_modal(window, &tokens, locale, cx);
        let import_modal = self.render_import_modal(window, &tokens, locale, cx);
        let conflict_modal = self.conflict_modal.as_ref().map(|c| {
            let weak_cancel = cx.weak_entity();
            render_conflict_resolution_modal_for(
                c,
                &self.modal_focus,
                window,
                &tokens,
                locale,
                cx.listener(|this, _, window, cx| this.resolve_conflict(true, window, cx)),
                cx.listener(|this, _, window, cx| this.resolve_conflict(false, window, cx)),
                Rc::new(move |_, cx| {
                    let _ = weak_cancel.update(cx, |this, cx| {
                        this.conflict_modal = None;
                        this.sync_local_modals(cx);
                        cx.notify();
                    });
                }),
            )
        });

        div()
            .id("table-workspace-root")
            .key_context("EditableTable")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SaveActiveTab, window, cx| {
                this.open_commit_preview(window, cx);
            }))
            .on_action(cx.listener(|this, _: &TableUndo, _, cx| {
                if this.commit_modal.is_none() && this.conflict_modal.is_none() {
                    this.editable_table.update(cx, |et, cx| et.undo(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &TableRedo, _, cx| {
                if this.commit_modal.is_none() && this.conflict_modal.is_none() {
                    this.editable_table.update(cx, |et, cx| et.redo(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.app_state.read(cx).pending_confirmation.is_some() {
                    cx.propagate();
                } else if this
                    .import_modal
                    .as_ref()
                    .is_some_and(|m| !m.importing && !m.previewing)
                {
                    this.import_modal = None;
                    this.sync_local_modals(cx);
                    cx.notify();
                } else if this.export_modal.as_ref().is_some_and(|m| !m.exporting) {
                    this.export_modal = None;
                    this.sync_local_modals(cx);
                    cx.notify();
                } else if this.conflict_modal.is_some() {
                    this.conflict_modal = None;
                    this.sync_local_modals(cx);
                    cx.notify();
                } else if this.commit_modal.as_ref().is_some_and(|m| !m.committing) {
                    this.commit_modal = None;
                    this.sync_local_modals(cx);
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .when_some(toolbar, |d, tb| d.child(tb))
            .when_some(staging_strip, |d, strip| d.child(strip))
            .when_some(active_query_strip, |d, strip| d.child(strip))
            .child(body)
            .child(footer)
            .child(self.query_builder.clone())
            .when_some(commit_modal, |d, m| d.child(m))
            .when_some(conflict_modal, |d, m| d.child(m))
            .when_some(export_modal, |d, m| d.child(m))
            .when_some(import_modal, |d, m| d.child(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_pending_query_stash_and_take_roundtrip() {
        let q = TableQuery {
            filters: vec![TableFilterRule {
                column: "id".into(),
                operator: FilterOperator::Eq,
                value: Some("7".into()),
                second_value: None,
                values: vec![],
            }],
            sorts: vec![],
            filter_logic: zql_core::FilterLogic::And,
        };
        stash_pending_table_query(5, Some("public"), "Users", q.clone());
        let taken = take_pending_table_query(5, Some("PUBLIC"), "users").unwrap();
        assert_eq!(taken, q);
        assert!(take_pending_table_query(5, Some("public"), "users").is_none());
    }

    #[test]
    fn staging_does_not_replace_skip_or_upsert_with_inserts() {
        for format in [ImportFormat::Csv, ImportFormat::Json] {
            assert!(can_stage_import(format, ImportConflictMode::Insert));
            assert!(!can_stage_import(format, ImportConflictMode::Skip));
            assert!(!can_stage_import(format, ImportConflictMode::Upsert));
        }
        assert!(!can_stage_import(
            ImportFormat::Sql,
            ImportConflictMode::Insert
        ));
    }

    #[test]
    fn page_sizes_and_export_formats_match_spec() {
        assert_eq!(PAGE_SIZE_OPTIONS, &[50, 100, 200, 500]);
        assert_eq!(ALL_EXPORT_FORMATS.len(), 6);
        assert_eq!(ALL_IMPORT_FORMATS.len(), 4);

        let items = ExportFormatSelectItem::all();
        assert_eq!(items.len(), ALL_EXPORT_FORMATS.len());
        for (i, &(fmt, lbl)) in ALL_EXPORT_FORMATS.iter().enumerate() {
            assert_eq!(ExportFormatSelectItem::index_of(fmt), i);
            assert_eq!(items[i].value(), &fmt);
            assert_eq!(items[i].title().as_ref(), lbl);
        }
    }

    #[test]
    fn import_select_items_and_extension_detection_stay_in_sync() {
        let fmt_items = import_format_items();
        assert_eq!(fmt_items.len(), ALL_IMPORT_FORMATS.len());
        for (i, &(fmt, lbl)) in ALL_IMPORT_FORMATS.iter().enumerate() {
            assert_eq!(import_format_index(fmt), i);
            assert_eq!(fmt_items[i].value(), &fmt);
            assert_eq!(fmt_items[i].title().as_ref(), lbl);
        }

        assert_eq!(
            import_format_from_extension(Some("csv")),
            Some(ImportFormat::Csv)
        );
        assert_eq!(
            import_format_from_extension(Some("CSV")),
            Some(ImportFormat::Csv)
        );
        assert_eq!(
            import_format_from_extension(Some("xlsx")),
            Some(ImportFormat::Xlsx)
        );
        assert_eq!(
            import_format_from_extension(Some("XLS")),
            Some(ImportFormat::Xlsx)
        );
        assert_eq!(
            import_format_from_extension(Some("json")),
            Some(ImportFormat::Json)
        );
        assert_eq!(
            import_format_from_extension(Some("sql")),
            Some(ImportFormat::Sql)
        );
        assert_eq!(import_format_from_extension(Some("txt")), None);
        assert_eq!(import_format_from_extension(None), None);

        for &loc in Locale::ALL {
            let cm_items = import_conflict_mode_items(loc);
            assert_eq!(cm_items.len(), ALL_IMPORT_CONFLICT_MODES.len());
            for (i, &mode) in ALL_IMPORT_CONFLICT_MODES.iter().enumerate() {
                assert_eq!(import_conflict_mode_index(mode), i);
                assert_eq!(cm_items[i].value(), &mode);
                let title = cm_items[i].title();
                assert!(!title.is_empty());
                if loc == Locale::En {
                    assert!(
                        !zql_core::i18n::contains_cjk(title.as_ref()),
                        "English conflict mode option should not contain CJK: {title}"
                    );
                }
            }
        }
    }

    #[test]
    fn multi_row_conflict_detector_identifies_changed_or_deleted_row() {
        let mut orig = HashMap::new();
        orig.insert("id".into(), CellValue::Int(1));
        orig.insert("name".into(), CellValue::String("Alice".into()));

        assert!(!is_row_conflicting(&orig, Some(&orig)));
        assert!(is_row_conflicting(&orig, None));

        let mut modified = orig.clone();
        modified.insert("name".into(), CellValue::String("Bob".into()));
        assert!(is_row_conflicting(&orig, Some(&modified)));
    }

    #[test]
    fn resolves_conflict_locator_from_key_token_and_change_index() {
        let updates = vec!["loc_u0".to_string(), "loc_u1".to_string()];
        let deletes = vec!["loc_d0".to_string()];

        // key_token takes direct precedence
        let by_token = DataEditConflictDetail {
            change_index: Some(0),
            key_token: Some("loc_u1".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_conflict_locator(1, &updates, &deletes, Some(&by_token)).as_deref(),
            Some("loc_u1")
        );

        // change_index maps across inserts -> updates -> deletes
        let by_upd_idx = DataEditConflictDetail {
            change_index: Some(2),
            key_token: None,
            ..Default::default()
        };
        assert_eq!(
            resolve_conflict_locator(1, &updates, &deletes, Some(&by_upd_idx)).as_deref(),
            Some("loc_u1")
        );

        let by_del_idx = DataEditConflictDetail {
            change_index: Some(3),
            key_token: None,
            ..Default::default()
        };
        assert_eq!(
            resolve_conflict_locator(1, &updates, &deletes, Some(&by_del_idx)).as_deref(),
            Some("loc_d0")
        );

        assert_eq!(resolve_conflict_locator(1, &updates, &deletes, None), None);
    }

    #[test]
    fn p2_05_parse_export_max_rows_rejects_invalid_and_zero_inputs() {
        assert_eq!(parse_export_max_rows("", Locale::En), Ok(None));
        assert_eq!(parse_export_max_rows("   ", Locale::En), Ok(None));
        assert_eq!(parse_export_max_rows("5000", Locale::En), Ok(Some(5000)));
        assert!(parse_export_max_rows("0", Locale::En).is_err());
        assert!(parse_export_max_rows("-10", Locale::En).is_err());
        assert!(parse_export_max_rows("10,000", Locale::En).is_err());
        assert!(parse_export_max_rows("abc", Locale::En).is_err());
    }

    #[test]
    fn p2_04_build_filtered_count_sql_carries_typed_filters_and_escapes_like() {
        let cols = vec![
            ColumnInfo {
                name: "age".into(),
                type_name: "INTEGER".into(),
                column_size: None,
                decimal_digits: None,
                nullable: false,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "name".into(),
                type_name: "VARCHAR(100)".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "duration".into(),
                type_name: "INTERVAL".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "location".into(),
                type_name: "POINT".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
        ];
        let query = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![
                TableFilterRule {
                    column: "AGE".into(), // case-insensitive -> canonical "age"
                    operator: FilterOperator::Gte,
                    value: Some("18".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "name".into(),
                    operator: FilterOperator::Contains,
                    value: Some("a_b%".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "duration".into(),
                    operator: FilterOperator::Eq,
                    value: Some("1 day".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "location".into(),
                    operator: FilterOperator::Eq,
                    value: Some("(1,2)".into()),
                    second_value: None,
                    values: vec![],
                },
            ],
            sorts: vec![],
        };
        let (sql, params) = build_filtered_count_sql(
            DbType::PostgreSql,
            Some("public"),
            "users",
            &query,
            &cols,
            Locale::En,
        )
        .expect("filtered count sql");
        assert!(sql.starts_with("SELECT COUNT(*) FROM \"public\".\"users\" WHERE "));
        assert!(sql.contains("\"age\" >= :p_0"));
        assert!(sql.contains("LIKE :p_1 ESCAPE '\\'"));
        // INTERVAL and POINT must NOT be classified as INT; they must cast to TEXT on PostgreSQL
        assert!(
            sql.contains("CAST(\"duration\" AS TEXT) = :p_2"),
            "sql={sql}"
        );
        assert!(
            sql.contains("CAST(\"location\" AS TEXT) = :p_3"),
            "sql={sql}"
        );
        assert_eq!(params.get("p_0"), Some(&CellValue::Int(18)));
        assert_eq!(
            params.get("p_1"),
            Some(&CellValue::String("%a\\_b\\%%".into()))
        );
        assert_eq!(params.get("p_2"), Some(&CellValue::String("1 day".into())));
        assert_eq!(params.get("p_3"), Some(&CellValue::String("(1,2)".into())));

        // Empty column name and unknown column name must return BadRequest
        let empty_col_q = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![TableFilterRule {
                column: "   ".into(),
                operator: FilterOperator::Eq,
                value: Some("1".into()),
                second_value: None,
                values: vec![],
            }],
            sorts: vec![],
        };
        assert!(
            build_filtered_count_sql(
                DbType::PostgreSql,
                Some("public"),
                "users",
                &empty_col_q,
                &cols,
                Locale::En,
            )
            .is_err()
        );
        let unknown_col_q = TableQuery {
            filter_logic: FilterLogic::And,
            filters: vec![TableFilterRule {
                column: "nonexistent_col".into(),
                operator: FilterOperator::Eq,
                value: Some("1".into()),
                second_value: None,
                values: vec![],
            }],
            sorts: vec![],
        };
        assert!(
            build_filtered_count_sql(
                DbType::PostgreSql,
                Some("public"),
                "users",
                &unknown_col_q,
                &cols,
                Locale::En,
            )
            .is_err()
        );

        // Leading-zero and NaN/inf filter pills are quoted as strings, not bare numbers
        let (_, lit_zip) = filter_rule_syntax_parts(&TableFilterRule {
            column: "zip".into(),
            operator: FilterOperator::Eq,
            value: Some("00123".into()),
            second_value: None,
            values: vec![],
        });
        assert_eq!(lit_zip, Some(("'00123'".into(), false)));
        let (_, lit_nan) = filter_rule_syntax_parts(&TableFilterRule {
            column: "tag".into(),
            operator: FilterOperator::Eq,
            value: Some("NaN".into()),
            second_value: None,
            values: vec![],
        });
        assert_eq!(lit_nan, Some(("'NaN'".into(), false)));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn p2_05_load_import_source_rejects_oversized_inline_and_file_payloads() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let platform = zql_client_local::DesktopPlatformBridge::new();

        // Inline within limit succeeds; exceeding limit fails
        let small = rt
            .block_on(load_import_source_with_limit(
                ImportSource::Inline(b"id,name\n1,a\n".to_vec()),
                &platform,
                16,
                Locale::En,
            ))
            .expect("small inline payload");
        assert_eq!(small, b"id,name\n1,a\n");

        let huge_inline = rt.block_on(load_import_source_with_limit(
            ImportSource::Inline(vec![b'x'; 17]),
            &platform,
            16,
            Locale::En,
        ));
        assert!(huge_inline.is_err(), "oversized inline payload must error");

        // Browser-picked bytes within limit succeed; exceeding limit fails
        let small_bytes = rt
            .block_on(load_import_source_with_limit(
                ImportSource::PickedBytes {
                    file_name: "web.csv".into(),
                    bytes: b"a,b\n1,2\n".to_vec(),
                },
                &platform,
                16,
                Locale::En,
            ))
            .expect("small picked bytes");
        assert_eq!(small_bytes, b"a,b\n1,2\n");

        let huge_bytes = rt.block_on(load_import_source_with_limit(
            ImportSource::PickedBytes {
                file_name: "huge.csv".into(),
                bytes: vec![b'y'; 17],
            },
            &platform,
            16,
            Locale::En,
        ));
        assert!(huge_bytes.is_err(), "oversized picked bytes must error");

        // Real temp files via DesktopPlatformBridge::read_file_bytes: within limit succeeds, exceeding fails
        let tmp_dir =
            std::env::temp_dir().join(format!("zql-imp-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let small_path = tmp_dir.join("small.csv");
        let big_path = tmp_dir.join("big.csv");
        std::fs::write(&small_path, b"a,b\n1,2\n").expect("write small file");
        std::fs::write(&big_path, vec![b'z'; 32]).expect("write big file");

        let ok_file = rt
            .block_on(load_import_source_with_limit(
                ImportSource::LocalPath(small_path),
                &platform,
                16,
                Locale::En,
            ))
            .expect("small file within limit");
        assert_eq!(ok_file, b"a,b\n1,2\n");

        let err_file = rt.block_on(load_import_source_with_limit(
            ImportSource::LocalPath(big_path),
            &platform,
            16,
            Locale::En,
        ));
        assert!(err_file.is_err(), "oversized file must be rejected");

        let missing = rt.block_on(load_import_source(
            ImportSource::LocalPath(tmp_dir.join("missing.csv")),
            &platform,
            Locale::En,
        ));
        assert!(missing.is_err());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn client_table_data_server_signed_locators_edit_import_export_and_incoming_fks() {
        use crate::editable_table::StagedEditStore;
        use zql_client_local::LocalWorkbenchClient;
        use zql_core::{ConnectionRequest, DriverMode, Environment};
        use zql_ops::AppServices;
        use zql_store::{AppHome, CryptoService, Store};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        let dir = tempfile::tempdir().expect("tempdir");
        let home = AppHome::new(dir.path().to_path_buf());
        home.ensure_dirs().expect("ensure dirs");
        let crypto = Arc::new(CryptoService::new("zql-ui-table-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open store"));
        let services = AppServices::from_store(store);
        let client: Arc<dyn WorkbenchClient> = Arc::new(LocalWorkbenchClient::new(services));

        rt.block_on(async move {
            let db_path = dir.path().join("table_ws_e2e.sqlite");
            let conn = client
                .connections()
                .create(ConnectionRequest {
                    name: "table-e2e".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                    username: String::new(),
                    password: None,
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: None,
                    description: None,
                    ssh: None,
                })
                .await
                .expect("create sqlite conn");

            for ddl in [
                "CREATE TABLE parents (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
                "CREATE TABLE children (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parents(id))",
                "INSERT INTO parents (id, name) VALUES (1, 'Alpha')",
            ] {
                client
                    .sql()
                    .execute(SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: ddl.into(),
                        ..Default::default()
                    })
                    .await
                    .expect("seed sql");
            }

            // 1. Server-signed row_locators returned by browse_table work directly for commit without client HMAC signing.
            let page = client
                .table_data()
                .browse_table(TableDataRequest {
                    connection_id: conn.id,
                    schema_name: Some("main".into()),
                    table_name: "parents".into(),
                    page_size: Some(50),
                    cursor: None,
                    offset: None,
                    query: TableQuery::default(),
                    actor: None,
                })
                .await
                .expect("browse_table");
            assert!(page.editable);
            assert_eq!(page.row_locators.len(), 1);
            assert!(
                page.row_locators[0].is_some(),
                "browse_table must populate server-signed row_locators"
            );

            let mut staged = StagedEditStore::default();
            staged.load_page(DbType::Sqlite, page, Vec::new());
            assert!(staged.set_cell(0, 1, CellValue::from("Beta")));
            let batch = staged.to_change_batch(conn.id, None).expect("change batch");

            let preview = client
                .table_data()
                .preview_changes(batch.clone())
                .await
                .expect("preview_changes");
            assert_eq!(preview.update_count, 1);

            let committed = client
                .table_data()
                .commit_changes(batch)
                .await
                .expect("commit_changes");
            assert_eq!(committed.updated, 1);

            // 2. Preview & execute CSV import via TableDataApi.
            let csv_bytes = b"id,name\n2,Gamma\n".to_vec();
            let imp_preview = client
                .table_data()
                .preview_import_table(ImportRequest {
                    connection_id: conn.id,
                    schema_name: Some("main".into()),
                    table_name: "parents".into(),
                    format: ImportFormat::Csv,
                    conflict_mode: ImportConflictMode::Insert,
                    payload: csv_bytes.clone(),
                    production_confirmation: None,
                    actor: None,
                })
                .await
                .expect("preview_import_table");
            assert_eq!(imp_preview.row_count, 1);
            assert!(!imp_preview.statements.is_empty());

            let imp_res = client
                .table_data()
                .import_table(ImportRequest {
                    connection_id: conn.id,
                    schema_name: Some("main".into()),
                    table_name: "parents".into(),
                    format: ImportFormat::Csv,
                    conflict_mode: ImportConflictMode::Insert,
                    payload: csv_bytes,
                    production_confirmation: None,
                    actor: None,
                })
                .await
                .expect("import_table");
            assert_eq!(imp_res.rows_imported, 1);

            // 3. Export via TableDataApi (both BrowserDownload artifact & LocalFile).
            let artifact_out = client
                .table_data()
                .export_table(
                    TableExportRequest {
                        connection_id: conn.id,
                        schema_name: Some("main".into()),
                        table_name: "parents".into(),
                        format: ExportFormat::Csv,
                        query: TableQuery::default(),
                        csv_bom: false,
                        max_rows: Some(100),
                        production_confirmation: None,
                        actor: None,
                    },
                    ExportTarget::BrowserDownload {
                        suggested_name: "parents.csv".into(),
                    },
                )
                .await
                .expect("export artifact");
            match artifact_out {
                ExportOutcome::Artifact(art) => {
                    let csv_text = String::from_utf8_lossy(&art.bytes);
                    assert!(csv_text.contains("Beta"));
                    assert!(csv_text.contains("Gamma"));
                }
                ExportOutcome::SavedToFile { .. } => panic!("expected Artifact for BrowserDownload"),
            }

            // 4. Inbound physical foreign keys are resolved via MetadataApi::incoming_foreign_keys.
            let incoming = client
                .metadata()
                .incoming_foreign_keys(conn.id, Some("main".into()), "parents".into())
                .await
                .expect("incoming_foreign_keys");
            assert!(
                incoming
                    .iter()
                    .any(|fk| fk.referenced_table.eq_ignore_ascii_case("children")),
                "expected inbound FK from children -> parents, got {incoming:?}"
            );
        });
    }
}
