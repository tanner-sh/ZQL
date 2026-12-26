use crate::{
    i18n::{
        CommonMsg, QueryBuilderMsg,
        query_builder::{format_filter_section_title, format_sort_section_title},
    },
    style::clause_section_header,
};
use gpui_kit::{
    Anchor, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, IndexPath,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    div, px,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;
use zql_core::{
    ColumnInfo, FilterLogic, FilterOperator, SortDirection, TableFilterRule, TableQuery,
    TableSortRule,
    i18n::{Locale, current_locale},
};
use zql_ui_shell::{
    AppState, DRAWER_FORM_WIDTH, DrawerShell, DropdownOption, DropdownSelect, DropdownTone,
    FONT_SM, FONT_XS, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WorkbenchEvent,
    active_mono_font, form_cell, form_row, tinted_badge, zql_icon_button, zql_tool_button,
};

/// Canonical 5-clause semantic accent categories for visual query builders
/// (`SELECT` cobalt, `JOIN` cyan-teal, `WHERE` amber-orange, `GROUP BY` violet, `ORDER BY` emerald).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryClauseKind {
    Select,
    Join,
    Where,
    GroupBy,
    OrderBy,
}

impl QueryClauseKind {
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Join => "JOIN",
            Self::Where => "WHERE",
            Self::GroupBy => "GROUP BY",
            Self::OrderBy => "ORDER BY",
        }
    }

    pub const fn accent(self, tokens: &ThemeTokens) -> u32 {
        match self {
            Self::Select => tokens.code_keyword,
            Self::Join => tokens.object_matview,
            Self::Where => tokens.object_trigger,
            Self::GroupBy => tokens.object_routine,
            Self::OrderBy => tokens.object_sequence,
        }
    }
}

/// Return `true` only for canonical finite decimal/integer numbers without leading zeros
/// (so zip/code strings like `"00123"` and special float tokens `"NaN"`/`"inf"`/`"-inf"`
/// are properly single-quoted in SQL previews — P2-12).
fn is_unquoted_preview_number(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    let body = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if body.is_empty() {
        return false;
    }
    let (int_part, frac_part) = match body.split_once('.') {
        Some((a, b)) => {
            if b.is_empty() || !b.bytes().all(|c| c.is_ascii_digit()) {
                return false;
            }
            (a, Some(b))
        }
        None => (body, None),
    };
    if int_part.is_empty() || !int_part.bytes().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if int_part.len() > 1 && int_part.starts_with('0') {
        return false;
    }
    let _ = frac_part;
    trimmed.parse::<f64>().is_ok_and(|f| f.is_finite())
}

fn is_column_type_explicitly_textual(col_type: Option<&str>) -> bool {
    let Some(ty) = col_type else {
        return false;
    };
    let up = ty.trim().to_ascii_uppercase();
    let base = up.split('(').next().unwrap_or(&up).trim();
    base.contains("CHAR")
        || base.contains("TEXT")
        || base.contains("CLOB")
        || base.contains("STRING")
        || base == "UUID"
        || base == "JSON"
        || base == "JSONB"
        || base == "XML"
}

fn quote_sql_preview_literal_for_type(raw: &str, col_type: Option<&str>) -> String {
    if is_column_type_explicitly_textual(col_type) {
        format!("'{}'", raw.replace('\'', "''"))
    } else {
        quote_sql_preview_literal(raw)
    }
}

pub fn quote_sql_preview_literal(raw: &str) -> String {
    let trimmed = raw.trim();
    if is_unquoted_preview_number(trimmed) {
        trimmed.to_string()
    } else {
        format!("'{}'", raw.replace('\'', "''"))
    }
}

/// Format a single `TableFilterRule` into a readable SQL predicate preview fragment,
/// optionally consulting column metadata so textual columns are always quoted.
pub fn format_filter_rule_sql_with_type(rule: &TableFilterRule, col_type: Option<&str>) -> String {
    let col = rule.column.trim();
    if col.is_empty() {
        return String::new();
    }
    let val = rule.value.as_deref().unwrap_or("");
    match rule.operator {
        FilterOperator::Eq => {
            format!(
                "{col} = {}",
                quote_sql_preview_literal_for_type(val, col_type)
            )
        }
        FilterOperator::Ne => {
            format!(
                "{col} != {}",
                quote_sql_preview_literal_for_type(val, col_type)
            )
        }
        FilterOperator::Contains => format!("{col} LIKE '%{}%'", val.replace('\'', "''")),
        FilterOperator::NotContains => format!("{col} NOT LIKE '%{}%'", val.replace('\'', "''")),
        FilterOperator::StartsWith => format!("{col} LIKE '{}%'", val.replace('\'', "''")),
        FilterOperator::EndsWith => format!("{col} LIKE '%{}'", val.replace('\'', "''")),
        FilterOperator::Gt => {
            format!(
                "{col} > {}",
                quote_sql_preview_literal_for_type(val, col_type)
            )
        }
        FilterOperator::Gte => {
            format!(
                "{col} >= {}",
                quote_sql_preview_literal_for_type(val, col_type)
            )
        }
        FilterOperator::Lt => {
            format!(
                "{col} < {}",
                quote_sql_preview_literal_for_type(val, col_type)
            )
        }
        FilterOperator::Lte => {
            format!(
                "{col} <= {}",
                quote_sql_preview_literal_for_type(val, col_type)
            )
        }
        FilterOperator::Between => {
            let second = rule.second_value.as_deref().unwrap_or("");
            format!(
                "{col} BETWEEN {} AND {}",
                quote_sql_preview_literal_for_type(val, col_type),
                quote_sql_preview_literal_for_type(second, col_type)
            )
        }
        FilterOperator::In => {
            let items = rule
                .values
                .iter()
                .map(|v| quote_sql_preview_literal_for_type(v, col_type))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{col} IN ({items})")
        }
        FilterOperator::IsNull => format!("{col} IS NULL"),
        FilterOperator::IsNotNull => format!("{col} IS NOT NULL"),
    }
}

