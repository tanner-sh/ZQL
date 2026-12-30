#[cfg(test)]
mod interaction_tests;
mod popup;
use crate::i18n::{EditorMsg, editor as i18n_editor};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, CursorStyle, Entity, Focusable as _, HighlightStyle,
    HitboxBehavior, InteractiveElement as _, IntoElement, Modifiers, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, UnderlineStyle,
    Window,
    assets::IconName,
    base::input::{
        Diagnostic, DiagnosticSeverity, InputHitArea, Position, TextDecoration,
        TextDecorationCollection,
    },
    canvas,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{
            Copy, Cut, Editor, EditorState, Enter, Escape, GutterStyle, IndentInline, InputEvent,
            MoveDown, MoveUp, Paste, Rope, RopeExt as _, SelectAll,
        },
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use zql_core::i18n::{Locale, current_locale, with_locale};
use zql_core::{
    DbType, Environment, SchemaObjectKind,
    join_inference::{
        JoinColumn, JoinTable, RelationKnowledge, canonical_relation_key, infer_join_conditions,
        join_condition_text,
    },
    models::TableRelationPair,
    unknown_objects::{
        KnownSchemaObjects, SqlObjectRef, UnknownObjectMark, find_sql_object_ref_at_offset,
        find_unknown_objects,
    },
};
use zql_dialects::{SqlFormatter, SqlSplitter};
use zql_engine::{CompleteSchemaCatalog, EngineHub};
use zql_ui_shell::{
    AppState, BREADCRUMB_HEIGHT, CONTROL_SM, CaseTransform, CatalogObjectItem,
    ConnectionSelectCallback, DocumentTab, DocumentTabId, EditorCursorStatus, EditorTextEdit,
    FONT_SM, ICON_SM, ICON_XS, MoveLineDirection, SPACE_MD, SPACE_SM, SPACE_XS, SchemaCatalog,
    ThemeTokens, WorkbenchEvent, active_mono_font, apply_editor_text_edit, compute_delete_line,
    compute_duplicate_line_or_selection, compute_join_lines, compute_move_lines,
    compute_toggle_block_comment, compute_toggle_line_comment, compute_transform_case,
    connection_avatar, connection_env_badge, is_staging_tags, normalize_schema_key,
    open_editor_search, populate_connection_menu_for, readonly_badge_for,
    resolve_effective_default_schema,
    shortcuts::{
        DeleteLine, DuplicateLine, ExecuteScript, ExecuteSql, FindInEditor, FindReplace, FormatSql,
        GoToDefinition, JoinLines, MoveLineDown, MoveLineUp, ToggleBlockComment, ToggleCase,
        ToggleLineComment, TriggerCompletion,
    },
    status_beacon, tinted_badge, zql_icon_button,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub insert_text: String,
    pub kind: &'static str,
    pub detail: Option<String>,
}

/// Valid statement-starting SQL keywords offered at the beginning of a buffer or right after a
/// statement delimiter (`;`), preventing mid-query clause keywords (`WHERE`, `ON`, `JOIN`, etc.)
/// from polluting statement-start autocomplete (`UI-08`).
const SQL_STATEMENT_START_KEYWORDS: &[&str] = &[
    "SELECT",
    "WITH",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "CREATE TABLE",
    "ALTER TABLE",
    "DROP TABLE",
    "CREATE INDEX",
    "EXPLAIN",
    "MERGE",
    "TRUNCATE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
];

const SELECT_CLAUSE_KEYWORDS: &[&str] = &[
    "DISTINCT",
    "AS",
    "FROM",
    "CASE WHEN",
    "THEN",
    "ELSE",
    "END",
    "OVER",
    "PARTITION BY",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS NULL",
    "IS NOT NULL",
    "BETWEEN",
    "LIKE",
];

const FROM_CLAUSE_KEYWORDS: &[&str] = &[
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "RIGHT JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "ON",
    "AS",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "FETCH FIRST",
    "UNION",
    "UNION ALL",
];

const PREDICATE_CLAUSE_KEYWORDS: &[&str] = &[
    "AND",
    "OR",
    "NOT",
    "IN",
    "EXISTS",
    "BETWEEN",
    "LIKE",
    "IS NULL",
    "IS NOT NULL",
    "CASE WHEN",
    "THEN",
    "ELSE",
    "END",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "FETCH FIRST",
    "UNION",
    "UNION ALL",
];

const ORDER_GROUP_CLAUSE_KEYWORDS: &[&str] = &[
    "HAVING",
    "ORDER BY",
    "LIMIT",
    "OFFSET",
    "FETCH FIRST",
    "UNION",
    "UNION ALL",
    "AND",
    "OR",
];

const INSERT_CLAUSE_KEYWORDS: &[&str] = &["INTO", "VALUES", "SELECT", "WITH", "ON"];

const UPDATE_CLAUSE_KEYWORDS: &[&str] = &["SET", "WHERE", "FROM", "AS"];

const SET_CLAUSE_KEYWORDS: &[&str] = &["WHERE", "CASE WHEN", "THEN", "ELSE", "END", "AND", "OR"];

const DELETE_CLAUSE_KEYWORDS: &[&str] = &["FROM", "WHERE", "AS"];

const WITH_CLAUSE_KEYWORDS: &[&str] = &[
    "RECURSIVE",
    "AS",
    "SELECT",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
];

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "RIGHT JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "ON",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "FETCH FIRST",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "CREATE TABLE",
    "ALTER TABLE",
    "DROP TABLE",
    "CREATE INDEX",
    "DISTINCT",
    "UNION",
    "UNION ALL",
    "CASE WHEN",
    "THEN",
    "ELSE",
    "END",
    "AS",
    "AND",
    "OR",
    "NOT",
    "IN",
    "EXISTS",
    "BETWEEN",
    "LIKE",
    "IS NULL",
    "IS NOT NULL",
    "WITH",
    "RECURSIVE",
    "OVER",
    "PARTITION BY",
];

const COMMON_SQL_FUNCTIONS: &[&str] = &[
    "COUNT(*)",
    "SUM()",
    "AVG()",
    "MIN()",
    "MAX()",
    "COALESCE()",
    "NULLIF()",
    "CAST()",
    "LOWER()",
    "UPPER()",
    "TRIM()",
    "SUBSTR()",
    "LENGTH()",
    "ROUND()",
    "ABS()",
    "ROW_NUMBER()",
    "RANK()",
    "DENSE_RANK()",
    "LAG()",
    "LEAD()",
];

/// Dialect-specific SQL functions offered alongside common SQL functions in autocomplete.
pub fn dialect_sql_functions(db_type: DbType) -> &'static [&'static str] {
    match db_type {
        DbType::PostgreSql => &[
            "NOW()",
            "CURRENT_TIMESTAMP",
            "DATE_TRUNC()",
            "TO_CHAR()",
            "TO_TIMESTAMP()",
            "STRING_AGG()",
            "ARRAY_AGG()",
            "JSONB_EXTRACT_PATH_TEXT()",
            "JSONB_BUILD_OBJECT()",
            "UNNEST()",
            "GENERATE_SERIES()",
            "ILIKE",
            "EXTRACT()",
            "AGE()",
        ],
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => &[
            "NOW()",
            "CURDATE()",
            "DATE_FORMAT()",
            "STR_TO_DATE()",
            "DATEDIFF()",
            "DATE_ADD()",
            "IFNULL()",
            "IF()",
            "GROUP_CONCAT()",
            "CONCAT()",
            "CONCAT_WS()",
            "JSON_EXTRACT()",
            "JSON_OBJECT()",
            "SUBSTRING_INDEX()",
            "FIND_IN_SET()",
        ],
        DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle => &[
            "SYSDATE",
            "SYSTIMESTAMP",
            "NVL()",
            "NVL2()",
            "DECODE()",
            "TO_DATE()",
            "TO_CHAR()",
            "TO_NUMBER()",
            "TRUNC()",
            "ADD_MONTHS()",
            "MONTHS_BETWEEN()",
            "LISTAGG()",
            "REGEXP_LIKE()",
            "INSTR()",
            "WM_CONCAT()",
        ],
        DbType::SqlServer => &[
            "GETDATE()",
            "SYSDATETIME()",
            "ISNULL()",
            "IIF()",
            "DATEADD()",
            "DATEDIFF()",
            "FORMAT()",
            "CONVERT()",
            "STRING_AGG()",
            "STUFF()",
            "CHARINDEX()",
            "PATINDEX()",
            "JSON_VALUE()",
            "OPENJSON()",
        ],
        DbType::Sqlite => &[
            "DATETIME()",
            "DATE()",
            "STRFTIME()",
            "IFNULL()",
            "GROUP_CONCAT()",
            "JSON_EXTRACT()",
            "JSON_GROUP_ARRAY()",
            "PRINTF()",
            "INSTR()",
            "SUBSTR()",
            "TYPEOF()",
            "TOTAL()",
        ],
        DbType::ClickHouse => &[
            "now()",
            "today()",
            "toStartOfDay()",
            "toStartOfHour()",
            "toDateTime()",
            "toDate()",
            "uniqExact()",
            "quantile()",
            "argMax()",
            "argMin()",
            "groupArray()",
            "arrayJoin()",
            "multiIf()",
            "JSONExtractString()",
            "formatDateTime()",
        ],
        DbType::H2 => &[
            "CURRENT_TIMESTAMP",
            "FORMATDATETIME()",
            "PARSEDATETIME()",
            "DATEADD()",
            "DATEDIFF()",
            "IFNULL()",
            "GROUP_CONCAT()",
            "STRINGDECODE()",
            "CONCAT_WS()",
            "REGEXP_REPLACE()",
        ],
    }
}

/// Convert loaded foreign keys into a `RelationKnowledge` structure
/// ready for `infer_join_conditions`.
pub fn build_relation_knowledge(fk_pairs: &[TableRelationPair]) -> RelationKnowledge {
    let mut knowledge = RelationKnowledge::default();
    let mut seen_confirmed = HashSet::new();

    // Foreign keys discovered from ObjectDetail act as confirmed relations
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
    statement_completions(
        sql_before_cursor,
        sql_before_cursor,
        catalog,
        &[],
        None,
        table_columns,
        None,
        None,
        table_primary_keys,
        knowledge,
        db_type,
        prefix,
        current_locale(),
    )
}

fn contextual_sql_keywords(before: &str, expression: bool) -> &'static [&'static str] {
    let trimmed = before.trim();
    if trimmed.is_empty() || trimmed.ends_with(';') {
        return SQL_STATEMENT_START_KEYWORDS;
    }
    let last_token = trailing_identifier(trimmed).to_ascii_uppercase();
    if expression {
        return match last_token.as_str() {
            "SELECT" => &["DISTINCT", "*"],
            _ => &[],
        };
    }
    let tokens = tokenize_simple(trimmed);
    for tok in tokens.iter().rev() {
        match tok.to_ascii_uppercase().as_str() {
            "WHERE" | "HAVING" | "ON" => return PREDICATE_CLAUSE_KEYWORDS,
            "GROUP" | "ORDER" => return ORDER_GROUP_CLAUSE_KEYWORDS,
            "FROM" | "JOIN" => return FROM_CLAUSE_KEYWORDS,
            "SELECT" => return SELECT_CLAUSE_KEYWORDS,
            "SET" => return SET_CLAUSE_KEYWORDS,
            "UPDATE" => return UPDATE_CLAUSE_KEYWORDS,
            "INSERT" => return INSERT_CLAUSE_KEYWORDS,
            "DELETE" => return DELETE_CLAUSE_KEYWORDS,
            "WITH" => return WITH_CLAUSE_KEYWORDS,
            _ => {}
        }
    }
    SQL_KEYWORDS
}

fn object_position(before: &str) -> bool {
    matches!(
        trailing_identifier(before.trim_end())
            .to_ascii_uppercase()
            .as_str(),
        "FROM" | "JOIN" | "UPDATE" | "INTO"
    )
}

const COMPLETION_LIMIT: usize = 64;

/// 按精确、前缀、包含三档收集。大目录只为最终可能显示的对象分配候选文本。
fn suggest_objects(
    cat: &SchemaCatalog,
    needle: &str,
    relations_only: bool,
    push: &mut impl FnMut(CompletionItem),
) {
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for item in cat.all_items() {
        if relations_only
            && !matches!(
                item.kind,
                None | Some(SchemaObjectKind::View | SchemaObjectKind::MaterializedView)
            )
        {
            continue;
        }
        let group = if needle.is_empty() {
            1
        } else {
            let name = item.name.to_ascii_lowercase();
            match name.find(needle) {
                Some(0) if name.len() == needle.len() => 0,
                Some(0) => 1,
                Some(_) => 2,
                None => continue,
            }
        };
        if groups[group].len() < COMPLETION_LIMIT {
            groups[group].push(item);
        } else if needle.is_empty() {
            break;
        }
    }
    for item in groups.into_iter().flatten().take(COMPLETION_LIMIT) {
        let kind = match item.kind {
            None => "TABLE",
            Some(SchemaObjectKind::View) => "VIEW",
            Some(SchemaObjectKind::MaterializedView) => "MATVIEW",
            Some(SchemaObjectKind::Function) => "FUNC",
            Some(SchemaObjectKind::Procedure) => "PROC",
            Some(SchemaObjectKind::Trigger) => "TRIG",
            Some(SchemaObjectKind::Sequence) => "SEQ",
        };
        push(CompletionItem {
            label: item.name.clone(),
            insert_text: item.name.clone(),
            kind,
            detail: item
                .comment
                .clone()
                .or_else(|| item.kind.map(|_| item.object_type.clone())),
        });
    }
}

fn rank_completions(out: &mut Vec<CompletionItem>, needle: &str) {
    // 对所有匹配先排序再限量，确保页尾的前缀匹配优先于中间包含的项。
    out.sort_by_cached_key(|item| {
        let label = item.label.to_ascii_lowercase();
        (
            item.kind != "JOIN",
            label != needle,
            !label.starts_with(needle),
            match item.kind {
                "COL" => 0,
                "KW" => 1,
                "FN" => 2,
                _ => 3,
            },
        )
    });
    out.truncate(COMPLETION_LIMIT);
}

type QualifiedColumnsMap = HashMap<(String, String), (String, Vec<JoinColumn>)>;

