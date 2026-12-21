use crate::style::tool_button;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    base::input::{Diagnostic, DiagnosticSeverity, Position},
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, GutterStyle, InputEvent},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, px,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use zql_core::{
    DbType, SchemaObjectKind,
    join_inference::{
        JoinColumn, JoinTable, RelationKnowledge, canonical_relation_key, infer_join_conditions,
        join_condition_text,
    },
    models::TableRelationPair,
    unknown_objects::{KnownSchemaObjects, UnknownObjectMark, find_unknown_objects},
};
use zql_dialects::{SqlFormatter, SqlSplitter};
use zql_engine::{EngineHub, TableRelationsView};
use zql_ui_shell::{
    AppState, BREADCRUMB_HEIGHT, CONTROL_SM, CatalogObjectItem, DocumentTab, DocumentTabId,
    EditorCursorStatus, FONT_MD, FONT_SM, FONT_XS, ICON_SM, ICON_XS, ROW_MENU, SPACE_2XS, SPACE_LG,
    SPACE_MD, SPACE_SM, SPACE_XS, STATUS_BAR_HEIGHT, SchemaCatalog, ThemeTokens, WorkbenchEvent,
    shortcuts::{GoToDefinition, TriggerCompletion},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub insert_text: String,
    pub kind: &'static str,
    pub detail: Option<String>,
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "JOIN", "LEFT JOIN", "INNER JOIN", "RIGHT JOIN", "FULL JOIN",
    "CROSS JOIN", "ON", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OFFSET", "FETCH FIRST",
    "INSERT INTO", "VALUES", "UPDATE", "SET", "DELETE FROM", "CREATE TABLE", "ALTER TABLE",
    "DROP TABLE", "CREATE INDEX", "DISTINCT", "UNION", "UNION ALL", "CASE WHEN", "THEN", "ELSE",
    "END", "AS", "AND", "OR", "NOT", "IN", "EXISTS", "BETWEEN", "LIKE", "IS NULL", "IS NOT NULL",
    "WITH", "RECURSIVE", "OVER", "PARTITION BY",
];

const COMMON_SQL_FUNCTIONS: &[&str] = &[
    "COUNT(*)", "SUM()", "AVG()", "MIN()", "MAX()", "COALESCE()", "NULLIF()", "CAST()",
    "LOWER()", "UPPER()", "TRIM()", "SUBSTR()", "LENGTH()", "ROUND()", "ABS()", "ROW_NUMBER()",
    "RANK()", "DENSE_RANK()", "LAG()", "LEAD()",
];

/// Dialect-specific SQL functions offered alongside common SQL functions in autocomplete.
pub fn dialect_sql_functions(db_type: DbType) -> &'static [&'static str] {
    match db_type {
        DbType::PostgreSql => &[
            "NOW()", "CURRENT_TIMESTAMP", "DATE_TRUNC()", "TO_CHAR()", "TO_TIMESTAMP()",
            "STRING_AGG()", "ARRAY_AGG()", "JSONB_EXTRACT_PATH_TEXT()", "JSONB_BUILD_OBJECT()",
            "UNNEST()", "GENERATE_SERIES()", "ILIKE", "EXTRACT()", "AGE()",
        ],
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => &[
            "NOW()", "CURDATE()", "DATE_FORMAT()", "STR_TO_DATE()", "DATEDIFF()", "DATE_ADD()",
            "IFNULL()", "IF()", "GROUP_CONCAT()", "CONCAT()", "CONCAT_WS()", "JSON_EXTRACT()",
            "JSON_OBJECT()", "SUBSTRING_INDEX()", "FIND_IN_SET()",
        ],
        DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle => &[
            "SYSDATE", "SYSTIMESTAMP", "NVL()", "NVL2()", "DECODE()", "TO_DATE()", "TO_CHAR()",
            "TO_NUMBER()", "TRUNC()", "ADD_MONTHS()", "MONTHS_BETWEEN()", "LISTAGG()",
            "REGEXP_LIKE()", "INSTR()", "WM_CONCAT()",
        ],
        DbType::SqlServer => &[
            "GETDATE()", "SYSDATETIME()", "ISNULL()", "IIF()", "DATEADD()", "DATEDIFF()",
            "FORMAT()", "CONVERT()", "STRING_AGG()", "STUFF()", "CHARINDEX()", "PATINDEX()",
            "JSON_VALUE()", "OPENJSON()",
        ],
        DbType::Sqlite => &[
            "DATETIME()", "DATE()", "STRFTIME()", "IFNULL()", "GROUP_CONCAT()", "JSON_EXTRACT()",
            "JSON_GROUP_ARRAY()", "PRINTF()", "INSTR()", "SUBSTR()", "TYPEOF()", "TOTAL()",
        ],
        DbType::ClickHouse => &[
            "now()", "today()", "toStartOfDay()", "toStartOfHour()", "toDateTime()", "toDate()",
            "uniqExact()", "quantile()", "argMax()", "argMin()", "groupArray()", "arrayJoin()",
            "multiIf()", "JSONExtractString()", "formatDateTime()",
        ],
        DbType::H2 => &[
            "CURRENT_TIMESTAMP", "FORMATDATETIME()", "PARSEDATETIME()", "DATEADD()", "DATEDIFF()",
            "IFNULL()", "GROUP_CONCAT()", "STRINGDECODE()", "CONCAT_WS()", "REGEXP_REPLACE()",
        ],
    }
}

/// Convert a `TableRelationsView` + loaded foreign keys into a `RelationKnowledge` structure
/// ready for `infer_join_conditions`.
pub fn build_relation_knowledge(
    view: Option<&TableRelationsView>,
    fk_pairs: &[TableRelationPair],
) -> RelationKnowledge {
    let mut knowledge = RelationKnowledge::default();
    let mut seen_confirmed = HashSet::new();

    if let Some(v) = view {
        for rec in &v.decided {
            if rec.status.eq_ignore_ascii_case("CONFIRMED") {
                let key = canonical_relation_key(
                    &rec.left_table,
                    &rec.left_column,
                    &rec.right_table,
                    &rec.right_column,
                );
                if seen_confirmed.insert(key) {
                    knowledge.confirmed.push(TableRelationPair {
                        left_table: rec.left_table.clone(),
                        left_column: rec.left_column.clone(),
                        right_table: rec.right_table.clone(),
                        right_column: rec.right_column.clone(),
                    });
                }
            } else if rec.status.eq_ignore_ascii_case("REJECTED") {
                let key = canonical_relation_key(
                    &rec.left_table,
                    &rec.left_column,
                    &rec.right_table,
                    &rec.right_column,
                );
                knowledge.rejected_keys.insert(key);
            }
        }
        knowledge.mined = v.mined.clone();
    }

    // Foreign keys discovered from ObjectDetail act as confirmed relations unless explicitly rejected
    for fk in fk_pairs {
        let key = canonical_relation_key(
            &fk.left_table,
            &fk.left_column,
            &fk.right_table,
            &fk.right_column,
        );
        if !knowledge.rejected_keys.contains(&key) && seen_confirmed.insert(key) {
            knowledge.confirmed.push(fk.clone());
        }
    }

    knowledge
}

/// Compute metadata-driven SQL completions (backwards-compatible wrapper).
pub fn compute_sql_completions(
    sql: &str,
    catalog: Option<&SchemaCatalog>,
    table_columns: &[(String, Vec<JoinColumn>)],
    prefix: &str,
) -> Vec<CompletionItem> {
    let empty_pks = HashMap::new();
    compute_sql_completions_rich(
        sql,
        catalog,
        table_columns,
        &empty_pks,
        None,
        DbType::PostgreSql,
        prefix,
    )
}

