use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, InputEvent},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, px,
};
use mdd_core::{
    DbType,
    join_inference::{JoinColumn, JoinTable, infer_join_conditions, join_condition_text},
    unknown_objects::{KnownSchemaObjects, UnknownObjectMark, find_unknown_objects},
};
use mdd_dialects::SqlFormatter;
use mdd_engine::EngineHub;
use mdd_ui_shell::{
    AppState, DocumentTab, DocumentTabId, FONT_SM, FONT_XS, SchemaCatalog, ThemeTokens,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub insert_text: String,
    pub kind: &'static str,
    pub detail: Option<String>,
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "JOIN", "LEFT JOIN", "INNER JOIN", "RIGHT JOIN", "ON", "GROUP BY",
    "ORDER BY", "HAVING", "LIMIT", "OFFSET", "INSERT INTO", "VALUES", "UPDATE", "SET", "DELETE FROM",
    "CREATE TABLE", "ALTER TABLE", "DROP TABLE", "DISTINCT", "UNION ALL", "CASE WHEN", "COUNT(*)",
];

/// Compute metadata-driven SQL completions (SQL keywords, schemas, tables/views, alias columns,
/// and 4-tier smart JOIN suggestions via `mdd_core::join_inference`).
pub fn compute_sql_completions(
    sql: &str,
    catalog: Option<&SchemaCatalog>,
    table_columns: &[(String, Vec<JoinColumn>)],
    prefix: &str,
) -> Vec<CompletionItem> {
    let needle = prefix.trim().to_ascii_lowercase();
    let mut out = Vec::new();

    // Smart JOIN condition suggestion when user types `JOIN <table> ON`
    let upper_trim = sql.trim_end().to_ascii_uppercase();
    if upper_trim.ends_with(" ON") && table_columns.len() >= 2 {
        let last = &table_columns[table_columns.len() - 1];
        let joined = JoinTable {
            qualifier: last.0.clone(),
            name: last.0.clone(),
            columns: last.1.clone(),
            primary_keys: last
                .1
                .iter()
                .filter(|c| c.name.eq_ignore_ascii_case("id"))
                .map(|c| c.name.clone())
                .collect(),
        };
        let existing: Vec<JoinTable> = table_columns[..table_columns.len() - 1]
            .iter()
            .map(|(t, cols)| JoinTable {
                qualifier: t.clone(),
                name: t.clone(),
                columns: cols.clone(),
                primary_keys: cols
                    .iter()
                    .filter(|c| c.name.eq_ignore_ascii_case("id"))
                    .map(|c| c.name.clone())
                    .collect(),
            })
            .collect();
        for suggestion in infer_join_conditions(&joined, &existing, None).into_iter().take(4) {
            let text = join_condition_text(&suggestion, |id| id.to_string());
            out.push(CompletionItem {
                label: text.clone(),
                insert_text: format!(" {text}"),
                kind: "JOIN",
                detail: Some(format!("智能关联 ({:?})", suggestion.reason)),
            });
        }
    }

    if let Some(cat) = catalog {
        for item in cat.all_items() {
            if needle.is_empty() || item.name.to_ascii_lowercase().contains(&needle) {
                out.push(CompletionItem {
                    label: item.name.clone(),
                    insert_text: item.name.clone(),
                    kind: if item.kind.is_some() { "OBJ" } else { "TABLE" },
                    detail: item.comment.clone(),
                });
            }
        }
        for sc in &cat.schemas {
            if needle.is_empty() || sc.to_ascii_lowercase().contains(&needle) {
                out.push(CompletionItem {
                    label: sc.clone(),
                    insert_text: sc.clone(),
                    kind: "SCHEMA",
                    detail: None,
                });
            }
        }
    }

    for (tbl, cols) in table_columns {
        for c in cols {
            if needle.is_empty() || c.name.to_ascii_lowercase().contains(&needle) {
                out.push(CompletionItem {
                    label: c.name.clone(),
                    insert_text: c.name.clone(),
                    kind: "COL",
                    detail: Some(format!("{tbl}.{}", c.col_type.as_deref().unwrap_or(""))),
                });
            }
        }
    }

    for &kw in SQL_KEYWORDS {
        if !needle.is_empty() && kw.to_ascii_lowercase().starts_with(&needle) {
            out.push(CompletionItem {
                label: kw.to_string(),
                insert_text: kw.to_string(),
                kind: "KW",
                detail: None,
            });
        }
    }

    out.truncate(12);
    out
}