#[allow(clippy::too_many_arguments)]
fn statement_completions(
    statement: &str,
    sql_before_cursor: &str,
    catalog: Option<&SchemaCatalog>,
    known_schemas: &[String],
    dot_schema_catalog: Option<&SchemaCatalog>,
    table_columns: &[(String, Vec<JoinColumn>)],
    qualified_columns: Option<&QualifiedColumnsMap>,
    default_schema: Option<&str>,
    table_primary_keys: &HashMap<String, Vec<String>>,
    knowledge: Option<&RelationKnowledge>,
    db_type: DbType,
    prefix: &str,
    locale: Locale,
) -> Vec<CompletionItem> {
    let needle = prefix.trim().to_ascii_lowercase();
    let before = sql_before_cursor
        .strip_suffix(prefix)
        .unwrap_or(sql_before_cursor);
    let object_context = object_position(before);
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
        let aliases = extract_table_aliases(statement);
        let qual_low = qual.to_ascii_lowercase();
        let mut emitted_cols = false;
        if let Some(ref_tbl) = aliases.get(&qual_low) {
            let target_sc = ref_tbl.schema.as_deref().or(default_schema);
            let col_key = (
                normalize_schema_key(target_sc),
                ref_tbl.table.to_ascii_lowercase(),
            );
            if let Some((tbl, cols)) = qualified_columns.and_then(|map| map.get(&col_key)) {
                emitted_cols = true;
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
            if !emitted_cols && qualified_columns.is_none() {
                for (tbl, cols) in table_columns {
                    if tbl.eq_ignore_ascii_case(&ref_tbl.table) {
                        for c in cols {
                            if needle.is_empty() || c.name.to_ascii_lowercase().contains(&needle) {
                                push_unique(CompletionItem {
                                    label: c.name.clone(),
                                    insert_text: c.name.clone(),
                                    kind: "COL",
                                    detail: Some(format!(
                                        "{tbl}.{}",
                                        c.col_type.as_deref().unwrap_or("")
                                    )),
                                });
                            }
                        }
                    }
                }
            }
        } else {
            let col_key = (normalize_schema_key(default_schema), qual_low.clone());
            if let Some((tbl, cols)) = qualified_columns.and_then(|map| map.get(&col_key)) {
                emitted_cols = true;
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
            if !emitted_cols && qualified_columns.is_none() {
                for (tbl, cols) in table_columns {
                    if tbl.eq_ignore_ascii_case(&qual) {
                        for c in cols {
                            if needle.is_empty() || c.name.to_ascii_lowercase().contains(&needle) {
                                push_unique(CompletionItem {
                                    label: c.name.clone(),
                                    insert_text: c.name.clone(),
                                    kind: "COL",
                                    detail: Some(format!(
                                        "{tbl}.{}",
                                        c.col_type.as_deref().unwrap_or("")
                                    )),
                                });
                            }
                        }
                    }
                }
            }
        }
        // Also check `schema.<object>` (explicit cross-schema catalog or current tab catalog)
        if !aliases.contains_key(&qual_low)
            && let Some(cat) = dot_schema_catalog
                .filter(|c| c.matches_schema(Some(&qual)))
                .or_else(|| catalog.filter(|c| c.matches_schema(Some(&qual))))
        {
            suggest_objects(
                cat,
                &needle,
                object_position(before.trim_end_matches('.').trim_end_matches(is_ident_char)),
                &mut push_unique,
            );
        }
        rank_completions(&mut out, &needle);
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
        for suggestion in with_locale(locale, || {
            infer_join_conditions(&joined, &existing, knowledge)
        })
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
    let before_trim = before.trim();
    let stmt_start = before_trim.is_empty() || before_trim.ends_with(';');
    if !object_context && !stmt_start {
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
    }

    // 4. Schema catalog objects & live schema names (skip at statement start so empty / post-`;`
    //    positions stay focused on valid statement-starting keywords)
    if !stmt_start {
        if let Some(cat) = catalog {
            suggest_objects(cat, &needle, object_context, &mut push_unique);
        }
        let schema_names: &[String] = if !known_schemas.is_empty() {
            known_schemas
        } else {
            catalog.map(|c| c.schemas.as_slice()).unwrap_or(&[])
        };
        for sc in schema_names {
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

    // 5. Grammar-aware SQL keywords (statement start vs clause context vs expression trigger)
    let expression = needle.is_empty() && completion_context_trigger(sql_before_cursor);
    if !object_context {
        let keywords = contextual_sql_keywords(before, expression);
        for &kw in keywords {
            if needle.is_empty() || kw.to_ascii_lowercase().starts_with(&needle) {
                push_unique(CompletionItem {
                    label: kw.to_string(),
                    insert_text: kw.to_string(),
                    kind: "KW",
                    detail: Some(EditorMsg::CompletionKeyword.get(locale).to_string()),
                });
            }
        }
    }

    // 6. Dialect-specific + Common SQL Functions
    if !object_context && !stmt_start {
        let fn_detail = i18n_editor::format_dialect_function(db_type.label_for(locale), locale);
        for &func in dialect_sql_functions(db_type)
            .iter()
            .chain(COMMON_SQL_FUNCTIONS.iter())
        {
            if expression || (!needle.is_empty() && func.to_ascii_lowercase().contains(&needle)) {
                push_unique(CompletionItem {
                    label: func.to_string(),
                    insert_text: func.to_string(),
                    kind: "FN",
                    detail: Some(fn_detail.clone()),
                });
            }
        }
    }

    rank_completions(&mut out, &needle);
    out
}

fn qualifier_before_cursor_dot(sql_before_cursor: &str, prefix: &str) -> Option<String> {
    let without_prefix = sql_before_cursor.strip_suffix(prefix)?;
    let before_dot = without_prefix.strip_suffix('.')?;
    let qual = trailing_identifier(before_dot);
    (!qual.is_empty()).then_some(qual)
}

/// Table reference extracted from SQL (`FROM` / `JOIN` / `UPDATE` / `INTO`), preserving any
/// explicit `schema.` qualifier so cross-schema column lookup targets the right schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferencedTable {
    pub schema: Option<String>,
    pub table: String,
}

fn strip_ident_quotes(raw: &str) -> &str {
    raw.trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
}

fn split_qualified_ident(raw: &str) -> (Option<String>, String) {
    let parts: Vec<&str> = raw
        .split('.')
        .map(strip_ident_quotes)
        .filter(|p| !p.is_empty())
        .collect();
    match parts.len() {
        0 => (None, String::new()),
        1 => (None, parts[0].to_string()),
        n => (Some(parts[n - 2].to_string()), parts[n - 1].to_string()),
    }
}

fn extract_table_aliases(sql: &str) -> HashMap<String, ReferencedTable> {
    let mut map = HashMap::new();
    let tokens = tokenize_simple(sql);
    let mut i = 0;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
            && let Some(raw_tbl) = tokens.get(i + 1)
        {
            let (schema, table) = split_qualified_ident(raw_tbl);
            if !table.is_empty() && !is_clause_keyword(&table) {
                let ref_tbl = ReferencedTable {
                    schema,
                    table: table.clone(),
                };
                map.insert(table.to_ascii_lowercase(), ref_tbl.clone());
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
                        map.insert(alias_bare.to_ascii_lowercase(), ref_tbl);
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
        "ON" | "WHERE"
            | "JOIN"
            | "LEFT"
            | "RIGHT"
            | "INNER"
            | "OUTER"
            | "FULL"
            | "CROSS"
            | "GROUP"
            | "ORDER"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "SET"
            | "VALUES"
            | "UNION"
            | "USING"
            | "SELECT"
            | "FROM"
            | "AS"
    )
}

fn bare_ident(raw: &str) -> &str {
    raw.rsplit('.')
        .next()
        .unwrap_or(raw)
        .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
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

/// 仅在完整子句后输入空格时自动弹出，换行和缩进不抢占下一次按键。
fn completion_context_trigger(sql_before_cursor: &str) -> bool {
    sql_before_cursor.ends_with(' ')
        && matches!(
            trailing_identifier(sql_before_cursor.trim_end())
                .to_ascii_uppercase()
                .as_str(),
            "SELECT"
                | "FROM"
                | "JOIN"
                | "UPDATE"
                | "INTO"
                | "WHERE"
                | "ON"
                | "SET"
                | "AND"
                | "OR"
                | "BY"
                | "HAVING"
        )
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
    let mut start = safe;
    while let Some(ch) = sql[..start].chars().next_back() {
        if is_ident_char(ch) {
            start -= ch.len_utf8();
        } else {
            break;
        }
    }
    let mut end = safe;
    while let Some(ch) = sql[end..].chars().next() {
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

/// O(log N + line_len) Rope-backed UTF-8 byte offset -> 0-based LSP `Position` (line, UTF-16 col).
fn rope_offset_to_lsp_position(rope: &Rope, byte_offset: usize) -> Position {
    let clamped = byte_offset.min(rope.len());
    let pt = rope.offset_to_point(clamped);
    let line_start = rope.line_start_offset(pt.row);
    let col_bytes = clamped.saturating_sub(line_start);
    let line_slice = rope.slice_line(pt.row);
    let col_utf16: u32 = match line_slice.as_str() {
        Some(s) => {
            let safe = s.floor_char_boundary(col_bytes.min(s.len()));
            s[..safe].chars().map(|ch| ch.len_utf16() as u32).sum()
        }
        None => {
            let owned = line_slice.to_string();
            let safe = owned.floor_char_boundary(col_bytes.min(owned.len()));
            owned[..safe].chars().map(|ch| ch.len_utf16() as u32).sum()
        }
    };
    Position::new(pt.row as u32, col_utf16)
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
        if c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '`' | '"' | '[' | ']') {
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

/// Extract referenced `(explicit_schema, table)` pairs (after `FROM`, `JOIN`, `UPDATE`, `INTO`)
/// in order of appearance, deduplicated case-insensitively by `(schema, table)` while preserving
/// the final occurrence order so the newly joined table sits last for `infer_join_conditions`.
pub fn extract_referenced_table_refs(sql: &str) -> Vec<ReferencedTable> {
    let tokens = tokenize_simple(sql);
    let mut out: Vec<ReferencedTable> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
            && let Some(raw_tbl) = tokens.get(i + 1)
        {
            let (schema, table) = split_qualified_ident(raw_tbl);
            let bare_up = table.to_ascii_uppercase();
            if !table.is_empty()
                && !matches!(
                    bare_up.as_str(),
                    "SELECT"
                        | "WHERE"
                        | "SET"
                        | "VALUES"
                        | "ON"
                        | "LEFT"
                        | "RIGHT"
                        | "INNER"
                        | "OUTER"
                        | "CROSS"
                        | "LATERAL"
                )
            {
                let sc_key = normalize_schema_key(schema.as_deref());
                let tbl_low = table.to_ascii_lowercase();
                if let Some(pos) = out.iter().position(|t| {
                    normalize_schema_key(t.schema.as_deref()) == sc_key
                        && t.table.to_ascii_lowercase() == tbl_low
                }) {
                    out.remove(pos);
                }
                out.push(ReferencedTable { schema, table });
            }
        }
        i += 1;
    }
    out
}

/// Extract referenced table names (after `FROM`, `JOIN`, `UPDATE`, `INTO`) in order of appearance,
/// deduplicated case-insensitively while preserving the final occurrence order so the newly joined
/// table sits last for `infer_join_conditions`.
pub fn extract_referenced_tables(sql: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in extract_referenced_table_refs(sql) {
        let low = item.table.to_ascii_lowercase();
        if let Some(pos) = out.iter().position(|t| t.to_ascii_lowercase() == low) {
            out.remove(pos);
        }
        out.push(item.table);
    }
    out
}

/// 纯文本预览和实际编辑共用同一段替换范围，防止在标识符中间补全时重复后缀。
fn completion_edit<'a>(
    text: &str,
    cursor: usize,
    item: &'a CompletionItem,
) -> (std::ops::Range<usize>, &'a str, usize) {
    let cursor = text.floor_char_boundary(cursor.min(text.len()));
    let mut range = cursor..cursor;
    let mut insert = item.insert_text.as_str();
    if item.kind != "JOIN" {
        range.start = text[..cursor].trim_end_matches(is_ident_char).len();
        range.end = text.len() - text[cursor..].trim_start_matches(is_ident_char).len();
    }
    let mut caret = range.start + insert.len();
    if item.kind == "FN" {
        if let Some((name, _)) = insert.split_once('(')
            && text[range.end..].starts_with('(')
        {
            insert = name;
            caret = range.start + name.len() + 1;
        } else if insert.ends_with("()") {
            caret -= 1;
        }
    }
    (range, insert, caret)
}

/// Result of deciding whether to format the selected SQL fragment or the full tab text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatSqlTarget {
    Selection {
        start: usize,
        end: usize,
        replacement: String,
    },
    Whole(String),
}

/// Format only the selected SQL fragment when the selection contains non-whitespace characters,
/// preserving leading/trailing whitespace around the selection; otherwise format the whole tab.
pub fn format_sql_for_selection(
    full_text: &str,
    sel_start: usize,
    sel_end: usize,
    db_type: DbType,
) -> FormatSqlTarget {
    format_sql_for_selection_with_options(
        full_text,
        sel_start,
        sel_end,
        db_type,
        &zql_core::SqlFormatOptions::default(),
    )
}

/// Format the selected SQL fragment (or whole text) using explicit [`zql_core::SqlFormatOptions`].
pub fn format_sql_for_selection_with_options(
    full_text: &str,
    sel_start: usize,
    sel_end: usize,
    db_type: DbType,
    options: &zql_core::SqlFormatOptions,
) -> FormatSqlTarget {
    let lo = full_text.floor_char_boundary(sel_start.min(sel_end).min(full_text.len()));
    let hi = full_text.floor_char_boundary(sel_start.max(sel_end).min(full_text.len()));
    if lo < hi {
        let selected = &full_text[lo..hi];
        let trimmed = selected.trim();
        if !trimmed.is_empty() {
            let leading_len = selected.len() - selected.trim_start().len();
            let trailing_start = selected.trim_end().len();
            let leading_ws = &selected[..leading_len];
            let trailing_ws = &selected[trailing_start..];
            let formatted_core = SqlFormatter::format_with_options(trimmed, db_type, options);
            return FormatSqlTarget::Selection {
                start: lo,
                end: hi,
                replacement: format!("{leading_ws}{formatted_core}{trailing_ws}"),
            };
        }
    }
    FormatSqlTarget::Whole(SqlFormatter::format_with_options(full_text, db_type, options))
}

/// Format the selected SQL fragment when non-empty; otherwise locate and format only the single
/// SQL statement under `cursor` via `SqlSplitter::split`, leaving sibling statements untouched (`P-08`).
pub fn format_sql_for_selection_or_cursor(
    full_text: &str,
    sel_start: usize,
    sel_end: usize,
    cursor: usize,
    db_type: DbType,
    delimiter: Option<&str>,
) -> FormatSqlTarget {
    format_sql_for_selection_or_cursor_with_options(
        full_text,
        sel_start,
        sel_end,
        cursor,
        db_type,
        delimiter,
        &zql_core::SqlFormatOptions::default(),
    )
}

/// Format the selected SQL fragment or statement under cursor using explicit [`zql_core::SqlFormatOptions`].
pub fn format_sql_for_selection_or_cursor_with_options(
    full_text: &str,
    sel_start: usize,
    sel_end: usize,
    cursor: usize,
    db_type: DbType,
    delimiter: Option<&str>,
    options: &zql_core::SqlFormatOptions,
) -> FormatSqlTarget {
    let lo = full_text.floor_char_boundary(sel_start.min(sel_end).min(full_text.len()));
    let hi = full_text.floor_char_boundary(sel_start.max(sel_end).min(full_text.len()));
    if lo < hi && !full_text[lo..hi].trim().is_empty() {
        return format_sql_for_selection_with_options(full_text, lo, hi, db_type, options);
    }
    let spans = SqlSplitter::split(full_text, db_type, delimiter);
    if spans.is_empty() {
        return FormatSqlTarget::Whole(SqlFormatter::format_with_options(
            full_text, db_type, options,
        ));
    }
    let safe_cursor = full_text.floor_char_boundary(cursor.min(full_text.len()));
    let hit = spans
        .iter()
        .find(|s| safe_cursor >= s.start_offset && safe_cursor <= s.end_offset)
        .or_else(|| spans.iter().rev().find(|s| s.end_offset < safe_cursor))
        .or_else(|| spans.first());
    if let Some(span) = hit
        && span.start_offset <= span.end_offset
        && span.end_offset <= full_text.len()
    {
        let raw_stmt = &full_text[span.start_offset..span.end_offset];
        let replacement = SqlFormatter::format_with_options(raw_stmt, db_type, options);
        return FormatSqlTarget::Selection {
            start: span.start_offset,
            end: span.end_offset,
            replacement,
        };
    }
    FormatSqlTarget::Whole(SqlFormatter::format_with_options(full_text, db_type, options))
}

pub fn apply_completion_to_text(
    text: &str,
    cursor: usize,
    item: &CompletionItem,
) -> (String, usize) {
    let (range, insert, caret) = completion_edit(text, cursor, item);
    let mut next = text.to_owned();
    next.replace_range(range, insert);
    (next, caret)
}

/// Pick the catalog whose loaded objects match this SQL tab's `execution_schema`.
/// Never accepts an empty namespace-only shell (`objects_loaded == false`) and never falls back
/// to an explorer catalog loaded for a different schema (prevents empty completions and false
/// "unknown object" diagnostics when explorer and SQL tab target different connections/schemas).
pub fn resolve_editor_catalog<'a>(
    execution_schema: Option<&str>,
    explorer_catalog: Option<&'a SchemaCatalog>,
    tab_catalog: Option<&'a SchemaCatalog>,
) -> Option<&'a SchemaCatalog> {
    let target_schema = execution_schema.map(str::trim).filter(|s| !s.is_empty());
    let explorer = explorer_catalog.filter(|c| c.objects_loaded && c.matches_schema(target_schema));
    let local = tab_catalog.filter(|c| c.objects_loaded && c.matches_schema(target_schema));
    match (
        explorer.filter(|c| complete_catalog(c)),
        local.filter(|c| complete_catalog(c)),
    ) {
        (Some(exp), Some(loc)) => {
            if loc.revision > exp.revision {
                Some(loc)
            } else {
                Some(exp)
            }
        }
        (Some(exp), None) => Some(exp),
        (None, Some(loc)) => Some(loc),
        (None, None) => local.or(explorer),
    }
}

/// Borrow the shared `SchemaCatalog` for `(connection_id, target_schema)` while strictly
/// refusing to fall back to the sidebar's arbitrary `catalogs[cid]` when `target_schema` is
/// `None` on a real connection (`state.connection_by_id(connection_id).is_some()`).
fn lookup_tab_shared_catalog_ref<'a>(
    state: &'a AppState,
    connection_id: i64,
    target_schema: Option<&str>,
) -> Option<&'a SchemaCatalog> {
    if target_schema.is_none() && state.connection_by_id(connection_id).is_some() {
        return state
            .schema_catalogs
            .get(&(connection_id, String::new()))
            .map(Arc::as_ref);
    }
    state.schema_catalog_ref(connection_id, target_schema)
}

fn lookup_tab_shared_catalog_arc(
    state: &AppState,
    connection_id: i64,
    target_schema: Option<&str>,
) -> Option<Arc<SchemaCatalog>> {
    if target_schema.is_none() && state.connection_by_id(connection_id).is_some() {
        return state
            .schema_catalogs
            .get(&(connection_id, String::new()))
            .cloned();
    }
    state.schema_catalog(connection_id, target_schema)
}

pub(crate) fn complete_catalog(cat: &SchemaCatalog) -> bool {
    cat.objects_loaded
        && !cat.has_more
        && !cat.loading
        && cat.error.is_none()
        && cat.loaded_keyword.trim().is_empty()
}

const LARGE_SQL_DEBOUNCE_BYTES: usize = 64 * 1024;
const LARGE_SQL_DEBOUNCE_MS: u64 = 100;
const CATALOG_FETCH_RETRY_COOLDOWN: Duration = Duration::from_secs(3);
const MAX_SHARED_EDITOR_CATALOGS: usize = 32;
const MAX_SHARED_EDITOR_TABLES: usize = 512;

fn can_retry_after(failed_at: Option<Instant>, now: Instant) -> bool {
    failed_at.is_none_or(|t| now.saturating_duration_since(t) >= CATALOG_FETCH_RETRY_COOLDOWN)
}

#[derive(Clone)]
struct SharedTableColumns {
    table_name: String,
    columns: Vec<JoinColumn>,
    primary_keys: Vec<String>,
    fk_pairs: Vec<TableRelationPair>,
}

#[derive(Default)]
struct SharedEditorMetadataStore {
    catalogs: HashMap<(i64, String), Arc<SchemaCatalog>>,
    tables: HashMap<(i64, String, String), Arc<SharedTableColumns>>,
}

impl SharedEditorMetadataStore {
    fn get_catalog(&self, conn_id: i64, schema: Option<&str>) -> Option<Arc<SchemaCatalog>> {
        let key = (conn_id, normalize_schema_key(schema));
        self.catalogs.get(&key).cloned()
    }

    fn put_catalog(&mut self, conn_id: i64, schema: Option<&str>, catalog: Arc<SchemaCatalog>) {
        let key = (conn_id, normalize_schema_key(schema));
        if self.catalogs.len() >= MAX_SHARED_EDITOR_CATALOGS
            && !self.catalogs.contains_key(&key)
            && let Some(evict) = self.catalogs.keys().next().cloned()
        {
            self.catalogs.remove(&evict);
        }
        self.catalogs.insert(key, catalog);
    }

    fn get_table(
        &self,
        conn_id: i64,
        schema: Option<&str>,
        table_lower: &str,
    ) -> Option<Arc<SharedTableColumns>> {
        let sc = normalize_schema_key(schema);
        self.tables
            .get(&(conn_id, sc, table_lower.to_string()))
            .cloned()
    }

    fn put_table(
        &mut self,
        conn_id: i64,
        schema: Option<&str>,
        table_lower: String,
        entry: Arc<SharedTableColumns>,
    ) {
        let sc = normalize_schema_key(schema);
        let key = (conn_id, sc, table_lower);
        if self.tables.len() >= MAX_SHARED_EDITOR_TABLES
            && !self.tables.contains_key(&key)
            && let Some(evict) = self.tables.keys().next().cloned()
        {
            self.tables.remove(&evict);
        }
        self.tables.insert(key, entry);
    }

    fn invalidate(&mut self, conn_id: i64, schema: Option<&str>) {
        let norm = normalize_schema_key(schema);
        if norm.is_empty() {
            self.catalogs.retain(|(cid, _), _| *cid != conn_id);
            self.tables.retain(|(cid, _, _), _| *cid != conn_id);
        } else {
            self.catalogs.remove(&(conn_id, norm.clone()));
            self.catalogs.remove(&(conn_id, String::new()));
            self.tables
                .retain(|(cid, s, _), _| *cid != conn_id || (s != &norm && !s.is_empty()));
        }
    }
}

static SHARED_EDITOR_METADATA: LazyLock<Mutex<SharedEditorMetadataStore>> =
    LazyLock::new(|| Mutex::new(SharedEditorMetadataStore::default()));

fn build_schema_catalog_from_complete(
    conn_id: i64,
    exec_sc: Option<String>,
    known_schemas: Vec<String>,
    complete: &CompleteSchemaCatalog,
) -> SchemaCatalog {
    let resolved_schema = exec_sc
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            complete
                .schema_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| complete.objects.first().and_then(|o| o.schema_name.clone()))
        .or_else(|| {
            complete
                .schema_objects
                .first()
                .and_then(|o| o.schema_name.clone())
        });

    let mut cat = SchemaCatalog {
        active_schema: resolved_schema.clone(),
        schemas: known_schemas,
        objects_loaded: true,
        truncated: false,
        loading: false,
        loading_more: false,
        error: None,
        has_more: false,
        loaded_keyword: String::new(),
        ..Default::default()
    };

    let mut items = Vec::with_capacity(complete.objects.len() + complete.schema_objects.len());
    for obj in complete.objects.iter() {
        let schema = obj.schema_name.clone().or_else(|| resolved_schema.clone());
        let upper = obj.object_type.to_ascii_uppercase();
        let kind = match upper.as_str() {
            "VIEW" => Some(SchemaObjectKind::View),
            "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" => Some(SchemaObjectKind::MaterializedView),
            "SEQUENCE" => Some(SchemaObjectKind::Sequence),
            "TRIGGER" => Some(SchemaObjectKind::Trigger),
            "PROCEDURE" => Some(SchemaObjectKind::Procedure),
            "FUNCTION" => Some(SchemaObjectKind::Function),
            _ => None,
        };
        items.push(CatalogObjectItem {
            connection_id: conn_id,
            schema,
            name: obj.name.clone(),
            object_type: obj.object_type.clone(),
            kind,
            comment: obj.remarks.clone(),
        });
    }
    for sobj in complete.schema_objects.iter() {
        let obj_type = match sobj.kind {
            SchemaObjectKind::View => "VIEW",
            SchemaObjectKind::MaterializedView => "MATERIALIZED_VIEW",
            SchemaObjectKind::Sequence => "SEQUENCE",
            SchemaObjectKind::Trigger => "TRIGGER",
            SchemaObjectKind::Procedure => "PROCEDURE",
            SchemaObjectKind::Function => "FUNCTION",
        };
        items.push(CatalogObjectItem {
            connection_id: conn_id,
            schema: sobj.schema_name.clone().or_else(|| resolved_schema.clone()),
            name: sobj.name.clone(),
            object_type: obj_type.to_string(),
            kind: Some(sobj.kind),
            comment: sobj.subtype.clone(),
        });
    }
    cat.push_items_dedup(items);
    cat.total_count = cat.loaded_count();
    cat
}