/// Rich metadata-driven SQL completions:
/// - 4-tier smart JOIN suggestions backed by real `primary_keys` + `RelationKnowledge`
///   (confirmed relations, FK metadata, SQL history mining, rejection suppression)
/// - Dot-qualified `alias.` / `table.` column lookup
/// - Schema objects (tables/views/procedures/functions/sequences)
/// - Referenced table columns
/// - Dialect-aware SQL functions & SQL keywords
#[allow(clippy::too_many_arguments)]
pub fn compute_sql_completions_rich(
    sql_before_cursor: &str,
    catalog: Option<&SchemaCatalog>,
    table_columns: &[(String, Vec<JoinColumn>)],
    table_primary_keys: &HashMap<String, Vec<String>>,
    knowledge: Option<&RelationKnowledge>,
    db_type: DbType,
    prefix: &str,
) -> Vec<CompletionItem> {
    let needle = prefix.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    let mut seen_labels: HashSet<String> = HashSet::new();

    let mut push_unique = |item: CompletionItem| {
        let key = format!("{}:{}", item.kind, item.label.to_ascii_lowercase());
        if seen_labels.insert(key) {
            out.push(item);
        }
    };

    // 1. Check dot-qualified completion: `qualifier.<prefix>`
    let qualifier_before_dot = qualifier_before_cursor_dot(sql_before_cursor, prefix);
    if let Some(qual) = qualifier_before_dot {
        let aliases = extract_table_aliases(sql_before_cursor);
        let resolved_table = aliases
            .get(&qual.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| qual.clone());
        for (tbl, cols) in table_columns {
            if tbl.eq_ignore_ascii_case(&resolved_table) {
                for c in cols {
                    if needle.is_empty() || c.name.to_ascii_lowercase().contains(&needle) {
                        push_unique(CompletionItem {
                            label: c.name.clone(),
                            insert_text: c.name.clone(),
                            kind: "COL",
                            detail: Some(format!("{tbl}.{}", c.col_type.as_deref().unwrap_or(""))),
                        });
                    }
                }
            }
        }
        // Also check schema.<object>
        if let Some(cat) = catalog
            && cat
                .schemas
                .iter()
                .any(|sc| sc.eq_ignore_ascii_case(&qual))
        {
            for item in cat.all_items() {
                if needle.is_empty() || item.name.to_ascii_lowercase().contains(&needle) {
                    push_unique(CompletionItem {
                        label: item.name.clone(),
                        insert_text: item.name.clone(),
                        kind: if item.kind.is_some() { "OBJ" } else { "TABLE" },
                        detail: item.comment.clone(),
                    });
                }
            }
        }
        out.truncate(18);
        return out;
    }

    // 2. Smart JOIN condition suggestion when user types `JOIN <table> [alias] ON`
    let upper_trim = sql_before_cursor.trim_end().to_ascii_uppercase();
    if (upper_trim.ends_with(" ON") || upper_trim.ends_with("\nON") || upper_trim.ends_with("\tON"))
        && table_columns.len() >= 2
    {
        let aliases_by_table = extract_qualifier_by_table(sql_before_cursor);
        let pks_for = |tbl: &str, cols: &[JoinColumn]| -> Vec<String> {
            if let Some(pks) = table_primary_keys.get(&tbl.to_ascii_lowercase())
                && !pks.is_empty()
            {
                return pks.clone();
            }
            cols.iter()
                .filter(|c| c.name.eq_ignore_ascii_case("id"))
                .map(|c| c.name.clone())
                .collect()
        };

        let last = &table_columns[table_columns.len() - 1];
        let joined = JoinTable {
            qualifier: aliases_by_table
                .get(&last.0.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| last.0.clone()),
            name: last.0.clone(),
            columns: last.1.clone(),
            primary_keys: pks_for(&last.0, &last.1),
        };
        let existing: Vec<JoinTable> = table_columns[..table_columns.len() - 1]
            .iter()
            .map(|(t, cols)| JoinTable {
                qualifier: aliases_by_table
                    .get(&t.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| t.clone()),
                name: t.clone(),
                columns: cols.clone(),
                primary_keys: pks_for(t, cols),
            })
            .collect();
        for suggestion in infer_join_conditions(&joined, &existing, knowledge)
            .into_iter()
            .take(5)
        {
            let text = join_condition_text(&suggestion, |id| id.to_string());
            let insert_prefix = if sql_before_cursor.ends_with(char::is_whitespace) {
                String::new()
            } else {
                " ".to_string()
            };
            push_unique(CompletionItem {
                label: text.clone(),
                insert_text: format!("{insert_prefix}{text}"),
                kind: "JOIN",
                detail: Some(suggestion.explanation),
            });
        }
    }

    // 3. Referenced table columns
    for (tbl, cols) in table_columns {
        for c in cols {
            if needle.is_empty() || c.name.to_ascii_lowercase().contains(&needle) {
                push_unique(CompletionItem {
                    label: c.name.clone(),
                    insert_text: c.name.clone(),
                    kind: "COL",
                    detail: Some(format!("{tbl}.{}", c.col_type.as_deref().unwrap_or(""))),
                });
            }
        }
    }

    // 4. Schema catalog objects & schemas
    if let Some(cat) = catalog {
        for item in cat.all_items() {
            if needle.is_empty() || item.name.to_ascii_lowercase().contains(&needle) {
                push_unique(CompletionItem {
                    label: item.name.clone(),
                    insert_text: item.name.clone(),
                    kind: if item.kind.is_some() { "OBJ" } else { "TABLE" },
                    detail: item.comment.clone().or_else(|| Some(item.object_type.clone())),
                });
            }
        }
        for sc in &cat.schemas {
            if needle.is_empty() || sc.to_ascii_lowercase().contains(&needle) {
                push_unique(CompletionItem {
                    label: sc.clone(),
                    insert_text: sc.clone(),
                    kind: "SCHEMA",
                    detail: Some("Schema".to_string()),
                });
            }
        }
    }

    // 5. SQL Keywords
    for &kw in SQL_KEYWORDS {
        if needle.is_empty() || kw.to_ascii_lowercase().starts_with(&needle) {
            push_unique(CompletionItem {
                label: kw.to_string(),
                insert_text: kw.to_string(),
                kind: "KW",
                detail: Some("关键字".to_string()),
            });
        }
    }

    // 6. Dialect-specific + Common SQL Functions
    for &func in dialect_sql_functions(db_type)
        .iter()
        .chain(COMMON_SQL_FUNCTIONS.iter())
    {
        if !needle.is_empty() && func.to_ascii_lowercase().contains(&needle) {
            push_unique(CompletionItem {
                label: func.to_string(),
                insert_text: func.to_string(),
                kind: "FN",
                detail: Some(format!("{} 函数", db_type.label())),
            });
        }
    }

    // Sort prefix matches ahead of substring matches while keeping JOIN suggestions pinned first
    out.sort_by(|a, b| {
        let a_join = u8::from(a.kind != "JOIN");
        let b_join = u8::from(b.kind != "JOIN");
        let a_pre = u8::from(!needle.is_empty() && !a.label.to_ascii_lowercase().starts_with(&needle));
        let b_pre = u8::from(!needle.is_empty() && !b.label.to_ascii_lowercase().starts_with(&needle));
        a_join.cmp(&b_join).then_with(|| a_pre.cmp(&b_pre))
    });
    out.truncate(18);
    out
}

fn qualifier_before_cursor_dot(sql_before_cursor: &str, prefix: &str) -> Option<String> {
    let without_prefix = sql_before_cursor.strip_suffix(prefix)?;
    let before_dot = without_prefix.strip_suffix('.')?;
    let qual = trailing_identifier(before_dot);
    (!qual.is_empty()).then_some(qual)
}