/// Format a single `TableFilterRule` into a readable SQL predicate preview fragment.
pub fn format_filter_rule_sql(rule: &TableFilterRule) -> String {
    format_filter_rule_sql_with_type(rule, None)
}

/// Build a live SQL `WHERE ... ORDER BY ...` clause preview string using optional column types.
pub fn format_query_sql_preview_with_types(
    query: &TableQuery,
    col_types: &HashMap<String, String>,
) -> String {
    let predicates: Vec<String> = query
        .filters
        .iter()
        .map(|rule| {
            let ty = col_types
                .get(&rule.column.to_ascii_lowercase())
                .map(String::as_str);
            format_filter_rule_sql_with_type(rule, ty)
        })
        .filter(|s| !s.is_empty())
        .collect();
    let joiner = match query.filter_logic {
        FilterLogic::And => " AND ",
        FilterLogic::Or => " OR ",
    };

    let mut lines = Vec::new();
    if !predicates.is_empty() {
        lines.push(format!("WHERE {}", predicates.join(joiner)));
    }
    let sorts: Vec<String> = query
        .sorts
        .iter()
        .filter(|s| !s.column.trim().is_empty())
        .map(|s| {
            let dir = match s.direction {
                SortDirection::Asc => "ASC",
                SortDirection::Desc => "DESC",
            };
            format!("{} {dir}", s.column.trim())
        })
        .collect();
    if !sorts.is_empty() {
        lines.push(format!("ORDER BY {}", sorts.join(", ")));
    }
    lines.join("\n")
}

/// Build a live SQL `WHERE ... ORDER BY ...` clause preview string from `TableQuery`.
pub fn format_query_sql_preview(query: &TableQuery) -> String {
    format_query_sql_preview_with_types(query, &HashMap::new())
}

/// All 14 `FilterOperator` variants in ZQL UI display order.
pub const ALL_FILTER_OPERATORS: &[FilterOperator] = &[
    FilterOperator::Eq,
    FilterOperator::Ne,
    FilterOperator::Contains,
    FilterOperator::NotContains,
    FilterOperator::StartsWith,
    FilterOperator::EndsWith,
    FilterOperator::Gt,
    FilterOperator::Gte,
    FilterOperator::Lt,
    FilterOperator::Lte,
    FilterOperator::Between,
    FilterOperator::In,
    FilterOperator::IsNull,
    FilterOperator::IsNotNull,
];

/// Localized label for each of the 14 filter operators in an explicit [`Locale`].
pub fn filter_operator_label_for(op: FilterOperator, locale: Locale) -> &'static str {
    match op {
        FilterOperator::Eq => QueryBuilderMsg::OpEq.get(locale),
        FilterOperator::Ne => QueryBuilderMsg::OpNe.get(locale),
        FilterOperator::Contains => QueryBuilderMsg::OpContains.get(locale),
        FilterOperator::NotContains => QueryBuilderMsg::OpNotContains.get(locale),
        FilterOperator::StartsWith => QueryBuilderMsg::OpStartsWith.get(locale),
        FilterOperator::EndsWith => QueryBuilderMsg::OpEndsWith.get(locale),
        FilterOperator::Gt => QueryBuilderMsg::OpGt.get(locale),
        FilterOperator::Gte => QueryBuilderMsg::OpGte.get(locale),
        FilterOperator::Lt => QueryBuilderMsg::OpLt.get(locale),
        FilterOperator::Lte => QueryBuilderMsg::OpLte.get(locale),
        FilterOperator::Between => QueryBuilderMsg::OpBetween.get(locale),
        FilterOperator::In => QueryBuilderMsg::OpIn.get(locale),
        FilterOperator::IsNull => QueryBuilderMsg::OpIsNull.get(locale),
        FilterOperator::IsNotNull => QueryBuilderMsg::OpIsNotNull.get(locale),
    }
}

/// Localized label for each of the 14 filter operators using [`current_locale`].
pub fn filter_operator_label(op: FilterOperator) -> &'static str {
    filter_operator_label_for(op, current_locale())
}

/// Number of value inputs required for a given operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterValueArity {
    None,
    Single,
    Between,
    List,
}

pub fn filter_operator_arity(op: FilterOperator) -> FilterValueArity {
    match op {
        FilterOperator::IsNull | FilterOperator::IsNotNull => FilterValueArity::None,
        FilterOperator::Between => FilterValueArity::Between,
        FilterOperator::In => FilterValueArity::List,
        _ => FilterValueArity::Single,
    }
}