pub type SaveSnippetCallback = std::rc::Rc<dyn Fn(String, &mut Window, &mut gpui_kit::App)>;

type KnownObjectsCacheKey = (u64, String, usize);
type CursorSyncKey = (u64, usize, usize, usize);

/// 只有这些共享状态参与补全和诊断。仅追踪当前连接的命名空间与当前页签目标 Schema 目录，
/// 避免无关连接更新触发当前编辑器重算与重绘。
#[derive(PartialEq, Eq)]
struct AnalysisInputs {
    dialect: DbType,
    connection_namespaces_hash: u64,
    catalog: Option<(u64, bool)>,
}

fn hash_connection_namespaces(state: &AppState, connection_id: i64) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let schemas = state.connection_schema_names(connection_id);
    schemas.len().hash(&mut hasher);
    for sc in schemas {
        sc.hash(&mut hasher);
    }
    if let Some(ns) = state.connection_namespaces(connection_id) {
        ns.loading.hash(&mut hasher);
        ns.error.is_some().hash(&mut hasher);
    }
    hasher.finish()
}

/// GPUI SQL Editor wrapping `gpui-kit`'s `Editor` with pure-Rust dialect-aware incremental SQL highlighting,
/// interactive autocomplete popup, real in-editor squiggly unknown-object diagnostics, relation-backed JOIN inference,
/// cursor-aware Go-to-Definition, statement-at-cursor extraction, delimiter picker, and formatter.
pub struct SqlEditorView {
    tab_id: Option<DocumentTabId>,
    connection_id: i64,
    execution_schema: Option<String>,
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    pub editor_state: Entity<EditorState>,
    highlight_handle: zql_ui_shell::SqlHighlightHandle,
    soft_wrap: bool,
    pub delimiter: Option<String>,
    pub on_save_snippet: Option<SaveSnippetCallback>,
    pub show_completions: bool,
    pub selected_completion_idx: usize,
    completion_prefix: String,
    completion_scroll_handle: ScrollHandle,
    completion_anchor: Option<usize>,
    accepting_completion: bool,
    running_started_at: Option<Instant>,
    tx_locked: bool,
    deferred_diagnostic: Option<UnknownObjectMark>,
    pub diagnostics: Vec<UnknownObjectMark>,
    first_diagnostic_line: Option<u32>,
    diagnostic_cycle_idx: usize,
    pub completions: Vec<CompletionItem>,
    pub known_columns: Vec<(String, Vec<JoinColumn>)>,
    known_columns_map: QualifiedColumnsMap,
    known_primary_keys: HashMap<String, Vec<String>>,
    known_fk_pairs: Vec<TableRelationPair>,
    relation_knowledge: RelationKnowledge,
    loaded_column_tables: HashSet<(String, String)>,
    pending_column_tables: HashSet<(String, String)>,
    tab_schema_catalog: Option<Arc<SchemaCatalog>>,
    cross_schema_catalogs: HashMap<String, Arc<SchemaCatalog>>,
    pending_cross_schemas: HashSet<String>,
    cross_schema_failed_at: HashMap<String, Instant>,
    metadata_schema: Option<String>,
    metadata_generation: u64,
    pending_force_invalidate: bool,
    last_analysis_inputs: Option<AnalysisInputs>,
    catalog_fetch_failed_at: Option<Instant>,
    tab_schema_catalog_loading: bool,
    buffer_revision: u64,
    cached_sql: Option<Arc<String>>,
    cached_known_objects: Option<(KnownObjectsCacheKey, Arc<KnownSchemaObjects>)>,
    last_cursor_sync_key: Option<CursorSyncKey>,
    large_script_debounce_seq: u64,
    def_link_decorations: TextDecorationCollection,
    pub(crate) hovered_def_ref: Option<SqlObjectRef>,
    _subscriptions: Vec<Subscription>,
}

impl SqlEditorView {
    fn completion_anchor_valid(&self, cx: &gpui_kit::App) -> bool {
        let st = self.editor_state.read(cx);
        self.completion_anchor == Some(st.cursor())
            && !st.is_composing()
            && st.selected_range().is_empty()
            && st.selections().len() == 1
    }

    fn completion_keyboard_active(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.completion_open(window, cx)
            && popup::positioned_popup(
                self.editor_state.read(cx),
                window.viewport_size(),
                self.completions.len(),
            )
            .is_some()
    }

    fn completion_open(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.show_completions
            && !self.completions.is_empty()
            && self.completion_anchor_valid(cx)
            && self
                .editor_state
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    pub fn new(
        connection_id: i64,
        execution_schema: Option<String>,
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        initial_sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_db_type = app_state
            .read(cx)
            .connection_by_id(connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::PostgreSql);
        let highlight_handle = zql_ui_shell::SqlHighlightHandle::new(Some(initial_db_type));
        let handle_for_editor = highlight_handle.clone();
        let editor_state = cx.new(|cx| {
            let mut st = handle_for_editor
                .configure(EditorState::new(window, cx))
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
                .folding(true);
            if let Some(sql) = initial_sql {
                st = st.default_value(sql);
            }
            st
        });
        let def_link_decorations = editor_state.update(cx, |st, cx| {
            st.create_decorations_collection(Vec::new(), cx)
        });
        let input_sub = cx.subscribe_in(
            &editor_state,
            window,
            |this, editor, ev: &InputEvent, window, cx| {
                match ev {
                    InputEvent::Change => {
                        this.bump_buffer_revision();
                        this.update_hovered_definition(None, cx);
                        // replace 也会异步发送 Change，确认候选时不能再次触发自动补全。
                        let automatic = !std::mem::take(&mut this.accepting_completion)
                            && editor.read(cx).focus_handle(cx).is_focused(window);
                        this.recompute_intelligence(automatic, cx);
                        this.sync_cursor_to_status_bar(cx);
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.update_hovered_definition(None, cx);
                        this.dismiss_completions(cx);
                    }
                    _ => {}
                }
            },
        );
        let caret_obs = cx.observe(&editor_state, |this, _, cx| {
            if this.completion_anchor.is_some() && !this.completion_anchor_valid(cx) {
                this.dismiss_completions(cx);
            }
        });
        let app_obs = cx.observe(&app_state, |this, _, cx| {
            // 光标、运行计时和其他标签页的变化不需要重新分析当前缓冲区。
            if this.last_analysis_inputs.as_ref() != Some(&this.analysis_inputs(cx)) {
                this.recompute_intelligence(false, cx);
                cx.notify();
            }
        });
        let app_ev_sub = cx.subscribe_in(
            &app_state,
            window,
            move |this, _, ev: &WorkbenchEvent, _, cx| match ev {
                WorkbenchEvent::MetadataInvalidated {
                    connection_id,
                    schema,
                } if *connection_id == this.connection_id => {
                    if let Ok(mut shared) = SHARED_EDITOR_METADATA.lock() {
                        shared.invalidate(*connection_id, schema.as_deref());
                    }
                    let norm = normalize_schema_key(schema.as_deref());
                    this.pending_force_invalidate = true;
                    if norm.is_empty() {
                        this.invalidate_metadata();
                        this.recompute_intelligence(false, cx);
                        cx.notify();
                    } else {
                        this.cross_schema_catalogs.remove(&norm);
                        this.cross_schema_catalogs.remove("");
                        this.cross_schema_failed_at.remove(&norm);
                        this.loaded_column_tables
                            .retain(|(sc, _)| sc != &norm && !sc.is_empty());
                        this.known_columns_map
                            .retain(|(sc, _), _| sc != &norm && !sc.is_empty());
                        let matches_current = this
                            .metadata_schema
                            .as_deref()
                            .is_none_or(|cur| normalize_schema_key(Some(cur)) == norm);
                        if matches_current {
                            this.invalidate_metadata();
                        } else {
                            // P1-3: Always bump metadata_generation for non-current schema invalidations
                            // so in-flight cross-schema catalog/table requests cannot write back stale data.
                            this.metadata_generation = this.metadata_generation.wrapping_add(1);
                            this.pending_cross_schemas.clear();
                            this.pending_column_tables.clear();
                            this.tab_schema_catalog_loading = false;
                        }
                        this.recompute_intelligence(false, cx);
                        cx.notify();
                    }
                }
                WorkbenchEvent::LanguageChanged(_) => {
                    this.sync_editor_diagnostics(cx);
                    this.recompute_intelligence(false, cx);
                    cx.notify();
                }
                _ => {}
            },
        );
        let mut view = Self {
            tab_id: None,
            connection_id,
            execution_schema,
            engine,
            app_state,
            editor_state,
            highlight_handle,
            soft_wrap: false,
            delimiter: None,
            on_save_snippet: None,
            show_completions: false,
            selected_completion_idx: 0,
            completion_prefix: String::new(),
            completion_scroll_handle: ScrollHandle::new(),
            completion_anchor: None,
            accepting_completion: false,
            running_started_at: None,
            tx_locked: false,
            deferred_diagnostic: None,
            diagnostics: Vec::new(),
            first_diagnostic_line: None,
            diagnostic_cycle_idx: 0,
            completions: Vec::new(),
            known_columns: Vec::new(),
            known_columns_map: HashMap::new(),
            known_primary_keys: HashMap::new(),
            known_fk_pairs: Vec::new(),
            relation_knowledge: RelationKnowledge::default(),
            loaded_column_tables: HashSet::new(),
            pending_column_tables: HashSet::new(),
            tab_schema_catalog: None,
            cross_schema_catalogs: HashMap::new(),
            pending_cross_schemas: HashSet::new(),
            cross_schema_failed_at: HashMap::new(),
            metadata_schema: None,
            metadata_generation: 0,
            pending_force_invalidate: false,
            last_analysis_inputs: None,
            catalog_fetch_failed_at: None,
            tab_schema_catalog_loading: false,
            buffer_revision: 1,
            cached_sql: None,
            cached_known_objects: None,
            last_cursor_sync_key: None,
            large_script_debounce_seq: 0,
            def_link_decorations,
            hovered_def_ref: None,
            _subscriptions: vec![input_sub, caret_obs, app_obs, app_ev_sub],
        };
        view.recompute_intelligence(false, cx);
        view
    }

    /// Bind this editor to its owning [`DocumentTabId`] so connection/schema breadcrumb dropdowns
    /// target this tab directly instead of relying on `AppState::active_tab_id`.
    pub fn set_tab_id(&mut self, tab_id: DocumentTabId) {
        self.tab_id = Some(tab_id);
    }

    /// Builder companion to [`Self::set_tab_id`] keeping [`Self::new`] backwards-compatible.
    pub fn with_tab_id(mut self, tab_id: DocumentTabId) -> Self {
        self.tab_id = Some(tab_id);
        self
    }

    pub fn soft_wrap(&self) -> bool {
        self.soft_wrap
    }

    pub fn set_soft_wrap(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.soft_wrap != enabled {
            self.soft_wrap = enabled;
            self.editor_state.update(cx, |st, cx| {
                st.set_soft_wrap(enabled, window, cx);
            });
            cx.notify();
        }
    }

    pub fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_soft_wrap(!self.soft_wrap, window, cx);
    }

    /// Called when the owning SQL tab becomes active again: clears retry cooldowns so transient
    /// metadata failures recover immediately on tab switch, then refreshes intelligence.
    pub fn on_tab_activated(&mut self, cx: &mut Context<Self>) {
        self.catalog_fetch_failed_at = None;
        self.cross_schema_failed_at.clear();
        self.recompute_intelligence(false, cx);
    }