fn extract_table_aliases(sql: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let tokens = tokenize_simple(sql);
    let mut i = 0;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
            && let Some(raw_tbl) = tokens.get(i + 1)
        {
            let bare = bare_ident(raw_tbl);
            if !bare.is_empty() {
                map.insert(bare.to_ascii_lowercase(), bare.to_string());
                let mut next_idx = i + 2;
                if tokens
                    .get(next_idx)
                    .is_some_and(|t| t.eq_ignore_ascii_case("AS"))
                {
                    next_idx += 1;
                }
                if let Some(alias) = tokens.get(next_idx) {
                    let alias_bare = bare_ident(alias);
                    if !alias_bare.is_empty() && !is_clause_keyword(alias_bare) {
                        map.insert(alias_bare.to_ascii_lowercase(), bare.to_string());
                    }
                }
            }
        }
        i += 1;
    }
    map
}

fn extract_qualifier_by_table(sql: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let tokens = tokenize_simple(sql);
    let mut i = 0;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
            && let Some(raw_tbl) = tokens.get(i + 1)
        {
            let bare = bare_ident(raw_tbl);
            if !bare.is_empty() {
                let mut next_idx = i + 2;
                if tokens
                    .get(next_idx)
                    .is_some_and(|t| t.eq_ignore_ascii_case("AS"))
                {
                    next_idx += 1;
                }
                let qual = tokens
                    .get(next_idx)
                    .map(|a| bare_ident(a))
                    .filter(|a| !a.is_empty() && !is_clause_keyword(a))
                    .unwrap_or(bare);
                map.insert(bare.to_ascii_lowercase(), qual.to_string());
            }
        }
        i += 1;
    }
    map
}

fn is_clause_keyword(w: &str) -> bool {
    matches!(
        w.to_ascii_uppercase().as_str(),
        "ON" | "WHERE" | "JOIN" | "LEFT" | "RIGHT" | "INNER" | "OUTER" | "FULL" | "CROSS"
            | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "OFFSET" | "SET" | "VALUES" | "UNION"
            | "USING" | "SELECT" | "FROM" | "AS"
    )
}

fn bare_ident(raw: &str) -> &str {
    raw.rsplit('.')
        .next()
        .unwrap_or(raw)
        .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '$')
}