/// Parse a comma-separated list of values for `FilterOperator::In`.
pub fn parse_in_values(raw: &str) -> Vec<String> {
    raw.split([',', '\u{FF0C}', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ColumnSelectItem {
    name: String,
}

impl SearchableListItem for ColumnSelectItem {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.name.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.name
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FilterOpSelectItem {
    operator: FilterOperator,
    locale: Locale,
}

impl FilterOpSelectItem {
    fn all_for(locale: Locale) -> Vec<Self> {
        ALL_FILTER_OPERATORS
            .iter()
            .copied()
            .map(|operator| Self { operator, locale })
            .collect()
    }

    #[cfg(test)]
    fn all() -> Vec<Self> {
        Self::all_for(current_locale())
    }

    fn index_of(operator: FilterOperator) -> usize {
        ALL_FILTER_OPERATORS
            .iter()
            .position(|&op| op == operator)
            .unwrap_or(0)
    }
}

impl SearchableListItem for FilterOpSelectItem {
    type Value = FilterOperator;

    fn title(&self) -> SharedString {
        SharedString::from(filter_operator_label_for(self.operator, self.locale))
    }

    fn value(&self) -> &Self::Value {
        &self.operator
    }
}

fn build_column_items(
    columns: &[String],
    selected: &str,
) -> (Vec<ColumnSelectItem>, Option<IndexPath>) {
    let mut items: Vec<ColumnSelectItem> = columns
        .iter()
        .cloned()
        .map(|name| ColumnSelectItem { name })
        .collect();
    if !selected.is_empty() && !items.iter().any(|c| c.name == selected) {
        items.insert(
            0,
            ColumnSelectItem {
                name: selected.to_string(),
            },
        );
    }
    let idx = items
        .iter()
        .position(|c| c.name == selected)
        .map(IndexPath::new);
    (items, idx)
}

struct DraftFilterRow {
    id: usize,
    column: String,
    operator: FilterOperator,
    col_select: Entity<SelectState<SearchableVec<ColumnSelectItem>>>,
    op_select: Entity<SelectState<SearchableVec<FilterOpSelectItem>>>,
    value_input: Entity<InputState>,
    second_value_input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

struct DraftSortRow {
    id: usize,
    column: String,
    direction: SortDirection,
    col_select: Entity<SelectState<SearchableVec<ColumnSelectItem>>>,
    _sub: Subscription,
}

/// Callback invoked when the user applies a query from `TableQueryBuilderDrawer`.
pub type OnApplyQuery = Arc<dyn Fn(TableQuery, &mut Window, &mut gpui_kit::App) + 'static>;
/// Callback invoked when the drawer requests to close.
pub type OnCloseDrawer = Arc<dyn Fn(&mut Window, &mut gpui_kit::App) + 'static>;

/// 480px slide-over query builder drawer supporting `AND`/`OR` logic, all 14 `FilterOperator`s,
/// and multi-column `ASC`/`DESC` sorting.
pub struct TableQueryBuilderDrawer {
    app_state: Entity<AppState>,
    instance_id: String,
    focus_handle: Option<FocusHandle>,
    was_open: bool,
    open: bool,
    columns: Vec<String>,
    column_types: HashMap<String, String>,
    filter_logic: FilterLogic,
    filters: Vec<DraftFilterRow>,
    sorts: Vec<DraftSortRow>,
    next_row_id: usize,
    on_apply: Option<OnApplyQuery>,
    on_close: Option<OnCloseDrawer>,
    _app_state_sub: Option<Subscription>,
    _lang_sub: Option<Subscription>,
}

impl TableQueryBuilderDrawer {
    pub fn new(app_state: Entity<AppState>) -> Self {
        Self {
            app_state,
            instance_id: Uuid::new_v4().simple().to_string(),
            focus_handle: None,
            was_open: false,
            open: false,
            columns: Vec::new(),
            column_types: HashMap::new(),
            filter_logic: FilterLogic::And,
            filters: Vec::new(),
            sorts: Vec::new(),
            next_row_id: 1,
            on_apply: None,
            on_close: None,
            _app_state_sub: None,
            _lang_sub: None,
        }
    }

    fn sync_local_modal_guard(&self, cx: &mut Context<Self>) {
        let key = format!("table-qb:{}", self.instance_id);
        let active = self.open;
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    pub(crate) fn clear_local_modal_guard(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.sync_local_modal_guard(cx);
    }

    pub(crate) fn ensure_app_state_observed(&mut self, cx: &mut Context<Self>) {
        if self._app_state_sub.is_none() {
            self._app_state_sub = Some(cx.observe(&self.app_state, |_, _, cx| cx.notify()));
        }
    }

    fn ensure_lang_subscribed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self._lang_sub.is_none() {
            self._lang_sub = Some(cx.subscribe_in(
                &self.app_state,
                window,
                |this, _, ev: &WorkbenchEvent, window, cx| {
                    if let WorkbenchEvent::LanguageChanged(locale) = ev {
                        this.refresh_input_placeholders(*locale, window, cx);
                        cx.notify();
                    }
                },
            ));
        }
    }

    fn refresh_input_placeholders(
        &self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for row in &self.filters {
            let op = row.operator;
            row.op_select.update(cx, |sel, cx| {
                sel.set_items(
                    SearchableVec::new(FilterOpSelectItem::all_for(locale)),
                    window,
                    cx,
                );
                sel.set_selected_value(&op, window, cx);
            });
            row.value_input.update(cx, |inp, cx| {
                inp.set_placeholder(
                    QueryBuilderMsg::FilterValuePlaceholder.get(locale),
                    window,
                    cx,
                );
            });
            row.second_value_input.update(cx, |inp, cx| {
                inp.set_placeholder(
                    QueryBuilderMsg::FilterSecondValuePlaceholder.get(locale),
                    window,
                    cx,
                );
            });
        }
    }

    pub fn set_callbacks(&mut self, on_apply: OnApplyQuery, on_close: OnCloseDrawer) {
        self.on_apply = Some(on_apply);
        self.on_close = Some(on_close);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open_with(
        &mut self,
        columns: &[ColumnInfo],
        query: &TableQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_app_state_observed(cx);
        self.ensure_lang_subscribed(window, cx);
        let locale = self.app_state.read(cx).locale();
        self.columns = columns.iter().map(|c| c.name.clone()).collect();
        self.column_types = columns
            .iter()
            .map(|c| (c.name.to_ascii_lowercase(), c.type_name.clone()))
            .collect();
        self.filter_logic = query.filter_logic;
        self.filters.clear();
        self.sorts.clear();

        for rule in &query.filters {
            let id = self.alloc_id();
            let initial_val = if rule.operator == FilterOperator::In && !rule.values.is_empty() {
                rule.values.join(", ")
            } else {
                rule.value.clone().unwrap_or_default()
            };
            let initial_second = rule.second_value.clone().unwrap_or_default();
            let row = self.make_filter_row(
                id,
                rule.column.clone(),
                rule.operator,
                initial_val,
                initial_second,
                locale,
                window,
                cx,
            );
            self.filters.push(row);
        }

        for sort in &query.sorts {
            let id = self.alloc_id();
            let row = self.make_sort_row(id, sort.column.clone(), sort.direction, window, cx);
            self.sorts.push(row);
        }

        self.open = true;
        self.sync_local_modal_guard(cx);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.sync_local_modal_guard(cx);
        if let Some(cb) = self.on_close.clone() {
            cb(window, cx);
        }
        cx.notify();
    }

    fn alloc_id(&mut self) -> usize {
        let id = self.next_row_id;
        self.next_row_id += 1;
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn make_filter_row(
        &self,
        id: usize,
        column: String,
        operator: FilterOperator,
        initial_val: String,
        initial_second: String,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DraftFilterRow {
        let (col_items, col_idx) = build_column_items(&self.columns, &column);
        let searchable = col_items.len() > 8;
        let col_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(col_items), col_idx, window, cx)
                .searchable(searchable)
        });
        let op_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(FilterOpSelectItem::all_for(locale)),
                Some(IndexPath::new(FilterOpSelectItem::index_of(operator))),
                window,
                cx,
            )
        });
        let sub_col = cx.subscribe_in(
            &col_select,
            window,
            move |this, _, ev: &SelectEvent<SearchableVec<ColumnSelectItem>>, _, cx| {
                let SelectEvent::Confirm(Some(col_name)) = ev else {
                    return;
                };
                if let Some(r) = this.filters.iter_mut().find(|r| r.id == id) {
                    r.column = col_name.clone();
                    cx.notify();
                }
            },
        );
        let sub_op = cx.subscribe_in(
            &op_select,
            window,
            move |this, _, ev: &SelectEvent<SearchableVec<FilterOpSelectItem>>, _, cx| {
                let SelectEvent::Confirm(Some(op)) = ev else {
                    return;
                };
                if let Some(r) = this.filters.iter_mut().find(|r| r.id == id) {
                    r.operator = *op;
                    cx.notify();
                }
            },
        );
        let value_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder(QueryBuilderMsg::FilterValuePlaceholder.get(locale));
            if !initial_val.is_empty() {
                st = st.default_value(initial_val);
            }
            st
        });
        let second_value_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder(QueryBuilderMsg::FilterSecondValuePlaceholder.get(locale));
            if !initial_second.is_empty() {
                st = st.default_value(initial_second);
            }
            st
        });
        // P2-12: Live-refresh SQL preview as the user types in filter value inputs.
        let sub_val = cx.subscribe_in(&value_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_val2 = cx.subscribe_in(
            &second_value_input,
            window,
            |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        DraftFilterRow {
            id,
            column,
            operator,
            col_select,
            op_select,
            value_input,
            second_value_input,
            _subs: vec![sub_col, sub_op, sub_val, sub_val2],
        }
    }

    fn make_sort_row(
        &self,
        id: usize,
        column: String,
        direction: SortDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DraftSortRow {
        let (col_items, col_idx) = build_column_items(&self.columns, &column);
        let searchable = col_items.len() > 8;
        let col_select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(col_items), col_idx, window, cx)
                .searchable(searchable)
        });
        let sub_col = cx.subscribe_in(
            &col_select,
            window,
            move |this, _, ev: &SelectEvent<SearchableVec<ColumnSelectItem>>, _, cx| {
                let SelectEvent::Confirm(Some(col_name)) = ev else {
                    return;
                };
                if let Some(s) = this.sorts.iter_mut().find(|s| s.id == id) {
                    s.column = col_name.clone();
                    cx.notify();
                }
            },
        );
        DraftSortRow {
            id,
            column,
            direction,
            col_select,
            _sub: sub_col,
        }
    }

    fn add_filter_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let default_col = self.columns.first().cloned().unwrap_or_default();
        let id = self.alloc_id();
        let row = self.make_filter_row(
            id,
            default_col,
            FilterOperator::Eq,
            String::new(),
            String::new(),
            locale,
            window,
            cx,
        );
        self.filters.push(row);
        cx.notify();
    }

    fn remove_filter_rule(&mut self, id: usize, cx: &mut Context<Self>) {
        self.filters.retain(|r| r.id != id);
        cx.notify();
    }

    fn add_sort_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_col = self
            .columns
            .iter()
            .find(|c| !self.sorts.iter().any(|s| &s.column == *c))
            .or_else(|| self.columns.first())
            .cloned()
            .unwrap_or_default();
        let id = self.alloc_id();
        let row = self.make_sort_row(id, default_col, SortDirection::Asc, window, cx);
        self.sorts.push(row);
        cx.notify();
    }

    fn remove_sort_rule(&mut self, id: usize, cx: &mut Context<Self>) {
        self.sorts.retain(|s| s.id != id);
        cx.notify();
    }

    fn move_sort_rule(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        let target = idx as isize + delta;
        if target >= 0 && (target as usize) < self.sorts.len() {
            self.sorts.swap(idx, target as usize);
            cx.notify();
        }
    }

    fn reset_all(&mut self, cx: &mut Context<Self>) {
        self.filter_logic = FilterLogic::And;
        self.filters.clear();
        self.sorts.clear();
        cx.notify();
    }

    /// Build the normalized `TableQuery` from current UI inputs.
    pub fn build_query(&self, cx: &gpui_kit::App) -> TableQuery {
        let mut filters = Vec::new();
        for row in &self.filters {
            if row.column.trim().is_empty() {
                continue;
            }
            let raw_val = row.value_input.read(cx).value().to_string();
            let raw_second = row.second_value_input.read(cx).value().to_string();
            let rule = match filter_operator_arity(row.operator) {
                FilterValueArity::None => TableFilterRule {
                    column: row.column.clone(),
                    operator: row.operator,
                    value: None,
                    second_value: None,
                    values: Vec::new(),
                },
                FilterValueArity::Single => TableFilterRule {
                    column: row.column.clone(),
                    operator: row.operator,
                    value: Some(raw_val),
                    second_value: None,
                    values: Vec::new(),
                },
                FilterValueArity::Between => TableFilterRule {
                    column: row.column.clone(),
                    operator: row.operator,
                    value: Some(raw_val),
                    second_value: Some(raw_second),
                    values: Vec::new(),
                },
                FilterValueArity::List => TableFilterRule {
                    column: row.column.clone(),
                    operator: row.operator,
                    value: None,
                    second_value: None,
                    values: parse_in_values(&raw_val),
                },
            };
            filters.push(rule);
        }

        let sorts = self
            .sorts
            .iter()
            .filter(|s| !s.column.trim().is_empty())
            .map(|s| TableSortRule {
                column: s.column.clone(),
                direction: s.direction,
            })
            .collect();

        TableQuery {
            filters,
            sorts,
            filter_logic: self.filter_logic,
        }
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.build_query(cx);
        self.open = false;
        self.sync_local_modal_guard(cx);
        if let Some(cb) = self.on_apply.clone() {
            cb(query, window, cx);
        }
        cx.notify();
    }
}