    fn db_type(&self, cx: &gpui_kit::App) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::PostgreSql)
    }

    /// Resolve this tab's target schema strictly from the tab's own `execution_schema` (or, when
    /// unset, the connection's own default schema — never drifting with the sidebar's
    /// `explorer_schema`).
    fn resolve_target_schema(&self, state: &AppState) -> Option<String> {
        if let Some(sc) = self
            .execution_schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(sc.to_string());
        }
        if let Some(conn) = state.connection_by_id(self.connection_id) {
            let schemas = state.connection_schema_names(self.connection_id);
            return resolve_effective_default_schema(conn, schemas);
        }
        if self.metadata_schema.is_some() {
            return self.metadata_schema.clone();
        }
        // Fallback only for minimal test harnesses without a ConnectionProfile:
        // lock onto the connection's loaded catalog active_schema once.
        state
            .schema_catalog_ref(self.connection_id, None)
            .and_then(|c| c.active_schema.clone())
    }

    fn resolve_effective_catalog<'a>(
        &'a self,
        target_schema: Option<&str>,
        state: &'a AppState,
    ) -> Option<&'a SchemaCatalog> {
        let shared = lookup_tab_shared_catalog_ref(state, self.connection_id, target_schema);
        resolve_editor_catalog(target_schema, shared, self.tab_schema_catalog.as_deref())
    }

    fn analysis_inputs(&self, cx: &gpui_kit::App) -> AnalysisInputs {
        let state = self.app_state.read(cx);
        let dialect = state
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::PostgreSql);
        let target_schema = self.resolve_target_schema(state);
        let catalog =
            lookup_tab_shared_catalog_ref(state, self.connection_id, target_schema.as_deref())
                .map(|cat| (cat.revision, complete_catalog(cat)));
        AnalysisInputs {
            dialect,
            connection_namespaces_hash: hash_connection_namespaces(state, self.connection_id),
            catalog,
        }
    }

    pub fn set_delimiter(&mut self, delimiter: Option<String>, cx: &mut Context<Self>) {
        if self.delimiter != delimiter {
            self.delimiter = delimiter;
            self.recompute_intelligence(false, cx);
            self.sync_cursor_to_status_bar(cx);
            cx.notify();
        }
    }

    pub fn set_runtime_state(
        &mut self,
        running_started_at: Option<Instant>,
        tx_locked: bool,
        cx: &mut Context<Self>,
    ) {
        self.running_started_at = running_started_at;
        self.tx_locked = tx_locked;
        cx.notify();
    }

    pub fn set_execution_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        if self.execution_schema != schema {
            self.execution_schema = schema;
            self.catalog_fetch_failed_at = None;
            self.dismiss_completions(cx);
        }
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    pub fn set_connection(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.connection_id != connection_id || self.execution_schema != schema;
        self.connection_id = connection_id;
        self.execution_schema = schema;
        if changed {
            self.dismiss_completions(cx);
            self.metadata_schema = None;
            self.invalidate_metadata();
            self.recompute_intelligence(false, cx);
            self.sync_cursor_to_status_bar(cx);
        }
        cx.notify();
    }

    fn bump_buffer_revision(&mut self) {
        self.buffer_revision = self.buffer_revision.wrapping_add(1);
        self.cached_sql = None;
        self.last_cursor_sync_key = None;
    }

    pub fn buffer_revision(&self) -> u64 {
        self.buffer_revision
    }

    pub fn sql_arc(&mut self, cx: &gpui_kit::App) -> Arc<String> {
        let current_len = self.editor_state.read(cx).text().len();
        if let Some(ref cached) = self.cached_sql
            && cached.len() == current_len
        {
            return Arc::clone(cached);
        }
        let fresh = Arc::new(self.editor_state.read(cx).value().to_string());
        self.cached_sql = Some(Arc::clone(&fresh));
        fresh
    }

    fn invalidate_metadata(&mut self) {
        self.metadata_generation += 1;
        self.known_columns.clear();
        self.known_columns_map.clear();
        self.known_primary_keys.clear();
        self.known_fk_pairs.clear();
        self.loaded_column_tables.clear();
        self.pending_column_tables.clear();
        self.tab_schema_catalog = None;
        self.cross_schema_catalogs.clear();
        self.pending_cross_schemas.clear();
        self.cross_schema_failed_at.clear();
        self.cached_known_objects = None;
        self.catalog_fetch_failed_at = None;
        self.tab_schema_catalog_loading = false;
        self.relation_knowledge = build_relation_knowledge(&[]);
    }

    pub fn sql_text(&self, cx: &gpui_kit::App) -> String {
        let current_len = self.editor_state.read(cx).value().len();
        if let Some(ref cached) = self.cached_sql
            && cached.len() == current_len
        {
            return (**cached).clone();
        }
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
        statement_at_cursor(&full, cursor, db_type, self.delimiter.as_deref()).unwrap_or(full)
    }

    pub fn set_sql(&mut self, sql: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        let s = sql.into();
        self.dismiss_completions(cx);
        self.editor_state
            .update(cx, |st, cx| st.set_value(s, window, cx));
        self.bump_buffer_revision();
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
        self.bump_buffer_revision();
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    /// Manually trigger autocomplete popup (`Ctrl+Space` or toolbar button).
    pub fn trigger_completion_popup(&mut self, cx: &mut Context<Self>) {
        self.catalog_fetch_failed_at = None;
        self.cross_schema_failed_at.clear();
        self.completion_anchor = Some(self.editor_state.read(cx).cursor());
        self.selected_completion_idx = 0;
        self.recompute_intelligence(false, cx);
        cx.notify();
    }

    pub fn dismiss_completions(&mut self, cx: &mut Context<Self>) {
        if self.completion_anchor.take().is_some() || self.show_completions {
            self.show_completions = false;
            self.completions.clear();
            self.completion_prefix.clear();
            self.selected_completion_idx = 0;
            if let Some(mark) = self.deferred_diagnostic.take() {
                self.diagnostics.push(mark);
                self.diagnostics.sort_by_key(|m| m.start);
                self.sync_editor_diagnostics(cx);
            }
            cx.notify();
        }
    }

    fn accept_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion_keyboard_active(window, cx)
            && let Some(item) = self.completions.get(self.selected_completion_idx).cloned()
        {
            cx.stop_propagation();
            self.accept_completion(&item, window, cx);
        }
    }

    pub fn accept_completion(
        &mut self,
        item: &CompletionItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.deferred_diagnostic = None;
        self.dismiss_completions(cx);
        self.accepting_completion = true;
        let current_sql = self.sql_arc(cx);
        self.editor_state.update(cx, |st, cx| {
            let (range, insert, caret) = completion_edit(&current_sql, st.cursor(), item);
            st.set_selected_range(range, cx);
            st.replace(insert.to_owned(), window, cx);
            st.set_selected_range(caret..caret, cx);
            st.focus(window, cx);
        });
        self.bump_buffer_revision();
        cx.notify();
    }

    pub fn format_sql(&mut self, db_type: DbType, window: &mut Window, cx: &mut Context<Self>) {
        self.format_sql_with_options(
            db_type,
            zql_core::SqlFormatOptions::default(),
            window,
            cx,
        );
    }

    pub fn format_sql_with_options(
        &mut self,
        db_type: DbType,
        options: zql_core::SqlFormatOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self.sql_arc(cx);
        let (sel_range, cursor) = {
            let st = self.editor_state.read(cx);
            (st.selected_range(), st.cursor())
        };
        if full.trim().is_empty() {
            return;
        }
        let had_non_empty_selection = sel_range.start != sel_range.end
            && full
                .get(
                    full.floor_char_boundary(sel_range.start.min(sel_range.end).min(full.len()))
                        ..full.floor_char_boundary(
                            sel_range.start.max(sel_range.end).min(full.len()),
                        ),
                )
                .is_some_and(|s| !s.trim().is_empty());
        match format_sql_for_selection_or_cursor_with_options(
            &full,
            sel_range.start,
            sel_range.end,
            cursor,
            db_type,
            self.delimiter.as_deref(),
            &options,
        ) {
            FormatSqlTarget::Selection {
                start,
                end,
                replacement,
            } => {
                self.dismiss_completions(cx);
                if full.get(start..end) == Some(replacement.as_str()) {
                    self.editor_state.update(cx, |st, cx| st.focus(window, cx));
                    return;
                }
                let next_end = start + replacement.len();
                self.accepting_completion = true;
                self.editor_state.update(cx, |st, cx| {
                    st.set_selected_range(start..end, cx);
                    st.replace(replacement, window, cx);
                    if had_non_empty_selection {
                        st.set_selected_range(start..next_end, cx);
                    } else {
                        st.set_selected_range(next_end..next_end, cx);
                    }
                    st.focus(window, cx);
                });
                self.bump_buffer_revision();
                self.recompute_intelligence(false, cx);
                self.sync_cursor_to_status_bar(cx);
                cx.notify();
            }
            FormatSqlTarget::Whole(formatted) => {
                self.dismiss_completions(cx);
                if formatted == *full {
                    self.editor_state.update(cx, |st, cx| st.focus(window, cx));
                    return;
                }
                // Use `replace_all` instead of `set_value` so formatting is recorded as a single
                // atomic undo step and users can immediately `Cmd+Z` / `Ctrl+Z` after clicking Format.
                self.accepting_completion = true;
                self.editor_state.update(cx, |st, cx| {
                    st.replace_all(formatted, window, cx);
                    st.focus(window, cx);
                });
                self.bump_buffer_revision();
                self.recompute_intelligence(false, cx);
                self.sync_cursor_to_status_bar(cx);
                cx.notify();
            }
        }
    }

    /// Apply a pure SQL editor text transformation as a single atomic undo step while
    /// keeping completion popup, intelligence cache, and status bar cursor synchronized.
    fn apply_text_edit(
        &mut self,
        compute: impl FnOnce(&str, usize, usize) -> Option<EditorTextEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.app_state.read(cx).has_blocking_overlay() {
            return false;
        }
        self.dismiss_completions(cx);
        self.accepting_completion = true;
        let changed = apply_editor_text_edit(&self.editor_state, compute, window, cx);
        if changed {
            self.bump_buffer_revision();
            self.recompute_intelligence(false, cx);
            self.sync_cursor_to_status_bar(cx);
            cx.notify();
        } else {
            self.accepting_completion = false;
        }
        changed
    }

    pub fn toggle_line_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.apply_text_edit(compute_toggle_line_comment, window, cx)
    }

    pub fn toggle_block_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.apply_text_edit(compute_toggle_block_comment, window, cx)
    }

    pub fn open_find(&mut self, replace_mode: bool, cx: &mut Context<Self>) {
        if self.app_state.read(cx).has_blocking_overlay() {
            return;
        }
        self.dismiss_completions(cx);
        open_editor_search(&self.editor_state, replace_mode, cx);
        cx.notify();
    }

    pub fn duplicate_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.apply_text_edit(compute_duplicate_line_or_selection, window, cx)
    }

    pub fn delete_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.apply_text_edit(compute_delete_line, window, cx)
    }

    pub fn move_line(
        &mut self,
        direction: MoveLineDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_text_edit(
            |text, start, end| compute_move_lines(text, start, end, direction),
            window,
            cx,
        )
    }

    pub fn join_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.apply_text_edit(compute_join_lines, window, cx)
    }

    pub fn transform_case(
        &mut self,
        mode: CaseTransform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_text_edit(
            |text, start, end| compute_transform_case(text, start, end, mode),
            window,
            cx,
        )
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

    fn sync_editor_diagnostics(&mut self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let marks = &self.diagnostics;
        let mut first_line = None;
        self.editor_state.update(cx, |st, cx| {
            let rope = st.text().clone();
            first_line = marks
                .first()
                .map(|first| rope.offset_to_point(first.start.min(rope.len())).row as u32 + 1);
            if let Some(diag_set) = st.diagnostics_mut() {
                diag_set.clear();
                for mark in marks {
                    let start_pos = rope_offset_to_lsp_position(&rope, mark.start);
                    let end_pos = rope_offset_to_lsp_position(&rope, mark.end);
                    let diag = Diagnostic::new(
                        start_pos..end_pos,
                        i18n_editor::format_unknown_object_diagnostic(&mark.name, locale),
                    )
                    .with_severity(DiagnosticSeverity::Warning)
                    .with_source(EditorMsg::DiagnosticSource.get(locale));
                    diag_set.push(diag);
                }
            }
            cx.notify();
        });
        self.first_diagnostic_line = first_line;
    }

    fn rebuild_known_columns_order(&mut self, referenced_tables: &[ReferencedTable]) {
        let mut ordered = Vec::new();
        let mut seen = HashSet::new();
        for ref_tbl in referenced_tables {
            let target_sc = ref_tbl
                .schema
                .as_deref()
                .or(self.metadata_schema.as_deref());
            let key = (
                normalize_schema_key(target_sc),
                ref_tbl.table.to_ascii_lowercase(),
            );
            if let Some((orig, cols)) = self.known_columns_map.get(&key)
                && seen.insert(key)
            {
                ordered.push((orig.clone(), cols.clone()));
            }
        }
        self.known_columns = ordered;
    }

    fn apply_shared_table_columns(&mut self, key: (String, String), shared: &SharedTableColumns) {
        let tbl_low = key.1.clone();
        self.loaded_column_tables.insert(key.clone());
        self.known_primary_keys
            .insert(tbl_low, shared.primary_keys.clone());
        self.known_fk_pairs.extend(shared.fk_pairs.iter().cloned());
        self.relation_knowledge = build_relation_knowledge(&self.known_fk_pairs);
        self.known_columns_map
            .insert(key, (shared.table_name.clone(), shared.columns.clone()));
    }

    pub fn recompute_intelligence(&mut self, from_user_edit: bool, cx: &mut Context<Self>) {
        self.recompute_intelligence_inner(from_user_edit, false, cx);
    }

    fn recompute_intelligence_inner(
        &mut self,
        from_user_edit: bool,
        force_full_scan: bool,
        cx: &mut Context<Self>,
    ) {
        let sql = self.sql_arc(cx);
        let cursor = self.editor_state.read(cx).cursor();
        let inputs = self.analysis_inputs(cx);
        let db_type = inputs.dialect;
        self.highlight_handle
            .set_db_type(Some(db_type), &self.editor_state, cx);
        self.last_analysis_inputs = Some(inputs);
        let schema = self.resolve_target_schema(self.app_state.read(cx));
        if schema != self.metadata_schema {
            self.invalidate_metadata();
            self.metadata_schema = schema;
        }
        if self.tab_schema_catalog.is_none() {
            let from_app = lookup_tab_shared_catalog_arc(
                self.app_state.read(cx),
                self.connection_id,
                self.metadata_schema.as_deref(),
            )
            .filter(|c| complete_catalog(c));
            if let Some(cached) = from_app {
                self.tab_schema_catalog = Some(cached);
            } else if let Ok(shared) = SHARED_EDITOR_METADATA.lock()
                && let Some(cached_cat) =
                    shared.get_catalog(self.connection_id, self.metadata_schema.as_deref())
                && complete_catalog(&cached_cat)
            {
                self.tab_schema_catalog = Some(cached_cat);
            }
        }
        let generation = self.metadata_generation;
        let now = Instant::now();
        let is_large_script = sql.len() > LARGE_SQL_DEBOUNCE_BYTES;
        let context = if is_large_script {
            let safe_cursor = sql.floor_char_boundary(cursor.min(sql.len()));
            let window_start = sql.floor_char_boundary(safe_cursor.saturating_sub(16 * 1024));
            let window_end = sql.ceil_char_boundary((safe_cursor + 16 * 1024).min(sql.len()));
            SqlSplitter::completion_context(
                &sql[window_start..window_end],
                safe_cursor - window_start,
                db_type,
                self.delimiter.as_deref(),
            )
        } else {
            SqlSplitter::completion_context(&sql, cursor, db_type, self.delimiter.as_deref())
        };
        let in_code = context.is_some();
        let (statement, offset) = context.unwrap_or_default();
        let prefix_src = &statement[..offset];
        let prefix = trailing_identifier(prefix_src);
        self.completion_prefix = prefix.clone();
        let mut referenced = extract_referenced_table_refs(&statement);
        let aliases = extract_table_aliases(&statement);
        let qualifier = qualifier_before_cursor_dot(prefix_src, &prefix);
        let mut cross_schema_to_fetch: Option<String> = None;
        let mut dot_schema_key: Option<String> = None;

        if let Some(qual) = &qualifier
            && !aliases.contains_key(&qual.to_ascii_lowercase())
        {
            let state = self.app_state.read(cx);
            if let Some(cat) =
                self.resolve_effective_catalog(self.metadata_schema.as_deref(), state)
                && cat
                    .tables
                    .iter()
                    .chain(&cat.views)
                    .chain(&cat.materialized_views)
                    .any(|t| t.name.eq_ignore_ascii_case(qual))
            {
                referenced.push(ReferencedTable {
                    schema: None,
                    table: qual.clone(),
                });
            }

            // Detect cross-schema dot completion (`other_schema.<prefix>`)
            let matched_other_schema = state
                .connection_schema_names(self.connection_id)
                .iter()
                .find(|s| s.eq_ignore_ascii_case(qual))
                .cloned()
                .or_else(|| {
                    state
                        .schema_catalog_ref(self.connection_id, Some(qual))
                        .filter(|c| c.objects_loaded && c.matches_schema(Some(qual)))
                        .and_then(|c| c.active_schema.clone())
                });
            if let Some(matched_sc) = matched_other_schema
                && self
                    .metadata_schema
                    .as_deref()
                    .is_none_or(|cur| !cur.eq_ignore_ascii_case(&matched_sc))
            {
                let norm_other = normalize_schema_key(Some(&matched_sc));
                dot_schema_key = Some(norm_other.clone());
                let app_has = state
                    .schema_catalog_ref(self.connection_id, Some(&matched_sc))
                    .is_some_and(complete_catalog);
                if !app_has && !self.cross_schema_catalogs.contains_key(&norm_other) {
                    if let Ok(shared) = SHARED_EDITOR_METADATA.lock()
                        && let Some(cached) =
                            shared.get_catalog(self.connection_id, Some(&matched_sc))
                        && complete_catalog(&cached)
                    {
                        drop(shared);
                        self.cross_schema_catalogs
                            .insert(norm_other.clone(), cached);
                    } else if !self.pending_cross_schemas.contains(&norm_other)
                        && can_retry_after(
                            self.cross_schema_failed_at.get(&norm_other).copied(),
                            now,
                        )
                    {
                        cross_schema_to_fetch = Some(matched_sc);
                    }
                }
            }
        }

        // Hydrate any already-cached table column metadata across tabs synchronously before completion
        for ref_tbl in &referenced {
            let target_sc = ref_tbl
                .schema
                .as_deref()
                .or(self.metadata_schema.as_deref());
            let tbl_low = ref_tbl.table.to_ascii_lowercase();
            let col_key = (normalize_schema_key(target_sc), tbl_low.clone());
            if !self.loaded_column_tables.contains(&col_key)
                && !self.known_columns_map.contains_key(&col_key)
                && let Ok(shared) = SHARED_EDITOR_METADATA.lock()
                && let Some(entry) = shared.get_table(self.connection_id, target_sc, &tbl_low)
            {
                drop(shared);
                self.apply_shared_table_columns(col_key, &entry);
            }
        }
        self.rebuild_known_columns_order(&referenced);

        let mut tables_to_fetch: Vec<ReferencedTable> = Vec::new();
        let mut schema_to_fetch: Option<Option<String>> = None;
        let defer_large_diagnostics = is_large_script && from_user_edit && !force_full_scan;
        let old_marks = if defer_large_diagnostics {
            self.diagnostics.clone()
        } else {
            std::mem::take(&mut self.diagnostics)
        };

        let complete_known = {
            let state = self.app_state.read(cx);
            let effective_cat =
                self.resolve_effective_catalog(self.metadata_schema.as_deref(), state);
            if let Some(cat) = effective_cat.filter(|c| complete_catalog(c)) {
                (!cat.truncated && !sql.trim().is_empty() && cat.loaded_count() > 0).then(|| {
                    (
                        cat.revision,
                        self.metadata_schema.clone().unwrap_or_default(),
                        cat.loaded_count(),
                    )
                })
            } else {
                let has_target_or_conn = self
                    .metadata_schema
                    .as_deref()
                    .is_some_and(|sc| !sc.trim().is_empty())
                    || state.connection_by_id(self.connection_id).is_some();
                if has_target_or_conn
                    && !self.tab_schema_catalog_loading
                    && can_retry_after(self.catalog_fetch_failed_at, now)
                {
                    schema_to_fetch = Some(self.metadata_schema.clone());
                }
                None
            }
        };

        if !defer_large_diagnostics && let Some(key) = complete_known {
            // 零拷贝缓存键命中路径：按 `(revision, schema_name, loaded_count)` 复用 `Arc<KnownSchemaObjects>`，
            // 未命中时直接在 `app_state.read(cx)` 借用内构建，彻底消除逐键整份 `SchemaCatalog::clone()`。
            let known_opt = if let Some((ref cached_key, ref arc_known)) = self.cached_known_objects
                && cached_key == &key
            {
                Some(Arc::clone(arc_known))
            } else {
                let built = {
                    let state = self.app_state.read(cx);
                    self.resolve_effective_catalog(self.metadata_schema.as_deref(), state)
                        .filter(|c| complete_catalog(c) && !c.truncated)
                        .map(|cat| {
                            Arc::new(KnownSchemaObjects {
                                has_more: false,
                                loaded_keyword: String::new(),
                                schema_name: key.1.clone(),
                                names: cat
                                    .all_items()
                                    .into_iter()
                                    .map(|i| i.name.clone())
                                    .collect(),
                            })
                        })
                };
                if let Some(ref arc_built) = built {
                    self.cached_known_objects = Some((key, Arc::clone(arc_built)));
                }
                built
            };
            if let Some(known) = known_opt {
                self.diagnostics = find_unknown_objects(&sql, &known);
            }
        } else if defer_large_diagnostics {
            self.large_script_debounce_seq = self.large_script_debounce_seq.wrapping_add(1);
            let seq = self.large_script_debounce_seq;
            let rev = self.buffer_revision;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(LARGE_SQL_DEBOUNCE_MS))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.large_script_debounce_seq == seq && this.buffer_revision == rev {
                        this.recompute_intelligence_inner(false, true, cx);
                        this.sync_cursor_to_status_bar(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }

        {
            let state = self.app_state.read(cx);
            let shared_cat = lookup_tab_shared_catalog_ref(
                state,
                self.connection_id,
                self.metadata_schema.as_deref(),
            );
            let effective_cat = resolve_editor_catalog(
                self.metadata_schema.as_deref(),
                shared_cat,
                self.tab_schema_catalog.as_deref(),
            );
            let live_schemas = state.connection_schema_names(self.connection_id);
            let dot_schema_cat = dot_schema_key.as_deref().and_then(|norm_key| {
                state
                    .schema_catalog_ref(self.connection_id, Some(norm_key))
                    .filter(|c| c.objects_loaded)
                    .or_else(|| self.cross_schema_catalogs.get(norm_key).map(Arc::as_ref))
            });

            if !in_code {
                self.completion_anchor = None;
            } else if from_user_edit {
                let safe_cursor = sql.floor_char_boundary(cursor.min(sql.len()));
                let trigger = (!prefix.is_empty() && !prefix.starts_with(char::is_numeric))
                    || qualifier.is_some()
                    || (sql[..safe_cursor].ends_with(' ')
                        && completion_context_trigger(prefix_src));
                self.completion_anchor = trigger.then_some(cursor);
            }
            let locale = state.locale();
            let mut candidates = if self.completion_anchor_valid(cx) {
                statement_completions(
                    &statement,
                    prefix_src,
                    effective_cat,
                    live_schemas,
                    dot_schema_cat,
                    &self.known_columns,
                    Some(&self.known_columns_map),
                    self.metadata_schema.as_deref(),
                    &self.known_primary_keys,
                    Some(&self.relation_knowledge),
                    db_type,
                    &prefix,
                    locale,
                )
            } else {
                self.completion_anchor = None;
                Vec::new()
            };
            if from_user_edit
                && candidates
                    .first()
                    .is_some_and(|item| item.label.eq_ignore_ascii_case(&prefix))
            {
                candidates.clear();
                self.completion_anchor = None;
            }
            if from_user_edit || candidates != self.completions {
                self.selected_completion_idx = if from_user_edit {
                    0
                } else {
                    self.completions
                        .get(self.selected_completion_idx)
                        .and_then(|selected| {
                            candidates
                                .iter()
                                .position(|c| c.kind == selected.kind && c.label == selected.label)
                        })
                        .unwrap_or(0)
                };
                self.completions = candidates;
                self.show_completions = !self.completions.is_empty();
                if self.show_completions {
                    self.completion_scroll_handle
                        .scroll_to_item(self.selected_completion_idx);
                }
            }

            // Queue metadata column/PK/FK fetch for referenced tables (honoring explicit `schema.table`)
            for ref_tbl in &referenced {
                let target_sc = ref_tbl
                    .schema
                    .as_deref()
                    .or(self.metadata_schema.as_deref());
                let tbl_low = ref_tbl.table.to_ascii_lowercase();
                let col_key = (normalize_schema_key(target_sc), tbl_low);
                if self.loaded_column_tables.contains(&col_key)
                    || self.pending_column_tables.contains(&col_key)
                {
                    continue;
                }
                // 避免把用户尚未输入完的表名前缀当作真实表逐字查询。
                let typing_table = !prefix.is_empty()
                    && ref_tbl.table.eq_ignore_ascii_case(&prefix)
                    && object_position(&prefix_src[..prefix_src.len() - prefix.len()]);
                let target_cat = if let Some(explicit_sc) = ref_tbl.schema.as_deref() {
                    let norm_sc = normalize_schema_key(Some(explicit_sc));
                    state
                        .schema_catalog_ref(self.connection_id, Some(explicit_sc))
                        .filter(|c| c.objects_loaded)
                        .or_else(|| self.cross_schema_catalogs.get(&norm_sc).map(Arc::as_ref))
                } else {
                    effective_cat
                };
                let known_in_cat = target_cat.is_some_and(|cat| {
                    cat.tables
                        .iter()
                        .chain(&cat.views)
                        .chain(&cat.materialized_views)
                        .any(|item| item.name.eq_ignore_ascii_case(&ref_tbl.table))
                }) || (!typing_table
                    && target_cat.is_none_or(|cat| !complete_catalog(cat)));
                if known_in_cat {
                    tables_to_fetch.push(ref_tbl.clone());
                    if tables_to_fetch.len() >= 6 {
                        break;
                    }
                }
            }
        }

        // 光标下的表名尚在补全时暂缓告警，其他错误仍然可见。
        self.deferred_diagnostic = if !defer_large_diagnostics
            && self.show_completions
            && self.completions.iter().any(|item| {
                matches!(
                    item.kind,
                    "TABLE" | "OBJ" | "VIEW" | "MATVIEW" | "FUNC" | "PROC" | "TRIG" | "SEQ"
                )
            }) {
            self.diagnostics
                .iter()
                .position(|m| m.start < cursor && cursor <= m.end)
                .map(|i| self.diagnostics.remove(i))
        } else if defer_large_diagnostics {
            self.deferred_diagnostic.take()
        } else {
            None
        };
        if !defer_large_diagnostics
            && (old_marks != self.diagnostics || (from_user_edit && !old_marks.is_empty()))
        {
            self.sync_editor_diagnostics(cx);
        }

        if let Some(exec_sc) = schema_to_fetch
            && let Ok(rt_handle) = tokio::runtime::Handle::try_current()
        {
            self.tab_schema_catalog_loading = true;
            let force_inv = std::mem::take(&mut self.pending_force_invalidate);
            let conn_id = self.connection_id;
            let eng = self.engine.clone();
            cx.spawn(async move |this, cx| {
                let req_sc = exec_sc.clone();
                let outcome = rt_handle
                    .spawn(async move {
                        if force_inv {
                            eng.metadata
                                .invalidate_schema(conn_id, req_sc.as_deref())
                                .await;
                        }
                        eng.metadata
                            .list_complete_schema_catalog(conn_id, req_sc.as_deref())
                            .await
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.metadata_generation != generation {
                        return;
                    }
                    this.tab_schema_catalog_loading = false;
                    match outcome {
                        Ok(Ok(complete)) => {
                            this.catalog_fetch_failed_at = None;
                            let live_schemas = this
                                .app_state
                                .read(cx)
                                .connection_schema_names(conn_id)
                                .to_vec();
                            let built = build_schema_catalog_from_complete(
                                conn_id,
                                exec_sc.clone(),
                                live_schemas,
                                &complete,
                            );
                            let resolved_sc = built.active_schema.clone().or(exec_sc);
                            let cat_arc = Arc::new(built);
                            let published = this.app_state.update(cx, |s, cx| {
                                s.set_schema_catalog(
                                    conn_id,
                                    resolved_sc.clone(),
                                    Arc::clone(&cat_arc),
                                    cx,
                                );
                                s.schema_catalog(conn_id, resolved_sc.as_deref())
                                    .unwrap_or(cat_arc)
                            });
                            if let Ok(mut shared) = SHARED_EDITOR_METADATA.lock() {
                                shared.put_catalog(
                                    conn_id,
                                    resolved_sc.as_deref(),
                                    Arc::clone(&published),
                                );
                            }
                            this.tab_schema_catalog = Some(published);
                            this.recompute_intelligence(false, cx);
                            cx.notify();
                        }
                        _ => {
                            this.catalog_fetch_failed_at = Some(Instant::now());
                        }
                    }
                });
            })
            .detach();
        }

        if let Some(other_sc) = cross_schema_to_fetch
            && let Ok(rt_handle) = tokio::runtime::Handle::try_current()
        {
            let norm_other = normalize_schema_key(Some(&other_sc));
            self.pending_cross_schemas.insert(norm_other.clone());
            let force_inv = std::mem::take(&mut self.pending_force_invalidate);
            let conn_id = self.connection_id;
            let eng = self.engine.clone();
            cx.spawn(async move |this, cx| {
                let sc_req = other_sc.clone();
                let outcome = rt_handle
                    .spawn(async move {
                        if force_inv {
                            eng.metadata
                                .invalidate_schema(conn_id, Some(sc_req.as_str()))
                                .await;
                        }
                        eng.metadata
                            .list_complete_schema_catalog(conn_id, Some(sc_req.as_str()))
                            .await
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.metadata_generation != generation {
                        return;
                    }
                    this.pending_cross_schemas.remove(&norm_other);
                    match outcome {
                        Ok(Ok(complete)) => {
                            this.cross_schema_failed_at.remove(&norm_other);
                            let live_schemas = this
                                .app_state
                                .read(cx)
                                .connection_schema_names(conn_id)
                                .to_vec();
                            let built = build_schema_catalog_from_complete(
                                conn_id,
                                Some(other_sc.clone()),
                                live_schemas,
                                &complete,
                            );
                            let cat_arc = Arc::new(built);
                            let published = this.app_state.update(cx, |s, cx| {
                                s.set_schema_catalog(
                                    conn_id,
                                    Some(other_sc.clone()),
                                    Arc::clone(&cat_arc),
                                    cx,
                                );
                                s.schema_catalog(conn_id, Some(&other_sc))
                                    .unwrap_or(cat_arc)
                            });
                            if let Ok(mut shared) = SHARED_EDITOR_METADATA.lock() {
                                shared.put_catalog(
                                    conn_id,
                                    Some(&other_sc),
                                    Arc::clone(&published),
                                );
                            }
                            this.cross_schema_catalogs.insert(norm_other, published);
                            this.recompute_intelligence(false, cx);
                            cx.notify();
                        }
                        _ => {
                            this.cross_schema_failed_at
                                .insert(norm_other, Instant::now());
                        }
                    }
                });
            })
            .detach();
        }

        if !tables_to_fetch.is_empty()
            && let Ok(rt_handle) = tokio::runtime::Handle::try_current()
        {
            let conn_id = self.connection_id;
            let default_schema = self.metadata_schema.clone();
            let engine = self.engine.clone();
            for ref_tbl in tables_to_fetch {
                let target_sc = ref_tbl.schema.clone().or_else(|| default_schema.clone());
                let tbl_low = ref_tbl.table.to_ascii_lowercase();
                let col_key = (normalize_schema_key(target_sc.as_deref()), tbl_low.clone());
                self.pending_column_tables.insert(col_key.clone());
                let eng = engine.clone();
                let sc = target_sc.clone();
                let sc_cache = target_sc;
                let handle = rt_handle.clone();
                cx.spawn(async move |this, cx| {
                    let tbl_req = ref_tbl.table.clone();
                    let outcome = handle
                        .spawn(async move {
                            eng.metadata
                                .object_detail_shared(conn_id, sc.as_deref(), &tbl_req)
                                .await
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.metadata_generation != generation {
                            return;
                        }
                        this.pending_column_tables.remove(&col_key);
                        if let Ok(Ok(detail)) = outcome {
                            let cols: Vec<JoinColumn> = detail
                                .columns
                                .iter()
                                .map(|c| JoinColumn {
                                    name: c.name.clone(),
                                    col_type: Some(c.type_name.clone()),
                                })
                                .collect();
                            let tbl_name = detail.name.clone();
                            let fk_pairs: Vec<TableRelationPair> = detail
                                .foreign_keys
                                .iter()
                                .map(|fk| TableRelationPair {
                                    left_table: tbl_name.clone(),
                                    left_column: fk.column.clone(),
                                    right_table: fk.referenced_table.clone(),
                                    right_column: fk.referenced_column.clone(),
                                })
                                .collect();
                            let entry = Arc::new(SharedTableColumns {
                                table_name: tbl_name,
                                columns: cols,
                                primary_keys: detail.primary_keys.clone(),
                                fk_pairs,
                            });
                            if let Ok(mut shared) = SHARED_EDITOR_METADATA.lock() {
                                shared.put_table(
                                    conn_id,
                                    sc_cache.as_deref(),
                                    tbl_low,
                                    Arc::clone(&entry),
                                );
                            }
                            this.apply_shared_table_columns(col_key, &entry);
                            this.recompute_intelligence(false, cx);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn is_definition_modifier(modifiers: Modifiers) -> bool {
        let primary_cmd = if cfg!(target_os = "macos") {
            modifiers.platform && !modifiers.control
        } else {
            modifiers.control && !modifiers.platform
        };
        primary_cmd && !modifiers.alt && !modifiers.shift
    }

    fn probe_definition_at_point(
        &self,
        position: Point<Pixels>,
        cx: &gpui_kit::App,
    ) -> Option<SqlObjectRef> {
        let st = self.editor_state.read(cx);
        let hit = st.hit_test(position)?;
        if hit.spacer {
            return None;
        }
        let InputHitArea::Text { offset, .. } = hit.area else {
            return None;
        };
        // 仅提取光标所在单行识别符号，避免 Cmd/Ctrl 悬停逐像素把整篇 Rope 物化为 String。
        let rope = st.text();
        if offset > rope.len() {
            return None;
        }
        let row = rope.offset_to_point(offset).row;
        let line_start = rope.line_start_offset(row);
        let local_offset = offset.saturating_sub(line_start);
        let line_slice = rope.slice_line(row);
        let find_in_line = |line_str: &str| -> Option<SqlObjectRef> {
            let safe_off = line_str.floor_char_boundary(local_offset.min(line_str.len()));
            find_sql_object_ref_at_offset(line_str, safe_off).or_else(|| {
                (safe_off > 0).then(|| {
                    let prev = line_str.floor_char_boundary(safe_off.saturating_sub(1));
                    find_sql_object_ref_at_offset(line_str, prev)
                })?
            })
        };
        let mut candidate = match line_slice.as_str() {
            Some(s) => find_in_line(s),
            None => {
                let owned = line_slice.to_string();
                find_in_line(&owned)
            }
        }?;
        candidate.start += line_start;
        candidate.end += line_start;
        // Verify the pointer physically lies inside the rendered glyph bounds of the identifier
        // so hovering or Cmd-clicking trailing whitespace to the right of a line never triggers.
        let bounds = st.range_to_bounds(&(candidate.start..candidate.end))?;
        bounds.contains(&position).then_some(candidate)
    }

    fn update_hovered_definition(&mut self, next: Option<SqlObjectRef>, cx: &mut Context<Self>) {
        if self.hovered_def_ref == next {
            return;
        }
        self.hovered_def_ref = next.clone();
        if let Some(ref obj_ref) = next {
            let color = ThemeTokens::color(self.app_state.read(cx).tokens().primary);
            let style = HighlightStyle {
                color: Some(color),
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(color),
                    wavy: false,
                }),
                ..Default::default()
            };
            self.def_link_decorations.set(
                vec![TextDecoration::new(obj_ref.start..obj_ref.end, style)],
                cx,
            );
        } else {
            self.def_link_decorations.clear(cx);
        }
        cx.notify();
    }

    fn find_catalog_object(
        &self,
        requested_schema: Option<&str>,
        name: &str,
        cx: &gpui_kit::App,
    ) -> Option<CatalogObjectItem> {
        let state = self.app_state.read(cx);
        let schema_matches =
            |item: &CatalogObjectItem, req: &str, case_insensitive: bool| match item
                .schema
                .as_deref()
            {
                Some(s) if case_insensitive => s.eq_ignore_ascii_case(req),
                Some(s) => s == req,
                None => false,
            };
        if let Some(req_sc) = requested_schema {
            let norm_req = normalize_schema_key(Some(req_sc));
            let mut candidates = Vec::new();
            let mut collect = |cat: &SchemaCatalog| {
                for item in cat.all_items() {
                    if !candidates.iter().any(|c: &CatalogObjectItem| {
                        c.schema == item.schema
                            && c.name == item.name
                            && c.object_type == item.object_type
                    }) {
                        candidates.push(item.clone());
                    }
                }
            };
            if let Some(cat) = state
                .schema_catalog_ref(self.connection_id, Some(req_sc))
                .filter(|c| c.objects_loaded)
            {
                collect(cat);
            }
            if let Some(cat) = self.cross_schema_catalogs.get(&norm_req) {
                collect(cat);
            }
            if let Some(cat) = self
                .tab_schema_catalog
                .as_deref()
                .filter(|c| c.objects_loaded && c.matches_schema(Some(req_sc)))
            {
                collect(cat);
            }
            if let Ok(shared) = SHARED_EDITOR_METADATA.lock()
                && let Some(cat) = shared.get_catalog(self.connection_id, Some(req_sc))
            {
                collect(&cat);
            }
            if let Some(exact) = candidates
                .iter()
                .find(|i| i.name == name && schema_matches(i, req_sc, false))
            {
                return Some(exact.clone());
            }
            return candidates
                .into_iter()
                .find(|i| i.name.eq_ignore_ascii_case(name) && schema_matches(i, req_sc, true));
        }

        let target_schema = self.resolve_target_schema(state);
        let preferred_cat = self.resolve_effective_catalog(target_schema.as_deref(), state)?;
        if let Some(exact) = preferred_cat
            .all_items()
            .into_iter()
            .find(|i| i.name == name)
        {
            return Some(exact.clone());
        }
        preferred_cat
            .all_items()
            .into_iter()
            .find(|i| i.name.eq_ignore_ascii_case(name))
            .cloned()
    }

    fn open_catalog_item_tab(&self, item: CatalogObjectItem, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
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
                title: i18n_editor::format_object_structure_tab_title(&item.name, locale),
                connection_id: item.connection_id,
                execution_schema: item.schema,
                dirty: false,
                initial_sql: None,
            }
        };
        self.app_state
            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    pub fn navigate_to_object_ref(&self, obj_ref: &SqlObjectRef, cx: &mut Context<Self>) -> bool {
        if let Some(item) =
            self.find_catalog_object(obj_ref.schema_name.as_deref(), &obj_ref.name, cx)
        {
            self.open_catalog_item_tab(item, cx);
            return true;
        }
        // Fallback when sidebar catalog is paginated (e.g. 200 / 453 tables), filtered, or
        // references another schema: open ObjectDetail directly so the engine fetches live metadata.
        let locale = self.app_state.read(cx).locale();
        let fallback_schema = obj_ref
            .schema_name
            .clone()
            .or_else(|| self.execution_schema.clone())
            .or_else(|| self.metadata_schema.clone());
        let tab = DocumentTab {
            id: DocumentTabId::ObjectDetail {
                connection_id: self.connection_id,
                schema: fallback_schema.clone(),
                name: obj_ref.name.clone(),
                object_type: "TABLE".to_string(),
            },
            title: i18n_editor::format_object_structure_tab_title(&obj_ref.name, locale),
            connection_id: self.connection_id,
            execution_schema: fallback_schema,
            dirty: false,
            initial_sql: None,
        };
        self.app_state
            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
        true
    }

    pub fn goto_definition_under_cursor(&self, cx: &mut Context<Self>) -> bool {
        let (sql, cursor, sel_ident) = {
            let st = self.editor_state.read(cx);
            let sel = st.selected_text().to_string();
            let sel = sel.trim();
            (
                st.value().to_string(),
                st.cursor(),
                (!sel.is_empty()).then(|| bare_ident(sel).to_string()),
            )
        };
        if sel_ident.is_none() {
            let obj_ref = find_sql_object_ref_at_offset(&sql, cursor).or_else(|| {
                (cursor > 0).then(|| {
                    let prev = sql.floor_char_boundary(cursor.saturating_sub(1));
                    find_sql_object_ref_at_offset(&sql, prev)
                })?
            });
            if let Some(r) = obj_ref {
                return self.navigate_to_object_ref(&r, cx);
            }
        }
        let ident = sel_ident.unwrap_or_else(|| identifier_at_cursor(&sql, cursor));
        if ident.is_empty() {
            return false;
        }
        let Some(item) = self.find_catalog_object(None, &ident, cx) else {
            return false;
        };
        self.open_catalog_item_tab(item, cx);
        true
    }
    pub fn sync_cursor_to_status_bar(&mut self, cx: &mut Context<Self>) {
        let (raw_cursor, sel, pos, sel_chars) = {
            let st = self.editor_state.read(cx);
            let raw_cursor = st.cursor();
            let sel = st.selected_range();
            let sync_key = (self.buffer_revision, raw_cursor, sel.start, sel.end);
            if self.last_cursor_sync_key.as_ref() == Some(&sync_key) {
                return;
            }
            let rope = st.text();
            let rope_len = rope.len();
            let start = sel.start.min(rope_len);
            let end = sel.end.min(rope_len);
            let sel_chars = if end > start {
                rope.slice(start..end).chars().count()
            } else {
                0
            };
            let cursor = raw_cursor.min(end.max(start));
            let pos = rope_offset_to_lsp_position(rope, cursor);
            (raw_cursor, sel, pos, sel_chars)
        };
        self.last_cursor_sync_key = Some((self.buffer_revision, raw_cursor, sel.start, sel.end));

        self.app_state.update(cx, |s, cx| {
            s.set_editor_cursor(
                Some(EditorCursorStatus {
                    line: pos.line as usize + 1,
                    column: pos.character as usize + 1,
                    selected_chars: sel_chars,
                    statement_count: 0,
                }),
                cx,
            );
        });
    }

    /// Insert an identifier/snippet directly at the editor's current cursor offset.
    pub fn append_text_at_cursor(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor_state.update(cx, |st, cx| {
            st.insert(text.to_string(), window, cx);
            st.focus(window, cx);
        });
        self.bump_buffer_revision();
        self.sync_cursor_to_status_bar(cx);
        cx.notify();
    }
}

impl Render for SqlEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, conn_opt, has_conns, has_schemas, ns_has_error, effective_tab_id) = {
            let s = self.app_state.read(cx);
            let conn = s.connection_by_id(self.connection_id).cloned();
            let has_conns = !s.connections.is_empty();
            let has_schemas = !s.connection_schema_names(self.connection_id).is_empty();
            let ns_has_error = s
                .connection_namespaces(self.connection_id)
                .is_some_and(|n| n.error.is_some());
            let tab_id = self.tab_id.clone().or_else(|| s.active_tab_id.clone());
            (
                s.tokens(),
                s.locale(),
                conn,
                has_conns,
                has_schemas,
                ns_has_error,
                tab_id,
            )
        };
        let conn_name = conn_opt
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "SQL".to_string());
        let is_prod_conn = conn_opt
            .as_ref()
            .is_some_and(|c| c.environment == Environment::Prod);
        let schema_crumb = self
            .execution_schema
            .clone()
            .or_else(|| self.metadata_schema.clone())
            .unwrap_or_else(|| "default".to_string());

        // Interactive connection switcher for this SQL tab (independent per tab).
        let conn_crumb_el: gpui_kit::AnyElement =
            if has_conns && let Some(tid_conn) = effective_tab_id.clone() {
                let st_conn = self.app_state.clone();
                let cur_cid = self.connection_id;
                let conn_tip = match conn_opt.as_ref() {
                    Some(c) => {
                        let env_tag = match c.environment {
                            Environment::Prod => " · PROD",
                            Environment::Test => " · TEST",
                            Environment::Dev => "",
                        };
                        i18n_editor::format_tab_conn_tooltip(
                            &c.name,
                            c.db_type.label_for(locale),
                            env_tag,
                            c.readonly,
                            locale,
                        )
                    }
                    None => EditorMsg::SwitchConnTooltipEmpty.get(locale).to_string(),
                };
                let trigger = div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .child(connection_avatar(
                        conn_opt.as_ref().map(|c| c.db_type),
                        conn_opt.as_ref().map(|c| c.environment),
                        18.0,
                        &tokens,
                    ))
                    .child(
                        div()
                            .max_w(px(180.0))
                            .truncate()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(conn_name.clone()),
                    );
                Button::new("sql-ed-crumb-conn")
                    .ghost()
                    .small()
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_SM))
                    .when(is_prod_conn, |b| {
                        b.bg(ThemeTokens::color_alpha(
                            tokens.danger,
                            if tokens.mode.is_dark() { 0.12 } else { 0.06 },
                        ))
                        .border_1()
                        .border_color(ThemeTokens::color_alpha(tokens.danger, 0.38))
                    })
                    .dropdown_caret(true)
                    .tooltip(conn_tip)
                    .child(trigger)
                    .dropdown_menu(move |menu: PopupMenu, _window, cx| {
                        // 仅在点击展开面包屑连接菜单时按需读取，避免每次编辑器渲染全量克隆连接表。
                        let (sorted_conns, fav_conns, menu_locale) = {
                            let s = st_conn.read(cx);
                            (
                                s.sorted_connections()
                                    .into_iter()
                                    .cloned()
                                    .collect::<Vec<_>>(),
                                s.favorite_connection_ids.clone(),
                                s.locale(),
                            )
                        };
                        let st_sel = st_conn.clone();
                        let t_sel = tid_conn.clone();
                        let on_select: ConnectionSelectCallback =
                            std::rc::Rc::new(move |cid, _, cx| {
                                st_sel.update(cx, |s, cx| {
                                    s.set_tab_connection(&t_sel, cid, None, cx);
                                });
                            });
                        populate_connection_menu_for(
                            menu,
                            &sorted_conns,
                            &fav_conns,
                            Some(cur_cid),
                            on_select,
                            None,
                            menu_locale,
                        )
                    })
                    .into_any_element()
            } else {
                div()
                    .truncate()
                    .max_w(px(180.0))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(conn_name)
                    .into_any_element()
            };

        // Crisp interactive breadcrumb & context bar: sole editable Execution Schema entry
        let tx_locked = self.tx_locked;
        let schema_icon = if tx_locked {
            IconName::Lock
        } else {
            IconName::Database
        };
        let schema_icon_color = if tx_locked {
            tokens.warning
        } else {
            tokens.primary
        };
        let schema_tip = if tx_locked {
            EditorMsg::SchemaLockedTooltip.get(locale)
        } else {
            EditorMsg::SwitchSchemaTooltip.get(locale)
        };
        let schema_crumb_el: gpui_kit::AnyElement = if has_schemas
            && let Some(tid) = effective_tab_id
        {
            let st_sc = self.app_state.clone();
            let cur_cid = self.connection_id;
            let cur_sc = schema_crumb.clone();
            Button::new("sql-ed-crumb-schema")
                .ghost()
                .small()
                .h(px(CONTROL_SM))
                .px(px(SPACE_SM))
                .when(tx_locked, |b| {
                    b.bg(ThemeTokens::color_alpha(
                        tokens.warning,
                        if tokens.mode.is_dark() { 0.14 } else { 0.08 },
                    ))
                    .border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.warning, 0.42))
                })
                .dropdown_caret(true)
                .tooltip(schema_tip)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Icon::new(schema_icon)
                                .size(px(ICON_XS))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(schema_icon_color)),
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
                .dropdown_menu(move |mut menu: PopupMenu, _, cx| {
                    let schemas = st_sc.read(cx).connection_schema_names(cur_cid).to_vec();
                    menu = menu.min_w(px(196.0)).max_h(px(280.0)).scrollable(true);
                    for sc in schemas {
                        let sc_val = sc.clone();
                        let st = st_sc.clone();
                        let t = tid.clone();
                        menu = menu.item(
                            PopupMenuItem::new(sc.clone())
                                .checked(sc.eq_ignore_ascii_case(&cur_sc))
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
            let ns_error_color = ns_has_error.then_some(tokens.danger);
            div()
                .h(px(CONTROL_SM))
                .px(px(SPACE_XS))
                .rounded(ThemeTokens::radius_md())
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .child(
                    Icon::new(schema_icon)
                        .size(px(ICON_XS))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(
                            ns_error_color.unwrap_or(schema_icon_color),
                        )),
                )
                .child(
                    div()
                        .truncate()
                        .max_w(px(150.0))
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(
                            ns_error_color.unwrap_or(tokens.text_secondary),
                        ))
                        .child(schema_crumb),
                )
                .into_any_element()
        };

        let mut crumb_left = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .min_w_0()
            .overflow_hidden()
            .text_size(px(FONT_SM))
            .child(conn_crumb_el)
            .child(
                div()
                    .text_color(ThemeTokens::color(tokens.text_disabled))
                    .child("/"),
            )
            .child(schema_crumb_el);
        if let Some(ref conn) = conn_opt {
            if conn.environment != Environment::Dev || is_staging_tags(&conn.tags) {
                crumb_left =
                    crumb_left.child(connection_env_badge(conn.environment, &conn.tags, &tokens));
            }
            if conn.readonly {
                crumb_left = crumb_left.child(readonly_badge_for(locale, &tokens));
            }
        }

        let mut crumb_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .flex_shrink_0();
        if let Some(started) = self.running_started_at {
            let secs = started.elapsed().as_secs_f32();
            let (run_fg, run_bg, run_border) = tokens.badge_tint(tokens.primary);
            crumb_right = crumb_right.child(
                div()
                    .id("sql-ed-running-pulse")
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .bg(run_bg)
                    .border_1()
                    .border_color(run_border)
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_shrink_0()
                    .child(status_beacon(tokens.primary, 12.0, &tokens))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(run_fg)
                            .child(i18n_editor::format_running_elapsed(secs, locale)),
                    ),
            );
        }
        if let Some(first) = self.diagnostics.first() {
            let line_num = self.first_diagnostic_line.unwrap_or_else(|| {
                let rope = self.editor_state.read(cx).text();
                rope.offset_to_point(first.start.min(rope.len())).row as u32 + 1
            });
            let (diag_fg, diag_bg, diag_border) = tokens.badge_tint(tokens.warning);
            let hover_bg = ThemeTokens::color_alpha(tokens.warning, 0.22);
            crumb_right = crumb_right.child(
                div()
                    .id("sql-ed-diag-jump")
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_MD))
                    .rounded(ThemeTokens::radius_md())
                    .bg(diag_bg)
                    .border_1()
                    .border_color(diag_border)
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .text_color(diag_fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.jump_to_next_diagnostic(window, cx);
                    }))
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(ICON_SM))
                            .flex_shrink_0()
                            .text_color(diag_fg),
                    )
                    .child(div().max_w(px(300.0)).truncate().child(
                        i18n_editor::format_unknown_object_pill(
                            &first.name,
                            line_num,
                            self.diagnostics.len(),
                            locale,
                        ),
                    )),
            );
        }
        if let Some(ref delim) = self.delimiter {
            crumb_right = crumb_right.child(tinted_badge(
                i18n_editor::format_delimiter_badge(delim, locale),
                tokens.code_keyword,
                &tokens,
            ));
        }
        let wrap_on = self.soft_wrap;
        crumb_right = crumb_right.child(
            zql_icon_button("sql-ed-soft-wrap", IconName::TextWrap)
                .tooltip(if wrap_on {
                    EditorMsg::SoftWrapOnTooltip.get(locale)
                } else {
                    EditorMsg::SoftWrapOffTooltip.get(locale)
                })
                .bg(if wrap_on {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::transparent()
                })
                .text_color(ThemeTokens::color(if wrap_on {
                    tokens.primary
                } else {
                    tokens.text_secondary
                }))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_soft_wrap(window, cx);
                })),
        );

        let breadcrumb_bar = div()
            .w_full()
            .h(px(BREADCRUMB_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_MD))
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
        let completion_popover = if self.completion_open(window, cx) {
            let editor = self.editor_state.downgrade();
            let completions = self.completions.clone();
            let prefix_shared = gpui_kit::SharedString::from(self.completion_prefix.clone());
            let scroll = self.completion_scroll_handle.clone();
            let tokens_for_popup = tokens.clone();
            let on_accept =
                std::rc::Rc::new(cx.listener(|this, item: &CompletionItem, window, cx| {
                    this.accept_completion(item, window, cx);
                }));
            Some(popup::completion_popover(
                editor,
                completions,
                selected_ix,
                prefix_shared,
                scroll,
                tokens_for_popup,
                locale,
                on_accept,
            ))
        } else {
            None
        };

        let editor_entity = cx.entity();
        let app_state_ctx = self.app_state.clone();
        let save_snippet_cb = self.on_save_snippet.clone();
        let surface_with_ctx = div()
            .id("sql-editor-surface")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let next = if Self::is_definition_modifier(ev.modifiers) {
                    this.probe_definition_at_point(ev.position, cx)
                } else {
                    None
                };
                this.update_hovered_definition(next, cx);
            }))
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, window, cx| {
                let next = if Self::is_definition_modifier(ev.modifiers) {
                    this.probe_definition_at_point(window.mouse_position(), cx)
                } else {
                    None
                };
                this.update_hovered_definition(next, cx);
            }))
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if ev.button == MouseButton::Left
                    && Self::is_definition_modifier(ev.modifiers)
                    && let Some(obj_ref) = this.probe_definition_at_point(ev.position, cx)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.dismiss_completions(cx);
                    this.update_hovered_definition(None, cx);
                    this.navigate_to_object_ref(&obj_ref, cx);
                }
            }))
            .child(
                Editor::new(&self.editor_state)
                    .h_full()
                    .bordered(false)
                    .gutter_style(
                        GutterStyle::default()
                            .with_line_number_color(ThemeTokens::color(tokens.line_number))
                            .with_active_line_number_color(ThemeTokens::color(tokens.primary)),
                    ),
            )
            .children(self.hovered_def_ref.clone().map(|hovered| {
                let ed_weak = self.editor_state.downgrade();
                canvas(
                    move |_, window, cx| {
                        ed_weak
                            .upgrade()
                            .and_then(|ed| {
                                ed.read(cx).range_to_bounds(&(hovered.start..hovered.end))
                            })
                            .map(|bounds| window.insert_hitbox(bounds, HitboxBehavior::Normal))
                    },
                    move |_, hitbox, window, _| {
                        if let Some(hb) = hitbox {
                            window.set_cursor_style(CursorStyle::PointingHand, &hb);
                        }
                    },
                )
                .absolute()
                .inset_0()
            }))
            .context_menu(move |menu: PopupMenu, _, cx| {
                let (
                    editor_focus,
                    editable,
                    has_raw_selection,
                    has_selection,
                    has_buffer,
                    has_ident,
                    target_sql,
                    wrap_enabled,
                ) = {
                    let ed = editor_entity.read(cx);
                    let st = ed.editor_state.read(cx);
                    let focus = st.focus_handle(cx);
                    let editable = st.is_editable();
                    let sel_range = st.selected_range();
                    let has_raw_sel = !sel_range.is_empty();
                    let sel = st.selected_text().to_string();
                    let has_sel = !sel.trim().is_empty();
                    let full = st.value().to_string();
                    let has_buf = !full.is_empty();
                    let has_id =
                        has_sel || !identifier_at_cursor(&full, st.cursor()).is_empty();
                    let sql = if has_sel {
                        sel
                    } else {
                        let dt = ed.db_type(cx);
                        ed.statement_under_cursor_or_selection(dt, cx)
                    };
                    (
                        focus,
                        editable,
                        has_raw_sel,
                        has_sel,
                        has_buf,
                        has_id,
                        sql,
                        ed.soft_wrap,
                    )
                };
                let has_sql = !target_sql.trim().is_empty();
                let st_run = app_state_ctx.clone();
                let st_fmt = app_state_ctx.clone();
                let st_exp = app_state_ctx.clone();
                let cb_snip = save_snippet_cb.clone();
                let ed_for_wrap = editor_entity.clone();
                let sql_for_snip = target_sql.clone();
                let sql_for_copy = target_sql;

                let copy_item = if has_raw_selection {
                    PopupMenuItem::new(EditorMsg::CtxCopy.get(locale))
                        .icon(IconName::Copy)
                        .action(Box::new(Copy))
                } else {
                    PopupMenuItem::new(EditorMsg::CtxCopyCurrent.get(locale))
                        .icon(IconName::Copy)
                        .disabled(!has_sql)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(sql_for_copy.clone()));
                        })
                };

                menu.action_context(editor_focus)
                    .min_w(px(260.0))
                    .item(
                        PopupMenuItem::new(if has_selection {
                            EditorMsg::CtxRunSelection.get(locale)
                        } else {
                            EditorMsg::CtxRunCurrent.get(locale)
                        })
                        .icon(IconName::Play)
                        .action(Box::new(ExecuteSql))
                        .disabled(!has_sql)
                        .on_click(move |_, _, cx| {
                            st_run.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::HeaderDockActionClicked("sql.run".into()));
                            });
                        }),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxExplain.get(locale))
                            .icon(IconName::Zap)
                            .disabled(!has_sql)
                            .on_click(move |_, _, cx| {
                                st_exp.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                        "sql.explain".into(),
                                    ));
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxFormatSql.get(locale))
                            .icon(IconName::TextAlignStart)
                            .action(Box::new(FormatSql))
                            .disabled(!editable || !has_sql)
                            .on_click(move |_, _, cx| {
                                st_fmt.update(cx, |_, cx| {
                                    cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                                        "sql.format".into(),
                                    ));
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxGotoDefinition.get(locale))
                            .icon(IconName::Link)
                            .action(Box::new(GoToDefinition))
                            .disabled(!has_ident),
                    )
                    .item(
                        PopupMenuItem::new(if has_selection {
                            EditorMsg::CtxAddSnippetSelection.get(locale)
                        } else {
                            EditorMsg::CtxAddSnippet.get(locale)
                        })
                        .icon(IconName::BookOpen)
                        .disabled(!has_sql)
                        .on_click(move |_, window, cx| {
                            if let Some(ref cb) = cb_snip {
                                cb(sql_for_snip.clone(), window, cx);
                            }
                        }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxToggleLineComment.get(locale))
                            .icon(IconName::Code)
                            .action(Box::new(ToggleLineComment))
                            .disabled(!editable),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxToggleBlockComment.get(locale))
                            .icon(IconName::Braces)
                            .action(Box::new(ToggleBlockComment))
                            .disabled(!editable),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxToggleCase.get(locale))
                            .icon(IconName::CaseSensitive)
                            .action(Box::new(ToggleCase))
                            .disabled(!editable || !has_ident),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxFind.get(locale))
                            .icon(IconName::Search)
                            .action(Box::new(FindInEditor)),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxFindReplace.get(locale))
                            .icon(IconName::Replace)
                            .action(Box::new(FindReplace))
                            .disabled(!editable),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxCut.get(locale))
                            .icon(IconName::Scissors)
                            .action(Box::new(Cut))
                            .disabled(!editable || !has_raw_selection),
                    )
                    .item(copy_item)
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxPaste.get(locale))
                            .icon(IconName::ClipboardPaste)
                            .action(Box::new(Paste))
                            .disabled(!editable),
                    )
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxSelectAll.get(locale))
                            .icon(IconName::Check)
                            .action(Box::new(SelectAll))
                            .disabled(!has_buffer),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(EditorMsg::CtxToggleSoftWrap.get(locale))
                            .icon(IconName::TextWrap)
                            .checked(wrap_enabled)
                            .on_click(move |_, window, cx| {
                                ed_for_wrap.update(cx, |this, cx| {
                                    this.toggle_soft_wrap(window, cx);
                                });
                            }),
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
                if this.app_state.read(cx).has_blocking_overlay() {
                    return;
                }
                this.goto_definition_under_cursor(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLineComment, window, cx| {
                this.toggle_line_comment(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleBlockComment, window, cx| {
                this.toggle_block_comment(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindInEditor, _, cx| {
                this.open_find(false, cx);
            }))
            .on_action(cx.listener(|this, _: &FindReplace, _, cx| {
                this.open_find(true, cx);
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.duplicate_line(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.delete_line(window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.move_line(MoveLineDirection::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.move_line(MoveLineDirection::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &JoinLines, window, cx| {
                this.join_lines(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCase, window, cx| {
                this.transform_case(CaseTransform::Toggle, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TriggerCompletion, _, cx| {
                if this.app_state.read(cx).has_blocking_overlay() {
                    return;
                }
                this.trigger_completion_popup(cx);
            }))
            .capture_action(cx.listener(|this, _: &ExecuteSql, _, cx| this.dismiss_completions(cx)))
            .capture_action(
                cx.listener(|this, _: &ExecuteScript, _, cx| this.dismiss_completions(cx)),
            )
            // 在编辑器执行移动、缩进、换行等动作之前处理补全按键。
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.completion_keyboard_active(window, cx) {
                    cx.stop_propagation();
                    this.selected_completion_idx =
                        (this.selected_completion_idx + 1) % this.completions.len();
                    this.completion_scroll_handle
                        .scroll_to_item(this.selected_completion_idx);
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.completion_keyboard_active(window, cx) {
                    cx.stop_propagation();
                    this.selected_completion_idx = if this.selected_completion_idx == 0 {
                        this.completions.len() - 1
                    } else {
                        this.selected_completion_idx - 1
                    };
                    this.completion_scroll_handle
                        .scroll_to_item(this.selected_completion_idx);
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                this.accept_selected(window, cx);
            }))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if !action.secondary && !action.shift {
                    this.accept_selected(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.completion_keyboard_active(window, cx) {
                    cx.stop_propagation();
                }
                this.dismiss_completions(cx);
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
            .child(surface_with_ctx)
            .children(completion_popover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn sample_catalog(active_schema: &str, tables: &[&str]) -> SchemaCatalog {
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
            objects_loaded: true,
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
    fn paged_and_filtered_catalogs_use_complete_tab_until_explorer_refreshes() {
        let tab = sample_catalog("main", &["unlisted"]);
        let mut explorer = sample_catalog("main", &["latest"]);
        explorer.has_more = true;
        let resolve = |explorer: &SchemaCatalog| {
            resolve_editor_catalog(None, Some(explorer), Some(&tab))
                .unwrap()
                .tables[0]
                .name
                .clone()
        };
        assert_eq!(resolve(&explorer), "unlisted");
        explorer.has_more = false;
        explorer.loaded_keyword = "lat".into();
        assert_eq!(resolve(&explorer), "unlisted");
        explorer.loaded_keyword.clear();
        assert_eq!(resolve(&explorer), "latest");
    }

    #[test]
    fn ranking_considers_the_entire_catalog_and_the_active_schema() {
        let mut names: Vec<_> = (0..240).map(|i| format!("pre_demo_{i}")).collect();
        names.push("demo_final".to_string());
        let cat = sample_catalog(
            "main",
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        for input in ["SELECT * FROM dem", "SELECT * FROM main.dem"] {
            let items = compute_sql_completions(input, Some(&cat), &[], "dem");
            assert_eq!(items[0].label, "demo_final");
            assert!(items.iter().all(|i| i.kind == "TABLE"));
        }
        assert!(
            compute_sql_completions("SELECT * FROM analytics.dem", Some(&cat), &[], "dem")
                .is_empty()
        );
        assert!(!completion_context_trigger("SELECT color "));
        assert!(!completion_context_trigger("SELECT section "));
        assert!(completion_context_trigger("ORDER BY "));
    }

    #[test]
    fn replacing_identifiers_and_functions_preserves_surrounding_sql() {
        let mut item = CompletionItem {
            label: "SUM()".into(),
            insert_text: "SUM()".into(),
            kind: "FN",
            detail: None,
        };
        assert_eq!(
            apply_completion_to_text("SELECT su", 9, &item),
            ("SELECT SUM()".into(), 11)
        );
        assert_eq!(
            apply_completion_to_text("SELECT su(amount)", 9, &item),
            ("SELECT SUM(amount)".into(), 11)
        );
        item.kind = "COL";
        item.insert_text = "用户名称".into();
        let (next, caret) =
            apply_completion_to_text("SELECT t.用户名 FROM demo t", "SELECT t.用".len(), &item);
        assert_eq!(next, "SELECT t.用户名称 FROM demo t");
        assert_eq!(caret, "SELECT t.用户名称".len());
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

        let fk_pairs = vec![TableRelationPair {
            left_table: "bd_org".into(),
            left_column: "org_code".into(),
            right_table: "bd_dept".into(),
            right_column: "parent_org_code".into(),
        }];
        let knowledge = build_relation_knowledge(&fk_pairs);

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
        assert!(
            pg_fns
                .iter()
                .any(|c| c.kind == "FN" && c.label == "DATE_TRUNC()")
        );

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

        // 光标在 SELECT 列表中的别名后，定义位于后面的 FROM 子句。
        let dot_cols = statement_completions(
            "SELECT o. FROM bd_org o",
            "SELECT o.",
            Some(&cat),
            &[],
            None,
            &cols,
            None,
            None,
            &pks,
            Some(&knowledge),
            DbType::PostgreSql,
            "",
            Locale::ZhCn,
        );
        assert!(
            dot_cols
                .iter()
                .any(|c| c.kind == "COL" && c.label == "pk_org")
        );
        let dot_cols_exact = compute_sql_completions_rich(
            "SELECT * FROM bd_org o WHERE o.",
            Some(&cat),
            &cols,
            &pks,
            None,
            DbType::PostgreSql,
            "",
        );
        assert!(
            dot_cols_exact
                .iter()
                .any(|c| c.kind == "COL" && c.label == "pk_org")
        );
    }

    #[test]
    fn byte_offset_to_lsp_position_handles_multiline_and_cjk() {
        let sql = "-- 中文注释\nSELECT * FROM ghost_tbl";
        let offset = sql.find("ghost_tbl").unwrap();
        let pos = byte_offset_to_lsp_position(sql, offset);
        assert_eq!(pos.line, 1);
        assert_eq!(pos.character, 14);
        let rope = Rope::from(sql);
        assert_eq!(rope_offset_to_lsp_position(&rope, offset), pos);
        let emoji_sql = "SELECT '🚀中' AS x\nFROM t_user";
        let emoji_rope = Rope::from(emoji_sql);
        for (byte_idx, _) in emoji_sql.char_indices() {
            assert_eq!(
                rope_offset_to_lsp_position(&emoji_rope, byte_idx),
                byte_offset_to_lsp_position(emoji_sql, byte_idx)
            );
        }
    }

    #[test]
    fn empty_namespace_shell_is_never_complete_and_cannot_shadow_tab_catalog() {
        let shell = SchemaCatalog {
            active_schema: Some("public".into()),
            schemas: vec!["public".into(), "analytics".into()],
            objects_loaded: false,
            has_more: false,
            loading: false,
            error: None,
            loaded_keyword: String::new(),
            ..Default::default()
        };
        assert!(
            !complete_catalog(&shell),
            "空壳命名空间目录绝不能被 complete_catalog 误判为完整目录"
        );
        assert!(
            resolve_editor_catalog(Some("public"), Some(&shell), None).is_none(),
            "空壳目录必须返回 None 以触发异步拉取"
        );

        let tab_public = sample_catalog("public", &["users"]);
        let resolved = resolve_editor_catalog(Some("public"), Some(&shell), Some(&tab_public))
            .expect("已加载的页签目录不应被空壳目录覆盖");
        assert_eq!(resolved.tables[0].name, "users");
    }

    #[test]
    fn catalog_fetch_retry_respects_backoff_cooldown() {
        let t0 = Instant::now();
        assert!(can_retry_after(None, t0));
        assert!(!can_retry_after(Some(t0), t0));
        assert!(!can_retry_after(Some(t0), t0 + Duration::from_secs(2)));
        assert!(can_retry_after(Some(t0), t0 + CATALOG_FETCH_RETRY_COOLDOWN));
    }

    #[test]
    fn extract_referenced_table_refs_and_aliases_preserve_explicit_schema() {
        let sql = "SELECT * FROM analytics.orders o JOIN \"billing\".\"invoices\" AS inv ON o.id = inv.order_id JOIN users u ON u.id = o.user_id";
        let refs = extract_referenced_table_refs(sql);
        assert_eq!(
            refs,
            vec![
                ReferencedTable {
                    schema: Some("analytics".into()),
                    table: "orders".into(),
                },
                ReferencedTable {
                    schema: Some("billing".into()),
                    table: "invoices".into(),
                },
                ReferencedTable {
                    schema: None,
                    table: "users".into(),
                },
            ]
        );
        assert_eq!(
            extract_referenced_tables(sql),
            vec!["orders", "invoices", "users"]
        );

        let aliases = extract_table_aliases(sql);
        assert_eq!(
            aliases.get("o"),
            Some(&ReferencedTable {
                schema: Some("analytics".into()),
                table: "orders".into(),
            })
        );
        assert_eq!(
            aliases.get("inv"),
            Some(&ReferencedTable {
                schema: Some("billing".into()),
                table: "invoices".into(),
            })
        );
        assert_eq!(
            aliases.get("u"),
            Some(&ReferencedTable {
                schema: None,
                table: "users".into(),
            })
        );
    }

    #[test]
    fn dot_completion_resolves_other_schema_and_cross_schema_table_columns() {
        let cat_public = sample_catalog("public", &["orders"]);
        let cat_analytics = sample_catalog("analytics", &["events", "orders"]);
        let live_schemas = vec!["public".to_string(), "analytics".to_string()];

        // 1. `analytics.ev` suggests objects from `dot_schema_catalog` (`analytics`)
        let cross_objs = statement_completions(
            "SELECT * FROM analytics.ev",
            "SELECT * FROM analytics.ev",
            Some(&cat_public),
            &live_schemas,
            Some(&cat_analytics),
            &[],
            None,
            Some("public"),
            &HashMap::new(),
            None,
            DbType::PostgreSql,
            "ev",
            Locale::ZhCn,
        );
        assert!(
            cross_objs
                .iter()
                .any(|c| c.kind == "TABLE" && c.label == "events"),
            "跨 schema 点号补全应命中 analytics.events，实际: {cross_objs:?}"
        );

        // 2. Same table name `orders` in two schemas keeps columns strictly separated by explicit schema
        let mut qcols: HashMap<(String, String), (String, Vec<JoinColumn>)> = HashMap::new();
        qcols.insert(
            ("public".into(), "orders".into()),
            (
                "orders".into(),
                vec![JoinColumn {
                    name: "public_status".into(),
                    col_type: Some("TEXT".into()),
                }],
            ),
        );
        qcols.insert(
            ("analytics".into(), "orders".into()),
            (
                "orders".into(),
                vec![JoinColumn {
                    name: "analytics_revenue".into(),
                    col_type: Some("NUMERIC".into()),
                }],
            ),
        );
        let stmt = "SELECT * FROM analytics.orders a JOIN public.orders p ON a.id = p.id WHERE a.";
        let a_cols = statement_completions(
            stmt,
            stmt,
            Some(&cat_public),
            &live_schemas,
            None,
            &[],
            Some(&qcols),
            Some("public"),
            &HashMap::new(),
            None,
            DbType::PostgreSql,
            "",
            Locale::ZhCn,
        );
        assert!(a_cols.iter().any(|c| c.label == "analytics_revenue"));
        assert!(!a_cols.iter().any(|c| c.label == "public_status"));

        let stmt_p =
            "SELECT * FROM analytics.orders a JOIN public.orders p ON a.id = p.id WHERE p.";
        let p_cols = statement_completions(
            stmt_p,
            stmt_p,
            Some(&cat_public),
            &live_schemas,
            None,
            &[],
            Some(&qcols),
            Some("public"),
            &HashMap::new(),
            None,
            DbType::PostgreSql,
            "",
            Locale::ZhCn,
        );
        assert!(p_cols.iter().any(|c| c.label == "public_status"));
        assert!(!p_cols.iter().any(|c| c.label == "analytics_revenue"));

        // 3. While `analytics.orders` is still in-flight (absent from `qualified_columns`),
        //    `a.` must NOT briefly leak `public.orders`'s columns via `table_columns` fallback.
        let mut partial_qcols: QualifiedColumnsMap = HashMap::new();
        partial_qcols.insert(
            ("public".into(), "orders".into()),
            (
                "orders".into(),
                vec![JoinColumn {
                    name: "public_status".into(),
                    col_type: Some("TEXT".into()),
                }],
            ),
        );
        let fallback_table_cols = vec![(
            "orders".to_string(),
            vec![JoinColumn {
                name: "public_status".into(),
                col_type: Some("TEXT".into()),
            }],
        )];
        let in_flight_a = statement_completions(
            stmt,
            stmt,
            Some(&cat_public),
            &live_schemas,
            None,
            &fallback_table_cols,
            Some(&partial_qcols),
            Some("public"),
            &HashMap::new(),
            None,
            DbType::PostgreSql,
            "",
            Locale::ZhCn,
        );
        assert!(
            !in_flight_a.iter().any(|c| c.label == "public_status"),
            "跨 schema 同名表在途加载时绝不能串出另一 schema 的列: {in_flight_a:?}"
        );
    }

    #[test]
    fn build_schema_catalog_from_complete_includes_programmable_objects_without_duplicate_views() {
        let complete = CompleteSchemaCatalog {
            schema_name: Some("sales".into()),
            objects: Arc::new(vec![
                zql_engine::RawObjectSummary {
                    schema_name: Some("sales".into()),
                    name: "orders".into(),
                    object_type: "TABLE".into(),
                    remarks: None,
                },
                zql_engine::RawObjectSummary {
                    schema_name: Some("sales".into()),
                    name: "v_orders".into(),
                    object_type: "VIEW".into(),
                    remarks: None,
                },
            ]),
            schema_objects: Arc::new(vec![
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::View,
                    schema_name: Some("sales".into()),
                    name: "v_orders".into(),
                    status: "VALID".into(),
                    object_key: "View:sales:v_orders".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Function,
                    schema_name: Some("sales".into()),
                    name: "calc_tax".into(),
                    status: "VALID".into(),
                    object_key: "Function:sales:calc_tax".into(),
                    subtype: Some("SCALAR".into()),
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Procedure,
                    schema_name: Some("sales".into()),
                    name: "sync_ledger".into(),
                    status: "VALID".into(),
                    object_key: "Procedure:sales:sync_ledger".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Sequence,
                    schema_name: Some("sales".into()),
                    name: "seq_order_id".into(),
                    status: "VALID".into(),
                    object_key: "Sequence:sales:seq_order_id".into(),
                    subtype: None,
                },
            ]),
        };
        let cat = build_schema_catalog_from_complete(
            7,
            Some("sales".into()),
            vec!["sales".into()],
            &complete,
        );
        assert!(complete_catalog(&cat));
        assert_eq!(cat.tables.len(), 1);
        assert_eq!(cat.views.len(), 1, "重复 VIEW 必须去重");
        assert_eq!(cat.functions.len(), 1);
        assert_eq!(cat.procedures.len(), 1);
        assert_eq!(cat.sequences.len(), 1);
    }

    #[test]
    fn shared_editor_metadata_invalidate_normalizes_schema_and_clears_default_slot() {
        let mut store = SharedEditorMetadataStore::default();
        store.put_catalog(
            1,
            Some("Public"),
            Arc::new(sample_catalog("Public", &["a"])),
        );
        store.put_catalog(
            1,
            Some("analytics"),
            Arc::new(sample_catalog("analytics", &["b"])),
        );
        store.put_catalog(1, None, Arc::new(sample_catalog("public", &["c"])));

        let dummy_cols = Arc::new(SharedTableColumns {
            table_name: "a".into(),
            columns: Vec::new(),
            primary_keys: Vec::new(),
            fk_pairs: Vec::new(),
        });
        store.put_table(1, Some("Public"), "a".into(), Arc::clone(&dummy_cols));
        store.put_table(1, None, "c".into(), Arc::clone(&dummy_cols));
        store.put_table(1, Some("analytics"), "b".into(), dummy_cols);

        // Named invalidation with mixed case/whitespace clears both normalized schema and "" default slot
        store.invalidate(1, Some("  PUBLIC "));
        assert!(store.get_catalog(1, Some("public")).is_none());
        assert!(store.get_catalog(1, None).is_none());
        assert!(store.get_catalog(1, Some("analytics")).is_some());
        assert!(store.get_table(1, Some("public"), "a").is_none());
        assert!(store.get_table(1, None, "c").is_none());
        assert!(store.get_table(1, Some("analytics"), "b").is_some());

        // `None` invalidates all remaining slots for connection 1
        store.invalidate(1, None);
        assert!(store.get_catalog(1, Some("analytics")).is_none());
        assert!(store.get_table(1, Some("analytics"), "b").is_none());
    }

    #[test]
    fn ui08_contextual_keywords_restrict_statement_start_and_post_semicolon() {
        let cat = sample_catalog("app", &["users", "orders"]);
        let known_schemas = vec!["app".to_string(), "billing".to_string()];
        let table_cols = vec![(
            "users".to_string(),
            vec![
                JoinColumn {
                    name: "id".into(),
                    col_type: Some("BIGINT".into()),
                },
                JoinColumn {
                    name: "status".into(),
                    col_type: Some("TEXT".into()),
                },
            ],
        )];

        // Empty buffer & post-semicolon (with or without partial prefix) must ONLY offer statement-start
        // keywords — never clause keywords, and never leak COL / TABLE / SCHEMA / FN from prior statement!
        for (input, prefix) in [
            ("", ""),
            ("SELECT * FROM users; ", ""),
            ("SELECT 1;\n  ", ""),
            ("SELECT * FROM users; s", "s"),
        ] {
            let items = statement_completions(
                input,
                input,
                Some(&cat),
                &known_schemas,
                None,
                &table_cols,
                None,
                Some("app"),
                &HashMap::new(),
                None,
                DbType::PostgreSql,
                prefix,
                Locale::En,
            );
            assert!(
                items.iter().all(|i| i.kind == "KW"),
                "statement start / post-semicolon for ({input:?}, {prefix:?}) must only yield KW items, got: {:?}",
                items.iter().map(|i| (i.kind, &i.label)).collect::<Vec<_>>()
            );
            let kws: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
            assert!(
                kws.contains(&"SELECT"),
                "statement start must offer SELECT for ({input:?}, {prefix:?}), got {kws:?}"
            );
            if prefix.is_empty() {
                assert!(
                    kws.contains(&"INSERT INTO") && kws.contains(&"WITH"),
                    "statement start must offer starter keywords, got {kws:?}"
                );
            }
            for forbidden in [
                "WHERE",
                "HAVING",
                "ORDER BY",
                "GROUP BY",
                "LIMIT",
                "INNER JOIN",
            ] {
                assert!(
                    !kws.contains(&forbidden),
                    "clause keyword {forbidden:?} must not appear at statement start for {input:?}, got {kws:?}"
                );
            }
        }

        // Inside a SELECT ... FROM users clause, WHERE / ORDER BY / LIMIT should be offered
        let after_from = "SELECT * FROM users ";
        let items = statement_completions(
            after_from,
            after_from,
            Some(&cat),
            &known_schemas,
            None,
            &table_cols,
            None,
            Some("app"),
            &HashMap::new(),
            None,
            DbType::PostgreSql,
            "WH",
            Locale::En,
        );
        assert!(
            items.iter().any(|i| i.kind == "KW" && i.label == "WHERE"),
            "WHERE must be suggested after FROM users"
        );
    }

    #[test]
    fn p08_format_sql_for_selection_or_cursor_formats_only_active_statement() {
        let doc = "select 1;\nselect a,b from users where id=1;\nselect 2;";
        let second_start = doc.find("select a,b").unwrap();
        let cursor_inside_second = second_start + 12;

        let target = format_sql_for_selection_or_cursor(
            doc,
            cursor_inside_second,
            cursor_inside_second,
            cursor_inside_second,
            DbType::PostgreSql,
            None,
        );
        match target {
            FormatSqlTarget::Selection {
                start,
                end,
                replacement,
            } => {
                assert_eq!(&doc[start..end], "select a,b from users where id=1");
                assert!(replacement.contains("SELECT"));
                assert!(replacement.contains("FROM users"));
                // Applying the replacement keeps sibling statements completely untouched!
                let mut patched = doc.to_string();
                patched.replace_range(start..end, &replacement);
                assert!(patched.starts_with("select 1;\n"));
                assert!(patched.ends_with(";\nselect 2;"));
            }
            FormatSqlTarget::Whole(_) => {
                panic!("cursor inside one of multiple statements must format only that statement")
            }
        }

        // Explicit non-empty selection still formats only the selected range
        let sel_start = second_start;
        let sel_end = second_start + "select a,b from users".len();
        match format_sql_for_selection_or_cursor(
            doc,
            sel_start,
            sel_end,
            sel_end,
            DbType::PostgreSql,
            None,
        ) {
            FormatSqlTarget::Selection { start, end, .. } => {
                assert_eq!(start..end, sel_start..sel_end);
            }
            FormatSqlTarget::Whole(_) => panic!("explicit selection must stay Selection"),
        }

        // Custom options (PL/SQL River + lowercase keywords) flow through selection/cursor formatter
        let river_opts = zql_core::SqlFormatOptions {
            keyword_case: zql_core::SqlKeywordCase::Lower,
            ..zql_core::SqlFormatOptions::plsql_river()
        };
        match format_sql_for_selection_or_cursor_with_options(
            doc,
            cursor_inside_second,
            cursor_inside_second,
            cursor_inside_second,
            DbType::Oracle,
            None,
            &river_opts,
        ) {
            FormatSqlTarget::Selection { replacement, .. } => {
                assert!(replacement.contains("  from users"), "got:\n{replacement}");
                assert!(replacement.contains(" where id = 1"), "got:\n{replacement}");
            }
            FormatSqlTarget::Whole(_) => panic!("expected Selection for second statement"),
        }
    }

    #[gpui_kit::test]
    fn p1_3_p2_3_ui09_metadata_generation_known_objects_cache_and_soft_wrap(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, px, size};
        use zql_dialects::DialectRegistry;
        use zql_store::Store;

        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let engine = Arc::new(EngineHub::new(
            Arc::new(Store::open_in_memory("editor-p1-3-p2-3-ui09-test").unwrap()),
            Arc::new(DialectRegistry::default()),
        ));

        let mut view_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1000.), px(640.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.schema_catalogs.insert(
                    (1, "app".to_string()),
                    Arc::new(sample_catalog("app", &["orders", "users"])),
                );
                s
            });
            let view = cx.new(|cx| {
                SqlEditorView::new(
                    1,
                    Some("app".into()),
                    engine.clone(),
                    state.clone(),
                    Some("SELECT * FROM orders".into()),
                    window,
                    cx,
                )
            });
            view_slot = Some(view.clone());
            state_slot = Some(state);
            Root::new(view, window, cx)
        });
        let view = view_slot.unwrap();
        let state = state_slot.unwrap();
        cx.run_until_parked();

        // P2-3: Consecutive recompute_intelligence calls reuse the exact same Arc<KnownSchemaObjects>
        cx.update(|cx| {
            view.update(cx, |ed, cx| ed.recompute_intelligence(true, cx));
            let first_arc = view
                .read(cx)
                .cached_known_objects
                .as_ref()
                .map(|(_, arc)| Arc::clone(arc))
                .expect("complete catalog must populate cached_known_objects");
            view.update(cx, |ed, cx| ed.recompute_intelligence(true, cx));
            let second_arc = view
                .read(cx)
                .cached_known_objects
                .as_ref()
                .map(|(_, arc)| Arc::clone(arc))
                .expect("cached_known_objects must remain populated");
            assert!(
                Arc::ptr_eq(&first_arc, &second_arc),
                "keystrokes with unchanged catalog must reuse cached Arc without cloning"
            );
        });

        // P1-3: Non-current schema MetadataInvalidated MUST bump metadata_generation and clear pending cross-schema fetches
        let gen_before = cx.update(|cx| {
            view.update(cx, |ed, _| {
                ed.pending_cross_schemas.insert("billing".into());
                ed.metadata_generation
            })
        });
        cx.update(|cx| {
            state.update(cx, |_, cx| {
                cx.emit(WorkbenchEvent::MetadataInvalidated {
                    connection_id: 1,
                    schema: Some("billing".into()),
                });
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let ed = view.read(cx);
            assert!(
                ed.metadata_generation > gen_before,
                "non-current schema invalidation must bump metadata_generation"
            );
            assert!(
                ed.pending_cross_schemas.is_empty(),
                "non-current schema invalidation must clear pending cross-schema markers"
            );
        });

        // UI-09: soft_wrap toggles dynamically
        cx.update_window(window.into(), |_, window, cx| {
            assert!(!view.read(cx).soft_wrap());
            view.update(cx, |ed, cx| ed.toggle_soft_wrap(window, cx));
            assert!(view.read(cx).soft_wrap());
            view.update(cx, |ed, cx| ed.set_soft_wrap(false, window, cx));
            assert!(!view.read(cx).soft_wrap());
            window.remove_window();
        })
        .unwrap();
    }
}