/// Extract trailing identifier token under/before the cursor for completion or Go-to-Definition.
pub fn trailing_identifier(sql: &str) -> String {
    sql.chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

/// Extract referenced table names (after `FROM`, `JOIN`, `UPDATE`, `INTO`) in order of appearance,
/// deduplicated case-insensitively while preserving the final occurrence order so the newly joined
/// table sits last for `infer_join_conditions`.
pub fn extract_referenced_tables(sql: &str) -> Vec<String> {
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

    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
            && let Some(raw_tbl) = tokens.get(i + 1)
        {
            let bare = raw_tbl
                .rsplit('.')
                .next()
                .unwrap_or(raw_tbl)
                .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'));
            let bare_up = bare.to_ascii_uppercase();
            if !bare.is_empty()
                && !matches!(
                    bare_up.as_str(),
                    "SELECT" | "WHERE" | "SET" | "VALUES" | "ON" | "LEFT" | "RIGHT" | "INNER" | "OUTER" | "CROSS" | "LATERAL"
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

/// GPUI SQL Editor wrapping `gpui-kit`'s Tree-sitter SQL `Editor` with autocomplete strip,
/// unknown-table diagnostics bar, Go-to-Definition, delimiter picker, and formatter.
pub struct SqlEditorView {
    connection_id: i64,
    execution_schema: Option<String>,
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    pub editor_state: Entity<EditorState>,
    pub delimiter: Option<String>,
    pub show_completions: bool,
    pub diagnostics: Vec<UnknownObjectMark>,
    pub completions: Vec<CompletionItem>,
    pub known_columns: Vec<(String, Vec<JoinColumn>)>,
    known_columns_map: HashMap<String, (String, Vec<JoinColumn>)>,
    loaded_column_tables: HashSet<String>,
    pending_column_tables: HashSet<String>,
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
                this.recompute_intelligence(cx);
                cx.notify();
            }
        });
        let app_obs = cx.observe(&app_state, |this, _, cx| {
            this.recompute_intelligence(cx);
            cx.notify();
        });
        let mut view = Self {
            connection_id,
            execution_schema,
            engine,
            app_state,
            editor_state,
            delimiter: None,
            show_completions: false,
            diagnostics: Vec::new(),
            completions: Vec::new(),
            known_columns: Vec::new(),
            known_columns_map: HashMap::new(),
            loaded_column_tables: HashSet::new(),
            pending_column_tables: HashSet::new(),
            _subscriptions: vec![input_sub, app_obs],
        };
        view.recompute_intelligence(cx);
        view
    }

    pub fn set_execution_schema(
        &mut self,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.execution_schema != schema {
            self.execution_schema = schema;
            self.known_columns.clear();
            self.known_columns_map.clear();
            self.loaded_column_tables.clear();
            self.pending_column_tables.clear();
        }
        self.recompute_intelligence(cx);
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

    pub fn set_sql(&mut self, sql: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        let s = sql.into();
        self.editor_state
            .update(cx, |st, cx| st.set_value(s, window, cx));
        self.recompute_intelligence(cx);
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
        self.recompute_intelligence(cx);
        cx.notify();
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
        });
        self.recompute_intelligence(cx);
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

    pub fn recompute_intelligence(&mut self, cx: &mut Context<Self>) {
        let (sql, cursor) = {
            let st = self.editor_state.read(cx);
            (st.value().to_string(), st.cursor())
        };
        let referenced = extract_referenced_tables(&sql);
        self.rebuild_known_columns_order(&referenced);

        let mut tables_to_fetch: Vec<String> = Vec::new();
        {
            let state = self.app_state.read(cx);
            let cat = state.catalogs.get(&self.connection_id);

            // Unknown-table diagnostics using THIS tab's execution_schema (not explorer_schema)
            if let Some(cat) = cat
                && !cat.loading
                && (!cat.tables.is_empty() || !cat.views.is_empty())
            {
                let names: Vec<String> = cat.all_items().into_iter().map(|i| i.name.clone()).collect();
                let known = KnownSchemaObjects {
                    has_more: false,
                    loaded_keyword: String::new(),
                    schema_name: self.execution_schema.clone().unwrap_or_default(),
                    names,
                };
                self.diagnostics = find_unknown_objects(&sql, &known);
            } else {
                self.diagnostics.clear();
            }

            let mut safe_cursor = cursor.min(sql.len());
            while safe_cursor > 0 && !sql.is_char_boundary(safe_cursor) {
                safe_cursor -= 1;
            }
            let prefix_src = if safe_cursor == 0 && !sql.is_empty() {
                sql.as_str()
            } else {
                &sql[..safe_cursor]
            };
            let prefix = trailing_identifier(prefix_src);
            self.completions = compute_sql_completions(prefix_src, cat, &self.known_columns, &prefix);

            // Queue metadata column fetch for referenced tables (so COL + 4-tier JOIN inference work live)
            for tbl in &referenced {
                let low = tbl.to_ascii_lowercase();
                if self.loaded_column_tables.contains(&low)
                    || self.pending_column_tables.contains(&low)
                {
                    continue;
                }
                let known_in_cat = cat.is_none_or(|c| {
                    c.tables.is_empty()
                        && c.views.is_empty()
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

        if !tables_to_fetch.is_empty() {
            let conn_id = self.connection_id;
            let schema = self.execution_schema.clone();
            let engine = self.engine.clone();
            for tbl in tables_to_fetch {
                let low = tbl.to_ascii_lowercase();
                self.pending_column_tables.insert(low.clone());
                let eng = engine.clone();
                let sc = schema.clone();
                let expected_schema = schema.clone();
                cx.spawn(async move |this, cx| {
                    let tbl_req = tbl.clone();
                    let outcome = tokio::runtime::Handle::current()
                        .spawn(async move {
                            eng.metadata
                                .object_detail(conn_id, sc.as_deref(), &tbl_req)
                                .await
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.pending_column_tables.remove(&low);
                        // Ignore stale responses if tab schema changed in-flight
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
                            this.loaded_column_tables.insert(low.clone());
                            this.known_columns_map.insert(low, (detail.name, cols));
                            let cur_sql = this.editor_state.read(cx).value().to_string();
                            let refs = extract_referenced_tables(&cur_sql);
                            this.rebuild_known_columns_order(&refs);
                            let state = this.app_state.read(cx);
                            let cat = state.catalogs.get(&this.connection_id);
                            let prefix = trailing_identifier(&cur_sql);
                            this.completions =
                                compute_sql_completions(&cur_sql, cat, &this.known_columns, &prefix);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub fn goto_definition_under_cursor(&self, cx: &mut Context<Self>) -> bool {
        let sql = self.selected_or_all_sql(cx);
        let ident = trailing_identifier(&sql);
        if ident.is_empty() {
            return false;
        }
        let target = {
            let state = self.app_state.read(cx);
            state.catalogs.get(&self.connection_id).and_then(|cat| {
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
}

impl Render for SqlEditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let delimiter_label = self.delimiter.clone().unwrap_or_else(|| "自动".to_string());
        let entity_for_delim = cx.entity().clone();

        let footer_bar = div()
            .w_full()
            .px(px(8.0))
            .py(px(3.0))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children((!self.diagnostics.is_empty()).then(|| {
                        let first = &self.diagnostics[0];
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.warning))
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(12.0))
                                    .text_color(ThemeTokens::color(tokens.warning)),
                            )
                            .child(format!(
                                "未知对象: {} (共 {} 处)",
                                first.name,
                                self.diagnostics.len()
                            ))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("sql-ed-completions-toggle")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Sparkles)
                            .label(if self.show_completions {
                                "隐藏补全"
                            } else {
                                "智能补全"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_completions = !this.show_completions;
                                this.recompute_intelligence(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("sql-ed-goto-def")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ExternalLink)
                            .label("跳转定义")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.goto_definition_under_cursor(cx);
                            })),
                    )
                    .child(
                        Button::new("sql-ed-delim")
                            .ghost()
                            .xsmall()
                            .label(format!("分隔符: {delimiter_label}"))
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                let opts: [(&str, Option<&str>); 4] = [
                                    ("自动识别", None),
                                    ("分号 (;)", Some(";")),
                                    ("T-SQL (GO)", Some("GO")),
                                    ("PL/SQL (/)", Some("/")),
                                ];
                                let mut m = menu.min_w(px(140.0));
                                for (lbl, val) in opts {
                                    let ent = entity_for_delim.clone();
                                    let v = val.map(ToString::to_string);
                                    m = m.item(PopupMenuItem::new(lbl).on_click(move |_, _, cx| {
                                        ent.update(cx, |this, cx| {
                                            this.delimiter = v.clone();
                                            cx.notify();
                                        });
                                    }));
                                }
                                m
                            }),
                    ),
            );

        let completion_strip = (self.show_completions && !self.completions.is_empty()).then(|| {
            div()
                .w_full()
                .px(px(8.0))
                .py(px(4.0))
                .bg(ThemeTokens::color(tokens.surface_raised))
                .border_t_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .children(self.completions.iter().enumerate().map(|(ix, item)| {
                    let comp_item = item.clone();
                    let hover_bg = ThemeTokens::color(tokens.surface_hover);
                    div()
                        .id(SharedString::from(format!("sql-comp-{ix}")))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(ThemeTokens::radius_sm())
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.accept_completion(&comp_item, window, cx);
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.primary))
                                .child(item.kind),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(item.label.clone()),
                        )
                }))
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(Editor::new(&self.editor_state).h_full().bordered(false)),
            )
            .children(completion_strip)
            .child(footer_bar)
    }
}