impl Render for TableQueryBuilderDrawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            self.was_open = false;
            return div().into_any_element();
        }
        let fh = self
            .focus_handle
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if !self.was_open {
            self.was_open = true;
            window.focus(&fh, cx);
        }
        self.ensure_lang_subscribed(window, cx);
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let weak_and = cx.weak_entity();
        let weak_or = cx.weak_entity();

        // Filter logic selector (AND / OR) — compact 24px dropdown anchored right for narrow drawer
        let is_and = self.filter_logic == FilterLogic::And;
        let logic_accent = if is_and {
            tokens.code_keyword
        } else {
            tokens.warning
        };
        let logic_toggle = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(QueryBuilderMsg::LogicLabel.get(locale))
                    .child(tinted_badge(
                        if is_and {
                            QueryBuilderMsg::LogicAndBadge.get(locale)
                        } else {
                            QueryBuilderMsg::LogicOrBadge.get(locale)
                        },
                        logic_accent,
                        &tokens,
                    )),
            )
            .child(
                div().flex_shrink_0().child(
                    DropdownSelect::new("qb-logic-select")
                        .sm()
                        .anchor(Anchor::TopRight)
                        .locale(locale)
                        .item(
                            DropdownOption::new(
                                "qb-logic-and",
                                QueryBuilderMsg::LogicAndOption.get(locale),
                            )
                            .selected(is_and)
                            .tone(DropdownTone::Tinted(tokens.code_keyword))
                            .on_select(move |_, cx| {
                                let _ = weak_and.update(cx, |this, cx| {
                                    this.filter_logic = FilterLogic::And;
                                    cx.notify();
                                });
                            }),
                        )
                        .item(
                            DropdownOption::new(
                                "qb-logic-or",
                                QueryBuilderMsg::LogicOrOption.get(locale),
                            )
                            .selected(!is_and)
                            .tone(DropdownTone::Tinted(tokens.warning))
                            .on_select(move |_, cx| {
                                let _ = weak_or.update(cx, |this, cx| {
                                    this.filter_logic = FilterLogic::Or;
                                    cx.notify();
                                });
                            }),
                        ),
                ),
            );

        // Filter rows (2-column CONTROL_MD Select controls + CONTROL_MD value inputs, hairline-separated)
        let filter_len = self.filters.len();
        let filter_cards = self.filters.iter().enumerate().map(|(idx, row)| {
            let row_id = row.id;
            let arity = filter_operator_arity(row.operator);

            let mut card = div()
                .py(px(SPACE_MD))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .flex_col()
                .gap(px(SPACE_SM));

            if idx > 0 {
                card = card.child(div().flex().items_center().gap(px(SPACE_XS)).child(
                    tinted_badge(if is_and { "AND" } else { "OR" }, logic_accent, &tokens),
                ));
            }

            card = card.child(
                form_row()
                    .items_center()
                    .child(
                        form_cell().child(
                            Select::new(&row.col_select)
                                .id(("qb-fcol", row_id))
                                .placeholder(QueryBuilderMsg::SelectColumn.get(locale))
                                .menu_width(px(220.0))
                                .menu_max_h(px(260.0)),
                        ),
                    )
                    .child(
                        form_cell().child(
                            Select::new(&row.op_select)
                                .id(("qb-fop", row_id))
                                .placeholder(QueryBuilderMsg::SelectOperator.get(locale))
                                .menu_width(px(240.0))
                                .menu_max_h(px(320.0)),
                        ),
                    )
                    .child(
                        zql_icon_button(("qb-fdel", row_id), IconName::Trash)
                            .tooltip(QueryBuilderMsg::RemoveFilterTooltip.get(locale))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_filter_rule(row_id, cx);
                            })),
                    ),
            );

            match arity {
                FilterValueArity::None => {
                    card = card.child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(QueryBuilderMsg::NoValueRequired.get(locale)),
                    );
                }
                FilterValueArity::Single => {
                    card = card.child(Input::new(&row.value_input));
                }
                FilterValueArity::Between => {
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(div().flex_1().min_w_0().child(Input::new(&row.value_input)))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(QueryBuilderMsg::BetweenTo.get(locale)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&row.second_value_input)),
                            ),
                    );
                }
                FilterValueArity::List => {
                    card = card.child(Input::new(&row.value_input)).child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(QueryBuilderMsg::InValuesHint.get(locale)),
                    );
                }
            }
            card
        });

        // Sort rows (unified CONTROL_MD Select + CONTROL_MD ASC/DESC DropdownSelect — equal 32px height)
        let sort_count = self.sorts.len();
        let sort_cards = self.sorts.iter().enumerate().map(|(idx, sort)| {
            let row_id = sort.id;
            let is_asc = sort.direction == SortDirection::Asc;
            let weak_asc = cx.weak_entity();
            let weak_desc = cx.weak_entity();

            div()
                .py(px(SPACE_MD))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(tinted_badge(
                            format!("#{}", idx + 1),
                            QueryClauseKind::OrderBy.accent(&tokens),
                            &tokens,
                        ))
                        .child(
                            div().flex_1().min_w_0().child(
                                Select::new(&sort.col_select)
                                    .id(("qb-scol", row_id))
                                    .placeholder(QueryBuilderMsg::SelectSortColumn.get(locale))
                                    .menu_width(px(220.0))
                                    .menu_max_h(px(260.0)),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            div().w(px(108.0)).flex_shrink_0().child(
                                DropdownSelect::new(("qb-sdir-select", row_id))
                                    .md()
                                    .full_width()
                                    .anchor(Anchor::TopRight)
                                    .locale(locale)
                                    .item(
                                        DropdownOption::new("qb-sdir-asc", "↑ ASC")
                                            .selected(is_asc)
                                            .tone(DropdownTone::Tinted(tokens.primary))
                                            .on_select(move |_, cx| {
                                                let _ = weak_asc.update(cx, |this, cx| {
                                                    if let Some(s) = this
                                                        .sorts
                                                        .iter_mut()
                                                        .find(|s| s.id == row_id)
                                                    {
                                                        s.direction = SortDirection::Asc;
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    )
                                    .item(
                                        DropdownOption::new("qb-sdir-desc", "↓ DESC")
                                            .selected(!is_asc)
                                            .tone(DropdownTone::Tinted(tokens.object_routine))
                                            .on_select(move |_, cx| {
                                                let _ = weak_desc.update(cx, |this, cx| {
                                                    if let Some(s) = this
                                                        .sorts
                                                        .iter_mut()
                                                        .find(|s| s.id == row_id)
                                                    {
                                                        s.direction = SortDirection::Desc;
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    ),
                            ),
                        )
                        .child(
                            zql_icon_button(("qb-sup", row_id), IconName::ChevronUp)
                                .tooltip(QueryBuilderMsg::MoveSortUpTooltip.get(locale))
                                .disabled(idx == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_sort_rule(idx, -1, cx);
                                })),
                        )
                        .child(
                            zql_icon_button(("qb-sdown", row_id), IconName::ChevronDown)
                                .tooltip(QueryBuilderMsg::MoveSortDownTooltip.get(locale))
                                .disabled(idx + 1 >= sort_count)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_sort_rule(idx, 1, cx);
                                })),
                        )
                        .child(
                            zql_icon_button(("qb-sdel", row_id), IconName::Trash)
                                .tooltip(QueryBuilderMsg::RemoveSortTooltip.get(locale))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_sort_rule(row_id, cx);
                                })),
                        ),
                )
        });

        let filter_empty_hint = self.filters.is_empty().then(|| {
            div()
                .py(px(SPACE_SM))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(QueryBuilderMsg::EmptyFiltersHint.get(locale))
        });
        let sort_empty_hint = self.sorts.is_empty().then(|| {
            div()
                .py(px(SPACE_SM))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(QueryBuilderMsg::EmptySortsHint.get(locale))
        });

        let draft_query = self.build_query(cx);
        let sql_preview = format_query_sql_preview_with_types(&draft_query, &self.column_types);
        let has_sql_preview = !sql_preview.is_empty();
        let sql_for_copy = sql_preview.clone();
        let filter_list_el = if filter_len >= 2 {
            div()
                .pl(px(SPACE_MD))
                .border_l_2()
                .border_color(ThemeTokens::color_alpha(logic_accent, 0.55))
                .flex()
                .flex_col()
                .children(filter_cards)
        } else {
            div().flex().flex_col().children(filter_cards)
        };

        let preview_rail_color = if has_sql_preview {
            tokens.code_keyword
        } else {
            tokens.border_strong
        };
        let sql_preview_well = div()
            .relative()
            .flex_shrink_0()
            .mx(px(SPACE_XL))
            .mb(px(SPACE_MD))
            .pl(px(2.0))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_inset))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(ThemeTokens::color(preview_rail_color)),
            )
            .child(
                div()
                    .px(px(SPACE_MD))
                    .py(px(SPACE_XS))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(tinted_badge(
                                QueryBuilderMsg::SqlPreviewBadge.get(locale),
                                tokens.code_keyword,
                                &tokens,
                            ))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(QueryBuilderMsg::SqlPreviewLive.get(locale)),
                            ),
                    )
                    .child(
                        zql_tool_button(
                            "qb-copy-sql-preview",
                            IconName::Copy,
                            Some(CommonMsg::Copy.get(locale).into()),
                        )
                        .disabled(!has_sql_preview)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(sql_for_copy.clone()));
                        }),
                    ),
            )
            .child(
                div()
                    .id("qb-sql-preview-scroll")
                    .max_h(px(88.0))
                    .px(px(SPACE_MD))
                    .py(px(SPACE_SM))
                    .overflow_y_scrollbar()
                    .font_family(active_mono_font())
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(if has_sql_preview {
                        tokens.code_keyword
                    } else {
                        tokens.text_muted
                    }))
                    .child(if has_sql_preview {
                        sql_preview
                    } else {
                        QueryBuilderMsg::SqlPreviewEmptyComment
                            .get(locale)
                            .to_string()
                    }),
            );

        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("qb-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XL))
                            // Filter Section (WHERE clause semantic orange-amber accent)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_MD))
                                    .child(clause_section_header(
                                        QueryClauseKind::Where.keyword(),
                                        format_filter_section_title(self.filters.len(), locale),
                                        QueryClauseKind::Where.accent(&tokens),
                                        Some(
                                            zql_tool_button(
                                                "qb-add-filter",
                                                IconName::Plus,
                                                Some(
                                                    QueryBuilderMsg::BtnAddFilter
                                                        .get(locale)
                                                        .into(),
                                                ),
                                            )
                                            .disabled(self.columns.is_empty())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_filter_rule(window, cx);
                                            }))
                                            .into_any_element(),
                                        ),
                                        &tokens,
                                    ))
                                    .child(logic_toggle)
                                    .children(filter_empty_hint)
                                    .child(filter_list_el),
                            )
                            // Sort Section (ORDER BY clause semantic emerald accent)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_MD))
                                    .child(clause_section_header(
                                        QueryClauseKind::OrderBy.keyword(),
                                        format_sort_section_title(self.sorts.len(), locale),
                                        QueryClauseKind::OrderBy.accent(&tokens),
                                        Some(
                                            zql_tool_button(
                                                "qb-add-sort",
                                                IconName::Plus,
                                                Some(
                                                    QueryBuilderMsg::BtnAddSort.get(locale).into(),
                                                ),
                                            )
                                            .disabled(self.columns.is_empty())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_sort_rule(window, cx);
                                            }))
                                            .into_any_element(),
                                        ),
                                        &tokens,
                                    ))
                                    .children(sort_empty_hint)
                                    .child(div().flex().flex_col().children(sort_cards)),
                            ),
                    ),
            )
            .child(sql_preview_well);

        let footer_left = Button::new("qb-reset-btn")
            .ghost()
            .label(QueryBuilderMsg::BtnResetAll.get(locale))
            .on_click(cx.listener(|this, _, _, cx| {
                this.reset_all(cx);
            }))
            .into_any_element();

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("qb-cancel-btn")
                    .ghost()
                    .label(CommonMsg::Cancel.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close(window, cx);
                    })),
            )
            .child(
                Button::new("qb-apply-btn")
                    .primary()
                    .icon(IconName::Check)
                    .label(QueryBuilderMsg::BtnApplyQuery.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.apply(window, cx);
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        DrawerShell::new(
            "table-query-builder",
            IconName::ListFilter,
            QueryBuilderMsg::Title.get(locale),
        )
        .locale(locale)
        .width(DRAWER_FORM_WIDTH)
        .focus_handle(fh)
        .body(body)
        .footer(Some(footer_left), Some(footer_right))
        .on_close(Rc::new(move |window, cx| {
            let _ = weak_close.update(cx, |this, cx| this.close(window, cx));
        }))
        .render(window, &tokens)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_14_filter_operators_are_covered_with_arity_and_labels() {
        assert_eq!(ALL_FILTER_OPERATORS.len(), 14);
        assert_eq!(
            filter_operator_arity(FilterOperator::IsNull),
            FilterValueArity::None
        );
        assert_eq!(
            filter_operator_arity(FilterOperator::IsNotNull),
            FilterValueArity::None
        );
        assert_eq!(
            filter_operator_arity(FilterOperator::Between),
            FilterValueArity::Between
        );
        assert_eq!(
            filter_operator_arity(FilterOperator::In),
            FilterValueArity::List
        );
        assert_eq!(
            filter_operator_arity(FilterOperator::Contains),
            FilterValueArity::Single
        );
        for &op in ALL_FILTER_OPERATORS {
            assert!(!filter_operator_label(op).is_empty());
            for &loc in Locale::ALL {
                let lbl = filter_operator_label_for(op, loc);
                assert!(!lbl.is_empty());
                if loc == Locale::En {
                    assert!(!zql_core::i18n::contains_cjk(lbl), "CJK in En op: {lbl}");
                }
            }
        }
        let op_items = FilterOpSelectItem::all();
        assert_eq!(op_items.len(), ALL_FILTER_OPERATORS.len());
        for (i, &op) in ALL_FILTER_OPERATORS.iter().enumerate() {
            assert_eq!(FilterOpSelectItem::index_of(op), i);
            assert_eq!(op_items[i].value(), &op);
            assert_eq!(op_items[i].title().as_ref(), filter_operator_label(op));
        }
        for &loc in Locale::ALL {
            let localized = FilterOpSelectItem::all_for(loc);
            assert_eq!(localized.len(), ALL_FILTER_OPERATORS.len());
            for (i, &op) in ALL_FILTER_OPERATORS.iter().enumerate() {
                assert_eq!(
                    localized[i].title().as_ref(),
                    filter_operator_label_for(op, loc)
                );
            }
        }

        let cols = vec!["id".to_string(), "name".to_string()];
        let (items, idx) = build_column_items(&cols, "name");
        assert_eq!(items.len(), 2);
        assert_eq!(idx, Some(IndexPath::new(1)));

        // Preserves a custom/stale column name so existing rules never vanish on reopen
        let (items_custom, idx_custom) = build_column_items(&cols, "legacy_col");
        assert_eq!(items_custom.len(), 3);
        assert_eq!(idx_custom, Some(IndexPath::new(0)));
        assert_eq!(items_custom[0].value(), "legacy_col");
    }

    #[test]
    fn parse_in_values_splits_english_chinese_commas_and_newlines() {
        let vals = parse_in_values("1, 2，3\n 4 , ");
        assert_eq!(vals, vec!["1", "2", "3", "4"]);
    }

    #[test]
    fn formats_live_query_sql_preview_and_five_clause_accents() {
        let tokens = ThemeTokens::light();
        assert_ne!(
            QueryClauseKind::Where.accent(&tokens),
            QueryClauseKind::OrderBy.accent(&tokens)
        );
        assert_ne!(
            QueryClauseKind::Select.accent(&tokens),
            QueryClauseKind::Join.accent(&tokens)
        );
        assert_ne!(
            QueryClauseKind::GroupBy.accent(&tokens),
            QueryClauseKind::Where.accent(&tokens)
        );

        let q = TableQuery {
            filter_logic: FilterLogic::Or,
            filters: vec![
                TableFilterRule {
                    column: "status".into(),
                    operator: FilterOperator::Eq,
                    value: Some("active".into()),
                    second_value: None,
                    values: vec![],
                },
                TableFilterRule {
                    column: "amount".into(),
                    operator: FilterOperator::Gte,
                    value: Some("100".into()),
                    second_value: None,
                    values: vec![],
                },
            ],
            sorts: vec![TableSortRule {
                column: "created_at".into(),
                direction: SortDirection::Desc,
            }],
        };
        let sql = format_query_sql_preview(&q);
        assert_eq!(
            sql,
            "WHERE status = 'active' OR amount >= 100\nORDER BY created_at DESC"
        );
    }

    #[test]
    fn p2_12_quote_sql_preview_literal_quotes_leading_zeros_and_special_floats() {
        assert_eq!(quote_sql_preview_literal("00123"), "'00123'");
        assert_eq!(quote_sql_preview_literal("-007"), "'-007'");
        assert_eq!(quote_sql_preview_literal("01.5"), "'01.5'");
        assert_eq!(quote_sql_preview_literal("NaN"), "'NaN'");
        assert_eq!(quote_sql_preview_literal("inf"), "'inf'");
        assert_eq!(quote_sql_preview_literal("-inf"), "'-inf'");
        assert_eq!(quote_sql_preview_literal("infinity"), "'infinity'");
        assert_eq!(quote_sql_preview_literal("0"), "0");
        assert_eq!(quote_sql_preview_literal("0.5"), "0.5");
        assert_eq!(quote_sql_preview_literal("-42.25"), "-42.25");
        assert_eq!(quote_sql_preview_literal("100"), "100");
        // Explicitly textual column always quotes numeric-looking strings
        assert_eq!(
            quote_sql_preview_literal_for_type("123", Some("VARCHAR(32)")),
            "'123'"
        );
        assert_eq!(
            quote_sql_preview_literal_for_type("123", Some("INTEGER")),
            "123"
        );
    }
}