/// Extract trailing identifier token before the cursor.
pub fn trailing_identifier(sql: &str) -> String {
    sql.chars()
        .rev()
        .take_while(|c| is_ident_char(*c))
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

/// Extract the full identifier token spanning `cursor_byte` (scanning both left and right),
/// so Go-to-Definition works accurately when the cursor is anywhere inside or adjacent to a table name.
pub fn identifier_at_cursor(sql: &str, cursor_byte: usize) -> String {
    if sql.is_empty() {
        return String::new();
    }
    let mut safe = cursor_byte.min(sql.len());
    while safe > 0 && !sql.is_char_boundary(safe) {
        safe -= 1;
    }
    let bytes = sql.as_bytes();
    let mut start = safe;
    while start > 0 {
        let ch = sql[..start].chars().next_back().unwrap();
        if is_ident_char(ch) {
            start -= ch.len_utf8();
        } else {
            break;
        }
    }
    let mut end = safe;
    while end < bytes.len() {
        let ch = sql[end..].chars().next().unwrap();
        if is_ident_char(ch) {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    sql[start..end].to_string()
}

/// Locate the single SQL statement under `cursor_byte` using `SqlSplitter::split`.
/// If the cursor lies on trailing whitespace or right after a delimiter, picks the statement
/// immediately preceding the cursor (or the next statement if cursor is before the first one).
pub fn statement_at_cursor(
    sql: &str,
    cursor_byte: usize,
    db_type: DbType,
    delimiter: Option<&str>,
) -> Option<String> {
    let spans = SqlSplitter::split(sql, db_type, delimiter);
    if spans.is_empty() {
        return None;
    }
    let cursor = cursor_byte.min(sql.len());
    // 1. Direct hit inside statement bounds (inclusive of end_offset so cursor at end of stmt hits it)
    if let Some(hit) = spans
        .iter()
        .find(|s| cursor >= s.start_offset && cursor <= s.end_offset)
    {
        return Some(hit.sql.clone());
    }
    // 2. Cursor is between statements or after trailing semicolon: pick closest preceding statement
    if let Some(prev) = spans.iter().rev().find(|s| s.end_offset < cursor) {
        return Some(prev.sql.clone());
    }
    // 3. Cursor is in leading whitespace before first statement
    spans.first().map(|s| s.sql.clone())
}

/// Convert a UTF-8 byte offset in `text` to a 0-based LSP `Position` (line, UTF-16 character offset)
/// for `gpui_kit::base::input::Diagnostic`.
pub fn byte_offset_to_lsp_position(text: &str, byte_offset: usize) -> Position {
    let mut safe = byte_offset.min(text.len());
    while safe > 0 && !text.is_char_boundary(safe) {
        safe -= 1;
    }
    let mut line = 0u32;
    let mut col_utf16 = 0u32;
    for ch in text[..safe].chars() {
        if ch == '\n' {
            line += 1;
            col_utf16 = 0;
        } else {
            col_utf16 += ch.len_utf16() as u32;
        }
    }
    Position::new(line, col_utf16)
}

fn tokenize_simple(sql: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        if c == '\'' {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            in_single = true;
            continue;
        }
        if c == '-' && chars.peek() == Some(&'-') {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            for ch in chars.by_ref() {
                if ch == '\n' {
                    break;
                }
            }
            continue;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.' | '`' | '"' | '[' | ']') {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Extract referenced table names (after `FROM`, `JOIN`, `UPDATE`, `INTO`) in order of appearance,
/// deduplicated case-insensitively while preserving the final occurrence order so the newly joined
/// table sits last for `infer_join_conditions`.
pub fn extract_referenced_tables(sql: &str) -> Vec<String> {
    let tokens = tokenize_simple(sql);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
            && let Some(raw_tbl) = tokens.get(i + 1)
        {
            let bare = bare_ident(raw_tbl);
            let bare_up = bare.to_ascii_uppercase();
            if !bare.is_empty()
                && !matches!(
                    bare_up.as_str(),
                    "SELECT" | "WHERE" | "SET" | "VALUES" | "ON" | "LEFT" | "RIGHT" | "INNER"
                        | "OUTER" | "CROSS" | "LATERAL"
                )
            {
                let low = bare.to_ascii_lowercase();
                if let Some(pos) = out.iter().position(|t| t.to_ascii_lowercase() == low) {
                    out.remove(pos);
                }
                out.push(bare.to_string());
            }
        }
        i += 1;
    }
    out
}

/// Apply a completion item at `cursor` byte offset, replacing any trailing identifier prefix
/// (except for `JOIN` condition insertions) so the prefix is never duplicated.
pub fn apply_completion_to_text(
    text: &str,
    cursor: usize,
    item: &CompletionItem,
) -> (String, usize) {
    let mut safe_cursor = cursor.min(text.len());
    while safe_cursor > 0 && !text.is_char_boundary(safe_cursor) {
        safe_cursor -= 1;
    }
    let before = &text[..safe_cursor];
    let after = &text[safe_cursor..];
    let replace_start = if item.kind == "JOIN" {
        safe_cursor
    } else {
        let prefix = trailing_identifier(before);
        safe_cursor.saturating_sub(prefix.len())
    };
    let mut next = String::with_capacity(text.len() + item.insert_text.len());
    next.push_str(&text[..replace_start]);
    next.push_str(&item.insert_text);
    let new_cursor = next.len();
    next.push_str(after);
    (next, new_cursor)
}

/// Pick the catalog whose loaded objects match this SQL tab's `execution_schema`.
/// Never falls back to an explorer catalog loaded for a different schema (prevents false
/// "unknown object" diagnostics when explorer and SQL tab target different schemas).
pub fn resolve_editor_catalog<'a>(
    execution_schema: Option<&str>,
    explorer_catalog: Option<&'a SchemaCatalog>,
    tab_catalog: Option<&'a SchemaCatalog>,
) -> Option<&'a SchemaCatalog> {
    if let Some(cat) = explorer_catalog
        && cat.matches_schema(execution_schema)
    {
        return Some(cat);
    }
    if let Some(cat) = tab_catalog
        && cat.matches_schema(execution_schema)
    {
        return Some(cat);
    }
    None
}

/// GPUI SQL Editor wrapping `gpui-kit`'s Tree-sitter SQL `Editor` with interactive autocomplete popup,
/// real in-editor squiggly unknown-object diagnostics, relation-backed JOIN inference,
/// cursor-aware Go-to-Definition, statement-at-cursor extraction, delimiter picker, and formatter.
pub struct SqlEditorView {
    connection_id: i64,
    execution_schema: Option<String>,
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    pub editor_state: Entity<EditorState>,
    pub delimiter: Option<String>,
    pub show_completions: bool,
    pub selected_completion_idx: usize,
    completion_scroll_handle: ScrollHandle,
    completion_dismissed_sql_len: Option<usize>,
    pub diagnostics: Vec<UnknownObjectMark>,
    diagnostic_cycle_idx: usize,
    pub completions: Vec<CompletionItem>,
    pub known_columns: Vec<(String, Vec<JoinColumn>)>,
    known_columns_map: HashMap<String, (String, Vec<JoinColumn>)>,
    known_primary_keys: HashMap<String, Vec<String>>,
    known_fk_pairs: Vec<TableRelationPair>,
    relations_view_cache: Option<TableRelationsView>,
    relation_knowledge: RelationKnowledge,
    loaded_column_tables: HashSet<String>,
    pending_column_tables: HashSet<String>,
    tab_schema_catalog: Option<SchemaCatalog>,
    tab_schema_catalog_key: Option<String>,
    tab_schema_catalog_loading: bool,
    _subscriptions: Vec<Subscription>,
}

impl SqlEditorView {
    pub fn new(
        connection_id: i64,
        execution_schema: Option<String>,
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        initial_sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor_state = cx.new(|cx| {
            let mut st = EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
                .folding(true);
            if let Some(sql) = initial_sql {
                st = st.default_value(sql);
            }
            st
        });
        let input_sub = cx.subscribe_in(&editor_state, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.completion_dismissed_sql_len = None;
                this.recompute_intelligence(true, cx);
                this.sync_cursor_to_status_bar(cx);
                cx.notify();
            }
        });
        let app_obs = cx.observe(&app_state, |this, _, cx| {
            this.recompute_intelligence(false, cx);
            cx.notify();
        });
        let cid_for_sub = connection_id;
        let app_ev_sub = cx.subscribe_in(
            &app_state,
            window,
            move |this, _, ev: &WorkbenchEvent, _, cx| {
                if let WorkbenchEvent::TableRelationsChanged { connection_id } = ev
                    && *connection_id == cid_for_sub
                {
                    this.reload_table_relations(cx);
                }
            },
        );
        let mut view = Self {
            connection_id,
            execution_schema,
            engine,
            app_state,
            editor_state,
            delimiter: None,
            show_completions: false,
            selected_completion_idx: 0,
            completion_scroll_handle: ScrollHandle::new(),
            completion_dismissed_sql_len: None,
            diagnostics: Vec::new(),
            diagnostic_cycle_idx: 0,
            completions: Vec::new(),
            known_columns: Vec::new(),
            known_columns_map: HashMap::new(),
            known_primary_keys: HashMap::new(),
            known_fk_pairs: Vec::new(),
            relations_view_cache: None,
            relation_knowledge: RelationKnowledge::default(),
            loaded_column_tables: HashSet::new(),
            pending_column_tables: HashSet::new(),
            tab_schema_catalog: None,
            tab_schema_catalog_key: None,
            tab_schema_catalog_loading: false,
            _subscriptions: vec![input_sub, app_obs, app_ev_sub],
        };
        view.reload_table_relations(cx);
        view.recompute_intelligence(false, cx);
        view
    }

    pub fn reload_table_relations(&mut self, cx: &mut Context<Self>) {
        self.relations_view_cache = self
            .engine
            .table_relations_view(self.connection_id)
            .ok();
        self.relation_knowledge = build_relation_knowledge(
            self.relations_view_cache.as_ref(),
            &self.known_fk_pairs,
        );
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    fn db_type(&self, cx: &gpui_kit::App) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::PostgreSql)
    }

    pub fn set_delimiter(&mut self, delimiter: Option<String>, cx: &mut Context<Self>) {
        self.delimiter = delimiter;
        cx.notify();
    }

    pub fn set_execution_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        if self.execution_schema != schema {
            self.execution_schema = schema;
            self.known_columns.clear();
            self.known_columns_map.clear();
            self.known_primary_keys.clear();
            self.known_fk_pairs.clear();
            self.loaded_column_tables.clear();
            self.pending_column_tables.clear();
            self.tab_schema_catalog = None;
            self.tab_schema_catalog_key = None;
            self.tab_schema_catalog_loading = false;
            self.diagnostics.clear();
            self.relation_knowledge =
                build_relation_knowledge(self.relations_view_cache.as_ref(), &[]);
        }
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    pub fn sql_text(&self, cx: &gpui_kit::App) -> String {
        self.editor_state.read(cx).value().to_string()
    }

    pub fn selected_or_all_sql(&self, cx: &gpui_kit::App) -> String {
        let sel = self.editor_state.read(cx).selected_text().to_string();
        if !sel.trim().is_empty() {
            sel
        } else {
            self.sql_text(cx)
        }
    }

    /// Return selected text if non-empty, otherwise the single SQL statement spanning the cursor,
    /// falling back to the full SQL text.
    pub fn statement_under_cursor_or_selection(
        &self,
        db_type: DbType,
        cx: &gpui_kit::App,
    ) -> String {
        let st = self.editor_state.read(cx);
        let sel = st.selected_text().to_string();
        if !sel.trim().is_empty() {
            return sel;
        }
        let full = st.value().to_string();
        let cursor = st.cursor();
        statement_at_cursor(&full, cursor, db_type, self.delimiter.as_deref())
            .unwrap_or(full)
    }

    pub fn set_sql(&mut self, sql: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        let s = sql.into();
        self.show_completions = false;
        self.editor_state
            .update(cx, |st, cx| st.set_value(s, window, cx));
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    pub fn insert_text(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t = text.into();
        self.editor_state
            .update(cx, |st, cx| st.insert(t, window, cx));
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    /// Manually trigger autocomplete popup (`Ctrl+Space` or toolbar button).
    pub fn trigger_completion_popup(&mut self, cx: &mut Context<Self>) {
        self.completion_dismissed_sql_len = None;
        self.recompute_intelligence(false, cx);
        if !self.completions.is_empty() {
            self.show_completions = true;
            self.selected_completion_idx = 0;
        }
        cx.notify();
    }

    pub fn dismiss_completions(&mut self, cx: &mut Context<Self>) {
        if self.show_completions {
            self.show_completions = false;
            self.completion_dismissed_sql_len = Some(self.editor_state.read(cx).value().len());
            cx.notify();
        }
    }

    /// Accept a completion item, replacing any already-typed identifier prefix before the cursor
    /// so prefixes like `SEL` + `SELECT` never duplicate into `SELSELECT`.
    pub fn accept_completion(
        &mut self,
        item: &CompletionItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let insert_text = item.insert_text.clone();
        let is_join = item.kind == "JOIN";
        self.show_completions = false;
        self.selected_completion_idx = 0;
        self.editor_state.update(cx, |st, cx| {
            let text = st.value().to_string();
            let mut cursor = st.cursor().min(text.len());
            while cursor > 0 && !text.is_char_boundary(cursor) {
                cursor -= 1;
            }
            if is_join {
                st.insert(insert_text, window, cx);
            } else {
                let prefix = trailing_identifier(&text[..cursor]);
                if !prefix.is_empty() {
                    let start = cursor.saturating_sub(prefix.len());
                    st.set_selected_range(start..cursor, cx);
                    st.replace(insert_text, window, cx);
                } else {
                    st.insert(insert_text, window, cx);
                }
            }
            st.focus(window, cx);
        });
        self.completion_dismissed_sql_len = Some(self.editor_state.read(cx).value().len());
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    pub fn format_sql(&mut self, db_type: DbType, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.sql_text(cx);
        if raw.trim().is_empty() {
            return;
        }
        let formatted = SqlFormatter::format(&raw, db_type);
        self.set_sql(formatted, window, cx);
    }

    /// Jump cursor & select the next unknown object diagnostic inside the editor.
    pub fn jump_to_next_diagnostic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.diagnostics.is_empty() {
            return;
        }
        let idx = self.diagnostic_cycle_idx % self.diagnostics.len();
        self.diagnostic_cycle_idx = (idx + 1) % self.diagnostics.len();
        let mark = self.diagnostics[idx].clone();
        self.editor_state.update(cx, |st, cx| {
            let len = st.value().len();
            let s = mark.start.min(len);
            let e = mark.end.min(len).max(s);
            st.set_selected_range(s..e, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    fn sync_editor_diagnostics(&self, sql: &str, cx: &mut Context<Self>) {
        let marks = self.diagnostics.clone();
        let sql_owned = sql.to_string();
        self.editor_state.update(cx, |st, cx| {
            if let Some(diag_set) = st.diagnostics_mut() {
                diag_set.clear();
                for mark in &marks {
                    let start_pos = byte_offset_to_lsp_position(&sql_owned, mark.start);
                    let end_pos = byte_offset_to_lsp_position(&sql_owned, mark.end);
                    let diag = Diagnostic::new(
                        start_pos..end_pos,
                        format!("当前 Schema 中未找到对象「{}」", mark.name),
                    )
                    .with_severity(DiagnosticSeverity::Warning)
                    .with_source("ZQL Schema 检查");
                    diag_set.push(diag);
                }
            }
            cx.notify();
        });
    }

    fn rebuild_known_columns_order(&mut self, referenced_tables: &[String]) {
        let mut ordered = Vec::new();
        let mut seen = HashSet::new();
        for tbl in referenced_tables {
            let low = tbl.to_ascii_lowercase();
            if let Some((orig, cols)) = self.known_columns_map.get(&low)
                && seen.insert(low)
            {
                ordered.push((orig.clone(), cols.clone()));
            }
        }
        for (low, (orig, cols)) in &self.known_columns_map {
            if seen.insert(low.clone()) {
                ordered.push((orig.clone(), cols.clone()));
            }
        }
        self.known_columns = ordered;
    }

    pub fn recompute_intelligence(&mut self, from_user_edit: bool, cx: &mut Context<Self>) {
        let (sql, cursor) = {
            let st = self.editor_state.read(cx);
            (st.value().to_string(), st.cursor())
        };
        let db_type = self.db_type(cx);
        let referenced = extract_referenced_tables(&sql);
        self.rebuild_known_columns_order(&referenced);

        let mut tables_to_fetch: Vec<String> = Vec::new();
        let mut schema_to_fetch: Option<(String, Vec<String>)> = None;
        let should_auto_open;

        {
            let state = self.app_state.read(cx);
            let explorer_cat = state.catalogs.get(&self.connection_id);
            let effective_cat = resolve_editor_catalog(
                self.execution_schema.as_deref(),
                explorer_cat,
                self.tab_schema_catalog.as_ref(),
            );

            // Unknown-table diagnostics strictly using complete objects for THIS tab's execution_schema
            if let Some(cat) = effective_cat
                && !cat.loading
                && (!cat.tables.is_empty() || !cat.views.is_empty())
            {
                let names: Vec<String> =
                    cat.all_items().into_iter().map(|i| i.name.clone()).collect();
                let known = KnownSchemaObjects {
                    has_more: cat.has_more,
                    loaded_keyword: cat.loaded_keyword.clone(),
                    schema_name: self
                        .execution_schema
                        .clone()
                        .or_else(|| cat.active_schema.clone())
                        .unwrap_or_default(),
                    names,
                };
                self.diagnostics = find_unknown_objects(&sql, &known);
            } else {
                self.diagnostics.clear();
                if let Some(exec_sc) = self
                    .execution_schema
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !self.tab_schema_catalog_loading
                    && self
                        .tab_schema_catalog_key
                        .as_deref()
                        .is_none_or(|k| !k.eq_ignore_ascii_case(exec_sc))
                {
                    let known_schemas = explorer_cat
                        .map(|c| c.schemas.clone())
                        .unwrap_or_default();
                    schema_to_fetch = Some((exec_sc.to_string(), known_schemas));
                }
            }

            let mut safe_cursor = cursor.min(sql.len());
            while safe_cursor > 0 && !sql.is_char_boundary(safe_cursor) {
                safe_cursor -= 1;
            }
            let prefix_src = &sql[..safe_cursor];
            let prefix = trailing_identifier(prefix_src);
            self.completions = compute_sql_completions_rich(
                prefix_src,
                effective_cat,
                &self.known_columns,
                &self.known_primary_keys,
                Some(&self.relation_knowledge),
                db_type,
                &prefix,
            );

            let ends_with_dot = prefix_src.ends_with('.');
            let ends_with_on = prefix_src.trim_end().to_ascii_uppercase().ends_with(" ON");
            should_auto_open = from_user_edit
                && self.completion_dismissed_sql_len != Some(sql.len())
                && !self.completions.is_empty()
                && (!prefix.is_empty() || ends_with_dot || ends_with_on);

            // Queue metadata column/PK/FK fetch for referenced tables
            for tbl in &referenced {
                let low = tbl.to_ascii_lowercase();
                if self.loaded_column_tables.contains(&low)
                    || self.pending_column_tables.contains(&low)
                {
                    continue;
                }
                let known_in_cat = effective_cat.is_none_or(|c| {
                    (c.tables.is_empty() && c.views.is_empty())
                        || c.has_more
                        || c.all_items()
                            .iter()
                            .any(|item| item.name.eq_ignore_ascii_case(tbl))
                });
                if known_in_cat {
                    tables_to_fetch.push(tbl.clone());
                    if tables_to_fetch.len() >= 6 {
                        break;
                    }
                }
            }
        }

        if from_user_edit {
            self.show_completions = should_auto_open;
            if self.selected_completion_idx >= self.completions.len() {
                self.selected_completion_idx = 0;
            }
        } else if self.completions.is_empty() {
            self.show_completions = false;
        }

        self.sync_editor_diagnostics(&sql, cx);

        if let Some((exec_sc, known_schemas)) = schema_to_fetch
            && let Ok(rt_handle) = tokio::runtime::Handle::try_current()
        {
            self.tab_schema_catalog_loading = true;
            self.tab_schema_catalog_key = Some(exec_sc.clone());
            let conn_id = self.connection_id;
            let eng = self.engine.clone();
            let expected_schema = self.execution_schema.clone();
            cx.spawn(async move |this, cx| {
                let sc_req = exec_sc.clone();
                let outcome = rt_handle
                    .spawn(async move {
                        eng.metadata
                            .list_all_objects(conn_id, Some(sc_req.as_str()))
                            .await
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.tab_schema_catalog_loading = false;
                    if this.execution_schema != expected_schema {
                        return;
                    }
                    if let Ok(Ok(raw_objects)) = outcome {
                        let mut cat = SchemaCatalog {
                            active_schema: Some(exec_sc.clone()),
                            schemas: known_schemas,
                            loading: false,
                            error: None,
                            ..Default::default()
                        };
                        for obj in raw_objects {
                            let schema = obj.schema_name.or_else(|| Some(exec_sc.clone()));
                            let upper = obj.object_type.to_ascii_uppercase();
                            let kind = match upper.as_str() {
                                "VIEW" => Some(SchemaObjectKind::View),
                                "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" => {
                                    Some(SchemaObjectKind::MaterializedView)
                                }
                                "SEQUENCE" => Some(SchemaObjectKind::Sequence),
                                "TRIGGER" => Some(SchemaObjectKind::Trigger),
                                "PROCEDURE" => Some(SchemaObjectKind::Procedure),
                                "FUNCTION" => Some(SchemaObjectKind::Function),
                                _ => None,
                            };
                            let item = CatalogObjectItem {
                                connection_id: conn_id,
                                schema,
                                name: obj.name,
                                object_type: obj.object_type,
                                kind,
                                comment: obj.remarks,
                            };
                            cat.push_item_dedup(item);
                        }
                        this.tab_schema_catalog = Some(cat);
                        this.recompute_intelligence(false, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }

        if !tables_to_fetch.is_empty()
            && let Ok(rt_handle) = tokio::runtime::Handle::try_current()
        {
            let conn_id = self.connection_id;
            let schema = self.execution_schema.clone();
            let engine = self.engine.clone();
            for tbl in tables_to_fetch {
                let low = tbl.to_ascii_lowercase();
                self.pending_column_tables.insert(low.clone());
                let eng = engine.clone();
                let sc = schema.clone();
                let expected_schema = schema.clone();
                let handle = rt_handle.clone();
                cx.spawn(async move |this, cx| {
                    let tbl_req = tbl.clone();
                    let outcome = handle
                        .spawn(async move {
                            eng.metadata
                                .object_detail(conn_id, sc.as_deref(), &tbl_req)
                                .await
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.pending_column_tables.remove(&low);
                        if this.execution_schema != expected_schema {
                            return;
                        }
                        if let Ok(Ok(detail)) = outcome {
                            let cols: Vec<JoinColumn> = detail
                                .columns
                                .into_iter()
                                .map(|c| JoinColumn {
                                    name: c.name,
                                    col_type: Some(c.type_name),
                                })
                                .collect();
                            let tbl_name = detail.name.clone();
                            this.loaded_column_tables.insert(low.clone());
                            this.known_primary_keys.insert(low.clone(), detail.primary_keys);
                            for fk in detail.foreign_keys {
                                this.known_fk_pairs.push(TableRelationPair {
                                    left_table: tbl_name.clone(),
                                    left_column: fk.column,
                                    right_table: fk.referenced_table,
                                    right_column: fk.referenced_column,
                                });
                            }
                            this.relation_knowledge = build_relation_knowledge(
                                this.relations_view_cache.as_ref(),
                                &this.known_fk_pairs,
                            );
                            this.known_columns_map.insert(low, (tbl_name, cols));
                            this.recompute_intelligence(false, cx);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub fn goto_definition_under_cursor(&self, cx: &mut Context<Self>) -> bool {
        let ident = {
            let st = self.editor_state.read(cx);
            let sel = st.selected_text().to_string();
            let sel = sel.trim();
            if !sel.is_empty() {
                bare_ident(sel).to_string()
            } else {
                let text = st.value().to_string();
                let cursor = st.cursor();
                identifier_at_cursor(&text, cursor)
            }
        };
        if ident.is_empty() {
            return false;
        }
        let target = {
            let state = self.app_state.read(cx);
            let explorer_cat = state.catalogs.get(&self.connection_id);
            resolve_editor_catalog(
                self.execution_schema.as_deref(),
                explorer_cat,
                self.tab_schema_catalog.as_ref(),
            )
            .or(explorer_cat)
            .and_then(|cat| {
                cat.all_items()
                    .into_iter()
                    .find(|i| i.name.eq_ignore_ascii_case(&ident))
                    .cloned()
            })
        };
        let Some(item) = target else {
            return false;
        };
        let tab = if let Some(kind) = item.kind {
            DocumentTab {
                id: DocumentTabId::SchemaObject {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    kind,
                    name: item.name.clone(),
                },
                title: item.name,
                connection_id: item.connection_id,
                execution_schema: item.schema,
                dirty: false,
                initial_sql: None,
            }
        } else {
            DocumentTab {
                id: DocumentTabId::ObjectDetail {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    name: item.name.clone(),
                    object_type: item.object_type,
                },
                title: format!("{} · 结构", item.name),
                connection_id: item.connection_id,
                execution_schema: item.schema,
                dirty: false,
                initial_sql: None,
            }
        };
        self.app_state
            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
        true
    }
    pub fn sync_cursor_to_status_bar(&self, cx: &mut Context<Self>) {
        let (sql, cursor, sel_chars) = {
            let st = self.editor_state.read(cx);
            let sql = st.value().to_string();
            let sel = st.selected_range();
            let start = sel.start.min(sql.len());
            let end = sel.end.min(sql.len());
            let mut safe_start = start;
            while safe_start > 0 && !sql.is_char_boundary(safe_start) {
                safe_start -= 1;
            }
            let mut safe_end = end;
            while safe_end > 0 && !sql.is_char_boundary(safe_end) {
                safe_end -= 1;
            }
            let selected = if safe_end > safe_start {
                sql[safe_start..safe_end].chars().count()
            } else {
                0
            };
            (sql, st.cursor().min(end.max(start)), selected)
        };
        let pos = byte_offset_to_lsp_position(&sql, cursor);
        let db_type = self.db_type(cx);
        let stmt_count = if sql.trim().is_empty() {
            0
        } else {
            SqlSplitter::split(&sql, db_type, self.delimiter.as_deref())
                .into_iter()
                .filter(|s| !s.sql.trim().is_empty())
                .count()
        };
        self.app_state.update(cx, |s, cx| {
            s.set_editor_cursor(
                Some(EditorCursorStatus {
                    line: pos.line as usize + 1,
                    column: pos.character as usize + 1,
                    selected_chars: sel_chars,
                    statement_count: stmt_count,
                }),
                cx,
            );
        });
    }

    /// Insert an identifier/snippet directly at the editor's current cursor offset.
    pub fn append_text_at_cursor(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_state.update(cx, |st, cx| {
            st.insert(text.to_string(), window, cx);
            st.focus(window, cx);
        });
        self.sync_cursor_to_status_bar(cx);
        cx.notify();
    }
}

impl Render for SqlEditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, conn_name, db_label, schemas, active_tab_id) = {
            let s = self.app_state.read(cx);
            let conn = s.connection_by_id(self.connection_id);
            let schemas = s
                .catalogs
                .get(&self.connection_id)
                .map(|c| c.schemas.clone())
                .unwrap_or_default();
            (
                s.tokens(),
                conn.map(|c| c.name.clone())
                    .unwrap_or_else(|| "SQL".to_string()),
                conn.map(|c| c.db_type.label()).unwrap_or(""),
                schemas,
                s.active_tab_id.clone(),
            )
        };
        let schema_crumb = self
            .execution_schema
            .clone()
            .unwrap_or_else(|| "default".to_string());
        let sql_snapshot = self.editor_state.read(cx).value().to_string();

        // Crisp Winc-style interactive breadcrumb & context bar: sole editable Execution Schema entry
        let schema_crumb_el: gpui_kit::AnyElement = if !schemas.is_empty()
            && let Some(tid) = active_tab_id
        {
            let st_sc = self.app_state.clone();
            let cur_sc = schema_crumb.clone();
            Button::new("sql-ed-crumb-schema")
                .ghost()
                .small()
                .h(px(CONTROL_SM))
                .px(px(SPACE_SM))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border))
                .dropdown_caret(true)
                .tooltip("切换当前标签页执行 Schema")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Icon::new(IconName::Database)
                                .size(px(ICON_XS))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.primary)),
                        )
                        .child(
                            div()
                                .max_w(px(150.0))
                                .truncate()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(schema_crumb),
                        ),
                )
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    menu = menu.min_w(px(180.0)).max_h(px(280.0)).scrollable(true);
                    for sc in &schemas {
                        let sc_val = sc.clone();
                        let st = st_sc.clone();
                        let t = tid.clone();
                        menu = menu.item(
                            PopupMenuItem::new(sc.clone())
                                .checked(sc == &cur_sc)
                                .on_click(move |_, _, cx| {
                                    st.update(cx, |s, cx| {
                                        s.set_tab_execution_schema(&t, Some(sc_val.clone()), cx);
                                    });
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            div()
                .h(px(CONTROL_SM))
                .px(px(SPACE_SM))
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .child(
                    Icon::new(IconName::Database)
                        .size(px(ICON_XS))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                )
                .child(
                    div()
                        .truncate()
                        .max_w(px(150.0))
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(schema_crumb),
                )
                .into_any_element()
        };

        let mut crumb_left = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .min_w_0()
            .overflow_hidden()
            .text_size(px(FONT_SM))
            .child(
                div()
                    .truncate()
                    .max_w(px(180.0))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(conn_name),
            )
            .child(
                div()
                    .text_color(ThemeTokens::color(tokens.text_disabled))
                    .child("›"),
            )
            .child(schema_crumb_el);
        if !db_label.is_empty() {
            crumb_left = crumb_left.child(
                div()
                    .px(px(SPACE_SM))
                    .py(px(2.0))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.surface_inset))
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .flex_shrink_0()
                    .child(db_label),
            );
        }

        let mut crumb_right = div().flex().items_center().gap(px(SPACE_SM)).flex_shrink_0();
        if let Some(first) = self.diagnostics.first() {
            let line_num = byte_offset_to_lsp_position(&sql_snapshot, first.start).line + 1;
            let hover_bg = ThemeTokens::color_alpha(tokens.warning, 0.18);
            crumb_right = crumb_right.child(
                div()
                    .id("sql-ed-diag-jump")
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_MD))
                    .rounded(ThemeTokens::radius_md())
                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.12))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.warning))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.jump_to_next_diagnostic(window, cx);
                        }),
                    )
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(ICON_SM))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(tokens.warning)),
                    )
                    .child(
                        div()
                            .max_w(px(320.0))
                            .truncate()
                            .child(format!(
                                "未知对象: {} (L{} · 共 {} 处，点击定位)",
                                first.name,
                                line_num,
                                self.diagnostics.len()
                            )),
                    ),
            );
        }
        if let Some(ref delim) = self.delimiter {
            crumb_right = crumb_right.child(
                div()
                    .px(px(SPACE_SM))
                    .py(px(2.0))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.surface_inset))
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(format!("分隔符 {delim}")),
            );
        }
        crumb_right = crumb_right.child(
            tool_button("sql-ed-goto-def", IconName::ExternalLink, None)
                .tooltip("跳转到光标处对象定义 (F12)")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.goto_definition_under_cursor(cx);
                })),
        );

        let breadcrumb_bar = div()
            .w_full()
            .h(px(BREADCRUMB_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_LG))
            .bg(ThemeTokens::color(tokens.surface))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(crumb_left)
            .child(crumb_right);

        let selected_ix = self
            .selected_completion_idx
            .min(self.completions.len().saturating_sub(1));
        if self.show_completions && !self.completions.is_empty() {
            self.completion_scroll_handle.scroll_to_item(selected_ix);
        }

        // Floating autocomplete popover with keyboard selection + auto-scroll + kind badges
        let completion_popover = (self.show_completions && !self.completions.is_empty()).then(|| {
            div()
                .id("sql-completion-popover")
                .absolute()
                .left(px(56.0))
                .top(px(BREADCRUMB_HEIGHT + SPACE_LG))
                .w(px(420.0))
                .max_h(px(280.0))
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
                        .h(px(STATUS_BAR_HEIGHT))
                        .flex_shrink_0()
                        .px(px(SPACE_LG))
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("智能补全 ({} 项)", self.completions.len()))
                        .child("↑↓ · Tab/↵ · Esc"),
                )
                .child(
                    div()
                        .id("sql-completion-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.completion_scroll_handle)
                        .flex()
                        .flex_col()
                        .p(px(SPACE_XS))
                        .gap(px(SPACE_2XS))
                        .children(self.completions.iter().enumerate().map(|(ix, item)| {
                                    let comp_item = item.clone();
                                    let is_sel = ix == selected_ix;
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
                                    let mut row = div()
                                        .id(SharedString::from(format!("sql-comp-{ix}")))
                                        .h(px(ROW_MENU))
                                        .px(px(SPACE_MD))
                                        .rounded(ThemeTokens::radius_md())
                                        .bg(if is_sel {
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
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.accept_completion(&comp_item, window, cx);
                                            }),
                                        )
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
                                                        .w(px(40.0))
                                                        .py(px(1.0))
                                                        .rounded(ThemeTokens::radius_xs())
                                                        .bg(ThemeTokens::color_alpha(
                                                            kind_color, 0.14,
                                                        ))
                                                        .flex_shrink_0()
                                                        .text_center()
                                                        .text_size(px(FONT_XS))
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .text_color(ThemeTokens::color(kind_color))
                                                        .child(kind_tag),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(if is_sel {
                                                            gpui_kit::FontWeight::MEDIUM
                                                        } else {
                                                            gpui_kit::FontWeight::NORMAL
                                                        })
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(item.label.clone()),
                                                ),
                                        );
                                    if let Some(ref detail) = item.detail {
                                        row = row.child(
                                            div()
                                                .max_w(px(150.0))
                                                .truncate()
                                                .flex_shrink_0()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text_muted))
                                                .child(detail.clone()),
                                        );
                                    }
                                    row
                                })),
                )
        });

        div()
            .id("sql-editor-view-root")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .on_action(cx.listener(|this, _: &GoToDefinition, _, cx| {
                this.goto_definition_under_cursor(cx);
            }))
            .on_action(cx.listener(|this, _: &TriggerCompletion, _, cx| {
                this.trigger_completion_popup(cx);
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if !this.show_completions || this.completions.is_empty() {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.dismiss_completions(cx);
                    }
                    "down" => {
                        cx.stop_propagation();
                        this.selected_completion_idx =
                            (this.selected_completion_idx + 1) % this.completions.len();
                        cx.notify();
                    }
                    "up" => {
                        cx.stop_propagation();
                        this.selected_completion_idx = if this.selected_completion_idx == 0 {
                            this.completions.len() - 1
                        } else {
                            this.selected_completion_idx - 1
                        };
                        cx.notify();
                    }
                    "tab" | "enter" if !ev.keystroke.modifiers.platform && !ev.keystroke.modifiers.control => {
                        let idx = this
                            .selected_completion_idx
                            .min(this.completions.len() - 1);
                        if let Some(item) = this.completions.get(idx).cloned() {
                            cx.stop_propagation();
                            this.accept_completion(&item, window, cx);
                        }
                    }
                    _ => {}
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.sync_cursor_to_status_bar(cx);
                }),
            )
            .on_key_down(cx.listener(|this, _, _, cx| {
                this.sync_cursor_to_status_bar(cx);
            }))
            .child(breadcrumb_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        Editor::new(&self.editor_state)
                            .h_full()
                            .bordered(false)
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
            .children(completion_popover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_store::TableRelationRecord;

    fn sample_catalog(active_schema: &str, tables: &[&str]) -> SchemaCatalog {
        SchemaCatalog {
            active_schema: Some(active_schema.to_string()),
            schemas: vec!["analytics".into(), "public".into()],
            tables: tables
                .iter()
                .map(|t| CatalogObjectItem {
                    connection_id: 1,
                    schema: Some(active_schema.to_string()),
                    name: (*t).to_string(),
                    object_type: "TABLE".into(),
                    kind: None,
                    comment: None,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn f10_editor_catalog_never_uses_mismatched_explorer_schema() {
        let explorer_analytics = sample_catalog("analytics", &["events"]);
        let tab_public = sample_catalog("public", &["users"]);

        // Before tab-specific catalog loads, mismatched explorer catalog must NOT be used
        assert!(resolve_editor_catalog(Some("public"), Some(&explorer_analytics), None).is_none());

        // Once tab-specific catalog loads for `public`, it is returned and `public.users` is recognized
        let resolved =
            resolve_editor_catalog(Some("public"), Some(&explorer_analytics), Some(&tab_public))
                .expect("should resolve tab catalog");
        assert_eq!(resolved.active_schema.as_deref(), Some("public"));
        let known = KnownSchemaObjects {
            has_more: false,
            loaded_keyword: String::new(),
            schema_name: "public".into(),
            names: resolved
                .all_items()
                .into_iter()
                .map(|i| i.name.clone())
                .collect(),
        };
        assert!(find_unknown_objects("SELECT * FROM public.users", &known).is_empty());
        assert_eq!(
            find_unknown_objects("SELECT * FROM public.missing_tbl", &known).len(),
            1
        );

        // When explorer schema matches execution_schema, explorer catalog is reused directly
        let matched = resolve_editor_catalog(Some("analytics"), Some(&explorer_analytics), None)
            .expect("should reuse matching explorer catalog");
        assert_eq!(matched.active_schema.as_deref(), Some("analytics"));
    }

    #[test]
    fn identifier_at_cursor_reads_word_at_real_cursor_position() {
        let sql = "SELECT * FROM users JOIN orders ON orders.user_id = users.id";
        // Cursor inside "users" (index 16 is 'e' in "users")
        assert_eq!(identifier_at_cursor(sql, 16), "users");
        // Cursor at start of "orders" (index 25)
        assert_eq!(identifier_at_cursor(sql, 25), "orders");
        // Cursor at end of "orders" (index 31)
        assert_eq!(identifier_at_cursor(sql, 31), "orders");
        // Cursor on space between keywords
        assert_eq!(identifier_at_cursor("SELECT   FROM", 7), "");
    }

    #[test]
    fn statement_at_cursor_splits_and_selects_active_statement() {
        let sql = "SELECT 1;\nSELECT * FROM users;\nSELECT * FROM orders;";
        let s1 = statement_at_cursor(sql, 4, DbType::PostgreSql, None);
        assert_eq!(s1.as_deref(), Some("SELECT 1"));

        let s2_offset = sql.find("users").unwrap();
        let s2 = statement_at_cursor(sql, s2_offset, DbType::PostgreSql, None);
        assert_eq!(s2.as_deref(), Some("SELECT * FROM users"));

        let s3 = statement_at_cursor(sql, sql.len(), DbType::PostgreSql, None);
        assert_eq!(s3.as_deref(), Some("SELECT * FROM orders"));
    }

    #[test]
    fn rich_completion_uses_relation_knowledge_real_pks_and_dialect_functions() {
        let cat = sample_catalog("public", &["bd_org", "bd_dept"]);
        let cols = vec![
            (
                "bd_org".to_string(),
                vec![
                    JoinColumn {
                        name: "pk_org".into(),
                        col_type: Some("VARCHAR(20)".into()),
                    },
                    JoinColumn {
                        name: "org_code".into(),
                        col_type: Some("VARCHAR(20)".into()),
                    },
                ],
            ),
            (
                "bd_dept".to_string(),
                vec![
                    JoinColumn {
                        name: "pk_dept".into(),
                        col_type: Some("VARCHAR(20)".into()),
                    },
                    JoinColumn {
                        name: "parent_org_code".into(),
                        col_type: Some("VARCHAR(20)".into()),
                    },
                ],
            ),
        ];
        let mut pks = HashMap::new();
        pks.insert("bd_org".to_string(), vec!["pk_org".to_string()]);
        pks.insert("bd_dept".to_string(), vec!["pk_dept".to_string()]);

        let view = TableRelationsView {
            decided: vec![TableRelationRecord {
                id: 1,
                connection_id: 1,
                relation_key: "bd_dept.parent_org_code=bd_org.org_code".into(),
                left_table: "bd_org".into(),
                left_column: "org_code".into(),
                right_table: "bd_dept".into(),
                right_column: "parent_org_code".into(),
                status: "CONFIRMED".into(),
                source: "USER".into(),
                decided_by: Some("desktop".into()),
                decided_at: "2026-01-01T00:00:00Z".into(),
            }],
            mined: vec![],
            scanned_statements: 1,
        };
        let knowledge = build_relation_knowledge(Some(&view), &[]);

        let items = compute_sql_completions_rich(
            "SELECT * FROM bd_org o JOIN bd_dept d ON",
            Some(&cat),
            &cols,
            &pks,
            Some(&knowledge),
            DbType::PostgreSql,
            "",
        );
        assert!(
            items
                .iter()
                .any(|c| c.kind == "JOIN" && c.label.contains("o.org_code = d.parent_org_code")),
            "expected relation-knowledge JOIN suggestion with aliases, got {items:?}"
        );

        // Dialect-aware functions: PostgreSQL suggests DATE_TRUNC, Oracle suggests NVL
        let pg_fns = compute_sql_completions_rich(
            "SELECT date_tr",
            Some(&cat),
            &cols,
            &pks,
            None,
            DbType::PostgreSql,
            "date_tr",
        );
        assert!(pg_fns.iter().any(|c| c.kind == "FN" && c.label == "DATE_TRUNC()"));

        let ora_fns = compute_sql_completions_rich(
            "SELECT nv",
            Some(&cat),
            &cols,
            &pks,
            None,
            DbType::Oracle,
            "nv",
        );
        assert!(ora_fns.iter().any(|c| c.kind == "FN" && c.label == "NVL()"));

        // Dot-qualified alias completion
        let dot_cols = compute_sql_completions_rich(
            "SELECT o. FROM bd_org o",
            Some(&cat),
            &cols,
            &pks,
            None,
            DbType::PostgreSql,
            "",
        );
        // cursor after "o." -> prefix is "" and sql_before_cursor is "SELECT o."
        let dot_cols_exact = compute_sql_completions_rich(
            "SELECT * FROM bd_org o WHERE o.",
            Some(&cat),
            &cols,
            &pks,
            None,
            DbType::PostgreSql,
            "",
        );
        assert!(dot_cols_exact.iter().any(|c| c.kind == "COL" && c.label == "pk_org"));
        let _ = dot_cols;
    }

    #[test]
    fn byte_offset_to_lsp_position_handles_multiline_and_cjk() {
        let sql = "-- 中文注释\nSELECT * FROM ghost_tbl";
        let offset = sql.find("ghost_tbl").unwrap();
        let pos = byte_offset_to_lsp_position(sql, offset);
        assert_eq!(pos.line, 1);
        assert_eq!(pos.character, 14);
    }
}
